//! Only recorded, detached worktrees are eligible. Never infer ownership from
//! directory names alone, or accept filesystem paths from the desktop/CLI.
use super::{Checkout, eligibility, journal, repo, restore};
use crate::{Error, Result, code::CodeLink};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub(in crate::runs) fn cleanup_lock(db: &Path) -> Result<fs::File> {
    journal::lock(&db.with_added_extension("worktrees.lock"))
}

struct Entry {
    checkout: Checkout,
    run: String,
    attempt: String,
    generation: u64,
    origin: PathBuf,
    folder: PathBuf,
    status: String,
    group: String,
    name: String,
    project: String,
    automatic: Option<&'static str>,
    expired: bool,
    retired: bool,
    busy: bool,
    shared: bool,
}

#[derive(Clone, Copy)]
enum Cleanup<'a> {
    Manual,
    Accepted(Option<&'a str>),
    Failed,
    Retry(&'a str),
}

impl Cleanup<'_> {
    fn eligible(self, entry: &Entry) -> bool {
        match self {
            Self::Manual => true,
            Self::Accepted(_) => entry.automatic.is_some(),
            Self::Failed => entry.expired || entry.retired,
            Self::Retry(run) => entry.retired && entry.run == run,
        }
    }
}

fn inventory(
    db: &Connection,
    path: &Path,
    cleanup: Cleanup<'_>,
    only: Option<&Path>,
) -> Result<BTreeMap<PathBuf, Entry>> {
    let read = db.unchecked_transaction()?;
    let ready = match cleanup {
        Cleanup::Accepted(scope) => eligibility::eligible(&read, scope)?,
        _ => eligibility::Eligible::default(),
    };
    // A run may have many generations, including attempts that were superseded
    // by independent verification. A resumed run can also share an older root.
    let mut query = read.prepare(
        "WITH settings AS (
            SELECT *,coalesce(config->>'$.failedWorktreeRetentionDays',?1) AS keep_days
            FROM project_groups
         )
         SELECT j.value,r.id,e.detail->>'$.attempt',r.input->>'$.context.development.worktreeDir',
          r.status,g.id,r.input->>'$.context.node.name',g.metadata->>'$.project',
          coalesce(g.config->>'$.autoCleanWorktrees',1)=1 AND g.archived_at IS NULL
            AND r.status='accepted' AND EXISTS (SELECT 1 FROM run_events a
              WHERE a.run=r.id AND a.kind='accepted'),
          EXISTS (SELECT 1 FROM runner_workers WHERE run=r.id)
          OR EXISTS (SELECT 1 FROM project_groups other, json_each(other.config,'$.bindings') b
            WHERE instr((b.value->>'$.directory')||'/',(j.value->>'$.root')||'/')=1
               OR b.value->>'$.repository'=j.value->>'$.root')
          OR EXISTS (SELECT 1 FROM git_operations WHERE workflow=r.workflow AND phase='pending')
          OR EXISTS (SELECT 1 FROM runs n WHERE n.status IN ('queued','claimed','review')
            AND n.input->>'$.resumeWorkspace'=e.detail->>'$.attempt'),
          r.status='failed' AND g.archived_at IS NULL AND g.keep_days BETWEEN 1 AND 365
            AND (SELECT max(f.created_at) FROM run_events f WHERE f.run=r.id AND f.kind='failed')
                <=unixepoch()-g.keep_days*86400,
          r.status='failed' AND g.archived_at IS NULL AND EXISTS (
            SELECT 1 FROM run_events t WHERE t.run=r.id AND t.kind='retried'
              AND t.detail->>'$.retireWorkspace'=1),
          r.input->>'$.retryOf',r.input->>'$.resumeWorkspace', r.workflow,
          CASE WHEN e.kind='workspace_restored' THEN e.created_at
            ELSE (SELECT max(created_at) FROM run_events WHERE run=r.id AND kind='accepted')
          END <= unixepoch()-86400, e.kind='workspace_restored', e.generation,
          EXISTS (SELECT 1 FROM json_each(r.result,'$.git') a
            WHERE a.value->>'$.repository'=j.value->>'$.repository'
              AND a.value->>'$.root'<>j.value->>'$.root'),
          coalesce(r.input->>'$.worktreeMode'='shared',0) AND EXISTS (
            SELECT 1 FROM runs next, json_each(next.input,'$.context.development.bindings') binding
            WHERE next.workflow=r.workflow AND next.platform=r.platform
              AND binding.value->>'$.role'<>'仅参考'
              AND binding.value->>'$.repository'=j.value->>'$.repository'
              AND next.input->>'$.worktreeMode'='shared'
              AND next.status IN ('queued','claimed','review'))
         FROM run_events e JOIN runs r ON r.id=e.run JOIN workflows w ON w.id=r.workflow
         JOIN settings g ON g.id=w.group_id JOIN json_each(e.detail,'$.repositories') j
         WHERE e.kind IN ('workspace','workspace_restored') AND r.input->>'$.gitManaged'=1
           AND (?2 IS NULL OR j.value->>'$.root'=?2) ORDER BY e.sequence",
    )?;
    let mut rows = query.query(params![
        crate::groups::FAILED_WORKTREE_DAYS,
        only.and_then(Path::to_str)
    ])?;
    let mut entries = BTreeMap::<PathBuf, Entry>::new();
    while let Some(row) = rows.next()? {
        let checkout: Checkout = serde_json::from_str(&row.get::<_, String>(0)?)?;
        let root = checkout.root.clone();
        if matches!(root.try_exists(), Ok(false)) {
            continue;
        }
        let folder = row.get::<_, Option<String>>(3)?.unwrap_or_default();
        let run: String = row.get(1)?;
        let attempt: String = row.get(2)?;
        let automatic = if row.get::<_, bool>(8)? {
            let restored: bool = row.get(16)?;
            let aged = row.get::<_, bool>(15)?;
            // A restored copy gets its own inspection window, even on a completed graph.
            let workflow: String = row.get(14)?;
            let in_scope = matches!(cleanup, Cleanup::Accepted(None))
                || matches!(cleanup, Cleanup::Accepted(Some(id)) if id == workflow);
            let auxiliary: bool = row.get(18)?;
            // An accepted run can have multiple leases and independent QA
            // checkouts. Only the reported development root backs code links.
            if !restored && row.get::<_, bool>(19)? {
                // Keep dependencies warm between scenarios in the same checkout.
                None
            } else if !restored && let Some(reason) = ready.reason(&workflow, &run) {
                Some(reason)
            } else if aged && matches!(cleanup, Cleanup::Accepted(None)) {
                Some("expired")
            } else if !restored && in_scope && auxiliary {
                Some("superseded")
            } else if !restored && in_scope && checkout.staged {
                Some("staged_cache")
            } else {
                None
            }
        } else {
            None
        };
        let mut entry = Entry {
            checkout,
            origin: PathBuf::from(&run).join(&attempt),
            run,
            attempt,
            generation: row.get(17)?,
            folder: match folder.trim() {
                "" => path.with_file_name("Worktrees"),
                dir => PathBuf::from(dir),
            },
            status: row.get(4)?,
            group: row.get(5)?,
            name: row.get::<_, Option<_>>(6)?.unwrap_or_default(),
            project: row.get::<_, Option<_>>(7)?.unwrap_or_default(),
            automatic,
            busy: row.get(9)?,
            expired: row.get::<_, Option<bool>>(10)?.unwrap_or(false),
            retired: row.get(11)?,
            shared: false,
        };
        entry.busy |= !matches!(
            entry.status.as_str(),
            "accepted" | "failed" | "stale" | "cancelled" | "rejected"
        ) || !valid_id(&entry.run)
            || !valid_id(&entry.attempt);
        if let Some(old) = entries.get_mut(&root) {
            let same_run = old.run == entry.run && entry.generation > old.generation;
            let adopted = entry.checkout.reused_from.as_ref() == Some(&old.run)
                && matches!(
                    old.status.as_str(),
                    "accepted" | "rejected" | "failed" | "cancelled" | "stale"
                );
            let resumed = old.status == "failed"
                && old.checkout.base == entry.checkout.base
                && row.get::<_, Option<String>>(12)?.as_ref() == Some(&old.run)
                && row.get::<_, Option<String>>(13)?.as_ref() == Some(&old.attempt);
            // Only a proven chain of resumptions can retire together.
            // The directory belongs to the first attempt, the clock to the last.
            if old.shared
                || !(same_run || adopted || resumed)
                || old.group != entry.group
                || old.folder != entry.folder
                || old.checkout.repository != entry.checkout.repository
            {
                old.shared = true;
                continue;
            }
            entry.busy |= old.busy;
            entry.origin.clone_from(&old.origin);
        }
        entries.insert(root, entry);
    }
    Ok(entries)
}

