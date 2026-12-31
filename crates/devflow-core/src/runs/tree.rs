use super::{ACTIVE, event, workflow};
use crate::{Enhancement, Error, Project, Result, Store, Workflow, storage::read_project};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SwarmControl {
    Pause,
    Resume,
    Cancel,
}

fn tree<'a>(project: &'a Project, id: &str) -> Result<Vec<&'a Workflow>> {
    let root = project
        .flows
        .iter()
        .find(|f| f.draft.id == id)
        .ok_or_else(|| Error::Missing("当前项目组中没有该工作流".into()))?;
    if root.draft.enhancement != Enhancement::Swarm || root.draft.archived_at.is_some() {
        return Err(Error::invalid("请选择未归档的 Swarm 工作流"));
    }
    let mut flows = vec![root];
    let mut included = HashSet::from([id]);
    for index in project.descendants(id) {
        let flow = &project.flows[index];
        let graph = &flow.draft;
        let parent = graph.parent.as_ref().ok_or(Error::Stale)?;
        if graph.archived_at.is_none() && included.contains(parent.workflow.as_str()) {
            flows.push(flow);
            included.insert(&graph.id);
        }
    }
    Ok(flows)
}

pub(super) fn ready_for_delivery(tx: &Transaction, project: &Project, id: &str) -> Result<bool> {
    for flow in tree(project, id)? {
        let graph = &flow.draft;
        let participants = project.participants(graph)?;
        if graph.id != id && participants.is_empty() {
            continue;
        }
        if !matches!(graph.subflow_result(&participants),Ok(Some(_))) ||
            tx.prepare_cached("SELECT 1 FROM runs WHERE workflow=? AND status IN ('claimed','queued','review')")?
                .exists([&graph.id])? {
            return Ok(false);
        }
    }
    Ok(true)
}

// Workflow readiness alone cannot distinguish a fresh target from a failed
// attempt. Only surface the latest attempt for this target and live plan.
fn last_attempt(tx: &Transaction, id: &str, item: &mut Value) -> Result<()> {
    if item["run"].is_string() || item["status"] == "done" {
        return Ok(());
    }
    let mut query = tx.prepare_cached(
        "SELECT id,status,phase,agent,plan,result->>'$.summary'
        FROM runs WHERE workflow=? AND node=? AND platform=? ORDER BY rowid DESC LIMIT 1",
    )?;
    let last = query
        .query_row(
            params![id, item["node"].as_str(), item["platform"].as_str()],
            |row| {
                Ok(
                    json!({"run":row.get::<_,String>(0)?,"status":row.get::<_,String>(1)?,
            "phase":row.get::<_,String>(2)?,"agent":row.get::<_,Option<String>>(3)?,
            "plan":row.get::<_,String>(4)?,"summary":row.get::<_,Option<String>>(5)?}),
                )
            },
        )
        .optional()?;
    if let Some(last) = last
        && last["plan"] == item["plan"]
        && matches!(
            last["status"].as_str(),
            Some("cancelled" | "failed" | "rejected" | "stale")
        )
    {
        item["lastAttempt"] = last;
    }
    Ok(())
}

