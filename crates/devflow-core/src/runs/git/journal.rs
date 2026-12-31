use super::{Integration, integrate, repo};
use crate::{Error, Result, Store, runs::review, storage::check_revision};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{fs::File, path::Path};

pub(super) fn lock(path: &Path) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    file.try_lock().map_err(|_| Error::Occupied)?;
    Ok(file)
}

fn repository_locks(change: &Integration) -> Result<Vec<File>> {
    change
        .updates
        .iter()
        .map(|step| {
            let common = repo::common(&step.repository)?;
            lock(&common.join("devflow-integration.lock"))
        })
        .collect()
}

fn check_heads(change: &Integration) -> Result<Vec<String>> {
    change
        .updates
        .iter()
        .map(|step| {
            let head = step.head()?;
            if head != step.old && head != step.new {
                return Err(Error::invalid(format!(
                    "{} 的目标分支已改变，请核对预期提交 {} 或 {}",
                    step.repository.display(),
                    step.old,
                    step.new
                )));
            }
            Ok(head)
        })
        .collect()
}

fn preview_diff(entry: &mut Value, update: &integrate::Update) -> Result<()> {
    let patch = repo::bytes(
        &update.repository,
        &[
            "diff",
            "--no-color",
            "--no-textconv",
            "--no-ext-diff",
            "-M",
            &update.old,
            &update.new,
            "--",
        ],
    )?;
    let end = patch.len().min(128 * 1024);
    entry["diff"] = json!(String::from_utf8_lossy(&patch[..end]));
    entry["truncated"] = json!(end != patch.len());
    Ok(())
}

impl Store {
    pub(super) fn git_lock(&self) -> Result<File> {
        let path = self.database_path()?;
        lock(&path.with_added_extension("git.lock"))
    }

    fn finish_git(
        &mut self,
        id: &str,
        request: &Value,
        change: &Integration,
        preview: bool,
    ) -> Result<Value> {
        self.write_request(id, request.clone(), preview, |tx| {
            if !preview {
                let updated = tx.execute(
                    "UPDATE git_operations SET phase='applied',error=NULL,progress=?
                    WHERE request_id=? AND phase='pending'",
                    params![change.updates.len(), id],
                )?;
                if updated != 1 {
                    return Err(Error::Stale);
                }
            }
            let mut response = if let Some(decision) = request.get("review") {
                let decision = serde_json::from_value(decision.clone())?;
                review::review(
                    tx,
                    id,
                    &decision,
                    request["reviewer"].as_str(),
                    preview,
                    Some(change),
                )?
            } else {
                let rollback = serde_json::from_value(request["rollback"].clone())?;
                integrate::rollback(tx, id, &rollback, change, preview)?
            };
            response["git"] = json!(change.updates);
            Ok(response)
        })
    }

