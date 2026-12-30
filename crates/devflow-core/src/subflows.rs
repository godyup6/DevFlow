//! Child workflows are full drafts in the same project. Ownership uses stable
//! plan IDs, independently of the current platform, session or execution.
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Error, Graph, Node, Plan, Project, Result, Snapshot, Store, Workflow, author::Definition,
};

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParentPlan {
    pub workflow: String,
    pub node: String,
    pub plan: String,
}

impl ParentPlan {
    pub(crate) fn resolve<'a>(&self, owner: &'a Graph) -> Result<(&'a Node, &'a Plan)> {
        let node = owner
            .nodes
            .iter()
            .find(|n| n.id == self.node)
            .ok_or_else(|| Error::invalid("找不到父任务，请先处理该任务的子工作流"))?;
        let plan = node
            .plans
            .iter()
            .find(|p| p.id == self.plan && !p.unconfigured)
            .ok_or_else(|| Error::invalid("请指定已配置的父方案，删除前请先处理其子工作流"))?;
        Ok((node, plan))
    }

    fn roles(&self, owner: &Graph) -> Result<Vec<String>> {
        let (node, plan) = self.resolve(owner)?;
        let mut roles = node.roles(&owner.platforms, &owner.roles);
        for (index, role) in roles.iter_mut().enumerate() {
            if role == "开发" && !plan.targets.contains(&index) {
                *role = "跳过".into();
            }
        }
        Ok(roles)
    }

    // A plan can be live on iOS, retired on Android and pending on another target.
    // Only targets that can still run this plan contribute to its completion barrier.
    pub(crate) fn participants(&self, owner: &Graph) -> Result<HashSet<usize>> {
        let (node, plan) = self.resolve(owner)?;
        if plan.extra.get("abandoned") == Some(&Value::Bool(true)) {
            return Ok(HashSet::new());
        }
        let pending = plan.extra.get("pendingTargets").and_then(Value::as_array);
        let roles = self.roles(owner)?;
        Ok(plan
            .targets
            .iter()
            .copied()
            .filter(|&i| {
                roles[i] == "开发"
                    && (plan.draft
                        || matches!(&node.live[i],Some(crate::PlanRef::Id(id)) if id==&plan.id)
                        || pending.is_some_and(|targets| targets.contains(&json!(i))))
            })
            .collect())
    }

    pub(crate) fn inherit(
        &self,
        project: &Project,
        owner: &Graph,
        input: &mut Definition,
    ) -> Result<()> {
        let (node, plan) = self.resolve(owner)?;
        if owner.archived_at.is_some() || plan.extra.get("abandoned") == Some(&Value::Bool(true)) {
            return Err(Error::invalid("请在使用中的工作流和可用方案中创建子工作流"));
        }
        let mut participants = self.participants(owner)?;
        let allowed = project.participants(owner)?;
        participants.retain(|i| allowed.contains(i));
        if participants.is_empty() {
            return Err(Error::invalid("请选择有开发对象的生效方案或候选方案"));
        }
        let config = &mut input.config;
        config.enhancement.get_or_insert(owner.enhancement);
        config.source_policy = config
            .source_policy
            .or(owner.source_policy.map(crate::SourceSetting::Set));
        config.max_concurrency = config.max_concurrency.or(owner.max_concurrency);
        config.max_per_provider = config.max_per_provider.or(owner.max_per_provider);
        config
            .name
            .get_or_insert_with(|| format!("{} · {}", node.name, plan.title));
        if config.kind.is_none() && config.category_id.is_none() {
            config.category_id = Some(owner.category_id().to_owned());
            if config.split_rule.is_none() {
                config.split_rule.clone_from(&owner.split_rule);
            }
        }
        config
            .mode
            .get_or_insert_with(|| ["manual", "semi", "auto"][owner.mode as usize].into());
        config
            .platforms
            .get_or_insert_with(|| owner.platforms.clone());
        if config.roles.is_none() {
            let mut roles = self.roles(owner)?;
            for (i, role) in roles.iter_mut().enumerate() {
                if role == "开发" && !participants.contains(&i) {
                    *role = "跳过".into();
                }
            }
            config.roles = Some(roles);
        }
        Ok(())
    }
}

fn check_role(role: &str, scope: &str) -> Result<()> {
    if role == "跳过" || role == scope || scope == "开发" {
        return Ok(());
    }
    Err(Error::invalid(
        "子工作流的开发或参考范围超出父任务，请检查开发对象",
    ))
}