fn cancel_active(tx: &Transaction, id: &str, cancelled: &mut Vec<String>) -> Result<()> {
    if tx
        .prepare_cached("SELECT 1 FROM git_operations WHERE workflow=? AND phase='pending'")?
        .exists([id])?
    {
        return Err(Error::invalid(
            "存在尚未结束的 Git 操作，请先用 git status 检查并恢复",
        ));
    }
    let mut statement = tx.prepare_cached(&format!(
        "UPDATE runs SET status='cancelled',
        lease_until=NULL,auto_submit=NULL WHERE workflow=? AND {ACTIVE} RETURNING id"
    ))?;
    let runs = statement
        .query_map([id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for run in runs {
        event(tx, &run, "cancelled", &json!({"scope":"swarm"}))?;
        cancelled.push(run);
    }
    tx.execute(
        "DELETE FROM instance_waits WHERE run IN (SELECT id FROM runs WHERE workflow=?)",
        [id],
    )?;
    tx.execute(
        "UPDATE run_schedules SET waiting_for=NULL
         WHERE waiting_for IN (SELECT id FROM runs WHERE workflow=?)",
        [id],
    )?;
    Ok(())
}

impl Store {
    /// A launch can create an inactive project group. Select it for the duration
    /// of this CLI invocation while respecting an explicit project selection.
    pub fn select_workflow_group(&mut self, workflow: &str) -> Result<()> {
        let group: String = self
            .0
            .query_row(
                "SELECT group_id FROM workflows WHERE id=? AND
             (NOT EXISTS(SELECT 1 FROM group_scope) OR group_id IN (SELECT id FROM group_scope))",
                [workflow],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::Missing("工作流不存在".into()))?;
        self.select_group(&group)
    }

    pub fn swarm_status(&self, id: &str) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        let state = read_project(&tx)?;
        let mut workflows = vec![];
        let (mut total, mut done, mut unread, mut active, mut attention) = (0, 0, 0, 0, 0);
        let mut waiting = 0;
        for flow in tree(&state.project, id)? {
            let graph = &flow.draft;
            let participants = state.project.participants(graph)?;
            if graph.id != id && participants.is_empty() {
                continue;
            }
            let mut report = workflow::status_for(&tx, &state, &graph.id, &[], None)?.report;
            let count: u64 = tx.query_row(
                "SELECT count(*) FROM agent_messages WHERE workflow=? AND recipient='main'
                AND acknowledged_at IS NULL",
                [&graph.id],
                |row| row.get(0),
            )?;
            unread += count;
            let mut query = tx.prepare_cached(
                "SELECT id,run,body->>'$.kind',body->>'$.summary',body->>'$.sender'
                 FROM agent_messages WHERE workflow=? AND recipient='main'
                 AND acknowledged_at IS NULL AND (body->>'$.kind' IN ('decision','conflict')
                    OR (body->>'$.kind'='recovery' AND id IN (SELECT id FROM wake_queue)))
                 ORDER BY sequence LIMIT 20",
            )?;
            let requests = query
                .query_map([&graph.id], |row| {
                    Ok(json!({
                        "id": row.get::<_, String>(0)?, "run": row.get::<_, String>(1)?,
                        "kind": row.get::<_, String>(2)?, "summary": row.get::<_, String>(3)?,
                        "sender": row.get::<_, String>(4)?
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            attention += requests.len();
            let mut nodes = report["nodes"].take();
            let items = nodes.as_array_mut().ok_or(Error::Stale)?;
            items.retain(|n| {
                participants
                    .iter()
                    .any(|i| n["platform"] == graph.platforms[*i].name())
            });
            let complete = !items.is_empty() && items.iter().all(|n| n["status"] == "done");
            let coordination = super::collaboration::wake_status(&tx, &graph.id)?;
            let native = coordination
                .iter()
                .find(|item| item["native"] == true)
                .and_then(|item| item["provider"].as_str());
            for node in items {
                last_attempt(&tx, &graph.id, node)?;
                if node["status"] == "queued" && node["execution"]["mode"] == "native" {
                    let provider = node["execution"]["provider"]
                        .as_str()
                        .or_else(|| node["preferredAgent"].as_str())
                        .unwrap_or_default();
                    let available = native.is_some_and(|host| super::agent_key(provider) == host);
                    node["waitingFor"] = json!(if available {
                        "nativeDelegation"
                    } else {
                        "nativeHost"
                    });
                    node["execution"]["reason"] = json!(if available {
                        "等待总 Agent 创建并委派原生子代理"
                    } else {
                        "等待匹配的原生宿主上线并委派子代理"
                    });
                }
                total += 1;
                if node["status"] == "done" {
                    done += 1;
                }
                if node["run"].is_string() {
                    active += 1;
                }
                if node["status"] == "waiting" {
                    waiting += 1;
                }
                if node["lastAttempt"].is_object()
                    || node["expired"] == true
                    || matches!(
                        node["assistance"]["status"].as_str(),
                        Some(
                            "user"
                                | "paused"
                                | "created"
                                | "sending"
                                | "waiting"
                                | "queued"
                                | "failed"
                                | "reconcile"
                        )
                    )
                    || (node["status"] == "review" && node["autoPending"] != true)
                    || (node["status"] == "blocked" && node["run"].is_string())
                    || (node["status"] == "queued"
                        && matches!(
                            node["execution"]["mode"].as_str(),
                            None | Some("manual" | "parent" | "native" | "session")
                        ))
                {
                    attention += 1;
                }
            }
            workflows.push(
                json!({"workflow":graph.id,"name":graph.name,"parent":graph.parent,
                "planning":report["planning"],
                "coordination":coordination,
                "sourcePolicy":report["sourcePolicy"],
                "mainAgent":flow.main_agent.as_ref().map(|a|&a.provider),
                "paused":report["paused"],"pauseReason":report["pauseReason"],"unread":count,
                "nodes":nodes,"complete":complete,"requests":requests,"limits":report["limits"]}),
            );
        }
        let complete = workflows.iter().all(|f| f["complete"] == true);
        let stage = if complete && attention == 0 {
            "complete"
        } else if workflows[0]["paused"] == true {
            "paused"
        } else if attention > 0 || active == waiting {
            "attention"
        } else {
            "running"
        };
        let result = json!({"projectId":state.project.group_id,"workflow":id,"revision":state.revision,
            "stage":stage,"complete":complete,"done":done,"total":total,"active":active,
            "unread":unread,"attention":attention,"waiting":waiting,"workflows":workflows});
        tx.commit()?;
        Ok(result)
    }

    pub fn control_swarm(
        &mut self,
        request_id: &str,
        id: &str,
        action: SwarmControl,
        reason: Option<&str>,
    ) -> Result<Value> {
        let request = json!({"swarm":id,"action":action,"reason":reason});
        let mut result = self.write_run(request_id, request, |tx| {
            let state = read_project(tx)?;
            let mut cancelled = vec![];
            let mut resumed = vec![];
            let mut workflows = vec![];
            for flow in tree(&state.project, id)? {
                let graph = &flow.draft;
                workflows.push(&graph.id);
                if action == SwarmControl::Cancel {
                    cancel_active(tx, &graph.id, &mut cancelled)?;
                    super::collaboration::cancel_wakes(tx, &graph.id)?;
                } else {
                    let pause =
                        (action == SwarmControl::Pause).then_some(reason.unwrap_or("Swarm 已暂停"));
                    let mut change = workflow::change_pause(tx, graph, &state.project, pause)?;
                    resumed.append(change["resumed"].as_array_mut().ok_or(Error::Stale)?);
                }
            }
            Ok(json!({
                "workflow": id, "action": action, "workflows": workflows,
                "resumed": resumed, "cancelled": cancelled
            }))
        })?;
        if action == SwarmControl::Resume {
            let ids: Vec<String> = serde_json::from_value(result["workflows"].clone())?;
            self.resume_acceptance(&mut result, &ids)?;
        }
        let mut stopping = vec![];
        for run in result["cancelled"].as_array().ok_or(Error::Stale)? {
            if !self.wait_for_shutdown(run.as_str().ok_or(Error::Stale)?)? {
                stopping.push(run);
            }
        }
        if !stopping.is_empty() {
            result["stopping"] = json!(stopping);
        }
        Ok(result)
    }
}