pub(super) fn check_owner(
    store: &crate::Store,
    run: &str,
    checkout: &Checkout,
    adopting: bool,
) -> Result<()> {
    let root = &checkout.root;
    let entry = inventory(
        &store.0,
        store.database_path()?,
        Cleanup::Manual,
        Some(root),
    )?
    .remove(root)
    .ok_or(Error::Stale)?;
    if entry.run != run
        || entry.shared
        || (adopting && entry.busy)
        || entry.checkout.repository != checkout.repository
        || !entry.registered()?
    {
        return Err(Error::Occupied);
    }
    if adopting {
        let path = store.database_path()?;
        // Once another task can edit the same paths, point old automatic
        // links at the exact files reviewed. Manual links still pin the tree.
        entry.relocate_links(&store.0, path, true)?;
        if entry.protection(&code_sources(path)?).is_some() {
            return Err(Error::Occupied);
        }
    }
    Ok(())
}

fn code_sources(db: &Path) -> Result<Vec<PathBuf>> {
    let links = db.with_file_name("CodeLinks");
    let mut sources = Vec::new();
    if links.try_exists()? {
        for item in fs::read_dir(links)? {
            let item = item?;
            if !item.file_type()?.is_dir() {
                continue;
            }
            let file = item.path().join("source.txt");
            if file.try_exists()? {
                let source = PathBuf::from(fs::read_to_string(file)?);
                sources.push(devflow_host::canonicalize(&source).unwrap_or(source));
            }
        }
    }
    Ok(sources)
}