// Apply the same inheritance to edits from the desktop, CLI, AI proposals and imports.
fn constrain(owner: &Graph, child: &mut Graph) -> Result<()> {
    let parent = child.parent.as_ref().ok_or(Error::Stale)?;
    let (task, _) = parent.resolve(owner)?;
    let roles = parent.roles(owner)?;
    if !owner.platforms.starts_with(&child.platforms) {
        return Err(Error::invalid("子工作流须沿用父工作流的平台顺序"));
    }
    if child.archived_at != owner.archived_at {
        return Err(Error::invalid("子工作流随根工作流一起归档或恢复"));
    }
    for (role, scope) in child.roles.iter().zip(&roles) {
        check_role(role, scope)?;
    }
    for node in &mut child.nodes {
        let selected = node.roles(&child.platforms, &child.roles);
        for (role, scope) in selected.iter().zip(&roles) {
            check_role(role, scope)?;
        }
        if node.target_roles.is_none()
            && (task.shared_role() != "开发" || !task.target_directories.is_empty())
        {
            let mut explicit = child
                .platforms
                .iter()
                .zip(&selected)
                .map(|(p, r)| (p.name().to_owned(), r.clone()))
                .collect::<crate::TargetRoles>();
            explicit.insert("shared".into(), task.shared_role().into());
            node.target_roles = Some(explicit);
        }
        check_role(node.shared_role(), task.shared_role())?;
        for (target, allowed) in &task.target_directories {
            if node
                .target_roles
                .as_ref()
                .and_then(|r| r.get(target))
                .is_none_or(|r| r == "跳过")
            {
                continue;
            }
            let paths = node
                .target_directories
                .entry(target.clone())
                .or_insert_with(|| allowed.clone());
            if paths.iter().any(|path| !allowed.contains(path)) {
                return Err(Error::invalid(format!(
                    "子任务选择的 {target} 工程目录超出父任务范围"
                )));
            }
        }
        if !node.extra.contains_key("skills")
            && let Some(skills) = task.extra.get("skills")
        {
            node.extra.insert("skills".into(), skills.clone());
        }
    }
    Ok(())
}

fn validate_forest(mut graphs: Vec<&mut Graph>, snapshot: bool) -> Result<()> {
    let mut indices = HashMap::new();
    let mut links = HashSet::new();
    for (i, graph) in graphs.iter().enumerate() {
        if indices.insert(graph.id.clone(), i).is_some() {
            return Err(Error::invalid("重复的工作流 ID"));
        }
        if snapshot && i == 0 {
            continue;
        }
        if let Some(parent) = &graph.parent {
            if !links.insert(parent.clone()) {
                return Err(Error::invalid("此方案已有子工作流，请直接进入"));
            }
        } else if snapshot {
            return Err(Error::invalid("快照包含未关联的工作流"));
        }
    }
    let mut order = Vec::new();
    for i in 0..graphs.len() {
        let mut root = i;
        let mut depth = 0;
        while !(snapshot && root == 0)
            && let Some(parent) = &graphs[root].parent
        {
            root = *indices
                .get(&parent.workflow)
                .ok_or_else(|| Error::invalid("找不到所属工作流"))?;
            depth += 1;
            if depth >= graphs.len() {
                return Err(Error::invalid("子工作流不能循环引用"));
            }
        }
        let limit = graphs[root]
            .max_subflow_depth
            .unwrap_or(if snapshot { 10 } else { 3 });
        if depth > usize::from(limit) {
            return Err(Error::invalid(format!(
                "子工作流超过 {limit} 层，请在根工作流调整深度"
            )));
        }
        if depth > 0 {
            order.push((depth, i));
        }
    }
    order.sort_unstable();
    for (_, i) in order {
        let owner = indices[&graphs[i].parent.as_ref().unwrap().workflow];
        let [parent, child] = graphs
            .get_disjoint_mut([owner, i])
            .map_err(|_| Error::Stale)?;
        constrain(parent, child)?;
    }
    Ok(())
}

pub(crate) fn validate_snapshot(snapshot: &mut Snapshot) -> Result<()> {
    let graphs = std::iter::once(&mut snapshot.body)
        .chain(&mut snapshot.subflows)
        .collect();
    validate_forest(graphs, true)
}

