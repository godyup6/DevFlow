use super::{Execution, Ownership, agent_key, event, run_by_id};
use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

mod inbox;
pub(super) mod wake;
pub use inbox::Mailbox;
pub(in crate::runs) use inbox::run_inbox;
pub use wake::{Wake, WakeReply};
pub(super) use wake::{cancel_wakes, native_provider, register_host, wake_status};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delegation {
    pub run: String,
    pub to: String,
    pub source: String,
    pub mode: String,
    pub provider: Option<String>,
    pub via_parent: bool,
    pub capabilities: Vec<String>,
    pub parent: Option<Ownership>,
    pub replace: Option<String>,
    pub summary: Option<String>,
    pub next: Option<String>,
}

fn string(value: &Value) -> Result<&str> {
    value.as_str().ok_or(Error::Stale)
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.trim() == name
        && name.chars().count() <= 128
        && !name.chars().any(char::is_control)
}

fn check_note(note: &str) -> Result<()> {
    if note.trim().is_empty() || note.chars().count() > 4000 {
        return Err(Error::invalid("请填写 1 到 4000 字的消息"));
    }
    Ok(())
}

fn actor(row: &Value) -> Result<&str> {
    if row["phase"] != "verify"
        && let Some(agent) = row["delegation"]["agent"].as_str()
    {
        return Ok(agent);
    }
    row["agent"]
        .as_str()
        .or_else(|| row["execution"]["agent"].as_str())
        .or_else(|| row["preferredAgent"].as_str())
        .ok_or(Error::Stale)
}

impl Delegation {
    fn validate(&self) -> Result<()> {
        if !valid_name(&self.to)
            || agent_key(&self.to) == "main"
            || self.capabilities.len() > 32
            || !self.capabilities.iter().all(|s| valid_name(s))
        {
            return Err(Error::invalid(
                "请检查执行者 ID 和能力列表，main 为总 Agent 保留",
            ));
        }
        match (self.source.as_str(), self.mode.as_str()) {
            ("native", "manual") | ("independent", "manual" | "listener" | "cli") => {}
            _ => {
                return Err(Error::invalid(
                    "原生子代理使用 manual，独立 Agent 可使用 manual、listener 或 cli",
                ));
            }
        }
        if self.via_parent && self.source != "native" {
            return Err(Error::invalid("仅原生子代理可由直属上级代报"));
        }
        if self.mode == "cli" && self.provider.is_none() {
            return Err(Error::invalid("CLI 委派需要指定 --provider"));
        }
        if self.summary.is_some() != self.next.is_some() {
            return Err(Error::invalid("请同时提供交接摘要与下一步"));
        }
        if let (Some(summary), Some(next)) = (&self.summary, &self.next) {
            check_note(summary)?;
            check_note(next)?;
        }
        Ok(())
    }

    fn supervisor(&self, tx: &Transaction, row: &Value) -> Result<Value> {
        let Some(owner) = &self.parent else {
            return Ok(json!({"agent":"main","depth":1}));
        };
        let run: String = tx
            .query_row(
                "SELECT id FROM runs WHERE attempt=? AND generation=? AND status='claimed'
             AND lease_until>unixepoch() AND phase<>'verify'
             AND NOT EXISTS(SELECT 1 FROM agent_listeners WHERE attempt=?1 AND session IS NULL)",
                params![owner.attempt, owner.generation],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::LostLease)?;
        let parent = run_by_id(tx, &run)?;
        if lost_reporter(&parent) {
            return Err(Error::LostLease);
        }
        if parent["workflow"] != row["workflow"]
            || parent["instanceId"] != row["instanceId"]
            || run == self.run
        {
            return Err(Error::invalid("请在同一执行实例中委派其他任务"));
        }
        let depth = parent["delegation"]["depth"].as_u64().unwrap_or(2);
        if depth >= 3 || parent["delegation"]["parentRun"] == self.run {
            return Err(Error::invalid("代理层级最多三层，且不能循环委派"));
        }
        let agent = actor(&parent)?;
        if agent_key(agent) == agent_key(&self.to) {
            return Err(Error::invalid("不能委派给自己"));
        }
        Ok(json!({"agent":agent,"run":run,"generation":owner.generation,"depth":depth}))
    }
}

impl Store {
    pub fn delegate(&mut self, request_id: &str, spec: &Delegation) -> Result<Value> {
        spec.validate()?;
        self.write_run(request_id, json!({"delegate":spec}), |tx| spec.assign(tx))
    }
}