pub(super) fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id)
}

impl Entry {
    fn protection(&self, sources: &[PathBuf]) -> Option<&'static str> {
        if self.shared || (self.busy && !self.origin.starts_with(&self.run)) {
            Some("shared")
        } else if self.busy {
            Some("active")
        } else if sources
            .iter()
            .any(|file| file.starts_with(&self.checkout.root))
        {
            Some("linked")
        } else {
            None
        }
    }

    // Only links created by this run's integration journal are transferable.
    // A manually attached source continues to pin its checkout.
    fn relocate_links(&self, db: &Connection, path: &Path, transferring: bool) -> Result<()> {
        let mut links = db.prepare(
            "SELECT l.value->>'$.id',l.value->>'$.source' FROM git_operations g,
               json_each(g.body,'$.links') l
             WHERE g.phase='applied' AND g.request->>'$.review.run' IN
               (SELECT e.run FROM run_events e, json_each(e.detail,'$.repositories') j
                WHERE e.kind='workspace' AND j.value->>'$.root'=?1)",
        )?;
        let mut rows = links.query([self.checkout.root.to_str()])?;
        while let Some(row) = rows.next()? {
            let source = PathBuf::from(row.get::<_, String>(1)?);
            let Ok(relative) = source.strip_prefix(&self.checkout.root) else {
                continue;
            };
            let link =
                CodeLink::load(&path.with_file_name("CodeLinks"), &row.get::<_, String>(0)?)?;
            let archive = link.resolve(true)?;
            if link.source() != source && (transferring || link.source() != archive) {
                continue;
            }
            CodeLink::read_source(&archive)?;
            let candidate = self.checkout.repository.join(relative);
            let target = if !transferring
                && candidate.symlink_metadata().is_ok_and(|m| m.is_file())
                && devflow_host::canonicalize(&candidate)? == candidate
                && CodeLink::read_source(&candidate).is_ok()
            {
                candidate
            } else {
                archive
            };
            if link.source() != target {
                link.relocate(&target)?;
            }
        }
        Ok(())
    }

    fn registered(&self) -> Result<bool> {
        let root = &self.checkout.root;
        let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
            return Ok(false);
        };
        let valid_name = name
            .strip_prefix("repo-")
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(number, id)| {
                number.parse::<usize>().is_ok_and(|n| n > 0) && valid_id(id)
            });
        if !valid_id(&self.run)
            || !valid_id(&self.attempt)
            || !valid_name
            || !self.folder.is_absolute()
            || devflow_host::canonicalize(&self.folder)?
                .join(&self.origin)
                .join(name)
                != *root
            || devflow_host::canonicalize(root)? != *root
            || root.starts_with(&self.checkout.repository)
            || self.checkout.repository.starts_with(root)
            || !root.join(".git").symlink_metadata()?.is_file()
        {
            return Ok(false);
        }
        self.checkout.validate()?;
        let git_dir = PathBuf::from(repo::git(root, &["rev-parse", "--absolute-git-dir"])?);
        let common = repo::common(&self.checkout.repository)?;
        if git_dir.parent() != Some(&common.join("worktrees"))
            || devflow_host::canonicalize(&git_dir)? != git_dir
            || Path::new(fs::read_to_string(git_dir.join("gitdir"))?.trim_end())
                != root.join(".git")
        {
            return Ok(false);
        }
        for marker in [
            "locked",
            "index.lock",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "HEAD.lock",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
        ] {
            if git_dir.join(marker).try_exists()? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

// Keep local configuration, checkouts and arbitrary ignored directories. In
// particular SwiftPM's .build/checkouts can contain user edits.
fn generated(dir: &Path) -> Vec<PathBuf> {
    let Some(parent) = dir.parent() else {
        return Vec::new();
    };
    let children: &[&str] = match dir.file_name().and_then(|n| n.to_str()) {
        Some("DerivedData") if dir.join("Build").is_dir() => &[
            "Build",
            "ModuleCache.noindex",
            "Index.noindex",
            "SDKStatCaches.noindex",
            "CompilationCache.noindex",
            "SDKExplicitPrecompiledModules",
        ],
        Some(".tuist-cache") if dir.join("swifterpm").is_dir() => {
            &["swifterpm/artifacts", "swifterpm/archives"]
        }
        Some(".build") if dir.join("workspace-state.json").is_file() => &["artifacts"],
        Some("build")
            if parent.join("build.gradle").is_file()
                || parent.join("build.gradle.kts").is_file() =>
        {
            &["intermediates", "generated", "tmp", "kotlin", "kspCaches"]
        }
        Some(".dart_tool") => &["flutter_build", "build"],
        Some("target") if parent.join("Cargo.toml").is_file() => &["debug", "release"],
        Some("node_modules") if parent.join("package.json").is_file() => &[".cache"],
        Some(".next") => &["cache"],
        _ => return Vec::new(),
    };
    children.iter().map(|child| dir.join(child)).collect()
}

fn cache_paths(root: &Path) -> Result<Vec<PathBuf>> {
    // Only use the repository's own ignore rules, never a user's global excludes.
    let ignored = repo::git(
        root,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--directory",
            "--exclude-per-directory=.gitignore",
            "-z",
        ],
    )?;
    let mut paths = BTreeSet::new();
    for name in ignored
        .split_terminator('\0')
        .filter_map(|p| p.strip_suffix('/'))
    {
        let dir = root.join(name);
        if !dir.starts_with(root) || devflow_host::canonicalize(&dir)? != dir {
            continue;
        }
        for item in generated(&dir) {
            if item.is_dir() && devflow_host::canonicalize(&item)? == item {
                paths.insert(item);
            }
        }
    }
    if !paths.is_empty() {
        for file in repo::git(root, &["ls-files", "-z"])?.split_terminator('\0') {
            for ancestor in root.join(file).ancestors() {
                paths.remove(ancestor);
            }
        }
    }
    Ok(paths.into_iter().collect())
}

