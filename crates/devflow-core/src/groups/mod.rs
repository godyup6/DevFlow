mod adapter;
pub use adapter::CustomAdapter;
mod scan;
pub(crate) mod swarm;
pub use scan::{Binding, Scan, ScanRule, scan_projects, scan_projects_with_rules};

use crate::{Error, Platform, Result, Store, storage::check_revision};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

pub(crate) const FAILED_WORKTREE_DAYS: u16 = 7;

fn default_retention(days: &u16) -> bool {
    *days == FAILED_WORKTREE_DAYS
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectConfig {
    pub workflow_categories: Vec<crate::WorkflowCategory>,
    pub source_policy: crate::SourcePolicy,
    pub max_concurrency: u8,
    pub max_per_provider: u8,
    pub icon: String,
    pub description: String,
    pub default_agent: String,
    pub agents: std::collections::BTreeMap<String, AgentConfig>,
    pub checks: Vec<String>,
    pub platforms: Vec<Platform>,
    pub roles: Option<Vec<String>>,
    pub worktree_dir: String,
    pub auto_clean_worktrees: bool,
    #[serde(skip_serializing_if = "default_retention")]
    pub failed_worktree_retention_days: u16,
    pub skills: Vec<String>,
    pub conventions: String,
    pub bindings: Vec<Binding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scan_rules: Vec<ScanRule>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AgentConfig {
    pub enabled: bool,
    pub path: String,
    pub timeout_seconds: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub task_network_access: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter: Option<CustomAdapter>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: String::new(),
            timeout_seconds: 3600,
            task_network_access: false,
            notifications: None,
            adapter: None,
        }
    }
}

impl AgentConfig {
    pub fn validate_for(&self, provider: &str) -> Result<()> {
        if self.task_network_access && provider != "codex" {
            return Err(Error::invalid("任务沙箱联网仅适用于 Codex CLI"));
        }
        if let Some(events) = &self.notifications
            && (!matches!(provider, "codex" | "claude" | "antigravity")
                || events.iter().any(|event| {
                    !matches!(
                        event.as_str(),
                        "failed" | "review" | "intervention" | "accepted" | "attention"
                    )
                }))
        {
            return Err(Error::invalid(
                "桌面总会话通知类型可选 failed、review、intervention、accepted 和兼容选项 attention",
            ));
        }
        if provider != "custom" && self.adapter.is_some() {
            return Err(Error::invalid("仅 custom 支持配置适配器"));
        }
        self.validate()
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(adapter) = &self.adapter {
            adapter.validate()?;
        }
        if !(1..=86400).contains(&self.timeout_seconds) {
            return Err(Error::invalid("Agent 超时范围为 1 至 86400 秒"));
        }
        if !self.path.is_empty()
            && (!std::path::Path::new(&self.path).is_absolute()
                || self.path.chars().any(char::is_control))
        {
            return Err(Error::invalid("请填写可执行文件的绝对路径"));
        }
        Ok(())
    }
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            workflow_categories: crate::categories::defaults(),
            icon: "Box".into(),
            source_policy: Default::default(),
            max_concurrency: 4,
            max_per_provider: 2,
            description: String::new(),
            default_agent: "Codex".into(),
            agents: Default::default(),
            checks: vec!["编译检查".into(), "单元测试".into()],
            platforms: crate::platform::legacy(),
            roles: None,
            worktree_dir: String::new(),
            auto_clean_worktrees: true,
            failed_worktree_retention_days: FAILED_WORKTREE_DAYS,
            skills: vec![],
            conventions: String::new(),
            bindings: vec![],
            scan_rules: vec![],
        }
    }
}

impl ProjectConfig {
    pub fn roles(&self) -> Vec<String> {
        if let Some(roles) = &self.roles {
            return roles.clone();
        }
        let bound = self.bindings.iter().any(|b| b.platform != "shared");
        self.platforms
            .iter()
            .map(|p| {
                if !bound || self.bindings.iter().any(|b| b.platform == p.name()) {
                    "开发".into()
                } else {
                    "跳过".into()
                }
            })
            .collect()
    }

