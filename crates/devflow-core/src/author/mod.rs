//! Agent editing operates on the current draft and shares the desktop save path.
mod batch;
pub use batch::Proposal;
mod definition;
pub(crate) mod report;

use rusqlite::{OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::{
    Error, Graph, Node, Project, Record, Result, Snapshot, Store, Workflow,
    storage::{check_revision, persist_with_stale_runs, read_project},
};
pub use definition::{Config, Definition, NodeFields, NodeInput, PlanFields, PlanInput};

#[derive(Debug, Serialize, Deserialize)]
pub enum Edit {
    Generate(Definition),
    Subflow {
        parent: crate::ParentPlan,
        definition: Definition,
    },
    GenerateBound {
        definition: Definition,
        session: crate::AgentSession,
    },
    Agent {
        workflow: String,
        config: Option<Config>,
        session: Option<crate::AgentSession>,
    },
    #[serde(skip_deserializing)]
    Batch {
        workflow: String,
        operations: Vec<Change>,
    },
    #[serde(skip_deserializing)]
    Replan {
        workflow: String,
        operations: Vec<Change>,
    },
    Modify {
        workflow: String,
        change: Change,
    },
    Delete {
        workflow: String,
    },
    Archive {
        workflow: String,
    },
    Restore {
        workflow: String,
        name: Option<String>,
    },
    Snapshot {
        workflow: String,
        name: String,
    },
    RestoreSnapshot {
        workflow: String,
        snapshot: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Change {
    Workflow(Config),
    AddNode(NodeInput),
    UpdateNode {
        node: String,
        fields: NodeFields,
    },
    DeleteNode(String),
    DeleteNodes(Vec<String>),
    Connect([String; 2]),
    Disconnect([String; 2]),
    DeletePlan {
        node: String,
        plan: String,
    },
    AddPlan {
        node: String,
        input: PlanInput,
    },
    UpdatePlan {
        node: String,
        plan: String,
        fields: PlanFields,
    },
}

fn task<'a>(nodes: &'a mut [Node], id: &str) -> Result<&'a mut Node> {
    nodes
        .iter_mut()
        .find(|n| n.id == id)
        .ok_or_else(|| Error::Missing(format!("找不到任务节点「{id}」")))
}

fn remove_node(graph: &mut Graph, id: &str) -> Result<()> {
    let index = graph
        .nodes
        .iter()
        .position(|node| node.id == id)
        .ok_or_else(|| Error::Missing(format!("找不到任务节点「{id}」")))?;
    graph.nodes.remove(index);
    graph.edges.retain(|[from, to]| from != id && to != id);
    Ok(())
}

impl Change {
    fn apply(
        self,
        graph: &mut Graph,
        defaults: &crate::ProjectConfig,
        id: Uuid,
        result: &mut Value,
    ) -> Result<&'static str> {
        Ok(match self {
            Self::Workflow(config) => {
                config.apply(graph, defaults)?;
                "更新工作流配置"
            }
            Self::AddNode(mut input) => {
                let dependencies = std::mem::take(&mut input.depends_on);
                let mut node = input.build(id, graph, defaults)?;
                if let Some(y) = graph.nodes.iter().map(|n| n.y).reduce(f64::max) {
                    node.y = y + 226.;
                }
                for parent in dependencies {
                    graph.edges.push([parent, node.id.clone()]);
                }
                result["node"] = json!(node.id);
                graph.nodes.push(node);
                "新建任务节点"
            }
            Self::UpdateNode { node, fields } => {
                let target = task(&mut graph.nodes, &node)?;
                let was_blank = target.unconfigured;
                fields.apply(target)?;
                let configured = !target.unconfigured;
                result["node"] = json!(node);
                if was_blank && configured {
                    "完成节点配置"
                } else {
                    "更新节点配置"
                }
            }
            Self::DeleteNode(node) => {
                remove_node(graph, &node)?;
                result["node"] = json!(node);
                "删除任务节点"
            }
            Self::DeleteNodes(nodes) => {
                for node in &nodes {
                    remove_node(graph, node)?;
                }
                result["nodes"] = json!(nodes);
                "删除任务节点"
            }
            Self::Connect(edge) => {
                graph.edges.push(edge);
                "添加依赖"
            }
            Self::Disconnect(edge) => {
                let index = graph
                    .edges
                    .iter()
                    .position(|e| e == &edge)
                    .ok_or_else(|| Error::Missing("依赖不存在".into()))?;
                graph.edges.remove(index);
                "移除依赖"
            }
            Self::DeletePlan { node, plan } => {
                let target = task(&mut graph.nodes, &node)?;
                let index = target
                    .plans
                    .iter()
                    .position(|p| p.id == plan)
                    .ok_or_else(|| Error::Missing("方案不存在".into()))?;
                let candidate = &target.plans[index];
                if !candidate.draft
                    || candidate
                        .extra
                        .get("pendingTargets")
                        .and_then(Value::as_array)
                        .is_some_and(|v| !v.is_empty())
                {
                    return Err(Error::invalid("仅可删除尚未执行的候选方案"));
                }
                target.plans.remove(index);
                result["node"] = json!(node);
                result["plan"] = json!(plan);
                "删除候选方案"
            }
            Self::AddPlan { node, input } => {
                let target = task(&mut graph.nodes, &node)?;
                let roles = target.roles(&graph.platforms, &graph.roles);
                input.append(target, &graph.platforms, &roles, id.to_string())?;
                result["node"] = json!(node);
                result["plan"] = json!(id.to_string());
                "新建平行方案"
            }
            Self::UpdatePlan { node, plan, fields } => {
                let target = task(&mut graph.nodes, &node)?;
                let roles = target.roles(&graph.platforms, &graph.roles);
                let candidate = target
                    .plans
                    .iter_mut()
                    .find(|p| p.id == plan)
                    .ok_or_else(|| Error::Missing("方案不存在".into()))?;
                let was_blank = candidate.unconfigured;
                fields.apply(candidate, &graph.platforms, &roles)?;
                result["node"] = json!(node);
                result["plan"] = json!(plan);
                if was_blank {
                    "完成平行方案配置"
                } else {
                    "编辑方案信息"
                }
            }
        })
    }
}

