use super::*;

// Device tests can use a loopback bridge without granting local networking
// to other commands or giving the entire worker process network access.
pub(super) fn foreground_allowed(payload: &Value, policy: &AssistancePolicy) -> bool {
    if policy.reviewer != Reviewer::Main
        || policy.scope == Scope::Background
        || payload["requiresVerifier"] == true
    {
        return false;
    }
    let permission = &payload["permission"];
    let Some(caps) = permission["capabilities"].as_array() else {
        return false;
    };
    if !caps.contains(&json!("network")) {
        return true;
    }
    if payload["networkDenied"] == true {
        return false;
    }
    let Ok(purpose) = serde_json::from_value::<NetworkScope>(permission["networkScope"].clone())
    else {
        return false;
    };
    if purpose == NetworkScope::Upload {
        return false;
    }
    if policy.foreground_network.contains(&purpose) {
        return true;
    }
    let operation = permission["operation"].as_str().unwrap_or_default();
    policy.allow_device_tests
        && purpose == NetworkScope::Local
        && (operation == "device_test" || operation.ends_with("_device_test"))
        && caps.contains(&json!("device_access"))
        && caps
            .iter()
            .all(|cap| matches!(cap.as_str(), Some("network" | "device_access")))
}

// A purpose describes why access was requested. The Codex switch grants the
// entire next process network access. Keep older foreground-only grants narrow.
pub(super) fn network_allowed(payload: &Value, policy: &AssistancePolicy, user: bool) -> bool {
    if payload["networkDenied"] == true || payload["permission"]["networkScope"] == "upload" {
        return false;
    }
    if user {
        return payload["canConfirmNetwork"] == true || payload["canNetwork"] == true;
    }
    payload["canNetwork"] == true
        && match payload["permission"]["networkScope"].as_str() {
            Some("local") => policy.background_network.contains(&NetworkScope::Local),
            Some("dependencies") => policy
                .background_network
                .contains(&NetworkScope::Dependencies),
            Some("external") | None => policy.allow_network,
            _ => false,
        }
}

pub(super) fn background_options(
    db: &Connection,
    row: &Value,
    payload: &mut Value,
    permission: &AssistanceRequest,
    policy: &AssistancePolicy,
) -> Result<()> {
    let isolated = row["execution"]["mode"] == "cli"
        && row["execution"]["provider"] == "codex"
        && row["execution"]["sandbox"] == "workspace-write"
        && row["input"]["gitManaged"] == true;
    let capabilities = &permission.capabilities;
    let network = capabilities.iter().any(|cap| cap == "network");
    let host_required = capabilities.iter().any(|cap| {
        !matches!(
            cap.as_str(),
            "network" | "local_build" | "filesystem_write" | "dependency_install" | "cache_write"
        )
    });
    let scoped = matches!(
        permission.network_scope,
        Some(NetworkScope::Local | NetworkScope::Dependencies)
    );
    let confirm = isolated
        && network
        && row["execution"]["taskNetworkAccess"] == false
        && payload["networkDenied"] != true
        && permission.network_scope != Some(NetworkScope::Upload)
        && (!scoped || !host_required)
        && !capabilities.iter().any(|cap| cap == "device_access");
    payload["canConfirmNetwork"] = json!(confirm);
    payload["canNetwork"] = json!(
        confirm
            && (!scoped
                || permission
                    .network_scope
                    .is_some_and(|scope| policy.background_network.contains(&scope)))
    );
    payload["mainCanNetwork"] =
        json!(policy.reviewer == Reviewer::Main && network_allowed(payload, policy, false));
    let cache = isolated
        && !network
        && !host_required
        && (permission.operation == "dependency_install"
            || capabilities.iter().any(|cap| {
                matches!(
                    cap.as_str(),
                    "filesystem_write" | "cache_write" | "dependency_install"
                )
            }));
    // Repeated failure of the same operation should be investigated, not
    // recommended as another identical automatic retry.
    let tried = (cache || confirm) && db.prepare_cached(
        "SELECT 1 FROM session_requests WHERE run=? AND kind='permission' AND status='completed'
         AND payload->>'$.owner.attempt'=? AND payload->>'$.permission.operation'=?
         AND payload->>'$.permission.workingDirectory'=? AND payload->>'$.permission.networkScope' IS ?
         AND payload->>'$.permission.command'=? AND result->>'$.mode'=?"
    )?.exists(params![row["run"].as_str(), row["attempt"].as_str(), permission.operation,
        permission.working_directory, payload["permission"]["networkScope"].as_str(),
        serde_json::to_string(&permission.command)?, if cache {"background"} else {"network"}])?;
    payload["canRetryCache"] = json!(cache && !tried);
    payload["backgroundTried"] = json!(tried);
    Ok(())
}