    fn merge(&mut self, patch: Value) -> Result<()> {
        let changes = patch
            .as_object()
            .ok_or_else(|| Error::invalid("项目组配置应为 JSON 对象"))?;
        let mut merged = serde_json::to_value(&*self)?;
        merged.as_object_mut().unwrap().extend(changes.clone());
        let mut updated: Self = serde_json::from_value(merged)?;
        crate::categories::normalize(&mut updated.workflow_categories)?;
        if updated.failed_worktree_retention_days > 365 {
            return Err(Error::invalid("失败工作区保留天数应为 0 到 365 的整数"));
        }
        if updated.max_concurrency == 0 || updated.max_per_provider == 0 {
            return Err(Error::invalid("并发额度需要大于零"));
        }
        if updated.platforms != self.platforms
            && !changes.contains_key("roles")
            && let Some(roles) = &self.roles
        {
            updated.roles = Some(crate::platform::remap_roles(
                &self.platforms,
                roles,
                &updated.platforms,
            ));
        }
        updated.default_agent = updated.default_agent.trim().to_owned();
        crate::runs::acceptance::validate_skills(&updated.skills)?;
        if updated.default_agent.is_empty()
            || updated.default_agent.contains(['<', '>'])
            || updated.checks.is_empty()
            || updated.checks.iter().any(|s| s.trim().is_empty())
        {
            return Err(Error::invalid("请填写默认 Agent 和至少一项有效验收规则"));
        }
        if !matches!(
            updated.icon.as_str(),
            "Box" | "Layers" | "Workflow" | "Code2" | "Database" | "Heart" | "LayoutGrid"
        ) {
            return Err(Error::invalid("项目组图标无效"));
        }
        for (id, agent) in &updated.agents {
            if !matches!(id.as_str(), "codex" | "claude" | "antigravity" | "custom") {
                return Err(Error::invalid("未知 Agent 配置"));
            }
            agent.validate_for(id)?;
        }
        scan::validate_rules(&updated.scan_rules)?;
        let mut unique = HashSet::new();
        for (index, binding) in updated.bindings.iter_mut().enumerate() {
            if binding.platform != "shared"
                && !updated
                    .platforms
                    .iter()
                    .any(|p| p.name() == binding.platform)
            {
                return Err(Error::invalid(format!(
                    "请先配置工程对应的开发目标「{}」",
                    binding.platform
                )));
            }
            binding.validate_environment()?;
            binding.agent = binding.agent.trim().to_owned();
            if let Some(old) = self
                .bindings
                .iter()
                .find(|old| old.directory == binding.directory && old.platform == binding.platform)
            {
                // Preserve the original discovery even if a volume is offline.
                binding.repository.clone_from(&old.repository);
                binding.subdirectory.clone_from(&old.subdirectory);
                binding.branch.clone_from(&old.branch);
                // CLI updates that only add preparation settings can omit the
                // discovered branch names. An explicit empty string still resets them.
                if let Some(raw) = changes.get("bindings").and_then(|list| list.get(index)) {
                    if raw.get("baseBranch").is_none() {
                        binding.base_branch.clone_from(&old.base_branch);
                    }
                    if raw.get("targetBranch").is_none() {
                        binding.target_branch.clone_from(&old.target_branch);
                    }
                }
            } else {
                binding.resolve()?;
            }
            if binding.agent.contains(['<', '>'])
                || !unique.insert((&binding.platform, &binding.directory))
            {
                return Err(Error::invalid("重复的工程目录或无效的 Agent 名称"));
            }
        }
        crate::platform::validate(&updated.platforms, &updated.roles())?;
        *self = updated;
        Ok(())
    }

    pub(crate) fn development(
        &self,
        platform: &Platform,
        platforms: &[Platform],
        roles: &Value,
        node: &Value,
    ) -> Value {
        let mut bindings = Vec::new();
        for binding in &self.bindings {
            let role = if binding.platform == platform.name() {
                "开发"
            } else if binding.platform == "shared" {
                match node.get("targetRoles") {
                    None => "公共",
                    Some(selection) if selection["shared"] == "开发" => "公共",
                    Some(selection) if selection["shared"] == "仅参考" => "仅参考",
                    _ => continue,
                }
            } else if platforms
                .iter()
                .position(|p| p.name() == binding.platform)
                .is_some_and(|i| roles[i] == "仅参考")
            {
                "仅参考"
            } else {
                continue;
            };
            if let Some(allowed) = node["targetDirectories"][&binding.platform].as_array()
                && !allowed.contains(&json!(binding.directory))
            {
                continue;
            }
            let mut value = json!(binding);
            value["role"] = json!(role);
            bindings.push(value);
        }
        if bindings.is_empty()
            && self.skills.is_empty()
            && self.conventions.is_empty()
            && self.worktree_dir.is_empty()
        {
            return Value::Null;
        }
        json!({"bindings":bindings,"skills":self.skills,"conventions":self.conventions,"worktreeDir":self.worktree_dir})
    }

