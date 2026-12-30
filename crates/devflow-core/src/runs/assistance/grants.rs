use super::*;

// The original binding and a relative path survive worktree recreation. Arguments
// remain literal, including absolute paths. Never turn a path into a wildcard.
pub(super) fn key(row: &Value, item: &Value) -> Result<Value> {
    let payload = &item["payload"];
    let permission = &payload["permission"];
    let original = &row["input"]["context"]["development"]["bindings"];
    let bindings = if row["input"]["gitManaged"] == true {
        &row["workspace"]["bindings"]
    } else {
        original
    };
    let cwd = Path::new(
        permission["workingDirectory"]
            .as_str()
            .ok_or(Error::Stale)?,
    );
    let (index, relative) = bindings
        .as_array()
        .ok_or(Error::Stale)?
        .iter()
        .enumerate()
        .filter(|(_, b)| matches!(b["role"].as_str(), Some("开发" | "公共")))
        .find_map(|(i, b)| Some((i, cwd.strip_prefix(b["directory"].as_str()?).ok()?)))
        .ok_or(Error::Stale)?;
    let directory =
        Path::new(original[index]["directory"].as_str().ok_or(Error::Stale)?).join(relative);
    Ok(json!({
        "directory":directory,"platform":row["platform"],"phase":row["phase"],
        "operation":permission["operation"],"command":permission["command"],
        "capabilities":permission["capabilities"],"networkScope":permission["networkScope"],
        "expectedArtifacts":permission["expectedArtifacts"],"hostScope":item["hostScope"],
        "networkDenied":payload["networkDenied"],"binding":payload["binding"],
        "session":payload["session"],"policy":payload["policy"]
    }))
}

pub(super) fn eligible(payload: &Value) -> bool {
    let permission = &payload["permission"];
    let network = permission["capabilities"]
        .as_array()
        .is_some_and(|a| a.contains(&json!("network")));
    payload["phase"] != "verify"
        && matches!(
            payload["policy"]["scope"].as_str(),
            Some("stage" | "action")
        )
        && (!network
            || (payload["networkDenied"] != true
                && matches!(
                    permission["networkScope"].as_str(),
                    Some("local" | "dependencies" | "external")
                )))
}

// Only a completed, explicitly remembered user approval can become a grant.
// Keep the originating request as the single source for audit and revocation.
const ACTIVE: &str = "kind='permission' AND status='completed'
    AND result->>'$.mode'='foreground' AND payload->>'$.decision.source'='user'
    AND payload->>'$.grantRevokedAt' IS NULL AND json_type(payload,'$.workflowGrant')='object'";

pub(super) fn matching(db: &Connection, row: &Value, item: &Value) -> Result<Option<Value>> {
    if !eligible(&item["payload"]) {
        return Ok(None);
    }
    let signature = key(row, item)?;
    let sql = format!(
        "SELECT id,payload->>'$.decision.note' FROM session_requests
        WHERE workflow=? AND {ACTIVE} AND payload->'$.workflowGrant'=? ORDER BY rowid DESC LIMIT 1"
    );
    Ok(db
        .query_row(
            &sql,
            params![item["workflow"].as_str(), signature.to_string()],
            |r| {
                let id: String = r.get(0)?;
                let note: String = r.get(1)?;
                Ok(json!({"action":"approve","source":"workflow","grantId":id,"note":note}))
            },
        )
        .optional()?)
}

impl Store {
    pub fn assistance_grants(&self, workflow: &str) -> Result<Vec<Value>> {
        let sql = format!(
            "SELECT id,payload->'$.workflowGrant',payload->>'$.decision.note',ended
            FROM session_requests WHERE {ACTIVE} AND workflow=?
            AND workflow IN (SELECT id FROM group_workflows_view) ORDER BY rowid DESC"
        );
        let mut query = self.0.prepare(&sql)?;
        let rows = query.query_map([workflow], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut grants = Vec::new();
        for row in rows {
            let (id, raw, note, created) = row?;
            let mut grant: Value = serde_json::from_str(&raw)?;
            grant["requestId"] = json!(id);
            grant["note"] = json!(note);
            grant["created"] = json!(created);
            grants.push(grant);
        }
        Ok(grants)
    }

    pub fn revoke_assistance_grant(&mut self, workflow: &str, id: &str) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sql=format!("UPDATE session_requests SET payload=json_set(payload,'$.grantRevokedAt',unixepoch())
            WHERE {ACTIVE} AND workflow=? AND id=? AND workflow IN (SELECT id FROM group_workflows_view)");
        if tx.execute(&sql, params![workflow, id])? != 1 {
            return Err(Error::Stale);
        }
        let pending = tx.prepare("SELECT id FROM session_requests WHERE workflow=? AND kind='permission'
            AND ended IS NULL AND status NOT IN ('assisting','paused') AND payload->>'$.decision.grantId'=?")?
            .query_map(params![workflow,id],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for pending_id in pending {
            let item = requests::record(&tx, &pending_id)?;
            let mut payload = item["payload"].clone();
            payload["decision"] = Value::Null;
            change(&tx, &item, "user", &payload, "工作流授权已撤销，请重新确认")?;
        }
        tx.commit()?;
        Ok(())
    }
}
