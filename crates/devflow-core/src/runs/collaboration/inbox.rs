use super::{check_note, string, valid_name};
use crate::{Error, Result, Store};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Serialize)]
pub struct Mailbox {
    pub workflow: String,
    pub agent: String,
}

pub(super) fn deliver(
    tx: &Transaction,
    run: &str,
    recipient: &str,
    target: Option<&str>,
    mut body: Value,
) -> Result<Value> {
    let (workflow, node, platform, instance): (String, String, String, String) = tx.query_row(
        "SELECT workflow,node,platform,input->>'$.instanceId' FROM runs WHERE id=?",
        [run],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    body["node"] = json!(node);
    body["platform"] = json!(platform);
    body["instanceId"] = json!(instance);
    body["sourceWorkflow"] = json!(workflow);
    let address = Mailbox {
        workflow,
        agent: recipient.to_owned(),
    };
    insert(tx, run, &address, target, body)
}

// A finished supervisor cannot answer pending requests from its children.
pub(super) fn escalate(tx: &Transaction, run: &str) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO agent_messages(id,workflow,run,recipient,body,created_at)
         SELECT id,workflow,run,'main',body,created_at FROM agent_messages
         WHERE recipient_run=? AND acknowledged_at IS NULL
           AND body->>'$.kind' IN ('decision','conflict','blocked') ORDER BY sequence",
        [run],
    )?;
    Ok(())
}

// Preserve message IDs, but issue new cursor positions for the new recipient.
// Otherwise a receiver that already paged past these messages could miss them.
pub(super) fn transfer(tx: &Transaction, run: &str, agent: &str) -> Result<()> {
    tx.execute(
        "UPDATE agent_messages SET acknowledged_at=unixepoch()
         WHERE recipient_run=? AND acknowledged_at IS NULL AND body->>'$.kind'='assigned'",
        [run],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO agent_messages(id,workflow,run,recipient,recipient_run,body,created_at)
         SELECT id,workflow,run,?1,recipient_run,body,created_at FROM agent_messages
         WHERE recipient_run=?2 AND recipient<>?1 AND acknowledged_at IS NULL ORDER BY sequence",
        params![agent,run],
    )?;
    Ok(())
}

pub(super) fn insert(
    tx: &Transaction,
    run: &str,
    address: &Mailbox,
    target: Option<&str>,
    mut body: Value,
) -> Result<Value> {
    let id = Uuid::new_v4().to_string();
    let (sequence, created): (u64, u64) = tx.query_row(
        "INSERT INTO agent_messages(id,workflow,run,recipient,recipient_run,body)
         VALUES(?,?,?,?,?,?) RETURNING sequence,created_at",
        params![
            id,
            address.workflow,
            run,
            address.agent,
            target,
            body.to_string()
        ],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    body["id"] = json!(id);
    body["sequence"] = json!(sequence);
    body["createdAt"] = json!(created);
    body["run"] = json!(run);
    body["workflow"] = json!(address.workflow);
    body["recipient"] = json!(address.agent);
    body["recipientRun"] = json!(target);
    Ok(body)
}

fn messages(
    db: &Connection,
    address: Option<&Mailbox>,
    run: Option<&str>,
    after: u64,
    all: bool,
    limit: u32,
) -> Result<Vec<Value>> {
    let filter = if address.is_some() {
        "workflow=?3 AND recipient=?4 AND (?5 IS NULL OR recipient_run=?5 OR run=?5)"
    } else {
        "recipient_run=?5"
    };
    let mut stmt = db.prepare_cached(&format!(
        "SELECT json_set(body,'$.id',id,'$.sequence',sequence,'$.workflow',workflow,'$.run',run,
          '$.recipient',recipient,'$.recipientRun',recipient_run,'$.createdAt',created_at,
          '$.acknowledgedAt',acknowledged_at)
         FROM agent_messages WHERE sequence>?1 AND (?2 OR acknowledged_at IS NULL)
           AND {filter}
         ORDER BY sequence LIMIT ?6",
    ))?;
    let mut rows = stmt.query(params![
        after,
        all,
        address.map(|a| &a.workflow),
        address.map(|a| &a.agent),
        run,
        limit
    ])?;
    let mut entries = vec![];
    while let Some(row) = rows.next()? {
        entries.push(serde_json::from_str(&row.get::<_, String>(0)?)?);
    }
    Ok(entries)
}

pub(in crate::runs) fn run_inbox(db: &Connection, run: &str, row: &Value) -> Result<Vec<Value>> {
    if !row["instanceId"].is_string() {
        return Ok(vec![]);
    }
    if row["phase"] == "verify" {
        let reviewer = Mailbox {
            workflow: string(&row["workflow"])?.to_owned(),
            agent: super::actor(row)?.to_owned(),
        };
        return messages(db, Some(&reviewer), Some(run), 0, false, 20);
    }
    messages(db, None, Some(run), 0, false, 20)
}

impl Mailbox {
    fn validate(&self, db: &Connection) -> Result<()> {
        if !valid_name(&self.agent) {
            return Err(Error::invalid("请指定收件 Agent"));
        }
        if !db
            .prepare_cached("SELECT 1 FROM group_workflows_view WHERE id=?")?
            .exists([&self.workflow])?
        {
            return Err(Error::Missing("当前项目组中没有该工作流".into()));
        }
        Ok(())
    }
}