pub(super) fn heartbeat_in(item: &Value, now: i64) -> Result<i64> {
    let payload = &item["payload"];
    let last = payload["lastHeartbeat"]
        .as_i64()
        .or_else(|| payload["claimedAt"].as_i64())
        .or_else(|| payload["deadline"].as_i64().map(|deadline| deadline - 1800))
        .ok_or(Error::Stale)?;
    Ok((last + 600 - now).max(0))
}

fn next_action(item: &Value, remaining: i64) -> &'static str {
    let payload = &item["payload"];
    if item["endedAt"].is_number() || remaining == 0 {
        return "stop";
    }
    match item["status"].as_str() {
        Some("user" | "paused") => return "wait_user",
        Some("assisting") if payload["foregroundRetries"].is_array() => return "retry_foreground",
        Some("assisting") => return "in_progress",
        Some("approved" | "received") if payload["decision"]["action"] == "approve" => {
            return "assist_claim";
        }
        Some("received") => (),
        _ => return "session_claim",
    }
    if payload["mainCanNetwork"] == true && payload["backgroundTried"] != true {
        return "approve_network";
    }
    if payload["canRetryCache"] == true {
        return "retry_cache";
    }
    let permission = &payload["permission"];
    let network = permission["capabilities"]
        .as_array()
        .is_some_and(|a| a.contains(&json!("network")));
    if network && payload["networkDenied"] == true {
        return "offline_or_reject";
    }
    if payload["mainCanForeground"] != true {
        return "escalate_or_reject";
    }
    "review_foreground"
}

impl Store {
    // Compute guidance on read so older tickets use the same decision rules.
    pub fn explain_assistance(&self, item: &mut Value) -> Result<()> {
        if item["kind"] != "permission" || !item["payload"]["deadline"].is_number() {
            return Ok(());
        }
        let now: i64 = self
            .0
            .query_row("SELECT unixepoch()", [], |row| row.get(0))?;
        let deadline = item["payload"]["deadline"].as_i64().ok_or(Error::Stale)?;
        let remaining = if item["endedAt"].is_null() {
            (deadline - now).max(0)
        } else {
            0
        };
        let heartbeat = if item["status"] == "assisting" && remaining > 0 {
            Some(heartbeat_in(item, now)?.min(remaining))
        } else {
            None
        };
        item["timing"] = json!({"serverNow":now,"remainingSeconds":remaining,
            "heartbeatInSeconds":heartbeat,"heartbeatDue":heartbeat == Some(0)});
        let policy = serde_json::from_value(item["payload"]["policy"].clone())?;
        item["payload"]["mainCanForeground"] = json!(foreground_allowed(&item["payload"], &policy));
        if item["payload"]["recovery"].is_object() {
            item["payload"]["recovery"]["canRetryForeground"] = json!(
                item["status"] == "assisting"
                    && remaining > 0
                    && matches!(policy.scope, Scope::Stage | Scope::Task)
                    && item["payload"]["workflowGrant"].is_null()
                    && item["payload"]["decision"]["grantId"].is_null()
                    && item["payload"]["recovery"]["foregroundRemaining"]
                        .as_u64()
                        .is_some_and(|n| n > 0)
            );
        }
        item["nextAction"] = json!(next_action(item, remaining));
        Ok(())
    }
}
