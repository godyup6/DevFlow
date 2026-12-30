//! Presentation state for the live canvas. Snapshots own their original layout.
use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Error, Project, Result, Store, groups, storage::read_project};

const PREFERENCES: &[&str] = &[
    "current",
    "selection",
    "focused",
    "focusedPlan",
    "expandedPlans",
    "theme",
    "composerAgent",
    "composerAgents",
    "panels",
];
const NODE_FIELDS: &[&str] = &[
    "cardWidth",
    "cardHeight",
    "expandedWidth",
    "expandedHeight",
    "group",
];

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectView {
    preferences: Map<String, Value>,
    layouts: BTreeMap<String, Layout>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    arranged: Option<bool>,
    nodes: BTreeMap<String, Position>,
}

#[derive(Serialize, Deserialize)]
struct Position {
    x: f64,
    y: f64,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn extract(values: &mut Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|&key| values.remove(key).map(|value| (key.into(), value)))
        .collect()
}

impl ProjectView {
    pub(crate) fn empty() -> Self {
        Self {
            preferences: Map::from_iter([
                ("theme".into(), Value::from("自动")),
                ("current".into(), Value::Null),
                ("selection".into(), Value::Null),
                ("focused".into(), Value::from(-1)),
                ("expandedPlans".into(), Value::Array(vec![])),
            ]),
            ..Self::default()
        }
    }

    pub(crate) fn take(project: &mut Project) -> Self {
        let mut view = Self {
            preferences: extract(&mut project.preferences, PREFERENCES),
            ..Self::default()
        };
        for flow in &mut project.flows {
            let graph = &mut flow.draft;
            let mut layout = Layout {
                arranged: graph.extra.remove("arranged").and_then(|v| v.as_bool()),
                nodes: BTreeMap::new(),
            };
            for node in &mut graph.nodes {
                layout.nodes.insert(
                    node.id.clone(),
                    Position {
                        x: std::mem::take(&mut node.x),
                        y: std::mem::take(&mut node.y),
                        extra: extract(&mut node.extra, NODE_FIELDS),
                    },
                );
            }
            view.layouts.insert(graph.id.clone(), layout);
        }
        view.prune();
        view
    }

    // A stale canvas can still reference a node deleted by another client.
    fn prune(&mut self) {
        for layout in self.layouts.values_mut() {
            let mut counts = BTreeMap::new();
            for node in layout.nodes.values() {
                if let Some(group) = node.extra.get("group").and_then(Value::as_str) {
                    *counts.entry(group.to_owned()).or_insert(0) += 1;
                }
            }
            for node in layout.nodes.values_mut() {
                if node
                    .extra
                    .get("group")
                    .and_then(Value::as_str)
                    .is_some_and(|id| counts[id] == 1)
                {
                    node.extra.remove("group");
                }
            }
        }
        let selected = self.preferences.get("selection").and_then(Value::as_str);
        let layout = self
            .preferences
            .get("current")
            .and_then(Value::as_str)
            .and_then(|id| self.layouts.get(id));
        if selected.is_some_and(|id| !layout.is_some_and(|l| l.nodes.contains_key(id))) {
            self.preferences.insert("selection".into(), Value::Null);
            self.preferences.insert("focused".into(), Value::from(-1));
            self.preferences.remove("focusedPlan");
        }
        if let Some(expanded) = self
            .preferences
            .get_mut("expandedPlans")
            .and_then(Value::as_array_mut)
        {
            expanded.retain(|id| {
                id.as_str()
                    .is_some_and(|id| self.layouts.values().any(|l| l.nodes.contains_key(id)))
            });
        }
    }

    fn validate(&self) -> Result<()> {
        if self
            .preferences
            .keys()
            .any(|key| !PREFERENCES.contains(&key.as_str()))
        {
            return Err(Error::invalid("视图包含未知偏好设置"));
        }
        for position in self
            .layouts
            .values()
            .flat_map(|layout| layout.nodes.values())
        {
            if position.extra.iter().any(|(key, value)| {
                !NODE_FIELDS.contains(&key.as_str()) || (key != "group" && !value.is_number())
            }) || position
                .extra
                .get("group")
                .is_some_and(|v| !v.as_str().is_some_and(crate::model::identifier))
            {
                return Err(Error::invalid("节点布局字段无效"));
            }
        }
        Ok(())
    }

    pub(crate) fn apply(mut self, project: &mut Project) -> Result<()> {
        self.validate()?;
        project.preferences.extend(self.preferences);
        for flow in &mut project.flows {
            let graph = &mut flow.draft;
            let Some(mut layout) = self.layouts.remove(&graph.id) else {
                continue;
            };
            if let Some(arranged) = layout.arranged {
                graph.extra.insert("arranged".into(), Value::Bool(arranged));
            }
            for node in &mut graph.nodes {
                let Some(position) = layout.nodes.remove(&node.id) else {
                    continue;
                };
                node.x = position.x;
                node.y = position.y;
                for &key in NODE_FIELDS {
                    node.extra.remove(key);
                }
                node.extra.extend(position.extra);
            }
        }
        Ok(())
    }

    pub(crate) fn load(db: &Connection, id: &str) -> Result<Option<Self>> {
        let body: Option<String> = db
            .query_row(
                "SELECT body FROM project_views WHERE group_id=?",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(body.map(|s| serde_json::from_str(&s)).transpose()?)
    }

    pub(crate) fn write(&self, db: &Connection, id: &str) -> Result<()> {
        self.validate()?;
        db.execute(
            "INSERT INTO project_views(group_id,body) VALUES(?,?)
            ON CONFLICT(group_id) DO UPDATE SET body=excluded.body WHERE body<>excluded.body",
            params![id, serde_json::to_string(self)?],
        )?;
        Ok(())
    }
}

impl Store {
    /// A view can arrive after an Agent edit. Only overlay IDs that still exist,
    /// never replace the draft or advance its revision.
    pub fn save_view(&mut self, group: &str, view: ProjectView) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if groups::selected(&tx)? != group {
            return Err(Error::Conflict {
                actual: crate::storage::revision(&tx)?,
            });
        }
        view.validate()?;
        let mut current = match ProjectView::load(&tx, group)? {
            Some(saved) => saved,
            None => ProjectView::take(&mut read_project(&tx)?.project),
        };
        current.preferences.extend(view.preferences);
        for (id, layout) in view.layouts {
            let Some(saved) = current.layouts.get_mut(&id) else {
                continue;
            };
            saved.arranged = layout.arranged.or(saved.arranged);
            for (node, position) in layout.nodes {
                if let Some(previous) = saved.nodes.get_mut(&node) {
                    *previous = position;
                }
            }
        }
        current.prune();
        current.write(&tx, group)?;
        tx.commit()?;
        Ok(())
    }
}
