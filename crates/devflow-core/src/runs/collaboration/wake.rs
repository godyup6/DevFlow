use super::{Mailbox, check_note, inbox, string};
use crate::{
    AgentSession, Error, Result, Store,
    storage::{persist, read_project},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

struct Route {
    binding: String,
    session: AgentSession,
}

#[derive(serde::Serialize, Deserialize)]
pub struct Wake {
    pub workflow: String,
    pub target: String,
    pub messages: Vec<Value>,
    pub session: AgentSession,
    pub binding: String,
    pub(in crate::runs) token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeReply {
    pub id: String,
    pub text: String,
}

// Only inherit a coordinator through live parents in the same project group.
// A delegated supervisor's session belongs to its current claim generation.
fn route(db: &Connection, workflow: &str, target: &str) -> Result<Option<Route>> {
    let mut current = workflow.to_owned();
    loop {
        let Some((parent, main)) = db
            .query_row(
                "SELECT body->>'$.parent.workflow',body->>'$.mainAgent' FROM group_workflows_view
             WHERE id=? AND body->>'$.archivedAt' IS NULL AND body->>'$.enhancement'='swarm'
               AND id NOT IN (SELECT workflow FROM workflow_pauses)",
                [&current],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let session = if !target.is_empty() {
            db.query_row(
                "SELECT e.detail FROM runs r JOIN run_events e ON e.run=r.id AND e.generation=r.generation
                 WHERE r.workflow=? AND r.id=? AND e.kind='session' AND r.status='claimed'
                   AND r.phase<>'verify' AND r.lease_until>unixepoch()
                 ORDER BY e.sequence DESC LIMIT 1",
                params![workflow,target], |r| r.get::<_,String>(0)
            ).optional()?
        } else {
            main
        };
        if let Some(raw) = session {
            return Ok(Some(Route {
                binding: current,
                session: serde_json::from_str(&raw)?,
            }));
        }
        if !target.is_empty() {
            return Ok(None);
        }
        let Some(next) = parent else { return Ok(None) };
        current = next;
    }
}

fn host_until(db: &Connection, session: &AgentSession) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce((SELECT expires FROM coordinator_hosts WHERE provider=? AND session=?),0)",
        params![session.provider, session.session_id],
        |r| r.get(0),
    )?)
}

pub(in crate::runs) fn can_coordinate(db: &Connection, workflow: &str) -> Result<bool> {
    Ok(route(db, workflow, "")?.is_some())
}

pub(super) fn require_host(
    db: &Connection,
    workflow: &str,
    actor: Option<&crate::SessionIdentity>,
) -> Result<()> {
    let dest = route(db, workflow, "")?.ok_or(Error::LostLease)?;
    let session = &dest.session;
    let actor = actor.ok_or(Error::LostLease)?;
    let matches:bool=db.query_row("SELECT unixepoch() < ?1 AND coalesce((SELECT host_scope FROM session_registry
        WHERE provider=?2 AND thread=?3 AND group_id=(SELECT group_id FROM workflows WHERE id=?4)),'local')=?5",
        params![host_until(db,session)?,session.provider,session.session_id,workflow,actor.scope],|r|r.get(0))?;
    if !matches || actor.provider != session.provider || actor.id != session.session_id {
        return Err(Error::LostLease);
    }
    Ok(())
}

fn supports_native(db: &Connection, session: &AgentSession) -> Result<bool> {
    Ok(db.prepare_cached(
        "SELECT 1 FROM coordinator_hosts WHERE provider=? AND session=? AND expires>unixepoch() AND native=1"
    )?.exists(params![session.provider, session.session_id])?)
}

pub(in crate::runs) fn native_provider(db: &Connection, workflow: &str) -> Result<Option<String>> {
    if let Some(dest) = route(db, workflow, "")?
        && supports_native(db, &dest.session)?
    {
        return Ok(Some(dest.session.provider));
    }
    Ok(None)
}

