//! A waiting parent keeps its identity and instance, but has no work lease.
//! The final child acceptance freezes a fresh integration input in the same transaction.
use super::{
    Inputs, Platform, Scope, Start, Target, event, prepare_input, queued_event, run_by_id,
    start_runs, swarm, workflow,
};
use crate::{Error, Result, storage::read_project};
use rusqlite::{Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) fn preview(runs: &[Value]) -> Value {
    Value::Array(
        runs.iter()
            .map(|run| {
                let mut item =
                    json!({"node":run["node"],"plan":run["plan"],"platform":run["platform"]});
                if let Some(child) = run.get("waitingForSubflow") {
                    item["waitingForSubflow"] = child.clone();
                    if let Some(children) = run["children"].as_array() {
                        item["children"] = preview(children);
                    }
                }
                item
            })
            .collect(),
    )
}

pub(super) fn wait(tx: &Transaction, run: &str, child: &str, input: &Value) -> Result<()> {
    tx.execute(
        "UPDATE runs SET status='queued',block_reason='等待子工作流验收',input=?,lease_until=NULL,
         progress=NULL,agent=NULL,attempt=NULL WHERE id=?",
        params![input.to_string(), run],
    )?;
    event(tx, run, "waiting", &json!({"workflow":child}))
}

pub(super) fn matches_input(current: &Inputs, target: &Target, input: &Value) -> bool {
    let expected = &input["context"];
    let waiting = expected["waitingForSubflow"].is_string();
    let Ok(mut context) = current.scheduled_context(target, waiting) else {
        return false;
    };
    if waiting && context["subflow"].is_object() {
        let child = context["subflow"]["workflow"].clone();
        context.as_object_mut().unwrap().remove("subflow");
        context["waitingForSubflow"] = child;
    }
    context == *expected
}

// Attach the actual work to its parent receipt so every dispatcher (including a
// detached CLI worker) can start descendants after the transaction commits.
pub(super) fn start_children(tx: &Transaction, receipts: &mut [Value]) -> Result<()> {
    let mut seen = HashSet::new();
    for receipt in receipts {
        let Some(child) = receipt["waitingForSubflow"].as_str() else {
            continue;
        };
        if !seen.insert(child.to_owned()) {
            continue;
        }
        let row = run_by_id(tx, receipt["run"].as_str().ok_or(Error::Stale)?)?;
        let children = schedule_child(tx, &row, child, false)?;
        receipt["children"] = json!(children);
    }
    Ok(())
}

// Unlike an initial launch, the predecessor can already have committed Git
// changes. Roll back only the descendant enqueue if its repository vanished.
pub(super) fn after_acceptance(
    tx: &Transaction,
    receipts: &mut Vec<Value>,
) -> Result<Option<String>> {
    if !receipts.iter().any(|r| r["status"] == "waiting") {
        return Ok(None);
    }
    tx.execute_batch("SAVEPOINT child_launch")?;
    match start_children(tx, receipts) {
        Ok(()) => {
            tx.execute_batch("RELEASE child_launch")?;
            Ok(None)
        }
        Err(error @ (Error::Invalid(_) | Error::Io(_) | Error::Stale)) => {
            tx.execute_batch("ROLLBACK TO child_launch; RELEASE child_launch")?;
            for row in receipts.iter().filter(|r| r["status"] == "waiting") {
                super::stale(tx, row["run"].as_str().ok_or(Error::Stale)?)?;
            }
            receipts.retain(|r| r["status"] != "waiting");
            Ok(Some(format!("子工作流无法启动，请核对后重新运行。{error}")))
        }
        Err(error) => Err(error),
    }
}

