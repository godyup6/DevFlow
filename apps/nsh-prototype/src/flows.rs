use crate::workspace::{Board, Selection, Version, letter};
use nsh_core::prelude::*;
use std::collections::BTreeSet;
use unicode_normalization::UnicodeNormalization;

pub const BUSINESS: usize = 0;
pub const TECHNICAL: usize = 1;
pub const UNGROUPED: usize = 2;
pub const MODES: [&str; 3] = ["手动", "半自动", "全自动"];
pub const SEEDS: [&str; 3] = ["空白画布", "从一个空白节点开始", "按需求类型生成示例"];
pub const TARGETS: [&str; 4] = ["Android", "iOS", "鸿蒙", "Web"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Develop,
    Reference,
    Skip,
    Absent,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Develop => "开发",
            Self::Reference => "仅参考",
            Self::Skip => "跳过",
            Self::Absent => "未添加",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scope(pub [Role; 4]);

impl Scope {
    pub const MOBILE: Self = Self([Role::Develop, Role::Develop, Role::Develop, Role::Absent]);
    pub const WEB: Self = Self([Role::Absent, Role::Absent, Role::Absent, Role::Develop]);
    pub const ALL: Self = Self([Role::Develop; 4]);

    pub fn role(self, target: &str) -> Role {
        TARGETS
            .iter()
            .position(|&p| p == target)
            .map_or(Role::Develop, |i| self.0[i])
    }

    pub fn for_area(mut self, area: &str) -> Self {
        for (target, role) in TARGETS.into_iter().zip(&mut self.0) {
            if target != area && !(area == "三端" && target != "Web") {
                *role = Role::Absent;
            }
        }
        self
    }

    pub fn default_area(self) -> &'static str {
        if self.0[..3].contains(&Role::Develop) {
            "三端"
        } else {
            "Web"
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Category {
    pub id: usize,
    pub name: String,
    pub rule: String,
}

const DEFAULTS: [(&str, &str); 2] = [
    (
        "业务需求",
        "按可独立验收的业务方案和用户交互划分任务，明确每项的交付结果与验收条件。",
    ),
    (
        "技术需求",
        "按架构层、接口和模块依赖划分任务，先明确契约，再安排实现与集成验证。",
    ),
];

pub fn categories() -> Vec<Category> {
    DEFAULTS
        .into_iter()
        .enumerate()
        .map(|(id, (name, rule))| Category {
            id,
            name: name.into(),
            rule: rule.into(),
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Parent {
    pub workflow: usize,
    pub task: usize,
    pub plan: usize,
    pub plan_id: usize,
}

#[derive(Clone, PartialEq)]
pub struct Flow {
    pub id: usize,
    pub name: String,
    pub category: usize,
    pub rule: String,
    pub mode: usize,
    pub swarm: bool,
    pub worktree: crate::runs::Worktree,
    pub assistance: Option<crate::runs::Policy>,
    pub depth_limit: usize,
    pub parent: Option<Parent>,
    pub archived: bool,
}

impl Flow {
    pub fn new(id: usize, name: String, category: usize) -> Self {
        Self {
            id,
            name,
            category,
            rule: String::new(),
            mode: 1,
            swarm: false,
            worktree: crate::runs::Worktree::Isolated,
            assistance: None,
            depth_limit: 3,
            parent: None,
            archived: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlowAction {
    Settings,
    Rename,
    Archive,
    Delete,
    Restore,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialog {
    Projects { sidebar: bool, archived: bool },
    Project(Option<usize>),
    ArchiveProject(usize),
    Memory,
    Create(usize),
    Child(Parent),
    Category(Option<usize>),
    RemoveCategory(usize),
    Flow(usize, FlowAction),
    Archives,
    History,
    Storage,
    NodeSettings(usize),
    Run(usize),
    Retry(usize),
    Approvals(Option<usize>),
    Failures,
    Search,
}

impl Board {
    pub fn has_active_flow(self) -> bool {
        let id = self.active.get();
        self.flows
            .with(|flows| flows.iter().any(|f| f.id == id && !f.archived))
    }

    pub fn flow(self, id: usize) -> Option<Flow> {
        self.flows
            .with(|flows| flows.iter().find(|f| f.id == id).cloned())
    }

    pub fn flow_name(self) -> String {
        self.flow(self.active.get())
            .map_or_else(String::new, |f| f.name)
    }

    pub fn show_dialog(self, dialog: Dialog) {
        self.cancel();
        self.input.blur();
        self.dialog.set(Some(dialog));
    }

    pub fn category(self, id: usize) -> Category {
        self.categories
            .with(|items| items.iter().find(|c| c.id == id).cloned())
            .unwrap_or_else(|| Category {
                id: UNGROUPED,
                name: "未分组".into(),
                rule: String::new(),
            })
    }

    pub fn new_flow(self) {
        if self.project.get_untracked().is_none() {
            self.show_dialog(Dialog::Project(None));
            return;
        }
        let id = self
            .categories
            .with_untracked(|items| items.first().map_or(UNGROUPED, |c| c.id));
        self.show_dialog(Dialog::Create(id));
    }

    pub fn can_template(self, category: usize, rule: &str) -> bool {
        rule.trim().is_empty()
            && DEFAULTS
                .get(category)
                .is_some_and(|(_, original)| self.category(category).rule == *original)
    }

    pub fn save_category(
        self,
        id: Option<usize>,
        name: &str,
        rule: &str,
    ) -> Result<(), &'static str> {
        let name: String = name.trim().nfc().collect();
        let rule = rule.trim();
        let key = name.to_lowercase();
        if name.is_empty()
            || name.chars().count() > 72
            || name.chars().any(char::is_control)
            || matches!(key.as_str(), "未分组" | "ungrouped")
        {
            return Err("请输入 1 至 72 个字符，未分组为保留名称");
        }
        if self.categories.with_untracked(|items| {
            items
                .iter()
                .any(|c| Some(c.id) != id && c.name.to_lowercase() == key)
        }) {
            return Err("已有同名组别");
        }
        if rule.is_empty() || rule.chars().count() > 4000 {
            return Err("任务划分规则应为 1 至 4000 个字符");
        }
        self.categories.update(|items| {
            if let Some(c) = items.iter_mut().find(|c| Some(c.id) == id) {
                c.name = name;
                c.rule = rule.to_owned();
            } else {
                let id = self.next_category.with(|next| {
                    *next += 1;
                    *next
                });
                items.push(Category {
                    id,
                    name,
                    rule: rule.to_owned(),
                });
            }
        });
        self.dialog.set(None);
        Ok(())
    }

    pub fn remove_category(self, id: usize, destination: usize) {
        if id == UNGROUPED || destination == id || self.category(destination).id != destination {
            return;
        }
        batch(|| {
            self.flows.update(|flows| {
                for flow in flows.iter_mut().filter(|f| f.category == id) {
                    flow.category = destination;
                }
            });
            self.categories
                .update(|groups| groups.retain(|group| group.id != id));
            self.collapsed.update(|set| {
                set.remove(&id);
                set.remove(&destination);
            });
            self.dialog.set(None);
        });
    }

    pub fn name_taken(self, name: &str, except: Option<usize>) -> bool {
        self.flows.with_untracked(|flows| {
            flows.iter().any(|f| {
                !f.archived
                    && f.parent.is_none()
                    && Some(f.id) != except
                    && f.name.nfc().eq(name.trim().nfc())
            })
        })
    }

    pub fn restore_name(self, name: &str) -> String {
        (1..)
            .map(|i| {
                let suffix = if i == 1 {
                    " · 恢复".to_owned()
                } else {
                    format!(" · 恢复 {i}")
                };
                let stem: String = name.chars().take(72 - suffix.chars().count()).collect();
                format!("{}{suffix}", stem.trim_end())
            })
            .find(|candidate| !self.name_taken(candidate, None))
            .unwrap()
    }

    pub fn path(self, mut id: usize) -> Vec<usize> {
        let mut path = vec![id];
        while let Some(parent) = self.flow(id).and_then(|f| f.parent) {
            id = parent.workflow;
            path.push(id);
        }
        path.reverse();
        path
    }

    // New children are always appended after their parent, even after a restore.
    fn subtree(self, id: usize) -> BTreeSet<usize> {
        let mut ids = BTreeSet::from([id]);
        self.flows.with_untracked(|flows| {
            for flow in flows {
                if flow.parent.is_some_and(|p| ids.contains(&p.workflow)) {
                    ids.insert(flow.id);
                }
            }
        });
        ids
    }

    pub fn reveal_flow(self, id: usize) {
        let mut path = self.path(id);
        if let Some(root) = self.flow(path[0]) {
            self.collapsed.update(|groups| {
                groups.remove(&root.category);
            });
        }
        path.pop();
        self.expanded.update(|set| set.extend(path));
    }

    pub fn ancestor(self, id: usize) {
        let path = self.path(self.active.get_untracked());
        let Some(pair) = path.windows(2).find(|p| p[0] == id) else {
            return;
        };
        let Some(parent) = self.flow(pair[1]).and_then(|f| f.parent) else {
            return;
        };
        self.switch(id);
        let graph = self.graph();
        if let Some(task) = graph.find(parent.task) {
            graph.selected.set(Selection::single(parent.task));
            graph.reveal(task, self.bounds.get_untracked(), false);
            self.hint.set(format!("返回方案 {}", letter(parent.plan)));
        }
    }

    pub fn child(self, parent: Parent) -> Option<usize> {
        self.flows.with(|flows| {
            flows
                .iter()
                .find(|f| f.parent == Some(parent))
                .map(|f| f.id)
        })
    }

    pub fn parents(self) -> Vec<Parent> {
        let id = self.active.get_untracked();
        self.flows.with_untracked(|flows| {
            flows
                .iter()
                .filter_map(|f| f.parent)
                .filter(|p| p.workflow == id)
                .collect()
        })
    }

    pub fn child_scope(self, parent: Parent) -> Scope {
        let owner = self.graphs.with(|graphs| graphs[parent.workflow]);
        owner
            .find(parent.task)
            .map_or(Scope([Role::Absent; 4]), |task| {
                owner.scope.get().for_area(task.area)
            })
    }

    pub fn create_child(self, parent: Parent, name: &str) -> Result<(), &'static str> {
        let owner = self.flow(parent.workflow).ok_or("上级工作流不存在")?;
        let path = self.path(owner.id);
        if path.len() > self.flow(path[0]).unwrap().depth_limit {
            return Err("已达到子工作流最大深度，请在顶层工作流设置中调整");
        }
        let task = self.graph().find(parent.task).ok_or("上级任务不存在")?;
        let available = task.details.with_untracked(|d| {
            !d.title.is_empty()
                && (d.plans.is_empty() && parent.plan == 0
                    || d.plans.get(parent.plan).is_some_and(|p| {
                        p.id == parent.plan_id
                            && !p.name.is_empty()
                            && p.version != Version::Retired
                    }))
        });
        if !available || self.child(parent).is_some() {
            return Err("请选择尚未关联子工作流的现行方案或候选方案");
        }
        let flow = Flow {
            name: name.into(),
            parent: Some(parent),
            assistance: None,
            ..owner
        };
        self.save_flow(flow, self.child_scope(parent), Some(0))
    }

    pub fn save_flow(
        self,
        mut flow: Flow,
        scope: Scope,
        seed: Option<usize>,
    ) -> Result<(), &'static str> {
        flow.name = flow.name.trim().to_owned();
        flow.rule = flow.rule.trim().to_owned();
        if flow.name.is_empty() {
            return Err("请输入工作流名称");
        }
        if flow.name.chars().count() > 72 {
            return Err("工作流名称最多 72 个字符");
        }
        if flow.parent.is_none() && self.name_taken(&flow.name, seed.is_none().then_some(flow.id)) {
            return Err("已有同名工作流，请换一个名称");
        }
        if self.category(flow.category).id != flow.category || flow.rule.chars().count() > 4000 {
            return Err("请核对组别，任务划分规则最多 4000 个字符");
        }
        if !scope.0.contains(&Role::Develop) {
            return Err("请至少选择一个开发平台");
        }
        if seed == Some(2) && !self.can_template(flow.category, &flow.rule) {
            return Err("当前规则仅支持空白画布或空白节点");
        }
        if let Some(seed) = seed {
            self.create_graph(flow, scope, seed);
            return Ok(());
        }
        let id = flow.id;
        let original = self.flow(id).ok_or("工作流已删除")?;
        let ids = self.subtree(id);
        if flow.parent.is_none()
            && ids
                .iter()
                .any(|&item| self.path(item).len() > flow.depth_limit + 1)
        {
            return Err("最大深度不能小于已有子工作流的深度");
        }
        let graph = self.graphs.with(|graphs| graphs[id]);
        if graph.scope.get_untracked() != scope
            && self.flows.with_untracked(|flows| {
                flows.iter().any(|f| {
                    f.parent.is_some_and(|p| p.workflow == id)
                        && self
                            .graphs
                            .with(|graphs| graphs[f.id].scope.get_untracked())
                            .0
                            .into_iter()
                            .zip(scope.0)
                            .any(|(child, parent)| child < parent)
                })
            })
        {
            return Err("请先调整子工作流的开发范围");
        }
        flow.archived = false;
        batch(|| {
            self.flows.update(|flows| {
                for item in flows.iter_mut() {
                    if item.id == id {
                        *item = flow.clone();
                    } else if original.archived && ids.contains(&item.id) {
                        item.archived = false;
                    }
                }
            });
            if graph.scope.get_untracked() != scope {
                graph.set_scope(scope);
                self.filter.set("全部平台");
            }
            self.reveal_flow(id);
            self.dialog.set(None);
            if original.archived {
                self.switch(id);
                self.hint.set("已恢复工作流".into());
            }
        });
        Ok(())
    }

    pub fn restore_flow(self, id: usize) {
        let Some(flow) = self.flow(id).filter(|f| f.archived && f.parent.is_none()) else {
            return;
        };
        let scope = self.graphs.with(|graphs| graphs[id].scope.get_untracked());
        if self.save_flow(flow, scope, None).is_err() {
            self.dialog.set(Some(Dialog::Flow(id, FlowAction::Restore)));
        }
    }

    pub fn close_flow(self, id: usize, action: FlowAction) {
        let Some(flow) = self.flow(id).filter(|f| !f.archived) else {
            return;
        };
        if !matches!(action, FlowAction::Archive | FlowAction::Delete)
            || action == FlowAction::Archive && flow.parent.is_some()
        {
            return;
        }
        let ids = self.subtree(id);
        batch(|| {
            self.dialog.set(None);
            let active = ids.contains(&self.active.get_untracked());
            self.flows.update(|flows| {
                if action == FlowAction::Delete {
                    flows.retain(|f| !ids.contains(&f.id));
                } else {
                    for f in flows.iter_mut().filter(|f| ids.contains(&f.id)) {
                        f.archived = true;
                    }
                }
            });
            if active {
                self.editor.set(None);
                let next = flow.parent.map(|p| p.workflow).or_else(|| {
                    self.flows
                        .with_untracked(|flows| flows.iter().find(|f| !f.archived).map(|f| f.id))
                });
                if let Some(next) = next {
                    self.switch(next);
                } else {
                    self.sidebar.set(true);
                }
            }
            if action == FlowAction::Delete {
                self.expanded.update(|set| set.retain(|i| !ids.contains(i)));
                for item in ids {
                    self.discard_graph(item);
                }
            }
        });
    }
}
