use std::collections::{BTreeMap, BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Error, Graph, Project, Result, storage::frozen_graph};

use crate::{Platform, model::dependency_targets};

#[derive(Debug, Serialize, Deserialize)]
pub struct Target {
    pub node: String,
    pub plan: String,
    pub platform: Platform,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Start {
    pub workflow: String,
    pub revision: u64,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub rerun: bool,
    #[serde(default)]
    pub instruction: String,
    pub scope: Scope,
    pub targets: Vec<Target>,
    /// Targets authorized for subsequent steps, including platforms still waiting on dependencies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflow_platforms: Vec<Platform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<super::Execution>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Single,
    Workflow,
}

impl std::str::FromStr for Scope {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "single" => Ok(Self::Single),
            "workflow" => Ok(Self::Workflow),
            _ => Err(Error::invalid("范围应为 single 或 workflow")),
        }
    }
}

// Both sources use the same release projection: stable plan IDs, inline
// screenshots, and only configured nodes whose ancestors are configured.
#[derive(Clone)]
pub(super) struct Inputs {
    platforms: Vec<Platform>,
    graph: Value,
    roles: BTreeMap<String, Vec<String>>,
    config: crate::ProjectConfig,
    revisions: BTreeMap<(String, String), u64>,
    participants: HashSet<usize>,
    parents: Vec<(crate::ParentPlan, Inputs)>,
    children: Vec<(Graph, HashSet<usize>)>,
    active: Vec<crate::ParentPlan>,
    busy_children: HashSet<String>,
}

