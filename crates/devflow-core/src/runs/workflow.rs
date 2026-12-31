use std::collections::{BTreeMap, HashMap};

use rusqlite::{OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Inputs, Platform, RunFilter, Scope, Start, Target, event, review, runs, start_runs,
    start_with_retry, with_run_project,
};
use crate::{
    Error, Graph, Project, Result, Store,
    storage::{check_revision, read_project},
};

pub(super) fn graph<'a>(project: &'a Project, id: &str) -> Result<&'a Graph> {
    project
        .flows
        .iter()
        .find(|flow| flow.draft.id == id)
        .map(|flow| &flow.draft)
        .ok_or_else(|| Error::Missing("工作流不存在".into()))
}

pub(super) fn pause_reason(tx: &Transaction, id: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT reason FROM workflow_pauses WHERE workflow=?",
            [id],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn ensure_running(tx: &Transaction, id: &str) -> Result<()> {
    if pause_reason(tx, id)?.is_some() {
        return Err(Error::invalid("工作流已暂停，请先恢复"));
    }
    Ok(())
}

pub(super) fn active_runs(tx: &Transaction, id: &str) -> Result<Vec<Value>> {
    runs(
        tx,
        None,
        RunFilter {
            workflow: Some(id),
            ..Default::default()
        },
        None,
    )
}

pub(super) struct WorkflowStatus {
    pub(super) report: Value,
    actions: Vec<Value>,
    first_ready: Option<String>,
}

fn status(
    tx: &Transaction,
    id: &str,
    platforms: &[Platform],
    inspect: Option<&str>,
) -> Result<WorkflowStatus> {
    let state = read_project(tx)?;
    status_for(tx, &state, id, platforms, inspect)
}

pub(super) fn status_for(
    tx: &Transaction,
    state: &crate::State,
    id: &str,
    platforms: &[Platform],
    inspect: Option<&str>,
) -> Result<WorkflowStatus> {
    let graph = graph(&state.project, id)?;
    for platform in platforms {
        platform.index_in(&graph.platforms)?;
    }
    let pause = pause_reason(tx, id)?;
    let draft = Inputs::draft(tx, graph, &state.project)?;
    let active = active_runs(tx, id)?;
    let now: i64 = tx.query_row("SELECT unixepoch()", [], |row| row.get(0))?;
    let mut slots = HashMap::new();
    for row in &active {
        let target = Target::deserialize(row)?;
        slots.insert(
            (target.node, target.platform.index_in(&graph.platforms)?),
            row,
        );
    }
    let (blocked, ranks) = graph.topology()?;
    let mut ordered = graph.nodes.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|node| ranks[node.id.as_str()]);
    let mut first_ready = None;
    let mut summaries = BTreeMap::new();
    let mut ready = Vec::new();
    let mut actions = Vec::new();
    let mut nodes = Vec::new();
    for (index, platform) in graph.platforms.iter().enumerate() {
        if !platforms.is_empty() && !platforms.contains(platform) {
            continue;
        }
        if !draft.develops(platform)? && !(graph.nodes.is_empty() && graph.roles[index] == "开发")
        {
            if platforms.contains(platform) {
                return Err(Error::invalid(format!("{} 不是开发平台", platform.name())));
            }
            continue;
        }
        let mut counts = BTreeMap::from([
            ("done", 0),
            ("ready", 0),
            ("blocked", 0),
            ("queued", 0),
            ("waiting", 0),
            ("claimed", 0),
            ("review", 0),
        ]);
        for (position, node) in ordered.iter().enumerate() {
            if !draft.develops_node(&node.id, index) {
                continue;
            }
            let mut item = json!({
                "node":node.id,"name":node.name,"platform":platform,"plan":node.live[index],
                "worktreeMode":node.extra.get("worktreeMode").or_else(|| graph.extra.get("worktreeMode")).and_then(Value::as_str).unwrap_or("isolated"),
                "state":node.states[index],"acceptedRun":node.extra.get("acceptedRuns").map(|a| &a[platform.name()])
            });
            let status = if let Some(run) = slots.get(&(node.id.clone(), index)) {
                if let Some(mode) = run.get("worktreeMode") {
                    item["worktreeMode"] = mode.clone();
                }
                for field in [
                    "run",
                    "agent",
                    "expired",
                    "progress",
                    "blockReason",
                    "plan",
                    "phase",
                    "integrationRound",
                    "repairs",
                    "preferredAgent",
                    "autoPaused",
                    "instanceId",
                    "sourcePolicy",
                    "waitingForSubflow",
                    "delegation",
                    "acceptance",
                ] {
                    item[field] = run[field].clone();
                }
                if let Some(until) = run["leaseUntil"].as_i64() {
                    item["leaseRemainingSeconds"] = json!((until - now).max(0));
                }
                if let Some(deadline) = run["assistance"]["deadline"].as_i64() {
                    let ticket = &run["assistance"];
                    item["assistance"] = json!({
                        "requestId":ticket["requestId"],"status":ticket["status"],
                        "remainingSeconds":(deadline - now).max(0),
                        "operation":ticket["permission"]["operation"]
                    });
                }
                if let Some(route) = run.get("execution") {
                    item["execution"] = json!({"mode":route["mode"],"agent":route["agent"],"reason":route["reason"],
                        "source":route["source"],"provider":route["provider"],"fallback":route["fallback"]});
                }
                if run["status"] == "review" {
                    item["autoPending"] = json!(
                        tx.prepare_cached(
                            "SELECT 1 FROM runs WHERE id=? AND auto_submit IS NOT NULL"
                        )?
                        .exists([run["run"].as_str()])?
                    );
                }
                run["status"].as_str().ok_or(Error::Stale)?
            } else if blocked.contains(node.id.as_str()) {
                item["blockReason"] = json!(if node.unconfigured {
                    "节点待配置"
                } else {
                    "上游待配置"
                });
                "blocked"
            } else if node.states[index] == "done" {
                "done"
            } else if graph.archived_at.is_some() || pause.is_some() {
                item["blockReason"] = json!(pause.as_deref().unwrap_or("工作流已归档"));
                "blocked"
            } else {
                match draft.scheduled_context(&Target::deserialize(&item)?, true) {
                    Ok(context) => {
                        if let Some(child) = context.get("waitingForSubflow") {
                            item["startsSubflow"] = child.clone();
                        }
                        item["preferredAgent"] = context["agent"].clone();
                        "ready"
                    }
                    Err(Error::Invalid(reason)) => {
                        item["blockReason"] = json!(reason);
                        "blocked"
                    }
                    Err(error) => return Err(error),
                }
            };
            *counts.entry(status).or_default() += 1;
            item["status"] = json!(status);
            if status == "ready" {
                first_ready =
                    Some(first_ready.map_or(position, |first: usize| first.min(position)));
                ready.push(item.clone());
            }
            if inspect == Some(&node.id)
                && item.get("run").is_none()
                && !blocked.contains(node.id.as_str())
                && pause.is_none()
                && graph.archived_at.is_none()
            {
                for plan in &node.plans {
                    let target = Target {
                        node: node.id.clone(),
                        plan: plan.id.clone(),
                        platform: platform.clone(),
                    };
                    // Apply precisely the same checks as start_runs, including
                    // transitive dependencies on a previously completed node.
                    match draft.context(&target) {
                        Ok(context) => actions.push(json!({
                            "node":node.id, "plan":plan.id, "platform":platform,
                            "candidate":context["candidate"], "preferredAgent":context["agent"]
                        })),
                        Err(Error::Invalid(_)) => continue,
                        Err(error) => return Err(error),
                    }
                }
            }
            nodes.push(item);
        }
        summaries.insert(platform.name(), counts);
    }
    let complete = !nodes.is_empty() && nodes.iter().all(|n| n["status"] == "done");
    let report = json!({"workflow":id,"name":graph.name,"projectId":state.project.group_id,
        "planning":graph.planning(&state.config),
        "enhancement":graph.enhancement,"limits":super::swarm::limits(graph,&state.config),
        "worktreeMode":graph.extra.get("worktreeMode").and_then(Value::as_str).unwrap_or("isolated"),
        "sourcePolicy":graph.source_policy.unwrap_or(state.config.source_policy),
        "revision":state.revision,"published":graph.published,"mode":graph.mode,"roles":graph.roles,
        "archived":graph.archived_at.is_some(),"paused":pause.is_some(),"pauseReason":pause,
        "customTargets":draft.custom_targets(),"platformIds":graph.platforms,"platforms":summaries,"complete":complete,"ready":ready,"nodes":nodes});
    Ok(WorkflowStatus {
        report,
        actions,
        first_ready: first_ready.map(|idx| ordered[idx].id.clone()),
    })
}

