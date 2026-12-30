use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AgentSession, LEASE_SECONDS, Platform, claim, event};
use crate::{Error, Result, Store, groups};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListenerConfig {
    pub agent: String,
    pub workflow: Option<String>,
    pub platforms: Vec<Platform>,
    pub include_expired: bool,
}

pub struct ListenerStart {
    pub instance: String,
    pub created: bool,
}

fn validate(db: &Connection, config: &ListenerConfig) -> Result<()> {
    if config.agent.trim().is_empty() || config.agent.contains(['<', '>']) {
        return Err(Error::invalid("请填写有效的执行 Agent 名称"));
    }
    if let Some(id) = &config.workflow {
        let active: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM group_workflows_view
             WHERE id=? AND json_extract(body,'$.archivedAt') IS NULL)",
            [id],
            |row| row.get(0),
        )?;
        if !active {
            return Err(Error::Missing("当前项目组中没有此活动工作流".into()));
        }
    }
    Ok(())
}

// The same transaction selects, claims and records the attempt. Pausing,
// stopping or competing for a run cannot interleave those three operations.
fn candidate(tx: &Transaction, config: &ListenerConfig, owner: &str) -> Result<Option<String>> {
    let platforms = serde_json::to_string(&config.platforms)?;
    let mut query = tx.prepare(
        "SELECT r.id, coalesce(CASE WHEN r.phase<>'verify' THEN d.detail->>'$.agent' END,
             json_extract(r.route,'$.agent'),
             CASE WHEN r.phase='verify' THEN json_extract(r.input,'$.context.node.acceptance.reviewer') END,
             json_extract(r.input,'$.context.agent')),
             CASE WHEN r.phase<>'verify' THEN d.detail->>'$.provider' END
         FROM routed_runs r JOIN group_workflows_view w ON w.id=r.workflow
         LEFT JOIN run_delegations d ON d.run=r.id
         WHERE r.status IN ('queued','claimed') AND r.block_reason IS NULL
           AND (r.status='queued' OR (?1 AND r.lease_until<=unixepoch()))
           AND json_extract(w.body,'$.archivedAt') IS NULL
           AND NOT EXISTS(SELECT 1 FROM workflow_pauses p WHERE p.workflow=r.workflow)
           AND (?2 IS NULL OR r.workflow=?2)
           AND (?3='[]' OR r.platform IN (SELECT value FROM json_each(?3)))
           AND (r.route IS NULL OR json_extract(r.route,'$.mode')='listener')
           AND (r.phase='verify' OR r.source_policy IS NOT 'native-only')
           AND (r.phase='verify' OR d.run IS NULL OR d.detail->>'$.mode'='listener')
           AND NOT EXISTS(SELECT 1 FROM run_events e WHERE e.run=r.id
               AND e.generation=r.generation AND e.kind='handoff' AND e.agent=?4)
         ORDER BY r.rowid")?;
    let mut rows = query.query(params![
        config.include_expired,
        config.workflow,
        platforms,
        owner
    ])?;
    let key = super::agent_key(&config.agent);
    while let Some(row) = rows.next()? {
        let agent: String = row.get(1)?;
        if super::agent_key(&agent) == key {
            let id: String = row.get(0)?;
            let provider: Option<String> = row.get(2)?;
            if super::swarm::available(tx, &id, provider.as_deref().unwrap_or(&config.agent))?
                && super::resources::available(tx, &id)?
            {
                return Ok(Some(id));
            }
        }
    }
    Ok(None)
}

