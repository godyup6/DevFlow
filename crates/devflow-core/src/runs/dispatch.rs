use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Action, Ownership, claim, event, run_by_id, task};
use crate::{Error, Result, Store};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Execution {
    pub mode: String,
    pub provider: Option<String>,
    pub session_policy: String,
    pub session_id: Option<String>,
}

pub fn agent_key(agent: &str) -> String {
    let key = agent.trim().to_ascii_lowercase();
    match key.as_str() {
        "claude code" => "claude".into(),
        "agy" => "antigravity".into(),
        _ => key,
    }
}

impl Execution {
    pub fn validate_agent(&self, preferred: &str) -> Result<()> {
        self.validate_parameters()?;
        if self.session_policy != "fixed" {
            return Ok(());
        }
        let key = agent_key(preferred);
        match self.provider.as_deref().unwrap_or(&key) {
            "codex" | "claude"
                if self
                    .session_id
                    .as_deref()
                    .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok()) =>
            {
                Ok(())
            }
            "codex" | "claude" => Err(Error::invalid("请输入原生会话 UUID")),
            "antigravity" | "custom" => Ok(()),
            _ => Err(Error::invalid("请指定支持固定会话的 Agent")),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(provider) = &self.provider {
            self.validate_agent(provider)
        } else {
            self.validate_parameters()
        }
    }

    fn validate_parameters(&self) -> Result<()> {
        if self.mode == "session"
            && (self.session_policy != "fixed"
                || !matches!(
                    self.provider.as_deref(),
                    Some("codex" | "claude" | "antigravity")
                ))
        {
            return Err(Error::invalid("请选择支持原会话的提供商并固定会话 ID"));
        }
        if !matches!(
            self.mode.as_str(),
            "smart" | "cli" | "listener" | "manual" | "session"
        ) || !matches!(
            self.session_policy.as_str(),
            "smart" | "new" | "upstream" | "fixed" | "context"
        ) {
            return Err(Error::invalid("未知执行方式或会话策略"));
        }
        if self
            .provider
            .as_deref()
            .is_some_and(|p| !matches!(p, "codex" | "claude" | "antigravity" | "custom"))
        {
            return Err(Error::invalid("未知 Agent"));
        }
        match (&self.session_id, self.session_policy.as_str()) {
            (Some(id), "fixed") if super::session::valid_conversation(id) => (),
            (None, "fixed") | (Some(_), _) => {
                return Err(Error::invalid("仅固定会话需要有效的原生会话 ID"));
            }
            _ => (),
        }
        Ok(())
    }
}

