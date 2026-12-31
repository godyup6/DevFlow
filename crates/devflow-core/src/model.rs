use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::{Error, Result};

type Extra = Map<String, Value>;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Project {
    #[serde(default, rename = "groupId")]
    pub group_id: String,
    pub project: String,
    pub flows: Vec<Workflow>,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub memory: Vec<Value>,
    #[serde(flatten)]
    pub preferences: Extra,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Workflow {
    #[serde(flatten)]
    pub draft: Graph,
    #[serde(default)]
    pub snapshots: Vec<Snapshot>,
    #[serde(default, rename = "mainAgent", skip_serializing_if = "Option::is_none")]
    pub main_agent: Option<crate::AgentSession>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    pub time: String,
    pub body: Graph,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subflows: Vec<Graph>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Enhancement {
    #[default]
    Normal,
    Swarm,
}

impl Enhancement {
    fn normal(&self) -> bool {
        *self == Self::Normal
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SourcePolicy {
    #[default]
    Smart,
    PreferNative,
    PreferIndependent,
    NativeOnly,
    IndependentOnly,
}

// An omitted edit preserves the previous override. "inherit" explicitly clears it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceSetting {
    Inherit,
    #[serde(untagged)]
    Set(SourcePolicy),
}

impl std::str::FromStr for SourceSetting {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        serde_json::from_value(Value::String(value.to_owned()))
            .map_err(|_| Error::invalid("请选择 smart、prefer-native、prefer-independent、native-only、independent-only 或 inherit"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<crate::ParentPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_subflow_depth: Option<u8>,
    #[serde(default, skip_serializing_if = "Enhancement::normal")]
    pub enhancement: Enhancement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_policy: Option<SourcePolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_per_provider: Option<u8>,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_rule: Option<String>,
    pub mode: u8,
    #[serde(default = "crate::platform::legacy")]
    pub platforms: Vec<crate::Platform>,
    pub roles: Vec<String>,
    pub nodes: Vec<Node>,
    pub edges: Vec<[String; 2]>,
    #[serde(default)]
    pub published: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<u64>,
    #[serde(default)]
    pub history: Vec<Record>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub label: String,
    pub note: String,
    pub time: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Node {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub goal: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub requirements: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<String>,
    pub icon: String,
    pub agent: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    pub checks: Vec<String>,
    pub states: Vec<String>,
    #[serde(
        default,
        rename = "targetRoles",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_roles: Option<TargetRoles>,
    #[serde(
        default,
        rename = "targetDirectories",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub target_directories: TargetDirectories,
    pub plans: Vec<Plan>,
    pub live: Vec<Option<PlanRef>>,
    #[serde(default)]
    pub unconfigured: bool,
    #[serde(default)]
    pub history: Vec<Record>,
    #[serde(flatten)]
    pub extra: Extra,
}

// The original canvas uses array indices. Resolve them once per graph,
// including each historical snapshot, before writing any record to SQLite.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum PlanRef {
    Legacy(usize),
    Id(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    #[serde(default)]
    pub id: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub note: String,
    pub targets: Vec<usize>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub unconfigured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<PlanRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagram: Option<Diagram>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Diagram {
    pub kind: String,
    pub title: String,
    pub nodes: Vec<DiagramNode>,
    #[serde(default)]
    pub edges: Vec<DiagramEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl Diagram {
    fn validate(&self) -> Result<()> {
        if !matches!(
            self.kind.as_str(),
            "class" | "architecture" | "flow" | "other"
        ) || self.title.trim().is_empty()
            || self.title.chars().count() > 100
        {
            return Err(Error::invalid("请提供有效的图示类型和 100 字以内的标题"));
        }
        if !(1..=40).contains(&self.nodes.len()) || self.edges.len() > 80 {
            return Err(Error::invalid("图示需包含 1 至 40 个节点，最多 80 条连线"));
        }
        let mut ids = HashSet::new();
        for node in &self.nodes {
            if !identifier(&node.id)
                || node.id.len() > 64
                || !ids.insert(&node.id)
                || node.label.trim().is_empty()
                || node.label.chars().count() > 100
                || node.members.len() > 24
                || node
                    .members
                    .iter()
                    .any(|s| s.trim().is_empty() || s.chars().count() > 160)
            {
                return Err(Error::invalid("请检查图示节点的标识、名称和成员列表"));
            }
        }
        for edge in &self.edges {
            if !ids.contains(&edge.from)
                || !ids.contains(&edge.to)
                || edge.label.chars().count() > 64
            {
                return Err(Error::invalid("图示连线需要引用图中节点，关系名最多 64 字"));
            }
        }
        Ok(())
    }
}

pub(crate) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_image(image: &str) -> bool {
    let Some((prefix, bytes)) = image.split_once(',') else {
        return false;
    };
    matches!(
        prefix,
        "data:image/png;base64" | "data:image/jpeg;base64" | "data:image/webp;base64"
    ) && !bytes.is_empty()
        && bytes
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
}

impl Project {
    pub fn parse(json: &str) -> Result<Self> {
        Self::parse_backup(json).map(|(project, _)| project)
    }

    pub(crate) fn parse_backup(json: &str) -> Result<(Self, Option<Vec<crate::WorkflowCategory>>)> {
        let mut value: Value = serde_json::from_str(json)?;
        let mut catalog = None;
        if value["project"].is_object() {
            if let Some(categories) = value
                .get_mut("config")
                .and_then(|c| c.get_mut("workflowCategories"))
            {
                catalog = Some(serde_json::from_value(categories.take())?);
            }
            value = value["project"].take();
        }
        let mut project: Self = serde_json::from_value(value)?;
        project.normalize()?;
        Ok((project, catalog))
    }

    pub(crate) fn normalize(&mut self) -> Result<()> {
        if self.project.trim().is_empty() {
            return Err(Error::invalid("缺少项目名称"));
        }
        if !self.images.iter().all(|image| valid_image(image)) {
            return Err(Error::invalid("方案图片格式无效"));
        }
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for flow in &mut self.flows {
            if let Some(agent) = &flow.main_agent {
                agent.resume_command()?;
            }
            let draft = &mut flow.draft;
            if !ids.insert(draft.id.clone()) {
                return Err(Error::invalid("重复的工作流 ID"));
            }
            if draft.parent.is_none()
                && draft.archived_at.is_none()
                && !names.insert(draft.name.trim().nfc().collect::<String>())
            {
                return Err(Error::invalid(format!("已有同名工作流「{}」", draft.name)));
            }
            draft.normalize(self.images.len())?;
            let mut snapshots = HashSet::new();
            for snapshot in &mut flow.snapshots {
                if !identifier(&snapshot.id)
                    || !snapshots.insert(snapshot.id.clone())
                    || snapshot.body.id != draft.id
                {
                    return Err(Error::invalid("快照 ID 或工作流归属错误"));
                }
                snapshot.body.normalize(self.images.len())?;
                for child in &mut snapshot.subflows {
                    child.normalize(self.images.len())?;
                }
                crate::subflows::validate_snapshot(snapshot)?;
            }
        }
        self.normalize_subflows()
    }
}

// Prefer the matching platform. A parent implemented on other platforms
// is a barrier until every one of its development targets has passed.
pub(crate) fn dependency_targets(
    roles: &[String],
    child: usize,
) -> impl Iterator<Item = usize> + '_ {
    roles.iter().enumerate().filter_map(move |(i, role)| {
        (role == "开发" && (i == child || roles[child] != "开发")).then_some(i)
    })
}

impl Graph {
    // Compare the final graph once, including inherited scope and batched edits.
    pub(crate) fn recheck_definitions(&mut self, prior: &Graph) -> Result<()> {
        let old_nodes: HashMap<_, _> = prior.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        for index in 0..self.nodes.len() {
            let node = &mut self.nodes[index];
            let Some(old) = old_nodes
                .get(node.id.as_str())
                .filter(|old| !old.unconfigured && !node.unconfigured)
            else {
                continue;
            };
            let old_roles = old.roles(&prior.platforms, &prior.roles);
            let roles = node.roles(&self.platforms, &self.roles);
            let common = old.goal() != node.goal()
                || old.requirements != node.requirements
                || old.materials != node.materials
                || old.checks != node.checks
                || old.extra.get("acceptance") != node.extra.get("acceptance")
                || old.shared_role() != node.shared_role()
                || old.target_directories.get("shared") != node.target_directories.get("shared")
                || self.platforms.iter().enumerate().any(|(i, p)| {
                    let was_reference = old_roles.get(i).is_some_and(|r| r == "仅参考");
                    let reference = roles[i] == "仅参考";
                    reference != was_reference
                        || reference
                            && old.target_directories.get(p.name())
                                != node.target_directories.get(p.name())
                });
            if !common && old_roles == roles && old.target_directories == node.target_directories {
                continue;
            }
            let mut recheck = vec![false; roles.len()];
            for (i, role) in roles.iter().enumerate() {
                let id = self.platforms[i].name();
                recheck[i] = role == "开发"
                    && (common
                        || old_roles.get(i) != Some(role)
                        || old.target_directories.get(id) != node.target_directories.get(id));
                if recheck[i] && node.states[i] == "done" {
                    node.states[i] = "verify".into();
                }
            }
            let id = node.id.clone();
            self.verify_dependents(&id, |child, source| {
                recheck[source]
                    || child >= old_roles.len()
                    || dependency_targets(&old_roles, child).ne(dependency_targets(&roles, child))
            })?;
        }
        Ok(())
    }

    // Follow the same platform edges used to freeze upstream inputs. Even an
    // unfinished intermediate task can lead to previously accepted descendants.
    pub(crate) fn verify_dependents(
        &mut self,
        id: &str,
        changed: impl Fn(usize, usize) -> bool,
    ) -> Result<Vec<String>> {
        let positions: HashMap<_, _> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let start = *positions.get(id).ok_or(Error::Stale)?;
        let mut children = vec![Vec::new(); self.nodes.len()];
        for [from, to] in &self.edges {
            let parent = *positions.get(from.as_str()).ok_or(Error::Stale)?;
            children[parent].push(*positions.get(to.as_str()).ok_or(Error::Stale)?);
        }
        let roles: Vec<_> = self
            .nodes
            .iter()
            .map(|n| n.roles(&self.platforms, &self.roles))
            .collect();
        let mut pending = VecDeque::from([start]);
        let mut affected = vec![HashSet::new(); self.nodes.len()];
        while let Some(parent) = pending.pop_front() {
            for &child in &children[parent] {
                for (i, role) in roles[child].iter().enumerate() {
                    if role != "开发" || affected[child].contains(&i) {
                        continue;
                    }
                    let depends = dependency_targets(&roles[parent], i).any(|source| {
                        if parent == start {
                            changed(i, source)
                        } else {
                            affected[parent].contains(&source)
                        }
                    });
                    if depends {
                        affected[child].insert(i);
                        pending.push_back(child);
                    }
                }
            }
        }
        let mut verify = Vec::new();
        for (node, indices) in self.nodes.iter_mut().zip(affected) {
            let mut changed = false;
            for i in indices {
                if node.states[i] == "done" {
                    node.states[i] = "verify".into();
                    changed = true;
                }
            }
            if changed {
                verify.push(node.id.clone());
            }
        }
        Ok(verify)
    }

    pub(crate) fn normalize(&mut self, images: usize) -> Result<()> {
        if self
            .category_id
            .as_deref()
            .is_some_and(|id| !crate::categories::valid_id(id))
        {
            return Err(Error::invalid(
                "工作流组别不存在，请核对当前项目组的组别 ID",
            ));
        }
        if let Some(rule) = &self.split_rule {
            crate::categories::check_rule(rule)?;
        }
        if std::iter::once(&self.extra)
            .chain(self.nodes.iter().map(|n| &n.extra))
            .filter_map(|extra| extra.get("worktreeMode"))
            .any(|mode| !matches!(mode.as_str(), Some("isolated" | "shared")))
        {
            return Err(Error::invalid("worktreeMode 可选 isolated、shared"));
        }
        if self.max_concurrency == Some(0) || self.max_per_provider == Some(0) {
            return Err(Error::invalid("并发额度需要大于零"));
        }
        if self
            .max_subflow_depth
            .is_some_and(|depth| !(1..=10).contains(&depth))
            || self.parent.is_some() && self.max_subflow_depth.is_some()
        {
            return Err(Error::invalid(
                "请在根工作流设置子工作流深度，范围为 1 至 10 层",
            ));
        }
        if let Some(policy) = self.extra.get("assistance") {
            serde_json::from_value::<crate::AssistancePolicy>(policy.clone())?.validate()?;
        }
        if self.extra.contains_key("mainAgent") {
            return Err(Error::invalid("请通过工作流设置绑定总 Agent"));
        }
        if !identifier(&self.id) || self.name.trim().is_empty() || self.kind > 1 || self.mode > 2 {
            return Err(Error::invalid("工作流名称、ID、类型、模式或平台角色无效"));
        }
        crate::platform::validate(&self.platforms, &self.roles)?;
        for node in &mut self.nodes {
            if let Some(roles) = &node.target_roles {
                if roles
                    .keys()
                    .any(|id| id != "shared" && !self.platforms.iter().any(|p| p.name() == id))
                    || roles
                        .values()
                        .any(|role| !matches!(role.as_str(), "开发" | "仅参考" | "跳过"))
                {
                    return Err(Error::invalid(
                        "节点开发对象或角色无效，请选择工作流内的目标",
                    ));
                }
                if !node.unconfigured
                    && !roles
                        .iter()
                        .any(|(id, role)| id != "shared" && role == "开发")
                {
                    return Err(Error::invalid(
                        "节点至少需要一个开发对象，公共工程只能随目标参与",
                    ));
                }
            }
            for (id, directories) in &node.target_directories {
                if !node
                    .target_roles
                    .as_ref()
                    .is_some_and(|r| r.contains_key(id))
                    || (!node.unconfigured && directories.is_empty())
                    || directories.iter().any(|dir| dir.trim().is_empty())
                    || directories.iter().collect::<HashSet<_>>().len() != directories.len()
                {
                    return Err(Error::invalid(
                        "请为自定义开发对象选择有效且不重复的工程目录",
                    ));
                }
            }
            node.normalize(&self.id, images, self.platforms.len())?;
        }
        self.blocked()?;
        Ok(())
    }

    // Validate the DAG and propagate blocked status in topological order.
    pub(crate) fn blocked(&self) -> Result<HashSet<&str>> {
        Ok(self.topology()?.0)
    }

    pub(crate) fn topology(&self) -> Result<(HashSet<&str>, HashMap<&str, usize>)> {
        let mut ranks = HashMap::new();
        let mut incoming = HashMap::new();
        let mut children = HashMap::<&str, Vec<&str>>::new();
        let mut blocked = HashSet::new();
        for node in &self.nodes {
            if incoming.insert(node.id.as_str(), 0usize).is_some() {
                return Err(Error::invalid("重复的节点 ID"));
            }
            if node.unconfigured {
                blocked.insert(node.id.as_str());
            }
        }
        let mut unique = HashSet::new();
        for edge @ [from, to] in &self.edges {
            if !unique.insert(edge) || !incoming.contains_key(from.as_str()) {
                return Err(Error::invalid("依赖重复或起点不存在"));
            }
            *incoming
                .get_mut(to.as_str())
                .ok_or_else(|| Error::invalid("依赖终点不存在"))? += 1;
            children.entry(from).or_default().push(to);
        }
        let mut ready: VecDeque<_> = incoming
            .iter()
            .filter_map(|(&id, &count)| (count == 0).then_some(id))
            .collect();
        let mut visited = 0;
        while let Some(id) = ready.pop_front() {
            visited += 1;
            let rank = *ranks.entry(id).or_insert(0);
            for &child in children.get(id).into_iter().flatten() {
                let next = ranks.entry(child).or_insert(0);
                *next = (*next).max(rank + 1);
                if blocked.contains(id) {
                    blocked.insert(child);
                }
                let count = incoming.get_mut(child).unwrap();
                *count -= 1;
                if *count == 0 {
                    ready.push_back(child);
                }
            }
        }
        if visited != self.nodes.len() {
            return Err(Error::invalid("工作流存在循环依赖"));
        }
        Ok((blocked, ranks))
    }

    pub(crate) fn release(&self) -> Result<Self> {
        let graph = self.release_projection()?;
        if graph.nodes.is_empty() {
            return Err(Error::invalid("请至少配置一个可发布的节点"));
        }
        Ok(graph)
    }

    // Keep an empty child linked so its parent cannot bypass pending work.
    pub(crate) fn release_projection(&self) -> Result<Self> {
        if self.archived_at.is_some() {
            return Err(Error::invalid("请先恢复已归档的工作流"));
        }
        let blocked = self.blocked()?;
        let mut graph = self.clone();
        graph.nodes.retain(|n| !blocked.contains(n.id.as_str()));
        graph
            .edges
            .retain(|[a, b]| !blocked.contains(a.as_str()) && !blocked.contains(b.as_str()));
        let mut groups = HashMap::new();
        for node in &graph.nodes {
            if let Some(group) = node.extra.get("group").and_then(Value::as_str) {
                *groups.entry(group.to_owned()).or_insert(0) += 1;
            }
        }
        for node in &mut graph.nodes {
            node.plans.retain(|p| !p.unconfigured);
            if let Some(group) = node.extra.get("group").and_then(Value::as_str)
                && groups[group] == 1
            {
                node.extra.remove("group");
            }
        }
        Ok(graph)
    }
}

// Use stable target IDs so appending a platform never expands an explicit selection.
pub type TargetRoles = BTreeMap<String, String>;
pub type TargetDirectories = BTreeMap<String, Vec<String>>;

pub(crate) fn resolve_roles(
    platforms: &[crate::Platform],
    defaults: &[String],
    custom: Option<&TargetRoles>,
) -> Vec<String> {
    match custom {
        None => defaults.to_vec(),
        Some(roles) => platforms
            .iter()
            .map(|p| {
                roles
                    .get(p.name())
                    .map(String::as_str)
                    .unwrap_or("跳过")
                    .to_owned()
            })
            .collect(),
    }
}

impl Node {
    pub fn goal(&self) -> &str {
        if self.goal.trim().is_empty() {
            &self.name
        } else {
            &self.goal
        }
    }

    pub(crate) fn shared_role(&self) -> &str {
        match &self.target_roles {
            None => "开发",
            Some(roles) => roles.get("shared").map(String::as_str).unwrap_or("跳过"),
        }
    }

    pub(crate) fn roles(&self, platforms: &[crate::Platform], defaults: &[String]) -> Vec<String> {
        resolve_roles(platforms, defaults, self.target_roles.as_ref())
    }

    fn normalize(&mut self, flow: &str, images: usize, count: usize) -> Result<()> {
        if !identifier(&self.id)
            || !identifier(&self.icon)
            || self.agent.contains(['<', '>'])
            || self
                .extra
                .get("group")
                .is_some_and(|v| !v.as_str().is_some_and(identifier))
            || self.states.len() != count
            || self.live.len() != count
            || self.states.iter().any(|s| {
                !matches!(
                    s.as_str(),
                    "unconfigured" | "done" | "ready" | "verify" | "wip"
                )
            })
        {
            return Err(Error::invalid("节点标识或平台状态无效"));
        }
        if self
            .extra
            .get("taskNetwork")
            .is_some_and(|v| !matches!(v.as_str(), Some("allow" | "deny" | "inherit")))
        {
            return Err(Error::invalid("taskNetwork 可选 inherit、allow、deny"));
        }
        crate::runs::acceptance::validate_node(self)?;
        if self.goal.trim().is_empty() {
            self.goal.clear();
        }
        if self.materials.iter().any(|s| s.trim().is_empty()) {
            return Err(Error::invalid("materials 的每项参考资料应为非空文本"));
        }
        if self.unconfigured {
            if !self.plans.is_empty() || self.live.iter().any(Option::is_some) {
                return Err(Error::invalid("未配置节点不能有生效方案"));
            }
            self.extra
                .entry("solution")
                .or_insert_with(|| Value::from(""));
            return Ok(());
        }
        if self.name.trim().is_empty() || self.checks.is_empty() {
            return Err(Error::invalid("已配置节点缺少名称或验收规则"));
        }
        let mut ids: Vec<String> = Vec::new();
        let mut versions = HashSet::new();
        for (index, plan) in self.plans.iter_mut().enumerate() {
            if let Some(diagram) = &plan.diagram {
                if plan.screenshot.is_some() {
                    return Err(Error::invalid("每个方案只能有一张图示"));
                }
                diagram.validate()?;
            }
            let version = *plan.version.get_or_insert(index);
            if plan.id.is_empty() {
                let key = format!("devflow/{flow}/{}/{version}", self.id);
                plan.id = Uuid::new_v5(&Uuid::NAMESPACE_URL, key.as_bytes()).to_string();
            }
            if !identifier(&plan.id)
                || ids.contains(&plan.id)
                || !versions.insert(version)
                || plan.screenshot.is_some_and(|i| i >= images)
                || plan.targets.iter().any(|&i| i >= count)
                || plan.targets.iter().collect::<HashSet<_>>().len() != plan.targets.len()
                || plan.extra.get("pendingTargets").is_some_and(|v| {
                    v.as_array().is_none_or(|pending| {
                        pending.iter().any(|p| {
                            p.as_u64()
                                .is_none_or(|i| !plan.targets.contains(&(i as usize)))
                        })
                    })
                })
                || plan
                    .extra
                    .get("codeLinks")
                    .and_then(Value::as_array)
                    .is_some_and(|links| {
                        links.iter().any(|link| {
                            link["platform"].as_u64().is_some_and(|p| p >= count as u64)
                        })
                    })
                || (!plan.unconfigured
                    && (plan.title.trim().is_empty()
                        || plan.description.trim().is_empty()
                        || plan.targets.is_empty()))
            {
                return Err(Error::invalid("方案标识、图片索引或平台错误"));
            }
            if let Some(base) = &mut plan.base {
                base.resolve(&ids)?;
            }
            ids.push(plan.id.clone());
        }
        for plan in &self.plans {
            if let Some(PlanRef::Id(base)) = &plan.base
                && self.plans.iter().any(|p| p.id == *base && p.unconfigured)
            {
                return Err(Error::invalid("来源方案尚未完成配置"));
            }
        }
        for (platform, reference) in self.live.iter_mut().enumerate() {
            let reference = reference
                .as_mut()
                .ok_or_else(|| Error::invalid("缺少生效方案"))?;
            let plan = &self.plans[reference.resolve(&ids)?];
            if plan.draft
                || plan.unconfigured
                || !plan.targets.contains(&platform)
                || plan.extra.get("abandoned") == Some(&Value::Bool(true))
            {
                return Err(Error::invalid("平台生效方案无效"));
            }
        }
        Ok(())
    }
}

impl PlanRef {
    fn resolve(&mut self, ids: &[String]) -> Result<usize> {
        let index = match self {
            Self::Legacy(i) => Some(*i).filter(|&i| i < ids.len()),
            Self::Id(id) => ids.iter().position(|value| value == id),
        }
        .ok_or_else(|| Error::invalid("方案引用不存在"))?;
        *self = Self::Id(ids[index].clone());
        Ok(index)
    }
}
