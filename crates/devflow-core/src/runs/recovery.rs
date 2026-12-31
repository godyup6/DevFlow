//! Recovery stays on the current development lease. Only a terminal submission
//! enters the failure inbox or changes the acceptance state machine.
use super::{Ownership, assistance, collaboration, dispatch, event, git, run_by_id};
use crate::{Error, Result, Store};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

const LIMIT: usize = 2;

pub(super) fn enabled(row: &Value) -> bool {
    matches!(row["phase"].as_str(), Some("develop" | "repair"))
        && row["input"]["autoRecovery"].as_bool().unwrap_or_else(|| {
            row["input"]["context"]["workflowMode"] == 2
                || (row["instanceId"].is_string() && row["input"]["autoAdvance"] == true)
        })
}

pub(super) fn eligible(row: &Value, report: &Value) -> bool {
    enabled(row)
        && row["workflowPaused"] != true
        && report["status"] == "failed"
        && report["recoverable"] != false
        && report["requiresUser"] != true
        && matches!(
            report["failureKind"].as_str(),
            None | Some("environment" | "test" | "development")
        )
        && report["evidence"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        && report["permission"].is_null()
}

pub(super) fn validate_scenarios(report: &Value) -> Result<()> {
    for key in ["completedScenarios", "pendingScenarios"] {
        if let Some(list) = report.get(key) {
            let Some(items) = list.as_array() else {
                return Err(Error::invalid("场景清单须为非空名称组成的数组"));
            };
            if items.len() > 128
                || items.iter().any(|name| {
                    name.as_str()
                        .is_none_or(|s| s.trim().is_empty() || s.len() > 1024)
                })
            {
                return Err(Error::invalid("场景名称无效或数量超过 128 项"));
            }
        }
    }
    if report["status"] == "completed"
        && report["pendingScenarios"]
            .as_array()
            .is_some_and(|list| !list.is_empty())
    {
        return Err(Error::invalid("还有待补测场景，请补测或提交失败证据"));
    }
    Ok(())
}

fn history(db: &Connection, run: &str) -> Result<Vec<Value>> {
    let mut query = db.prepare_cached(
        "SELECT detail FROM run_events WHERE run=? AND kind='recovery' ORDER BY sequence",
    )?;
    query
        .query_map([run], |row| row.get::<_, String>(0))?
        .map(|raw| Ok(serde_json::from_str(&raw?)?))
        .collect()
}

// A successful foreground retest can close a scenario without consuming another turn.
fn pending_scenarios(db: &Connection, row: &Value) -> Result<std::collections::BTreeSet<String>> {
    let mut pending = std::collections::BTreeSet::new();
    if row["status"] != "claimed" {
        return Ok(pending);
    }
    let mut query=db.prepare_cached(
        "SELECT CASE kind WHEN 'recovery' THEN detail->'$.report' ELSE detail->'$.result.report' END
         FROM run_events WHERE run=? AND generation=? AND (kind='recovery' OR
         (kind='assistance_result' AND detail->>'$.status'='completed' AND detail->>'$.result.mode'='foreground'))
         ORDER BY sequence")?;
    let reports = query.query_map(
        params![row["run"].as_str(), row["generation"].as_u64()],
        |r| r.get::<_, String>(0),
    )?;
    for raw in reports {
        let report: Value = serde_json::from_str(&raw?)?;
        for name in report["completedScenarios"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            pending.remove(name);
        }
        pending.extend(
            report["pendingScenarios"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    Ok(pending)
}

pub(super) fn context(db: &Connection, row: &Value) -> Result<Value> {
    if !enabled(row) {
        return Ok(Value::Null);
    }
    let attempts = history(db, row["run"].as_str().ok_or(Error::Stale)?)?;
    let foreground = attempts
        .iter()
        .filter(|a| a["source"] == "foreground")
        .count();
    let pending = pending_scenarios(db, row)?;
    let remaining = LIMIT.saturating_sub(attempts.len() - foreground);
    let can_ask_main = remaining > 0
        && row["status"] == "claimed"
        && row["instanceId"].is_string()
        && collaboration::wake::can_coordinate(db, row["workflow"].as_str().ok_or(Error::Stale)?)?
        && !db
            .prepare_cached("SELECT 1 FROM run_events WHERE run=? AND kind='recovery_requested'")?
            .exists([row["run"].as_str()])?;
    Ok(json!({
        "limit":LIMIT, "remaining":remaining,
        "foregroundRemaining":LIMIT.saturating_sub(foreground),
        "pendingScenarios":pending,
        "canAskMain":can_ask_main,
        "current":row["progress"]["recovery"], "attempts":attempts
    }))
}

pub(super) fn check_remaining(db: &Connection, row: &Value, report: &Value) -> Result<()> {
    if report["status"] != "completed" || !enabled(row) {
        return Ok(());
    }
    let checks = report["checks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for name in pending_scenarios(db, row)? {
        if !report["completedScenarios"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == &name))
            && !checks.iter().any(|item| {
                item["name"] == name
                    && (item["status"] == "passed"
                        || row["acceptance"].is_object() && item["status"] == "failed")
            })
        {
            return Err(Error::invalid(
                "请在 completedScenarios 或 checks 逐项说明待补测场景的实际结果",
            ));
        }
    }
    Ok(())
}

fn normalized(value: &str) -> String {
    value.split_whitespace().collect::<String>().to_lowercase()
}

// Each foreground retry needs a changed plan. A failed handback instead
// authorizes one diagnostic turn for that failure, never a command replay.
pub(super) fn start(
    tx: &Transaction,
    row: &Value,
    report: &Value,
    source: &str,
    strategy: &str,
    request: Option<&str>,
) -> Result<Option<Value>> {
    let strategy = strategy.trim();
    if !eligible(row, report)
        || strategy.is_empty()
        || strategy.chars().count() > 4000
        || assistance::contains_credentials(strategy)
    {
        return Ok(None);
    }
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let previous = history(tx, run)?;
    let used = previous
        .iter()
        .filter(|a| (a["source"] == "foreground") == (source == "foreground"))
        .count();
    if used >= LIMIT
        || previous.iter().any(|a| {
            a["strategy"]
                .as_str()
                .is_some_and(|old| normalized(old) == normalized(strategy))
        })
    {
        return Ok(None);
    }
    git::validate_assistance_workspace(row)?;
    let stage = if source == "diagnosis" {
        "diagnosing"
    } else if report["pendingScenarios"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        "retesting"
    } else {
        "recovering"
    };
    let mut state = json!({"source":source, "stage":stage, "generation":row["generation"], "round":used+1, "limit":LIMIT,
        "strategy":strategy,"requestId":request,"pendingScenarios":report["pendingScenarios"]});
    if row["execution"]["mode"] == "cli"
        && source != "foreground"
        && !(source == "diagnosis" && request.is_some())
    {
        state["awaitingSupervisor"] = json!(true);
    }
    progress(tx, run, &state)?;
    state["report"] = report.clone();
    state["summary"] = report["summary"].clone();
    event(tx, run, "recovery", &state)?;
    Ok(Some(state))
}

fn progress(tx: &Transaction, run: &str, state: &Value) -> Result<()> {
    let summary = match state["stage"].as_str() {
        Some("diagnosing") => "正在诊断",
        Some("coordinating") => "等待总 Agent 恢复建议",
        Some("stopped") => "恢复已停止",
        Some("retesting") => "正在补测",
        _ => "正在恢复",
    };
    if tx.execute("UPDATE runs SET progress=json_set(coalesce(progress,'{}'),'$.summary',?2,'$.recovery',json(?3))
        WHERE id=?1 AND status='claimed' AND lease_until>unixepoch()",
        params![run,summary,state.to_string()])? != 1 {
        return Err(Error::LostLease);
    }
    Ok(())
}

pub(super) fn submit(tx: &Transaction, row: &Value, report: &Value) -> Result<Option<Value>> {
    if !eligible(row, report)
        || !report["recovery"].is_object()
        || row["progress"]["recovery"]["stage"] == "coordinating"
    {
        return Ok(None);
    }
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let recovery = &report["recovery"];
    let state = if let Some(strategy) = recovery["strategy"].as_str() {
        let Some(state) = start(tx, row, report, "developer", strategy, None)? else {
            return Ok(None);
        };
        state
    } else if recovery["diagnose"] == true && row["progress"]["recovery"].is_null() {
        let Some(state) = start(
            tx,
            row,
            report,
            "diagnosis",
            report["summary"].as_str().ok_or(Error::Stale)?,
            None,
        )?
        else {
            return Ok(None);
        };
        state
    } else if recovery["askMain"] == true {
        let budget = context(tx, row)?;
        if budget["remaining"] == 0 || budget["canAskMain"] != true {
            return Ok(None);
        }
        let Some(message) = collaboration::request_recovery(tx, row, report, &budget)? else {
            return Ok(None);
        };
        let state = json!({"stage":"coordinating","requestId":message["id"],
            "deadline":message["createdAt"].as_i64().ok_or(Error::Stale)?+300,
            "awaitingSupervisor":row["execution"]["mode"]=="cli"});
        progress(tx, run, &state)?;
        event(
            tx,
            run,
            "recovery_requested",
            &json!({"requestId":message["id"],
            "summary":message["summary"],"report":report}),
        )?;
        state
    } else {
        return Ok(None);
    };
    Ok(Some(
        json!({"status":"claimed","run":run,"generation":row["generation"],"recovery":state}),
    ))
}

pub(super) fn resolve(tx: &Transaction, message: &Value, strategy: Option<&str>) -> Result<bool> {
    let run = message["run"].as_str().ok_or(Error::Stale)?;
    let id = message["id"].as_str().ok_or(Error::Stale)?;
    let row = run_by_id(tx, run)?;
    if row["progress"]["recovery"]["stage"] != "coordinating"
        || row["progress"]["recovery"]["requestId"] != id
        || row["generation"] != message["generation"]
        || row["workflowPaused"] == true
        || row["status"] != "claimed"
        || row["expired"] == true
    {
        return Err(Error::LostLease);
    }
    let now: i64 = tx.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
    if row["progress"]["recovery"]["deadline"]
        .as_i64()
        .unwrap_or_default()
        <= now
    {
        return Err(Error::LostLease);
    }
    let raw: String = tx.query_row(
        "SELECT detail->'$.report' FROM run_events WHERE run=? AND attempt=?
        AND kind='recovery_requested' AND detail->>'$.requestId'=?",
        params![run, row["attempt"].as_str(), id],
        |r| r.get(0),
    )?;
    if let Some(strategy) = strategy
        && start(
            tx,
            &row,
            &serde_json::from_str(&raw)?,
            "coordinator",
            strategy,
            Some(id),
        )?
        .is_some()
    {
        return Ok(true);
    }
    let state = json!({"stage":"stopped","requestId":id,"awaitingSupervisor":row["execution"]["mode"]=="cli"});
    progress(tx, run, &state)?;
    event(
        tx,
        run,
        "recovery_stopped",
        &json!({"requestId":id,"summary":"恢复已停止"}),
    )?;
    Ok(false)
}

impl Store {
    // A supervisor may reconnect only at the boundary between two turns.
    // Consume the durable marker before spawning a process, never after it.
    pub fn consume_recovery(&mut self, run: &str, owner: &Ownership) -> Result<Option<Value>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !dispatch::owns_run(&tx,run,owner)? || !tx.prepare_cached(
            "SELECT 1 FROM runner_workers WHERE attempt=? AND supervisor_pid=? AND acquired=1"
        )?.exists(params![owner.attempt,std::process::id()])? {
            return Err(Error::LostLease);
        }
        let (raw, now, paused): (String, i64, bool) = tx.query_row(
            "SELECT progress->'$.recovery',unixepoch(),EXISTS(SELECT 1 FROM workflow_pauses WHERE workflow=r.workflow)
             FROM runs r WHERE id=? AND progress->>'$.recovery.awaitingSupervisor'=1",
            [run],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        )?;
        let state: Value = serde_json::from_str(&raw)?;
        let waiting = state["stage"] == "coordinating";
        if paused || (waiting && state["deadline"].as_i64().ok_or(Error::Stale)? > now) {
            return Ok(None);
        }
        tx.execute("UPDATE runs SET progress=json_remove(progress,'$.recovery.awaitingSupervisor') WHERE id=?",[run])?;
        let receipt = if waiting || state["stage"] == "stopped" {
            let id = state["requestId"].as_str().ok_or(Error::Stale)?;
            let raw: String = tx.query_row(
                "SELECT detail->'$.report' FROM run_events WHERE run=? AND attempt=?
                AND kind='recovery_requested' AND detail->>'$.requestId'=?",
                params![run, owner.attempt, id],
                |r| r.get(0),
            )?;
            let mut report: Value = serde_json::from_str(&raw)?;
            report
                .as_object_mut()
                .ok_or(Error::Stale)?
                .remove("recovery");
            report["recoverable"] = json!(false);
            if waiting {
                tx.execute("UPDATE agent_messages SET acknowledged_at=unixepoch() WHERE id=? AND run=? AND acknowledged_at IS NULL",params![id,run])?;
                report["recoveryTimeout"] = json!(true);
            }
            super::task(&tx, owner, super::Action::Submit(report))?
        } else {
            git::validate_assistance_workspace(&run_by_id(&tx, run)?)?;
            json!({"status":"claimed","run":run})
        };
        tx.commit()?;
        Ok(Some(receipt))
    }
}
