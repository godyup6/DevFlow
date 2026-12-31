use std::collections::HashMap;

use super::{Change, Definition, Edit, apply_edit};
use crate::{Error, Graph, ProjectConfig, Result, Store};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proposal {
    pub request_id: String,
    pub workflow: String,
    pub revision: u64,
    pub operations: Vec<Change>,
}

impl Graph {
    /// The editable canvas sent to the agent. Selection and prompt mode are per turn.
    pub fn composer_canvas(&self, config: &ProjectConfig) -> Value {
        let planning = self.planning(config);
        let nodes: Vec<_> = self.nodes.iter().map(|node| {
            let plans: Vec<_> = node.plans.iter().map(|plan| {
                let targets: Vec<_> = plan.targets.iter()
                    .filter_map(|&i| self.platforms.get(i)).collect();
                json!({
                    "id":plan.id, "title":plan.title, "description":plan.description,
                    "diagram":plan.diagram, "hasImage":plan.screenshot.is_some(),
                    "note":plan.note, "draft":plan.draft, "targets":targets, "base":plan.base
                })
            }).collect();
            let mut entry = json!({
                "id":node.id, "name":node.name, "agent":node.agent, "checks":node.checks,
                "goal":node.goal(), "requirements":node.requirements, "materials":node.materials,
                "acceptance":node.extra.get("acceptance"), "taskNetwork":node.extra.get("taskNetwork"),
                "targetRoles":node.target_roles, "targetDirectories":node.target_directories,
                "solution":node.extra.get("solution"), "unconfigured":node.unconfigured,
                "plans":plans, "live":node.live
            });
            if let Some(mode) = node.extra.get("worktreeMode") {
                entry["worktreeMode"] = mode.clone();
            }
            entry
        }).collect();
        let mut canvas = json!({
            "id":self.id, "name":self.name, "type":planning.name,
            "categoryId":planning.id, "splitRule":planning.rule,
            "nodes":nodes, "edges":self.edges, "platforms":self.platforms, "roles":self.roles
        });
        if let Some(mode) = self.extra.get("worktreeMode") {
            canvas["worktreeMode"] = mode.clone();
        }
        canvas
    }

    pub(crate) fn matches_composer_canvas(&self, context: &Value, config: &ProjectConfig) -> bool {
        let mut canvas = self.composer_canvas(config);
        // Proposals saved before categories only carry the original type label.
        if context.get("categoryId").is_none() && context.get("splitRule").is_none() {
            let fields = canvas.as_object_mut().unwrap();
            fields.remove("categoryId");
            fields.remove("splitRule");
        }
        canvas
            .as_object()
            .unwrap()
            .iter()
            .all(|(key, value)| context.get(key) == Some(value))
    }
}

impl Store {
    pub fn begin_message(&mut self, workflow: &str, request_id: &str, revision: u64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        crate::storage::check_revision(&tx, revision)?;
        if tx
            .prepare_cached("SELECT 1 FROM session_requests WHERE id=?")?
            .exists([request_id])?
        {
            return Err(Error::RequestMismatch);
        }
        if tx.prepare_cached("SELECT 1 FROM session_requests WHERE workflow=? AND kind='compose' AND ended IS NULL")?.exists([workflow])?{
            return Err(Error::invalid("原会话还有待处理请求，请等待回执或先取消该请求"));
        }
        tx.execute("UPDATE session_requests SET dismissed=1 WHERE workflow=? AND kind='compose' AND ended IS NOT NULL AND dismissed=0",[workflow])?;
        if request_id.trim().is_empty() || tx.execute(
            "INSERT INTO composer_replies(workflow, request_id)
             SELECT id, ?2 FROM group_workflows_view WHERE id=?1 AND json_extract(body,'$.archivedAt') IS NULL
             ON CONFLICT(workflow) DO UPDATE SET request_id=excluded.request_id",
            params![workflow,request_id],
        )? == 0 {
            return Err(Error::invalid("请检查当前工作流和请求 ID"));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn message_pending(&self, workflow: &str, request_id: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM composer_replies WHERE workflow=? AND request_id=?)",
            params![workflow, request_id],
            |row| row.get(0),
        )?)
    }

    pub fn cancel_message(&self, workflow: &str, request_id: &str) -> Result<bool> {
        let changed = self.0.execute("UPDATE composer_replies SET request_id='' WHERE workflow=? AND request_id=? AND workflow IN (SELECT id FROM group_workflows_view)",
            params![workflow,request_id])?;
        Ok(changed > 0)
    }

    pub fn finish_message(&self, workflow: &str, request_id: &str, reply: &Value) -> Result<()> {
        if self.0.execute(
            "UPDATE composer_replies SET reply=?3, request_id='' WHERE workflow=?1 AND request_id=?2",
            params![workflow, request_id, reply.to_string()],
        )? == 0
        {
            return Err(Error::invalid("已有更新的请求"));
        }
        Ok(())
    }

    pub fn latest_replies(&self) -> Result<Value> {
        let mut query = self.0.prepare(
            "SELECT workflow,reply FROM composer_replies JOIN group_workflows_view ON id=workflow WHERE reply IS NOT NULL"
        )?;
        let mut replies = json!({});
        for row in query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (workflow, reply) = row?;
            replies[workflow] = serde_json::from_str(&reply)?;
        }
        Ok(replies)
    }

    /// Preview and confirmation run the same edit transaction. Comparing the
    /// affected runs also catches claims that do not advance the draft revision.
    pub fn proposal(&mut self, proposal: Proposal, confirmation: Option<Value>) -> Result<Value> {
        let Proposal {
            request_id,
            workflow,
            revision,
            operations,
        } = proposal;
        let edit = Edit::Batch {
            workflow,
            operations,
        };
        let preview = confirmation.is_none();
        let request = json!({"edit":edit,"revision":revision,"confirmation":confirmation});
        self.write_request(&request_id, request, preview, |tx| {
            let mut result = apply_edit(tx, revision, &request_id, edit, preview, false)?;
            super::report::confirm_impact(&mut result, &request_id, revision, confirmation)?;
            if !preview {
                tx.execute(
                    "UPDATE session_requests SET dismissed=1 WHERE id=? AND kind='compose'",
                    [&request_id],
                )?;
            }
            Ok(result)
        })
    }
}

