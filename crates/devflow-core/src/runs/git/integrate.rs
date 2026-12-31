use super::{Archive, diff, recheck::IntegrationCheck, repo, staging};
use crate::{
    Error, Graph, PlanRef, Record, Result, Store,
    code::CodeLink,
    runs::{Platform, Target, event, occupied, review},
    storage::{check_revision, persist_with_stale_runs, read_project},
};
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
pub struct Rollback {
    pub workflow: String,
    pub node: String,
    pub platform: Platform,
    pub plan: String,
    pub revision: u64,
    #[serde(default)]
    pub note: String,
    #[serde(rename = "expectedHeads", default)]
    pub expected_heads: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Update {
    pub repository: PathBuf,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) stage: Option<staging::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) incoming: Option<staging::Incoming>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_root: Option<PathBuf>,
    pub old: String,
    pub new: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot: Option<String>,
    #[serde(flatten)]
    delivery: Option<repo::Delivery>,
    pub files: Vec<Value>,
    pub directories: Vec<PathBuf>,
    pub recheck: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Integration {
    pub workflow: String,
    pub node: String,
    pub platform: Platform,
    pub from_plan: String,
    pub to_plan: String,
    pub from_run: Option<String>,
    pub to_run: Option<String>,
    pub updates: Vec<Update>,
    pub links: Vec<Value>,
}

fn string(value: &Value) -> Result<&str> {
    value.as_str().ok_or(Error::Stale)
}