fn empty_project(id: &str) -> Project {
    Project {
        group_id: String::new(),
        project: "我的项目".into(),
        flows: vec![],
        images: vec![],
        memory: vec![],
        preferences: serde_json::Map::from_iter([
            ("current".into(), json!(id)),
            ("theme".into(), json!("自动")),
            ("selection".into(), Value::Null),
            ("focused".into(), json!(-1)),
            ("expandedPlans".into(), json!([])),
        ]),
    }
}

fn plan_edit_note(change: &Value) -> String {
    let before = &change["before"];
    let after = &change["after"];
    let mut lines = Vec::new();
    for (key, label) in [
        ("title", "名称"),
        ("description", "实现方案"),
        ("note", "备注"),
    ] {
        let old = before[key].as_str().unwrap_or_default();
        let new = after[key].as_str().unwrap_or_default();
        if old != new {
            lines.push(format!("{label}　{old} → {new}"));
        }
    }
    if before["diagram"] != after["diagram"]
        && let Some(title) = after["diagram"]["title"].as_str()
    {
        lines.push(format!("方案图示　{title}"));
    }
    if lines.is_empty() {
        return after["title"].as_str().unwrap_or_default().to_owned();
    }
    lines.join("\n")
}

fn restore_snapshot(project: &Project, index: usize, snapshot: &str) -> Result<Graph> {
    let flow = &project.flows[index];
    let snap = flow
        .snapshots
        .iter()
        .find(|s| s.id == snapshot)
        .ok_or_else(|| Error::Missing("快照不存在".into()))?;
    let mut restored = snap.body.clone();
    restored.parent.clone_from(&flow.draft.parent);
    restored.archived_at = None;
    restored.published = flow.draft.published;
    if restored.parent.is_none()
        && project.flows.iter().any(|other| {
            other.draft.parent.is_none()
                && other.draft.id != flow.draft.id
                && other.draft.archived_at.is_none()
                && other.draft.name.trim().nfc().eq(restored.name.trim().nfc())
        })
    {
        restored.name.clone_from(&flow.draft.name);
    }
    Ok(restored)
}

pub(crate) fn edit_id(request_id: &str) -> Uuid {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("devflow/edit/{request_id}").as_bytes(),
    )
}

pub(crate) fn describe_nodes(graph: &Graph) -> Value {
    Value::Array(
        graph
            .nodes
            .iter()
            .map(|node| {
                json!({
                    "node": node.id, "name": node.name, "agent": node.agent,
                    "goal":node.goal(),"requirements":node.requirements,"materials":node.materials,
                    "checks": node.checks, "acceptance": node.extra.get("acceptance"),
                    "taskNetwork":node.extra.get("taskNetwork"),
                    "worktreeMode":node.extra.get("worktreeMode"),
                    "targetRoles": node.target_roles, "targetDirectories": node.target_directories
                })
            })
            .collect(),
    )
}