    pub(crate) fn preferred(development: &Value, node_agent: &str, inherit: bool) -> String {
        if inherit {
            let mut agents = development["bindings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["role"] == "开发")
                .filter_map(|b| b["agent"].as_str())
                .filter(|name| !name.trim().is_empty());
            if let Some(agent) = agents.next()
                && agents.all(|a| a == agent)
            {
                return agent.to_owned();
            }
        }
        node_agent.to_string()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum GroupChange {
    Categories {
        id: String,
        changes: crate::CategoryChanges,
    },
    Create {
        name: String,
        config: Option<Value>,
        #[serde(default)]
        activate: bool,
    },
    Update {
        id: String,
        name: Option<String>,
        config: Option<Value>,
    },
    Switch {
        id: String,
    },
    Archive {
        id: String,
    },
    Restore {
        id: String,
        name: Option<String>,
    },
    Configure {
        id: String,
        roots: Vec<PathBuf>,
    },
}

fn name_key(name: &str) -> Result<String> {
    let key: String = name.trim().nfc().collect();
    if key.is_empty() {
        return Err(Error::invalid("请填写项目组名称"));
    }
    Ok(key)
}

fn available(tx: &Transaction, id: &str, name: &str) -> Result<String> {
    let key = name_key(name)?;
    let taken = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_groups
            WHERE id<>? AND name_key=? AND archived_at IS NULL)",
        params![id, key],
        |row| row.get::<_, bool>(0),
    )?;
    if taken {
        return Err(Error::invalid(format!(
            "已有同名项目组「{name}」，请换一个名称"
        )));
    }
    Ok(key)
}

pub(crate) fn migrate(tx: &Transaction) -> Result<()> {
    tx.execute_batch(include_str!("../groups.sql"))?;
    let prior: Option<String> = tx
        .query_row(
            "SELECT json_extract(metadata,'$.project') FROM single_project",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(name) = prior {
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO project_groups(id,name_key,metadata) SELECT ?,?,metadata FROM single_project",
            params![id, name_key(&name)?],
        )?;
        tx.execute("UPDATE workflows SET group_id=?", [&id])?;
        tx.execute(
            "INSERT INTO project SELECT 1,revision,? FROM single_project",
            [&id],
        )?;
    }
    tx.execute("DROP TABLE single_project", [])?;
    Ok(())
}

pub(crate) fn initialize(tx: &Transaction, name: &str) -> Result<String> {
    let id = Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO project_groups(id,name_key,metadata) VALUES(?,?,?)",
        params![
            id,
            name_key(name)?,
            json!({"project":name,"flows":[]}).to_string()
        ],
    )?;
    tx.execute("INSERT INTO project VALUES(1,0,?)", [&id])?;
    Ok(id)
}

pub(crate) fn selected(db: &Connection) -> Result<String> {
    db.query_row("SELECT id FROM selected_group", [], |r| r.get(0))
        .optional()?
        .ok_or_else(|| Error::Missing("请先新建或恢复项目组".into()))
}

pub(crate) fn save_metadata(tx: &Transaction, id: &str, project: &crate::Project) -> Result<()> {
    let key = available(tx, id, &project.project)?;
    tx.execute(
        "UPDATE project_groups SET metadata=?,name_key=? WHERE id=?",
        params![serde_json::to_string(project)?, key, id],
    )?;
    Ok(())
}

fn current(db: &Connection) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT current_group FROM project", [], |r| r.get(0))
        .optional()?
        .flatten())
}

