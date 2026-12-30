use super::{Checkout, branches, check_references, diff, integrate::Update, path, repo};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Stage {
    pub reference: String,
    pub base: String,
    pub create: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Incoming {
    pub reference: String,
    pub base: String,
    pub tip: String,
}

impl Incoming {
    pub(super) fn apply(&self, checkout: &Checkout, development: &Value) -> Result<Vec<String>> {
        let root = &checkout.repository;
        if repo::stage_head(root, &self.reference)?.as_ref() != Some(&self.tip) {
            return Err(Error::invalid("子工作流集成引用已改变，请重新核对验收记录"));
        }
        let files = diff::files(root, &self.base, &self.tip, &checkout.directories)?;
        check_references(development, &files)?;
        repo::apply_incoming(&checkout.root, &self.base, &self.tip)
    }
}

// The workflow ID identifies exactly one parent plan. The journal, rather
// than a user-editable workflow name, owns each platform/repository ref.
pub(super) fn latest(
    db: &Connection,
    workflow: &str,
    platform: &str,
    root: &Path,
    branch: &str,
) -> Result<Option<Incoming>> {
    let row: Option<(String, String, String, String)> = db.query_row(
        "SELECT u.value->>'$.stage.reference',u.value->>'$.stage.base',u.value->>'$.new',u.value->>'$.branch'
         FROM git_operations g, json_each(g.body,'$.updates') u
         WHERE g.workflow=? AND g.platform=? AND g.phase='applied'
           AND u.value->>'$.repository'=? AND u.value->>'$.stage.reference' IS NOT NULL
           AND u.value->>'$.old'<>u.value->>'$.new' ORDER BY g.seq DESC LIMIT 1",
        params![workflow,platform,root.to_str().ok_or(Error::Stale)?],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
    ).optional()?;
    let Some((reference, base, tip, target)) = row else {
        return Ok(None);
    };
    if target != branch || repo::stage_head(root, &reference)?.as_ref() != Some(&tip) {
        return Err(Error::invalid(
            "临时集成引用或目标分支与验收记录不一致，请检查 git status",
        ));
    }
    Ok(Some(Incoming {
        reference,
        base,
        tip,
    }))
}

impl Update {
    pub(super) fn head(&self) -> Result<String> {
        let Some(stage) = &self.stage else {
            return repo::head(&self.repository, &self.branch);
        };
        match repo::stage_head(&self.repository, &stage.reference)? {
            Some(head) => Ok(head),
            None if stage.create => Ok(self.old.clone()),
            None => Err(Error::invalid("临时集成引用已丢失，请核对 Git 记录")),
        }
    }
}

pub(super) fn destination(
    db: &Connection,
    row: &Value,
    checkout: &Checkout,
) -> Result<(String, Option<Stage>)> {
    let root = &checkout.repository;
    if !checkout.staged {
        let head = repo::head(root, &checkout.branch)?;
        repo::ancestor(root, &checkout.target_head, &head)?;
        return Ok((head, None));
    }
    let workflow = row["workflow"].as_str().ok_or(Error::Stale)?;
    let platform = row["platform"].as_str().ok_or(Error::Stale)?;
    if let Some(tip) = latest(db, workflow, platform, root, &checkout.branch)? {
        return Ok((
            tip.tip,
            Some(Stage {
                reference: tip.reference,
                base: tip.base,
                create: false,
            }),
        ));
    }
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let reference = format!("refs/devflow/integrations/{run}");
    if repo::stage_head(root, &reference)?.is_some() {
        return Err(Error::invalid("临时集成引用已存在，请核对 Git 记录"));
    }
    Ok((
        checkout.base.clone(),
        Some(Stage {
            reference,
            base: checkout.base.clone(),
            create: true,
        }),
    ))
}

// Never silently import edits belonging to a removed or superseded task.
fn validate_tasks(db: &Connection, subflow: &Value, platform: &str) -> Result<()> {
    let tasks = subflow["tasks"].as_array().ok_or(Error::Stale)?;
    let mut query = db.prepare(
        "SELECT node,body->>'$.toRun',body->>'$.toPlan' FROM git_operations
         WHERE workflow=? AND platform=? AND phase='applied'
         AND EXISTS(SELECT 1 FROM json_each(body,'$.updates') u WHERE u.value->>'$.stage.reference' IS NOT NULL)
         ORDER BY seq DESC")?;
    let mut seen = std::collections::HashSet::new();
    let mut rows = query.query(params![subflow["workflow"].as_str(), platform])?;
    while let Some(row) = rows.next()? {
        let node: String = row.get(0)?;
        if !seen.insert(node.clone()) {
            continue;
        }
        let Some(run) = row.get::<_, Option<String>>(1)? else {
            continue;
        };
        let plan: String = row.get(2)?;
        if !tasks.iter().any(|task| {
            task["node"] == node
                && task["platform"] == platform
                && task["run"] == run
                && task["plan"] == plan
        }) {
            return Err(Error::invalid(
                "子工作流的生效方案与临时集成记录不一致，请核对任务或回退变更",
            ));
        }
    }
    Ok(())
}

fn incoming(
    db: &Connection,
    context: &Value,
    platform: &str,
    checkout: &Checkout,
) -> Result<Option<Incoming>> {
    let Some(child) = context["subflow"]["workflow"].as_str() else {
        return Ok(None);
    };
    let Some(mut incoming) = latest(db, child, platform, &checkout.repository, &checkout.branch)?
    else {
        return Ok(None);
    };
    // A parent may already have integrated an earlier version. Replay only
    // the delta so later edits on the parent survive rechecks and rollbacks.
    if let Some(previous) = context["acceptedRun"].as_str() {
        let consumed: Option<String> = db
            .query_row(
                "SELECT a.value->>'$.incoming.tip' FROM runs r,json_each(r.result,'$.git') a
             WHERE r.id=? AND r.status='accepted' AND a.value->>'$.repository'=?
               AND a.value->>'$.incoming.reference'=?",
                params![previous, checkout.repository.to_str(), incoming.reference],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(consumed) = consumed {
            repo::ancestor(&checkout.repository, &consumed, &incoming.tip)?;
            incoming.base = consumed;
        }
    }
    Ok(Some(incoming))
}

// Siblings queued by one start or fan-out share the first resolved commit.
// A retry deliberately freezes a new base, including the latest accepted work.
fn batch_base(
    db: &Connection,
    input: &Value,
    platform: &str,
    root: &Path,
) -> Result<Option<Checkout>> {
    let Some(instance) = input["instanceId"].as_str() else {
        return Ok(None);
    };
    if input["retryOf"].is_string() {
        return Ok(None);
    }
    let raw: Option<String> = db
        .query_row(
            "SELECT b.value FROM runs r,json_each(r.input,'$.gitBases') b
         WHERE r.workflow=? AND r.input->>'$.instanceId'=? AND r.input->>'$.previous' IS ?
           AND r.input->>'$.retryOf' IS NULL AND b.value->>'$.repository'=?
           AND (r.platform=? OR b.value->>'$.staged' IS NULL) LIMIT 1",
            params![
                input["workflow"].as_str(),
                instance,
                input["previous"].as_str(),
                root.to_str(),
                platform
            ],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|data| serde_json::from_str(&data).map_err(Into::into))
        .transpose()
}

fn staged_repositories(db: &Connection, workflow: &str, platform: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(
            "SELECT DISTINCT u.value->>'$.repository' FROM git_operations g,json_each(g.body,'$.updates') u
         WHERE g.workflow=? AND g.platform=? AND g.phase='applied'
           AND u.value->>'$.stage.reference' IS NOT NULL AND u.value->>'$.old'<>u.value->>'$.new'",
        )?;
    Ok(query
        .query_map(params![workflow, platform], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(in crate::runs) fn freeze(
    db: &Connection,
    input: &Value,
    platform: &str,
) -> Result<Option<Value>> {
    let context = &input["context"];
    let ancestors = context["ancestors"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let workflow = input["workflow"].as_str().ok_or(Error::Stale)?;
    let swarm = input["instanceId"].is_string();
    let incoming_repos = match context["subflow"]["workflow"].as_str() {
        Some(child) => staged_repositories(db, child, platform)?,
        None => vec![],
    };
    let importing = !incoming_repos.is_empty();
    if importing {
        validate_tasks(db, &context["subflow"], platform)?;
        let bindings = &context["development"]["bindings"];
        for root in &incoming_repos {
            if !bindings.as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|b| b["role"] != "仅参考" && b["repository"].as_str() == Some(root))
            }) {
                return Err(Error::invalid(format!(
                    "父任务缺少子工作流的集成仓库绑定：{root}"
                )));
            }
        }
    }
    if input["gitManaged"] != true {
        return Ok(None);
    }
    // A mode change must not redirect a previously staged subtree to HEAD.
    let staged = !ancestors.is_empty()
        && (swarm || importing || !staged_repositories(db, workflow, platform)?.is_empty());
    if !swarm && !importing && !staged {
        return Ok(None);
    }
    let mut bases: Vec<Checkout> = vec![];
    for binding in context["development"]["bindings"]
        .as_array()
        .ok_or(Error::Stale)?
    {
        if binding["role"] == "仅参考" || binding["repository"].is_null() {
            continue;
        }
        let root = path(&binding["repository"])?;
        let (branch, base) = branches(binding)?;
        if let Some(prior) = bases.iter().find(|b| b.repository == root) {
            if prior.branch != branch || prior.base_branch != base {
                return Err(Error::invalid("同仓工程需要使用一致的基准分支和目标分支"));
            }
            continue;
        }
        let mut checkout = if let Some(shared) = batch_base(db, input, platform, &root)? {
            if shared.branch != branch || shared.base_branch != base {
                return Err(Error::invalid(
                    "同批同仓任务需要使用一致的基准分支和目标分支",
                ));
            }
            shared
        } else {
            repo::check_root(&root)?;
            let mut checkout = Checkout::new(root.clone(), branch, base)?;
            if staged {
                checkout.staged = true;
                let parents = ancestors
                    .iter()
                    .filter_map(|a| a["parent"]["workflow"].as_str());
                for scope in std::iter::once(workflow).chain(parents) {
                    if let Some(stage) = latest(db, scope, platform, &root, branch)? {
                        checkout.base = stage.tip;
                        break;
                    }
                }
            }
            checkout
        };
        checkout.incoming = incoming(db, context, platform, &checkout)?;
        bases.push(checkout);
    }
    Ok(Some(json!(bases)))
}
