use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Error, Graph, Node, ParentPlan, Plan, PlanRef, Platform, Project, Result, Workflow};

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(rename = "worktreeMode", skip_serializing_if = "Option::is_none")]
    pub worktree_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistance: Option<crate::AssistancePolicy>,
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(rename = "categoryId", skip_serializing_if = "Option::is_none")]
    pub category_id: Option<String>,
    #[serde(rename = "splitRule", skip_serializing_if = "Option::is_none")]
    pub split_rule: Option<String>,
    pub mode: Option<String>,
    #[serde(rename = "maxSubflowDepth", skip_serializing_if = "Option::is_none")]
    pub max_subflow_depth: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enhancement: Option<crate::Enhancement>,
    #[serde(rename = "sourcePolicy", skip_serializing_if = "Option::is_none")]
    pub source_policy: Option<crate::SourceSetting>,
    #[serde(rename = "maxConcurrency", skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<u8>,
    #[serde(rename = "maxPerProvider", skip_serializing_if = "Option::is_none")]
    pub max_per_provider: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<Platform>>,
    pub roles: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    #[serde(flatten)]
    pub config: Config,
    nodes: Vec<NodeInput>,
    #[serde(default)]
    edges: Vec<[String; 2]>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeInput {
    pub(super) key: Option<String>,
    #[serde(flatten)]
    fields: NodeFields,
    #[serde(default)]
    pub(super) depends_on: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) subflow: Option<Box<Definition>>,
    #[serde(default)]
    plans: Vec<PlanInput>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum TaskNetwork {
    Inherit,
    Allow,
    Deny,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NodeFields {
    #[serde(rename = "worktreeMode", skip_serializing_if = "Option::is_none")]
    worktree_mode: Option<String>,
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    goal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    requirements: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    materials: Option<Vec<String>>,
    solution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagram: Option<crate::Diagram>,
    icon: Option<String>,
    agent: Option<String>,
    #[serde(rename = "inheritAgent", skip_serializing_if = "Option::is_none")]
    inherit_agent: Option<bool>,
    checks: Option<Vec<String>>,
    #[serde(rename = "targetRoles", skip_serializing_if = "Option::is_none")]
    target_roles: Option<crate::TargetRoles>,
    #[serde(rename = "targetDirectories", skip_serializing_if = "Option::is_none")]
    target_directories: Option<crate::TargetDirectories>,
    #[serde(rename = "taskNetwork", skip_serializing_if = "Option::is_none")]
    task_network: Option<TaskNetwork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skills: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    acceptance: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlanInput {
    base: Option<String>,
    #[serde(flatten)]
    fields: PlanFields,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlanFields {
    title: Option<String>,
    description: Option<String>,
    note: Option<String>,
    agent: Option<String>,
    targets: Option<Vec<Platform>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagram: Option<crate::Diagram>,
}

fn required(value: &str, field: &str) -> Result<String> {
    if value.trim().is_empty() {
        return Err(Error::invalid(format!("{field}不能为空")));
    }
    Ok(value.trim().to_string())
}

fn agent_name(value: &str) -> Result<String> {
    if value.contains(['<', '>']) {
        return Err(Error::invalid("Agent 名称包含无效字符"));
    }
    required(value, "Agent 名称")
}

impl Config {
    pub(super) fn apply(self, graph: &mut Graph, defaults: &crate::ProjectConfig) -> Result<()> {
        if let Some(mode) = self.worktree_mode {
            graph.extra.insert("worktreeMode".into(), json!(mode));
        }
        if let Some(policy) = self.assistance {
            graph.extra.insert("assistance".into(), json!(policy));
        }
        if let Some(mode) = self.enhancement {
            graph.enhancement = mode;
        }
        if let Some(setting) = self.source_policy {
            graph.source_policy = match setting {
                crate::SourceSetting::Set(policy) => Some(policy),
                crate::SourceSetting::Inherit => None,
            };
        }
        if let Some(limit) = self.max_concurrency {
            graph.max_concurrency = (limit != 0).then_some(limit);
        }
        if let Some(limit) = self.max_per_provider {
            graph.max_per_provider = (limit != 0).then_some(limit);
        }
        if self.max_subflow_depth.is_some() {
            graph.max_subflow_depth = self.max_subflow_depth;
        }
        if let Some(name) = self.name {
            graph.name = required(&name, "工作流名称")?;
        }
        if self.kind.is_some() && self.category_id.is_some() {
            return Err(Error::invalid("请只指定 categoryId 或 type 其中一项"));
        }
        if let Some(category) = self.category_id.or_else(|| self.kind.clone()) {
            defaults.check_category(&category)?;
            if self.kind.is_some() && matches!(category.as_str(), "business" | "technical") {
                graph.kind = u8::from(category == "technical");
            }
            graph.category_id = None;
            if graph.category_id() != category {
                graph.category_id = Some(category);
            }
        }
        if let Some(rule) = self.split_rule {
            let rule = rule.trim();
            graph.split_rule = (!rule.is_empty()).then(|| rule.to_owned());
        }
        if let Some(mode) = self.mode {
            graph.mode = match mode.as_str() {
                "manual" => 0,
                "semi" => 1,
                "auto" => 2,
                _ => return Err(Error::invalid("mode 应为 manual、semi 或 auto")),
            };
        }
        if let Some(platforms) = self.platforms {
            if !graph.nodes.is_empty() && !platforms.starts_with(&graph.platforms) {
                return Err(Error::invalid(
                    "已有任务的工作流仅可追加开发目标，可将旧目标设为跳过",
                ));
            }
            for node in &mut graph.nodes {
                if node.unconfigured {
                    node.live.resize(platforms.len(), None);
                    node.states.resize(platforms.len(), "unconfigured".into());
                } else if platforms.len() > graph.platforms.len() {
                    let source = node
                        .roles(&graph.platforms, &graph.roles)
                        .iter()
                        .position(|role| role == "开发")
                        .ok_or(Error::Stale)?;
                    let Some(PlanRef::Id(id)) = &node.live[source] else {
                        return Err(Error::Stale);
                    };
                    let plan = node
                        .plans
                        .iter_mut()
                        .find(|p| &p.id == id)
                        .ok_or(Error::Stale)?;
                    plan.targets.extend(graph.platforms.len()..platforms.len());
                    node.live
                        .resize(platforms.len(), Some(PlanRef::Id(id.clone())));
                    node.states.resize(platforms.len(), "ready".into());
                }
            }
            graph.roles = crate::platform::remap_roles(&graph.platforms, &graph.roles, &platforms);
            graph.platforms = platforms;
        }
        if let Some(roles) = self.roles {
            graph.roles = roles;
        }
        crate::platform::validate(&graph.platforms, &graph.roles)
    }

    pub(super) fn build(mut self, id: String, defaults: &crate::ProjectConfig) -> Result<Graph> {
        if self.kind.is_none() && self.category_id.is_none() {
            self.category_id = Some(defaults.default_category().to_owned());
        }
        let mut graph = Graph {
            id,
            parent: None,
            max_subflow_depth: None,
            enhancement: Default::default(),
            source_policy: None,
            max_concurrency: None,
            max_per_provider: None,
            name: String::new(),
            kind: u8::from(self.category_id.as_deref() == Some("technical")),
            category_id: None,
            split_rule: None,
            mode: 0,
            platforms: vec![],
            roles: vec![],
            nodes: vec![],
            edges: vec![],
            published: 0,
            archived_at: None,
            history: vec![],
            extra: serde_json::Map::from_iter([("arranged".into(), json!(true))]),
        };
        self.apply(&mut graph, defaults)?;
        required(&graph.name, "工作流名称")?;
        Ok(graph)
    }
}

fn plan(id: String, version: usize) -> Plan {
    Plan {
        id,
        title: String::new(),
        description: String::new(),
        note: String::new(),
        targets: vec![],
        draft: version > 0,
        unconfigured: false,
        version: Some(version),
        base: None,
        screenshot: None,
        diagram: None,
        extra: Default::default(),
    }
}

impl NodeFields {
    pub(super) fn apply(self, node: &mut Node) -> Result<()> {
        if let Some(name) = self.name {
            node.name = required(&name, "节点名称")?;
        }
        if let Some(goal) = self.goal {
            node.goal = goal.trim().to_owned();
        }
        if let Some(requirements) = self.requirements {
            node.requirements = requirements.trim().to_owned();
        }
        if let Some(materials) = self.materials {
            node.materials = materials
                .iter()
                .map(|s| required(s, "参考资料"))
                .collect::<Result<_>>()?;
        }
        if let Some(agent) = self.agent {
            node.agent = agent_name(&agent)?;
            node.extra.remove("inheritAgent");
        }
        if let Some(inherit) = self.inherit_agent {
            if inherit {
                node.extra.insert("inheritAgent".into(), json!(true));
            } else {
                node.extra.remove("inheritAgent");
            }
        }
        if let Some(icon) = self.icon {
            if !crate::model::identifier(&icon) {
                return Err(Error::invalid("图标标识无效"));
            }
            node.icon = icon;
        }
        if let Some(roles) = self.target_roles {
            node.target_directories
                .retain(|id, _| roles.contains_key(id));
            node.target_roles = (!roles.is_empty()).then_some(roles);
        }
        if let Some(mode) = self.worktree_mode {
            if mode == "inherit" {
                node.extra.remove("worktreeMode");
            } else {
                node.extra.insert("worktreeMode".into(), json!(mode));
            }
        }
        if let Some(network) = self.task_network {
            if matches!(network, TaskNetwork::Inherit) {
                node.extra.remove("taskNetwork");
            } else {
                node.extra
                    .insert("taskNetwork".into(), serde_json::to_value(network)?);
            }
        }
        if let Some(directories) = self.target_directories {
            node.target_directories = directories;
        }
        if let Some(checks) = self.checks {
            node.checks = checks
                .iter()
                .map(|c| required(c, "验收项"))
                .collect::<Result<_>>()?;
        }
        if let Some(skills) = self.skills {
            if skills.is_empty() {
                node.extra.remove("skills");
            } else {
                node.extra.insert("skills".into(), json!(skills));
            }
        }
        if let Some(policy) = self.acceptance {
            if policy == false {
                node.extra.remove("acceptance");
            } else {
                node.extra.insert("acceptance".into(), policy);
            }
        }
        if let Some(solution) = self.solution {
            if !node.unconfigured {
                return Err(Error::invalid(
                    "已配置节点请用 plan update 指定要编辑的方案",
                ));
            }
            node.extra
                .insert("solution".into(), json!(required(&solution, "实现方案")?));
        }
        if node.unconfigured
            && !node.name.trim().is_empty()
            && !node.checks.is_empty()
            && let Some(solution) = node.extra.get("solution").and_then(|v| v.as_str())
            && !solution.trim().is_empty()
        {
            let mut initial = plan(String::new(), 0);
            initial.diagram = self.diagram;
            initial.targets = (0..node.live.len()).collect();
            initial.title = solution.trim().chars().take(32).collect();
            initial.description = solution.trim().into();
            node.plans.push(initial);
            node.live.fill(Some(PlanRef::Legacy(0)));
            node.states.fill("ready".into());
            node.unconfigured = false;
            node.extra.remove("solution");
        } else if self.diagram.is_some() {
            return Err(Error::invalid(
                "请在创建初始方案时提供图示，已有方案请用 plan update",
            ));
        }
        Ok(())
    }
}

impl NodeInput {
    fn prepare_children(&mut self) -> Result<()> {
        if let Some(child) = &mut self.subflow {
            child.prepare_split(self.fields.acceptance.as_ref().unwrap_or(&Value::Null))?;
        }
        Ok(())
    }

    pub(crate) fn inherit_review(&mut self, policy: &serde_json::Value) {
        if !policy.is_object() {
            return;
        }
        // Evidence rules name the parent's checks, not the child's.
        let child = self.fields.acceptance.get_or_insert_with(|| json!({}));
        if let Some(fields) = child.as_object_mut() {
            fields
                .entry("mode")
                .or_insert_with(|| policy["mode"].clone());
            if fields["mode"] != "manual" {
                for key in ["reviewer", "maxRepairs"] {
                    if let Some(value) = policy.get(key) {
                        fields.entry(key).or_insert_with(|| value.clone());
                    }
                }
            }
        }
    }

    pub(super) fn build(
        mut self,
        id: Uuid,
        graph: &Graph,
        defaults: &crate::ProjectConfig,
    ) -> Result<Node> {
        let platforms = &graph.platforms;
        let roles = &graph.roles;
        if graph.enhancement == crate::Enhancement::Swarm
            && graph.mode == 2
            && self.fields.acceptance.is_none()
        {
            let agent = self
                .fields
                .agent
                .as_ref()
                .unwrap_or(&defaults.default_agent);
            self.fields.acceptance = Some(json!({"mode":"auto","reviewer":agent,"maxRepairs":2}));
        }
        if self.key.is_some() {
            return Err(Error::invalid("key 仅用于 workflow generate 内的节点引用"));
        }
        if self.subflow.is_some() {
            return Err(Error::invalid(
                "请在工作流创建或编排提案中添加 subflow，已有方案请单独创建子图",
            ));
        }
        let mut node = Node {
            id: id.to_string(),
            name: String::new(),
            goal: String::new(),
            requirements: String::new(),
            materials: vec![],
            icon: "LayoutGrid".into(),
            agent: defaults.default_agent.clone(),
            x: 0.,
            y: 0.,
            checks: defaults.checks.clone(),
            states: vec!["unconfigured".into(); platforms.len()],
            target_roles: None,
            target_directories: Default::default(),
            plans: vec![],
            live: vec![None; platforms.len()],
            unconfigured: true,
            history: vec![],
            extra: Default::default(),
        };
        node.extra.insert("inheritAgent".into(), json!(true));
        self.fields.apply(&mut node)?;
        let roles = node.roles(platforms, roles);
        for (index, candidate) in self.plans.into_iter().enumerate() {
            let plan_id = Uuid::new_v5(&id, format!("candidate/{index}").as_bytes());
            candidate.append(&mut node, platforms, &roles, plan_id.to_string())?;
        }
        Ok(node)
    }
}

impl PlanFields {
    pub(super) fn apply(
        self,
        plan: &mut Plan,
        platforms: &[Platform],
        roles: &[String],
    ) -> Result<()> {
        if let Some(title) = self.title {
            plan.title = required(&title, "方案名称")?;
        }
        if let Some(description) = self.description {
            plan.description = required(&description, "方案描述")?;
        }
        if let Some(note) = self.note {
            plan.note = note.trim().into();
        }
        if let Some(agent) = self.agent {
            plan.extra
                .insert("agent".into(), json!(agent_name(&agent)?));
        }
        if let Some(diagram) = self.diagram {
            plan.screenshot = None;
            plan.diagram = Some(diagram);
        }
        if let Some(targets) = self.targets {
            if !plan.draft {
                return Err(Error::invalid("只有尚未生效的候选方案可修改目标平台"));
            }
            plan.targets = targets
                .iter()
                .map(|p| p.index_in(platforms))
                .collect::<Result<_>>()?;
        }
        if plan.draft
            && (plan.targets.is_empty()
                || plan
                    .targets
                    .iter()
                    .any(|&i| roles.get(i).is_none_or(|r| r != "开发"))
                || plan.targets.iter().collect::<HashSet<_>>().len() != plan.targets.len())
        {
            return Err(Error::invalid("候选方案需指定互不重复的开发平台"));
        }
        required(&plan.title, "方案名称")?;
        required(&plan.description, "方案描述")?;
        plan.unconfigured = false;
        Ok(())
    }
}

impl PlanInput {
    pub(super) fn append(
        self,
        node: &mut Node,
        platforms: &[Platform],
        roles: &[String],
        id: String,
    ) -> Result<()> {
        if node.unconfigured {
            return Err(Error::invalid("请先配置任务节点"));
        }
        let version = node
            .plans
            .iter()
            .filter_map(|p| p.version)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| Error::invalid("方案版本超出范围"))?;
        let mut candidate = plan(id, version);
        candidate.targets = (0..roles.len()).filter(|&i| roles[i] == "开发").collect();
        self.fields.apply(&mut candidate, platforms, roles)?;
        candidate.base = match self.base {
            Some(base) => Some(PlanRef::Id(base)),
            None => {
                let mut bases = candidate.targets.iter().map(|&i| node.live[i].as_ref());
                let first = bases.next().flatten();
                if bases.any(|base| base != first) {
                    return Err(Error::invalid(
                        "目标平台的生效方案不同，请用 base 指定来源方案 ID",
                    ));
                }
                first.cloned()
            }
        };
        node.plans.push(candidate);
        Ok(())
    }
}

impl Definition {
    fn overrides_execution(&self) -> bool {
        let config = &self.config;
        config.mode.is_some()
            || config.enhancement.is_some()
            || config.assistance.is_some()
            || config.source_policy.is_some()
            || config.max_concurrency.is_some()
            || config.max_per_provider.is_some()
            || config.max_subflow_depth.is_some()
            || config.platforms.is_some()
    }

    pub(super) fn check_proposal(&self) -> Result<()> {
        if self.overrides_execution() {
            return Err(Error::invalid("编排中的子工作流需继承父级执行设置和平台"));
        }
        for child in self.nodes.iter().filter_map(|node| node.subflow.as_ref()) {
            child.check_proposal()?;
        }
        Ok(())
    }

    pub(crate) fn prepare_split(&mut self, policy: &serde_json::Value) -> Result<()> {
        if !(1..=10).contains(&self.nodes.len()) {
            return Err(Error::invalid("每次自主拆分限 1 至 10 个节点"));
        }
        for node in &mut self.nodes {
            node.inherit_review(policy);
            node.prepare_children()?;
        }
        if self.overrides_execution() {
            return Err(Error::invalid(
                "自主拆分需继承父级执行模式、代理来源、平台和额度，修改配置请交由用户确认",
            ));
        }
        Ok(())
    }

    pub(crate) fn prepare_swarm(
        &mut self,
        workspace: &crate::groups::swarm::Workspace,
        reviewer: Option<&str>,
        repairs: u8,
    ) -> Result<()> {
        let config = &workspace.config;
        let scope = &workspace.scope;
        if self.nodes.is_empty() || self.nodes.len() > 10 {
            return Err(Error::invalid(
                "一次自主编排应有 1 至 10 个节点，大任务可拆到子工作流",
            ));
        }
        if self.config.mode.as_deref().is_some_and(|m| m != "auto")
            || self
                .config
                .enhancement
                .is_some_and(|m| m != crate::Enhancement::Swarm)
        {
            return Err(Error::invalid(
                "swarm it 使用 auto 和 swarm，请核对工作流模式",
            ));
        }
        self.config.enhancement = Some(crate::Enhancement::Swarm);
        self.config.mode = Some("auto".into());
        let platforms = self.config.platforms.get_or_insert_with(|| {
            config
                .platforms
                .iter()
                .filter(|p| scope.contains_key(p.name()))
                .cloned()
                .collect()
        });
        let defaults = config.roles();
        let roles = self.config.roles.get_or_insert_with(|| {
            crate::platform::remap_roles(&config.platforms, &defaults, platforms)
        });
        crate::platform::validate(platforms, roles)?;
        let mut targets = crate::TargetRoles::new();
        for (p, role) in platforms.iter().zip(roles.iter()) {
            if role != "跳过" {
                targets.insert(p.name().into(), role.clone());
            }
        }
        if scope.contains_key("shared") {
            targets.insert("shared".into(), "开发".into());
        }
        for input in &mut self.nodes {
            let node = &mut input.fields;
            let selection = node.target_roles.get_or_insert_with(|| targets.clone());
            if selection.is_empty() {
                return Err(Error::invalid("请给节点指定开发对象"));
            }
            let directories = node.target_directories.get_or_insert_with(Default::default);
            let mut bound_agents = HashSet::new();
            for (platform, role) in selection {
                if role == "跳过" {
                    continue;
                }
                let available = scope.get(platform).ok_or_else(|| {
                    Error::invalid(format!(
                        "目标 {platform} 缺少本次范围内的工程目录，请核对 --root"
                    ))
                })?;
                let paths = directories.entry(platform.clone()).or_insert_with(|| {
                    available
                        .iter()
                        .map(|dir| dir.to_string_lossy().into_owned())
                        .collect()
                });
                if paths.is_empty()
                    || paths
                        .iter()
                        .any(|p| !available.iter().any(|dir| dir == std::path::Path::new(p)))
                {
                    return Err(Error::invalid(format!(
                        "目标 {platform} 的目录不在本次扫描范围内"
                    )));
                }
                if platform != "shared" && role == "开发" && paths.len() != 1 {
                    return Err(Error::invalid(format!(
                        "目标 {platform} 匹配多个工程，请用 targetDirectories 为每项任务指定一个目录"
                    )));
                }
                if platform != "shared" {
                    let target = platform.parse::<Platform>()?;
                    let group_role = &defaults[target.index_in(&config.platforms)?];
                    let flow_role = &roles[target.index_in(platforms)?];
                    if group_role == "跳过"
                        || flow_role == "跳过"
                        || (role == "开发" && (group_role != "开发" || flow_role != "开发"))
                    {
                        return Err(Error::invalid(format!(
                            "目标 {platform} 超出项目组或工作流的开发范围"
                        )));
                    }
                    if role == "开发"
                        && let Some(binding) = config.bindings.iter().find(|b| {
                            b.platform == *platform
                                && b.directory == std::path::Path::new(&paths[0])
                                && !b.agent.is_empty()
                        })
                    {
                        bound_agents.insert(binding.agent.as_str());
                    }
                }
            }
            let policy = node.acceptance.get_or_insert_with(|| json!({}));
            if *policy == false {
                input.prepare_children()?;
                continue;
            }
            let policy = policy
                .as_object_mut()
                .ok_or_else(|| Error::invalid("验收策略应为对象或 false"))?;
            let mode = policy.entry("mode").or_insert(json!("auto"));
            if mode != "manual" {
                let bound = if bound_agents.len() == 1 && node.inherit_agent != Some(false) {
                    bound_agents.into_iter().next()
                } else {
                    None
                };
                let agent = reviewer
                    .or(node.agent.as_deref())
                    .or(bound)
                    .unwrap_or(&config.default_agent);
                policy.entry("reviewer").or_insert(json!(agent));
                policy.entry("maxRepairs").or_insert(json!(repairs));
            }
            input.prepare_children()?;
        }
        Ok(())
    }

    pub fn blank(config: Config) -> Self {
        Self {
            config,
            nodes: vec![],
            edges: vec![],
        }
    }

    // Resolve initial plans before linking children. Keys and edges are local to one graph.
    pub(super) fn append_tree(
        mut self,
        project: &mut Project,
        defaults: &crate::ProjectConfig,
        id: Uuid,
        parent: Option<ParentPlan>,
        maps: &mut Vec<Value>,
    ) -> Result<usize> {
        let children: Vec<_> = self
            .nodes
            .iter_mut()
            .enumerate()
            .filter_map(|(index, node)| node.subflow.take().map(|child| (index, child)))
            .collect();
        let (mut draft, ids) = self.build(id, defaults)?;
        draft.parent = parent;
        if !children.is_empty() {
            draft.normalize(project.images.len())?;
        }
        let index = project.flows.len();
        project.flows.push(Workflow {
            draft,
            main_agent: None,
            snapshots: vec![],
        });
        maps.push(json!(ids));
        for (position, child) in children {
            child.attach(project, defaults, index, position, maps)?;
        }
        Ok(index)
    }

    pub(super) fn attach(
        mut self,
        project: &mut Project,
        defaults: &crate::ProjectConfig,
        owner_index: usize,
        position: usize,
        maps: &mut Vec<Value>,
    ) -> Result<()> {
        let owner = &project.flows[owner_index].draft;
        let node = &owner.nodes[position];
        let initial = node
            .plans
            .first()
            .filter(|p| !p.draft && !p.unconfigured)
            .ok_or_else(|| Error::invalid("请先补齐挂载子工作流的父任务与初始方案"))?;
        let link = ParentPlan {
            workflow: owner.id.clone(),
            node: node.id.clone(),
            plan: initial.id.clone(),
        };
        link.inherit(project, owner, &mut self)?;
        let child_id = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("devflow/subflow/{}", link.plan).as_bytes(),
        );
        self.append_tree(project, defaults, child_id, Some(link), maps)?;
        Ok(())
    }

    fn build(
        mut self,
        id: Uuid,
        defaults: &crate::ProjectConfig,
    ) -> Result<(Graph, BTreeMap<String, String>)> {
        let platforms = self
            .config
            .platforms
            .get_or_insert_with(|| defaults.platforms.clone());
        if *platforms == defaults.platforms {
            self.config.roles.get_or_insert_with(|| defaults.roles());
        }
        let mut graph = self.config.build(id.to_string(), defaults)?;
        let mut ids = BTreeMap::new();
        let mut edges = self.edges;
        for mut input in self.nodes {
            let key = required(&input.key.take().unwrap_or_default(), "节点 key")?;
            let node_id = Uuid::new_v5(&id, key.as_bytes());
            if ids.insert(key.clone(), node_id.to_string()).is_some() {
                return Err(Error::invalid(format!("重复节点 key「{key}」")));
            }
            edges.extend(
                input
                    .depends_on
                    .drain(..)
                    .map(|parent| [parent, key.clone()]),
            );
            let node = input.build(node_id, &graph, defaults)?;
            graph.nodes.push(node);
        }
        let resolve = |key: &str| {
            ids.get(key.trim())
                .cloned()
                .ok_or_else(|| Error::invalid(format!("依赖引用的节点 key「{key}」不存在")))
        };
        for [from, to] in edges {
            graph.edges.push([resolve(&from)?, resolve(&to)?]);
        }
        // Mirror the desktop's initial card spacing. Later edits keep manual positions.
        let (_, ranks) = graph.topology()?;
        let mut rows = BTreeMap::<usize, Vec<usize>>::new();
        for (index, node) in graph.nodes.iter().enumerate() {
            rows.entry(ranks[node.id.as_str()]).or_default().push(index);
        }
        for (rank, row) in rows {
            let center = (row.len() - 1) as f64 / 2.;
            for (column, index) in row.into_iter().enumerate() {
                graph.nodes[index].x = (column as f64 - center) * 279.;
                graph.nodes[index].y = rank as f64 * 226.;
            }
        }
        Ok((graph, ids))
    }
}