fn describe_creation(
    result: &mut Value,
    flows: &[Workflow],
    maps: Vec<Value>,
    batch: bool,
) -> Result<()> {
    let mut graphs = flows.iter().zip(maps);
    if !batch && let Some((_, ids)) = graphs.next() {
        result["nodeIds"] = ids;
    }
    let mut children = vec![];
    let mut incomplete = vec![];
    for (flow, ids) in graphs {
        let graph = &flow.draft;
        let validation = report::validate(graph)?;
        if validation["complete"] != true {
            incomplete.push(json!({"name":graph.name,"workflow":graph.id,"validation":validation}));
        }
        let mut child = if batch {
            // The desktop needs the actual plans, checks and dependency graph.
            serde_json::to_value(graph)?
        } else {
            json!({
                "workflow":graph.id, "parent":graph.parent, "name":graph.name,
                "nodeIds":ids, "nodes":describe_nodes(graph), "edges":graph.edges,
                "platforms":graph.platforms, "roles":graph.roles, "sourcePolicy":graph.source_policy,
                "worktreeMode":graph.extra.get("worktreeMode")
            })
        };
        child["validation"] = validation;
        children.push(child);
    }
    if !children.is_empty() {
        result["subflows"] = Value::Array(children);
    }
    if !incomplete.is_empty() {
        result["validation"]["complete"] = json!(false);
        result["validation"]["incompleteSubflows"] = Value::Array(incomplete);
    }
    Ok(())
}

