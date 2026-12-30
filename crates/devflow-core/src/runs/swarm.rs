use rusqlite::{Connection, Transaction, params};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Inputs, Scope, Start, agent_key};
use crate::{Error, Graph, ProjectConfig, Result, SourcePolicy, Store};

impl SourcePolicy {
    pub fn check_channel(self, request: &super::Execution) -> Result<()> {
        if self == Self::NativeOnly
            && (matches!(request.mode.as_str(), "cli" | "listener")
                || request.session_policy == "fixed")
        {
            return Err(Error::invalid(
                "仅原生子代理模式请使用智能选择或手动委派，不能指定独立执行渠道或固定会话",
            ));
        }
        Ok(())
    }
}

pub(super) fn check_source(row: &Value, native: bool) -> Result<()> {
    if row["phase"] == "verify" || !row["instanceId"].is_string() {
        if native {
            return Err(Error::invalid("仅 Swarm 开发与返工可委派原生子代理"));
        }
    } else if row["sourcePolicy"] == "native-only" && !native {
        return Err(Error::invalid(
            "仅允许原生子代理，请由宿主使用 agent delegate --source native 委派",
        ));
    } else if row["sourcePolicy"] == "independent-only" && native {
        return Err(Error::invalid("仅允许独立 Agent，请选择 independent 来源"));
    }
    Ok(())
}

pub(super) fn limits(graph: &Graph, config: &ProjectConfig) -> Value {
    json!({
        "maxConcurrency": graph.max_concurrency.unwrap_or(config.max_concurrency),
        "maxPerProvider": graph.max_per_provider.unwrap_or(config.max_per_provider)
    })
}

pub(super) fn create(
    tx: &Transaction,
    start: &Start,
    graph: &Graph,
    config: &ProjectConfig,
    source: &Inputs,
    draft: &Inputs,
    retry: Option<&str>,
) -> Result<String> {
    let advance = start.scope == Scope::Workflow && graph.mode != 0;
    if advance
        && start
            .execution
            .as_ref()
            .is_some_and(|e| e.session_policy == "fixed")
    {
        return Err(Error::invalid(
            "Swarm 自动调度需要独立会话，请选择智能或新建会话",
        ));
    }
    let first = start
        .targets
        .first()
        .map(|t| &t.platform)
        .or_else(|| start.workflow_platforms.first())
        .ok_or(Error::Stale)?;
    let definition = source.schedule(first)?;
    if !start.draft && definition != draft.schedule(first)? {
        return Err(Error::Stale);
    }
    if let Some(run) = retry {
        let prior: Option<String> = tx.query_row(
            "SELECT coalesce((SELECT detail->>'$.instanceId' FROM run_events
                WHERE run=runs.id AND kind='replanned' ORDER BY sequence DESC LIMIT 1),
                input->>'$.instanceId') FROM runs WHERE id=?",
            [run],
            |r| r.get(0),
        )?;
        if let Some(id) = prior {
            if frozen(tx, &id)? != definition {
                return Err(Error::Stale);
            }
            return Ok(id);
        }
    }
    let source_policy = graph.source_policy.unwrap_or(config.source_policy);
    if let Some(request) = &start.execution {
        source_policy.check_channel(request)?;
    }
    let id = Uuid::new_v4().to_string();
    let platforms: Vec<_> = graph
        .platforms
        .iter()
        .filter(|p| {
            start.workflow_platforms.contains(p) || start.targets.iter().any(|t| t.platform == **p)
        })
        .collect();
    let settings = json!({
        "mode":graph.mode, "scope":start.scope, "limits":limits(graph, config),
        "sourcePolicy":source_policy,
        "source":if start.draft {"draft"} else {"release"}, "revision":start.revision,
        "targets":start.targets,"workflowPlatforms":platforms,
        "execution":start.execution
    });
    tx.execute(
        "INSERT INTO workflow_instances(id,workflow,settings,definition) VALUES(?,?,?,?)",
        params![id, graph.id, settings.to_string(), definition.to_string()],
    )?;
    Ok(id)
}

pub(super) fn frozen(tx: &Transaction, id: &str) -> Result<Value> {
    let raw: String = tx.query_row(
        "SELECT definition FROM workflow_instances WHERE id=?",
        [id],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&raw)?)
}

pub(super) fn provider_key(agent: &str) -> String {
    agent_key(agent.split('@').next().unwrap_or(agent))
}

