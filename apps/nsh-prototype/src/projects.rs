use crate::flows::{Category, Flow, Scope, categories};
use crate::workspace::{Board, Mode};
use nsh_core::prelude::*;
use std::collections::BTreeSet;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, PartialEq)]
struct SavedView {
    flows: Vec<Flow>,
    categories: Vec<Category>,
    collapsed: BTreeSet<usize>,
    expanded: BTreeSet<usize>,
    active: usize,
    filter: &'static str,
}

#[derive(Clone, PartialEq)]
pub struct StorageSettings {
    pub root: String,
    pub retention_days: u16,
    pub auto_clean: bool,
    pub min_free_mib: Option<u32>,
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            root: String::new(),
            retention_days: 7,
            auto_clean: true,
            min_free_mib: None,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Project {
    pub name: String,
    pub directory: String,
    pub archived: bool,
    pub defaults: Scope,
    pub storage: StorageSettings,
    pub notes: Vec<(String, String)>,
    view: Option<SavedView>,
}

impl Project {
    pub fn sample() -> Self {
        Self {
            name: "DevFlow".into(),
            directory: "".into(),
            archived: false,
            defaults: Scope::MOBILE,
            storage: StorageSettings::default(),
            notes: vec![],
            view: None,
        }
    }
}

impl Board {
    pub fn project_name(self) -> String {
        self.project
            .get()
            .and_then(|i| {
                self.projects
                    .with(|items| items.get(i).map(|p| p.name.clone()))
            })
            .unwrap_or_else(|| "选择项目组".into())
    }

    pub fn choose_project(self, target: Option<usize>) {
        let current = self.project.get_untracked();
        if current == target {
            self.dialog.set(None);
            return;
        }
        self.cancel();
        self.editor.set(None);
        self.input.blur();
        batch(|| {
            let mut next = None;
            self.projects.update(|items| {
                if let Some(i) = current {
                    items[i].view = Some(SavedView {
                        flows: self.flows.get_untracked(),
                        categories: self.categories.get_untracked(),
                        collapsed: self.collapsed.get_untracked(),
                        expanded: self.expanded.get_untracked(),
                        active: self.active.get_untracked(),
                        filter: self.filter.get_untracked(),
                    });
                }
                if let Some(i) = target {
                    next = items[i].view.take();
                    items[i].archived = false;
                }
            });
            let state = next.unwrap_or_else(|| SavedView {
                flows: vec![],
                categories: categories(),
                collapsed: BTreeSet::new(),
                expanded: BTreeSet::new(),
                active: 0,
                filter: "全部平台",
            });
            self.project.set(target);
            self.flows.set(state.flows);
            self.categories.set(state.categories);
            self.collapsed.set(state.collapsed);
            self.expanded.set(state.expanded);
            self.active.set(state.active);
            self.rate.set(if state.active == 2 { 50 } else { 2 });
            self.filter.set(state.filter);
            self.mode.set(Mode::Next);
            self.tab.set(0);
            self.dialog.set(None);
        });
    }

    pub fn save_project(
        self,
        id: Option<usize>,
        name: &str,
        directory: &str,
        defaults: Scope,
        storage: StorageSettings,
    ) -> Result<(), &'static str> {
        let name: String = name.trim().nfc().collect();
        let directory = directory.trim();
        if name.is_empty() || name.chars().count() > 72 {
            return Err("项目组名称应为 1 至 72 个字符");
        }
        let exists = self.projects.with_untracked(|items| {
            items.iter().enumerate().any(|(index, p)| {
                id != Some(index)
                    && (p.name == name || !directory.is_empty() && p.directory == directory)
            })
        });
        if exists {
            return Err("名称或工作目录已被其他项目组使用");
        }
        let i = id.unwrap_or_else(|| self.projects.with_untracked(Vec::len));
        self.projects.update(|items| {
            if id.is_none() {
                items.push(Project::sample());
            }
            items[i].name = name;
            items[i].directory = directory.into();
            items[i].defaults = defaults;
            items[i].storage = storage;
        });
        if id.is_none() {
            self.choose_project(Some(i));
        }
        self.dialog.set(None);
        Ok(())
    }

    pub fn archive_project(self, id: usize) {
        self.projects.update(|items| items[id].archived = true);
        if self.project.get_untracked() == Some(id) {
            let next = self
                .projects
                .with_untracked(|items| items.iter().position(|p| !p.archived));
            self.choose_project(next);
        }
        self.dialog.set(None);
    }

    pub fn remember(self, label: String, note: String) {
        if let Some(index) = self.project.get_untracked() {
            self.projects
                .update(|items| items[index].notes.insert(0, (label, note)));
        }
    }
}