pub(crate) fn apply_edit(
    tx: &Transaction,
    expected: u64,
    request_id: &str,
    edit: Edit,
    preview: bool,
    desktop: bool,
) -> Result<Value> {
    check_revision(tx, expected)?;
    // Dry runs and retries of the same request refer to identical objects.
    let id = edit_id(request_id);
    let (mut project, defaults) = if expected == 0 {
        (
            empty_project(&id.to_string()),
            crate::ProjectConfig::default(),
        )
    } else {
        let state = read_project(tx)?;
        (state.project, state.config)
    };
    let completed = report::completed_targets(&project);
    let mut result = json!({"requestId":request_id, "dryRun":preview, "baseRevision":expected});
    let time: String = tx.query_row(
        "SELECT strftime('%m/%d %H:%M','now','localtime')",
        [],
        |r| r.get(0),
    )?;
    let find = |workflow: &str| {
        project
            .flows
            .iter()
            .position(|f| f.draft.id == workflow)
            .ok_or_else(|| Error::Missing("工作流不存在".into()))
    };
    let replan = matches!(edit, Edit::Replan { .. });
    let batch = replan || matches!(edit, Edit::Batch { .. });
    let mut agent_change = None;
    let first_created = project.flows.len();
    let mut maps = Vec::new();
    let (edit, binding) = match edit {
        Edit::GenerateBound {
            definition,
            session,
        } => (Edit::Generate(definition), Some(session)),
        other => (other, None),
    };
    let (index, before, label) = match edit {
        Edit::GenerateBound { .. } => unreachable!(),
        Edit::Agent {
            workflow,
            session,
            config,
        } => {
            let index = find(&workflow)?;
            let flow = &mut project.flows[index];
            if flow.draft.archived_at.is_some() {
                return Err(Error::invalid("请先恢复已归档的工作流"));
            }
            let before = serde_json::to_value(&flow.draft)?;
            if let Some(config) = config {
                config.apply(&mut flow.draft, &defaults)?;
            }
            if flow.main_agent != session {
                agent_change = Some(
                    json!({"entity":"mainAgent","action":"update","before":flow.main_agent,"after":session}),
                );
                flow.main_agent = session;
            }
            (index, before, "更新工作流设置")
        }
        Edit::Replan {
            workflow,
            operations,
        }
        | Edit::Batch {
            workflow,
            operations,
        } => {
            let index = find(&workflow)?;
            let graph = &mut project.flows[index].draft;
            if graph.archived_at.is_some() {
                return Err(Error::invalid("请先恢复已归档的工作流"));
            }
            if !replan {
                batch::validate_session_proposal(tx, request_id, graph, &defaults, &operations)?;
            }
            let before = serde_json::to_value(&*graph)?;
            let children = batch::apply(graph, &defaults, id, operations, !replan)?;
            if replan {
                graph.topology()?;
                for change in report::diff(&before, graph)? {
                    let target = match change["entity"].as_str() {
                        Some("edge") => &change["to"],
                        Some("node") if change["action"] == "update" => &change["node"],
                        _ => continue,
                    };
                    let id = target.as_str().ok_or(Error::Stale)?;
                    for state in &mut task(&mut graph.nodes, id)?.states {
                        if state == "done" {
                            *state = "verify".into();
                        }
                    }
                    graph.verify_dependents(id, |_, _| true)?;
                }
            } else if !children.is_empty() {
                // Resolve after all removals and edits. A position captured at
                // AddNode time may refer to a different task in the final graph.
                graph.normalize(project.images.len())?;
                let original = Graph::deserialize(&before)?;
                let snapshot = Snapshot {
                    id: id.to_string(),
                    name: format!("编排前 · {}", original.name),
                    time: time.clone(),
                    body: original,
                    subflows: project.snapshot_children(&workflow),
                };
                project.flows[index].snapshots.insert(0, snapshot);
                for (node_id, child) in children {
                    let position = project.flows[index]
                        .draft
                        .nodes
                        .iter()
                        .position(|node| node.id == node_id)
                        .ok_or_else(|| Error::invalid("找不到父任务，请先处理该任务的子工作流"))?;
                    child.attach(&mut project, &defaults, index, position, &mut maps)?;
                }
            }
            (index, before, "应用 Agent 编排")
        }
        Edit::Delete { workflow } => {
            let index = find(&workflow)?;
            let children = project.descendants(&workflow);
            if !children.is_empty() {
                result["removedSubflows"] = json!(
                    children
                        .iter()
                        .map(|&i| &project.flows[i].draft.id)
                        .collect::<Vec<_>>()
                );
            }
            let revision = crate::storage::delete_workflow(tx, project, index, expected)?;
            result["workflow"] = json!(workflow);
            result["revision"] = json!(if preview { expected } else { revision });
            result["changes"] =
                json!([{"entity":"workflow","action":"remove","workflow":workflow}]);
            result["staleRuns"] = json!([]);
            return Ok(result);
        }
        Edit::Archive { ref workflow }
        | Edit::Restore {
            ref workflow,
            name: _,
        } => {
            let index = find(workflow)?;
            let descendants = project.descendants(workflow);
            let graph = &mut project.flows[index].draft;
            if graph.parent.is_some() {
                return Err(Error::invalid("请从根工作流归档或恢复整个工作流树"));
            }
            let before = serde_json::to_value(&*graph)?;
            let label = if let Edit::Restore { name, .. } = edit {
                if graph.archived_at.take().is_none() {
                    return Err(Error::invalid("工作流尚未归档"));
                }
                if let Some(name) = name {
                    graph.name = name.trim().to_owned();
                }
                "恢复工作流"
            } else {
                if graph.archived_at.is_some() {
                    return Err(Error::invalid("工作流已归档"));
                }
                graph.archived_at =
                    Some(tx.query_row("SELECT unixepoch() * 1000", [], |r| r.get(0))?);
                "归档工作流"
            };
            let archived = graph.archived_at;
            for child in descendants {
                project.flows[child].draft.archived_at = archived;
            }
            (index, before, label)
        }
        Edit::Snapshot { ref workflow, .. } | Edit::RestoreSnapshot { ref workflow, .. } => {
            let index = find(workflow)?;
            let subflows = project.snapshot_children(workflow);
            let flow = &project.flows[index];
            if flow.draft.archived_at.is_some() {
                return Err(Error::invalid("请先恢复已归档的工作流"));
            }
            let before = serde_json::to_value(&flow.draft)?;
            let (name, replacement, label) = match edit {
                Edit::Snapshot { name, .. } => {
                    if name.trim().is_empty() {
                        return Err(Error::invalid("请填写快照名称"));
                    }
                    (name.trim().to_owned(), None, "保存工作流快照")
                }
                Edit::RestoreSnapshot { snapshot, .. } => {
                    let mut restored = restore_snapshot(&project, index, &snapshot)?;
                    let mut children = flow
                        .snapshots
                        .iter()
                        .find(|s| s.id == snapshot)
                        .ok_or(Error::Stale)?
                        .subflows
                        .clone();
                    for graph in std::iter::once(&mut restored).chain(&mut children) {
                        if defaults.check_category(graph.category_id()).is_err() {
                            graph.category_id = project
                                .flows
                                .iter()
                                .find(|f| f.draft.id == graph.id)
                                .map(|f| f.draft.category_id().to_owned())
                                .or_else(|| Some("ungrouped".into()));
                        }
                    }
                    let name = format!("恢复前 · {}", flow.draft.name);
                    let now = tx.query_row("SELECT unixepoch() * 1000", [], |r| r.get(0))?;
                    project.restore_children(workflow, children, now)?;
                    (name, Some(restored), "恢复工作流快照")
                }
                _ => unreachable!(),
            };
            let flow = &mut project.flows[index];
            let body = match replacement {
                Some(graph) => std::mem::replace(&mut flow.draft, graph),
                None => flow.draft.clone(),
            };
            flow.snapshots.insert(
                0,
                Snapshot {
                    id: id.to_string(),
                    name,
                    time: time.clone(),
                    body,
                    subflows,
                },
            );
            result["snapshot"] = json!(id.to_string());
            (index, before, label)
        }
        Edit::Modify { workflow, change } => {
            let index = find(&workflow)?;
            let graph = &mut project.flows[index].draft;
            if graph.archived_at.is_some() {
                return Err(Error::invalid("请先恢复已归档的工作流"));
            }
            let before = serde_json::to_value(&*graph)?;
            let label = change.apply(graph, &defaults, id, &mut result)?;
            (index, before, label)
        }
        Edit::Subflow {
            parent,
            mut definition,
        } => {
            let owner = find(&parent.workflow)?;
            parent.inherit(&project, &project.flows[owner].draft, &mut definition)?;
            result["parent"] = json!(parent);
            let index =
                definition.append_tree(&mut project, &defaults, id, Some(parent), &mut maps)?;
            (index, Value::Null, "创建子工作流")
        }
        Edit::Generate(definition) => {
            let index = definition.append_tree(&mut project, &defaults, id, None, &mut maps)?;
            project.flows[index].main_agent = binding;
            if project
                .preferences
                .get("current")
                .is_none_or(Value::is_null)
            {
                project
                    .preferences
                    .insert("current".into(), json!(id.to_string()));
            }
            (index, Value::Null, "创建工作流")
        }
    };
    project.normalize()?;
    if result.get("snapshot").is_some() {
        crate::storage::guard_git_history(tx, &project)?;
    }
    if agent_change.is_some() || project.flows[index].main_agent.is_some() && before.is_null() {
        result["mainAgent"] = json!(project.flows[index].main_agent);
    }
    let graph = &mut project.flows[index].draft;
    if before.is_object() && result.get("snapshot").is_none() {
        graph.recheck_definitions(&Graph::deserialize(&before)?)?;
    }
    let mut changes = report::diff(&before, graph)?;
    if let Some(change) = agent_change {
        changes.push(change);
    }
    if batch && preview {
        result["graph"] = json!(graph);
    }
    if let Some(snapshot) = result.get("snapshot") {
        changes.push(json!({"entity":"snapshot","action":"add","snapshot":snapshot}));
    }
    if changes.is_empty() && desktop {
        return Ok(json!({"workflow":graph.id, "revision":expected, "changes":[], "staleRuns":[]}));
    }
    if changes.is_empty() {
        return Err(Error::invalid("未指定有效修改或内容与当前草稿相同"));
    }
    result["workflow"] = json!(graph.id);
    result["validation"] = report::validate(graph)?;
    result["changes"] = Value::Array(changes);

    let (source, actor) = if desktop {
        ("desktop", "本地")
    } else {
        ("agent", "Agent")
    };
    let mut record = Record {
        label: label.into(),
        note: graph.name.clone(),
        time: format!("{time} · {actor}"),
        extra: serde_json::Map::from_iter([
            ("source".into(), json!(source)),
            ("requestId".into(), json!(request_id)),
        ]),
    };
    if let Some(node) = graph.nodes.iter_mut().find(|n| result["node"] == n.id) {
        record.note = result["changes"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|change| change["entity"] == "plan" && change["plan"] == result["plan"])
            })
            .map(plan_edit_note)
            .unwrap_or_else(|| node.name.clone());
        node.history.insert(0, record.clone());
    }
    if batch {
        let changes = result["changes"].as_array().unwrap();
        for node in &mut graph.nodes {
            if changes.iter().any(|item| {
                item["node"] == node.id || item["to"] == node.id || item["from"] == node.id
            }) {
                node.history.insert(0, record.clone());
            }
        }
    }
    graph.history.insert(0, record.clone());
    let owner = graph.parent.clone();
    // Do not include the wall-clock history entry in confirmation comparisons.
    let created = &mut project.flows[first_created..first_created + maps.len()];
    describe_creation(&mut result, created, maps, batch)?;
    for child in created.iter_mut().skip(usize::from(!batch)) {
        child.draft.history.insert(
            0,
            Record {
                label: "创建子工作流".into(),
                note: child.draft.name.clone(),
                ..record.clone()
            },
        );
    }
    if result["changes"].as_array().is_some_and(|changes| {
        changes
            .iter()
            .any(|change| matches!(change["entity"].as_str(), Some("node" | "edge" | "plan")))
    }) {
        project.recheck_parents(owner)?;
    }
    result["affectedResults"] = report::affected_results(&project, completed);
    let (revision, stale) = persist_with_stale_runs(tx, project, expected, "author")?;
    result["staleRuns"] = json!(stale);
    result["revision"] = json!(if preview { expected } else { revision });
    Ok(result)
}