pub(super) fn schedule(
    tx: &Transaction,
    id: &str,
    revision: u64,
    draft: bool,
    platforms: &[Platform],
    instruction: &str,
    execution: Option<super::Execution>,
) -> Result<Value> {
    let report = status(tx, id, platforms, None)?.report;
    ensure_running(tx, id)?;
    if report["archived"] == true {
        return Err(Error::invalid("请先恢复工作流"));
    }
    if draft {
        check_revision(tx, revision)?;
    } else if revision == 0 || report["published"] != revision {
        return Err(Error::Stale);
    }
    let (targets, skipped) = workflow_targets(&report)?;
    if targets.is_empty() {
        return Err(Error::invalid(
            "当前没有可启动的节点，请用 workflow status 查看各端状态",
        ));
    }
    let start = Start {
        workflow: id.to_owned(),
        revision,
        draft,
        targets,
        workflow_platforms: if report["customTargets"] == true && report["mode"] != 0 {
            Vec::<Platform>::deserialize(&report["platformIds"])?
                .into_iter()
                .filter(|p| report["platforms"][p.name()].is_object())
                .collect()
        } else {
            vec![]
        },
        scope: Scope::Workflow,
        instruction: instruction.to_owned(),
        rerun: false,
        execution,
    };
    let created = start_runs(tx, &start)?;
    let mut result = json!({"workflow":id,"runs":created,"skipped":skipped});
    if let Some(id) = created[0].get("instanceId") {
        result["instanceId"] = id.clone();
    }
    Ok(result)
}