// Count live leases across all instances of this workflow. The caller holds the
// same write transaction through the update and the claimed event.
pub(super) fn available(db: &Connection, run: &str, provider: &str) -> Result<bool> {
    let limits: Option<String> = db.query_row(
        "SELECT json_extract(i.settings,'$.limits') FROM runs r
         LEFT JOIN workflow_instances i ON i.id=json_extract(r.input,'$.instanceId')
         WHERE r.id=?",
        [run],
        |r| r.get(0),
    )?;
    let Some(raw) = limits else { return Ok(true) };
    let limits: Value = serde_json::from_str(&raw)?;
    let (total, same): (u64, u64) = db.query_row(
        "SELECT count(*),count(*) FILTER (WHERE
            (SELECT json_extract(e.detail,'$.provider') FROM run_events e
             WHERE e.run=r.id AND e.kind='claimed' AND e.generation=r.generation
             ORDER BY e.sequence DESC LIMIT 1)=?2)
         FROM runs r WHERE r.workflow=(SELECT workflow FROM runs WHERE id=?1)
         AND r.status='claimed' AND r.lease_until>unixepoch() AND r.id<>?1
         AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=r.id)",
        params![run, provider_key(provider)],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(
        total < limits["maxConcurrency"].as_u64().ok_or(Error::Stale)?
            && same < limits["maxPerProvider"].as_u64().ok_or(Error::Stale)?,
    )
}

impl Store {
    pub fn native_provider(&self, workflow: &str) -> Result<Option<String>> {
        super::collaboration::native_provider(&self.0, workflow)
    }

    /// A cheap preflight before spawning a provider probe. Claim rechecks under the write lock.
    pub fn capacity_available(&self, run: &str, provider: &str) -> Result<bool> {
        available(&self.0, run, provider)
    }

    pub fn workflow_instances(&self, workflow: &str, instance: Option<&str>) -> Result<Value> {
        let mut query = self.0.prepare(
            "SELECT i.id,i.created_at,i.settings,
             (SELECT json_group_array(json_object(
              'run',r.id,'node',r.node,'platform',r.platform,'plan',r.plan,
              'status',CASE WHEN r.status='queued' AND r.input->>'$.context.waitingForSubflow' IS NOT NULL THEN 'waiting'
                         WHEN r.block_reason IS NOT NULL AND r.status='queued' THEN 'blocked'
                         WHEN r.status='claimed' AND (r.lease_until<=unixepoch() OR EXISTS(
                              SELECT 1 FROM invalid_proxy_leases WHERE run=r.id)) THEN 'expired'
                         ELSE r.status END,
              'delegation',json((SELECT detail FROM current_delegations WHERE run=r.id)),
              'nodeName',json_extract(r.input,'$.context.node.name'),
              'agent',r.agent,'phase',r.phase,'waiting',EXISTS(SELECT 1 FROM instance_waits WHERE run=r.id)
                OR (r.status='queued' AND r.input->>'$.context.waitingForSubflow' IS NOT NULL),
              'retryOf',json_extract(r.input,'$.retryOf')) ORDER BY r.rowid)
              FROM runs r WHERE r.workflow=i.workflow AND json_extract(r.input,'$.instanceId')=i.id)
             FROM workflow_instances i JOIN group_workflows_view w ON w.id=i.workflow
             WHERE i.workflow=?1 AND (?2 IS NULL OR i.id=?2) ORDER BY i.rowid DESC")?;
        let mut rows = query.query(params![workflow, instance])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let mut entry: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            if entry["sourcePolicy"].is_null() {
                entry["sourcePolicy"] = json!(SourcePolicy::Smart);
            }
            entry["instanceId"] = json!(row.get::<_, String>(0)?);
            entry["createdAt"] = json!(row.get::<_, i64>(1)?);
            entry["runs"] = serde_json::from_str(&row.get::<_, String>(3)?)?;
            let mut counts = std::collections::BTreeMap::new();
            for task in entry["runs"].as_array().ok_or(Error::Stale)? {
                *counts
                    .entry(task["status"].as_str().ok_or(Error::Stale)?)
                    .or_insert(0) += 1;
            }
            entry["counts"] = json!(counts);
            entries.push(entry);
        }
        if instance.is_some() && entries.is_empty() {
            return Err(Error::Missing("工作流执行实例不存在".into()));
        }
        Ok(json!({"workflow":workflow,"instances":entries}))
    }
}