impl Store {
    pub fn edit(
        &mut self,
        revision: u64,
        request_id: &str,
        edit: Edit,
        dry_run: bool,
    ) -> Result<Value> {
        let request = json!({"edit":edit,"revision":revision});
        self.write_request(request_id, request, dry_run, |tx| {
            apply_edit(tx, revision, request_id, edit, dry_run, false)
        })
    }

    pub fn desktop_edit(&mut self, revision: u64, request_id: &str, edit: Edit) -> Result<Value> {
        self.desktop_change(revision, request_id, edit, false, None)
    }

    pub fn desktop_change(
        &mut self,
        revision: u64,
        request_id: &str,
        edit: Edit,
        preview: bool,
        confirmation: Option<Value>,
    ) -> Result<Value> {
        let mut request = json!({"edit":edit,"revision":revision,"source":"desktop"});
        if let Some(value) = &confirmation {
            request["confirmation"] = value.clone();
        }
        self.write_request(request_id, request, preview, |tx| {
            let mut result = apply_edit(tx, revision, request_id, edit, preview, true)?;
            if preview || confirmation.is_some() {
                report::confirm_impact(&mut result, request_id, revision, confirmation)?;
            }
            Ok(result)
        })
    }

    pub fn validate_definition(&self, definition: Definition) -> Result<Value> {
        let id = Uuid::new_v4();
        let tx = self.0.unchecked_transaction()?;
        let revision = self.revision()?;
        let (mut project, defaults) = if revision == 0 {
            (
                empty_project(&id.to_string()),
                crate::ProjectConfig::default(),
            )
        } else {
            let state = read_project(&tx)?;
            (state.project, state.config)
        };
        tx.commit()?;
        let mut maps = Vec::new();
        let index = definition.append_tree(&mut project, &defaults, id, None, &mut maps)?;
        project.normalize()?;
        let validation = report::validate(&project.flows[index].draft)?;
        let mut result = json!({"revision":revision, "validation":validation});
        describe_creation(&mut result, &project.flows[index..], maps, false)?;
        Ok(result)
    }

