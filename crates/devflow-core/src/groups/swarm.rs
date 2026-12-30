use super::{Binding, GroupChange, ProjectConfig, Scan, apply, details, scan_projects_with_rules};
use crate::{Error, Result, Store};
use rusqlite::Transaction;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};
use unicode_normalization::UnicodeNormalization;

pub(crate) struct Workspace {
    pub revision: u64,
    pub project: Option<String>,
    pub name: String,
    pub config: ProjectConfig,
    pub scope: BTreeMap<String, Vec<PathBuf>>,
    pub scan: Scan,
}

pub(crate) fn unique_name(base: &str, names: impl Iterator<Item = String>) -> String {
    let used: HashSet<String> = names.map(|s| s.trim().nfc().collect()).collect();
    let base = base.trim();
    let mut name = base.to_string();
    let mut suffix = 2;
    while used.contains(&name.nfc().collect::<String>()) {
        name = format!("{base} ({suffix})");
        suffix += 1;
    }
    name
}

impl Workspace {
    // Directory discovery runs outside the write lock. The revision is checked
    // again before applying the binding changes and creating the workflow.
    pub fn discover(store: &Store, roots: &[PathBuf]) -> Result<Self> {
        let revision = store.revision()?;
        let scoped = store.0.prepare("SELECT id FROM group_scope")?.exists([])?;
        let mut roots = roots
            .iter()
            .map(devflow_host::canonicalize)
            .collect::<std::io::Result<Vec<_>>>()?;
        for path in &mut roots {
            if path
                .extension()
                .is_some_and(|e| e == "xcodeproj" || e == "xcworkspace")
            {
                path.pop();
            }
        }
        let mut unique = HashSet::new();
        roots.retain(|path| unique.insert(path.clone()));
        let mut project = None;
        let mut config = ProjectConfig::default();
        let mut name = String::new();
        let mut names = vec![];
        if !scoped && roots.is_empty() {
            roots.push(devflow_host::canonicalize(&std::env::current_dir()?)?);
        }
        let mut query=store.0.prepare("SELECT id,metadata->>'$.project',config FROM project_groups
            WHERE archived_at IS NULL AND (NOT EXISTS(SELECT 1 FROM group_scope) OR id IN (SELECT id FROM group_scope))")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let label: String = row.get(1)?;
            names.push(label.clone());
            let settings: ProjectConfig = serde_json::from_str(&row.get::<_, String>(2)?)?;
            if scoped
                || settings
                    .bindings
                    .iter()
                    .any(|b| roots.iter().any(|p| b.directory.starts_with(p)))
            {
                if project.is_some() {
                    return Err(Error::invalid(
                        "目录匹配多个项目组，请用 --project 指定目标项目组",
                    ));
                }
                project = Some(row.get(0)?);
                name = label;
                config = settings;
            }
        }
        let configured = roots.is_empty() && !config.bindings.is_empty();
        if configured {
            roots.extend(config.bindings.iter().map(|b| b.directory.clone()));
        } else if roots.is_empty() {
            roots.push(devflow_host::canonicalize(&std::env::current_dir()?)?);
        }
        if project.is_none() {
            let base = roots[0]
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Swarm");
            name = unique_name(base, names.into_iter());
        }
        let scan = if configured {
            Scan::default()
        } else {
            scan_projects_with_rules(&roots, &config.scan_rules)?
        };
        if scan.incomplete {
            return Err(Error::invalid("扫描范围不完整，请缩小 --root 后重试"));
        }
        let mut scope: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for binding in &config.bindings {
            if roots.iter().any(|p| binding.directory.starts_with(p)) {
                scope
                    .entry(binding.platform.clone())
                    .or_default()
                    .push(binding.directory.clone());
            }
        }
        if !configured {
            let mut candidates: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
            for candidate in &scan.candidates {
                let b = &candidate.binding;
                if !roots.iter().any(|p| b.directory.starts_with(p))
                    || scope.get(&b.platform).is_some_and(|paths| {
                        paths
                            .iter()
                            .any(|p| b.directory.starts_with(p) || p.starts_with(&b.directory))
                    })
                {
                    continue;
                }
                candidates
                    .entry(b.platform.clone())
                    .or_default()
                    .push(b.directory.clone());
            }
            for (platform, dirs) in candidates {
                // A workspace manifest takes precedence over its nested packages.
                let top = dirs
                    .iter()
                    .filter(|p| !dirs.iter().any(|other| other != *p && p.starts_with(other)))
                    .cloned()
                    .collect::<Vec<_>>();
                if top.len() > 1 && !top.iter().all(|path| roots.contains(path)) {
                    return Err(Error::invalid(format!(
                        "发现多个 {platform} 工程，请将需要的目录分别传给 --root"
                    )));
                }
                scope.entry(platform).or_default().extend(top);
            }
        }
        for root in roots {
            if !scope.values().flatten().any(|path| path.starts_with(&root)) {
                scope.entry("workspace".into()).or_default().push(root);
            }
        }
        if scope.len() == 1
            && let Some(shared) = scope.remove("shared")
        {
            scope.insert("flutter".into(), shared);
        }
        if project.is_none() {
            config.platforms.clear();
        }
        for (target, dirs) in &scope {
            if target != "shared" && !config.platforms.iter().any(|p| p.name() == target) {
                config.platforms.push(target.parse()?);
                if let Some(roles) = &mut config.roles {
                    roles.push("开发".into());
                }
            }
            for path in dirs {
                if !config
                    .bindings
                    .iter()
                    .any(|b| b.platform == *target && b.directory == *path)
                {
                    config.bindings.push(Binding {
                        platform: target.clone(),
                        directory: path.clone(),
                        ..Default::default()
                    });
                }
            }
        }
        Ok(Self {
            revision,
            project,
            name,
            config,
            scope,
            scan,
        })
    }

    pub fn apply(&self, tx: &Transaction, request_id: &str) -> Result<Value> {
        let change = if let Some(id) = &self.project {
            let old = details(tx, id)?;
            let mut patch =
                json!({"bindings":self.config.bindings,"platforms":self.config.platforms});
            if old["config"]["roles"].is_array() {
                patch["roles"] = json!(self.config.roles);
            }
            GroupChange::Update {
                id: id.clone(),
                name: None,
                config: Some(patch),
            }
        } else {
            GroupChange::Create {
                name: self.name.clone(),
                config: Some(json!(self.config)),
                activate: false,
            }
        };
        let receipt = apply(tx, request_id, self.revision, change, None, false)?;
        if !receipt["staleRuns"].as_array().is_some_and(Vec::is_empty) {
            return Err(Error::invalid(
                "新增绑定会影响正在执行的任务，请缩小目录范围或先完成当前任务",
            ));
        }
        Ok(receipt)
    }
}