    pub(super) fn apply_git(
        &mut self,
        _lock: File,
        id: &str,
        request: Value,
        preview: bool,
        mut change: Integration,
    ) -> Result<Value> {
        let (scoped, cached) = Self::request_receipt(&self.0, id, request.clone(), preview)?;
        if let Some(response) = cached {
            return Ok(response);
        }
        if self.pending()?.is_some() {
            return Err(Error::invalid("上次 Git 操作待恢复，请查看 git status"));
        }
        // Exercise the complete database transition before touching any target.
        let mut outcome = self.finish_git(id, &request, &change, true)?;
        if preview {
            for (index, update) in change.updates.iter().enumerate() {
                preview_diff(&mut outcome["git"][index], update)?;
            }
            return Ok(outcome);
        }
        let _repositories = repository_locks(&change)?;
        if check_heads(&change)?
            .iter()
            .zip(&change.updates)
            .any(|(head, u)| head != &u.old)
        {
            return Err(Error::invalid("目标分支在预检后发生变化，请重新验收"));
        }
        if let Some(submit) = request["autoSubmit"].as_str()
            && let Some(receipt) = self.schedule_recheck(
                &change,
                submit,
                outcome["revision"].as_u64().ok_or(Error::Stale)?,
            )?
        {
            return Ok(receipt);
        }
        if request.get("review").is_some() {
            change.prepare_links(self.database_path()?)?;
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_revision(&tx, outcome["revision"].as_u64().ok_or(Error::Stale)?)?;
        if let Some(run) = request["review"]["run"].as_str() {
            let row = super::super::run_by_id(&tx, run)?;
            if row["status"] != "review"
                || (request["autoSubmit"].is_string()
                    && (row["autoSubmit"] != request["autoSubmit"]
                        || row["workflowPaused"] == true))
            {
                return Err(Error::Stale);
            }
        } else if super::super::occupied(
            &tx,
            &change.workflow,
            &crate::Target {
                node: change.node.clone(),
                plan: change.to_plan.clone(),
                platform: change.platform.clone(),
            },
        )? {
            return Err(Error::Occupied);
        }
        tx.execute(
            "INSERT INTO git_operations(request_id,request,workflow,node,platform,body,phase)
            VALUES(?,?,?,?,?,?,'pending')",
            params![
                id,
                scoped,
                change.workflow,
                change.node,
                change.platform.name(),
                serde_json::to_string(&change)?
            ],
        )?;
        tx.commit()?;
        self.advance_git(id, &request, &change)
    }

    fn advance_git(&mut self, id: &str, request: &Value, change: &Integration) -> Result<Value> {
        let result = (|| {
            check_heads(change)?;
            for (i, update) in change.updates.iter().enumerate() {
                let root = &update.repository;
                let head = update.head()?;
                if head != update.new {
                    if head != update.old
                        || repo::git(root, &["rev-parse", &format!("{}^", update.new)])? != head
                    {
                        return Err(Error::invalid("目标分支已改变，请重新核对 Git 历史"));
                    }
                    if let Some(stage) = &update.stage {
                        let expected = if stage.create { "" } else { &update.old };
                        repo::git(
                            root,
                            &[
                                "update-ref",
                                "--no-deref",
                                &stage.reference,
                                &update.new,
                                expected,
                            ],
                        )?;
                    } else {
                        repo::git(
                            root,
                            &[
                                "merge",
                                "--ff-only",
                                "--no-overwrite-ignore",
                                "--no-autostash",
                                "--no-edit",
                                &update.new,
                            ],
                        )?;
                    }
                }
                if update.head()? != update.new {
                    return Err(Error::Stale);
                }
                self.0.execute(
                    "UPDATE git_operations SET progress=? WHERE phase='pending' AND request_id=?",
                    params![i + 1, id],
                )?;
            }
            if check_heads(change)?
                .iter()
                .zip(&change.updates)
                .any(|(head, u)| head != &u.new)
            {
                return Err(Error::Stale);
            }
            self.finish_git(id, request, change, false)
        })();
        if let Err(error) = &result {
            self.0.execute(
                "UPDATE git_operations SET error=? WHERE phase='pending' AND request_id=?",
                params![error.to_string(), id],
            )?;
            if check_heads(change).is_ok_and(|heads| {
                heads
                    .iter()
                    .zip(&change.updates)
                    .all(|(head, u)| head == &u.old)
            }) {
                self.abort_pending(id)?;
            }
        }
        result
    }

    fn abort_pending(&self, id: &str) -> Result<()> {
        self.0.execute(
            "UPDATE git_operations SET phase='aborted' WHERE phase='pending' AND request_id=?",
            [id],
        )?;
        Ok(())
    }

    fn pending(&self) -> Result<Option<(String, Value, Integration)>> {
        let row: Option<(String, String, String)> = self
            .0
            .query_row(
                "SELECT request_id,request,body FROM git_operations WHERE phase='pending'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        row.map(|(id, request, body)| {
            Ok((
                id,
                serde_json::from_str(&request)?,
                serde_json::from_str(&body)?,
            ))
        })
        .transpose()
    }

