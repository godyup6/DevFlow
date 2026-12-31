//! Delivery receipts are independent of run leases and of the most recent canvas response.
use super::{
    AgentSession, SessionIdentity, Wake, WakeReply, collaboration::wake, event, run_by_id,
};
use crate::{Error, Result, Store, storage};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

fn field<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key].as_str().ok_or(Error::Stale)
}

pub(super) fn record(db: &Connection, id: &str) -> Result<Value> {
    read_record(db, id, true)
}

fn read_record(db: &Connection, id: &str, include_payload: bool) -> Result<Value> {
    let raw = db.query_row(
        "SELECT json_object('requestId',s.id,'workflow',s.workflow,'projectId',w.group_id,
          'nodeId',s.node,'runId',s.run,'kind',s.kind,'provider',s.provider,'transport',s.transport,
          'responseMode',s.response_mode,'hostScope',s.host_scope,'receivedAt',s.received_at,
          'wakeObservation',s.delivery->>'$.wakeObservation','noticeEvent',s.payload->>'$.notice.event',
          'threadId',s.thread,'turnId',s.turn,'revision',s.revision,
          'payload',json(CASE WHEN ?2 THEN s.payload ELSE json_object('session',s.payload->'$.session') END),
          'delivery',json(CASE WHEN s.received_at IS NOT NULL THEN json_remove(s.delivery,'$.warning','$.error') ELSE s.delivery END),'result',json(s.result),'createdAt',s.created,'updatedAt',s.updated,
          'endedAt',s.ended,'status',CASE
            WHEN s.ended IS NOT NULL THEN s.status
            WHEN s.kind='permission' AND s.status IN ('assisting','user','approved','paused') THEN s.status
            WHEN s.run IS NOT NULL AND s.status='running' THEN
              CASE WHEN r.lease_until>unixepoch() THEN 'running' ELSE 'reconcile' END
            WHEN s.status='created' THEN 'created'
            WHEN s.updated<=unixepoch()-coalesce(s.payload->>'$.timeout',3600)
                OR (s.status='sending' AND s.updated<unixepoch()-30) THEN 'reconcile'
            ELSE s.status END)
         FROM session_requests s JOIN group_workflows_view w ON w.id=s.workflow
         LEFT JOIN runs r ON r.id=s.run WHERE s.id=?1", params![id,include_payload],|row|row.get::<_,String>(0)
    ).optional()?.ok_or_else(||Error::Missing("当前项目组没有该会话请求".into()))?;
    Ok(serde_json::from_str(&raw)?)
}

// Serialize native tasks across project groups. A timed-out delivery remains
// reserved until explicitly reconciled. Older v16 deliveries can still finish.
fn occupied(db: &Connection, id: &str) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT 1 FROM session_requests s JOIN session_requests older
        ON older.thread=s.thread AND older.provider=s.provider
        AND (older.host_scope=s.host_scope OR older.host_scope='local' OR s.host_scope='local')
        WHERE s.id=? AND older.ended IS NULL AND older.id<>s.id
        AND s.kind IN ('develop','verify') AND older.kind IN ('develop','verify')
        AND ((s.status='created' AND (older.rowid<s.rowid OR older.status<>'created'))
             OR (s.status<>'created' AND older.status IN ('received','running')))",
        )?
        .exists([id])?)
}

pub(super) fn transport(provider: &str) -> Result<&'static str> {
    match provider {
        "codex" => Ok("codex_queue"),
        "claude" => Ok("claude_socket"),
        "antigravity" => Ok("antigravity_sidecar"),
        _ => Err(Error::invalid("该提供商尚未支持原会话投递")),
    }
}

pub(super) fn insert(
    tx: &Transaction,
    id: &str,
    workflow: &str,
    kind: &str,
    payload: &Value,
    run: Option<&Value>,
) -> Result<()> {
    let session: AgentSession = serde_json::from_value(payload["session"].clone())?;
    session.resume_command()?;
    if !super::session::valid_conversation(id) {
        return Err(Error::invalid("请检查请求 ID"));
    }
    let transport = transport(&session.provider)?;
    let inserted = tx.execute(
        "INSERT INTO session_requests(id,workflow,thread,kind,revision,payload,run,node,provider,transport,host_scope)
       SELECT ?1,id,?3,?4,?5,?6,?7,?8,?9,?10,coalesce((SELECT host_scope FROM session_registry
         WHERE group_id=group_workflows_view.group_id AND provider=?9 AND thread=?3),'local')
       FROM group_workflows_view WHERE id=?2 AND body->>'$.archivedAt' IS NULL
       ON CONFLICT(id) DO NOTHING",
        params![
            id,
            workflow,
            session.session_id,
            kind,
            storage::revision(tx)?,
            payload.to_string(),
            run.and_then(|v| v["run"].as_str()),
            run.and_then(|v| v["node"].as_str()), session.provider,transport
        ],
    )?;
    if inserted == 0 {
        let previous = record(tx, id)?;
        if previous["payload"] != *payload
            || previous["workflow"] != workflow
            || previous["kind"] != kind
        {
            return Err(Error::RequestMismatch);
        }
    }
    Ok(())
}