impl Delegation {
    fn handoff(&self, row: &Value) -> Value {
        if let Some(summary) = &self.summary {
            return json!({"summary":summary,"next":self.next});
        }
        if row["handoff"].is_object() && row["expired"] != true {
            return row["handoff"].clone();
        }
        if row["expired"] != true && self.replace.is_none() {
            return Value::Null;
        }
        let summary = row["progress"]["summary"]
            .as_str()
            .or_else(|| row["handoff"]["summary"].as_str())
            .unwrap_or("接手上次委派");
        let next = row["handoff"]["next"]
            .as_str()
            .unwrap_or("核对上次进度与工作区后继续");
        json!({"summary":summary, "next":next})
    }

    fn assign(&self, tx: &Transaction) -> Result<Value> {
        let row = run_by_id(tx, &self.run)?;
        if !row["instanceId"].is_string() || row["phase"] == "verify" {
            return Err(Error::invalid(
                "请选择 Swarm 中的开发或返工任务，独立验收由验收策略分配",
            ));
        }
        super::swarm::check_source(&row, self.source == "native")?;
        if row["workflowPaused"] == true {
            return Err(Error::invalid("请先恢复工作流"));
        }
        if row["status"] != "queued"
            && row["expired"] != true
            && !row["pendingListener"].is_string()
        {
            return Err(Error::Occupied);
        }
        let previous = &row["delegation"];
        if previous["id"].as_str() != self.replace.as_deref() {
            return Err(Error::invalid(
                "委派记录已变化，请核对 run get 并用 --replace 指定当前委派 ID",
            ));
        }
        let parent = self.supervisor(tx, &row)?;
        if self.parent.is_some()
            && self.replace.is_some()
            && (previous["parentRun"] != parent["run"]
                || previous["parentGeneration"] != parent["generation"])
        {
            return Err(Error::invalid("请由原直属上级或总 Agent 转派"));
        }
        let request = Execution {
            mode: self.mode.clone(),
            provider: self.provider.clone(),
            session_policy: "new".into(),
            session_id: None,
        };
        request.validate()?;
        let id = Uuid::new_v4().to_string();
        let detail = json!({
            "id":id, "agent":self.to, "source":self.source, "mode":self.mode,
            "provider":self.provider, "capabilities":self.capabilities, "parent":parent["agent"],
            "parentRun":parent["run"], "parentGeneration":parent["generation"],
            "reporter":self.via_parent.then_some(&parent["agent"]),
            "depth":parent["depth"].as_u64().ok_or(Error::Stale)?+1, "replaces":self.replace
        });
        let handoff = self.handoff(&row);
        if row["status"] == "claimed" {
            event(
                tx,
                &self.run,
                "released",
                &json!({"reason":"重新委派","previous":row["agent"]}),
            )?;
            tx.execute(
                "UPDATE agent_listeners SET attempt=NULL,session=NULL WHERE attempt=?",
                [row["attempt"].as_str()],
            )?;
        }
        tx.execute(
            "UPDATE runs SET status='queued',agent=NULL,attempt=NULL,lease_until=NULL,
             progress=NULL,handoff=? WHERE id=?",
            params![handoff.is_object().then(|| handoff.to_string()), self.run],
        )?;
        inbox::transfer(tx, &self.run, &self.to)?;
        tx.execute(
            "INSERT INTO run_delegations(run,detail) VALUES(?,?)
             ON CONFLICT(run) DO UPDATE SET detail=excluded.detail",
            params![self.run, detail.to_string()],
        )?;
        event(tx, &self.run, "delegated", &detail)?;
        let route = assignment_route(&detail);
        event(tx, &self.run, "dispatch", &route)?;
        announce_assignment(tx, &row, &detail, string(&row["phase"])?)?;
        Ok(json!({
            "run":self.run, "workflow":row["workflow"], "instanceId":row["instanceId"],
            "status":"queued", "phase":row["phase"], "generation":row["generation"],
            "delegation":detail, "execution":route, "handoff":handoff
        }))
    }
}

pub(super) fn assignment_route(detail: &Value) -> Value {
    let mode = &detail["mode"];
    let request =
        json!({"mode":mode,"provider":detail["provider"],"sessionPolicy":"new","sessionId":null});
    json!({
        "mode":if mode=="cli" {json!("pending")} else {mode.clone()},
        "source":detail["source"], "agent":detail["agent"], "request":request, "provider":detail["provider"], "delegationId":detail["id"]
    })
}

pub(super) fn announce_assignment(
    tx: &Transaction,
    row: &Value,
    detail: &Value,
    phase: &str,
) -> Result<()> {
    let run = string(&row["run"])?;
    let (sender, parent_run) = destination(detail);
    inbox::deliver(
        tx,
        run,
        string(&detail["agent"])?,
        Some(run),
        json!({
            "kind":"assigned","phase":phase,"sender":sender,"senderRun":parent_run,
            "delegationId":detail["id"],"summary":row["nodeName"],"generation":row["generation"]
        }),
    )?;
    Ok(())
}