#[derive(Clone, Copy, PartialEq)]
enum Removal {
    Clean,
    Archived,
}

fn removable(db: &Connection, entry: &Entry) -> Result<Option<Removal>> {
    let root = &entry.checkout.root;
    let head = repo::git(root, &["rev-parse", "HEAD"])?;
    if repo::bytes(root, &["ls-files", "-v", "-z"])?
        .split(|b| *b == 0)
        .any(|file| !file.is_empty() && !file.starts_with(b"H "))
    {
        return Ok(None);
    }
    let clean = repo::bytes(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--ignored",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ],
    )?
    .is_empty();
    if entry.status != "accepted" {
        return Ok((clean && head == entry.checkout.base).then_some(Removal::Clean));
    }
    let (archive, delivered) = restore::verified(db, &entry.run, &entry.checkout.repository)?;
    if clean
        && (head == archive.commit
            || head == delivered
            || (head == entry.checkout.base && root != &archive.checkout.root))
    {
        return Ok(Some(Removal::Clean));
    }
    if head != entry.checkout.base && head != archive.commit {
        return Ok(None);
    }
    // A partially staged edit can have three different versions. Preserve it
    // even if the files on disk happen to match the accepted snapshot.
    let staged_matches = |commit| -> Result<bool> {
        Ok(repo::bytes(
            root,
            &["diff", "--cached", "--name-only", "-z", commit, "--"],
        )?
        .is_empty())
    };
    if !staged_matches("HEAD")? && !staged_matches(&archive.commit)? {
        return Ok(None);
    }
    Ok(repo::matches_snapshot(root, &archive.commit)?.then_some(Removal::Archived))
}