pub(super) fn check_session(row: &Value, session: Option<&super::AgentSession>) -> Result<()> {
    let route = &row["execution"];
    if row["phase"] != "verify"
        && let Some(provider) = row["delegation"]["provider"].as_str()
        && session.is_some_and(|s| s.provider != provider)
    {
        return Err(Error::invalid("会话提供商与当前委派不符"));
    }
    if row["phase"] == "verify" {
        let expected = agent_key(row["preferredAgent"].as_str().ok_or(Error::Stale)?);
        let mut prior = row["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| {
                s["provider"] == expected
                    && (row["status"] != "claimed"
                        || row["expired"] == true
                        || s["generation"] != row["generation"])
            });
        if session.is_some_and(|s| s.provider != expected)
            || prior.any(|s| session.is_none_or(|current| s["sessionId"] == current.session_id))
        {
            return Err(Error::invalid(
                "请在指定验收 Agent 的独立新会话中执行，并提供会话 ID",
            ));
        }
    }
    if route["request"]["sessionPolicy"] == "fixed"
        && !session.is_some_and(|s| {
            route["request"]["sessionId"] == s.session_id && route["provider"] == s.provider
        })
    {
        return Err(Error::invalid(
            "请从指定的原生会话接手并传入 --provider 和 --session-id",
        ));
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Transfer {
    pub owner: Ownership,
    pub summary: String,
    pub next: String,
}

impl Store {
    /// Fence a slow capability probe against a competing claim, cancellation or transfer.
    pub fn dispatch(
        &mut self,
        run: &str,
        sequence: u64,
        route: &Value,
        transfer: Option<Transfer>,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = run_by_id(&tx, run)?;
        if row["sequence"] != sequence || row["workflowPaused"] == true {
            return Err(Error::invalid("任务状态已更新或工作流暂停，请刷新后重试"));
        }
        super::collaboration::check_dispatch(&row, route)?;
        super::swarm::check_source(&row, route["mode"] == "native")?;
        if let Some(t) = transfer {
            if row["attempt"] != t.owner.attempt || row["generation"] != t.owner.generation {
                return Err(Error::LostLease);
            }
            if row["execution"]["mode"] == "cli" {
                return Err(Error::invalid("请先取消正在执行的 CLI 任务，再重试"));
            }
            task(
                &tx,
                &t.owner,
                Action::Handoff(
                    json!({"reportVersion":super::REPORT_VERSION,"summary":t.summary,"next":t.next}),
                ),
            )?;
        } else if row["status"] != "queued"
            && row["expired"] != true
            && !row["pendingListener"].is_string()
        {
            return Err(Error::Occupied);
        }
        if row["pendingListener"].is_string() {
            event(
                &tx,
                run,
                "released",
                &json!({"reason":"已重新分配，退回未交付任务"}),
            )?;
            tx.execute("UPDATE agent_listeners SET attempt=NULL, session=NULL WHERE attempt=? AND session IS NULL",[row["attempt"].as_str()])?;
            tx.execute("UPDATE runs SET status='queued',agent=NULL,attempt=NULL,lease_until=NULL WHERE id=?",[run])?;
        }
        let agent = route["agent"]
            .as_str()
            .ok_or_else(|| Error::invalid("缺少 Agent"))?;
        super::acceptance::require_reviewer(&row, agent)?;
        if route["mode"] == "session" {
            let mut candidate = row.clone();
            candidate["execution"] = route.clone();
            let session: super::AgentSession = serde_json::from_value(
                json!({"provider":route["provider"],"sessionId":route["sessionId"],"source":"desktop","cwd":route["cwd"]}),
            )?;
            session.resume_command()?;
            check_session(&candidate, Some(&session))?;
        } else if row["phase"] == "verify" && route["sessionId"].is_string() {
            return Err(Error::invalid("验收任务需要新建独立会话"));
        }
        let receipt = match route["mode"].as_str() {
            Some("cli") => {
                let provider = route["provider"].as_str().unwrap_or(agent);
                let mut receipt = claim(&tx, run, &format!("{agent}@CLI"), provider)?;
                if row["instanceId"].is_string() && super::resources::workflow_busy(&tx, &row)? {
                    return Err(Error::Occupied);
                }
                receipt["status"] = json!("claimed");
                receipt
            }
            Some("manual" | "listener" | "native" | "session") => {
                tx.execute("UPDATE runs SET status='queued',agent=NULL,attempt=NULL,lease_until=NULL,progress=NULL WHERE id=?", [run])?;
                json!({"run":run,"status":"queued"})
            }
            _ => return Err(Error::invalid("未知调度方式")),
        };
        super::requests::record_dispatch(&tx, run, route)?;
        if route["mode"] == "session" {
            super::requests::enqueue_task(&tx, &row, route)?;
        }
        tx.commit()?;
        Ok(receipt)
    }

    // Only fail the original assignment. A pause, cancellation or concurrent
    // transfer supersedes a slow probe and must win the race.
    pub fn fail_pending(
        &mut self,
        run: &str,
        sequence: u64,
        reason: &str,
    ) -> Result<Option<Value>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = run_by_id(&tx, run)?;
        if row["sequence"] != sequence
            || row["workflowPaused"] == true
            || row["status"] != "queued"
            || row["execution"]["mode"] != "pending"
        {
            return Ok(None);
        }
        let mut route = row["execution"].clone();
        route["mode"] = route["request"]["mode"].clone();
        route["dispatchError"] = json!(reason);
        let result =
            json!({"reportVersion":super::REPORT_VERSION,"status":"failed","summary":reason});
        tx.execute(
            "UPDATE runs SET status='failed',result=? WHERE id=?",
            params![result.to_string(), run],
        )?;
        super::requests::record_dispatch(&tx, run, &route)?;
        event(&tx, run, "failed", &result)?;
        tx.commit()?;
        Ok(Some(route))
    }

    pub fn pending_dispatches(&self, min_age: u64) -> Result<Vec<Value>> {
        self.pending_queue(min_age, None)
    }

    pub fn pending_queue(&self, min_age: u64, released: Option<&str>) -> Result<Vec<Value>> {
        let mut query = self.0.prepare(
            "SELECT r.id,w.group_id,r.route->>'$.mode' FROM routed_runs r JOIN workflows w ON w.id=r.workflow
             JOIN project_groups g ON g.id=w.group_id
             WHERE g.archived_at IS NULL AND json_extract(w.body,'$.archivedAt') IS NULL
             AND (NOT EXISTS(SELECT 1 FROM group_scope) OR g.id=(SELECT id FROM group_scope))
             AND r.status='queued' AND r.block_reason IS NULL AND r.created_at<=unixepoch()-?
             AND (?2 IS NULL OR (json_extract(r.input,'$.instanceId') IS NOT NULL
                  AND r.workflow=(SELECT workflow FROM runs WHERE id=?2)))
             AND (json_extract(r.route,'$.mode')='pending'
               OR (r.route->>'$.mode'='native' AND r.route->>'$.request.mode'='smart'
                   AND r.source_policy<>'native-only'))
             AND NOT EXISTS(SELECT 1 FROM workflow_pauses WHERE workflow=r.workflow)
             ORDER BY r.rowid",
        )?;
        let rows = query.query_map(params![min_age,released], |row| {
            let mut item = json!({"run":row.get::<_,String>(0)?,"projectId":row.get::<_,String>(1)?,"status":"queued"});
            if row.get::<_,String>(2)? == "native" {
                item["recheckNative"] = json!(true);
            }
            Ok(item)
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn owns_run(&self, run: &str, owner: &Ownership) -> Result<bool> {
        owns_run(&self.0, run, owner)
    }
}

pub(super) fn owns_run(db: &Connection, run: &str, owner: &Ownership) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id=? AND attempt=? AND generation=?
         AND status='claimed' AND lease_until>unixepoch()
         AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=runs.id))",
        params![run, owner.attempt, owner.generation],
        |row| row.get(0),
    )?)
}