impl Project {
    pub(crate) fn ancestors<'a>(
        &'a self,
        graph: &'a Graph,
    ) -> Result<Vec<(&'a ParentPlan, &'a Graph)>> {
        let mut ancestors = Vec::new();
        let mut current = graph;
        while let Some(parent) = &current.parent {
            if ancestors.len() >= 10 {
                return Err(Error::invalid("子工作流层级无效，请检查循环引用和深度"));
            }
            current = &self
                .flows
                .iter()
                .find(|flow| flow.draft.id == parent.workflow)
                .ok_or(Error::Stale)?
                .draft;
            ancestors.push((parent, current));
        }
        Ok(ancestors)
    }

    // A plan switch anywhere above this graph can retire a development target.
    pub(crate) fn participants(&self, graph: &Graph) -> Result<HashSet<usize>> {
        let mut targets: HashSet<_> = (0..graph.platforms.len()).collect();
        for (link, owner) in self.ancestors(graph)? {
            let allowed = link.participants(owner)?;
            targets.retain(|i| allowed.contains(i));
        }
        Ok(targets)
    }

    // A changed child result must pass the owning task's checks again. A candidate
    // belonging to another plan never changes the currently accepted branch.
    pub(crate) fn recheck_parents(&mut self, mut link: Option<ParentPlan>) -> Result<()> {
        while let Some(parent) = link {
            let graph = &mut self
                .flows
                .iter_mut()
                .find(|f| f.draft.id == parent.workflow)
                .ok_or(Error::Stale)?
                .draft;
            let node = graph
                .nodes
                .iter_mut()
                .find(|n| n.id == parent.node)
                .ok_or(Error::Stale)?;
            let roles = node.roles(&graph.platforms, &graph.roles);
            let mut affected = HashSet::new();
            for (i, plan) in node.live.iter().enumerate() {
                if roles[i] == "开发"
                    && matches!(plan,Some(crate::PlanRef::Id(id)) if id==&parent.plan)
                {
                    affected.insert(i);
                    if node.states[i] == "done" {
                        node.states[i] = "verify".into();
                    }
                }
            }
            if affected.is_empty() {
                break;
            }
            graph.verify_dependents(&parent.node, |_, i| affected.contains(&i))?;
            link = graph.parent.clone();
        }
        Ok(())
    }

    pub(crate) fn normalize_subflows(&mut self) -> Result<()> {
        validate_forest(self.flows.iter_mut().map(|f| &mut f.draft).collect(), false)?;
        let mut incomplete = Vec::new();
        for flow in &self.flows {
            let Some(link) = &flow.draft.parent else {
                continue;
            };
            let targets = self.participants(&flow.draft)?;
            if !targets.is_empty() && flow.draft.subflow_result(&targets).is_err() {
                incomplete.push(link.clone());
            }
        }
        for link in incomplete {
            self.recheck_parents(Some(link))?;
        }
        Ok(())
    }

    pub(crate) fn descendants(&self, root: &str) -> Vec<usize> {
        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, flow) in self.flows.iter().enumerate() {
            if let Some(parent) = &flow.draft.parent {
                children.entry(&parent.workflow).or_default().push(index);
            }
        }
        let mut queue = vec![root];
        let mut result = Vec::new();
        while let Some(id) = queue.pop() {
            for index in children.remove(id).unwrap_or_default() {
                result.push(index);
                queue.push(&self.flows[index].draft.id);
            }
        }
        result
    }

    pub(crate) fn snapshot_children(&self, root: &str) -> Vec<Graph> {
        self.descendants(root)
            .into_iter()
            .map(|i| self.flows[i].draft.clone())
            .collect()
    }

    // Descendants are visited parent first. A blocked task excludes its whole branch.
    pub(crate) fn release_children(&self, root: &Graph) -> Result<Vec<Graph>> {
        let mut included = HashMap::<&str, usize>::new();
        let mut children = Vec::new();
        for index in self.descendants(&root.id) {
            let child = &self.flows[index].draft;
            let parent = child.parent.as_ref().ok_or(Error::Stale)?;
            let owner = if parent.workflow == root.id {
                root
            } else if let Some(&position) = included.get(parent.workflow.as_str()) {
                &children[position]
            } else {
                continue;
            };
            if parent.resolve(owner).is_ok() {
                included.insert(&child.id, children.len());
                children.push(child.release_projection()?);
            }
        }
        Ok(children)
    }

    pub(crate) fn restore_children(
        &mut self,
        root: &str,
        children: Vec<Graph>,
        now: u64,
    ) -> Result<()> {
        let existing = self.descendants(root);
        let graph = &self
            .flows
            .iter()
            .find(|flow| flow.draft.id == root)
            .ok_or(Error::Stale)?
            .draft;
        let depth = self
            .ancestors(graph)?
            .last()
            .map_or(graph, |(_, owner)| *owner)
            .max_subflow_depth;
        let desired: HashSet<_> = children.iter().map(|g| g.id.clone()).collect();
        // Branches added since the snapshot stay recoverable, including their run history.
        for &index in &existing {
            let graph = &mut self.flows[index].draft;
            if !desired.contains(graph.id.as_str()) {
                graph.archived_at = Some(now);
                if graph
                    .parent
                    .as_ref()
                    .is_some_and(|p| p.workflow == root || desired.contains(p.workflow.as_str()))
                {
                    graph.parent = None;
                    graph.max_subflow_depth = depth;
                }
            }
        }
        for mut child in children {
            if let Some(index) = self.flows.iter().position(|f| f.draft.id == child.id) {
                let old = &self.flows[index].draft;
                if !existing.contains(&index)
                    && (old.archived_at.is_none()
                        || old.parent.as_ref().is_some_and(|p| {
                            p.workflow != root && !desired.contains(p.workflow.as_str())
                        }))
                {
                    return Err(Error::invalid(
                        "快照中的子工作流已独立恢复，请先归档该工作流",
                    ));
                }
                child.published = old.published;
                self.flows[index].draft = child;
            } else {
                child.published = 0;
                self.flows.push(Workflow {
                    draft: child,
                    snapshots: vec![],
                    main_agent: None,
                });
            }
        }
        Ok(())
    }
}