// A revision spans every project. Only a saved session reply can be previewed
// again against its original canvas, and confirmation still pins the new revision.
pub(super) fn validate_session_proposal(
    tx: &Transaction,
    id: &str,
    graph: &Graph,
    config: &ProjectConfig,
    operations: &[Change],
) -> Result<()> {
    if !tx
        .prepare_cached("SELECT 1 FROM session_requests WHERE id=?")?
        .exists([id])?
    {
        return Ok(());
    }
    let (context, saved): (String, String) = tx
        .query_row(
            "SELECT payload->'$.context',result->'$.operations' FROM pending_session_previews
             WHERE id=? AND workflow=?",
            params![id, graph.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| Error::invalid("该提案已失效，请查看最新回复"))?;
    let saved: Vec<Change> = serde_json::from_str(&saved)?;
    if serde_json::to_value(saved)? != serde_json::to_value(operations)? {
        return Err(Error::RequestMismatch);
    }
    if !graph.matches_composer_canvas(&serde_json::from_str(&context)?, config) {
        return Err(Error::invalid("画布已更新，请根据当前画布重新生成提案"));
    }
    Ok(())
}

pub(super) fn apply(
    graph: &mut Graph,
    defaults: &ProjectConfig,
    id: Uuid,
    mut operations: Vec<Change>,
    proposal: bool,
) -> Result<Vec<(String, Definition)>> {
    if operations.is_empty() || operations.len() > 200 {
        return Err(Error::invalid("单次编排应包含 1 至 200 项操作"));
    }
    let mut keys = HashMap::new();
    let mut children = Vec::new();
    let operation_id = |index: usize| Uuid::new_v5(&id, index.to_string().as_bytes());
    for (index, operation) in operations.iter_mut().enumerate() {
        let Change::AddNode(input) = operation else {
            continue;
        };
        // Only user-confirmed proposals can create trees here. Autonomous
        // replanning continues to use the separate, bounded split operation.
        if proposal && let Some(child) = input.subflow.take() {
            child.check_proposal()?;
            children.push((operation_id(index).to_string(), *child));
        }
        let Some(key) = input.key.take() else {
            continue;
        };
        if key.trim().is_empty()
            || graph.nodes.iter().any(|n| n.id == key)
            || keys.insert(key, operation_id(index).to_string()).is_some()
        {
            return Err(Error::invalid("新增节点的 key 为空、重复或与已有节点冲突"));
        }
    }
    let resolve = |node: &mut String| {
        if let Some(id) = keys.get(node) {
            node.clone_from(id);
        }
    };
    for (index, mut operation) in operations.into_iter().enumerate() {
        match &mut operation {
            Change::Workflow(_) => return Err(Error::invalid("编排仅支持任务、方案与依赖变更")),
            Change::AddNode(input) => input.depends_on.iter_mut().for_each(resolve),
            Change::Connect(edge) | Change::Disconnect(edge) => edge.iter_mut().for_each(resolve),
            Change::UpdateNode { node, .. }
            | Change::AddPlan { node, .. }
            | Change::UpdatePlan { node, .. }
            | Change::DeletePlan { node, .. }
            | Change::DeleteNode(node) => resolve(node),
            Change::DeleteNodes(nodes) => nodes.iter_mut().for_each(resolve),
        }
        operation
            .apply(graph, defaults, operation_id(index), &mut json!({}))
            .map_err(|e| Error::invalid(format!("第 {} 项操作：{e}", index + 1)))?;
    }
    Ok(children)
}
