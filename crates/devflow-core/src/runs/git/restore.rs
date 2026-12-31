use super::{Archive, Checkout, PendingCheckouts, cleanup, diff, repo};
use crate::{Error, Result, Store};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

impl Archive {
    pub(super) fn intact(&self) -> Result<bool> {
        let repository = &self.checkout.repository;
        Ok(
            repo::git(repository, &["rev-parse", "--verify", &self.reference])? == self.commit
                && fs::read(&self.patch)?
                    == diff::patch(repository, &self.checkout.base, &self.commit)?,
        )
    }
}

// An independent verifier may have checked out the merged delivery rather
// than the original development commit. Both identities must be recorded.
pub(super) fn verified(db: &Connection, run: &str, repository: &Path) -> Result<(Archive, String)> {
    let (raw, delivered): (String, String) = db
        .query_row(
            "SELECT a.value, u.value->>'$.new' FROM runs r
         JOIN git_operations g ON g.workflow=r.workflow AND g.node=r.node AND g.platform=r.platform
         JOIN json_each(r.result,'$.git') a JOIN json_each(g.body,'$.updates') u
         WHERE r.id=?1 AND r.status='accepted' AND g.phase='applied'
           AND g.body->>'$.toRun'=r.id AND g.request->>'$.review.run'=r.id
           AND a.value->>'$.repository'=?2 AND u.value->>'$.repository'=?2
           AND coalesce(u.value->>'$.snapshot',u.value->>'$.new')=a.value->>'$.commit'",
            params![run, repository.to_str().ok_or(Error::Stale)?],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(Error::Stale)?;
    let archive: Archive = serde_json::from_str(&raw)?;
    if !archive
        .reference
        .starts_with(&format!("refs/devflow/runs/{run}/"))
        || !archive.intact()?
        || repo::git(
            repository,
            &["rev-parse", "--verify", &format!("{delivered}^{{commit}}")],
        )? != delivered
    {
        return Err(Error::Stale);
    }
    Ok((archive, delivered))
}

impl Store {
    /// Reopen a previous inspection copy or materialize the accepted source.
    /// Never overwrite the original checkout or move a destination branch.
    pub fn restore_worktree(&mut self, run: &str) -> Result<Value> {
        let db = self.database_path()?.to_owned();
        let _lock = cleanup::cleanup_lock(&db)?;
        let row = self.run(run)?;
        if !cleanup::valid_id(run)
            || row["status"] != "accepted"
            || row["input"]["gitManaged"] != true
        {
            return Err(Error::invalid("请选择已验收的 Git 任务"));
        }
        let development = &row["input"]["context"]["development"];
        let folder = match development["worktreeDir"].as_str().unwrap_or("").trim() {
            "" => db.with_file_name("Worktrees"),
            dir => PathBuf::from(dir),
        };
        if !folder.is_absolute() {
            return Err(Error::Stale);
        }
        fs::create_dir_all(&folder)?;
        let folder = devflow_host::canonicalize(folder)?;
        let attempt = Uuid::new_v4().to_string();
        let parent = folder.join(run).join(&attempt);
        let mut pending = PendingCheckouts::default();
        let mut created = Vec::new();
        let mut roots = Vec::new();
        for (index, item) in row["result"]["git"]
            .as_array()
            .ok_or(Error::Stale)?
            .iter()
            .enumerate()
        {
            let repository = super::path(&item["repository"])?;
            repo::check_root(&repository)?;
            let (archive, _) = verified(&self.0, run, &repository)?;
            if folder.starts_with(&repository) || repository.starts_with(&folder) {
                return Err(Error::Stale);
            }
            if row["workspaceRemoved"] != true
                && let Some(current) = row["workspace"]["repositories"]
                    .as_array()
                    .and_then(|items| items.iter().find(|c| c["repository"] == item["repository"]))
            {
                let checkout: Checkout = serde_json::from_value(current.clone())?;
                cleanup::check_owner(self, run, &checkout, false)?;
                let expected = repo::git(
                    &repository,
                    &["rev-parse", &format!("{}^{{tree}}", archive.commit)],
                )?;
                if repo::tree(&checkout.root)? != expected {
                    return Err(Error::invalid(
                        "工作树有未归档的改动或提交，请核对原目录后重试领取",
                    ));
                }
                roots.push(checkout.root);
                continue;
            }
            let previous: Option<String> = self
                .0
                .query_row(
                    "SELECT j.value FROM run_events e, json_each(e.detail,'$.repositories') j
                 WHERE e.run=?1 AND e.kind='workspace_restored' AND j.value->>'$.repository'=?2
                 ORDER BY e.sequence DESC LIMIT 1",
                    params![run, repository.to_str()],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(raw) = previous {
                let prior: Checkout = serde_json::from_str(&raw)?;
                if prior.root.try_exists()? {
                    prior.validate()?;
                    if !prior.root.starts_with(folder.join(run))
                        || prior.base != archive.commit
                        || repo::git(&prior.root, &["rev-parse", "HEAD"])? != prior.base
                    {
                        return Err(Error::Stale);
                    }
                    roots.push(prior.root);
                    continue;
                }
            }
            let mut checkout = archive.checkout;
            checkout.base.clone_from(&archive.commit);
            pending.add(
                &mut checkout,
                &archive.commit,
                development,
                &folder,
                &parent,
                index,
            )?;
            roots.push(checkout.root.clone());
            created.push(checkout);
        }
        if roots.is_empty() {
            return Err(Error::Stale);
        }
        if !created.is_empty() {
            let detail = json!({"attempt":attempt,"repositories":created});
            if self.0.execute(
                "INSERT INTO run_events(run,kind,attempt,generation,detail)
                 SELECT id,'workspace_restored',?2,generation,?3 FROM runs WHERE id=?1 AND status='accepted'",
                params![run,attempt,detail.to_string()]
            )? != 1 { return Err(Error::Stale); }
            pending.0.clear();
        }
        Ok(json!({"run":run,"roots":roots}))
    }
}