impl Store {
    pub fn inbox(
        &self,
        address: &Mailbox,
        run: Option<&str>,
        after: u64,
        all: bool,
        limit: u32,
    ) -> Result<Value> {
        if !(1..=200).contains(&limit) {
            return Err(Error::invalid("单次读取消息数量应在 1 到 200 之间"));
        }
        let tx = self.0.unchecked_transaction()?;
        address.validate(&tx)?;
        let mut entries = messages(&tx, Some(address), run, after, all, limit + 1)?;
        let more = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        let cursor = entries
            .last()
            .and_then(|m| m["sequence"].as_u64())
            .unwrap_or(after);
        // Lease expiry is time-based. Report it even if the worker stopped
        // without writing a final event or the coordinator was offline.
        let expired = {
            let mut query = tx.prepare(
                "SELECT r.id,r.agent,r.generation,r.lease_until,d.detail->>'$.id'
                 FROM runs r LEFT JOIN current_delegations d ON d.run=r.id
                 WHERE r.workflow=? AND r.status='claimed'
                   AND (r.lease_until<=unixepoch() OR EXISTS(
                        SELECT 1 FROM invalid_proxy_leases WHERE run=r.id))
                   AND r.input->>'$.instanceId' IS NOT NULL AND
                     CASE WHEN d.detail->>'$.parentInactive'=1 THEN 'main'
                          ELSE coalesce(d.detail->>'$.parent','main') END=?
                   AND (?3 IS NULL OR r.id=?3) ORDER BY r.lease_until",
            )?;
            query
                .query_map(params![address.workflow, address.agent, run], |r| {
                    Ok(json!({
                        "run":r.get::<_,String>(0)?,"agent":r.get::<_,Option<String>>(1)?,
                        "generation":r.get::<_,u64>(2)?,"leaseUntil":r.get::<_,i64>(3)?,
                        "delegationId":r.get::<_,Option<String>>(4)?
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let binding: Option<String> = tx.query_row(
            "SELECT body->'$.mainAgent' FROM group_workflows_view WHERE id=?",
            [&address.workflow],
            |row| row.get(0),
        )?;
        let main = super::super::optional_json(binding)?;
        tx.commit()?;
        Ok(
            json!({"workflow":address.workflow,"agent":address.agent,"messages":entries,
            "after":cursor,"hasMore":more,"expired":expired,
            "mainAgent":main.is_object().then(||json!({"provider":main["provider"],"sessionId":main["sessionId"]}))}),
        )
    }

    pub fn acknowledge(
        &mut self,
        request_id: &str,
        address: &Mailbox,
        id: &str,
        reply: Option<&str>,
    ) -> Result<Value> {
        self.acknowledge_as(request_id, address, id, reply, None)
    }

    pub fn acknowledge_as(
        &mut self,
        request_id: &str,
        address: &Mailbox,
        id: &str,
        reply: Option<&str>,
        actor: Option<&crate::SessionIdentity>,
    ) -> Result<Value> {
        if let Some(note) = reply {
            check_note(note)?;
        }
        let request = json!({"mailbox":address,"message":id,"reply":reply});
        self.write_run(request_id, request, |tx| {
            let recovery: Option<String> = tx
                .query_row(
                    "SELECT json_set(body,'$.id',id,'$.run',run) FROM agent_messages
                 WHERE id=? AND workflow=? AND recipient='main' AND body->>'$.kind'='recovery'",
                    params![id, address.workflow],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(raw) = recovery {
                super::wake::require_host(tx, &address.workflow, actor)?;
                let resumed =
                    crate::runs::recovery::resolve(tx, &serde_json::from_str(&raw)?, reply)?;
                let mut receipt = address.confirm(tx, id, None)?;
                receipt["resumed"] = json!(resumed);
                return Ok(receipt);
            }
            address.confirm(tx, id, reply)
        })
    }
}

impl Mailbox {
    pub(super) fn confirm(&self, tx: &Transaction, id: &str, reply: Option<&str>) -> Result<Value> {
        self.validate(tx)?;
        let (run, target, raw, acknowledged): (String, Option<String>, String, Option<u64>) = tx
            .query_row(
                "SELECT run,recipient_run,body,acknowledged_at FROM agent_messages
                 WHERE workflow=? AND recipient=? AND id=?",
                params![self.workflow, self.agent, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| Error::Missing("收件箱中没有这条消息".into()))?;
        if let Some(stamp) = acknowledged {
            if reply.is_some() {
                return Err(Error::invalid("消息已确认，重试回复请沿用原请求 ID"));
            }
            return Ok(json!({"id":id, "acknowledgedAt":stamp}));
        }
        let stamp: u64 = tx.query_row(
            "UPDATE agent_messages SET acknowledged_at=unixepoch() WHERE id=? RETURNING acknowledged_at",
            [id], |r| r.get(0))?;
        let mut receipt = json!({"id":id, "acknowledgedAt":stamp});
        if let Some(note) = reply {
            let message: Value = serde_json::from_str(&raw)?;
            let sender_run = message["senderRun"].as_str();
            let agent = match sender_run {
                Some(run) => super::actor(&super::run_by_id(tx, run)?)?.to_owned(),
                None => string(&message["sender"])?.to_owned(),
            };
            let recipient = Mailbox {
                workflow: string(&message["sourceWorkflow"])?.to_owned(),
                agent,
            };
            let body = json!({
                "kind":"reply", "replyTo":id, "summary":note, "sender":self.agent,
                "senderRun":target, "sourceWorkflow":self.workflow,
                "instanceId":message["instanceId"], "node":message["node"], "platform":message["platform"]
            });
            receipt["reply"] = insert(
                tx,
                target.as_deref().unwrap_or(&run),
                &recipient,
                sender_run,
                body,
            )?;
        }
        Ok(receipt)
    }
}
