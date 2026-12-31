use std::path::Path;

use rusqlite::{Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

use super::{Ownership, event};
use crate::{Error, Result, Store};

fn roots(bindings: &Value) -> impl Iterator<Item = &Path> {
    bindings
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| matches!(b["role"].as_str(), Some("开发" | "公共")))
        .flat_map(|b| [b["directory"].as_str(), b["repository"].as_str()])
        .flatten()
        .filter(|path| !path.is_empty())
        .map(Path::new)
}

/// Only frozen Swarm jobs whose entire write scope is isolated may share
/// source directories. Used by the scheduler and the CLI process locks.
pub fn isolated_worktree(input: &Value) -> bool {
    input["instanceId"].is_string()
        && input["gitManaged"] == true
        && input["gitBases"].is_array()
        && input["context"]["development"]["bindings"]
            .as_array()
            .is_some_and(|bindings| {
                bindings
                    .iter()
                    .filter(|b| b["role"] != "仅参考")
                    .all(|b| b["repository"].is_string())
            })
}

fn overlaps(target: &Value, other: &Value) -> bool {
    if isolated_worktree(target) && isolated_worktree(other) {
        return false;
    }
    let target = &target["context"]["development"]["bindings"];
    let other = &other["context"]["development"]["bindings"];
    roots(target).any(|a| roots(other).any(|b| a.starts_with(b) || b.starts_with(a)))
}

// Keep the shared checkout reserved through handoff, verification, repair
// and manual review. The next task can only start from a delivered baseline.
pub(super) fn shared_busy(tx: &Transaction, row: &Value) -> Result<bool> {
    if row["input"]["worktreeMode"] != "shared" {
        return Ok(false);
    }
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM runs r, json_each(r.input,'$.context.development.bindings') b,
            json_each(?1,'$.context.development.bindings') t
         WHERE r.workflow=?2 AND r.platform=?3 AND r.id<>?4
           AND r.input->>'$.worktreeMode'='shared'
           AND b.value->>'$.role'<>'仅参考' AND t.value->>'$.role'<>'仅参考'
           AND b.value->>'$.repository'=t.value->>'$.repository'
           AND (r.status IN ('claimed','review')
             OR (r.status='queued'
                 AND EXISTS(SELECT 1 FROM run_events WHERE run=r.id AND kind='workspace'))
             OR EXISTS(SELECT 1 FROM runner_workers WHERE run=r.id AND acquired=1))",
        )?
        .exists(params![
            row["input"].to_string(),
            row["workflow"].as_str(),
            row["platform"].as_str(),
            row["run"].as_str()
        ])?)
}