pub(super) fn change_pause(
    tx: &Transaction,
    graph: &Graph,
    project: &Project,
    reason: Option<&str>,
) -> Result<Value> {
    let id = graph.id.as_str();
    let changed = match reason {
        Some(reason) => tx.execute(
            "INSERT INTO workflow_pauses(workflow,reason) VALUES(?,?)
            ON CONFLICT(workflow) DO UPDATE SET reason=excluded.reason
            WHERE reason<>excluded.reason",
            params![id, reason],
        )?,
        None => tx.execute("DELETE FROM workflow_pauses WHERE workflow=?", [id])?,
    };
    let mut resumed = Vec::new();
    if reason.is_none() {
        for run in active_runs(tx, id)? {
            if run["status"] == "queued"
                && (run["execution"]["mode"] == "pending"
                    || (run["execution"]["mode"] == "native"
                        && run["execution"]["request"]["mode"] == "smart"))
            {
                resumed.push(json!({"run":run["run"], "pending":true,"recheckNative":run["execution"]["mode"]=="native"}));
            }
        }
    }
    if changed > 0 {
        if reason.is_some() {
            tx.execute(
                "UPDATE wake_state SET token=NULL,lease_until=0 WHERE workflow=?",
                [id],
            )?;
        }
        let kind = if reason.is_some() {
            "workflow_paused"
        } else {
            "resumed"
        };
        for run in active_runs(tx, id)? {
            let run_id = run["run"].as_str().ok_or(Error::Stale)?;
            event(tx, run_id, kind, &json!({"reason":reason}))?;
        }
        if reason.is_none() {
            let current = Inputs::draft(tx, graph, project)?;
            resumed.extend(review::resume_pending(tx, graph, &current)?);
            let mut tasks = super::cascade::resume_deferred(tx, id)?;
            tasks.extend(super::cascade::wake(tx, id, None)?);
            if let Some(parent) = &graph.parent {
                tasks.extend(super::cascade::wake(tx, &parent.workflow, Some(id))?);
            }
            resumed.extend(tasks.into_iter().map(|task| json!({"next":task})));
        }
    }
    Ok(json!({
        "workflow": id, "paused": reason.is_some(), "reason": reason,
        "changed": changed > 0, "resumed": resumed
    }))
}

