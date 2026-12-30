//! Lease-scoped authoring for Swarm workers. The target is derived from the
//! server-side assignment; input never selects a project, workflow or parent.
use super::{Ownership, cascade, event, with_run_project, workflow};
use crate::{
    Enhancement, Error, ParentPlan, Result, Store,
    author::{Change, Definition, Edit, PlanInput, apply_edit, edit_id},
    storage::{check_revision, read_project},
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum SwarmEdit {
    Split(Definition),
    Amend { operations: Vec<Change> },
    Candidate(PlanInput),
}

impl Store {
    pub fn plan_swarm(
        &mut self,
        request_id: &str,
        owner: &Ownership,
        revision: u64,
        edit: SwarmEdit,
        preview: bool,
    ) -> Result<Value> {
        let request = json!({"swarmEdit":edit,"owner":owner,"revision":revision});
        self.write_request(request_id, request, preview, |tx| {
            check_revision(tx, revision)?;
            let run: String = tx.query_row(
                "SELECT id FROM runs WHERE attempt=?1 AND generation=?2 AND phase='develop'
                 AND input->>'$.instanceId' IS NOT NULL AND input->>'$.source'='draft'
                 AND ((status='claimed' AND lease_until>unixepoch()) OR
                      (status='queued' AND input->>'$.context.waitingForSubflow' IS NOT NULL))
                 AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=runs.id)
                 AND NOT EXISTS(SELECT 1 FROM agent_listeners WHERE attempt=?1 AND session IS NULL)
                 AND (NOT EXISTS(SELECT 1 FROM group_scope) OR workflow IN (SELECT id FROM group_workflows_view))",
                params![owner.attempt, owner.generation], |r| r.get(0)
            ).optional()?.ok_or(Error::LostLease)?;
            with_run_project(tx, &run, |row| {
                apply(tx, request_id, revision, edit, preview, &row)
            })
        })
    }
}