    pub fn git_commit(&self, workflow: &str, commit: &str) -> Result<Value> {
        // Only read commits already applied through this project's journal.
        let mut query = self.0.prepare(
            "SELECT body FROM git_operations WHERE workflow=? AND phase='applied'
             AND workflow IN (SELECT id FROM group_workflows_view) ORDER BY seq DESC",
        )?;
        let mut rows = query.query([workflow])?;
        while let Some(row) = rows.next()? {
            let change: Integration = serde_json::from_str(&row.get::<_, String>(0)?)?;
            if let Some(update) = change
                .updates
                .iter()
                .find(|u| u.new == commit && u.old != u.new)
            {
                let mut entry = json!(update);
                entry["message"] = json!(repo::git(
                    &update.repository,
                    &["log", "-1", "--format=%s", commit, "--"]
                )?);
                preview_diff(&mut entry, update)?;
                return Ok(entry);
            }
        }
        Err(Error::Missing("找不到本工作流的提交".into()))
    }

    pub fn git_status(&self) -> Result<Value> {
        let mut query=self.0.prepare("SELECT request_id,phase,progress,error,body FROM git_operations
            WHERE (NOT EXISTS(SELECT 1 FROM group_scope) OR workflow IN (SELECT id FROM group_workflows_view))
            ORDER BY seq DESC LIMIT 20")?;
        let mut rows = query.query([])?;
        let mut output = Vec::new();
        while let Some(r) = rows.next()? {
            let mut entry: Value = serde_json::from_str(&r.get::<_, String>(4)?)?;
            entry["requestId"] = json!(r.get::<_, String>(0)?);
            entry["phase"] = json!(r.get::<_, String>(1)?);
            entry["progress"] = json!(r.get::<_, usize>(2)?);
            entry["error"] = json!(r.get::<_, Option<String>>(3)?);
            if entry["phase"] == "pending" {
                for update in entry["updates"].as_array_mut().ok_or(Error::Stale)? {
                    let step: integrate::Update = serde_json::from_value(update.clone())?;
                    match step.head() {
                        Ok(head) => update["current"] = json!(head),
                        Err(error) => update["issue"] = json!(error.to_string()),
                    }
                }
            }
            output.push(entry);
        }
        Ok(json!(output))
    }

    // Opening a database may complete the SQLite half but never advances a
    // branch. A partial multi-repository change needs an explicit resume.
    pub(crate) fn recover_git(&mut self) -> Result<()> {
        if self.pending()?.is_none() {
            return Ok(());
        }
        let Ok(_lock) = self.git_lock() else {
            return Ok(());
        };
        let Some((id, request, change)) = self.pending()? else {
            return Ok(());
        };
        let result = (|| {
            let _repositories = repository_locks(&change)?;
            let heads = check_heads(&change)?;
            if heads.iter().zip(&change.updates).all(|(h, u)| h == &u.new) {
                self.finish_git(&id, &request, &change, false)?;
            } else if heads.iter().zip(&change.updates).all(|(h, u)| h == &u.old) {
                self.abort_pending(&id)?;
            } else {
                return Err(Error::invalid(
                    "部分仓库已应用，请核对 git status 并使用 git resume --request-id 继续",
                ));
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.0.execute(
                "UPDATE git_operations SET error=? WHERE phase='pending' AND request_id=?",
                params![error.to_string(), id],
            )?;
            if let Some(run) = request["review"]["run"].as_str() {
                self.report_git_interruption(run, &error.to_string())?;
            }
        }
        Ok(())
    }

    pub fn resume_git(&mut self, request_id: &str) -> Result<Value> {
        let _lock = self.git_lock()?;
        let Some((id, request, change)) = self.pending()? else {
            return Err(Error::invalid(
                "当前没有待恢复的 Git 操作，请核对 git status",
            ));
        };
        let allowed:bool=self.0.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM group_scope) OR EXISTS(SELECT 1 FROM group_workflows_view WHERE id=?)",
            [&change.workflow],|r|r.get(0))?;
        if id != request_id || !allowed {
            return Err(Error::Stale);
        }
        let _repositories = repository_locks(&change)?;
        self.advance_git(&id, &request, &change)
    }
}