fn subject(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn delivery_message(request: &Value, row: &Value) -> Result<String> {
    if let Some(message) = request["commitMessage"].as_str() {
        return Ok(message.to_owned());
    }
    // Reports predating this field could contain arbitrary extension data.
    if let Some(message) = row["result"]["commitMessage"].as_str()
        && let Ok(message) = crate::runs::report::commit_message(message, string(&row["run"])?)
    {
        return Ok(message);
    }
    Ok(format!(
        "[{}] {}",
        string(&row["platform"])?,
        subject(string(&row["nodeName"])?)
    ))
}

impl Integration {
    pub(super) fn prepare_links(&mut self, db: &Path) -> Result<()> {
        let root = db.with_file_name("CodeLinks");
        for update in &mut self.updates {
            for file in &mut update.files {
                let source = update
                    .source_root
                    .as_ref()
                    .unwrap_or(&update.repository)
                    .join(string(&file["path"])?);
                if file["binary"] == true
                    || file["symlink"] == true
                    || CodeLink::validate(&source).is_err()
                {
                    continue;
                }
                let before = string(&file["before"])?;
                let after = string(&file["after"])?;
                let deleted = file["kind"] == "deleted";
                let blob = if deleted { before } else { after };
                let size = repo::git(&update.repository, &["cat-file", "-s", blob])?;
                if size.trim().parse::<u64>().map_err(|_| Error::Stale)?
                    > crate::code::MAX_SOURCE_BYTES
                {
                    file["linkSkipped"] = json!("文件超过 8 MiB");
                    continue;
                }
                let content = repo::bytes(&update.repository, &["cat-file", "blob", blob])?;
                let content = match CodeLink::text(content) {
                    Ok(content) => content,
                    Err(error) => {
                        file["linkSkipped"] = json!(error.to_string());
                        continue;
                    }
                };
                let patch = diff::blob_diff(&update.repository, before, after)?;
                let link = CodeLink::from_git(
                    &root,
                    &source,
                    content.as_bytes(),
                    &patch,
                    &format!("Git {}", &update.old[..10]),
                )?;
                let mut detail = link.reference();
                detail["source"] = json!(source);
                detail["path"] = file["path"].clone();
                detail["reportRun"] = json!(self.to_run);
                detail["oldLines"] = file["oldLines"].clone();
                detail["lines"] = file["lines"].clone();
                self.links.push(detail);
            }
        }
        Ok(())
    }

    pub(crate) fn attach(&self, tx: &Transaction, graph: &mut Graph, run: &str) -> Result<()> {
        let index = self.platform.index_in(&graph.platforms)?;
        let node = graph
            .nodes
            .iter_mut()
            .find(|n| n.id == self.node)
            .ok_or(Error::Stale)?;
        let plan = node
            .plans
            .iter_mut()
            .find(|p| p.id == self.to_plan)
            .ok_or(Error::Stale)?;
        for detail in &self.links {
            let links = plan
                .extra
                .entry("codeLinks")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or_else(|| Error::invalid("方案关联格式错误"))?;
            links.push(
                json!({"id":detail["id"],"name":detail["name"],"platform":index,
                "reportRun":run,"marks":""}),
            );
            let mut event_detail = detail.clone();
            event_detail["platform"] = json!(index);
            event(tx, run, "code_linked", &event_detail)?;
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn integrate_review(
        &mut self,
        id: &str,
        request: Value,
        preview: bool,
        row: &Value,
        verified: &[String],
    ) -> Result<Value> {
        // Serialize destination reads with journal writes. A sibling's Git index lock
        // during fast-forward should cause a retry, not a dirty-worktree pause.
        let lock = self.git_lock()?;
        check_revision(
            &self.0,
            request["review"]["revision"].as_u64().ok_or(Error::Stale)?,
        )?;
        let run = string(&row["run"])?;
        let context = &row["input"]["context"];
        let mut change = Integration {
            workflow: string(&row["workflow"])?.into(),
            node: string(&row["node"])?.into(),
            platform: Platform::deserialize(&row["platform"])?,
            from_plan: string(&context["node"]["livePlan"]["id"])?.into(),
            to_plan: string(&row["plan"])?.into(),
            from_run: context["acceptedRun"].as_str().map(str::to_owned),
            to_run: Some(run.into()),
            updates: vec![],
            links: vec![],
        };
        let archives = Vec::<Archive>::deserialize(&row["result"]["git"])?;
        if archives.is_empty() {
            return Err(Error::Stale);
        }
        let mut actual = vec![];
        let automatic = request["autoSubmit"].is_string();
        let previous = IntegrationCheck::from_row(row)?;
        let message = delivery_message(&request, row)?;
        for archive in archives {
            let intact = archive.intact()?;
            let checkout = archive.checkout;
            let root = &checkout.repository;
            checkout.validate()?;
            if let Some(incoming) = &checkout.incoming
                && repo::stage_head(root, &incoming.reference)?.as_ref() != Some(&incoming.tip)
            {
                return Err(Error::invalid(
                    "子工作流集成引用已改变，请核对后重新执行父任务",
                ));
            }
            let tree = repo::git(
                root,
                &["rev-parse", &format!("{}^{{tree}}", archive.commit)],
            )?;
            // Older versions verified in a separate directory. A single-tree
            // run may now be on the trial merge, while its delta still comes
            // from the original archived development commit.
            let trial = previous.find(root).filter(|_| {
                row["workspace"]["repositories"]
                    .as_array()
                    .is_some_and(|items| {
                        items
                            .iter()
                            .any(|item| item["root"] == json!(checkout.root))
                    })
            });
            let expected = if let Some(trial) = trial {
                trial.verify_ref()?;
                repo::git(root, &["rev-parse", &format!("{}^{{tree}}", trial.new)])?
            } else {
                tree.clone()
            };
            if repo::tree(&checkout.root)? != expected || !intact {
                return Err(Error::invalid(
                    "提交后的隔离目录、Git 引用或补丁已改变，请核对后重新提交验收",
                ));
            }
            let files = diff::files(root, &checkout.base, &archive.commit, &checkout.directories)?;
            actual.extend_from_slice(&files);
            let (old, stage) = staging::destination(&self.0, row, &checkout)?;
            let recheck = old != checkout.base;
            let target_tree = if !recheck {
                tree
            } else if checkout.base == archive.commit {
                repo::git(root, &["rev-parse", &format!("{old}^{{tree}}")])?
            } else {
                repo::merge(root, &old, &checkout.base, &archive.commit)?
            };
            let checked = previous
                .find(root)
                .filter(|t| t.old == old)
                .map(|trial| trial.checked_commit(&target_tree))
                .transpose()?;
            // Child tasks advance only a private integration ref. The root
            // publishes the accepted tree as a single commit on the target.
            let (new, delivery) = if stage.is_none() {
                repo::deliver(root, &old, &target_tree, &message, checked.as_deref())?
            } else if !recheck {
                (archive.commit.clone(), None)
            } else if let Some(id) = checked {
                (id, None)
            } else {
                (
                    repo::snapshot(root, &old, &target_tree, "DevFlow · 子工作流集成")?,
                    None,
                )
            };
            let files = if recheck {
                diff::files(root, &old, &new, &checkout.directories)?
            } else {
                files
            };
            if recheck && !preview && !automatic && !verified.contains(&old) {
                return Err(Error::invalid(format!(
                    "集成目标与开发基线不同，请先 --dry-run 核对试集成结果，复验后指定 --verified-head {old}"
                )));
            }
            super::check_references(&context["development"], &files)?;
            change.updates.push(Update {
                repository: checkout.repository,
                branch: checkout.branch,
                source_root: stage.is_some().then_some(checkout.root),
                stage,
                incoming: checkout.incoming,
                old,
                new,
                snapshot: Some(archive.commit),
                delivery,
                files,
                directories: checkout.directories,
                recheck,
            });
        }
        if json!(actual) != row["result"]["files"] {
            return Err(Error::invalid("实际代码与验收清单不一致"));
        }
        if request["commitMessage"].is_string() && change.updates.iter().all(|u| u.stage.is_some())
        {
            return Err(Error::invalid(
                "子任务仅合入临时引用，请在根任务验收时设置提交说明",
            ));
        }
        self.apply_git(lock, id, request, preview, change)
    }

    pub fn rollback_plan(&mut self, id: &str, rollback: &Rollback, preview: bool) -> Result<Value> {
        let request = json!({"rollback":rollback});
        if let Some(receipt) = Self::request_receipt(&self.0, id, request.clone(), preview)?.1 {
            return Ok(receipt);
        }
        check_revision(&self.0, rollback.revision)?;
        if rollback.note.encode_utf16().count() > 1000 {
            return Err(Error::invalid("决策记录不能超过 1000 字符"));
        }
        let state = self.read()?;
        let graph = &state
            .project
            .flows
            .iter()
            .find(|f| f.draft.id == rollback.workflow)
            .ok_or(Error::Stale)?
            .draft;
        let node = graph
            .nodes
            .iter()
            .find(|n| n.id == rollback.node)
            .ok_or(Error::Stale)?;
        let p = rollback.platform.index_in(&graph.platforms)?;
        let Some(PlanRef::Id(live)) = &node.live[p] else {
            return Err(Error::Stale);
        };
        let target = node
            .plans
            .iter()
            .find(|plan| plan.id == rollback.plan)
            .ok_or(Error::Stale)?;
        let roles = node.roles(&graph.platforms, &graph.roles);
        if graph.archived_at.is_some()
            || roles[p] != "开发"
            || target.draft
            || target.unconfigured
            || !target.targets.contains(&p)
            || live == &target.id
            || target.extra.get("abandoned") == Some(&Value::Bool(true))
            || target
                .extra
                .get("pendingTargets")
                .and_then(Value::as_array)
                .is_some_and(|list| list.contains(&json!(p)))
        {
            return Err(Error::invalid("请选择该开发端已归档的历史方案"));
        }
        let mut change = Integration {
            workflow: rollback.workflow.clone(),
            node: rollback.node.clone(),
            platform: rollback.platform.clone(),
            from_plan: live.clone(),
            to_plan: target.id.clone(),
            from_run: node
                .extra
                .get("acceptedRuns")
                .and_then(|v| v[rollback.platform.name()].as_str())
                .map(str::to_owned),
            to_run: None,
            updates: vec![],
            links: vec![],
        };
        let history = {
            let mut stmt=self.0.prepare("SELECT body FROM git_operations WHERE workflow=? AND node=? AND platform=? AND phase='applied' ORDER BY seq DESC")?;
            stmt.query_map(
                params![rollback.workflow, rollback.node, rollback.platform.name()],
                |row| row.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let development = state.config.development(
            &rollback.platform,
            &graph.platforms,
            &json!(roles),
            &json!(node),
        );
        let mut updates = BTreeMap::<PathBuf, Update>::new();
        let mut cursor = (change.from_plan.clone(), change.from_run.clone());
        for raw in history {
            let prior: Integration = serde_json::from_str(&raw)?;
            if cursor != (prior.to_plan, prior.to_run) {
                return Err(Error::invalid(
                    "方案历史与当前生效记录不连续，请核对 Git 档案",
                ));
            }
            for step in prior.updates {
                let root = &step.repository;
                let mut allowed = vec![];
                for binding in development["bindings"].as_array().into_iter().flatten() {
                    if binding["role"] != "仅参考"
                        && binding["repository"] == json!(root)
                        && binding["targetBranch"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .or_else(|| binding["branch"].as_str())
                            == Some(&step.branch)
                    {
                        allowed.push(super::path(&binding["subdirectory"])?);
                    }
                }
                if allowed.is_empty() {
                    return Err(Error::invalid(
                        "工程仓库或目标分支与历史方案不同，请核对配置",
                    ));
                }
                if !updates.contains_key(root) {
                    let mut stage = step.stage.clone();
                    let old = if let Some(target) = &mut stage {
                        if let Some(latest) = staging::latest(
                            &self.0,
                            &rollback.workflow,
                            rollback.platform.name(),
                            root,
                            &step.branch,
                        )? {
                            target.reference = latest.reference;
                            target.base = latest.base;
                            target.create = false;
                            latest.tip
                        } else if step.old == step.new {
                            step.old.clone()
                        } else {
                            return Err(Error::Stale);
                        }
                    } else {
                        repo::head(root, &step.branch)?
                    };
                    updates.insert(
                        root.clone(),
                        Update {
                            repository: root.clone(),
                            branch: step.branch.clone(),
                            stage,
                            incoming: None,
                            source_root: None,
                            new: old.clone(),
                            old,
                            snapshot: None,
                            delivery: None,
                            files: vec![],
                            directories: allowed,
                            recheck: false,
                        },
                    );
                }
                let update = updates.get_mut(root).unwrap();
                if update.branch != step.branch || update.stage.is_some() != step.stage.is_some() {
                    return Err(Error::Stale);
                }
                if step.old != step.new {
                    if step.stage.as_ref().map(|s| &s.reference)
                        != update.stage.as_ref().map(|s| &s.reference)
                    {
                        return Err(Error::Stale);
                    }
                    repo::ancestor(root, &step.new, &update.old)?;
                    let tree = repo::merge(root, &update.new, &step.new, &step.old)?;
                    update.new = repo::snapshot(root, &update.old, &tree, "DevFlow · 回退试集成")?;
                }
            }
            cursor = (prior.from_plan, prior.from_run);
            if cursor.0 == change.to_plan {
                break;
            }
        }
        if cursor.0 != change.to_plan || updates.is_empty() {
            return Err(Error::invalid(
                "该方案缺少连续的 Git 变更记录，无法自动回退",
            ));
        }
        change.to_run = cursor.1;
        let message = format!(
            "revert({}): {} → {}",
            rollback.platform.name(),
            subject(&node.name),
            subject(&target.title)
        );
        for mut update in updates.into_values() {
            if update.stage.is_none() && update.old != update.new {
                let tree = repo::git(
                    &update.repository,
                    &["rev-parse", &format!("{}^{{tree}}", update.new)],
                )?;
                (update.new, update.delivery) =
                    repo::deliver(&update.repository, &update.old, &tree, &message, None)?;
            }
            update.files = diff::files(
                &update.repository,
                &update.old,
                &update.new,
                &update.directories,
            )?;
            super::check_references(&development, &update.files)?;
            change.updates.push(update);
        }
        if !rollback.expected_heads.is_empty()
            && !change
                .updates
                .iter()
                .map(|update| &update.old)
                .eq(&rollback.expected_heads)
        {
            return Err(Error::invalid("预览后目标分支已改变，请重新核对回退范围"));
        }
        self.apply_git(self.git_lock()?, id, request, preview, change)
    }
}

pub(super) fn rollback(
    tx: &Transaction,
    id: &str,
    rollback: &Rollback,
    change: &Integration,
    preview: bool,
) -> Result<Value> {
    check_revision(tx, rollback.revision)?;
    let target = Target {
        node: rollback.node.clone(),
        platform: rollback.platform.clone(),
        plan: rollback.plan.clone(),
    };
    if occupied(tx, &change.workflow, &target)? {
        return Err(Error::Occupied);
    }
    let mut project = read_project(tx)?.project;
    let graph = &mut project
        .flows
        .iter_mut()
        .find(|f| f.draft.id == change.workflow)
        .ok_or(Error::Stale)?
        .draft;
    let node = graph
        .nodes
        .iter_mut()
        .find(|n| n.id == change.node)
        .ok_or(Error::Stale)?;
    let p = change.platform.index_in(&graph.platforms)?;
    if node.live[p] != Some(PlanRef::Id(change.from_plan.clone())) {
        return Err(Error::Stale);
    }
    node.live[p] = Some(PlanRef::Id(change.to_plan.clone()));
    node.states[p] = "done".into();
    let accepted = node
        .extra
        .entry("acceptedRuns")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(Error::Stale)?;
    if let Some(run) = &change.to_run {
        accepted.insert(change.platform.name().into(), json!(run));
    } else {
        accepted.remove(change.platform.name());
    }
    let detail = json!({"source":"git","from":change.from_plan,"plan":change.to_plan,"platform":change.platform,
        "requestId":id,"git":change.updates,"note":rollback.note});
    if let Some(run) = change.from_run.as_ref().or(change.to_run.as_ref()) {
        event(tx, run, "rollback", &detail)?;
    }
    let history = Record {
        label: format!("{} · {} · 回退方案", node.name, change.platform.label()),
        note: format!(
            "{} → {}\n{}",
            change.from_plan, change.to_plan, rollback.note
        ),
        time: tx.query_row(
            "SELECT strftime('%m/%d %H:%M','now','localtime')",
            [],
            |r| r.get(0),
        )?,
        extra: serde_json::from_value(
            json!({"source":"git","requestId":id,"platform":change.platform,"plan":change.to_plan}),
        )?,
    };
    node.history.insert(0, history.clone());
    graph.history.insert(0, history);
    let verify = review::verify_downstream(graph, &target)?;
    let link = graph.parent.clone();
    project.recheck_parents(link)?;
    let (revision, stale) = persist_with_stale_runs(tx, project, rollback.revision, "rollback")?;
    Ok(
        json!({"requestId":id,"workflow":change.workflow,"node":change.node,"platform":change.platform,
        "plan":change.to_plan,"previousPlan":change.from_plan,"acceptedRun":change.to_run,"verifyNodes":verify,
        "staleRuns":stale,"dryRun":preview,"revision":if preview{rollback.revision}else{revision}}),
    )
}