fn pending_request(
    db: &Connection,
    workflow: &str,
    target: &str,
) -> Result<Option<(String, Wake)>> {
    let request = db
        .query_row(
            "SELECT id,payload->>'$.wake' FROM session_requests
        WHERE workflow=? AND kind='coordinate' AND ended IS NULL AND payload->>'$.wake.target'=?",
            params![workflow, target],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    request
        .map(|(id, raw)| Ok((id, serde_json::from_str(&raw)?)))
        .transpose()
}

pub(in crate::runs) fn wake_status(db: &Connection, workflow: &str) -> Result<Vec<Value>> {
    let mut stmt = db.prepare_cached(
        "WITH pending AS (SELECT target,count(*) AS n FROM wake_queue WHERE workflow=?1 GROUP BY target)
         SELECT t.target,coalesce(p.n,0),coalesce(s.lease_until,0),coalesce(s.retry_at,0),
                s.error,s.result,unixepoch(),coalesce(s.failures,0)
         FROM (SELECT target FROM pending UNION SELECT target FROM wake_state WHERE workflow=?1
               UNION SELECT '') t
         LEFT JOIN pending p ON p.target=t.target
         LEFT JOIN wake_state s ON s.workflow=?1 AND s.target=t.target ORDER BY t.target")?;
    let mut rows = stmt.query([workflow])?;
    let mut reports = vec![];
    while let Some(row) = rows.next()? {
        let target: String = row.get(0)?;
        let pending: i64 = row.get(1)?;
        let lease: i64 = row.get(2)?;
        let retry: i64 = row.get(3)?;
        let now: i64 = row.get(6)?;
        let dest = route(db, workflow, &target)?;
        let online = match &dest {
            Some(route) => host_until(db, &route.session)?,
            None => 0,
        };
        let waiting = match pending_request(db, workflow, &target)? {
            Some((id, wake)) if wake.validate_batch(db).is_ok() => Some(id),
            _ => None,
        };
        let (status, until) = if pending == 0 {
            ("idle", 0)
        } else if dest.is_none() {
            ("inbox", 0)
        } else if online > now {
            ("host", online)
        } else if waiting.is_some() {
            ("session", 0)
        } else if lease > now {
            ("running", lease)
        } else if retry > now {
            ("retry", retry)
        } else {
            ("pending", 0)
        };
        let last: Option<String> = row.get(5)?;
        let native = target.is_empty()
            && match &dest {
                Some(dest) => supports_native(db, &dest.session)?,
                None => false,
            };
        reports.push(json!({
            "native":native,"requestId":waiting,
            "target":target,"pending":pending,"status":status,"waitSeconds":(until-now).max(0),
            "provider":dest.as_ref().map(|r|&r.session.provider),"binding":dest.as_ref().map(|r|&r.binding),
            "hostUntil":(online>now).then_some(online),"hostRemainingSeconds":(online-now).max(0),
            "failures":row.get::<_,u32>(7)?,
            "error":row.get::<_,Option<String>>(4)?,"last":last.map(|s|serde_json::from_str::<Value>(&s)).transpose()?
        }));
    }
    Ok(reports)
}

pub(in crate::runs) fn cancel_wakes(tx: &Transaction, workflow: &str) -> Result<()> {
    tx.execute(
        "UPDATE session_requests SET status='cancelled',ended=unixepoch(),updated=unixepoch()
         WHERE workflow=? AND kind='coordinate' AND ended IS NULL",
        [workflow],
    )?;
    tx.execute(
        "INSERT INTO wake_state(workflow,target,cursor)
         SELECT workflow,coalesce(recipient_run,''),max(sequence) FROM agent_messages
         WHERE workflow=? GROUP BY workflow,coalesce(recipient_run,'')
         ON CONFLICT(workflow,target) DO UPDATE SET cursor=excluded.cursor,
           token=NULL,lease_until=0,error=NULL,failures=0,retry_at=0",
        [workflow],
    )?;
    Ok(())
}

impl Store {
    pub fn swarm_host(
        &mut self,
        workflow: &str,
        session: &AgentSession,
        seconds: u32,
    ) -> Result<Value> {
        self.swarm_host_capabilities(workflow, session, seconds, false)
    }

    pub fn swarm_host_capabilities(
        &mut self,
        workflow: &str,
        session: &AgentSession,
        seconds: u32,
        native: bool,
    ) -> Result<Value> {
        if seconds > 300 {
            return Err(Error::invalid("在线登记最长 300 秒"));
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let dest = route(&tx, workflow, "")?
            .ok_or_else(|| Error::invalid("请先绑定工作流总 Agent 并恢复调度"))?;
        if dest.session.provider != session.provider
            || dest.session.session_id != session.session_id
        {
            return Err(Error::invalid("当前会话与总 Agent 绑定不一致"));
        }
        let expires = register_host(&tx, session, seconds, native)?;
        if seconds == 0 {
            tx.execute(
                "INSERT OR IGNORE INTO wake_changes SELECT id FROM group_workflows_view",
                [],
            )?;
        }
        tx.commit()?;
        Ok(
            json!({"workflow":workflow,"binding":dest.binding,"online":seconds>0,"expires":expires,
                "hostRemainingSeconds":seconds,"native":native && seconds>0}),
        )
    }

    // Expiration can happen while the app is offline, without a terminal event.
    pub fn recover_supervisors(&mut self) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let targets = tx.prepare(
            "SELECT DISTINCT m.recipient_run FROM agent_messages m JOIN runs p ON p.id=m.recipient_run
             WHERE m.acknowledged_at IS NULL AND m.body->>'$.kind' IN ('decision','conflict','blocked')
              AND (p.status IN ('cancelled','failed','accepted','rejected','stale','review')
                   OR p.lease_until<=unixepoch() OR p.block_reason IS NOT NULL)
              AND (NOT EXISTS(SELECT 1 FROM group_scope) OR m.workflow IN (SELECT id FROM group_workflows_view))"
        )?.query_map([],|r| r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for run in targets {
            inbox::escalate(&tx, &run)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn wake_candidates(&self, recover: bool) -> Result<Vec<String>> {
        if !recover
            && !self
                .0
                .prepare_cached("SELECT 1 FROM wake_changes")?
                .exists([])?
        {
            return Ok(vec![]);
        }
        let tx = self.0.unchecked_transaction()?;
        let candidates = tx.prepare(
            "SELECT DISTINCT q.workflow,q.target,w.group_id FROM wake_queue q
             JOIN workflows w ON w.id=q.workflow JOIN project_groups g ON g.id=w.group_id
             LEFT JOIN wake_state s ON s.workflow=q.workflow AND s.target=q.target
             WHERE (? OR q.workflow IN (SELECT workflow FROM wake_changes))
               AND (s.failures IS NULL OR s.failures<4 OR s.retry_at<=unixepoch())
               AND g.archived_at IS NULL
               AND (NOT EXISTS(SELECT 1 FROM group_scope) OR w.group_id IN (SELECT id FROM group_scope))
             ORDER BY q.workflow")?
            .query_map([recover], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut pending = vec![];
        for (id, target, group) in candidates {
            if pending.last() == Some(&id) {
                continue;
            }
            // This read transaction rolls back its temporary per-group selection.
            tx.execute("INSERT OR REPLACE INTO group_scope VALUES(1,?)", [group])?;
            if let Some((_, batch)) = pending_request(&tx, &id, &target)?
                && batch.validate_batch(&tx).is_ok()
            {
                continue;
            }
            if route(&tx, &id, &target)?.is_some() {
                pending.push(id);
            }
        }
        Ok(pending)
    }

    pub fn coordination(&self, workflow: &str) -> Result<Vec<Value>> {
        wake_status(&self.0, workflow)
    }

    pub fn retry_coordination(&self, workflow: &str) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE wake_state SET retry_at=0 WHERE workflow=? AND workflow IN (SELECT id FROM group_workflows_view)
             AND workflow NOT IN (SELECT workflow FROM workflow_pauses) AND lease_until<=unixepoch()",
             [workflow])?;
        if changed == 0 {
            return Err(Error::invalid("协调状态已更新，请刷新后查看"));
        }
        self.0
            .execute("INSERT OR IGNORE INTO wake_changes VALUES(?)", [workflow])?;
        Ok(())
    }

    pub fn wake_context(&self, wake: &Wake) -> Result<Value> {
        let mut status = self.swarm_status(&wake.binding)?;
        let tx = self.0.unchecked_transaction()?;
        wake.validate(&tx)?;
        if status["revision"] != crate::storage::revision(&tx)? {
            return Err(Error::Stale);
        }
        // Project files, adapter credentials, execution leases and raw transcripts
        // never belong in the coordination protocol.
        let mut evidence = tx.prepare_cached(
            "SELECT json_object('goal',coalesce(input->>'$.context.node.goal',input->>'$.context.node.name'),
              'requirements',input->>'$.context.node.requirements','materials',input->'$.context.node.materials',
              'instruction',input->>'$.instruction','solution',input->>'$.context.plan.description',
              'checks',input->'$.context.node.checks','summary',result->>'$.summary',
              'verification',result->>'$.verification.summary','next',result->>'$.next')
             FROM runs WHERE id=? AND workflow=?")?;
        for flow in status["workflows"].as_array_mut().ok_or(Error::Stale)? {
            let id = string(&flow["workflow"])?.to_owned();
            flow.as_object_mut()
                .ok_or(Error::Stale)?
                .remove("coordination");
            for node in flow["nodes"].as_array_mut().ok_or(Error::Stale)? {
                let Some(run) = node["run"]
                    .as_str()
                    .or(node["lastAttempt"]["run"].as_str())
                    .or(node["acceptedRun"].as_str())
                else {
                    continue;
                };
                if let Some(raw) = evidence
                    .query_row(params![run, id], |r| r.get::<_, String>(0))
                    .optional()?
                {
                    node["context"] = serde_json::from_str(&raw)?;
                }
            }
        }
        let mut unread = tx.prepare_cached(
            "SELECT json_set(body,'$.id',id,'$.run',run) FROM agent_messages
             WHERE workflow=? AND coalesce(recipient_run,'')=? AND acknowledged_at IS NULL
               AND body->>'$.kind'<>'progress' ORDER BY sequence DESC LIMIT 32",
        )?;
        let recent = unread
            .query_map(params![wake.workflow, wake.target], |r| {
                r.get::<_, String>(0)
            })?
            .map(|raw| Ok(serde_json::from_str(&raw?)?))
            .collect::<Result<Vec<Value>>>()?;
        Ok(
            json!({"workflow":wake.workflow,"supervisorRun":wake.target,"messages":wake.messages,
            "unread":recent,"status":status,"previousSummary":wake.session.summary}),
        )
    }

    pub fn claim_wake(
        &mut self,
        workflow: &str,
        target: &str,
        retry: bool,
    ) -> Result<Option<Wake>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(dest) = route(&tx, workflow, target)? else {
            return Ok(None);
        };
        if let Some((id, previous)) = pending_request(&tx, workflow, target)? {
            match previous.validate_batch(&tx) {
                Ok(()) => return Ok(None),
                Err(Error::LostLease) => {
                    tx.execute("UPDATE session_requests SET status='cancelled',ended=unixepoch(),updated=unixepoch() WHERE id=?",[id])?;
                }
                Err(e) => return Err(e),
            }
        }
        // A new node or a rerun can invalidate a delivery queued while offline.
        if target.is_empty() && tx.prepare_cached(
            "SELECT 1 FROM wake_queue WHERE workflow=? AND body->>'$.kind'='swarm_complete'"
        )?.exists([workflow])? && !crate::runs::tree::ready_for_delivery(&tx,&read_project(&tx)?.project,workflow)? {
            tx.execute("UPDATE agent_messages SET body=json_set(body,'$.superseded',json('true'))
                        WHERE workflow=? AND body->>'$.kind'='swarm_complete' AND acknowledged_at IS NULL",
                       [workflow])?;
            if !tx.prepare_cached("SELECT 1 FROM wake_queue WHERE workflow=? AND target=''")?.exists([workflow])? {
                tx.commit()?;
                return Ok(None);
            }
        }
        let token = Uuid::new_v4().to_string();
        let claimed=tx.execute(
            "INSERT INTO wake_state(workflow,target,token,lease_until)
             SELECT ?1,?2,?3,unixepoch()+45 WHERE ?4<=unixepoch()
             ON CONFLICT(workflow,target) DO UPDATE SET token=excluded.token,lease_until=excluded.lease_until
             WHERE lease_until<=unixepoch() AND (?5 OR retry_at<=unixepoch())",
            params![workflow,target,token,host_until(&tx,&dest.session)?,retry])?;
        if claimed == 0 {
            return Ok(None);
        }
        let messages = tx.prepare(
            "SELECT json_set(body,'$.id',id,'$.sequence',sequence,'$.run',run,'$.recipient',recipient,
                     '$.workflow',workflow,'$.createdAt',created_at) FROM wake_queue
             WHERE workflow=? AND target=? ORDER BY sequence LIMIT 32"
        )?
            .query_map(params![workflow,target],|r|r.get::<_,String>(0))?
            .map(|raw| Ok(serde_json::from_str(&raw?)?))
            .collect::<Result<Vec<Value>>>()?;
        if messages.is_empty() {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(Wake {
            workflow: workflow.into(),
            target: target.into(),
            session: dest.session,
            binding: dest.binding,
            token,
            messages,
        }))
    }

    pub fn renew_wake(&self, wake: &Wake) -> Result<()> {
        wake.validate(&self.0)?;
        let updated = self.0.execute(
            "UPDATE wake_state SET lease_until=unixepoch()+45 WHERE token=? AND lease_until>unixepoch()",
            [&wake.token])?;
        if updated == 0 {
            return Err(Error::LostLease);
        }
        Ok(())
    }

    pub fn defer_wake(&self, wake: &Wake, reason: Option<&str>) -> Result<()> {
        self.0.execute(
            "UPDATE wake_state SET token=NULL,lease_until=0,
             retry_at=unixepoch()+CASE WHEN ?1 IS NULL THEN 2 ELSE min(300,5 << min(6,failures)) END,
             failures=failures+(?1 IS NOT NULL),error=?1 WHERE token=?2",
            params![reason.map(|s|s.chars().take(1000).collect::<String>()),wake.token])?;
        Ok(())
    }

    pub fn finish_wake(
        &mut self,
        wake: &Wake,
        summary: &str,
        replies: &[WakeReply],
        replacement: Option<AgentSession>,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = complete(&tx, wake, summary, replies, replacement)?;
        tx.commit()?;
        Ok(result)
    }
}

pub(in crate::runs) fn complete(
    tx: &Transaction,
    wake: &Wake,
    summary: &str,
    replies: &[WakeReply],
    replacement: Option<AgentSession>,
) -> Result<Value> {
    wake.validate(tx)?;
    if wake.messages.iter().any(|m| m["kind"] == "swarm_complete")
        && !crate::runs::tree::ready_for_delivery(tx, &read_project(tx)?.project, &wake.workflow)?
    {
        return Err(Error::LostLease);
    }
    if summary.trim().is_empty() || summary.chars().count() > 16000 {
        return Err(Error::invalid("总 Agent 需提供 1 至 16000 字的处理摘要"));
    }
    let mut sent = vec![];
    let mut resumed = vec![];
    for reply in replies {
        check_note(&reply.text)?;
        let message = wake
            .messages
            .iter()
            .find(|m| {
                m["id"] == reply.id
                    && matches!(
                        m["kind"].as_str(),
                        Some("decision" | "conflict" | "recovery")
                    )
            })
            .ok_or_else(|| Error::invalid("只能回复本批次的决策、冲突和恢复请求"))?;
        if !tx
            .prepare_cached("SELECT 1 FROM wake_queue WHERE id=? AND sequence=? AND target=?")?
            .exists(params![reply.id, message["sequence"].as_u64(), wake.target])?
        {
            continue;
        }
        let address = Mailbox {
            workflow: wake.workflow.clone(),
            agent: string(&message["recipient"])?.into(),
        };
        if message["kind"] == "recovery" {
            if !wake.target.is_empty() {
                return Err(Error::LostLease);
            }
            if crate::runs::recovery::resolve(tx, message, Some(&reply.text))? {
                resumed.push(&reply.id);
            }
            address.confirm(tx, &reply.id, None)?;
        } else {
            address.confirm(tx, &reply.id, Some(&reply.text))?;
        }
        sent.push(&reply.id);
    }
    // A summary alone closes this request without authorizing another turn.
    for message in wake.messages.iter().filter(|m| m["kind"] == "recovery") {
        let id = string(&message["id"])?;
        if !sent.iter().any(|sent| sent.as_str() == id)
            && tx
                .prepare_cached("SELECT 1 FROM wake_queue WHERE id=? AND sequence=?")?
                .exists(params![id, message["sequence"].as_u64()])?
        {
            crate::runs::recovery::resolve(tx, message, None)?;
            Mailbox {
                workflow: wake.workflow.clone(),
                agent: "main".into(),
            }
            .confirm(tx, id, None)?;
        }
    }
    let through = wake
        .messages
        .last()
        .and_then(|m| m["sequence"].as_i64())
        .ok_or(Error::Stale)?;
    let result = json!({"summary":summary,"replied":sent,"resumed":resumed,"through":through,
            "messages":wake.messages.iter().map(|m|&m["id"]).collect::<Vec<_>>(),
            "takeover":replacement.is_some(),"provider":wake.session.provider,
            "sessionId":replacement.as_ref().unwrap_or(&wake.session).session_id});
    let updated=tx.execute(
            "UPDATE wake_state SET cursor=?1,token=NULL,lease_until=0,failures=0,retry_at=0,error=NULL,
                result=json_set(?2,'$.finishedAt',unixepoch()) WHERE token=?3 AND lease_until>unixepoch()",
            params![through,result.to_string(),wake.token])?;
    if updated != 1 {
        return Err(Error::LostLease);
    }
    if let Some(session) = replacement {
        session.resume_command()?;
        if session.provider != wake.session.provider
            || session.session_id == wake.session.session_id
            || session.cwd != wake.session.cwd
        {
            return Err(Error::invalid("请核对接管会话和工作目录"));
        }
        if wake.target.is_empty() {
            let mut state = read_project(tx)?;
            let flow = state
                .project
                .flows
                .iter_mut()
                .find(|f| f.draft.id == wake.binding)
                .ok_or(Error::Stale)?;
            flow.main_agent = Some(session);
            persist(
                tx,
                state.project,
                state.revision,
                "coordinator_takeover",
                None,
            )?;
        } else {
            session.record(tx, &wake.target)?;
        }
    }
    let source = wake.messages.last().ok_or(Error::Stale)?;
    super::event(tx, string(&source["run"])?, "coordinated", &result)?;
    Ok(result)
}

impl Wake {
    pub(in crate::runs) fn validate_batch(&self, db: &Connection) -> Result<()> {
        let dest = route(db, &self.workflow, &self.target)?.ok_or(Error::LostLease)?;
        let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
        if dest.binding != self.binding
            || dest.session != self.session
            || host_until(db, &self.session)? > now
        {
            return Err(Error::LostLease);
        }
        let mut live = db.prepare_cached(
            "SELECT 1 FROM wake_queue WHERE id=? AND sequence=? AND workflow=? AND target=?",
        )?;
        for message in &self.messages {
            if !live.exists(params![
                message["id"].as_str(),
                message["sequence"].as_i64(),
                self.workflow,
                self.target
            ])? {
                return Err(Error::LostLease);
            }
        }
        Ok(())
    }

    pub(in crate::runs) fn validate(&self, db: &Connection) -> Result<()> {
        let through = self
            .messages
            .last()
            .and_then(|m| m["sequence"].as_i64())
            .ok_or(Error::Stale)?;
        let live = db.prepare_cached(
            "SELECT 1 FROM wake_state WHERE workflow=?1 AND target=?2 AND token=?3 AND lease_until>unixepoch()
             AND EXISTS(SELECT 1 FROM wake_queue WHERE workflow=?1 AND target=?2 AND sequence<=?4)"
        )?.exists(params![self.workflow,self.target,self.token,through])?;
        let Some(dest) = route(db, &self.workflow, &self.target)? else {
            return Err(Error::LostLease);
        };
        let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
        if !live
            || dest.binding != self.binding
            || dest.session != self.session
            || host_until(db, &self.session)? > now
        {
            return Err(Error::LostLease);
        }
        Ok(())
    }
}

pub(in crate::runs) fn register_host(
    tx: &Transaction,
    session: &AgentSession,
    seconds: u32,
    native: bool,
) -> Result<i64> {
    Ok(tx.query_row(
        "INSERT INTO coordinator_hosts(provider,session,expires,native) VALUES(?,?,unixepoch()+?,?)
         ON CONFLICT(provider,session) DO UPDATE SET expires=excluded.expires,native=excluded.native RETURNING expires",
        params![session.provider, session.session_id, seconds, native && seconds>0],
        |r| r.get(0),
    )?)
}
