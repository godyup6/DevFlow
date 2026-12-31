//! A lease owns the right to write. Its worktree can outlive the lease.
//! Transfers are serialized by the scheduler, preparation lock and cleanup lock.
use super::{Archive, Checkout, cleanup, repo, restore, staging};
use crate::{Error, Result, Store};
use rusqlite::params;
use serde_json::Value;
use std::{fs, path::Path};

fn changed() -> Error {
    Error::invalid("工作树有未归档的改动或提交，请核对原目录后重试领取")
}

// Shared siblings run in sequence even if their initial inputs were frozen
// together. Start each delta at the most recently integrated version.
pub(super) fn refresh_base(store: &Store, row: &Value, checkout: &mut Checkout) -> Result<()> {
    if checkout.staged {
        if let Some(stage) = staging::latest(
            &store.0,
            row["workflow"].as_str().ok_or(Error::Stale)?,
            row["platform"].as_str().ok_or(Error::Stale)?,
            &checkout.repository,
            &checkout.branch,
        )? {
            checkout.base = stage.tip;
        }
    } else if checkout.base_branch == checkout.branch {
        let tip = repo::resolve(&checkout.repository, &checkout.branch)?;
        repo::ancestor(&checkout.repository, &checkout.target_head, &tip)?;
        checkout.base.clone_from(&tip);
        checkout.target_head = tip;
    }
    Ok(())
}

pub(super) fn continue_work(
    store: &Store,
    row: &Value,
    prior: &Checkout,
    folder: &Path,
) -> Result<()> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    if !prior.root.starts_with(folder)
        || store
            .0
            .prepare("SELECT 1 FROM runner_workers WHERE run=? AND attempt<>? AND acquired=1")?
            .exists(params![run, row["attempt"].as_str()])?
    {
        return Err(Error::Occupied);
    }
    cleanup::check_owner(store, run, prior, false)
}

// Normalize a verified development snapshot without replacing working files.
// Checkout of a different baseline is non-forced, including ignored paths.
pub(super) fn transition(prior: &Checkout, snapshot: &str, start: &str) -> Result<()> {
    let root = &prior.root;
    let head = repo::git(root, &["rev-parse", "HEAD"])?;
    let initial = prior.checked_out.as_deref().unwrap_or(&prior.base);
    if head != initial && head != snapshot && head != start {
        return Err(changed());
    }
    if repo::bytes(root, &["ls-files", "-v", "-z"])?
        .split(|b| *b == 0)
        .any(|file| !file.is_empty() && !file.starts_with(b"H "))
    {
        return Err(changed());
    }
    let tree = repo::tree(root)?;
    let committed = |commit: &str| repo::git(root, &["rev-parse", &format!("{commit}^{{tree}}")]);
    let index = repo::git(root, &["write-tree"])?;
    let current = committed(&head)?;
    if index != current && index != tree {
        return Err(changed());
    }
    if tree == current
        && head == prior.base
        && head != start
        && head != snapshot
        && committed(snapshot)? != current
    {
        // A clean reset to the original base after submission is also a change.
        return Err(changed());
    }
    if tree != current {
        if tree != committed(snapshot)? {
            return Err(changed());
        }
        repo::git(root, &["reset", "--mixed", "--no-refresh", snapshot])?;
    }
    if repo::git(root, &["rev-parse", "HEAD"])? != start {
        repo::git(
            root,
            &[
                "checkout",
                "--quiet",
                "--detach",
                "--no-overwrite-ignore",
                start,
            ],
        )?;
    }
    if repo::tree(root)? != committed(start)? {
        return Err(changed());
    }
    Ok(())
}