fn details(db: &Connection, id: &str) -> Result<Value> {
    let (name, archived, config, memory): (String, Option<i64>, String, Option<String>) = db
        .query_row(
            "SELECT json_extract(metadata,'$.project'), archived_at, config,
                    json_extract(metadata,'$.memory') FROM project_groups WHERE id=?",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| Error::Missing("项目组不存在".into()))?;
    let config: ProjectConfig = serde_json::from_str(&config)?;
    let memory: Value = serde_json::from_str(memory.as_deref().unwrap_or("[]"))?;
    Ok(
        json!({"id":id,"name":name,"archivedAt":archived,"config":config,"roles":config.roles(),"memory":memory}),
    )
}

fn configure(config: &mut ProjectConfig, scan: &Scan) -> Value {
    let mut added = vec![];
    let mut ambiguous = vec![];
    let mut retained = vec![];
    let mut incomplete = vec![];
    let ids = scan
        .candidates
        .iter()
        .map(|c| c.binding.platform.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    for platform in ids {
        let candidates: Vec<_> = scan
            .candidates
            .iter()
            .filter(|c| c.binding.platform == platform)
            .collect();
        if candidates.is_empty() {
            continue;
        }
        if config.bindings.iter().any(|b| b.platform == platform) {
            retained.push(platform);
        } else if candidates.len() > 1 {
            ambiguous.push(platform);
        } else if scan.incomplete {
            incomplete.push(platform);
        } else {
            if let Ok(target) = platform.parse::<Platform>()
                && !config.platforms.contains(&target)
            {
                config.platforms.push(target);
                if let Some(roles) = &mut config.roles {
                    roles.push("开发".into());
                }
            }
            config.bindings.push(candidates[0].binding.clone());
            added.push(platform);
        }
    }
    json!({"added":added,"ambiguous":ambiguous,"retained":retained,"incomplete":incomplete,"scan":scan})
}

fn apply(
    tx: &Transaction,
    request_id: &str,
    expected: u64,
    change: GroupChange,
    scan: Option<Scan>,
    preview: bool,
) -> Result<Value> {
    check_revision(tx, expected)?;
    let mut active = current(tx)?;
    let mut report = Value::Null;
    let mut moved = Vec::new();
    let mut stale = vec![];
    let mut changed = true;
    let id = match change {
        GroupChange::Create {
            name,
            config,
            activate,
        } => {
            let id = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("devflow/group/{request_id}").as_bytes(),
            )
            .to_string();
            let key = available(tx, &id, &name)?;
            let mut settings = ProjectConfig::default();
            if let Some(patch) = config {
                settings.merge(patch)?
            }
            let metadata = json!({"project":name.trim(),"flows":[],"memory":[],"images":[]});
            tx.execute(
                "INSERT INTO project_groups(id,name_key,metadata,config) VALUES(?,?,?,?)",
                params![
                    id,
                    key,
                    metadata.to_string(),
                    serde_json::to_string(&settings)?
                ],
            )?;
            crate::ProjectView::empty().write(tx, &id)?;
            if activate || active.is_none() {
                active = Some(id.clone())
            }
            id
        }
        GroupChange::Restore { id, name } => {
            let info = details(tx, &id)?;
            if info["archivedAt"].is_null() {
                return Err(Error::invalid("项目组已在使用中"));
            }
            let name = name
                .as_deref()
                .unwrap_or(info["name"].as_str().unwrap())
                .trim();
            let key = available(tx, &id, name)?;
            tx.execute(
                "UPDATE project_groups SET archived_at=NULL, name_key=?,
                    metadata=json_set(metadata,'$.project',?) WHERE id=?",
                params![key, name, id],
            )?;
            if active.is_none() {
                active = Some(id.clone())
            }
            id
        }
        GroupChange::Switch { id } => {
            if !details(tx, &id)?["archivedAt"].is_null() {
                return Err(Error::invalid("请先恢复已归档项目组"));
            }
            changed = active.as_ref() != Some(&id);
            active = Some(id.clone());
            id
        }
        GroupChange::Archive { id } => {
            let archived = tx.execute(
                "UPDATE project_groups SET archived_at=unixepoch()*1000 WHERE id=? AND archived_at IS NULL",
                [&id],
            )?;
            if archived != 1 {
                return Err(Error::invalid("项目组不存在或已归档"));
            }
            stale = crate::runs::invalidate_group(tx, &id, None)?;
            if active.as_ref() == Some(&id) {
                active = tx.query_row(
                    "SELECT id FROM project_groups WHERE archived_at IS NULL ORDER BY rowid LIMIT 1",
                    [], |row| row.get(0),
                ).optional()?;
            }
            id
        }
        GroupChange::Update { ref id, .. }
        | GroupChange::Configure { ref id, .. }
        | GroupChange::Categories { ref id, .. } => {
            let id = id.clone();
            let (name, config, categories) = match change {
                GroupChange::Update { name, config, .. } => (name, config, None),
                GroupChange::Categories { changes, .. } => (None, None, Some(changes)),
                _ => (None, None, None),
            };
            let info = details(tx, &id)?;
            if !info["archivedAt"].is_null() {
                return Err(Error::invalid("请先恢复已归档项目组"));
            }
            let name = name
                .as_deref()
                .unwrap_or(info["name"].as_str().unwrap())
                .trim();
            let key = available(tx, &id, name)?;
            let mut settings: ProjectConfig = serde_json::from_value(info["config"].clone())?;
            let previous_categories = settings.workflow_categories.clone();
            let categories_only = categories.is_some();
            let move_to = categories
                .map(|patch| patch.apply(&mut settings))
                .transpose()?
                .flatten();
            if let Some(patch) = config {
                settings.merge(patch)?
            }
            if let Some(scan) = scan {
                report = configure(&mut settings, &scan);
                crate::platform::validate(&settings.platforms, &settings.roles())?;
            }
            let new_config = json!(settings);
            changed = info["name"] != name || info["config"] != new_config;
            if changed {
                moved = crate::categories::move_removed(
                    tx,
                    &id,
                    &previous_categories,
                    &settings.workflow_categories,
                    move_to.as_deref(),
                )?;
                tx.execute(
                    "UPDATE project_groups SET name_key=?, metadata=json_set(metadata,'$.project',?),
                        config=? WHERE id=?",
                    params![key, name, new_config.to_string(), id],
                )?;
                if !categories_only && info["config"] != new_config {
                    stale = crate::runs::invalidate_group(tx, &id, Some(&settings))?;
                }
            }
            id
        }
    };
    if changed {
        tx.execute(
            "INSERT INTO project VALUES(1,?,?) ON CONFLICT(id) DO UPDATE
                SET revision=excluded.revision, current_group=excluded.current_group",
            params![expected + 1, active],
        )?;
        tx.execute(
            "INSERT INTO events(revision,kind) VALUES(?,'project')",
            [expected + 1],
        )?;
    }
    Ok(
        json!({"requestId":request_id,"revision":expected+u64::from(changed && !preview),"changed":changed,
        "dryRun":preview,"currentId":active,"group":details(tx,&id)?,"staleRuns":stale,
        "movedWorkflows":moved,"discovery":report}),
    )
}

impl Store {
    pub fn select_group(&mut self, id: &str) -> Result<()> {
        if !details(&self.0, id)?["archivedAt"].is_null() {
            return Err(Error::invalid("请先恢复已归档项目组"));
        }
        self.0
            .execute("INSERT OR REPLACE INTO group_scope VALUES(1,?)", [id])?;
        Ok(())
    }

    pub fn groups(&self) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        let mut query = tx.prepare(
            "SELECT id, json_extract(metadata,'$.project'), archived_at,
                coalesce(json_extract(config,'$.icon'),'Box'),
                (SELECT count(*) FROM workflows WHERE group_id=g.id AND json_extract(body,'$.archivedAt') IS NULL),
                (SELECT json_group_array(DISTINCT json_extract(value,'$.directory'))
                 FROM json_each(g.config,'$.bindings') WHERE json_extract(value,'$.directory') <> '')
             FROM project_groups g ORDER BY archived_at IS NOT NULL, rowid",
        )?;
        let mut rows = query.query([])?;
        let mut groups = Vec::new();
        while let Some(row) = rows.next()? {
            let directories: Vec<String> = serde_json::from_str(&row.get::<_, String>(5)?)?;
            groups.push(json!({
                "id":row.get::<_,String>(0)?,
                "name":row.get::<_,String>(1)?,
                "archivedAt":row.get::<_,Option<i64>>(2)?,
                "icon":row.get::<_,String>(3)?,
                "workflows":row.get::<_,usize>(4)?,
                "directories":directories
            }));
        }
        Ok(json!({"revision":self.revision()?,"currentId":current(&tx)?,"groups":groups}))
    }

    pub fn group(&self, id: Option<&str>) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        let id = match id {
            Some(id) => id.to_string(),
            None => selected(&tx)?,
        };
        Ok(json!({"revision":self.revision()?,"group":details(&tx,&id)?}))
    }

    pub fn change_group(
        &mut self,
        request_id: &str,
        revision: u64,
        change: GroupChange,
        preview: bool,
    ) -> Result<Value> {
        let request = json!({"group":change,"revision":revision});
        let scan = match &change {
            GroupChange::Configure { id, roots } => {
                // Skip discovery on retries. The transaction checks the stored
                // request again to cover a concurrent write during discovery.
                let recorded = self.0.query_row(
                    "SELECT EXISTS(SELECT 1 FROM run_requests WHERE id=?)",
                    [request_id],
                    |row| row.get::<_, bool>(0),
                )?;
                if recorded {
                    None
                } else {
                    let config: ProjectConfig =
                        serde_json::from_value(details(&self.0, id)?["config"].take())?;
                    Some(scan_projects_with_rules(roots, &config.scan_rules)?)
                }
            }
            _ => None,
        };
        self.write_request(request_id, request, preview, |tx| {
            apply(tx, request_id, revision, change, scan, preview)
        })
    }
}