pub(super) fn lost_reporter(row: &Value) -> bool {
    row["phase"] != "verify"
        && row["delegation"]["reporter"].is_string()
        && row["delegation"]["parentInactive"] == true
}

fn destination(assignment: &Value) -> (&str, Option<&str>) {
    if assignment["parentInactive"] == true {
        return ("main", None);
    }
    (
        assignment["parent"].as_str().unwrap_or("main"),
        assignment["parentRun"].as_str(),
    )
}

pub(super) fn manual_worker<'a>(
    row: &Value,
    agent: &'a str,
    worker: Option<&'a str>,
) -> Result<&'a str> {
    let assignment = &row["delegation"];
    if assignment.is_null() || row["phase"] == "verify" {
        if worker.is_some() {
            return Err(Error::invalid("当前任务没有代报委派"));
        }
        return Ok(agent);
    }
    let expected = string(&assignment["agent"])?;
    if let Some(reporter) = assignment["reporter"].as_str() {
        if lost_reporter(row) {
            return Err(Error::invalid("直属上级租约已失效，请由总 Agent 重新委派"));
        }
        if agent != reporter || worker != Some(expected) {
            return Err(Error::invalid("请由指定的直属上级使用 --on-behalf-of 代领"));
        }
        return worker.ok_or(Error::Stale);
    }
    if worker.is_some() || agent != expected || assignment["mode"] != "manual" {
        return Err(Error::invalid(
            "请按当前委派的执行者和接手方式领取，或由上级重新委派",
        ));
    }
    Ok(agent)
}

pub(super) fn check_dispatch(row: &Value, route: &Value) -> Result<()> {
    if row["delegation"].is_null() || row["phase"] == "verify" {
        return Ok(());
    }
    if row["execution"]["mode"] == "pending"
        && row["execution"]["request"] == route["request"]
        && row["delegation"]["mode"] == route["mode"]
        && row["delegation"]["id"] == route["delegationId"]
        && row["delegation"]["agent"] == route["agent"]
    {
        return Ok(());
    }
    Err(Error::invalid(
        "已定向委派，请先交接后使用 agent delegate --replace 转派",
    ))
}