struct Plan {
    paths: Vec<PathBuf>,
    removal: Option<Removal>,
    bytes: u64,
    token: String,
}

fn measure(dir: &Path, root: &Path, hash: &mut Sha256) -> Result<u64> {
    let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    let mut total = 0;
    for entry in entries {
        let name = entry.file_name();
        let meta = entry.metadata()?;
        if (name == ".git" && (dir != root || !meta.is_file()))
            || !meta.is_dir() && !meta.is_file() && !meta.is_symlink()
        {
            return Err(Error::Stale);
        }
        hash.update(name.as_encoded_bytes());
        hash.update([0, meta.is_dir() as u8, meta.is_symlink() as u8]);
        hash.update(meta.len().to_le_bytes());
        hash.update(
            meta.modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .to_le_bytes(),
        );
        if meta.is_dir() {
            total += measure(&entry.path(), root, hash)?;
            hash.update([0xff]);
        } else {
            total += meta.len();
        }
    }
    Ok(total)
}

impl Plan {
    fn inspect(db: &Connection, entry: &Entry, cleanup: Cleanup<'_>) -> Result<Option<Self>> {
        let root = &entry.checkout.root;
        if !entry.registered()? {
            return Err(Error::Stale);
        }
        let mut paths = cache_paths(root)?;
        let keep_for_retry = entry.status == "failed" && matches!(cleanup, Cleanup::Manual);
        let removal =
            if paths.is_empty() && !keep_for_retry && entry.automatic != Some("staged_cache") {
                removable(db, entry)?
            } else {
                None
            };
        if removal.is_some() {
            paths.push(root.clone());
        }
        if paths.is_empty() {
            return Ok(None);
        }
        let mut hash = Sha256::new();
        hash.update(root.as_os_str().as_encoded_bytes());
        hash.update(entry.status.as_bytes());
        let mut bytes = 0;
        for path in &paths {
            hash.update(path.as_os_str().as_encoded_bytes());
            bytes += measure(path, root, &mut hash)?;
        }
        let mut token = format!("{}-", root.file_name().unwrap().to_string_lossy());
        for byte in hash.finalize() {
            write!(token, "{byte:02x}").unwrap();
        }
        Ok(Some(Self {
            paths,
            removal,
            bytes,
            token,
        }))
    }

    fn remove(&self, db: &Connection, entry: &Entry) -> Result<()> {
        let root = &entry.checkout.root;
        if !entry.registered()? {
            return Err(Error::Stale);
        }
        if let Some(removal) = self.removal {
            if removable(db, entry)? != Some(removal) {
                return Err(Error::Stale);
            }
            let mut args = vec!["worktree", "remove"];
            if removal == Removal::Archived {
                args.push("--force");
            }
            args.push(root.to_str().ok_or(Error::Stale)?);
            repo::git(&entry.checkout.repository, &args)?;
            if let Some(attempt) = root.parent() {
                let _ = fs::remove_dir(attempt);
                if let Some(run) = attempt.parent() {
                    let _ = fs::remove_dir(run);
                }
            }
        } else {
            if cache_paths(root)? != self.paths {
                return Err(Error::Stale);
            }
            for dir in &self.paths {
                if !dir.starts_with(root) || devflow_host::canonicalize(dir)? != *dir {
                    return Err(Error::Stale);
                }
                fs::remove_dir_all(dir)?;
            }
        }
        Ok(())
    }
}

pub fn worktree_storage(path: &Path, project: Option<&str>, apply: &[String]) -> Result<Value> {
    scan(path, project, apply, Cleanup::Manual)
}

pub fn clean_accepted_worktrees(path: &Path) -> Result<Value> {
    scan(path, None, &[], Cleanup::Accepted(None))
}

