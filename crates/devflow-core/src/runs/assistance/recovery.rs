use super::*;

const MAX_FOLLOWUPS: u64 = 2;

pub(super) fn may_extend(item: &Value) -> bool {
    let payload = &item["payload"];
    payload["followupDepth"].as_u64().unwrap_or(0) < MAX_FOLLOWUPS
}

impl AssistanceRequest {
    pub fn network_blocked(report: &Value) -> bool {
        if report["status"] != "failed"
            || report["networkUsed"] == true
            || report["failureKind"]
                .as_str()
                .is_some_and(|kind| kind != "environment")
        {
            return false;
        }
        let detail = format!(
            "{} {} {}",
            report["summary"], report["evidence"], report["next"]
        )
        .to_lowercase();
        [
            "transport 'https' not allowed",
            "network is unreachable",
            "could not resolve host",
            "network access denied",
            "https 获取已阻止",
            "禁止联网",
            "离线缓存缺失",
            "offline mode",
            "enotfound",
            "网络受限",
            "联网权限",
            "依赖下载受限",
            "network access is disabled",
            "network is disabled",
            "eai_again",
            "network access blocked",
        ]
        .iter()
        .any(|signal| detail.contains(signal))
    }

    // Require the actual argument vector. Never reconstruct commands from a log.
    pub fn from_network_failure(report: &Value) -> Option<Self> {
        if !Self::network_blocked(report) {
            return None;
        }
        let mut request = if let Some(permission) = report.get("permission") {
            serde_json::from_value::<Self>(permission.clone()).ok()?
        } else {
            let mut permission = json!({
                "operation":report["operation"],"reason":report["summary"],
                "command":report["executedCommand"],"workingDirectory":report["workingDirectory"].as_str()?,
                "checkpoint":report["checkpoint"],"networkScope":report["networkScope"]
            });
            for key in ["capabilities", "expectedArtifacts"] {
                if let Some(value) = report.get(key) {
                    permission[key] = value.clone();
                }
            }
            serde_json::from_value(permission).ok()?
        };
        if request.command.iter().any(|arg| {
            let arg = arg.to_lowercase();
            arg.contains("--offline")
                || arg.contains("offline=true")
                || arg.contains("git_allow_protocol=")
        }) {
            return None;
        }
        if request.network_scope.is_none() {
            if request.operation != "dependency_install" {
                return None;
            }
            request.network_scope = Some(NetworkScope::Dependencies);
        }
        Some(request)
    }
}

// A failed offline restore may request a new review, never grant access.
pub(super) fn infer(item: &Value, report: &Value) -> Option<AssistanceRequest> {
    let payload = &item["payload"];
    let original = &payload["permission"];
    if !may_extend(item)
        || report["recoverable"] == false
        || report["requiresUser"] == true
        || payload["networkDenied"] == true
        || original["operation"] != "dependency_install"
        || !original["networkScope"].is_null()
        || report
            .get("executedCommand")
            .is_some_and(|cmd| cmd != &original["command"])
    {
        return None;
    }
    let mut failure = report.clone();
    failure["permission"] = original.clone();
    failure["permission"]["reason"] = report["summary"].clone();
    AssistanceRequest::from_network_failure(&failure)
}

pub(super) fn follow_up(
    tx: &Transaction,
    item: &Value,
    row: &Value,
    answer: &Value,
    request: AssistanceRequest,
) -> Result<Value> {
    let payload = &item["payload"];
    if !may_extend(item) {
        return Err(Error::invalid("追加申请已达上限，请提交当前结果"));
    }
    let old = &payload["permission"];
    let mut request = request;
    if request.working_directory.is_none() {
        request.working_directory = old["workingDirectory"].as_str().map(String::from);
    }
    let permission = resolve(tx, row, request)?;
    if old["workingDirectory"] != json!(permission.working_directory)
        || (payload["policy"]["scope"] == "action" && old["command"] != json!(permission.command))
    {
        return Err(Error::invalid("追加申请须沿用原工作目录和单项操作的命令"));
    }
    if payload["networkDenied"] == true && permission.capabilities.iter().any(|c| c == "network") {
        return Err(Error::invalid(
            "节点禁止联网，请改用离线操作或调整配置后重试",
        ));
    }
    if old["networkScope"] == json!(permission.network_scope)
        && old["operation"] == permission.operation
        && old["command"] == json!(permission.command)
        && old["capabilities"] == json!(permission.capabilities)
    {
        return Err(Error::invalid("追加申请须说明新的受阻操作或权限"));
    }
    let owner: Ownership = serde_json::from_value(payload["owner"].clone())?;
    let id = Uuid::new_v4().to_string();
    let result = json!({"mode":"followup","requestId":id,"summary":permission.reason,"report":answer["report"]});
    // The unique active-ticket index and supervisor marker move together. A
    // crash before delivery leaves the child available to the ordinary outbox.
    close(tx, item, "superseded", answer, &result)?;
    tx.execute(
        "UPDATE session_requests SET payload=json_set(payload,'$.awaitingSupervisor',json('false'))
        WHERE id=?",
        [item["requestId"].as_str()],
    )?;
    open_ticket(tx, &id, row, &owner, permission, Some(item))?;
    let next = requests::record(tx, &id)?;
    let main_scope = if payload["approverSession"].is_object() {
        &payload["decision"]["reviewer"]["hostScope"]
    } else {
        &item["hostScope"]
    };
    if next["payload"]["session"]
        != *payload
            .get("approverSession")
            .unwrap_or(&payload["session"])
        || next["hostScope"] != *main_scope
    {
        return Err(Error::Stale);
    }
    Ok(next)
}