impl Store {
    pub fn workflow_doctor(&self, id: &str) -> Result<Value> {
        let state = self.read()?;
        let graph = graph(&state.project, id)?;
        let validation = crate::author::report::validate(graph)?;
        let mut issues = Vec::new();
        let mut warnings = Vec::new();
        let mut checks = Vec::new();
        let roles: Vec<_> = graph
            .nodes
            .iter()
            .map(|node| node.roles(&graph.platforms, &graph.roles))
            .collect();
        for node in &graph.nodes {
            for (id, paths) in &node.target_directories {
                if node
                    .target_roles
                    .as_ref()
                    .and_then(|r| r.get(id))
                    .is_some_and(|role| role == "跳过")
                {
                    continue;
                }
                for path in paths {
                    if !state
                        .config
                        .bindings
                        .iter()
                        .any(|b| b.platform == *id && b.directory.to_str() == Some(path))
                    {
                        issues.push(json!({"node":node.id,"platform":id,"directory":path,"reason":"节点选择的工程绑定已移除"}));
                    }
                }
            }
        }
        for (index, platform) in graph.platforms.iter().enumerate() {
            if (roles.iter().any(|r| r[index] == "开发")
                || roles.is_empty() && graph.roles[index] == "开发")
                && !state
                    .config
                    .bindings
                    .iter()
                    .any(|b| b.platform == platform.name())
            {
                warnings.push(json!({"platform":platform,"reason":"开发平台尚未绑定工程"}));
            }
        }
        for binding in &state.config.bindings {
            let index = graph
                .platforms
                .iter()
                .position(|p| p.name() == binding.platform);
            let active = if graph.nodes.is_empty() {
                binding.platform == "shared" || index.is_some_and(|i| graph.roles[i] != "跳过")
            } else {
                graph.nodes.iter().zip(&roles).any(|(node, roles)| {
                    let included = if binding.platform == "shared" {
                        node.shared_role() != "跳过"
                    } else {
                        index.is_some_and(|i| roles[i] != "跳过")
                    };
                    included
                        && node
                            .target_directories
                            .get(&binding.platform)
                            .is_none_or(|dirs| {
                                dirs.iter().any(|d| binding.directory.to_str() == Some(d))
                            })
                })
            };
            if !active {
                continue;
            }
            let mut current = binding.clone();
            let mut check = json!({"platform":binding.platform,"directory":binding.directory,
                "repository":binding.repository,"baseBranch":binding.base_branch,"targetBranch":binding.target_branch,
                "buildConfigured":!binding.build_command.is_empty(),"testConfigured":!binding.test_command.is_empty()});
            match current.resolve() {
                Err(error) => {
                    issues.push(json!({"directory":binding.directory,"reason":error.to_string()}))
                }
                Ok(()) => {
                    check["currentRepository"] = json!(current.repository);
                    check["currentBranch"] = json!(current.branch);
                    if binding.repository != current.repository {
                        issues.push(
                            json!({"directory":binding.directory,"reason":"Git 仓库归属已变化"}),
                        );
                    } else if current.repository.is_none() {
                        warnings.push(
                            json!({"directory":binding.directory,"reason":"未识别到 Git 仓库"}),
                        );
                    } else if current.branch != binding.branch {
                        warnings.push(
                            json!({"directory":binding.directory,"reason":"当前分支与绑定时不同"}),
                        );
                    }
                }
            }
            checks.push(check);
        }
        let healthy = validation["complete"] == true && issues.is_empty() && warnings.is_empty();
        Ok(
            json!({"workflow":id,"revision":state.revision,"healthy":healthy,"validation":validation,
            "bindings":checks,"issues":issues,"warnings":warnings}),
        )
    }