// Capture the destination at dispatch. A later rebind must never send a previous
// worker's report to a different desktop thread. Swarm has its own coordinator.
pub(super) fn record_dispatch(tx: &Transaction, run: &str, route: &Value) -> Result<()> {
    let mut assignment = route.clone();
    if route["mode"] == "cli" {
        let workflow: String =
            tx.query_row("SELECT workflow FROM runs WHERE id=?", [run], |r| r.get(0))?;
        if let Some(dest) = super::assistance::destination(tx, &workflow)? {
            assignment["assistance"] = dest;
        }
        let main:Option<(String,String,String)>=tx.query_row(
            "SELECT w.body->>'$.mainAgent.sessionId',w.body->>'$.mainAgent.provider',
                 coalesce((SELECT host_scope FROM session_registry WHERE group_id=w.group_id
                    AND thread=w.body->>'$.mainAgent.sessionId' AND provider=w.body->>'$.mainAgent.provider'),'local')
             FROM workflows w JOIN runs r ON r.workflow=w.id
             WHERE r.id=? AND r.input->>'$.instanceId' IS NULL AND w.body->>'$.archivedAt' IS NULL
             AND w.body->>'$.mainAgent.provider' IN ('codex','claude','antigravity') AND w.body->>'$.mainAgent.source'='desktop'",
             [run],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((thread, provider, scope)) = main {
            assignment["failureThread"] = json!(thread);
            assignment["noticeTransport"] = json!(transport(&provider)?);
            assignment["noticeProvider"] = json!(provider);
            assignment["noticeScope"] = json!(scope);
        }
    }
    event(tx, run, "dispatch", &assignment)
}

pub(super) fn enqueue_notice(
    tx: &Transaction,
    run: &str,
    event: &str,
    detail: &Value,
) -> Result<()> {
    insert_notice(tx, run, event, detail, false)?;
    Ok(())
}

fn insert_notice(
    tx: &Transaction,
    run: &str,
    event: &str,
    detail: &Value,
    manual: bool,
) -> Result<bool> {
    // Older configurations use attention for both reviews and interventions.
    let (kind, preference) = match event {
        "failed" => ("failure", "failed"),
        "accepted" => ("notice", "accepted"),
        "review" => ("notice", "review"),
        _ => ("notice", "intervention"),
    };
    let note = detail["reason"]
        .as_str()
        .or_else(|| detail["note"].as_str());
    // Use the owning group even when the desktop has switched projects.
    let inserted = tx.execute(
        "INSERT INTO session_requests(id,workflow,run,node,kind,provider,thread,transport,host_scope,revision,payload)
         SELECT ?1,w.id,r.id,r.node,?3,w.body->>'$.mainAgent.provider',r.route->>'$.failureThread',
                coalesce(r.route->>'$.noticeTransport','codex_queue'),coalesce(r.route->>'$.noticeScope','local'),
                (SELECT revision FROM project),json_object('session',w.body->'$.mainAgent',
                    'notice',json_object('event',?4,'generation',r.generation,'platform',r.platform,
                    'workflowName',w.body->>'$.name','nodeName',r.input->>'$.context.node.name','phase',r.phase,
                    'summary',substr(coalesce(?6,r.result->>'$.verification.summary',r.result->>'$.summary'),1,2000)))
         FROM routed_runs r JOIN workflows w ON w.id=r.workflow JOIN project_groups g ON g.id=w.group_id
         WHERE r.id=?2 AND r.route->>'$.mode'='cli'
           AND r.input->>'$.instanceId' IS NULL
           AND (?7 OR EXISTS(
             SELECT 1 FROM json_each(coalesce(
               json_extract(g.config,'$.agents.'||coalesce(r.route->>'$.noticeProvider','codex')||'.notifications'),
               json_array('failed','review')))
             WHERE value=?5 OR (value='attention' AND ?5 IN ('review','intervention'))))
           AND r.route->>'$.failureThread'=w.body->>'$.mainAgent.sessionId'
           AND w.body->>'$.mainAgent.source'='desktop' AND w.body->>'$.mainAgent.provider'=coalesce(r.route->>'$.noticeProvider','codex')
           AND g.archived_at IS NULL AND w.body->>'$.archivedAt' IS NULL
         ON CONFLICT DO NOTHING",
        params![uuid::Uuid::new_v4().to_string(),run,kind,event,preference,note,manual])?;
    Ok(inserted == 1)
}

pub(super) fn enqueue_task(tx: &Transaction, row: &Value, route: &Value) -> Result<()> {
    let kind = if row["phase"] == "verify" {
        "verify"
    } else {
        "develop"
    };
    let payload = json!({"session":{"provider":route["provider"],"source":"desktop","sessionId":route["sessionId"],
        "cwd":route["cwd"]},"phase":row["phase"],"agent":route["agent"],"timeout":route["timeoutSeconds"]});
    insert(
        tx,
        field(route, "requestId")?,
        field(row, "workflow")?,
        kind,
        &payload,
        Some(row),
    )
}

pub(super) fn check_task_claim(tx: &Transaction, row: &Value, id: &str) -> Result<()> {
    let bound = row["execution"]["mode"] == "session";
    let expected = tx
        .query_row(
            "SELECT run,status FROM session_requests WHERE id=? AND run IS NOT NULL",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if !bound && expected.is_none() {
        return Ok(());
    }
    if !bound
        || row["execution"]["requestId"] != id
        || !expected.is_some_and(|(run, status)| row["run"] == run && status == "received")
    {
        return Err(Error::invalid(
            "请在指定原会话先用 session claim 接收，再用同一请求 ID 领取任务",
        ));
    }
    Ok(())
}

pub(super) fn finish(
    tx: &Transaction,
    id: &str,
    answer: &Value,
    result: &Value,
    status: &str,
) -> Result<()> {
    if tx.execute("UPDATE session_requests SET answer=?,result=?,status=?,updated=unixepoch(),ended=unixepoch()
        WHERE id=? AND ended IS NULL",params![answer.to_string(),result.to_string(),status,id])?!=1{
        return Err(Error::Stale);
    }
    Ok(())
}

impl Store {
    pub fn enqueue_composer(
        &self,
        id: &str,
        workflow: &str,
        revision: u64,
        payload: &Value,
        resume_path: Option<&std::path::Path>,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        storage::check_revision(&tx, revision)?;
        if !tx
            .prepare_cached(
                "SELECT 1 FROM composer_replies c JOIN group_workflows_view w ON c.workflow=w.id
             WHERE c.workflow=? AND c.request_id=? AND w.body->>'$.mainAgent.sessionId'=? AND w.body->>'$.mainAgent.provider'=?",
            )?
            .exists(params![
                workflow,
                id,
                payload["session"]["sessionId"].as_str(),payload["session"]["provider"].as_str()
            ])?
        {
            return Err(Error::Stale);
        }
        insert(&tx, id, workflow, "compose", payload, None)?;
        if let Some(path) = resume_path {
            if tx.execute(
                "UPDATE session_requests SET transport='cli_resume',status='running',delivery=?
                WHERE id=? AND status='created'",
                params![json!({"cli":{"path":path}}).to_string(), id],
            )? != 1
            {
                return Err(Error::RequestMismatch);
            }
        } else {
            // The CLI rejected resume before starting a turn because another writer owns the thread.
            tx.execute("UPDATE session_requests SET transport='codex_queue',status='created',delivery='{}',updated=unixepoch()
                WHERE id=? AND transport='cli_resume' AND status='running'",[id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish_resume(&self, id: &str, workflow: &str, response: &Value) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        let mut reply = response.clone();
        reply
            .as_object_mut()
            .ok_or(Error::Stale)?
            .remove("operations");
        if tx.execute("UPDATE session_requests SET result=?,status='completed',ended=unixepoch(),updated=unixepoch()
            WHERE id=? AND workflow=? AND transport='cli_resume' AND status='running' AND thread=? AND provider=?",
            params![response.to_string(),id,workflow,response["session"]["sessionId"].as_str(),response["session"]["provider"].as_str()])?!=1
            || tx.execute("UPDATE composer_replies SET reply=?,request_id='' WHERE workflow=? AND request_id=?",
                params![reply.to_string(),workflow,id])?!=1 {return Err(Error::Stale);}
        tx.commit()?;
        Ok(())
    }

    pub fn fail_resume(&self, id: &str, workflow: &str, reason: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("UPDATE session_requests SET status='failed',ended=unixepoch(),updated=unixepoch(),
            delivery=json_set(delivery,'$.error',?) WHERE id=? AND workflow=? AND transport='cli_resume' AND ended IS NULL",
            params![reason,id,workflow])?;
        tx.execute("UPDATE composer_replies SET request_id='' WHERE workflow=? AND request_id=? AND workflow IN (SELECT id FROM group_workflows_view)",
            params![workflow,id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn enqueue_coordination(
        &self,
        id: &str,
        wake: &Wake,
        context: Value,
        timeout: u64,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        wake.validate(&tx)?;
        let payload =
            json!({"session":wake.session,"wake":wake,"context":context,"timeout":timeout});
        insert(&tx, id, &wake.workflow, "coordinate", &payload, None)?;
        // The durable request reserves this batch. No timer has to renew a worker lease.
        tx.execute(
            "UPDATE wake_state SET token=NULL,lease_until=0 WHERE token=?",
            [&wake.token],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// A session assignment retains its native identity for all CLI lease operations.
    pub fn check_task_thread(
        &self,
        owner: &super::Ownership,
        identity: Option<&SessionIdentity>,
    ) -> Result<()> {
        if self
            .0
            .prepare_cached("SELECT 1 FROM runner_workers WHERE attempt=?")?
            .exists([&owner.attempt])?
        {
            return Err(Error::invalid("CLI 任务的租约由后台执行器管理"));
        }
        if self
            .0
            .prepare_cached(
                "SELECT 1 FROM session_requests s JOIN runs r ON s.run=r.id
            WHERE s.kind IN ('develop','verify') AND s.ended IS NULL AND r.attempt=? AND r.generation=? AND (s.thread IS NOT ? OR s.provider IS NOT ? OR s.host_scope IS NOT ?)",
            )?
            .exists(params![owner.attempt, owner.generation, identity.map(|i| &i.id),identity.map(|i| &i.provider),identity.map(|i| &i.scope)])?
        {
            return Err(Error::invalid(
                "请在领取任务的原会话内更新进度和提交结果",
            ));
        }
        Ok(())
    }

    pub fn session_status(&self, id: &str) -> Result<Value> {
        let mut item = read_record(&self.0, id, false)?;
        item["session"] = item["payload"]["session"].clone();
        item.as_object_mut().unwrap().remove("payload");
        Ok(item)
    }

    pub fn session_inbox(&self, thread: Option<&str>) -> Result<Vec<Value>> {
        self.session_inbox_for(thread.map(SessionIdentity::from).as_ref())
    }

    pub fn session_inbox_for(&self, identity: Option<&SessionIdentity>) -> Result<Vec<Value>> {
        let mut query=self.0.prepare("SELECT s.id FROM session_requests s JOIN group_workflows_view w ON s.workflow=w.id
            WHERE (?1 IS NULL OR (s.thread=?1 AND s.provider=?2 AND s.host_scope=?3 AND s.response_mode='skill')) AND w.body->>'$.archivedAt' IS NULL
            AND (?1 IS NULL OR s.kind<>'permission' OR s.status NOT IN ('user','paused')) AND
            (s.ended IS NULL OR (?1 IS NULL AND s.id IN (SELECT id FROM pending_session_previews)))
            ORDER BY s.rowid")?;
        let ids = query.query_map(
            params![
                identity.map(|i| &i.id),
                identity.map(|i| &i.provider),
                identity.map(|i| &i.scope)
            ],
            |r| r.get::<_, String>(0),
        )?;
        ids.map(|id| self.session_status(&id?)).collect()
    }

    pub fn dismiss_session_preview(&self, id: &str) -> Result<()> {
        self.0.execute(
            "UPDATE session_requests SET dismissed=1 WHERE id=? AND kind='compose'
            AND ended IS NOT NULL AND workflow IN (SELECT id FROM group_workflows_view)",
            [id],
        )?;
        Ok(())
    }

    // A one-off notification for a run that already reached manual review.
    // Pin it to the original dispatch and reuse the per-generation receipt.
    pub fn request_review_notice(&mut self, run: &str) -> Result<String> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let generation: i64 = tx.query_row(
            "SELECT generation FROM runs WHERE id=? AND status='review' AND auto_submit IS NULL
              AND workflow IN (SELECT id FROM group_workflows_view WHERE body->>'$.archivedAt' IS NULL)",
            [run], |row| row.get(0)
        ).optional()?.ok_or_else(|| Error::invalid("请先核对任务是否仍在等待验收"))?;
        let inserted = insert_notice(&tx, run, "review", &Value::Null, true)?;
        let id: String = tx
            .query_row(
                "SELECT id FROM session_requests WHERE run=? AND kind='notice'
             AND payload->>'$.notice.event'='review' AND payload->>'$.notice.generation'=?
             AND status<>'cancelled'",
                params![run, generation],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::invalid("本次运行缺少匹配的桌面总会话，或通知已取消"))?;
        if inserted {
            event(
                &tx,
                run,
                "task_notice",
                &json!({"requestId":id,"status":"created","manual":true}),
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    // Retry only notification delivery. Preserve request/turn identity and never
    // reclaim a lease or race a sender whose outcome is still unknown.
    pub fn request_redelivery(&self, id: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        let changed=tx.execute("UPDATE session_requests SET status='created',updated=unixepoch(),delivery='{\"manualRedelivery\":true}'
            WHERE id=? AND ended IS NULL AND received_at IS NULL AND response_mode='skill'
            AND workflow IN (SELECT id FROM group_workflows_view WHERE body->>'$.archivedAt' IS NULL)
            AND (status IN ('queued','waiting','failed','reconcile') OR (status='sending' AND updated<unixepoch()-30)
            OR (status='created' AND json_type(delivery,'$.warning') IS NOT NULL))",[id])?;
        if changed != 1 {
            return Err(Error::invalid("请求已签收、已结束或正在投递，请先核对回执"));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn unsent_sessions(&self, min_age: u64) -> Result<Vec<(String, String)>> {
        let mut query=self.0.prepare("SELECT s.id,w.group_id FROM session_requests s
            JOIN workflows w ON s.workflow=w.id JOIN project_groups g ON g.id=w.group_id
            WHERE s.status='created' AND s.updated<=unixepoch()-? AND s.ended IS NULL
              AND g.archived_at IS NULL AND w.body->>'$.archivedAt' IS NULL
              AND (NOT EXISTS(SELECT 1 FROM group_scope) OR w.group_id IN (SELECT id FROM group_scope))
              AND (s.kind IN ('compose','notice','failure') OR s.workflow NOT IN (SELECT workflow FROM workflow_pauses)) ORDER BY s.rowid")?;
        let rows = query.query_map([min_age], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // A crashed sender is ambiguous. Only the first writer may execute the native queue command.
    pub fn start_delivery(&self, id: &str, metadata: &Value) -> Result<bool> {
        self.start_delivery_for(id, None, metadata)
    }

    // A permission ticket can move from the approver to another host while a
    // sender is probing the transport. Compare the target inside the write lock.
    pub fn start_delivery_for(
        &self,
        id: &str,
        expected: Option<&SessionIdentity>,
        metadata: &Value,
    ) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.0,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if occupied(&tx, id)? {
            return Ok(false);
        }
        let item = record(&tx, id)?;
        if let Some(identity) = expected {
            identity.verify(&item)?;
        }
        if item["kind"] == "permission" && item["status"] == "created" {
            super::assistance::check_pending(&tx, &item)?;
            // Coalesce automatic wakes only. Each ticket remains claimable
            // through the inbox. The worker retries unsent tickets on its own.
            if item["payload"]["awaitingSupervisor"] == true
                && item["delivery"]["manualRedelivery"] != true
                && tx.prepare_cached(
                    "SELECT 1 FROM session_requests s JOIN session_requests other
                       ON other.provider=s.provider AND other.thread=s.thread AND other.host_scope=s.host_scope
                     JOIN group_workflows_view w ON w.id=other.workflow
                     WHERE s.id=? AND other.id<>s.id AND other.ended IS NULL AND other.kind='permission'
                       AND w.group_id=(SELECT group_id FROM workflows WHERE id=s.workflow)
                       AND s.payload->>'$.deadline'>unixepoch()+600
                       AND other.payload->>'$.deadline'>unixepoch()
                       AND (other.status='assisting' OR (other.status IN ('sending','queued','waiting','received','approved')
                            AND other.updated>unixepoch()-90))"
                )?.exists([id])?
            {
                tx.execute("UPDATE session_requests SET delivery=json_set(delivery,'$.batched',json('true'))
                    WHERE id=? AND delivery->>'$.batched' IS NULL", [id])?;
                tx.commit()?;
                return Ok(false);
            }
        }
        if item["kind"] == "coordinate" && item["status"] == "created" {
            let wake: Wake = serde_json::from_value(item["payload"]["wake"].clone())?;
            wake.validate_batch(&tx)?;
        }
        let changed = tx.execute(
            "UPDATE session_requests SET status='sending',delivery=?,updated=unixepoch()
            WHERE id=? AND status='created' AND workflow IN (SELECT id FROM group_workflows_view)
            AND (kind IN ('compose','notice','failure') OR workflow NOT IN (SELECT workflow FROM workflow_pauses))",
            params![metadata.to_string(), id],
        )?;
        tx.commit()?;
        Ok(changed == 1)
    }

    pub fn defer_session(&self, id: &str, details: &Value) -> Result<Value> {
        let tx = Transaction::new_unchecked(&self.0, rusqlite::TransactionBehavior::Immediate)?;
        // Keep the scheduler's retry interval without resetting the user-visible
        // timer or appending an event on every offline probe.
        let item = record(&tx, id)?;
        if item["status"] != "created" || item["endedAt"].is_number() {
            tx.commit()?;
            return self.session_status(id);
        }
        tx.execute(
            "UPDATE session_requests SET delivery=json_set(json_patch(delivery,?1),'$.deferredAt',
              coalesce(delivery->>'$.deferredAt',unixepoch())),updated=unixepoch()
          WHERE id=?2 AND status='created' AND ended IS NULL",
            params![details.to_string(), id],
        )?;
        if item["kind"] == "permission" && item["delivery"]["warning"] != details["warning"] {
            event(
                &tx,
                field(&item, "runId")?,
                "assistance_delivery",
                &json!({"requestId":id,"status":"created","summary":details["warning"]}),
            )?;
        }
        tx.commit()?;
        self.session_status(id)
    }

    pub fn record_delivery(&self, id: &str, status: &str, details: &Value) -> Result<Value> {
        self.record_delivery_attempt(id, status, details, None)
    }

    pub fn record_delivery_attempt(
        &self,
        id: &str,
        status: &str,
        details: &Value,
        attempt: Option<&str>,
    ) -> Result<Value> {
        if !matches!(status, "queued" | "waiting" | "reconcile" | "failed") {
            return Err(Error::Stale);
        }
        let tx = self.0.unchecked_transaction()?;
        let updated=tx.execute(
            "UPDATE session_requests SET delivery=json_patch(delivery,?1),
              ended=CASE WHEN status='sending' AND ?2='failed' AND kind IN ('develop','verify') THEN unixepoch() ELSE ended END,
              status=CASE WHEN status='sending' THEN ?2 ELSE status END,
              updated=CASE WHEN status='sending' THEN unixepoch() ELSE updated END
            WHERE id=?3 AND workflow IN (SELECT id FROM group_workflows_view)
               AND (?4 IS NULL OR delivery->>'$.attempt'=?4)
               AND (kind<>'permission' OR (status='sending' AND ended IS NULL))",
            params![details.to_string(), status, id, attempt],
        )?;
        if updated == 0 {
            tx.commit()?;
            return self.session_status(id);
        }
        let item = record(&tx, id)?;
        if item["kind"] == "permission" && item["endedAt"].is_null() {
            event(
                &tx,
                field(&item, "runId")?,
                "assistance_delivery",
                &json!({"requestId":id,"status":status,"summary":details["error"].as_str().or(details["warning"].as_str()).unwrap_or("等待总 Agent 签收")}),
            )?;
        }
        if matches!(item["kind"].as_str(), Some("develop" | "verify"))
            && item["status"] == "failed"
            && item["endedAt"].is_number()
        {
            let run = field(&item, "runId")?;
            let report = json!({"status":"failed","summary":details["error"].as_str().unwrap_or("原会话投递失败")});
            if tx.execute(
                "UPDATE runs SET status='failed',result=?1 WHERE id=?2 AND status='queued'
               AND EXISTS(SELECT 1 FROM routed_runs WHERE id=?2 AND route->>'$.requestId'=?3)",
                params![report.to_string(), run, id],
            )? == 1
            {
                event(&tx, run, "failed", &report)?;
            }
        }
        tx.commit()?;
        self.session_status(id)
    }

    pub fn session_get(&self, id: &str, identity: impl Into<SessionIdentity>) -> Result<Value> {
        let mut item = record(&self.0, id)?;
        identity.into().verify(&item)?;
        if let Some(payload) = item["payload"].as_object_mut() {
            payload.remove("wake");
        }
        Ok(item)
    }

    pub fn session_claim(
        &mut self,
        id: &str,
        identity: impl Into<SessionIdentity>,
        turn: Option<&str>,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let item = record(&tx, id)?;
        identity.into().verify(&item)?;
        if occupied(&tx, id)? {
            return Err(Error::Occupied);
        }
        if item["responseMode"] != "skill"
            || item["endedAt"].is_number()
            || item["turnId"].as_str().is_some_and(|old| Some(old) != turn)
            || turn.is_some_and(|t| !super::session::valid_conversation(t))
        {
            return Err(Error::invalid("请求已结束或由其他轮次接手，请核对状态"));
        }
        if item["kind"] == "coordinate" {
            let wake: Wake = serde_json::from_value(item["payload"]["wake"].clone())?;
            wake.validate_batch(&tx)?;
        }
        if item["kind"] == "permission" {
            super::assistance::check_pending(&tx, &item)?;
            if !matches!(
                item["status"].as_str(),
                Some(
                    "created"
                        | "sending"
                        | "waiting"
                        | "queued"
                        | "reconcile"
                        | "received"
                        | "failed"
                )
            ) {
                return Err(Error::invalid("协助请求已由其他步骤接手，请核对权限状态"));
            }
        }
        if item["kind"] == "notice" {
            tx.execute(
                "UPDATE session_requests SET status='received',turn=?,received_at=unixepoch(),
                updated=unixepoch(),ended=unixepoch() WHERE id=? AND ended IS NULL",
                params![turn, id],
            )?;
            let receipt = record(&tx, id)?;
            tx.commit()?;
            return Ok(receipt);
        }
        if item["kind"] == "failure" {
            // A receipt closes the notification only. It cannot acquire a task lease.
            let run = field(&item, "runId")?;
            let info: String = tx.query_row(
                "SELECT json_object('workflowName',w.body->>'$.name','nodeName',r.input->>'$.context.node.name',
                   'platform',r.platform,'phase',r.phase,
                   'summary',substr(coalesce(r.result->>'$.verification.summary',r.result->>'$.summary'),1,2000),
                   'next',substr(coalesce(r.result->>'$.verification.next',r.result->>'$.next'),1,1000))
                 FROM runs r JOIN group_workflows_view w ON w.id=r.workflow
                 WHERE r.id=? AND r.status='failed' AND w.body->>'$.mainAgent.sessionId'=?",
                params![run,field(&item,"threadId")?], |r| r.get(0))?;
            tx.execute(
                "UPDATE session_requests SET status='received',turn=?,received_at=unixepoch(),
                updated=unixepoch(),ended=unixepoch() WHERE id=? AND ended IS NULL",
                params![turn, id],
            )?;
            let mut receipt = record(&tx, id)?;
            receipt["payload"]["failure"] = serde_json::from_str(&info)?;
            tx.commit()?;
            return Ok(receipt);
        }
        if let Some(run) = item["runId"]
            .as_str()
            .filter(|_| item["kind"] != "permission")
        {
            let row = run_by_id(&tx, run)?;
            if row["execution"]["requestId"] != id
                || row["workflowPaused"] == true
                || row["expired"] == true
            {
                return Err(Error::Stale);
            }
        }
        let accepted = tx.execute(
            "UPDATE session_requests SET status='received',turn=?,received_at=unixepoch(),updated=unixepoch()
            WHERE id=? AND status NOT IN ('received','running')",
            params![turn, id],
        )?;
        if accepted == 0 && item["turnId"].as_str() != turn {
            return Err(Error::RequestMismatch);
        }
        if accepted == 1 && item["kind"] == "permission" {
            event(
                &tx,
                field(&item, "runId")?,
                "assistance_received",
                &json!({"requestId":id,"summary":"总 Agent 已接收协助请求"}),
            )?;
        }
        let mut result = record(&tx, id)?;
        if let Some(payload) = result["payload"].as_object_mut() {
            payload.remove("wake");
        }
        result["replayed"] = json!(accepted == 0);
        tx.commit()?;
        Ok(result)
    }

    pub fn session_progress(
        &self,
        id: &str,
        identity: impl Into<SessionIdentity>,
        turn: Option<&str>,
    ) -> Result<Value> {
        let target = identity.into();
        if self.0.execute("UPDATE session_requests SET status='running',updated=unixepoch()
           WHERE id=? AND thread=? AND provider=? AND host_scope=? AND turn IS ? AND run IS NULL AND response_mode='skill' AND status IN ('received','running')
           AND workflow IN (SELECT id FROM group_workflows_view)",params![id,target.id,target.provider,target.scope,turn])?!=1{
            return Err(Error::invalid("请核对已接收的会话请求，开发和验收使用 task heartbeat"));
        }
        self.session_status(id)
    }

    pub fn session_reply(
        &mut self,
        id: &str,
        identity: impl Into<SessionIdentity>,
        turn: Option<&str>,
        answer: Value,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let item = record(&tx, id)?;
        identity.into().verify(&item)?;
        if item["turnId"].as_str() != turn {
            return Err(Error::RequestMismatch);
        }
        if item["responseMode"] != "skill" {
            return Err(Error::invalid("此请求由 CLI 续接进程回传"));
        }
        if item["kind"] == "permission" {
            return Err(Error::invalid(
                "请用 permission 处理决定，task assist-submit 提交前台证据",
            ));
        }
        if item["runId"].is_string() {
            return Err(Error::invalid("开发与验收结果请用 task submit 提交"));
        }
        if item["endedAt"].is_number() {
            if tx
                .prepare_cached("SELECT 1 FROM session_requests WHERE id=? AND answer=?")?
                .exists(params![id, answer.to_string()])?
            {
                return Ok(item["result"].clone());
            }
            return Err(Error::RequestMismatch);
        }
        if !tx
            .prepare_cached(
                "SELECT 1 FROM session_requests WHERE id=? AND status IN ('received','running')",
            )?
            .exists([id])?
        {
            return Err(Error::invalid("请先接收会话请求"));
        }
        let workflow = field(&item, "workflow")?;
        let result = if item["kind"] == "compose" {
            let reply = answer["reply"]
                .as_str()
                .filter(|s| !s.trim().is_empty() && s.chars().count() <= 64000)
                .ok_or_else(|| Error::invalid("请提供有效的 reply"))?;
            if !answer["operations"].is_null() {
                serde_json::from_value::<Vec<crate::author::Change>>(answer["operations"].clone())?;
            }
            if answer
                .as_object()
                .unwrap()
                .keys()
                .any(|k| !matches!(k.as_str(), "reply" | "operations"))
            {
                return Err(Error::invalid("编排回复仅支持 reply 和 operations"));
            }
            let session: AgentSession = serde_json::from_value(item["payload"]["session"].clone())?;
            let mut result = json!({"requestId":id,"workflow":workflow,"revision":item["revision"],"text":reply,
                "session":session,"resumeCommand":session.resume_command()?});
            let mut full = result.clone();
            full["operations"] = answer["operations"].clone();
            if item["revision"] != storage::revision(&tx)? && answer["operations"].is_array() {
                let (body, config): (String, String) = tx.query_row(
                    "SELECT body,config FROM group_workflows_view w JOIN selected_group g ON g.id=w.group_id WHERE w.id=?",
                    [workflow],
                    |row| Ok((row.get(0)?,row.get(1)?)),
                )?;
                let flow: crate::Workflow = serde_json::from_str(&body)?;
                if !flow.draft.matches_composer_canvas(
                    &item["payload"]["context"],
                    &serde_json::from_str(&config)?,
                ) {
                    full["stale"] = json!(true);
                    result["stale"] = json!(true);
                }
            }
            finish(&tx, id, &answer, &full, "completed")?;
            if tx.execute("UPDATE composer_replies SET request_id='',reply=? WHERE workflow=? AND request_id=?",
                params![result.to_string(),workflow,id])?!=1 {return Err(Error::Stale);}
            full
        } else {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Coordination {
                summary: String,
                #[serde(default)]
                replies: Vec<WakeReply>,
            }
            let response: Coordination = serde_json::from_value(answer.clone())?;
            let batch: Wake = serde_json::from_value(item["payload"]["wake"].clone())?;
            batch.validate_batch(&tx)?;
            if tx.execute(
                "UPDATE wake_state SET token=?,lease_until=unixepoch()+45
                 WHERE workflow=? AND target=? AND lease_until<=unixepoch()",
                params![batch.token, batch.workflow, batch.target],
            )? != 1
            {
                return Err(Error::LostLease);
            }
            let result = wake::complete(&tx, &batch, &response.summary, &response.replies, None)?;
            finish(&tx, id, &answer, &result, "completed")?;
            tx.execute("INSERT OR IGNORE INTO wake_changes VALUES(?)", [workflow])?;
            result
        };
        tx.commit()?;
        Ok(result)
    }

    pub fn cancel_session(&mut self, id: &str) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let item = record(&tx, id)?;
        if item["endedAt"].is_null() {
            if item["kind"] == "permission" {
                return Err(Error::invalid("请使用权限审批拒绝请求，或取消对应任务"));
            }
            let workflow = field(&item, "workflow")?;
            if let Some(run) = item["runId"]
                .as_str()
                .filter(|_| item["kind"] != "failure" && item["kind"] != "notice")
            {
                let row = run_by_id(&tx, run)?;
                if row["execution"]["requestId"] != id {
                    return Err(Error::Stale);
                }
                tx.execute("UPDATE runs SET status='cancelled',lease_until=NULL WHERE id=? AND status IN ('claimed','queued')",[run])?;
                event(&tx, run, "cancelled", &json!({"requestId":id}))?;
            } else if item["kind"] == "coordinate" {
                tx.execute(
                    "UPDATE wake_state SET retry_at=9223372036,error='已取消投递，可手动重新协调'
                    WHERE workflow=? AND target=?",
                    params![workflow, item["payload"]["wake"]["target"].as_str()],
                )?;
            } else if item["kind"] == "compose" {
                tx.execute(
                    "UPDATE composer_replies SET request_id='' WHERE workflow=? AND request_id=?",
                    params![workflow, id],
                )?;
            }
            tx.execute("UPDATE session_requests SET status='cancelled',updated=unixepoch(),ended=unixepoch()
                WHERE id=? AND ended IS NULL",[id])?;
        }
        tx.commit()?;
        self.session_status(id)
    }
}