    pub fn validate_workflow(&self, id: &str) -> Result<Value> {
        let state = self.read()?;
        let workflow = state
            .project
            .flows
            .iter()
            .find(|f| f.draft.id == id)
            .ok_or_else(|| Error::Missing("工作流不存在".into()))?;
        Ok(
            json!({"revision":state.revision,"workflow":id,"validation":report::validate(&workflow.draft)?}),
        )
    }

    pub fn edit_receipt(&self, request_id: &str) -> Result<Value> {
        let response: String = self.0.query_row(
            "SELECT response FROM run_requests WHERE id=? AND json_type(request,'$.edit') IS NOT NULL
            AND json_extract(response,'$.workflow') IN (SELECT id FROM group_workflows_view)",
            [request_id], |r|r.get(0)
        ).optional()?.ok_or_else(|| Error::Missing("未找到编排回执".into()))?;
        Ok(serde_json::from_str(&response)?)
    }

    pub fn workflow_diff(&self, id: &str, version: Option<u32>) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        let state = read_project(&tx)?;
        let workflow = state
            .project
            .flows
            .iter()
            .find(|f| f.draft.id == id)
            .ok_or_else(|| Error::Missing("工作流不存在".into()))?;
        let release = match self.release(id, version) {
            Ok(value) => value,
            Err(Error::Missing(_)) if version.is_none() => Value::Null,
            Err(error) => return Err(error),
        };
        let before = &release["workflow"];
        let changes = report::diff(before, &workflow.draft)?;
        tx.commit()?;
        Ok(
            json!({"revision":state.revision,"workflow":id,"version":before["published"],"changes":changes}),
        )
    }
}