    pub fn workflow_status(&self, id: &str, platforms: &[Platform]) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        let result = status(&tx, id, platforms, None)?.report;
        tx.commit()?;
        Ok(result)
    }

    /// Resolve the work offered by a client before confirmation. Creating runs
    /// repeats the checks in the write transaction, since another client can win.
    pub fn execution_options(
        &self,
        id: &str,
        revision: u64,
        platforms: &[Platform],
        node: Option<&str>,
    ) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        check_revision(&tx, revision)?;
        let WorkflowStatus {
            report,
            actions,
            first_ready,
        } = status(&tx, id, platforms, node)?;
        let ready = report["ready"].as_array().ok_or(Error::Stale)?;
        let mut suggested = Vec::new();
        if report["mode"] == 0 && report["enhancement"] != "swarm" {
            // The desktop manual action runs a single node on its ready platforms.
            let selected = ready
                .iter()
                .find(|t| t["node"].as_str() == node)
                .or_else(|| {
                    ready
                        .iter()
                        .find(|t| t["node"].as_str() == first_ready.as_deref())
                });
            if let Some(selected) = selected {
                suggested.extend(ready.iter().filter(|t| t["node"] == selected["node"]));
            }
        } else {
            let (targets, _) = workflow_targets(&report)?;
            for target in targets {
                if let Some(item) = ready
                    .iter()
                    .find(|t| t["node"] == target.node && t["platform"] == target.platform.name())
                {
                    suggested.push(item);
                }
            }
        }
        let result = json!({
            "ready": ready.iter().filter(|item| item["startsSubflow"].is_null()).collect::<Vec<_>>(),
            "suggested": suggested, "actions":actions,
            "paused":report["paused"],"pauseReason":report["pauseReason"],
            "complete":report["complete"],"archived":report["archived"]
        });
        tx.commit()?;
        Ok(result)
    }

    pub fn run_workflow(
        &mut self,
        request_id: &str,
        id: &str,
        revision: u64,
        draft: bool,
        platforms: &[Platform],
        instruction: &str,
    ) -> Result<Value> {
        self.run_workflow_with(
            request_id,
            id,
            revision,
            draft,
            platforms,
            (instruction, None),
        )
    }

    pub fn run_workflow_with(
        &mut self,
        request_id: &str,
        id: &str,
        revision: u64,
        draft: bool,
        platforms: &[Platform],
        (instruction, execution): (&str, Option<super::Execution>),
    ) -> Result<Value> {
        let mut request = json!({
            "workflowRun": id, "revision": revision, "draft": draft,
            "platforms": platforms, "instruction": instruction
        });
        if let Some(settings) = &execution {
            request["execution"] = json!(settings);
        }
        self.write_run(request_id, request, |tx| {
            schedule(tx, id, revision, draft, platforms, instruction, execution)
        })
    }

    pub fn set_workflow_pause(
        &mut self,
        request_id: &str,
        id: &str,
        reason: Option<&str>,
    ) -> Result<Value> {
        let request = json!({"workflowPause":id,"reason":reason});
        let mut result = self.write_run(request_id, request, |tx| {
            let state = read_project(tx)?;
            let graph = graph(&state.project, id)?;
            if graph.archived_at.is_some() {
                return Err(Error::invalid("请先恢复已归档的工作流"));
            }
            change_pause(tx, graph, &state.project, reason)
        })?;
        if reason.is_none() {
            self.resume_acceptance(&mut result, &[id.to_string()])?;
        }
        Ok(result)
    }

    pub fn retry_run(
        &mut self,
        request_id: &str,
        run: &str,
        revision: Option<u64>,
        instruction: &str,
    ) -> Result<Value> {
        self.retry_with_workspace(request_id, run, revision, instruction, false)
    }

    pub fn retry_with_workspace(
        &mut self,
        request_id: &str,
        run: &str,
        revision: Option<u64>,
        instruction: &str,
        reuse: bool,
    ) -> Result<Value> {
        self.retry_assigned(request_id, run, revision, instruction, reuse, None)
    }

    pub fn retry_assigned(
        &mut self,
        request_id: &str,
        run: &str,
        revision: Option<u64>,
        instruction: &str,
        reuse: bool,
        main_session: Option<&str>,
    ) -> Result<Value> {
        let mut request = json!({"retry":run,"revision":revision,"instruction":instruction});
        if let Some(id) = main_session {
            request["mainSession"] = json!(id);
        }
        if reuse {
            request["reuseWorkspace"] = json!(true);
        }
        // Keep cleanup and reservation mutually exclusive through the SQLite commit.
        let _guard = if reuse {
            Some(super::git::cleanup_lock(self.database_path()?)?)
        } else {
            None
        };
        let mut retire = false;
        let next = self.write_run(request_id, request, |tx| {
            if let Some(expected) = revision {
                check_revision(tx, expected)?;
            }
            with_run_project(tx, run, |row| {
                let result = retry(tx, run, row, instruction, reuse, main_session)?;
                retire = result["retireWorkspace"] == true;
                Ok(result)
            })
        })?;
        // Never delete a workspace before the retry commits. A cached request
        // skips this closure. The desktop sweeper can finish interrupted work.
        if retire
            && let Err(error) = self
                .database_path()
                .and_then(|path| super::git::retire_failed_worktrees(path, run))
        {
            eprintln!("旧工作区回收失败 {error}");
        }
        Ok(next)
    }
}