// Look up a recorded checkout rather than guessing a path from a task name.
// A shared scope is local to the workflow, platform and repository.
pub(super) fn adopt(
    store: &Store,
    row: &Value,
    checkout: &mut Checkout,
    folder: &Path,
    start: &str,
    reservation: &mut Option<fs::File>,
) -> Result<bool> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let shared = row["input"]["worktreeMode"] == "shared";
    let mut query = store.0.prepare(
        "SELECT r.id, r.status, j.value, a.value,
           (?6 AND r.id<>?4 AND r.node<>?5 AND r.input->>'$.worktreeMode' IS NULL) AS legacy
         FROM runs r JOIN run_events e ON e.run=r.id
         JOIN json_each(e.detail,'$.repositories') j
         LEFT JOIN json_each(r.result,'$.git') a ON a.value->>'$.repository'=?1
         WHERE e.kind='workspace' AND r.workflow=?2 AND r.platform=?3
           AND j.value->>'$.repository'=?1
           AND (r.id=?4 OR r.node=?5
             OR (?6 AND (r.input->>'$.worktreeMode'='shared'
                 OR (r.input->>'$.worktreeMode' IS NULL AND r.status='accepted'))))
           AND NOT EXISTS (SELECT 1 FROM run_events later, json_each(later.detail,'$.repositories') item
             WHERE later.kind='workspace' AND later.sequence>e.sequence
               AND item.value->>'$.root'=j.value->>'$.root')
         ORDER BY r.id=?4 DESC, legacy,
           (?6 AND coalesce(r.input->>'$.worktreeMode','isolated')='shared') DESC, e.sequence DESC"
    )?;
    let mut rows = query.query(params![
        checkout.repository.to_str(),
        row["workflow"].as_str(),
        row["platform"].as_str(),
        run,
        row["node"].as_str(),
        shared
    ])?;
    let (owner, status, prior, archive) = loop {
        let Some(record) = rows.next()? else {
            return Ok(false);
        };
        let prior: Checkout = serde_json::from_str(&record.get::<_, String>(2)?)?;
        if !prior.root.try_exists()? {
            continue;
        }
        let archive = record.get::<_, Option<String>>(3)?;
        if record.get::<_, bool>(4)? {
            // Before worktree policies existed each verifier had its own
            // checkout. Only adopt a clean, known snapshot from that pool.
            let Some(raw) = &archive else { continue };
            let saved: Archive = serde_json::from_str(raw)?;
            if !prior.root.starts_with(folder)
                || prior.branch != checkout.branch
                || prior.base_branch != checkout.base_branch
                || prior.staged != checkout.staged
                || prior.validate().is_err()
                || repo::git(&prior.root, &["rev-parse", "HEAD"])? != saved.commit
                || !repo::bytes(
                    &prior.root,
                    &[
                        "status",
                        "--porcelain=v1",
                        "-z",
                        "--untracked-files=all",
                        "--ignore-submodules=none",
                    ],
                )?
                .is_empty()
            {
                continue;
            }
        }
        break (
            record.get::<_, String>(0)?,
            record.get::<_, String>(1)?,
            prior,
            archive,
        );
    };
    drop(rows);
    drop(query);
    if !prior.root.starts_with(folder)
        || prior.branch != checkout.branch
        || prior.base_branch != checkout.base_branch
        || prior.staged != checkout.staged
    {
        return Err(Error::invalid(
            "已有工作树与本次分支或目录不匹配，请先核对工作区",
        ));
    }
    if reservation.is_none() {
        // An acceptance sweep may be relocating links or removing this
        // checkout. Wait outside SQLite, then re-check under the same lock.
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(
                store
                    .database_path()?
                    .with_added_extension("worktrees.lock"),
            )?;
        lock.lock()?;
        *reservation = Some(lock);
    }
    if !prior.root.try_exists()? {
        return Ok(false);
    }
    cleanup::check_owner(store, &owner, &prior, owner != run)?;
    let snapshot = if owner == run {
        // Returning from a dynamic split. The parent had already frozen
        // its partial implementation before starting the children.
        start.to_owned()
    } else if status == "accepted" {
        restore::verified(&store.0, &owner, &checkout.repository)?
            .0
            .commit
    } else if let Some(raw) = archive {
        let saved: Archive = serde_json::from_str(&raw)?;
        if !saved.intact()? {
            return Err(Error::Stale);
        }
        saved.commit
    } else {
        prior.base.clone()
    };
    transition(&prior, &snapshot, start)?;
    checkout.root = prior.root;
    checkout.cloned_bytes = prior.cloned_bytes;
    checkout.checked_out = Some(start.to_owned());
    checkout.reused_from = (owner != run).then_some(owner);
    checkout.validate()?;
    Ok(true)
}