pub fn clean_after_acceptance(path: &Path, workflow: &str) -> Result<Value> {
    scan(path, None, &[], Cleanup::Accepted(Some(workflow)))
}

pub fn clean_failed_worktrees(path: &Path) -> Result<Value> {
    scan(path, None, &[], Cleanup::Failed)
}

pub(in crate::runs) fn retire_failed_worktrees(path: &Path, run: &str) -> Result<Value> {
    scan(path, None, &[], Cleanup::Retry(run))
}

fn scan(
    path: &Path,
    project: Option<&str>,
    apply: &[String],
    cleanup: Cleanup<'_>,
) -> Result<Value> {
    let path = &devflow_host::canonicalize(path)?;
    let automatic = !matches!(cleanup, Cleanup::Manual);
    let flags = if automatic || !apply.is_empty() {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(path, flags)?;
    db.busy_timeout(Duration::from_secs(5))?;
    if matches!(cleanup, Cleanup::Accepted(_)) && !db.prepare(
        "SELECT 1 FROM project_groups WHERE archived_at IS NULL AND coalesce(config->>'$.autoCleanWorktrees',1)=1"
    )?.exists([])? {
        return Ok(json!({"dryRun":false,"bytes":0,"items":[],"unmatched":0}));
    }
    let preview = apply.is_empty() && !automatic;
    // Concurrent approvals can unlock different parents. Serialize their
    // scans, then check the latest graph again under the removal lock.
    let _sweep = if matches!(cleanup, Cleanup::Accepted(_)) {
        let file = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_added_extension("acceptance-cleanup.lock"))?;
        file.lock()?;
        Some(file)
    } else {
        None
    };
    let entries = inventory(&db, path, cleanup, None)?;
    if entries.is_empty() {
        return Ok(json!({"dryRun":preview,"bytes":0,"items":[],"unmatched":apply.len()}));
    }
    let sources = code_sources(path)?;
    let mut items = Vec::new();
    let mut total = 0u64;
    let mut remaining: BTreeSet<_> = apply.iter().cloned().collect();
    for (root, entry) in entries {
        if project.is_some_and(|id| entry.group != id) || !cleanup.eligible(&entry) {
            continue;
        }
        if !preview
            && !automatic
            && !remaining
                .iter()
                .any(|t| t.starts_with(&*root.file_name().unwrap_or_default().to_string_lossy()))
        {
            continue;
        }
        let mut item = json!({"run":entry.run,"status":entry.status,"project":entry.project,
            "name":entry.name,"root":root,"bytes":0,"generation":entry.generation,
            "clonedBytes":entry.checkout.cloned_bytes});
        let reason = entry.protection(&sources);
        if let Some(reason) =
            reason.filter(|reason| *reason != "linked" || !matches!(cleanup, Cleanup::Accepted(_)))
        {
            item["reason"] = json!(reason);
        } else if let Err(error) = process_entry(
            &db,
            path,
            &entry,
            cleanup,
            &mut remaining,
            &mut item,
            preview,
        ) {
            item["reason"] = json!(if reason == Some("linked")
                && entry.protection(&code_sources(path)?) == Some("linked")
            {
                "linked"
            } else if item["action"].is_null() {
                "unavailable"
            } else {
                "changed"
            });
            item["error"] = json!(error.to_string());
        }
        if entry.automatic == Some("staged_cache") && item["reason"] == "retained" {
            continue;
        }
        if automatic || (!preview && entry.status == "accepted" && item["removed"] == true) {
            record_cleanup(&db, &entry, &item)?;
        }
        total += item["bytes"].as_u64().unwrap_or_default();
        items.push(item);
    }
    Ok(json!({"dryRun":preview,"bytes":total,"items":items,"unmatched":remaining.len()}))
}

