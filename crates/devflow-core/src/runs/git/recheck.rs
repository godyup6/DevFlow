//! Freeze all repositories together so one verification lease covers a single integration.
use super::{Integration, repo};
use crate::{
    Error, Result, Store,
    runs::{acceptance, run_by_id},
    storage::check_revision,
};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const MAX_ROUNDS: u8 = 3;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct IntegrationCheck {
    round: u8,
    repositories: Vec<Trial>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Trial {
    repository: PathBuf,
    branch: String,
    pub old: String,
    pub new: String,
    reference: String,
}

impl Trial {
    pub(super) fn verify_ref(&self) -> Result<()> {
        if repo::git(
            &self.repository,
            &["rev-parse", "--verify", &self.reference],
        )? != self.new
        {
            return Err(Error::invalid("试集成提交引用已改变，请重新核对"));
        }
        Ok(())
    }

    pub(super) fn checked_commit(&self, tree: &str) -> Result<String> {
        self.verify_ref()?;
        if repo::git(
            &self.repository,
            &["rev-parse", &format!("{}^{{tree}}", self.new)],
        )? != tree
            || (self.new != self.old
                && repo::git(&self.repository, &["rev-parse", &format!("{}^", self.new)])?
                    != self.old)
        {
            return Err(Error::invalid("试集成提交与复验快照不一致，请重新核对"));
        }
        Ok(self.new.clone())
    }
}

impl IntegrationCheck {
    pub(super) fn from_row(row: &Value) -> Result<Self> {
        if row["instanceId"].is_null() || row["acceptance"]["mode"] != "auto" {
            return Ok(Self::default());
        }
        Ok(Option::<Self>::deserialize(&row["result"]["integrationCheck"])?.unwrap_or_default())
    }

    pub(super) fn find(&self, root: &Path) -> Option<&Trial> {
        self.repositories.iter().find(|t| t.repository == root)
    }

    fn covers(&self, change: &Integration) -> bool {
        if self.round == 0 {
            return change.updates.iter().all(|u| !u.recheck);
        }
        self.repositories.len() == change.updates.len()
            && change.updates.iter().all(|u| {
                self.find(&u.repository)
                    .is_some_and(|t| t.branch == u.branch && t.old == u.old && t.new == u.new)
            })
    }
}

impl Store {
    // Called under the Git and repository locks, after the normal review preflight.
    // No target ref or pending integration journal is written while checks are outstanding.
    pub(super) fn schedule_recheck(
        &mut self,
        change: &Integration,
        submit: &str,
        revision: u64,
    ) -> Result<Option<Value>> {
        let run = change.to_run.as_deref().ok_or(Error::Stale)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_revision(&tx, revision)?;
        let row = run_by_id(&tx, run)?;
        if row["status"] != "review" || row["autoSubmit"] != submit || row["workflowPaused"] == true
        {
            return Err(Error::Stale);
        }
        let prior = IntegrationCheck::from_row(&row)?;
        if prior.covers(change) {
            return Ok(None);
        }
        if prior.round >= MAX_ROUNDS {
            return Err(Error::invalid(format!(
                "集成目标持续变化，已完成 {MAX_ROUNDS} 轮自动复验，请核对最新基线后验收"
            )));
        }
        let mut check = IntegrationCheck {
            round: prior.round + 1,
            repositories: vec![],
        };
        let id = uuid::Uuid::new_v4();
        for (index, update) in change.updates.iter().enumerate() {
            let reference = format!("refs/devflow/runs/{run}/recheck-{id}/{index}");
            repo::git(
                &update.repository,
                &["update-ref", &reference, &update.new, ""],
            )?;
            check.repositories.push(Trial {
                repository: update.repository.clone(),
                branch: update.branch.clone(),
                old: update.old.clone(),
                new: update.new.clone(),
                reference,
            });
        }
        let receipt = acceptance::queue_integration_check(&tx, &row, json!(check))?;
        tx.commit()?;
        Ok(Some(receipt))
    }
}