// Do not spend a Swarm worker slot on an overlapping assignment while a
// different directory can run. The supervisor still checks the global lock.
pub(super) fn workflow_busy(tx: &Transaction, row: &Value) -> Result<bool> {
    if shared_busy(tx, row)? {
        return Ok(true);
    }
    let target = &row["input"];
    if target["context"]["development"]["bindings"].is_null() {
        return Ok(false);
    }
    let mut query = tx.prepare(
        "SELECT input FROM runs
         WHERE workflow=? AND id<>? AND status='claimed' AND lease_until>unixepoch()
         AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=runs.id)",
    )?;
    let mut rows = query.query(params![row["workflow"].as_str(), row["run"].as_str()])?;
    while let Some(binding) = rows.next()? {
        let raw: String = binding.get(0)?;
        if overlaps(target, &serde_json::from_str(&raw)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn reap_finished(tx: &Transaction) -> Result<()> {
    let mut query = tx.prepare("SELECT attempt, supervisor_pid, agent_pgid FROM runner_workers")?;
    let mut rows = query.query([])?;
    let mut finished = Vec::new();
    while let Some(row) = rows.next()? {
        let supervisor: u32 = row.get(1)?;
        let group: Option<u32> = row.get(2)?;
        if !devflow_host::worker_alive(supervisor, group) {
            finished.push(row.get::<_, String>(0)?);
        }
    }
    for attempt in finished {
        tx.execute("DELETE FROM runner_workers WHERE attempt=?", [attempt])?;
    }
    Ok(())
}

// All callers hold the same SQLite write transaction as the claim or reservation.
// A CLI that is still waiting owns a task lease, but has no writable workspace yet.
pub(super) fn available(tx: &Transaction, run: &str) -> Result<bool> {
    let input: String =
        tx.query_row("SELECT input FROM runs WHERE id=?", [run], |row| row.get(0))?;
    let target: Value = serde_json::from_str(&input)?;
    if target["context"]["development"]["bindings"].is_null() {
        return Ok(true);
    }
    reap_finished(tx)?;
    if target["worktreeMode"] == "shared" && shared_busy(tx, &super::run_by_id(tx, run)?)? {
        return Ok(false);
    }
    let mut query = tx.prepare(
        "SELECT r.input,r.id FROM routed_runs r
         WHERE (r.id<>? AND r.status='claimed' AND r.lease_until>unixepoch()
                AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=r.id)
                AND (coalesce(json_extract(r.route,'$.mode'),'')<>'cli' OR json_extract(r.route,'$.supervised') IS NULL
                OR r.progress->>'$.recovery.awaitingSupervisor'=1
                OR EXISTS(SELECT 1 FROM session_requests s WHERE s.run=r.id AND s.kind='permission'
                    AND s.payload->>'$.owner.attempt'=r.attempt AND s.payload->>'$.awaitingSupervisor'=1)))
            OR EXISTS(SELECT 1 FROM runner_workers w WHERE w.run=r.id AND w.acquired=1)")?;
    let mut rows = query.query([run])?;
    while let Some(row) = rows.next()? {
        let raw: String = row.get(0)?;
        if row.get::<_, String>(1)? == run || overlaps(&target, &serde_json::from_str(&raw)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Store {
    // A process may have exited after dispatch committed but before it could
    // register. Do not rerun a potentially partially completed change.
    pub fn recover_workers(&mut self) -> Result<Vec<(String, Ownership)>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        reap_finished(&tx)?;
        let abandoned = {
            let mut query = tx.prepare(
                "SELECT r.id FROM routed_runs r WHERE r.status='claimed'
                 AND json_extract(r.route,'$.mode')='cli' AND json_extract(r.route,'$.supervised')=1
                 AND (NOT EXISTS(SELECT 1 FROM group_scope) OR r.workflow IN (SELECT id FROM group_workflows_view))
                 AND NOT EXISTS(SELECT 1 FROM runner_workers w WHERE w.attempt=r.attempt)
                 AND ((SELECT max(created_at) FROM run_events e WHERE e.run=r.id AND e.kind='dispatch')<=unixepoch()-30
                    OR r.progress->>'$.recovery.awaitingSupervisor'=1
                    OR EXISTS(SELECT 1 FROM session_requests s WHERE s.run=r.id AND s.kind='permission'
                        AND s.payload->>'$.owner.attempt'=r.attempt AND s.payload->>'$.awaitingSupervisor'=1))")?;
            query
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let result = json!({"reportVersion":super::REPORT_VERSION,"status":"failed","summary":"后台执行进程已中断，请检查工程改动后重试"});
        let mut resumable = Vec::new();
        for run in abandoned {
            let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM runs r
                WHERE r.id=? AND (r.progress->>'$.recovery.awaitingSupervisor'=1 OR EXISTS(
                SELECT 1 FROM session_requests s WHERE s.run=r.id AND s.kind='permission' AND s.payload->>'$.owner.attempt'=r.attempt
                AND s.payload->>'$.owner.generation'=r.generation AND s.payload->>'$.awaitingSupervisor'=1
                AND (s.ended IS NULL OR s.status='completed' OR (s.status='failed' AND s.result->>'$.resumeDevelopment'=1))
                AND s.payload->>'$.deadline'>unixepoch()))
                AND r.lease_until>unixepoch() AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=r.id))",
                [&run],|r|r.get(0))?;
            if active {
                let row = super::run_by_id(&tx, &run)?;
                if row["workflowPaused"] != true {
                    resumable.push((run, serde_json::from_value(row)?));
                }
                continue;
            }
            tx.execute(
                "UPDATE runs SET status='failed',result=?,lease_until=NULL WHERE id=?",
                params![result.to_string(), run],
            )?;
            event(&tx, &run, "failed", &result)?;
        }
        tx.commit()?;
        Ok(resumable)
    }

    pub fn register_worker(&mut self, run: &str, owner: &Ownership, worker: u32) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO runner_workers(attempt,run,worker_pid,supervisor_pid)
             SELECT attempt,id,?1,?2 FROM routed_runs WHERE id=?3 AND attempt=?4 AND generation=?5
             AND status='claimed' AND lease_until>unixepoch() AND json_extract(route,'$.mode')='cli'
             AND (NOT EXISTS(SELECT 1 FROM run_events WHERE run=?3 AND attempt=?4 AND kind='process') OR
                 progress->>'$.recovery.awaitingSupervisor'=1 OR
                 EXISTS(SELECT 1 FROM session_requests WHERE run=?3 AND kind='permission'
                 AND payload->>'$.owner.attempt'=?4 AND payload->>'$.awaitingSupervisor'=1))",
            params![worker, std::process::id(), run, owner.attempt, owner.generation])?;
        if inserted == 0 {
            return Err(Error::Occupied);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reserve_workspace(&mut self, run: &str, owner: &Ownership) -> Result<bool> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !available(&tx, run)? {
            return Ok(false);
        }
        let updated = tx.execute(
            "UPDATE runner_workers SET acquired=1 WHERE attempt=?1 AND supervisor_pid=?2 AND run=?3
             AND EXISTS(SELECT 1 FROM runs WHERE id=?3 AND attempt=?1 AND generation=?4
             AND status='claimed' AND lease_until>unixepoch())",
            params![owner.attempt, std::process::id(), run, owner.generation],
        )?;
        if updated == 0 {
            return Err(Error::LostLease);
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn record_process(&mut self, run: &str, owner: &Ownership, pgid: u32) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (worker, started): (u32, i64) = tx.query_row(
            "UPDATE runner_workers SET agent_pgid=? WHERE attempt=? AND supervisor_pid=? AND acquired=1
             RETURNING worker_pid,started_at",
            params![pgid, owner.attempt, std::process::id()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if !super::dispatch::owns_run(&tx, run, owner)? {
            return Err(Error::LostLease);
        }
        event(
            &tx,
            run,
            "process",
            &json!({"workerPid":worker,"supervisorPid":std::process::id(),"agentPgid":pgid,"startedAt":started}),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn append_run_log(&mut self, run: &str, owner: &Ownership, text: &str) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !super::dispatch::owns_run(&tx, run, owner)? {
            return Err(Error::LostLease);
        }
        event(&tx, run, "agent_log", &json!({"summary":text}))?;
        // Keep the tail without deleting lifecycle events or storing duplicate
        // copies of transient console output in the idempotency ledger.
        tx.execute(
            "DELETE FROM run_events WHERE run=?1 AND kind='agent_log' AND sequence<=(
            SELECT sequence FROM run_events WHERE run=?1 AND kind='agent_log'
            ORDER BY sequence DESC LIMIT 1 OFFSET 128)",
            [run],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn wait_for_shutdown(&self, run: &str) -> Result<bool> {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        while self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM runner_workers WHERE run=? AND acquired=1)",
            [run],
            |row| row.get::<_, bool>(0),
        )? {
            if start.elapsed() >= Duration::from_secs(3) {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        Ok(true)
    }

    pub fn unregister_worker(&mut self, owner: &Ownership) -> Result<()> {
        self.0.execute(
            "DELETE FROM runner_workers WHERE attempt=? AND supervisor_pid=?",
            params![owner.attempt, std::process::id()],
        )?;
        Ok(())
    }
}