impl Graph {
    pub(crate) fn subflow_result(&self, participants: &HashSet<usize>) -> Result<Option<Value>> {
        let mut tasks = vec![];
        for node in &self.nodes {
            let roles = node.roles(&self.platforms, &self.roles);
            for (index, role) in roles.iter().enumerate() {
                if role != "开发" || !participants.contains(&index) {
                    continue;
                }
                let target = self.platforms[index].name();
                if node.unconfigured || node.states[index] != "done" {
                    return Err(Error::invalid(format!(
                        "请先完成子工作流「{}」的 {} 任务「{}」",
                        self.name, target, node.name
                    )));
                }
                tasks.push(json!({"node":node.id,"name":node.name,"plan":node.live[index],"platform":target,
                    "run":node.extra.get("acceptedRuns").map(|runs|&runs[target])}));
            }
        }
        if tasks.is_empty() {
            if self.nodes.iter().all(|node| node.unconfigured) {
                return Err(Error::invalid(format!("请先配置子工作流「{}」", self.name)));
            }
            return Ok(None);
        }
        Ok(Some(
            json!({"workflow":self.id,"name":self.name,"tasks":tasks}),
        ))
    }
}

fn describe(graph: &Graph) -> Value {
    json!({"id":graph.id,"name":graph.name,"categoryId":graph.category_id(),"parent":graph.parent,"archivedAt":graph.archived_at,
        "published":graph.published,"nodes":graph.nodes.len(),"mode":graph.mode,"roles":graph.roles,
        "platforms":graph.platforms})
}

fn tree(project: &Project, graph: &Graph) -> Value {
    let mut item = describe(graph);
    item["children"] = Value::Array(
        project
            .flows
            .iter()
            .filter(|f| {
                f.draft
                    .parent
                    .as_ref()
                    .is_some_and(|p| p.workflow == graph.id)
            })
            .map(|f| tree(project, &f.draft))
            .collect(),
    );
    item
}

impl Store {
    pub fn subflows(
        &self,
        workflow: &str,
        node: Option<&str>,
        plan: Option<&str>,
    ) -> Result<Value> {
        let state = self.read()?;
        if !state.project.flows.iter().any(|f| f.draft.id == workflow) {
            return Err(Error::Missing("工作流不存在".into()));
        }
        let children: Vec<_> = state
            .project
            .flows
            .iter()
            .filter_map(|flow| {
                let parent = flow.draft.parent.as_ref()?;
                (parent.workflow == workflow
                    && node.is_none_or(|n| n == parent.node)
                    && plan.is_none_or(|p| p == parent.plan))
                .then(|| describe(&flow.draft))
            })
            .collect();
        Ok(
            json!({"revision":state.revision,"projectId":state.project.group_id,"workflow":workflow,"subflows":children}),
        )
    }

    pub fn workflow_tree(&self, id: &str) -> Result<Value> {
        let state = self.read()?;
        let root = state
            .project
            .flows
            .iter()
            .find(|f| f.draft.id == id)
            .ok_or_else(|| Error::Missing("工作流不存在".into()))?;
        Ok(
            json!({"revision":state.revision,"projectId":state.project.group_id,"workflow":tree(&state.project,&root.draft)}),
        )
    }
}