fn apply(
    tx: &Transaction,
    request: &str,
    revision: u64,
    edit: SwarmEdit,
    preview: bool,
    row: &Value,
) -> Result<Value> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let parent = ParentPlan::deserialize(
        json!({"workflow":row["workflow"],"node":row["node"],"plan":row["plan"]}),
    )?;
    workflow::ensure_running(tx, &parent.workflow)?;
    let state = read_project(tx)?;
    let graph = workflow::graph(&state.project, &parent.workflow)?;
    if graph.enhancement != Enhancement::Swarm || graph.archived_at.is_some() {
        return Err(Error::Stale);
    }
    let waiting = row["status"] == "waiting";
    let (action, kind) = match edit {
        SwarmEdit::Candidate(input) if !waiting => (
            Edit::Modify {
                workflow: parent.workflow.clone(),
                change: Change::AddPlan {
                    node: parent.node.clone(),
                    input,
                },
            },
            "candidate",
        ),
        SwarmEdit::Split(mut definition) if !waiting => {
            definition.prepare_split(&row["acceptance"])?;
            definition.config.source_policy = Some(crate::SourceSetting::Set(
                crate::SourcePolicy::deserialize(&row["sourcePolicy"])?,
            ));
            let mut roles = Vec::<String>::deserialize(&row["input"]["context"]["roles"])?;
            for (platform, role) in graph.platforms.iter().zip(&mut roles) {
                if role == "开发" && row["platform"] != platform.name() {
                    *role = "跳过".into();
                }
            }
            definition.config.roles.get_or_insert(roles);
            if graph.mode == 0
                || row["input"]["autoAdvance"] != true
                || row["input"]["context"]["subflow"].is_object()
                || row["input"]["execution"]["sessionPolicy"] == "fixed"
            {
                return Err(Error::invalid(
                    "请在可自动推进的 Swarm 开发任务中拆分，已有子图请使用子图编排",
                ));
            }
            let child = edit_id(request).to_string();
            let mut input = row["input"].clone();
            input["context"]["waitingForSubflow"] = json!(child);
            if let Some(fields) = input.as_object_mut() {
                fields.remove("gitBases");
                fields.remove("gitManaged");
            }
            event(
                tx,
                run,
                "split",
                &json!({"workflow":child,"summary":"已拆分任务，等待子工作流验收"}),
            )?;
            cascade::wait(tx, run, &child, &input)?;
            (
                Edit::Subflow {
                    parent: parent.clone(),
                    definition,
                },
                "split",
            )
        }
        SwarmEdit::Amend { mut operations } if waiting => {
            let child = row["waitingForSubflow"].as_str().ok_or(Error::Stale)?;
            workflow::ensure_running(tx, child)?;
            let graph = workflow::graph(&state.project, child)?;
            if graph.parent.as_ref() != Some(&parent)
                || graph.enhancement != Enhancement::Swarm
                || graph.mode == 0
            {
                return Err(Error::Stale);
            }
            let mut added = 0;
            for change in &mut operations {
                match change {
                    Change::AddNode(node) => {
                        node.inherit_review(&row["acceptance"]);
                        added += 1;
                    }
                    Change::UpdateNode { .. }
                    | Change::Connect(_)
                    | Change::Disconnect(_)
                    | Change::AddPlan { .. } => {}
                    Change::UpdatePlan { node, plan, .. } => {
                        if !graph
                            .nodes
                            .iter()
                            .find(|n| n.id == *node)
                            .is_some_and(|n| n.plans.iter().any(|p| p.id == *plan && p.draft))
                        {
                            return Err(Error::invalid("修改生效方案请创建候选方案"));
                        }
                    }
                    _ => {
                        return Err(Error::invalid(
                            "删除和配置变更需要用户确认，请向总 Agent 提交决策请求",
                        ));
                    }
                }
            }
            if added > 10 {
                return Err(Error::invalid("每次自主追加最多 10 个节点"));
            }
            (
                Edit::Replan {
                    workflow: child.to_string(),
                    operations,
                },
                "amended",
            )
        }
        _ => return Err(Error::LostLease),
    };
    let mut result = apply_edit(tx, revision, request, action, preview, false)?;
    let child = result["workflow"].as_str().ok_or(Error::Stale)?.to_owned();
    let stale = result["staleRuns"].as_array().ok_or(Error::Stale)?;
    for id in stale {
        if kind != "amended"
            || !tx
                .prepare_cached("SELECT 1 FROM runs WHERE id=? AND workflow=?")?
                .exists(params![id.as_str(), child])?
        {
            return Err(Error::invalid("变更会中断范围外的运行，请提交用户确认"));
        }
    }
    if kind != "split" {
        event(
            tx,
            run,
            kind,
            &json!({"workflow":child,"requestId":request,"summary":
            if kind=="candidate" {"已创建候选方案"} else {"已调整子工作流"}}),
        )?;
    }
    result["run"] = json!(run);
    if kind == "candidate" {
        return Ok(result);
    }
    let updated = read_project(tx)?;
    let graph = workflow::graph(&updated.project, &child)?;
    if graph.nodes.iter().any(|n| n.unconfigured)
        || graph.nodes.is_empty()
        || (kind == "split" && result["validation"]["complete"] != true)
    {
        return Err(Error::invalid(
            "自主拆分需要完整的任务名称、实现方案和验收项",
        ));
    }
    for node in &graph.nodes {
        let roles = node.roles(&graph.platforms, &graph.roles);
        if graph
            .platforms
            .iter()
            .zip(roles)
            .any(|(p, role)| role == "开发" && row["platform"] != p.name())
        {
            return Err(Error::invalid(
                "自主编排仅限当前领取的开发平台，跨端调整请提交用户确认",
            ));
        }
    }
    let tasks = cascade::schedule_child(tx, row, &child, kind == "amended")?;
    if kind == "split" && tasks.is_empty() {
        return Err(Error::invalid("子工作流在当前开发范围内没有就绪任务"));
    }
    // The old lease cannot heartbeat, submit, or edit the new child. The
    // replacement is valid only for amendments during this exact wait.
    if kind == "split" && !preview {
        if row["input"]["gitManaged"] == true {
            let snapshots = super::git::split_snapshot(row)?;
            tx.execute(
                "UPDATE runs SET input=json_set(input,'$.splitSnapshots',json(?)) WHERE id=?",
                params![snapshots.to_string(), run],
            )?;
        }
        let token = Uuid::new_v4().to_string();
        tx.execute("UPDATE runs SET attempt=? WHERE id=?", params![token, run])?;
        result["coordination"] = json!({"attempt":token,"generation":row["generation"]});
    }
    if preview {
        result["wouldQueue"] = cascade::preview(&tasks);
    } else {
        result["status"] = json!("waiting");
        result["runs"] = Value::Array(tasks);
    }
    Ok(result)
}
