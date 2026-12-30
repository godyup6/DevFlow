//! Workflow categories belong to a project. Historical graphs use a numeric
//! type, which is also part of the execution input frozen for existing runs.
use crate::{Error, Graph, ProjectConfig, Result};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

const UNGROUPED: &str = "ungrouped";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkflowCategory {
    pub id: String,
    pub name: String,
    pub rule: String,
}

pub(crate) fn defaults() -> Vec<WorkflowCategory> {
    [
        (
            "business",
            "业务需求",
            "按可独立验收的业务方案和用户交互划分任务，明确每项的交付结果与验收条件。",
        ),
        (
            "technical",
            "技术需求",
            "按架构层、接口和模块依赖划分任务，先明确契约，再安排实现与集成验证。",
        ),
    ]
    .into_iter()
    .map(|(id, name, rule)| WorkflowCategory {
        id: id.into(),
        name: name.into(),
        rule: rule.into(),
    })
    .collect()
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

pub(crate) fn check_rule(rule: &str) -> Result<()> {
    if rule.trim().is_empty() || rule.chars().count() > 4000 {
        return Err(Error::invalid("任务划分规则应为 1 至 4000 个字符"));
    }
    Ok(())
}

pub(crate) fn normalize(categories: &mut [WorkflowCategory]) -> Result<()> {
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for category in categories {
        category.name = category.name.trim().nfc().collect();
        category.rule = category.rule.trim().to_owned();
        if !valid_id(&category.id) || category.id == UNGROUPED || !ids.insert(&category.id) {
            return Err(Error::invalid(
                "组别 ID 应唯一，以小写字母开头，至多 64 位，仅用小写字母、数字、短横线或下划线，ungrouped 为保留值",
            ));
        }
        let name = category.name.to_lowercase();
        if category.name.is_empty()
            || category.name.chars().count() > 72
            || category.name.chars().any(char::is_control)
            || matches!(name.as_str(), "未分组" | "ungrouped")
            || !names.insert(name)
        {
            return Err(Error::invalid(
                "组别名称应唯一，填写 1 至 72 个字符，未分组为保留名称",
            ));
        }
        check_rule(&category.rule)?;
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CategoryChanges {
    #[serde(default)]
    pub upsert: Vec<WorkflowCategory>,
    #[serde(default)]
    pub remove: Vec<String>,
    pub move_to: Option<String>,
}

impl CategoryChanges {
    pub(super) fn apply(self, config: &mut ProjectConfig) -> Result<Option<String>> {
        let categories = &mut config.workflow_categories;
        let mut touched = HashSet::new();
        for id in self.remove {
            if !touched.insert(id.clone()) || !categories.iter().any(|c| c.id == id) {
                return Err(Error::invalid("请检查要删除的组别 ID"));
            }
            categories.retain(|c| c.id != id);
        }
        for category in self.upsert {
            if !touched.insert(category.id.clone()) {
                return Err(Error::invalid("同一组别只能修改一次"));
            }
            if let Some(entry) = categories.iter_mut().find(|c| c.id == category.id) {
                *entry = category;
            } else {
                categories.push(category);
            }
        }
        normalize(categories)?;
        if let Some(id) = &self.move_to {
            config.check_category(id)?;
        }
        Ok(self.move_to)
    }
}

impl ProjectConfig {
    pub fn default_category(&self) -> &str {
        self.workflow_categories
            .first()
            .map_or(UNGROUPED, |c| c.id.as_str())
    }

    pub(crate) fn check_category(&self, id: &str) -> Result<()> {
        if id != UNGROUPED && !self.workflow_categories.iter().any(|c| c.id == id) {
            return Err(Error::invalid(
                "工作流组别不存在，请核对当前项目组的组别 ID",
            ));
        }
        Ok(())
    }

    fn planning_for(&self, id: &str, rule: Option<&String>) -> WorkflowCategory {
        let mut category = self
            .workflow_categories
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .unwrap_or_else(|| WorkflowCategory {
                id: UNGROUPED.into(),
                name: "未分组".into(),
                rule: String::new(),
            });
        if let Some(rule) = rule {
            category.rule.clone_from(rule);
        }
        category
    }
}

impl Graph {
    pub fn category_id(&self) -> &str {
        self.category_id.as_deref().unwrap_or(if self.kind == 1 {
            "technical"
        } else {
            "business"
        })
    }

    pub fn planning(&self, config: &ProjectConfig) -> WorkflowCategory {
        config.planning_for(self.category_id(), self.split_rule.as_ref())
    }
}

// Older drafts only store type. Resolve these identically when reading or moving a draft.
const CATEGORY_ID: &str = "coalesce(body->>'$.categoryId',
    CASE body->>'$.type' WHEN 1 THEN 'technical' ELSE 'business' END)";

pub(crate) fn run_planning(db: &Connection, workflow: &str) -> Result<WorkflowCategory> {
    let (id, rule, config): (String, Option<String>, String) = db.query_row(
        &format!(
            "SELECT {CATEGORY_ID}, body->>'$.splitRule', config
                  FROM workflows w JOIN project_groups g ON w.group_id=g.id WHERE w.id=?"
        ),
        [workflow],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok(serde_json::from_str::<ProjectConfig>(&config)?.planning_for(&id, rule.as_ref()))
}

// Move drafts (including archived workflows and subflows) atomically with
// the catalog update. Frozen releases, snapshots and task inputs keep their IDs.
pub(super) fn move_removed(
    tx: &Transaction,
    group: &str,
    before: &[WorkflowCategory],
    after: &[WorkflowCategory],
    destination: Option<&str>,
) -> Result<Vec<Value>> {
    let mut moved = Vec::new();
    let to = destination.unwrap_or(UNGROUPED);
    for old in before
        .iter()
        .filter(|old| !after.iter().any(|c| c.id == old.id))
    {
        let mut query = tx.prepare_cached(&format!(
            "UPDATE workflows SET body=json_set(body,'$.categoryId',?1)
             WHERE group_id=?2 AND {CATEGORY_ID}=?3
             RETURNING id"
        ))?;
        let rows = query.query_map(params![to, group, old.id], |row| row.get::<_, String>(0))?;
        for id in rows {
            moved.push(json!({"workflow":id?,"from":old.id,"to":to}));
        }
    }
    Ok(moved)
}