pub(super) fn request_recovery(
    tx: &Transaction,
    row: &Value,
    report: &Value,
    budget: &Value,
) -> Result<Option<Value>> {
    let summary = string(&report["summary"])?
        .chars()
        .take(2000)
        .collect::<String>();
    if super::contains_credentials(&summary)
        || super::contains_credentials(&report["pendingScenarios"].to_string())
    {
        return Ok(None);
    }
    let run = string(&row["run"])?;
    let strategies: Vec<_> = budget["attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["strategy"].as_str())
        .collect();
    let body = json!({"kind":"recovery","sender":actor(row)?,"senderRun":run,
        "generation":row["generation"],"phase":row["phase"],"summary":summary,
        "attemptedStrategies":strategies,"remaining":budget["remaining"],
        "pendingScenarios":report.get("pendingScenarios").unwrap_or(&budget["pendingScenarios"])});
    Ok(Some(inbox::deliver(tx, run, "main", None, body)?))
}

// Persist only the routing fields and a short summary. Evidence, patches and
// lease credentials remain on the original run.
pub(super) fn report(tx: &Transaction, run: &str, kind: &str, detail: &Value) -> Result<()> {
    if kind == "paused"
        && tx
            .prepare_cached(
                "SELECT 1 FROM workflow_pauses p JOIN runs r ON p.workflow=r.workflow WHERE r.id=?",
            )?
            .exists([run])?
    {
        return Ok(());
    }
    if !matches!(
        kind,
        "progress"
            | "split"
            | "amended"
            | "candidate"
            | "blocked"
            | "handoff"
            | "failed"
            | "implemented"
            | "checks_failed"
            | "review"
            | "accepted"
            | "rejected"
            | "cancelled"
            | "stale"
            | "auto_paused"
            | "git_interrupted"
            | "paused"
            | "rollback"
    ) {
        return Ok(());
    }
    type ReportRow = (String, Option<String>, u64, String, Option<String>);
    let record: Option<ReportRow> = tx
        .query_row(
            "SELECT r.input->>'$.context.node.name', r.agent,r.generation,r.phase,d.detail
         FROM runs r LEFT JOIN current_delegations d ON d.run=r.id
         WHERE r.id=? AND r.input->>'$.instanceId' IS NOT NULL",
            [run],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((node, agent, generation, phase, raw)) = record else {
        return Ok(());
    };
    if matches!(
        kind,
        "review" | "implemented" | "failed" | "cancelled" | "stale" | "blocked"
    ) {
        inbox::escalate(tx, run)?;
    }
    let assignment = super::optional_json(raw)?;
    let developer = phase != "verify";
    let worker = if developer {
        assignment["agent"].as_str()
    } else {
        None
    };
    let sender = worker.or(agent.as_deref()).unwrap_or("DevFlow");
    let summary = detail["verification"]["summary"]
        .as_str()
        .or_else(|| detail["summary"].as_str())
        .or_else(|| detail["reason"].as_str())
        .or_else(|| detail["note"].as_str().filter(|s| !s.trim().is_empty()))
        .unwrap_or(&node)
        .chars()
        .take(4000)
        .collect::<String>();
    let mut body = json!({"kind":kind,"sender":sender,"senderRun":run,"generation":generation,
        "summary":summary,"percent":detail["percent"],"phase":phase,
        "reporter":developer.then_some(&assignment["reporter"]),"delegationId":assignment["id"]});
    if kind == "checks_failed" {
        body["consecutive"] = json!(tx.query_row(
            "SELECT repairs+1 FROM runs WHERE id=?",
            [run],
            |r| r.get::<_, u64>(0)
        )?);
    }
    let (recipient, target) = if body["consecutive"].as_u64().is_some_and(|n| n >= 2)
        || matches!(
            kind,
            "failed" | "auto_paused" | "git_interrupted" | "paused"
        ) {
        ("main", None)
    } else {
        destination(&assignment)
    };
    inbox::deliver(tx, run, recipient, target, body)?;
    Ok(())
}

pub(super) fn notify(
    tx: &Transaction,
    run: &str,
    kind: &str,
    note: &str,
    to_run: Option<&str>,
) -> Result<Value> {
    check_note(note)?;
    let row = run_by_id(tx, run)?;
    if !row["instanceId"].is_string()
        || !matches!(kind, "decision" | "conflict" | "interface" | "message")
    {
        return Err(Error::invalid("请选择 Swarm 任务与有效的消息类型"));
    }
    let assignment = &row["delegation"];
    let (recipient, target) = if let Some(id) = to_run {
        if id == run || matches!(kind, "decision" | "conflict") {
            return Err(Error::invalid(
                "决策与冲突发给直属上级，同级通知需要另一项任务",
            ));
        }
        let peer = run_by_id(tx, id)?;
        if peer["instanceId"] != row["instanceId"]
            || peer["workflow"] != row["workflow"]
            || peer["delegation"]["parentRun"] != assignment["parentRun"]
            || !matches!(
                peer["status"].as_str(),
                Some("queued" | "claimed" | "blocked" | "review")
            )
        {
            return Err(Error::invalid("收件任务须是同一执行实例内的活动同级任务"));
        }
        (actor(&peer)?.to_owned(), Some(id))
    } else {
        let (recipient, target) = destination(assignment);
        (recipient.to_owned(), target)
    };
    let body = json!({"sender":actor(&row)?,"senderRun":run,"generation":row["generation"],
        "kind":kind,"summary":note,"delegationId":assignment["id"],
        "reporter":(row["phase"]!="verify").then_some(&assignment["reporter"])});
    let message = inbox::deliver(tx, run, &recipient, target, body)?;
    event(
        tx,
        run,
        "notified",
        &json!({"id":message["id"],"kind":kind,"recipient":recipient,"summary":note}),
    )?;
    Ok(json!({"run":run,"status":"claimed","message":message}))
}

pub(super) fn announce_subflow(
    tx: &Transaction,
    run: &str,
    parent: &crate::ParentPlan,
    result: &Value,
    automatic: bool,
) -> Result<()> {
    let address = Mailbox {
        workflow: parent.workflow.clone(),
        agent: "main".into(),
    };
    let body = json!({"kind":"subflow_complete","sender":"main","sourceWorkflow":result["workflow"],
        "parent":parent,"summary":result["name"],"automatic":automatic,"tasks":result["tasks"].as_array().map(Vec::len)});
    inbox::insert(tx, run, &address, None, body)?;
    Ok(())
}

pub(super) fn announce_completion(tx: &Transaction, run: &str, name: &str) -> Result<()> {
    inbox::deliver(
        tx,
        run,
        "main",
        None,
        json!({
            "kind":"swarm_complete","sender":"DevFlow","summary":format!("「{name}」已全部验收，请汇总交付")
        }),
    )?;
    Ok(())
}
