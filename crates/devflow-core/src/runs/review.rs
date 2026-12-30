use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Inputs, Platform, Target, enqueue, event, platform_busy, run_by_id, with_run_project, workflow,
};
use crate::{
    Error, Graph, PlanRef, Record, Result, Store,
    storage::{check_revision, persist_with_stale_runs, read_project},
};

#[derive(Serialize, Deserialize)]
pub struct Decision {
    pub run: String,
    pub revision: u64,
    pub accept: bool,
    pub note: String,
}

fn apply_result(graph: &mut Graph, target: &Target, run: &str) -> Result<Vec<String>> {
    let p = target.platform.index_in(&graph.platforms)?;
    let node = graph
        .nodes
        .iter_mut()
        .find(|n| n.id == target.node)
        .ok_or(Error::Stale)?;
    let plan = node
        .plans
        .iter_mut()
        .find(|plan| plan.id == target.plan)
        .ok_or(Error::Stale)?;
    let switching = !matches!(&node.live[p], Some(PlanRef::Id(id)) if id==&plan.id);
    if switching {
        let mut pending = if plan.draft {
            plan.targets.clone()
        } else {
            serde_json::from_value::<Vec<usize>>(
                plan.extra.remove("pendingTargets").ok_or(Error::Stale)?,
            )?
        };
        pending.retain(|&i| i != p);
        if !pending.is_empty() {
            plan.extra.insert("pendingTargets".into(), json!(pending));
        }
        plan.draft = false;
        node.live[p] = Some(PlanRef::Id(plan.id.clone()));
    }
    node.states[p] = "done".into();
    let accepted = node
        .extra
        .entry("acceptedRuns")
        .or_insert_with(|| json!({}));
    let accepted = accepted
        .as_object_mut()
        .ok_or_else(|| Error::invalid("验收记录格式错误"))?;
    accepted.insert(target.platform.name().into(), json!(run));

    verify_downstream(graph, target)
}

pub(super) fn verify_downstream(graph: &mut Graph, target: &Target) -> Result<Vec<String>> {
    let p = target.platform.index_in(&graph.platforms)?;
    graph.verify_dependents(&target.node, |_, source| source == p)
}

enum Continuation {
    Stop,
    Queued(Vec<Value>),
    Paused(String),
}

fn advance(
    tx: &Transaction,
    run: &str,
    mut input: Value,
    current: &Inputs,
    target: &Target,
) -> Result<Continuation> {
    if let Some(raw) = tx.query_row(
        "SELECT detail FROM run_events WHERE run=? AND kind='replanned' ORDER BY sequence DESC LIMIT 1",
        [run], |row| row.get::<_,String>(0)).optional()? {
        let update: Value = serde_json::from_str(&raw)?;
        input["instanceId"] = update["instanceId"].clone();
        input["revision"] = update["revision"].clone();
        input["workflowPlatforms"] = update["workflowPlatforms"].clone();
    }
    let instance = input["instanceId"].as_str().map(str::to_owned);
    if instance.is_some() && input["autoAdvance"] != true {
        return Ok(Continuation::Stop);
    }
    let (id, definition): (Option<String>, Option<String>) = tx.query_row(
        "SELECT schedule,definition FROM runs LEFT JOIN run_schedules s ON s.id=runs.schedule WHERE runs.id=?",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let frozen = match (&instance, &definition) {
        (Some(id), _) => super::swarm::frozen(tx, id)?,
        (_, Some(raw)) => serde_json::from_str::<Value>(raw)?,
        _ => return Ok(Continuation::Stop),
    };
    let platform = &target.platform;
    if current.schedule(platform)? != frozen {
        return Ok(Continuation::Paused("工作流配置已变更，请重新运行".into()));
    }
    let workflow = input["workflow"].as_str().ok_or(Error::Stale)?;
    let allowed = input
        .get("workflowPlatforms")
        .map(Vec::<Platform>::deserialize)
        .transpose()?
        .unwrap_or_default();
    let mut ready = Vec::new();
    for dest in std::iter::once(platform).chain(allowed.iter().filter(|p| *p != platform)) {
        for next in current.successors(dest, target, instance.is_some())? {
            if let Some(instance) = &instance {
                // Two accepted predecessors can be replayed together on resume.
                let scheduled = tx
                    .prepare_cached(
                        "SELECT 1 FROM runs WHERE workflow=? AND node=? AND platform=?
                     AND json_extract(input,'$.instanceId')=?",
                    )?
                    .exists(params![workflow, next.0.node, dest.name(), instance])?;
                if scheduled || super::occupied(tx, workflow, &next.0)? {
                    continue;
                }
            } else if platform_busy(tx, workflow, dest)? {
                if allowed.is_empty() {
                    return Ok(Continuation::Paused("后续节点已有任务".into()));
                }
                continue;
            }
            ready.push(next);
        }
    }
    if ready.is_empty() {
        return Ok(Continuation::Stop);
    }
    if workflow::pause_reason(tx, workflow)?.is_some() {
        if instance.is_some() {
            tx.execute("INSERT OR IGNORE INTO instance_waits(run) VALUES(?)", [run])?;
        } else {
            tx.execute(
                "UPDATE run_schedules SET waiting_for=? WHERE id=?",
                params![run, id],
            )?;
        }
        return Ok(Continuation::Paused("工作流已暂停，恢复后继续调度".into()));
    }
    input["previous"] = json!(run);
    if let Some(fields) = input.as_object_mut() {
        fields.remove("retryOf");
        fields.remove("resumeWorkspace");
        fields.remove("splitSnapshots");
    }
    let mut queued = Vec::new();
    // A downstream repository can disappear after the Git preflight. Keep
    // the parent's accepted journal entry, but never enqueue half a fan-out.
    tx.execute_batch("SAVEPOINT fanout")?;
    for (next, context) in ready {
        // Each branch needs an independent pause cursor. The definition is shared.
        let schedule = if instance.is_some() || queued.is_empty() {
            id.clone()
        } else {
            let branch = uuid::Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO run_schedules(id,definition) VALUES(?,?)",
                params![branch, definition],
            )?;
            Some(branch)
        };
        input["context"] = context;
        let created = match enqueue(tx, &input, &next, schedule.as_deref()) {
            Ok(created) => created,
            Err(error @ (Error::Invalid(_) | Error::Io(_))) => {
                tx.execute_batch("ROLLBACK TO fanout; RELEASE fanout")?;
                return Ok(Continuation::Paused(format!(
                    "下游任务无法入队，请核对后重新运行。{error}"
                )));
            }
            Err(error) => return Err(error),
        };
        event(tx, run, "advanced", &created)?;
        queued.push(created);
    }
    tx.execute_batch("RELEASE fanout")?;
    Ok(Continuation::Queued(queued))
}