fn workflow_targets(report: &Value) -> Result<(Vec<Target>, Vec<Value>)> {
    let nodes = report["nodes"].as_array().ok_or(Error::Stale)?;
    let mut targets = Vec::new();
    let mut skipped = Vec::new();
    for platform in Vec::<Platform>::deserialize(&report["platformIds"])? {
        let name = platform.name();
        if report["platforms"][name].is_null() {
            continue;
        }
        if report["enhancement"] == "swarm" {
            let before = targets.len();
            for item in nodes
                .iter()
                .filter(|item| item["platform"] == name && item["status"] == "ready")
            {
                targets.push(Target::deserialize(item)?);
            }
            if before == targets.len() {
                skipped.push(json!({"platform":platform,"reason":"没有就绪节点"}));
            }
            continue;
        }
        let busy = report["mode"] != 0
            && nodes
                .iter()
                .any(|item| item["platform"] == name && item["run"].is_string());
        let ready = nodes
            .iter()
            .find(|item| item["platform"] == name && item["status"] == "ready");
        if let Some(item) = ready
            && !busy
        {
            targets.push(Target::deserialize(item)?);
        } else {
            let reason = if busy {
                "已有运行"
            } else {
                "没有就绪节点"
            };
            skipped.push(json!({"platform":platform,"reason":reason}));
        }
    }
    Ok((targets, skipped))
}

// A retry can apply new environment settings, while task, plan, upstream
// results and repository scope must still match the failed attempt.
fn retry_context(mut context: Value) -> Value {
    if let Some(node) = context["node"].as_object_mut() {
        node.remove("taskNetwork");
    }
    if let Some(bindings) = context["development"]["bindings"].as_array_mut() {
        for binding in bindings.iter_mut().filter_map(Value::as_object_mut) {
            for field in [
                "preparation",
                "requiredTools",
                "dependencyPaths",
                "lockFile",
                "toolchain",
                "minFreeMb",
            ] {
                binding.remove(field);
            }
        }
    }
    context
}

