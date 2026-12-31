mod cleanup;
mod diff;
mod eligibility;
mod restore;
mod reuse;
pub use cleanup::{
    clean_accepted_worktrees, clean_after_acceptance, clean_failed_worktrees, worktree_storage,
};
pub(super) use cleanup::{cleanup_lock, retire_failed_worktrees};
mod integrate;
mod journal;
mod recheck;
mod repo;
mod staging;
pub(super) use integrate::Integration;
pub use integrate::Rollback;
pub(super) use staging::freeze;

use super::{Ownership, artifacts, dispatch, event};
use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Checkout {
    repository: PathBuf,
    branch: String,
    base_branch: String,
    base: String,
    target_head: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    staged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    incoming: Option<staging::Incoming>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cloned_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reused_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked_out: Option<String>,
    root: PathBuf,
    directories: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Workspace {
    attempt: String,
    #[serde(default)]
    repairs: u64,
    bindings: Value,
    repositories: Vec<Checkout>,
}

#[derive(Serialize, Deserialize)]
struct Archive {
    #[serde(flatten)]
    checkout: Checkout,
    commit: String,
    reference: String,
    patch: PathBuf,
}

fn path(value: &Value) -> Result<PathBuf> {
    value.as_str().map(PathBuf::from).ok_or(Error::Stale)
}

pub(super) fn managed(input: &Value) -> bool {
    input["context"]["development"]["bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|b| matches!(b["role"].as_str(), Some("开发" | "公共")) && b["repository"].is_string())
}

impl Checkout {
    fn new(repository: PathBuf, branch: &str, base_branch: &str) -> Result<Self> {
        let target_head = repo::resolve(&repository, branch)?;
        let base = if base_branch == branch {
            target_head.clone()
        } else {
            repo::resolve(&repository, base_branch)?
        };
        Ok(Self {
            repository,
            branch: branch.into(),
            base_branch: base_branch.into(),
            base,
            target_head,
            root: PathBuf::new(),
            directories: vec![],
            staged: false,
            cloned_bytes: None,
            reused_from: None,
            checked_out: None,
            incoming: None,
            conflicts: vec![],
        })
    }

    fn validate(&self) -> Result<()> {
        repo::check_root(&self.root)?;
        if repo::common(&self.root)? != repo::common(&self.repository)?
            || self.root == self.repository
            || repo::git(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"])? != "HEAD"
        {
            return Err(Error::invalid(
                "隔离目录的 Git 仓库或分支已改变，请核对工作区",
            ));
        }
        repo::ancestor(
            &self.root,
            &self.base,
            &repo::git(&self.root, &["rev-parse", "HEAD"])?,
        )
    }

    fn capture(&self, run: &str) -> Result<String> {
        self.validate()?;
        let tree = repo::tree(&self.root)?;
        repo::snapshot(
            &self.root,
            &self.base,
            &tree,
            &format!("DevFlow {run} · 方案快照"),
        )
    }
}

fn check_references(development: &Value, files: &[Value]) -> Result<()> {
    let Some(bindings) = development["bindings"].as_array() else {
        return Err(Error::Stale);
    };
    for binding in bindings.iter().filter(|b| b["role"] == "仅参考") {
        let reference = path(&binding["directory"])?;
        for file in files {
            let root = path(&file["repository"])?;
            for name in [file["path"].as_str(), file["oldPath"].as_str()]
                .into_iter()
                .flatten()
            {
                let source = root.join(name);
                if source.starts_with(&reference)
                    && !bindings
                        .iter()
                        .filter(|b| b["role"] != "仅参考")
                        .filter_map(|b| b["directory"].as_str().map(Path::new))
                        .any(|dir| dir.starts_with(&reference) && source.starts_with(dir))
                {
                    return Err(Error::invalid(format!(
                        "「{name}」位于仅参考工程，请核对改动"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn branches(binding: &Value) -> Result<(&str, &str)> {
    let branch = binding["targetBranch"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| binding["branch"].as_str())
        .ok_or(Error::Stale)?;
    let base = binding["baseBranch"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(branch);
    Ok((branch, base))
}

// A later write to the retired worktree must never enter parent integration.
// Store the snapshot only after the split and its child graph have validated.
pub(super) fn split_snapshot(row: &Value) -> Result<Value> {
    let workspace = Workspace::deserialize(&row["workspace"])?;
    if row["attempt"] != workspace.attempt {
        return Err(Error::LostLease);
    }
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let mut snapshots = vec![];
    for checkout in workspace.repositories {
        let commit = checkout.capture(run)?;
        if commit == checkout.base {
            continue;
        }
        let files = diff::files(
            &checkout.repository,
            &checkout.base,
            &commit,
            &checkout.directories,
        )?;
        check_references(&row["input"]["context"]["development"], &files)?;
        let reference = format!("refs/devflow/runs/{run}/split-{}", workspace.attempt);
        repo::git(&checkout.repository, &["update-ref", &reference, &commit])?;
        snapshots.push(
            json!({"repository":checkout.repository,"reference":reference,
            "base":checkout.base,"targetHead":checkout.target_head,"commit":commit}),
        );
    }
    Ok(json!(snapshots))
}

pub(super) fn reserve_previous(tx: &rusqlite::Transaction, old: &Value, id: &str) -> Result<()> {
    let new = super::run_by_id(tx, id)?;
    if old["workspaceRemoved"] == true {
        return Err(Error::invalid("原工作区已回收，请选择全新重试"));
    }
    if old["status"] != "failed"
        || old["phase"] != "develop"
        || old["input"]["gitManaged"] != true
        || old["workspace"]["attempt"] != old["attempt"]
        || !old["attempt"].is_string()
        || new["status"] != "queued"
        || new["input"]["gitBases"] != old["input"]["gitBases"]
        || new["input"]["splitSnapshots"] != old["input"]["splitSnapshots"]
    {
        return Err(Error::invalid(
            "仅可恢复同一基线的失败开发工作区，请核对记录或选择全新重试",
        ));
    }
    if tx
        .prepare("SELECT 1 FROM runner_workers WHERE run=?")?
        .exists([old["run"].as_str()])?
    {
        return Err(Error::invalid("旧执行进程仍占用工作区，请稍后重试"));
    }
    let workspace = Workspace::deserialize(&old["workspace"])?;
    for checkout in workspace.repositories {
        validate_resume(&checkout)?;
    }
    tx.execute(
        "UPDATE runs SET input=json_set(input,'$.resumeWorkspace',?1) WHERE id=?2",
        params![old["attempt"].as_str(), id],
    )?;
    Ok(())
}

pub(super) fn validate_assistance_workspace(row: &Value) -> Result<()> {
    if row["input"]["gitManaged"] == true {
        let workspace = Workspace::deserialize(&row["workspace"])?;
        if row["attempt"] != workspace.attempt || workspace.repositories.is_empty() {
            return Err(Error::LostLease);
        }
        for checkout in workspace.repositories {
            checkout.validate()?;
        }
    }
    Ok(())
}

fn validate_resume(checkout: &Checkout) -> Result<()> {
    checkout.validate()?;
    if devflow_host::canonicalize(&checkout.root)? != checkout.root
        || repo::resolve(&checkout.repository, &checkout.branch)? != checkout.target_head
        || (!checkout.staged
            && repo::resolve(&checkout.repository, &checkout.base_branch)? != checkout.base)
    {
        return Err(Error::invalid("隔离目录或 Git 基线已变化，请选择全新重试"));
    }
    Ok(())
}

// The environment check runs after checkout. Check the destination volume
// first, including the size of the actual frozen commit and small-file overhead.
fn check_space(folder: &Path, repository: &Path, start: &str, reserve: u64) -> Result<()> {
    let mib = 1024 * 1024;
    let free_mb = devflow_host::available_bytes(folder)? / mib;
    let mut minimum = reserve;
    if free_mb >= reserve {
        let tree = repo::bytes(repository, &["ls-tree", "-rlz", start])?;
        let mut bytes = 0u64;
        for record in tree.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let header = record.split(|b| *b == b'\t').next().ok_or(Error::Stale)?;
            let size = std::str::from_utf8(header)
                .ok()
                .and_then(|s| s.split_ascii_whitespace().nth(3))
                .ok_or(Error::Stale)?;
            if size != "-" {
                let len = size.parse::<u64>().map_err(|_| Error::Stale)?;
                bytes = bytes.saturating_add(len.div_ceil(4096).saturating_mul(4096));
            }
        }
        minimum += bytes.div_ceil(mib);
    }
    if free_mb < minimum {
        return Err(Error::invalid(format!(
            "磁盘空间不足 · {} 剩余 {free_mb} MiB，需要 {minimum} MiB",
            folder.display()
        )));
    }
    Ok(())
}

// A failed multi-repository preparation or a lost lease must not leave
// unpublished copies. Never include a reused checkout or force removal.
#[derive(Default)]
struct PendingCheckouts(Vec<(PathBuf, PathBuf)>);

impl PendingCheckouts {
    fn add(
        &mut self,
        checkout: &mut Checkout,
        start: &str,
        development: &Value,
        folder: &Path,
        parent: &Path,
        index: usize,
    ) -> Result<()> {
        let reserve = development["bindings"]
            .as_array()
            .ok_or(Error::Stale)?
            .iter()
            .filter(|b| {
                b["role"] != "仅参考" && b["repository"].as_str() == checkout.repository.to_str()
            })
            .map(|b| {
                b["minFreeMb"]
                    .as_u64()
                    .unwrap_or(u64::from(super::environment::WORKTREE_RESERVE_MB))
                    .max(1)
            })
            .max()
            .ok_or(Error::Stale)?;
        check_space(folder, &checkout.repository, start, reserve)?;
        fs::create_dir_all(parent)?;
        if devflow_host::canonicalize(parent)? != parent {
            return Err(Error::invalid("隔离目录包含重定向，请检查配置"));
        }
        let root = parent.join(format!("repo-{}-{}", index + 1, Uuid::new_v4()));
        repo::git(
            &checkout.repository,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                root.to_str().ok_or(Error::Stale)?,
                start,
            ],
        )?;
        self.0.push((checkout.repository.clone(), root.clone()));
        checkout.root = root;
        checkout.reused_from = None;
        checkout.checked_out = Some(start.to_owned());
        checkout.validate()?;
        checkout.conflicts.clear();
        #[cfg(target_os = "macos")]
        {
            checkout.cloned_bytes = repo::share_checkout(&checkout.repository, &checkout.root);
        }
        Ok(())
    }
}

impl Drop for PendingCheckouts {
    fn drop(&mut self) {
        for (repository, root) in &self.0 {
            if let Some(path) = root.to_str() {
                let _ = repo::git(repository, &["worktree", "remove", path]);
            }
        }
    }
}

fn prepare(
    row: &Value,
    store: &Store,
    owner: &Ownership,
    resume: Option<Workspace>,
    pending: &mut PendingCheckouts,
    reservation: &mut Option<fs::File>,
) -> Result<Workspace> {
    let db = store.database_path()?;
    let development = &row["input"]["context"]["development"];
    let mut bindings = development["bindings"].clone();
    let folder = match development["worktreeDir"].as_str().unwrap_or("").trim() {
        "" => db.with_file_name("Worktrees"),
        value => PathBuf::from(value),
    };
    if !folder.is_absolute() {
        return Err(Error::invalid("请填写绝对路径作为 Git Worktree 目录"));
    }
    let previous: Option<Workspace> = serde_json::from_value(row["workspace"].clone())?;
    let frozen = row["input"]
        .get("gitBases")
        .map(Vec::<Checkout>::deserialize)
        .transpose()?;
    let mut checkouts: BTreeMap<PathBuf, Checkout> = BTreeMap::new();
    for binding in bindings.as_array_mut().ok_or(Error::Stale)? {
        if binding["role"] == "仅参考" {
            continue;
        }
        let directory = path(&binding["directory"])?;
        if binding["repository"].is_null() {
            return Err(Error::invalid(
                "同一任务含有未绑定 Git 的可写工程，请先核对工程配置",
            ));
        }
        let repository = path(&binding["repository"])?;
        repo::check_root(&repository)?;
        let relative = directory
            .strip_prefix(&repository)
            .map_err(|_| Error::Stale)?;
        if devflow_host::canonicalize(&directory)? != directory {
            return Err(Error::Stale);
        }
        let (branch, base_branch) = branches(binding)?;
        if !checkouts.contains_key(&repository) {
            let checkout = if let Some(prior) = previous
                .as_ref()
                .and_then(|w| w.repositories.iter().find(|r| r.repository == repository))
            {
                prior.clone()
            } else if let Some(frozen) = &frozen {
                frozen
                    .iter()
                    .find(|r| r.repository == repository)
                    .ok_or(Error::Stale)?
                    .clone()
            } else {
                Checkout::new(repository.clone(), branch, base_branch)?
            };
            checkouts.insert(repository.clone(), checkout);
        }
        let checkout = checkouts.get_mut(&repository).unwrap();
        if checkout.branch != branch || checkout.base_branch != base_branch {
            return Err(Error::invalid("同仓工程需要使用一致的基准分支和目标分支"));
        }
        if !checkout.directories.iter().any(|p| p == relative) {
            checkout.directories.push(relative.to_path_buf());
        }
    }
    let ancestor = devflow_host::canonicalize(
        folder
            .ancestors()
            .find(|dir| dir.exists())
            .ok_or(Error::Stale)?,
    )?;
    if checkouts.keys().any(|repo| ancestor.starts_with(repo)) {
        return Err(Error::invalid("请将 Git Worktree 目录设在目标仓库以外"));
    }
    fs::create_dir_all(&folder)?;
    let folder = devflow_host::canonicalize(folder)?;
    if checkouts.keys().any(|root| folder.starts_with(root)) {
        return Err(Error::invalid("请将 Git Worktree 目录设在目标仓库以外"));
    }
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let parent = folder.join(run).join(&owner.attempt);
    let check = recheck::IntegrationCheck::from_row(row)?;
    for (index, checkout) in checkouts.values_mut().enumerate() {
        if let Some(workspace) = &resume {
            let prior = workspace
                .repositories
                .iter()
                .find(|r| r.repository == checkout.repository)
                .ok_or(Error::Stale)?;
            validate_resume(prior)?;
            cleanup::check_owner(
                store,
                row["retryOf"].as_str().ok_or(Error::Stale)?,
                prior,
                false,
            )?;
            if prior.base != checkout.base
                || prior.target_head != checkout.target_head
                || prior.branch != checkout.branch
                || prior.base_branch != checkout.base_branch
                || prior.staged != checkout.staged
                || !prior.root.starts_with(&folder)
            {
                return Err(Error::invalid("原工作区与本次任务不匹配，请选择全新重试"));
            }
            checkout.root.clone_from(&prior.root);
            checkout.checked_out.clone_from(&prior.checked_out);
            checkout.cloned_bytes = prior.cloned_bytes;
            checkout.conflicts.clone_from(&prior.conflicts);
            continue;
        }
        let prior = checkout.clone();
        let snapshot = row["result"]["git"].as_array().and_then(|items| {
            items
                .iter()
                .find(|a| a["repository"] == json!(checkout.repository))
        });
        let fresh_repair =
            row["phase"] == "repair" && row["workspace"]["repairs"] != row["repairs"];
        let first = checkout.root.as_os_str().is_empty();
        let start = if row["phase"] == "verify" || fresh_repair {
            let archive = snapshot.ok_or(Error::Stale)?;
            let commit = archive["commit"].as_str().ok_or(Error::Stale)?;
            let reference = archive["reference"].as_str().ok_or(Error::Stale)?;
            if repo::git(&checkout.repository, &["rev-parse", "--verify", reference])? != commit {
                return Err(Error::Stale);
            }
            if let Some(trial) = check.find(&checkout.repository) {
                trial.verify_ref()?;
                // A repair of a failed trial starts on the merged version. Comparing
                // against its target excludes changes made by the other branches.
                checkout.base = trial.old.clone();
                if !checkout.staged {
                    checkout.target_head = trial.old.clone();
                }
                trial.new.clone()
            } else {
                commit.to_owned()
            }
        } else if first
            && let Some(snapshot) = row["input"]["splitSnapshots"].as_array().and_then(|items| {
                items
                    .iter()
                    .find(|s| s["repository"] == json!(checkout.repository))
            })
        {
            let reference = snapshot["reference"].as_str().ok_or(Error::Stale)?;
            let commit = snapshot["commit"].as_str().ok_or(Error::Stale)?;
            if repo::git(&checkout.repository, &["rev-parse", "--verify", reference])? != commit {
                return Err(Error::Stale);
            }
            checkout.base = snapshot["base"].as_str().ok_or(Error::Stale)?.to_string();
            checkout.target_head = snapshot["targetHead"]
                .as_str()
                .ok_or(Error::Stale)?
                .to_string();
            commit.to_string()
        } else if first {
            if row["input"]["worktreeMode"] == "shared" {
                reuse::refresh_base(store, row, checkout)?;
            }
            checkout.base.clone()
        } else {
            // A handoff continues the same working copy, including local edits.
            reuse::continue_work(store, row, checkout, &folder)?;
            continue;
        };
        if first {
            if !reuse::adopt(store, row, checkout, &folder, &start, reservation)? {
                pending.add(checkout, &start, development, &folder, &parent, index)?;
            }
        } else {
            reuse::continue_work(store, row, &prior, &folder)?;
            let archive = snapshot.ok_or(Error::Stale)?;
            reuse::transition(
                &prior,
                archive["commit"].as_str().ok_or(Error::Stale)?,
                &start,
            )?;
            checkout.checked_out = Some(start);
            checkout.conflicts.clear();
        }
        if first && let Some(incoming) = &checkout.incoming {
            checkout.conflicts = incoming.apply(checkout, development)?;
        }
    }
    for binding in bindings.as_array_mut().unwrap() {
        if binding["role"] == "仅参考" {
            continue;
        }
        let checkout = &checkouts[&path(&binding["repository"])?];
        let directory = checkout.root.join(path(&binding["subdirectory"])?);
        if !directory.is_dir()
            || devflow_host::canonicalize(&directory)? != directory
            || !directory.starts_with(&checkout.root)
        {
            return Err(Error::invalid(format!(
                "基线中缺少绑定目录或路径已更换：{}",
                directory.display()
            )));
        }
        binding["directory"] = json!(directory);
        binding["repository"] = json!(checkout.root);
        binding["branch"] = json!("HEAD");
    }
    Ok(Workspace {
        attempt: owner.attempt.clone(),
        repairs: row["repairs"].as_u64().ok_or(Error::Stale)?,
        bindings,
        repositories: checkouts.into_values().collect(),
    })
}

impl Store {
    pub fn prepare_workspace(&mut self, run: &str, owner: &Ownership) -> Result<Option<Value>> {
        let row = self.run(run)?;
        if row["input"]["gitManaged"] != true {
            return Ok(None);
        }
        if !self.owns_run(run, owner)? {
            return Err(Error::LostLease);
        }
        if row["workspace"]["attempt"] == owner.attempt {
            return Ok(Some(row["workspace"].clone()));
        }
        if !cleanup::valid_id(run) {
            return Err(Error::Stale);
        }
        let _prepare = journal::lock(
            &self
                .database_path()?
                .with_added_extension(format!("{run}.prepare.lock")),
        )?;
        let row = self.run(run)?;
        if !self.owns_run(run, owner)? {
            return Err(Error::LostLease);
        }
        if row["workspace"]["attempt"] == owner.attempt {
            return Ok(Some(row["workspace"].clone()));
        }
        // The first lease can explicitly resume an unfinished predecessor.
        // Later leases reuse the workspace recorded for this run.
        let resume = if let Some(attempt) = row["input"]["resumeWorkspace"].as_str()
            && row["generation"] == 1
            && row["phase"] == "develop"
            && row["workspace"].is_null()
        {
            let prior = self.run(row["retryOf"].as_str().ok_or(Error::Stale)?)?;
            if prior["status"] != "failed"
                || prior["attempt"] != attempt
                || prior["workspace"]["attempt"] != attempt
            {
                return Err(Error::Stale);
            }
            Some(Workspace::deserialize(&prior["workspace"])?)
        } else {
            None
        };
        let mut pending = PendingCheckouts::default();
        let mut reservation = None;
        let workspace = json!(prepare(
            &row,
            self,
            owner,
            resume,
            &mut pending,
            &mut reservation
        )?);
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !dispatch::owns_run(&tx, run, owner)? {
            return Err(Error::LostLease);
        }
        let current = super::run_by_id(&tx, run)?;
        if current["workspace"]["attempt"] == owner.attempt {
            return Ok(Some(current["workspace"].clone()));
        }
        event(&tx, run, "workspace", &workspace)?;
        tx.commit()?;
        pending.0.clear();
        Ok(Some(workspace))
    }

    pub(super) fn workspace_receipt(&mut self, mut lease: Value) -> Result<Value> {
        let run = lease["run"].as_str().ok_or(Error::Stale)?.to_owned();
        let owner = Ownership::deserialize(&lease)?;
        let row = self.run(&run)?;
        if row["attempt"] != lease["attempt"] {
            return Ok(lease);
        }
        lease["reportProtocol"] = super::report::protocol(&row);
        if row["acceptance"].is_object() {
            lease["phase"] = row["phase"].clone();
            lease["acceptance"] = row["acceptance"].clone();
            if let Some(check) = row["result"].get("integrationCheck") {
                lease["integrationCheck"] = check.clone();
            }
            if let Err(e) = self.prepare_artifacts(&row) {
                lease["artifactError"] = json!(e.to_string());
            }
            lease["artifactDir"] = row["artifactDir"].clone();
        }
        // A preparation error must not hide the lease needed to retry,
        // hand off, block or fail the task. Submission checks the same lease.
        match self.prepare_workspace(&run, &owner) {
            Ok(Some(workspace)) => lease["workspace"] = workspace,
            Ok(None) | Err(Error::LostLease) => {}
            Err(e) => lease["workspaceError"] = json!(e.to_string()),
        }
        if lease["workspaceError"].is_null() && self.owns_run(&run, &owner)? {
            let mut current = row;
            current["workspace"] = lease["workspace"].clone();
            match self.lease_environment(&current, &owner) {
                Ok(report) => lease["environment"] = report,
                Err(error) => lease["environmentError"] = json!(error.to_string()),
            }
        }
        Ok(lease)
    }

    pub(super) fn capture_report(
        &self,
        owner: &Ownership,
        report: &mut Value,
    ) -> Result<Vec<artifacts::Attachment>> {
        let run: String = self
            .0
            .query_row(
                "SELECT id FROM runs WHERE attempt=? AND generation=?",
                params![owner.attempt, owner.generation],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::LostLease)?;
        let row = self.run(&run)?;
        if row["status"] == "stale" {
            return Err(Error::Stale);
        }
        if !self.owns_run(&run, owner)? {
            return Err(Error::LostLease);
        }
        if row["assistance"].is_object() {
            return Err(Error::Occupied);
        }
        super::report::validate_submission(&row, report)?;
        super::recovery::check_remaining(&self.0, &row, report)?;
        if let Some(fields) = report.as_object_mut() {
            fields.remove("git");
            fields.remove("integrationCheck");
            if row["acceptance"].is_object() || fields.contains_key("reportVersion") {
                for field in ["verification", "developerRequest", "developer", "reviewer"] {
                    fields.remove(field);
                }
            }
        }
        let mut attachments = vec![];
        if row["acceptance"].is_object() {
            attachments = artifacts::collect(&row, report)?;
            if row["phase"] != "verify" && row["input"]["gitManaged"] == true {
                // Reject invalid self-checks before creating any archive references.
                super::acceptance::validate_submission(&row, report)?;
            }
        }
        if row["input"]["gitManaged"] != true || report["status"] != "completed" {
            return Ok(attachments);
        }
        if row["pendingListener"].is_string() {
            return Err(Error::invalid("请先使用 agent next 接收任务"));
        }
        if row["workspace"]["attempt"] != owner.attempt {
            return Err(Error::invalid(
                "尚未创建本次领取的 Git 隔离目录，请重试领取并检查 workspaceError",
            ));
        }
        let workspace = Workspace::deserialize(&row["workspace"])?;
        if row["phase"] == "verify" {
            let archives = Vec::<Archive>::deserialize(&row["result"]["git"])?;
            let check = recheck::IntegrationCheck::from_row(&row)?;
            for checkout in workspace.repositories {
                checkout.validate()?;
                let archive = archives
                    .iter()
                    .find(|item| item.checkout.repository == checkout.repository)
                    .ok_or(Error::Stale)?;
                let expected = if let Some(trial) = check.find(&checkout.repository) {
                    trial.verify_ref()?;
                    if repo::git(&checkout.root, &["rev-parse", "HEAD"])? != trial.new {
                        return Err(Error::invalid("验收目录已离开试集成提交，请重新复验"));
                    }
                    &trial.new
                } else {
                    &archive.commit
                };
                let tree = repo::git(
                    &checkout.repository,
                    &["rev-parse", &format!("{expected}^{{tree}}")],
                )?;
                if repo::tree(&checkout.root)? != tree {
                    return Err(Error::invalid(
                        "验收目录与本次验收快照不一致，请恢复源码并重新验证",
                    ));
                }
            }
            return Ok(attachments);
        }
        let mut archives = vec![];
        let mut files = vec![];
        let id = Uuid::new_v4();
        let folder = self
            .database_path()?
            .with_file_name("Patches")
            .join(&run)
            .join(id.to_string());
        fs::create_dir_all(&folder)?;
        for (i, checkout) in workspace.repositories.into_iter().enumerate() {
            let commit = checkout.capture(&run)?;
            let repo = &checkout.repository;
            files.extend(diff::files(
                repo,
                &checkout.base,
                &commit,
                &checkout.directories,
            )?);
            check_references(&row["input"]["context"]["development"], &files)?;
            let reference = format!("refs/devflow/runs/{run}/{id}/{i}");
            repo::git(repo, &["update-ref", &reference, &commit, ""])?;
            let patch = folder.join(format!("{}.patch", i + 1));
            fs::write(&patch, diff::patch(repo, &checkout.base, &commit)?)?;
            archives.push(Archive {
                checkout,
                commit,
                reference,
                patch,
            });
        }
        if let Some(reported) = report.get_mut("files") {
            let original = reported.take();
            report["reportedFiles"] = original;
        }
        report["files"] = json!(files);
        report["git"] = json!(archives);
        Ok(attachments)
    }
}
