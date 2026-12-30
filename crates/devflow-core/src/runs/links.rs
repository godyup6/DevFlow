use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Target, event, with_run_project};
use crate::{
    Error, Result, Store,
    code::CodeLink,
    storage::{check_revision, persist, read_project},
};

fn source_roots(row: &Value, explicit: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut roots = explicit.to_vec();
    if roots.is_empty() {
        for binding in row["input"]["context"]["development"]["bindings"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if matches!(binding["role"].as_str(), Some("开发" | "公共"))
                && let Some(path) = binding["directory"].as_str()
            {
                roots.push(PathBuf::from(path));
            }
        }
    }
    if roots.is_empty() {
        roots.push(std::env::current_dir()?);
    }
    roots
        .into_iter()
        .map(|root| {
            if !root.is_dir() {
                return Err(Error::invalid(format!(
                    "代码根目录不可用「{}」",
                    root.display()
                )));
            }
            Ok(devflow_host::canonicalize(root)?)
        })
        .collect()
}

fn locate(roots: &[PathBuf], reported: &Path) -> std::result::Result<PathBuf, &'static str> {
    let mut matches = HashSet::new();
    for root in roots {
        let candidate = root.join(reported);
        if candidate.symlink_metadata().is_ok_and(|m| m.is_file())
            && let Ok(path) = devflow_host::canonicalize(candidate)
            && path.starts_with(root)
            && path.is_file()
        {
            matches.insert(path);
        }
    }
    if matches.len() > 1 {
        return Err("多个工程匹配，请用 --root 指定目录");
    }
    let path = matches
        .into_iter()
        .next()
        .ok_or("文件已删除、不存在或位于指定根目录之外")?;
    CodeLink::validate(&path).map_err(|_| "文件类型不支持代码关联")?;
    Ok(path)
}

fn marks(file: &Value, content: &str) -> Result<String> {
    let ranges = file["lines"].as_str().unwrap_or_default();
    let count = content.lines().count();
    for range in ranges.split(',').filter(|s| !s.is_empty()) {
        let end = range
            .rsplit('-')
            .next()
            .unwrap_or_default()
            .trim()
            .parse::<usize>();
        if end.is_err() || end.is_ok_and(|line| line == 0 || line > count) {
            return Err(Error::invalid(format!(
                "{} 的标注超出快照行数 {count}",
                file["path"]
            )));
        }
    }
    Ok(ranges.to_owned())
}

impl Store {
    pub fn link_code(
        &mut self,
        request_id: &str,
        run: &str,
        revision: u64,
        roots: &[PathBuf],
        preview: bool,
    ) -> Result<Value> {
        let db = self
            .0
            .path()
            .ok_or_else(|| Error::invalid("代码关联需要本地数据库"))?;
        let root = Path::new(db).with_file_name("CodeLinks");
        let request = json!({"linkCode":run,"revision":revision,"roots":roots});
        let mut staged = Vec::new();
        let result = self.write_request(request_id, request, preview, |tx| {
            check_revision(tx, revision)?;
            with_run_project(tx, run, |row| {
                let roots = source_roots(&row, roots)?;
                let mut batch = LinkBatch {
                    root: &root,
                    roots,
                    staged: &mut staged,
                    preview,
                };
                batch.attach(tx, run, revision, row)
            })
        });
        if result.is_err() {
            for folder in staged {
                let _ = fs::remove_dir_all(folder);
            }
        }
        result
    }
}

struct LinkBatch<'a> {
    root: &'a Path,
    roots: Vec<PathBuf>,
    staged: &'a mut Vec<PathBuf>,
    preview: bool,
}

impl LinkBatch<'_> {
    fn attach(
        &mut self,
        tx: &rusqlite::Transaction,
        run: &str,
        revision: u64,
        row: Value,
    ) -> Result<Value> {
        if row["status"] != "accepted" {
            return Err(Error::invalid("请先验收通过，再关联代码"));
        }
        let target = Target::deserialize(&row)?;
        let mut project = read_project(tx)?.project;
        let flow = project
            .flows
            .iter_mut()
            .find(|flow| flow.draft.id == row["workflow"])
            .ok_or(Error::Stale)?;
        let index = target.platform.index_in(&flow.draft.platforms)?;
        let node = flow
            .draft
            .nodes
            .iter_mut()
            .find(|node| node.id == target.node)
            .ok_or(Error::Stale)?;
        if node
            .extra
            .get("acceptedRuns")
            .is_none_or(|runs| runs[target.platform.name()] != run)
            || !matches!(&node.live[index],Some(crate::PlanRef::Id(plan)) if plan==&target.plan)
        {
            return Err(Error::Stale);
        }
        let plan = node
            .plans
            .iter_mut()
            .find(|plan| plan.id == target.plan)
            .ok_or(Error::Stale)?;
        let links = plan
            .extra
            .entry("codeLinks")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| Error::invalid("方案关联格式错误"))?;
        let mut linked = Vec::new();
        let mut skipped = Vec::new();
        let mut seen = HashSet::new();
        for file in row["result"]["files"].as_array().into_iter().flatten() {
            let path = file["path"].as_str().ok_or(Error::Stale)?;
            let source = match locate(&self.roots, Path::new(path)) {
                Ok(source) => source,
                Err(reason) => {
                    skipped.push(json!({"path":path,"reason":reason}));
                    continue;
                }
            };
            if !seen.insert(source.clone()) {
                return Err(Error::invalid(format!("报告中重复的源文件「{path}」")));
            }
            if row["codeLinks"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["source"] == json!(source)
                        && links.iter().any(|link| link["id"] == item["id"])
                })
            }) {
                skipped.push(json!({"path":path,"reason":"本次运行已关联"}));
                continue;
            }
            let content = match CodeLink::read_source(&source) {
                Ok(text) => text,
                Err(error) => {
                    skipped.push(json!({"path":path,"reason":error.to_string()}));
                    continue;
                }
            };
            let lines = marks(file, &content)?;
            let mut detail = json!({"path":path,"source":source,"platform":index,
            "oldLines":file["oldLines"],"reportRun":run});
            detail["marks"] = json!(lines);
            if !self.preview {
                let link = CodeLink::create_from_text(self.root, source, None, &content)?;
                self.staged.push(link.folder().to_owned());
                let reference = link.reference();
                detail
                    .as_object_mut()
                    .unwrap()
                    .extend(reference.as_object().unwrap().clone());
                links.push(
                    json!({"id":reference["id"],"name":reference["name"],"marks":lines,
                "platform":index,"reportRun":run}),
                );
                event(tx, run, "code_linked", &detail)?;
            }
            linked.push(detail);
        }
        let saved = if !self.preview && !linked.is_empty() {
            persist(tx, project, revision, "link-code", None)?
        } else {
            revision
        };
        Ok(
            json!({"run":run,"revision":saved,"linked":linked,"skipped":skipped,"dryRun":self.preview}),
        )
    }
}