pub(super) fn schedule_child(
    tx: &Transaction,
    parent: &Value,
    child: &str,
    amended: bool,
) -> Result<Vec<Value>> {
    let state = read_project(tx)?;
    let graph = workflow::graph(&state.project, child)?;
    if workflow::pause_reason(tx, child)?.is_some() {
        tx.execute(
            "UPDATE runs SET input=json_set(input,'$.deferredChild',1)
                    WHERE id=? AND status='queued'",
            [parent["run"].as_str()],
        )?;
        return Ok(vec![]);
    }
    let input = &parent["input"];
    let report = workflow::status_for(tx, &state, child, &[], None)?.report;
    let nodes = report["nodes"].as_array().ok_or(Error::Stale)?;
    let mut query = tx.prepare_cached(
        "SELECT platform FROM runs WHERE workflow=? AND status='queued'
         AND input->>'$.context.waitingForSubflow'=?",
    )?;
    let permitted = query
        .query_map(params![parent["workflow"].as_str(), child], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    let platforms: Vec<Platform> = graph
        .platforms
        .iter()
        .filter(|p| permitted.contains(p.name()) && report["platforms"][p.name()].is_object())
        .cloned()
        .collect();
    let selected =
        |node: &&Value| permitted.contains(node["platform"].as_str().unwrap_or_default());
    let targets = nodes
        .iter()
        .filter(selected)
        .filter(|n| n["status"] == "ready")
        .map(Target::deserialize)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let active = nodes
        .iter()
        .filter(selected)
        .filter(|n| n["run"].is_string())
        .collect::<Vec<_>>();
    let start = Start {
        workflow: child.to_owned(),
        draft: true,
        revision: state.revision,
        scope: Scope::Workflow,
        targets,
        workflow_platforms: platforms,
        rerun: false,
        instruction: input["instruction"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        execution: input
            .get("execution")
            .map(super::Execution::deserialize)
            .transpose()?,
    };
    let queued = if start.targets.is_empty() {
        Vec::new()
    } else {
        Vec::deserialize(start_runs(tx, &start)?)?
    };
    // A change can leave only in-flight predecessors. Keep their original
    // frozen inputs and point their next advance at a new scheduling instance.
    if amended && !active.is_empty() {
        let instance = match queued
            .first()
            .and_then(|row: &Value| row["instanceId"].as_str())
        {
            Some(id) => id.to_string(),
            None => {
                let current = Inputs::draft(tx, graph, &state.project)?;
                swarm::create(tx, &start, graph, &state.config, &current, &current, None)?
            }
        };
        for node in active {
            event(
                tx,
                node["run"].as_str().ok_or(Error::Stale)?,
                "replanned",
                &json!({"instanceId":instance,"revision":state.revision,"workflowPlatforms":start.workflow_platforms}),
            )?;
        }
    }
    Ok(queued)
}

// A child may already be paused when its parent becomes ready, including
// while resuming an entire tree in parent-first order.
pub(super) fn resume_deferred(tx: &Transaction, workflow: &str) -> Result<Vec<Value>> {
    let mut query = tx.prepare_cached(
        "SELECT id FROM runs WHERE status='queued' AND input->>'$.deferredChild'=1
         AND (workflow=?1 OR input->>'$.context.waitingForSubflow'=?1)
         AND workflow NOT IN (SELECT workflow FROM workflow_pauses)
         AND input->>'$.context.waitingForSubflow' NOT IN (SELECT workflow FROM workflow_pauses)",
    )?;
    let ids = query
        .query_map([workflow], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut resumed = vec![];
    for id in ids {
        let parent = run_by_id(tx, &id)?;
        let child = parent["waitingForSubflow"].as_str().ok_or(Error::Stale)?;
        tx.execute(
            "UPDATE runs SET input=json_remove(input,'$.deferredChild') WHERE id=?",
            [&id],
        )?;
        resumed.extend(schedule_child(tx, &parent, child, false)?);
    }
    Ok(resumed)
}

pub(super) fn wake(tx: &Transaction, parent: &str, child: Option<&str>) -> Result<Vec<Value>> {
    let mut query = tx.prepare_cached(
        "SELECT id FROM runs WHERE workflow=?1 AND status='queued'
         AND input->>'$.context.waitingForSubflow' IS NOT NULL
         AND (?2 IS NULL OR input->>'$.context.waitingForSubflow'=?2) ORDER BY rowid",
    )?;
    let ids = query
        .query_map(params![parent, child], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if ids.is_empty() || workflow::pause_reason(tx, parent)?.is_some() {
        return Ok(vec![]);
    }
    let state = read_project(tx)?;
    let graph = workflow::graph(&state.project, parent)?;
    let current = Inputs::draft(tx, graph, &state.project)?;
    let mut created = vec![];
    for run in ids {
        let row = run_by_id(tx, &run)?;
        let target = Target::deserialize(&row)?;
        let mut input = row["input"].clone();
        let child = input["context"]["waitingForSubflow"]
            .as_str()
            .ok_or(Error::Stale)?;
        if workflow::pause_reason(tx, child)?.is_some() {
            continue;
        }
        if !matches_input(&current, &target, &input) {
            super::stale(tx, &run)?;
            continue;
        }
        let context = current.scheduled_context(&target, true)?;
        if context["subflow"]["workflow"] != child {
            continue;
        }
        let child = child.to_owned();
        input["context"] = context;
        // A missing repository must not roll back the child's Git journal.
        if let Err(error) = prepare_input(tx, &mut input, &target) {
            let reason = format!("父级集成需要重新运行。{error}");
            super::stale(tx, &run)?;
            event(tx, &run, "paused", &json!({"reason":reason}))?;
            continue;
        }
        tx.execute(
            "UPDATE runs SET block_reason=NULL,input=?,attempt=NULL WHERE id=?",
            params![input.to_string(), run],
        )?;
        event(tx, &run, "integrating", &json!({"workflow":child}))?;
        if row["delegation"].is_object() {
            let route = super::collaboration::assignment_route(&row["delegation"]);
            event(tx, &run, "queued", &json!({"execution":route}))?;
            super::collaboration::announce_assignment(tx, &row, &row["delegation"], "develop")?;
        } else {
            queued_event(tx, &run, &input)?;
        }
        created.push(
            json!({"run":run,"workflow":parent,"node":target.node,"plan":target.plan,
            "platform":target.platform,"instanceId":input["instanceId"],"status":"queued"}),
        );
    }
    Ok(created)
}