// Return an unread reservation without replacing the previous agent's handoff.
// Once a session has taken delivery, only its normal task commands own the lease.
fn release_unread(tx: &Transaction, instance: &str, reason: &str) -> Result<()> {
    let run: Option<String> = tx
        .query_row(
            "SELECT r.id FROM agent_listeners l JOIN runs r ON r.attempt=l.attempt
         WHERE l.instance=? AND l.session IS NULL AND r.status='claimed'",
            [instance],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(run) = run {
        event(tx, &run, "released", &json!({"reason":reason}))?;
        tx.execute(
            "UPDATE runs SET status='queued',agent=NULL,attempt=NULL,lease_until=NULL WHERE id=?",
            [run],
        )?;
    }
    Ok(())
}

fn stop(tx: &Transaction, instance: &str, reason: &str) -> Result<()> {
    release_unread(tx, instance, reason)?;
    tx.execute(
        "UPDATE agent_listeners SET stopped_reason=?,pid=NULL
         WHERE instance=? AND stopped_reason IS NULL",
        params![reason, instance],
    )?;
    Ok(())
}

fn listeners(db: &Connection, name: Option<&str>) -> Result<Vec<Value>> {
    let mut query = db.prepare(
        "SELECT l.name,l.group_id,l.config,l.pid,l.last_seen,l.stopped_reason,
            CASE WHEN l.stopped_reason IS NOT NULL THEN 'stopped'
                 WHEN l.last_seen<unixepoch()-30 THEN 'offline'
                 WHEN l.pid IS NULL THEN 'starting'
                 WHEN r.id IS NULL THEN 'listening'
                 WHEN r.lease_until<=unixepoch() THEN 'expired'
                 WHEN l.session IS NULL THEN 'claimed' ELSE 'working' END,
            r.id,r.platform,r.workflow,r.lease_until,
            l.session IS NOT NULL AND r.id IS NOT NULL AND r.lease_until>unixepoch()
         FROM agent_listeners l
         LEFT JOIN runs r ON r.attempt=l.attempt AND r.status='claimed'
         WHERE l.group_id=(SELECT id FROM selected_group) AND (?1 IS NULL OR l.name=?1)
         ORDER BY l.name",
    )?;
    let mut rows = query.query([name])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let config: ListenerConfig = serde_json::from_str(&row.get::<_, String>(2)?)?;
        result.push(json!({
            "name":row.get::<_,String>(0)?, "projectId":row.get::<_,String>(1)?,
            "config":config, "pid":row.get::<_,Option<u32>>(3)?, "lastSeen":row.get::<_,i64>(4)?,
            "reason":row.get::<_,Option<String>>(5)?, "status":row.get::<_,String>(6)?,
            "run":row.get::<_,Option<String>>(7)?, "platform":row.get::<_,Option<String>>(8)?,
            "workflow":row.get::<_,Option<String>>(9)?, "leaseUntil":row.get::<_,Option<i64>>(10)?,
            "delivered":row.get::<_,bool>(11)?
        }));
    }
    Ok(result)
}

fn status(db: &Connection, name: &str) -> Result<Value> {
    listeners(db, Some(name))?
        .pop()
        .ok_or_else(|| Error::Missing("当前项目组中没有此监听器".into()))
}

fn instance_for(db: &Connection, name: &str) -> Result<String> {
    db.query_row(
        "SELECT instance FROM agent_listeners
         WHERE group_id=(SELECT id FROM selected_group) AND name=?",
        [name],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| Error::Missing("当前项目组中没有此监听器".into()))
}

impl Store {
    pub fn listener_instance(&self, name: &str) -> Result<String> {
        instance_for(&self.0, name)
    }

    pub fn listener_status(&self, name: Option<&str>) -> Result<Value> {
        match name {
            Some(name) => status(&self.0, name),
            None => Ok(Value::Array(listeners(&self.0, None)?)),
        }
    }