impl Store {
    pub fn review_run(&mut self, request_id: &str, decision: &Decision) -> Result<Value> {
        self.review_run_as(request_id, decision, None, false)
    }

    pub fn review_run_as(
        &mut self,
        request_id: &str,
        decision: &Decision,
        reviewer: Option<&str>,
        preview: bool,
    ) -> Result<Value> {
        self.review_verified(request_id, decision, reviewer, preview, &[])
    }

    pub fn review_verified(
        &mut self,
        request_id: &str,
        decision: &Decision,
        reviewer: Option<&str>,
        preview: bool,
        verified_heads: &[String],
    ) -> Result<Value> {
        self.review_with_message(
            request_id,
            decision,
            reviewer,
            preview,
            verified_heads,
            None,
        )
    }

    pub fn review_with_message(
        &mut self,
        request_id: &str,
        decision: &Decision,
        reviewer: Option<&str>,
        preview: bool,
        verified_heads: &[String],
        commit_message: Option<&str>,
    ) -> Result<Value> {
        let mut request = json!({"review":decision});
        if let Some(message) = commit_message {
            request["commitMessage"] =
                json!(super::report::commit_message(message, &decision.run)?);
        }
        if !verified_heads.is_empty() {
            request["verifiedHeads"] = json!(verified_heads);
        }
        if let Some(name) = reviewer {
            request["reviewer"] = json!(name);
        }
        if decision.accept {
            if let Some(response) =
                Self::request_receipt(&self.0, request_id, request.clone(), preview)?.1
            {
                return Ok(response);
            }
            let row = self.run(&decision.run)?;
            if row["input"]["gitManaged"] == true {
                if row["status"] == "stale" {
                    return Err(Error::Stale);
                }
                if row["status"] != "review" {
                    return Err(Error::invalid("任务尚未提交验收或已结束"));
                }
                check_revision(&self.0, decision.revision)?;
                let result =
                    self.integrate_review(request_id, request, preview, &row, verified_heads);
                if !preview
                    && row["instanceId"].is_string()
                    && row["autoSubmit"].is_null()
                    && let Err(Error::Invalid(reason)) = &result
                {
                    self.report_git_interruption(&decision.run, reason)?;
                }
                return result;
            }
        }
        if commit_message.is_some() {
            return Err(Error::invalid("仅通过 Git 任务验收时可设置提交说明"));
        }
        self.write_request(request_id, request, preview, |tx| {
            review(tx, request_id, decision, reviewer, preview, None)
        })
    }