fn process_entry(
    db: &Connection,
    path: &Path,
    entry: &Entry,
    cleanup: Cleanup<'_>,
    remaining: &mut BTreeSet<String>,
    item: &mut Value,
    preview: bool,
) -> Result<()> {
    let Some(plan) = Plan::inspect(db, entry, cleanup)? else {
        item["reason"] = json!("retained");
        return Ok(());
    };
    item["action"] = json!(if plan.removal.is_some() {
        "checkout"
    } else {
        "cache"
    });
    if plan.removal == Some(Removal::Archived) {
        item["archived"] = json!(true);
    }
    item["paths"] = json!(plan.paths);
    if preview {
        item["token"] = json!(plan.token);
        item["bytes"] = json!(plan.bytes);
        return Ok(());
    }
    if matches!(cleanup, Cleanup::Manual) && !remaining.remove(&plan.token) {
        item["reason"] = json!("changed");
        return Ok(());
    }
    apply_plan(db, path, entry, &plan, cleanup)?;
    item["bytes"] = json!(plan.bytes);
    item["removed"] = json!(true);
    // A cache-only manual selection must never expand into a whole checkout.
    // On retirement, rescan after cache removal and revalidate under the lock.
    if plan.removal.is_none()
        && entry.automatic != Some("staged_cache")
        && !matches!(cleanup, Cleanup::Manual)
        && let Some(checkout) = Plan::inspect(db, entry, cleanup)?
        && checkout.removal.is_some()
    {
        apply_plan(db, path, entry, &checkout, cleanup)?;
        item["action"] = json!("checkout");
        item["paths"] = json!(checkout.paths);
        item["bytes"] = json!(plan.bytes + checkout.bytes);
    }
    Ok(())
}

fn apply_plan(
    db: &Connection,
    path: &Path,
    entry: &Entry,
    plan: &Plan,
    cleanup: Cleanup<'_>,
) -> Result<()> {
    let _lock = cleanup_lock(path)?;
    let root = &entry.checkout.root;
    let current = inventory(db, path, cleanup, Some(root))?
        .remove(root)
        .ok_or(Error::Stale)?;
    if current.status != entry.status
        || current.group != entry.group
        || current.run != entry.run
        || current.attempt != entry.attempt
        || current.automatic != entry.automatic
        || !cleanup.eligible(&current)
        || current.busy
        || current.shared
    {
        return Err(Error::Stale);
    }
    let sources = code_sources(path)?;
    if current.protection(&sources).is_some() {
        if !matches!(cleanup, Cleanup::Accepted(_)) || !current.registered()? {
            return Err(Error::Stale);
        }
        restore::verified(db, &current.run, &current.checkout.repository)?;
        // A cache eviction must not redirect the active source link to the
        // target branch before the parent integrates the staged code.
        if plan.removal.is_none() {
            if sources
                .iter()
                .any(|source| plan.paths.iter().any(|p| source.starts_with(p)))
            {
                return Err(Error::Stale);
            }
            return plan.remove(db, &current);
        }
        current.relocate_links(db, path, false)?;
        if current.protection(&code_sources(path)?).is_some() {
            return Err(Error::Stale);
        }
    } else if plan.removal.is_some() && matches!(cleanup, Cleanup::Accepted(_)) {
        current.relocate_links(db, path, false)?;
    }
    plan.remove(db, &current)
}

fn record_cleanup(db: &Connection, entry: &Entry, item: &Value) -> Result<()> {
    let removed = item["removed"] == true && item["action"] == "checkout";
    let kind = if removed {
        "workspace_removed"
    } else {
        "workspace_retained"
    };
    let reason = match entry.status.as_str() {
        "accepted" => entry.automatic.unwrap_or("manual"),
        _ if entry.retired => "retry",
        _ => "expired",
    };
    let mut detail = json!({
        "reason": reason,
        "root":entry.checkout.root, "bytes":item["bytes"]
    });
    if !removed {
        detail["protection"] = json!(item["reason"].as_str().unwrap_or("retained"));
    }
    // The desktop sweeper revisits protected workspaces. Record each reason
    // once and keep subsequent polls out of the run update stream.
    db.execute(
        "INSERT INTO run_events(run,kind,attempt,generation,detail)
         SELECT id,?2,?3,?5,?4 FROM runs WHERE id=?1 AND status IN ('failed','accepted')
           AND NOT EXISTS(SELECT 1 FROM run_events WHERE run=?1 AND attempt=?3
             AND kind IN ('workspace_removed','workspace_retained')
             AND detail->>'$.root'=?4->>'$.root'
             AND (kind='workspace_removed' OR (kind=?2 AND detail->>'$.protection'=?4->>'$.protection'
                AND detail->>'$.reason'=?4->>'$.reason')))",
        params![entry.run,kind,entry.attempt,detail.to_string(),entry.generation],
    )?;
    Ok(())
}