    pub fn start_listener(
        &mut self,
        name: &str,
        mut config: ListenerConfig,
    ) -> Result<ListenerStart> {
        if name.trim().is_empty() || name.trim() != name || name.contains(['<', '>']) {
            return Err(Error::invalid("请填写有效的监听器名称"));
        }
        config.agent = config.agent.trim().to_owned();
        config.platforms.sort();
        config.platforms.dedup();
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let group = groups::selected(&tx)?;
        validate(&tx, &config)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT instance FROM agent_listeners WHERE group_id=? AND name=?",
                params![group, name],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(instance) = previous {
            let state = status(&tx, name)?;
            let same = state["config"] == json!(config);
            if !matches!(
                state["status"].as_str(),
                Some("stopped" | "offline" | "expired")
            ) {
                if !same {
                    return Err(Error::invalid("同名监听器已运行，请先停止后再更改配置"));
                }
                return Ok(ListenerStart {
                    instance,
                    created: false,
                });
            }
            if !same && state["delivered"] == true {
                return Err(Error::invalid("请先完成或交接原会话的任务"));
            }
            // Preserve a valid delivery across a restart. Expired attempts can
            // only return through the explicitly enabled reclaim path.
            if state["delivered"] != true {
                release_unread(&tx, &instance, "监听器重新启动")?;
                tx.execute(
                    "UPDATE agent_listeners SET attempt=NULL,session=NULL WHERE instance=?",
                    [&instance],
                )?;
            }
        }
        let instance = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO agent_listeners(group_id,name,instance,config) VALUES(?,?,?,?)
             ON CONFLICT(group_id,name) DO UPDATE SET instance=excluded.instance,
             config=excluded.config,pid=NULL,last_seen=unixepoch(),stopped_reason=NULL",
            params![group, name, instance, serde_json::to_string(&config)?],
        )?;
        tx.commit()?;
        Ok(ListenerStart {
            instance,
            created: true,
        })
    }

    pub fn stop_listener(&mut self, name: &str) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let instance = instance_for(&tx, name)?;
        stop(&tx, &instance, "已手动停止")?;
        let result = status(&tx, name)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn fail_listener(&mut self, instance: &str, reason: &str) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        stop(&tx, instance, reason)?;
        tx.commit()?;
        Ok(())
    }

    pub fn poll_listener(&mut self, instance: &str, pid: u32) -> Result<bool> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let entry: Option<(String, String)> = tx.query_row(
            "SELECT name,config FROM agent_listeners WHERE instance=? AND stopped_reason IS NULL
             AND (pid IS NULL OR pid=?)
             AND group_id=coalesce((SELECT id FROM group_scope),(SELECT id FROM selected_group))",
            params![instance, pid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        let Some((name, raw)) = entry else {
            return Ok(false);
        };
        groups::selected(&tx)?;
        let config: ListenerConfig = serde_json::from_str(&raw)?;
        validate(&tx, &config)?;
        tx.execute(
            "UPDATE agent_listeners SET last_seen=unixepoch(),pid=? WHERE instance=?
             AND (pid IS NULL OR last_seen<=unixepoch()-5)",
            params![pid, instance],
        )?;
        let current: Option<(bool, bool)> = tx
            .query_row(
                "SELECT r.lease_until<=unixepoch(), l.session IS NULL AND
                 EXISTS(SELECT 1 FROM workflow_pauses p WHERE p.workflow=r.workflow)
             FROM agent_listeners l JOIN runs r ON r.attempt=l.attempt
             WHERE l.instance=? AND r.status='claimed'",
                [instance],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match current {
            Some((true, _)) => {
                stop(&tx, instance, "任务租约过期，请检查会话后重启监听")?;
                tx.commit()?;
                return Ok(false);
            }
            Some((false, false)) => {
                tx.commit()?;
                return Ok(true);
            }
            Some((false, true)) => release_unread(&tx, instance, "工作流已暂停")?,
            None => {}
        }
        let owner = format!("{}@{name}", config.agent);
        if let Some(run) = candidate(&tx, &config, &owner)? {
            let lease = claim(&tx, &run, &owner, &config.agent)?;
            tx.execute(
                "UPDATE agent_listeners SET attempt=?,session=NULL WHERE instance=?",
                params![lease["attempt"].as_str(), instance],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn next_delivery(
        &mut self,
        name: &str,
        instance: &str,
        session: &str,
        expected_run: Option<&str>,
    ) -> Result<Option<Value>> {
        self.next_delivery_with_session(name, instance, session, expected_run, None)
    }

    pub fn next_delivery_with_session(
        &mut self,
        name: &str,
        instance: &str,
        session: &str,
        expected_run: Option<&str>,
        conversation: Option<&AgentSession>,
    ) -> Result<Option<Value>> {
        if session.trim().is_empty() {
            return Err(Error::invalid("请指定 Agent 会话 ID"));
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if instance_for(&tx, name)? != instance {
            return Err(Error::invalid("监听器已重新启动，请核对配置后重新接收"));
        }
        let state = status(&tx, name)?;
        match state["status"].as_str() {
            Some("starting" | "listening") => return Ok(None),
            Some("claimed" | "working") => {}
            _ => {
                return Err(Error::invalid(
                    "监听器已停止、离线或租约已过期，请查看 agent status",
                ));
            }
        }
        let run = state["run"].as_str().ok_or(Error::LostLease)?;
        if expected_run.is_some_and(|expected| expected != run) {
            return Err(Error::invalid("监听器当前领取的运行与指定运行不符"));
        }
        let consumer = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("devflow/{run}/{session}").as_bytes(),
        )
        .to_string();
        if state["delivered"] != true {
            let row = super::run_by_id(&tx, run)?;
            super::dispatch::check_session(&row, conversation)?;
            if row["phase"] == "verify"
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM run_events WHERE run=? AND kind='delivered'
                    AND json_extract(detail,'$.consumer')=?)",
                    params![run, consumer],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(Error::invalid("请在独立验收会话中用新的 --session 接手"));
            }
        }
        let updated = tx.execute(
            "UPDATE agent_listeners SET session=?1 WHERE instance=?2 AND (session IS NULL OR session=?1)
             AND (session IS NOT NULL OR NOT EXISTS(SELECT 1 FROM workflow_pauses WHERE workflow=?3))",
            params![session, instance, state["workflow"].as_str()],
        )?;
        if updated == 0 {
            if state["delivered"] == true {
                return Err(Error::Occupied);
            }
            return Ok(None);
        }
        // Give the actual consumer a full lease exactly once. Receiving the
        // same attempt again must not keep a stalled worker alive.
        if state["delivered"] != true {
            let renewed = tx.execute(
                "UPDATE runs SET lease_until=unixepoch()+? WHERE id=? AND lease_until>unixepoch()",
                params![LEASE_SECONDS, run],
            )?;
            if renewed != 1 {
                return Err(Error::LostLease);
            }
            event(
                &tx,
                run,
                "delivered",
                &json!({"listener":name,"consumer":consumer}),
            )?;
            if let Some(conversation) = conversation {
                conversation.record(&tx, run)?;
            }
        }
        let delivery = tx
            .query_row(
                "SELECT attempt,generation,agent,lease_until FROM runs
             WHERE id=? AND status='claimed' AND lease_until>unixepoch()",
                [run],
                |r| {
                    Ok(json!({
                        "run":run, "workflow":state["workflow"], "platform":state["platform"],
                        "projectId":state["projectId"], "name":name, "timedOut":false,
                        "attempt":r.get::<_,String>(0)?, "generation":r.get::<_,u64>(1)?,
                        "agent":r.get::<_,String>(2)?, "leaseUntil":r.get::<_,i64>(3)?
                    }))
                },
            )
            .optional()?
            .ok_or(Error::LostLease)?;
        let mut delivery = delivery;
        let row = super::run_by_id(&tx, run)?;
        if let Some(route) = row.get("execution") {
            delivery["execution"] = route.clone();
        }
        if row["phase"] != "verify"
            && let Some(assignment) = row.get("delegation")
        {
            delivery["delegation"] = assignment.clone();
        }
        tx.commit()?;
        Ok(Some(self.workspace_receipt(delivery)?))
    }
}