    pub(super) fn report_git_interruption(&mut self, run: &str, reason: &str) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.prepare_cached(
            "SELECT 1 FROM runs WHERE id=?1 AND status='review' AND input->>'$.instanceId' IS NOT NULL
              AND NOT EXISTS(SELECT 1 FROM run_events WHERE run=?1 AND kind='git_interrupted'
                AND detail->>'$.reason'=?2)"
        )?.exists(params![run,reason])? {
            event(&tx,run,"git_interrupted",&json!({"reason":reason}))?;
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn review(
    tx: &Transaction,
    request_id: &str,
    decision: &Decision,
    reviewer: Option<&str>,
    preview: bool,
    integration: Option<&super::git::Integration>,
) -> Result<Value> {
    let note = decision.note.trim();
    if !decision.accept && note.is_empty() {
        return Err(Error::invalid("请填写退回原因"));
    }
    if note.encode_utf16().count() > 1000 {
        return Err(Error::invalid("验收记录不能超过 1000 字符"));
    }
    let reviewer = reviewer.unwrap_or("人工验收").trim();
    if reviewer.is_empty() || reviewer.chars().any(char::is_control) {
        return Err(Error::invalid("请填写有效的验收人名称"));
    }
    check_revision(tx, decision.revision)?;
    let mut result = with_run_project(tx, &decision.run, |row| {
        if row["status"] == "stale" {
            return Err(Error::Stale);
        }
        if row["status"] != "review" {
            return Err(Error::invalid("该任务已结束或尚未提交验收"));
        }
        if decision.accept {
            super::acceptance::guard(tx, &row)?;
            if row["autoSubmit"].is_string()
                && row["workflowPaused"] == true
                && (preview || integration.is_none())
            {
                return Err(Error::invalid("工作流已暂停，请先恢复"));
            }
        }
        apply_review(tx, decision, row, reviewer, preview, integration)
    })?;
    result["requestId"] = json!(request_id);
    if !preview {
        if let Some(change) = integration {
            result["git"] = json!(change.updates);
        }
        super::acceptance::store_decision(tx, &decision.run, &result)?;
    }
    Ok(result)
}

pub(super) fn resume_pending(
    tx: &Transaction,
    graph: &Graph,
    current: &Inputs,
) -> Result<Vec<Value>> {
    let mut query = tx.prepare(
        "SELECT id FROM runs WHERE workflow=? AND id IN (
            SELECT waiting_for FROM run_schedules WHERE waiting_for IS NOT NULL
            UNION ALL SELECT run FROM instance_waits
         ) ORDER BY rowid",
    )?;
    let pending = query
        .query_map([&graph.id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut results = Vec::new();
    for run in pending {
        let mut row = run_by_id(tx, &run)?;
        let target = Target::deserialize(&row)?;
        tx.execute("DELETE FROM instance_waits WHERE run=?", [&run])?;
        tx.execute(
            "UPDATE run_schedules SET waiting_for=NULL WHERE waiting_for=?",
            [&run],
        )?;
        let accepted = graph
            .nodes
            .iter()
            .find(|node| node.id == target.node)
            .and_then(|node| node.extra.get("acceptedRuns"))
            .is_some_and(|ids| ids[target.platform.name()] == run);
        let outcome = if accepted {
            advance(tx, &run, row["input"].take(), current, &target)?
        } else {
            Continuation::Paused("上游验收结果已更换".into())
        };
        match outcome {
            Continuation::Queued(mut tasks) => {
                super::cascade::start_children(tx, &mut tasks)?;
                results.extend(tasks.into_iter().map(|next| json!({"run":run,"next":next})))
            }
            Continuation::Paused(reason) => {
                event(tx, &run, "paused", &json!({"reason":reason}))?;
                results.push(json!({"run":run,"pausedReason":reason}));
            }
            Continuation::Stop => results.push(json!({"run":run,"next":null})),
        }
    }
    Ok(results)
}

fn apply_review(
    tx: &Transaction,
    decision: &Decision,
    mut row: Value,
    reviewer: &str,
    preview: bool,
    integration: Option<&super::git::Integration>,
) -> Result<Value> {
    let id = &decision.run;
    let note = decision.note.trim();
    let target = Target::deserialize(&row)?;
    let mut project = read_project(tx)?.project;
    let index = project
        .flows
        .iter()
        .position(|flow| row["workflow"] == flow.draft.id)
        .ok_or(Error::Stale)?;
    let current = Inputs::draft(tx, &project.flows[index].draft, &project)?;
    if current.context(&target).ok().as_ref() != Some(&row["input"]["context"]) {
        return Err(Error::Stale);
    }
    let (status, label) = if decision.accept {
        ("accepted", "验收通过")
    } else {
        ("rejected", "退回结果")
    };
    tx.execute("UPDATE runs SET status=? WHERE id=?", params![status, id])?;
    let mut detail = json!({"note":note,"reviewer":reviewer});
    if let Some(change) = integration {
        change.attach(tx, &mut project.flows[index].draft, id)?;
        detail["git"] = json!(change.updates);
    }
    event(tx, id, status, &detail)?;
    let mut queued = Vec::new();
    let mut paused_reason = None;
    let mut verify = Vec::new();
    if decision.accept {
        verify = apply_result(&mut project.flows[index].draft, &target, id)?;
        let current = Inputs::draft(tx, &project.flows[index].draft, &project)?;
        match advance(tx, id, row["input"].take(), &current, &target)? {
            Continuation::Stop => {}
            Continuation::Queued(created) => queued = created,
            Continuation::Paused(reason) => {
                event(tx, id, "paused", &json!({"reason":reason}))?;
                paused_reason = Some(reason);
            }
        }
    }
    let draft = &mut project.flows[index].draft;
    let node = draft
        .nodes
        .iter_mut()
        .find(|n| n.id == target.node)
        .ok_or(Error::Stale)?;
    let time: String = tx.query_row(
        "SELECT strftime('%m/%d %H:%M','now','localtime')",
        [],
        |r| r.get(0),
    )?;
    let platform = target.platform.label();
    let history = Record {
        label: format!("{} · {platform} · {label}", node.name),
        note: format!(
            "{}\n{}",
            row["result"]["summary"].as_str().unwrap_or_default(),
            note
        ),
        time: format!("{time} · {reviewer}"),
        extra: serde_json::from_value(json!({"source":"agent","run":id,"plan":target.plan}))?,
    };
    node.history.insert(0, history.clone());
    draft.history.insert(0, history);
    let mut completed_child = None;
    if decision.accept {
        let link = draft.parent.clone();
        project.recheck_parents(link)?;
        if !preview && row["instanceId"].is_string() {
            let flow = &project.flows[index].draft;
            if flow.parent.is_some() {
                completed_child = flow
                    .subflow_result(&project.participants(flow)?)
                    .ok()
                    .flatten();
            } else if flow.enhancement == crate::Enhancement::Swarm
                && super::tree::ready_for_delivery(tx, &project, &flow.id)?
            {
                super::collaboration::announce_completion(tx, id, &flow.name)?;
            }
        }
    }
    let parent = project.flows[index].draft.parent.clone();
    let (revision, stale) = persist_with_stale_runs(tx, project, decision.revision, "review")?;
    if decision.accept {
        if let Some(reason) = super::cascade::after_acceptance(tx, &mut queued)? {
            event(tx, id, "paused", &json!({"reason":reason}))?;
            paused_reason = Some(reason);
        }
        if let Some(parent) = parent {
            let integrations =
                super::cascade::wake(tx, &parent.workflow, row["workflow"].as_str())?;
            if let Some(child) = completed_child {
                let automatic = !integrations.is_empty()
                    || tx
                        .prepare_cached(
                            "SELECT 1 FROM runs WHERE workflow=? AND status='queued'
                    AND input->>'$.context.waitingForSubflow'=?",
                        )?
                        .exists(params![parent.workflow, row["workflow"].as_str()])?;
                super::collaboration::announce_subflow(tx, id, &parent, &child, automatic)?;
            }
            queued.extend(integrations);
        }
    }
    let mut result = json!({
        "workflow":row["workflow"], "node":target.node, "platform":target.platform,
        "plan":target.plan, "baseRevision":decision.revision,
        "run":id, "reviewer":reviewer, "note":note, "dryRun":preview,
        "verifyNodes":verify, "staleRuns":stale, "pausedReason":paused_reason
    });
    if preview {
        result["revision"] = json!(decision.revision);
        result["status"] = json!("review");
        result["wouldSetStatus"] = json!(status);
        for task in &mut queued {
            *task = json!({"node":task["node"], "plan":task["plan"], "platform":task["platform"]});
        }
    } else {
        result["revision"] = json!(revision);
        result["status"] = json!(status);
    }
    let mut tasks = queued.into_iter();
    result[if preview { "wouldQueue" } else { "next" }] = tasks.next().unwrap_or(Value::Null);
    if tasks.len() > 0 {
        result[if preview {
            "wouldQueueAdditional"
        } else {
            "additionalNext"
        }] = json!(tasks.collect::<Vec<_>>());
    }
    Ok(result)
}