fn retry(
    tx: &Transaction,
    run: &str,
    row: Value,
    instruction: &str,
    reuse: bool,
    main_session: Option<&str>,
) -> Result<Value> {
    if !matches!(
        row["status"].as_str(),
        Some("rejected" | "failed" | "cancelled")
    ) {
        return Err(Error::invalid("仅可重试已退回、失败或取消的运行"));
    }
    let newer: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs old JOIN runs newer
         ON old.workflow=newer.workflow AND old.node=newer.node AND old.platform=newer.platform
         WHERE old.id=? AND newer.rowid>old.rowid)",
        [run],
        |r| r.get(0),
    )?;
    if newer {
        return Err(Error::invalid("该平台已有更新的运行，请查看最新记录"));
    }
    let state = read_project(tx)?;
    let workflow = row["workflow"].as_str().ok_or(Error::Stale)?;
    let graph = graph(&state.project, workflow)?;
    let current = Inputs::draft(tx, graph, &state.project)?;
    let target = Target::deserialize(&row)?;
    let input = &row["input"];
    if current.context(&target).map(retry_context).ok()
        != Some(retry_context(input["context"].clone()))
    {
        return Err(Error::Stale);
    }
    let reason = row["review"]["note"]
        .as_str()
        .or_else(|| row["result"]["verification"]["summary"].as_str())
        .or_else(|| row["result"]["summary"].as_str())
        .unwrap_or("上一次运行已取消");
    let instructions = [
        input["instruction"].as_str().unwrap_or_default(),
        reason,
        row["result"]["verification"]["next"]
            .as_str()
            .or_else(|| row["result"]["next"].as_str())
            .unwrap_or_default(),
        instruction,
    ]
    .into_iter()
    .filter(|s| !s.trim().is_empty())
    .collect::<Vec<_>>()
    .join("\n");
    let draft = row["source"] == "draft";
    let main_request;
    let execution = if let Some(id) = main_session {
        if row["phase"] != "develop" || row["status"] != "failed" || row["instanceId"].is_string() {
            return Err(Error::invalid("仅普通开发任务失败后可改由总会话接手"));
        }
        let main = state
            .project
            .flows
            .iter()
            .find(|f| f.draft.id == workflow)
            .and_then(|f| f.main_agent.as_ref())
            .filter(|s| s.session_id == id && s.source == "desktop" && s.provider != "custom")
            .ok_or(Error::Stale)?;
        main_request = json!({"mode":"session","provider":main.provider,"sessionPolicy":"fixed","sessionId":main.session_id});
        Some(&main_request)
    } else if row["phase"] == "verify" {
        row["result"]
            .get("developerRequest")
            .filter(|v| v.is_object())
    } else {
        row["execution"].get("request")
    };
    let start = Start {
        workflow: workflow.to_owned(),
        revision: if draft {
            state.revision
        } else {
            row["revision"].as_u64().ok_or(Error::Stale)?
        },
        draft,
        scope: Scope::deserialize(&input["scope"])?,
        workflow_platforms: input
            .get("workflowPlatforms")
            .map(Vec::deserialize)
            .transpose()?
            .unwrap_or_default(),
        rerun: input["rerun"] == true,
        execution: execution
            .or_else(|| input.get("execution"))
            .cloned()
            .map(serde_json::from_value)
            .transpose()?,
        targets: vec![target],
        instruction: instructions,
    };
    let mut next = start_with_retry(tx, &start, Some(run))?[0].take();
    if reuse {
        let id = next["run"].as_str().ok_or(Error::Stale)?;
        super::git::reserve_previous(tx, &row, id)?;
        next["reusedWorkspace"] = json!(true);
    } else if row["status"] == "failed" && row["input"]["gitManaged"] == true {
        next["retireWorkspace"] = json!(true);
    }
    next["retryOf"] = json!(run);
    event(tx, run, "retried", &next)?;
    Ok(next)
}