impl Inputs {
    pub fn draft(db: &Connection, graph: &Graph, project: &Project) -> Result<Self> {
        let mut inputs = Self::local(db, graph, project)?;
        for flow in &project.flows {
            let child = &flow.draft;
            if child
                .parent
                .as_ref()
                .is_some_and(|link| link.workflow == graph.id)
            {
                inputs
                    .children
                    .push((child.clone(), project.participants(child)?));
            }
        }
        for (parent, owner) in project.ancestors(graph)? {
            inputs
                .parents
                .push((parent.clone(), Self::local(db, owner, project)?));
        }
        if !inputs.parents.is_empty() || !inputs.children.is_empty() {
            let mut active = db.prepare_cached(&format!(
                "SELECT DISTINCT workflow,node,plan FROM runs WHERE {}
                 AND json_extract(input,'$.context.waitingForSubflow') IS NULL
                 AND workflow IN (SELECT id FROM group_workflows_view)",
                super::ACTIVE
            ))?;
            inputs.active = active
                .query_map([], |row| {
                    Ok(crate::ParentPlan {
                        workflow: row.get(0)?,
                        node: row.get(1)?,
                        plan: row.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            for run in &inputs.active {
                let mut branch = &project
                    .flows
                    .iter()
                    .find(|f| f.draft.id == run.workflow)
                    .ok_or(Error::Stale)?
                    .draft;
                for (parent, owner) in project.ancestors(branch)? {
                    if parent.workflow == graph.id {
                        inputs.busy_children.insert(branch.id.clone());
                        break;
                    }
                    branch = owner;
                }
            }
        }
        Ok(inputs)
    }

    fn local(db: &Connection, graph: &Graph, project: &Project) -> Result<Self> {
        let body = match graph.release() {
            Ok(graph) => frozen_graph(&graph, &project.images)?,
            Err(Error::Invalid(_)) => Value::Null,
            Err(e) => return Err(e),
        };
        let mut query = db.prepare("SELECT node,plan,max(revision) FROM plan_revisions WHERE workflow=? GROUP BY node,plan")?;
        let revisions = query
            .query_map([&graph.id], |row| {
                Ok(((row.get(0)?, row.get(1)?), row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            parents: vec![],
            children: vec![],
            active: vec![],
            busy_children: HashSet::new(),
            participants: project.participants(graph)?,
            roles: graph
                .nodes
                .iter()
                .map(|n| (n.id.clone(), n.roles(&graph.platforms, &graph.roles)))
                .collect(),
            platforms: graph.platforms.clone(),
            graph: body,
            config: serde_json::from_str(&db.query_row(
                "SELECT config FROM selected_group",
                [],
                |r| r.get::<_, String>(0),
            )?)?,
            revisions,
        })
    }

    pub fn published(
        &self,
        db: &Connection,
        request: &Start,
        project: &Project,
        draft: &Graph,
    ) -> Result<Self> {
        let (version, body): (u64, String) = db
            .query_row(
                "SELECT version,body FROM releases WHERE workflow=? ORDER BY version DESC LIMIT 1",
                [&request.workflow],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| Error::Missing("工作流尚未发布".into()))?;
        if version != request.revision {
            return Err(Error::Stale);
        }
        // A release pins the definition. Progress recorded since publication
        // must still unlock downstream nodes on the same platform.
        let mut graph: Value = serde_json::from_str(&body)?;
        if [
            "parent",
            "enhancement",
            "sourcePolicy",
            "worktreeMode",
            "maxConcurrency",
            "maxPerProvider",
        ]
        .iter()
        .any(|&key| graph[key] != self.graph[key])
        {
            return Err(Error::Stale);
        }
        let pinned = graph["subflows"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let children = project.release_children(&draft.release()?)?;
        if pinned.len() != children.len() {
            return Err(Error::Stale);
        }
        for child in &children {
            let prior = pinned
                .iter()
                .find(|g| g["id"] == child.id)
                .ok_or(Error::Stale)?;
            if !crate::author::report::matches_release(prior, child)? {
                return Err(Error::Stale);
            }
        }
        let platforms = match graph.get("platforms") {
            Some(value) => Vec::<Platform>::deserialize(value)?,
            None => crate::platform::legacy(),
        };
        if platforms != self.platforms {
            return Err(Error::Stale);
        }
        let mut roles = BTreeMap::new();
        let defaults: Vec<String> = Vec::deserialize(&graph["roles"])?;
        let nodes = graph["nodes"].as_array_mut().ok_or(Error::Stale)?;
        for node in nodes {
            let id = node["id"].as_str().ok_or(Error::Stale)?;
            let selected = node
                .get("targetRoles")
                .map(crate::TargetRoles::deserialize)
                .transpose()?;
            roles.insert(
                id.to_owned(),
                crate::resolve_roles(&platforms, &defaults, selected.as_ref()),
            );
            if let Ok(current) = self.node(id) {
                node["states"] = current["states"].clone();
                node["acceptedRuns"] = current["acceptedRuns"].clone();
            }
        }
        Ok(Self {
            parents: self.parents.clone(),
            children: self.children.clone(),
            active: self.active.clone(),
            busy_children: self.busy_children.clone(),
            participants: self.participants.clone(),
            platforms,
            graph,
            roles,
            config: self.config.clone(),
            revisions: self.revisions.clone(),
        })
    }

    fn nodes(&self) -> &[Value] {
        self.graph["nodes"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn node(&self, id: &str) -> Result<&Value> {
        self.nodes()
            .iter()
            .find(|n| n["id"] == id)
            .ok_or_else(|| Error::invalid("节点不存在、已归档或上游尚未配置"))
    }

    fn plan(&self, node: &Value, id: &Value, index: usize) -> Result<Value> {
        let mut plan = node["plans"]
            .as_array()
            .and_then(|plans| plans.iter().find(|p| p["id"] == *id))
            .cloned()
            .ok_or_else(|| Error::invalid("方案不存在或尚未配置"))?;
        let key = (
            node["id"].as_str().unwrap_or_default().to_owned(),
            id.as_str().unwrap_or_default().to_owned(),
        );
        plan["contentRevision"] = json!(self.revisions.get(&key));
        // Linking evidence on one development platform must not invalidate
        // a concurrent run for another platform sharing this plan.
        if let Some(links) = plan.get_mut("codeLinks").and_then(Value::as_array_mut) {
            // Evidence attached after approval belongs to the accepted run.
            // It must not invalidate already queued downstream inputs.
            links.retain(|link| link["platform"] == index && link["reportRun"].is_null());
            if links.is_empty() {
                plan.as_object_mut().unwrap().remove("codeLinks");
            }
        }
        // Promotion on another platform is independent of this task.
        for key in ["draft", "pendingTargets", "review", "x", "y"] {
            plan.as_object_mut().unwrap().remove(key);
        }
        Ok(plan)
    }

    fn dependencies<'a>(&'a self, id: &str) -> BTreeSet<&'a str> {
        self.graph["edges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|edge| edge[1] == id)
            .filter_map(|edge| edge[0].as_str())
            .collect()
    }

    pub fn develops_node(&self, id: &str, index: usize) -> bool {
        self.participants.contains(&index) && self.roles[id][index] == "开发"
    }

    fn roles(&self, node: &Value) -> &[String] {
        &self.roles[node["id"].as_str().unwrap()]
    }

    fn definition(&self, node: &Value, i: usize) -> Result<Value> {
        let live = self.plan(node, &node["live"][i], i)?;
        let mut references = BTreeMap::new();
        for (index, p) in self.platforms.iter().enumerate() {
            if self.roles(node)[index] == "仅参考" {
                references.insert(p.name(), self.plan(node, &node["live"][index], index)?);
            }
        }
        let mut definition = json!({"id":node["id"],"name":node["name"],"checks":node["checks"],
            "agent":node["agent"],"livePlan":live,"references":references,
            "dependencies":self.dependencies(node["id"].as_str().unwrap())});
        for key in [
            "goal",
            "requirements",
            "materials",
            "skills",
            "acceptance",
            "targetRoles",
            "targetDirectories",
            "taskNetwork",
        ] {
            if let Some(value) = node.get(key).filter(|v| !v.is_null()) {
                definition[key] = value.clone();
            }
        }
        Ok(definition)
    }

    fn annotate(&self, value: &mut Value) {
        // Preserve byte-equivalent inputs for active pre-v10 runs.
        if self.platforms != crate::platform::legacy() {
            value["platforms"] = json!(self.platforms);
        }
    }

    pub fn schedule(&self, platform: &Platform) -> Result<Value> {
        let index = platform.index_in(&self.platforms)?;
        let mut nodes = Vec::new();
        let custom = self.custom_targets() || self.graph["enhancement"] == "swarm";
        for node in self.nodes() {
            if custom {
                // A cross-platform schedule pins every participating live plan.
                for (i, role) in self.roles(node).iter().enumerate() {
                    if role == "开发" {
                        let mut entry = self.definition(node, i)?;
                        entry["platform"] = json!(self.platforms[i]);
                        nodes.push(entry);
                    }
                }
            } else {
                nodes.push(self.definition(node, index)?);
            }
        }
        let mut schedule = json!({"mode":self.graph["mode"],"roles":self.graph["roles"],"type":self.graph["type"],"nodes":nodes});
        if self.graph["enhancement"] == "swarm" {
            schedule["enhancement"] = json!("swarm");
        }
        self.annotate(&mut schedule);
        Ok(schedule)
    }

    pub fn custom_targets(&self) -> bool {
        self.nodes().iter().any(|n| n.get("targetRoles").is_some())
    }

    pub fn develops(&self, platform: &Platform) -> Result<bool> {
        let index = platform.index_in(&self.platforms)?;
        Ok(self.participants.contains(&index) && self.roles.values().any(|r| r[index] == "开发"))
    }

    fn parents<'a>(&'a self, id: &str, index: usize) -> Result<Vec<(&'a str, usize)>> {
        let mut result = Vec::new();
        for parent in self.dependencies(id) {
            let roles = self.roles(self.node(parent)?);
            for i in dependency_targets(roles, index) {
                if self.participants.contains(&i) {
                    result.push((parent, i));
                }
            }
        }
        Ok(result)
    }

    pub fn successors(
        &self,
        platform: &Platform,
        previous: &Target,
        parallel: bool,
    ) -> Result<Vec<(Target, Value)>> {
        let mut ready = Vec::new();
        let i = platform.index_in(&self.platforms)?;
        let source = previous.platform.index_in(&self.platforms)?;
        for node in self.nodes() {
            let id = node["id"].as_str().unwrap();
            if self.roles(node)[i] != "开发" || node["states"][i] == "done" {
                continue;
            }
            // Another platform may start only through an edge unlocked by this acceptance.
            if (parallel || i != source)
                && !self
                    .parents(id, i)?
                    .contains(&(previous.node.as_str(), source))
            {
                continue;
            }
            let target = Target {
                node: id.into(),
                plan: node["live"][i].as_str().unwrap().into(),
                platform: platform.clone(),
            };
            match self.scheduled_context(&target, parallel) {
                Ok(context) => {
                    ready.push((target, context));
                    if !parallel {
                        break;
                    }
                }
                Err(Error::Invalid(_)) => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(ready)
    }

    pub fn context(&self, target: &Target) -> Result<Value> {
        self.scheduled_context(target, false)
    }

    pub fn scheduled_context(&self, target: &Target, cascade: bool) -> Result<Value> {
        let p = &target.platform;
        let i = p.index_in(&self.platforms)?;
        let node = self.node(&target.node)?;
        let roles = self.roles(node);
        if !self.develops_node(&target.node, i) || !self.graph["archivedAt"].is_null() {
            return Err(Error::invalid("仅可执行使用中工作流内该节点的开发对象"));
        }
        let plan = self.plan(node, &json!(target.plan), i)?;
        if node["checks"].as_array().is_none_or(|checks| {
            checks.is_empty()
                || checks
                    .iter()
                    .any(|c| c.as_str().is_none_or(|s| s.trim().is_empty()))
        }) || node["agent"]
            .as_str()
            .is_none_or(|name| name.trim().is_empty())
        {
            return Err(Error::invalid("请配置执行 Agent 和验收项"));
        }
        if !plan["targets"]
            .as_array()
            .is_some_and(|ends| ends.contains(&json!(i)))
            || plan["abandoned"] == true
            || node["states"][i] == "unconfigured"
        {
            return Err(Error::invalid("方案未配置、已放弃或不适用于此平台"));
        }
        let raw = node["plans"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == target.plan)
            .unwrap();
        let candidate = node["live"][i] != target.plan;
        if candidate
            && raw["draft"] != true
            && !raw["pendingTargets"]
                .as_array()
                .is_some_and(|ends| ends.contains(&json!(i)))
        {
            return Err(Error::invalid("请选择生效方案或待执行的候选方案"));
        }
        let mut upstream = BTreeMap::new();
        let mut pending = self.parents(&target.node, i)?;
        while let Some((id, index)) = pending.pop() {
            let source = &self.platforms[index];
            // Legacy same-platform keys are also used for Agent session continuity.
            let key = if index == i {
                id.to_owned()
            } else {
                format!("{id}@{}", source.name())
            };
            if upstream.contains_key(&key) {
                continue;
            }
            let parent = self.node(id)?;
            if parent["states"][index] != "done" {
                return Err(Error::invalid(format!(
                    "请先完成上游节点「{}」的 {} 任务",
                    parent["name"].as_str().unwrap(),
                    source.label()
                )));
            }
            pending.extend(self.parents(id, index)?);
            let mut value = self.definition(parent, index)?;
            if index != i {
                value["platform"] = json!(source);
            }
            value["acceptedRun"] = parent["acceptedRuns"][source.name()].clone();
            upstream.insert(key, value);
        }
        let base = if plan["base"].is_null() {
            Value::Null
        } else {
            self.plan(node, &plan["base"], i)?
        };
        let agent = plan["agent"]
            .as_str()
            .or_else(|| node["agent"].as_str())
            .unwrap_or_default();
        let development =
            super::acceptance::development(&self.config, p, &self.platforms, &json!(roles), node);
        if let Some(scopes) = node["targetDirectories"].as_object() {
            for (id, paths) in scopes {
                if id != p.name() && id != "shared" && node["targetRoles"][id] != "仅参考" {
                    continue;
                }
                if node["targetRoles"][id] == "跳过" {
                    continue;
                }
                let count = development["bindings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|binding| binding["platform"] == *id)
                    .count();
                if count == 0 || paths.as_array().is_none_or(|items| items.len() != count) {
                    return Err(Error::invalid(format!(
                        "「{id}」的工程绑定已变化，请重新选择节点工程目录"
                    )));
                }
            }
        }
        let agent = crate::ProjectConfig::preferred(
            &development,
            agent,
            node["inheritAgent"] == true && plan["agent"].is_null(),
        );
        let mut context = json!({"type":self.graph["type"],"roles":roles,"platform":p,
            "node":self.definition(node,i)?,"plan":plan,"base":base,"agent":agent,
            "candidate":candidate,"state":node["states"][i],"acceptedRun":node["acceptedRuns"][p.name()],
            "upstream":upstream});
        if !self.parents.is_empty() {
            let mut ancestors = Vec::new();
            for (parent, inputs) in &self.parents {
                if self.active.contains(parent) {
                    return Err(Error::invalid("父任务正在执行，请等待集成验收结束"));
                }
                let owner = inputs.context(&Target {
                    node: parent.node.clone(),
                    plan: parent.plan.clone(),
                    platform: p.clone(),
                })?;
                let mut ancestor = json!({"parent":parent,"name":owner["node"]["name"],"checks":owner["node"]["checks"],
                    "title":owner["plan"]["title"],"description":owner["plan"]["description"],
                    "contentRevision":owner["plan"]["contentRevision"],"upstream":owner["upstream"]});
                for key in ["goal", "requirements", "materials"] {
                    if let Some(value) = owner["node"].get(key) {
                        ancestor[key] = value.clone();
                    }
                }
                ancestors.push(ancestor);
            }
            context["ancestors"] = Value::Array(ancestors);
        }
        if let Some((child, participants)) = self.children.iter().find(|(child, _)| {
            child
                .parent
                .as_ref()
                .is_some_and(|parent| parent.node == target.node && parent.plan == target.plan)
        }) {
            let result = if self.busy_children.contains(&child.id) {
                Err(Error::invalid(format!(
                    "子工作流「{}」仍有运行中的任务",
                    child.name
                )))
            } else {
                child.subflow_result(participants)
            };
            match result {
                Ok(Some(result)) => context["subflow"] = result,
                Ok(None) => {}
                Err(_)
                    if cascade
                        && self.graph["enhancement"] == "swarm"
                        && self.graph["mode"] != 0
                        && child.mode != 0
                        && child.enhancement == crate::Enhancement::Swarm
                        && !child.nodes.is_empty()
                        && child.nodes.iter().all(|n| !n.unconfigured) =>
                {
                    context["waitingForSubflow"] = json!(child.id);
                }
                Err(error) => return Err(error),
            }
        }
        self.annotate(&mut context);
        if node["acceptance"].is_object() {
            context["workflowMode"] = self.graph["mode"].clone();
        }
        if !development.is_null() {
            context["development"] = development;
        }
        Ok(context)
    }
}
