//! A foreground ticket is scoped to one worker lease. It never executes shell text.
use super::{
    AgentSession, Ownership, SessionIdentity, dispatch, event, report, requests, run_by_id,
};
use crate::{Error, Result, Store};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock};
use uuid::Uuid;

mod grants;
mod guidance;
mod recovery;

// Only mask cache roots recorded by this supervisor for the current lease.
// Keep the original command intact and scan all text outside those exact paths.
fn cache_roots(db: &Connection, row: &Value) -> Result<Vec<String>> {
    if row["execution"]["mode"] != "cli" || row["input"]["gitManaged"] != true {
        return Ok(vec![]);
    }
    let path = devflow_host::canonicalize(db.path().ok_or(Error::Stale)?)?;
    let base = path.with_file_name("DependencyCache");
    let mut query = db.prepare(
        "SELECT DISTINCT c.value->>'$.cacheKey', c.value->>'$.cacheDir'
        FROM run_events e, json_each(e.detail,'$.environment') c
        WHERE e.run=? AND e.attempt=? AND e.kind='progress' AND c.type='object'
        AND json_type(c.value,'$.cacheDir')='text' AND json_type(c.value,'$.cacheKey')='text'",
    )?;
    let mut paths = Vec::new();
    let entries = query.query_map(params![row["run"].as_str(), row["attempt"].as_str()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for entry in entries {
        let (key, dir) = entry?;
        if key.len() == 64
            && key.bytes().all(|b| b.is_ascii_hexdigit())
            && base.join(&key) == Path::new(&dir)
            && devflow_host::canonicalize(&dir).is_ok_and(|canonical| canonical == Path::new(&dir))
        {
            paths.push(dir);
        }
    }
    Ok(paths)
}

fn validate_sensitive_fields(value: &Value, roots: &[String]) -> Result<()> {
    for (name, field) in value.as_object().ok_or(Error::Stale)? {
        let mut encoded = field.to_string();
        for root in roots {
            let escaped = serde_json::to_string(root)?;
            encoded = encoded.replace(&escaped[1..escaped.len() - 1], "<DevFlowCache>");
        }
        if sensitive_ticket(&encoded) || sensitive_ticket(name) {
            let label = match name.as_str() {
                "operation" | "reason" | "checkpoint" | "workingDirectory" | "capabilities"
                | "expectedArtifacts" | "command" | "summary" | "evidence" | "files" | "next" => {
                    name.as_str()
                }
                _ => "扩展字段",
            };
            return Err(Error::AssistanceInput(format!(
                "请移除 {label} 中的凭据或敏感参数后重新提交"
            )));
        }
    }
    Ok(())
}

/// Keep permission tickets and worker diagnostics subject to the same filter.
fn sensitive_ticket(text: &str) -> bool {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)(authorization|bearer\s+|(?:api|private|secret|access)[-_ ]?key|password|passwd|",
            r"cookie|token\b|secret|sk-[a-z0-9_-]{8,}|gh[pousr]_[a-z0-9]{8,}|://[^/\s]+@|",
            r"[?&](key|sig|auth)=|[a-z0-9_+=-]{64,})"
        ))
        .unwrap()
    });
    SECRET.is_match(text)
}

// Preserve the stricter raw log filter. Absolute worktree paths on structured
// tickets frequently exceed 64 characters over several path components.
pub fn contains_credentials(text: &str) -> bool {
    static ENCODED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[a-z0-9_+/=-]{64,}").unwrap());
    sensitive_ticket(text) || ENCODED.is_match(text)
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Reviewer {
    #[default]
    Main,
    User,
    Off,
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Background,
    Action,
    #[default]
    Stage,
    Task,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum NetworkScope {
    Local,
    Dependencies,
    External,
    Upload,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AssistancePolicy {
    reviewer: Reviewer,
    scope: Scope,
    auto_resume: bool,
    remember: bool,
    allow_network: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    allow_device_tests: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    background_network: Vec<NetworkScope>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    foreground_network: Vec<NetworkScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    verification_session: Option<Box<AgentSession>>,
}

impl Default for AssistancePolicy {
    fn default() -> Self {
        Self {
            reviewer: Reviewer::Main,
            scope: Scope::Stage,
            auto_resume: true,
            remember: false,
            allow_network: false,
            allow_device_tests: false,
            background_network: Vec::new(),
            foreground_network: Vec::new(),
            verification_session: None,
        }
    }
}

impl AssistancePolicy {
    pub(crate) fn validate(&self) -> Result<()> {
        if self
            .background_network
            .iter()
            .any(|scope| !matches!(scope, NetworkScope::Local | NetworkScope::Dependencies))
        {
            return Err(Error::invalid("附加后台联网用途仅支持本机通信和依赖下载"));
        }
        if self.foreground_network.contains(&NetworkScope::Upload) {
            return Err(Error::invalid("上传发布需要逐次由用户确认"));
        }
        if let Some(session) = &self.verification_session {
            session.resume_command()?;
            if session.source != "desktop" || session.provider == "custom" {
                return Err(Error::invalid("独立验收协助需要受支持的桌面会话"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AssistanceRequest {
    operation: String,
    reason: String,
    checkpoint: String,
    command: Vec<String>,
    #[serde(default)]
    working_directory: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network_scope: Option<NetworkScope>,
    #[serde(default)]
    expected_artifacts: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum AssistanceAction {
    Approve { note: String },
    ApproveWorkflow { note: String },
    ApproveVerification { note: String, session: AgentSession },
    Background { note: String },
    Network { note: String },
    Reject { note: String },
    Escalate { note: String },
    Extend { permission: AssistanceRequest },
    Claim,
    Heartbeat,
    CheckHeartbeat,
    Submit { report: Value },
    Resume,
    Takeover,
}

fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 8192 && !value.contains('\0')
}

pub(super) fn pending(db: &Connection, run: &str) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT 1 FROM session_requests WHERE run=? AND kind='permission' AND ended IS NULL",
        )?
        .exists([run])?)
}

// Resolve a subflow's nearest supervisor. Pin the result when dispatching, then
// compare again before delivering, approving, taking over or returning evidence.
pub(super) fn destination(db: &Connection, workflow: &str) -> Result<Option<Value>> {
    let mut current = workflow.to_owned();
    let mut policy = None;
    for _ in 0..=10 {
        let Some(raw) = db
            .query_row(
                "SELECT body FROM workflows WHERE id=? AND body->>'$.archivedAt' IS NULL
            AND group_id=(SELECT group_id FROM workflows WHERE id=?2) AND group_id IN
            (SELECT id FROM project_groups WHERE archived_at IS NULL)",
                params![current, workflow],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let body: Value = serde_json::from_str(&raw)?;
        if policy.is_none() && body["assistance"].is_object() {
            policy = Some(serde_json::from_value::<AssistancePolicy>(
                body["assistance"].clone(),
            )?);
        }
        if let Some(main) = body.get("mainAgent").filter(|v| v.is_object()) {
            let policy = policy.unwrap_or_default();
            if policy.reviewer == Reviewer::Off
                || main["source"] != "desktop"
                || !matches!(
                    main["provider"].as_str(),
                    Some("codex" | "claude" | "antigravity")
                )
            {
                return Ok(None);
            }
            return Ok(Some(
                json!({"binding":current,"session":main,"policy":policy}),
            ));
        }
        let Some(parent) = body["parent"]["workflow"].as_str() else {
            break;
        };
        current = parent.to_owned();
    }
    Ok(None)
}

fn resolve(
    db: &Connection,
    row: &Value,
    mut request: AssistanceRequest,
) -> Result<AssistanceRequest> {
    if request.network_scope.is_some() && !request.capabilities.iter().any(|c| c == "network") {
        request.capabilities.push("network".into());
    }
    if !text(&request.operation)
        || !text(&request.reason)
        || !text(&request.checkpoint)
        || request.command.is_empty()
        || request.command.len() > 128
        || request
            .command
            .iter()
            .chain(&request.capabilities)
            .chain(&request.expected_artifacts)
            .any(|v| !text(v))
        || serde_json::to_vec(&request)?.len() > 32768
    {
        return Err(Error::AssistanceInput(
            "审批申请需包含操作、受阻原因、检查点和命令参数数组，最多 32 KiB".into(),
        ));
    }
    validate_sensitive_fields(&json!(request), &cache_roots(db, row)?)?;
    super::git::validate_assistance_workspace(row)?;
    let bindings = if row["input"]["gitManaged"] == true {
        &row["workspace"]["bindings"]
    } else {
        &row["input"]["context"]["development"]["bindings"]
    };
    let dirs: Vec<_> = bindings
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| matches!(b["role"].as_str(), Some("开发" | "公共")))
        .filter_map(|b| b["directory"].as_str())
        .collect();
    let dir = request
        .working_directory
        .as_deref()
        .or_else(|| dirs.first().copied())
        .ok_or(Error::Stale)?;
    let path = Path::new(dir);
    if !path.is_absolute()
        || !path.is_dir()
        || devflow_host::canonicalize(path)? != path
        || !dirs.iter().any(|p| path.starts_with(p))
    {
        return Err(Error::AssistanceInput(
            "协助目录必须位于本次租约的开发或公共目录内".into(),
        ));
    }
    request.working_directory = Some(dir.to_owned());
    Ok(request)
}

fn same_session(a: &Value, b: &Value) -> bool {
    a["sessionId"] == b["sessionId"] && a["provider"] == b["provider"]
}

fn destination_for(db: &Connection, row: &Value) -> Result<Value> {
    let workflow = row["workflow"].as_str().ok_or(Error::Stale)?;
    let mut dest = destination(db, workflow)?.ok_or_else(|| {
        Error::invalid("请先在工作流绑定可接收请求的桌面总 Agent，并启用权限审批")
    })?;
    if row["execution"]["mode"] == "cli" && row["execution"]["assistance"] != dest {
        return Err(Error::invalid("总 Agent 或权限策略已变更，请重新发起任务"));
    }
    let main = &dest["session"];
    let verifier = &dest["policy"]["verificationSession"];
    let executor = if row["phase"] == "verify" && verifier.is_object() {
        verifier
    } else {
        main
    };
    let need_verifier = row["phase"] == "verify"
        && row["execution"]["mode"] == "cli"
        && (participated(row, executor) || (verifier.is_object() && same_session(verifier, main)));
    // Assistance counts as participation in development. An independent
    // verifier cannot return to a developer thread for help.
    if row["sessions"].as_array().into_iter().flatten().any(|s| {
        (row["phase"] == "verify" && !need_verifier && same_session(s, executor))
            || (s["generation"] == row["generation"]
                && s["source"] == "cli"
                && same_session(s, main))
    }) {
        return Err(Error::invalid("总会话与当前执行者或独立验收隔离要求冲突"));
    }
    if row["execution"]["mode"] == "session"
        && (same_session(&row["execution"], main) || same_session(&row["execution"], executor))
    {
        return Err(Error::invalid("当前任务已由总会话执行"));
    }
    if need_verifier {
        dest["requiresVerifier"] = json!(true);
    }
    Ok(dest)
}

fn participated(row: &Value, session: &Value) -> bool {
    row["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|s| same_session(s, session))
}

fn route_verification(
    tx: &Transaction,
    item: &Value,
    row: &Value,
    payload: &mut Value,
    session: AgentSession,
) -> Result<()> {
    session.resume_command()?;
    let executor = json!(session);
    if row["phase"] != "verify"
        || session.source != "desktop"
        || participated(row, &executor)
        || same_session(&row["execution"], &executor)
        || same_session(&payload["session"], &executor)
    {
        return Err(Error::invalid(
            "请选择未参与本次开发、与后台执行者不同的独立桌面会话",
        ));
    }
    let transport = requests::transport(&session.provider)?;
    let id = item["requestId"].as_str().ok_or(Error::Stale)?;
    payload["approverSession"] = payload["session"].clone();
    payload["session"] = executor;
    payload["requiresVerifier"] = json!(false);
    tx.execute("UPDATE session_requests SET provider=?1,thread=?2,transport=?3,
        host_scope=coalesce((SELECT host_scope FROM session_registry WHERE group_id=?4 AND provider=?1 AND thread=?2),'local')
        WHERE id=?5 AND ended IS NULL",params![session.provider,session.session_id,transport,item["projectId"].as_str(),id])?;
    Ok(())
}

pub(super) fn check_pending(tx: &Transaction, item: &Value) -> Result<Value> {
    if item["kind"] != "permission" || item["endedAt"].is_number() {
        return Err(Error::Stale);
    }
    validate_lease(tx, item)
}

fn validate_lease(tx: &Transaction, item: &Value) -> Result<Value> {
    let run = item["runId"].as_str().ok_or(Error::Stale)?;
    let payload = &item["payload"];
    let owner: Ownership = serde_json::from_value(payload["owner"].clone())?;
    if !dispatch::owns_run(tx, run, &owner)? {
        return Err(Error::LostLease);
    }
    let row = run_by_id(tx, run)?;
    if row["workflowPaused"] == true
        || row["phase"] != payload["phase"]
        || row["workflow"] != item["workflow"]
    {
        return Err(Error::Stale);
    }
    let dest = destination_for(tx, &row)?;
    let original = payload
        .get("approverSession")
        .unwrap_or(&payload["session"]);
    if &dest["session"] != original
        || (payload["approverSession"].is_object()
            && (row["phase"] != "verify"
                || participated(&row, &payload["session"])
                || (payload["session"] != dest["policy"]["verificationSession"]
                    && (payload["decision"]["source"] != "user"
                        || payload["decision"]["session"] != payload["session"]))))
    {
        return Err(Error::Stale);
    }
    for key in ["binding", "policy"] {
        if dest[key] != payload[key] {
            return Err(Error::Stale);
        }
    }
    if payload["deadline"].as_i64().unwrap_or_default()
        <= tx.query_row("SELECT unixepoch()", [], |r| r.get::<_, i64>(0))?
    {
        return Err(Error::invalid("协助请求已超时，请核对任务状态"));
    }
    Ok(row)
}

fn change(
    tx: &Transaction,
    item: &Value,
    status: &str,
    payload: &Value,
    summary: &str,
) -> Result<()> {
    let id = item["requestId"].as_str().ok_or(Error::Stale)?;
    let run = item["runId"].as_str().ok_or(Error::Stale)?;
    tx.execute(
        "UPDATE session_requests SET status=?1,payload=?2,updated=unixepoch(),
        received_at=CASE WHEN ?1='created' THEN NULL ELSE received_at END,
        turn=CASE WHEN ?1='created' THEN NULL ELSE turn END,
        delivery=CASE WHEN ?1='created' THEN '{}' ELSE delivery END
        WHERE id=?3 AND ended IS NULL",
        params![status, payload.to_string(), id],
    )?;
    event(
        tx,
        run,
        "assistance",
        &json!({"requestId":id,"status":status,"summary":summary,"decision":payload["decision"]}),
    )
}

fn close(
    tx: &Transaction,
    item: &Value,
    status: &str,
    answer: &Value,
    result: &Value,
) -> Result<()> {
    let id = item["requestId"].as_str().ok_or(Error::Stale)?;
    let run = item["runId"].as_str().ok_or(Error::Stale)?;
    requests::finish(tx, id, answer, result, status)?;
    event(
        tx,
        run,
        "assistance_result",
        &json!({"requestId":id,"status":status,"summary":result["summary"],"result":result}),
    )?;
    if status == "completed" && result["mode"] == "foreground" {
        tx.execute("UPDATE runs SET progress=json_remove(progress,'$.recovery') WHERE id=?
            AND progress->>'$.recovery.source'='foreground' AND progress->>'$.recovery.requestId'=?",
            params![run,id])?;
    }
    Ok(())
}

fn open_ticket(
    tx: &Transaction,
    id: &str,
    row: &Value,
    owner: &Ownership,
    permission: AssistanceRequest,
    previous: Option<&Value>,
) -> Result<()> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let mut payload = destination_for(tx, row)?;
    if row["pendingListener"].is_string() {
        return Err(Error::Occupied);
    }
    let policy: AssistancePolicy = serde_json::from_value(payload["policy"].clone())?;
    let deadline: i64 = tx.query_row("SELECT unixepoch()+1800", [], |r| r.get(0))?;
    payload["owner"] = json!(owner);
    if row["execution"]["mode"] == "cli" {
        payload["awaitingSupervisor"] = json!(true);
        payload["backgroundSession"] = row["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find(|s| s["source"] == "cli" && s["generation"] == row["generation"])
            .map(|s| s["sessionId"].clone())
            .unwrap_or(Value::Null);
        payload["cacheRoots"] = json!(cache_roots(tx, row)?);
    }
    payload["phase"] = row["phase"].clone();
    payload["nodeName"] = row["nodeName"].clone();
    payload["platform"] = row["platform"].clone();
    payload["deadline"] = json!(deadline);
    payload["artifactDir"] = row["artifactDir"].clone();
    payload["permission"] = json!(permission);
    if policy.auto_resume
        && super::recovery::enabled(row)
        && permission.network_scope != Some(NetworkScope::Upload)
    {
        let budget = super::recovery::context(tx, row)?;
        payload["recovery"] = json!({"remaining":budget["remaining"],"limit":budget["limit"],
            "foregroundRemaining":budget["foregroundRemaining"],"pendingScenarios":budget["pendingScenarios"]});
    }
    if let Some(parent) = previous {
        payload["previousRequestId"] = parent["requestId"].clone();
        payload["followupDepth"] =
            json!(parent["payload"]["followupDepth"].as_u64().unwrap_or(0) + 1);
        payload["rootCreatedAt"] = parent["payload"]
            .get("rootCreatedAt")
            .unwrap_or(&parent["createdAt"])
            .clone();
        payload["deadline"] =
            json!(deadline.min(payload["rootCreatedAt"].as_i64().ok_or(Error::Stale)? + 14400));
    }
    let workflow = row["workflow"].as_str().ok_or(Error::Stale)?;
    let network = permission.capabilities.iter().any(|c| c == "network");
    payload["canTakeover"] = json!(can_take_over(row, policy.scope) && !network);
    payload["networkDenied"] = json!(row["input"]["context"]["node"]["taskNetwork"] == "deny");
    guidance::background_options(tx, row, &mut payload, &permission, &policy)?;
    payload["canRemember"] = json!(grants::eligible(&payload));
    let mut status = "created";
    if policy.reviewer == Reviewer::User || payload["requiresVerifier"] == true {
        status = "user";
    }
    if previous.is_none() && payload["canRemember"] == true && policy.remember {
        let prior:Option<String>=tx.query_row("SELECT payload FROM session_requests WHERE run=? AND kind='permission'
                AND status='completed' AND payload->>'$.owner.attempt'=? AND result->>'$.mode'='foreground'
                ORDER BY rowid DESC LIMIT 1", params![run,owner.attempt],|r|r.get(0)).optional()?;
        if let Some(raw) = prior {
            let old: Value = serde_json::from_str(&raw)?;
            if ["policy", "session", "binding", "phase"]
                .iter()
                .all(|k| old[*k] == payload[*k])
                && [
                    "operation",
                    "networkScope",
                    "workingDirectory",
                    "command",
                    "capabilities",
                    "expectedArtifacts",
                ]
                .iter()
                .all(|k| old["permission"][*k] == payload["permission"][*k])
                && old["decision"]["grantId"].is_null()
                && old["workflowGrant"].is_null()
            {
                payload["decision"] = old["decision"].clone();
                status = "created";
            }
        }
    }
    requests::insert(tx, id, workflow, "permission", &payload, Some(row))?;
    let item = requests::record(tx, id)?;
    if payload["decision"].is_object()
        && payload["decision"]["reviewer"]["hostScope"] != item["hostScope"]
    {
        payload["decision"] = Value::Null;
        status = if policy.reviewer == Reviewer::User {
            "user"
        } else {
            "created"
        };
    }
    if payload["decision"].is_null()
        && let Some(decision) = grants::matching(tx, row, &item)?
    {
        payload["decision"] = decision;
        status = "created";
    }
    change(
        tx,
        &item,
        status,
        &payload,
        &format!("申请协助 · {}", permission.operation),
    )?;
    event(
        tx,
        run,
        "checkpoint",
        &json!({"requestId":id,"summary":permission.checkpoint,"permission":permission}),
    )?;
    Ok(())
}

impl Store {
    pub fn request_assistance(
        &mut self,
        id: &str,
        run: &str,
        owner: &Ownership,
        request: AssistanceRequest,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !dispatch::owns_run(&tx, run, owner)? {
            return Err(Error::LostLease);
        }
        let row = run_by_id(&tx, run)?;
        if !tx
            .prepare_cached("SELECT 1 FROM group_workflows_view WHERE id=?")?
            .exists([row["workflow"].as_str()])?
        {
            return Err(Error::Stale);
        }
        let permission = resolve(&tx, &row, request)?;
        if tx
            .prepare_cached("SELECT 1 FROM session_requests WHERE id=?")?
            .exists([id])?
        {
            let existing = requests::record(&tx, id)?;
            if existing["kind"] != "permission"
                || existing["runId"] != run
                || existing["payload"]["owner"] != json!(owner)
                || existing["payload"]["permission"] != json!(permission)
            {
                return Err(Error::RequestMismatch);
            }
            return Ok(existing);
        }
        if pending(&tx, run)? || row["workflowPaused"] == true {
            return Err(Error::Occupied);
        }
        if super::recovery::enabled(&row) && tx.prepare_cached(
            "SELECT 1 FROM session_requests WHERE run=? AND kind='permission' AND status='failed'
             AND payload->>'$.owner.attempt'=? AND result->>'$.resumeDevelopment'=1
             AND payload->>'$.permission.command'=? AND payload->>'$.permission.workingDirectory'=?
             AND payload->>'$.permission.checkpoint'=?"
        )?.exists(params![run,owner.attempt,serde_json::to_string(&permission.command)?,
            permission.working_directory,permission.checkpoint])? {
            return Err(Error::AssistanceInput("该操作已失败，请先诊断并提供有变化的命令或检查点".into()));
        }
        if row["execution"]["mode"] == "cli" {
            let supervisor = tx.prepare_cached(
                "SELECT 1 FROM runner_workers WHERE attempt=? AND supervisor_pid=? AND acquired=1"
            )?.exists(params![owner.attempt,std::process::id()])?;
            if !supervisor {
                return Err(Error::invalid("CLI 任务须由执行器在后台进程退出后申请协助"));
            }
        }
        open_ticket(&tx, id, &row, owner, permission, None)?;
        tx.commit()?;
        self.assistance_detail(id)
    }

    pub fn assistance_detail(&self, id: &str) -> Result<Value> {
        let item = requests::record(&self.0, id)?;
        if item["kind"] != "permission" {
            return Err(Error::Stale);
        }
        Ok(item)
    }

    pub fn assistance_list(&self) -> Result<Vec<Value>> {
        self.session_inbox(None)?
            .into_iter()
            .filter(|s| s["kind"] == "permission")
            .map(|s| self.assistance_detail(s["requestId"].as_str().ok_or(Error::Stale)?))
            .collect()
    }

    // A permanent recovery failure must end both the open ticket and the
    // current lease. A completed receipt remains available for manual recovery.
    pub fn fail_assistance_recovery(
        &mut self,
        id: &str,
        owner: &Ownership,
        reason: &str,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let item = requests::record(&tx, id)?;
        if item["kind"] != "permission"
            || item["payload"]["owner"] != json!(owner)
            || item["payload"]["awaitingSupervisor"] != true
            || !tx
                .prepare_cached(
                    "SELECT 1 FROM runner_workers WHERE run=? AND attempt=? AND supervisor_pid=?",
                )?
                .exists(params![
                    item["runId"].as_str(),
                    owner.attempt,
                    std::process::id()
                ])?
        {
            return Err(Error::LostLease);
        }
        let report = json!({"status":"failed","reportVersion":super::REPORT_VERSION,
            "failureKind":"environment","summary":format!("恢复协助时环境检查失败 · {reason}"),
            "next":"请核对原工作区、依赖缓存和前台回执后重试"});
        if item["endedAt"].is_null() {
            close(&tx, &item, "failed", &json!({"source":"runner"}), &report)?;
        }
        let result = super::task(&tx, owner, super::Action::Submit(report))?;
        tx.commit()?;
        Ok(result)
    }

    pub fn validate_assistance_resume(&self, id: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        let item = requests::record(&tx, id)?;
        if item["kind"] != "permission" || !resumable(&item) {
            return Err(Error::Stale);
        }
        let row = validate_lease(&tx, &item)?;
        resolve(
            &tx,
            &row,
            serde_json::from_value(item["payload"]["permission"].clone())?,
        )?;
        Ok(())
    }

    // A detached worker may only reattach to a durable wait. The supervisor
    // consumes this marker before starting another CLI, including after a crash.
    pub fn assistance_wait(&self, run: &str, owner: &Ownership) -> Result<Option<Value>> {
        let id:Option<String>=self.0.query_row("SELECT id FROM session_requests
            WHERE run=? AND kind='permission' AND payload->>'$.owner.attempt'=? AND payload->>'$.owner.generation'=?
            AND payload->>'$.awaitingSupervisor'=1 ORDER BY rowid DESC LIMIT 1",
            params![run,owner.attempt,owner.generation],|r|r.get(0)).optional()?;
        id.map(|id| self.assistance_detail(&id)).transpose()
    }

    pub fn prior_assistance(&self, run: &str, owner: &Ownership) -> Result<Vec<Value>> {
        let mut query=self.0.prepare("SELECT json_object('requestId',id,'permission',payload->'$.permission','result',json(result))
            FROM session_requests WHERE run=? AND kind='permission' AND (status='completed' OR
                (status='failed' AND result->>'$.resumeDevelopment'=1))
            AND payload->>'$.owner.attempt'=? AND payload->>'$.awaitingSupervisor'=0 ORDER BY rowid")?;
        query
            .query_map(params![run, owner.attempt], |r| r.get::<_, String>(0))?
            .map(|raw| Ok(serde_json::from_str(&raw?)?))
            .collect()
    }

    pub fn consume_assistance(&mut self, id: &str, owner: &Ownership) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let item = requests::record(&tx, id)?;
        if item["kind"] != "permission"
            || !resumable(&item)
            || item["payload"]["owner"] != json!(owner)
        {
            return Err(Error::Stale);
        }
        let row = validate_lease(&tx, &item)?;
        resolve(
            &tx,
            &row,
            serde_json::from_value(item["payload"]["permission"].clone())?,
        )?;
        if tx.execute("UPDATE session_requests SET payload=json_set(payload,'$.awaitingSupervisor',json('false'))
            WHERE id=? AND payload->>'$.awaitingSupervisor'=1 AND EXISTS(
                SELECT 1 FROM runner_workers WHERE attempt=? AND supervisor_pid=? AND acquired=1)",
            params![id,owner.attempt,std::process::id()])?!=1 {return Err(Error::LostLease)}
        event(
            &tx,
            row["run"].as_str().ok_or(Error::Stale)?,
            "assistance_resumed",
            &json!({"requestId":id,"summary":if item["status"]=="failed" {
                "协助失败证据已交回原开发任务"
            } else { "已核对检查点，恢复原任务" }}),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn expire_assistance(&mut self) -> Result<()> {
        self.0.execute("UPDATE session_requests SET ended=unixepoch(),updated=unixepoch(),status='expired',
            result=json_object('summary','协助请求超时或租约已失效') WHERE kind='permission' AND ended IS NULL
            AND (payload->>'$.deadline'<=unixepoch() OR NOT EXISTS (
            SELECT 1 FROM runs WHERE runs.id=session_requests.run AND runs.status='claimed' AND
            runs.attempt=session_requests.payload->>'$.owner.attempt' AND runs.lease_until>unixepoch()
            AND runs.generation=session_requests.payload->>'$.owner.generation'
            AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=runs.id)))",[])?;
        Ok(())
    }
}

fn resumable(item: &Value) -> bool {
    item["status"] == "completed"
        || (item["status"] == "failed" && item["result"]["resumeDevelopment"] == true)
}

fn can_take_over(row: &Value, scope: Scope) -> bool {
    scope == Scope::Task
        && row["phase"] == "develop"
        && row["execution"]["mode"] == "cli"
        && row["delegation"].is_null()
        && row["pendingListener"].is_null()
}

fn take_over(tx: &Transaction, item: &Value, row: &Value, answer: &Value) -> Result<Value> {
    let run = item["runId"].as_str().ok_or(Error::Stale)?;
    let mut main: AgentSession = serde_json::from_value(item["payload"]["session"].clone())?;
    if tx
        .prepare_cached(
            "SELECT 1 FROM session_requests WHERE ended IS NULL AND kind IN ('develop','verify')
        AND provider=? AND thread=? AND (host_scope='local' OR ?3='local' OR host_scope=?3)",
        )?
        .exists(params![
            main.provider,
            main.session_id,
            item["hostScope"].as_str()
        ])?
    {
        return Err(Error::SessionBusy);
    }
    let attempt = Uuid::new_v4().to_string();
    let id = Uuid::new_v4().to_string();
    let generation = row["generation"].as_u64().ok_or(Error::Stale)? + 1;
    let session_id = &main.session_id;
    let agent = super::agent_key(&main.provider);
    let route = json!({"mode":"session","provider":main.provider,"agent":agent,"sessionId":session_id,
        "requestId":id,"cwd":main.cwd,"reason":"总 Agent 接管任务","request":{
        "mode":"session","provider":main.provider,"sessionPolicy":"fixed","sessionId":session_id}});
    let result = json!({"run":run,"attempt":attempt,"generation":generation,"requestId":id,
        "mode":"takeover","summary":"总 Agent 已接管剩余任务","checkpoint":item["payload"]["permission"]["checkpoint"]});
    close(tx, item, "completed", answer, &result)?;
    tx.execute("UPDATE runs SET attempt=?,generation=?,agent=?,lease_until=unixepoch()+?,progress=NULL WHERE id=?",
        params![attempt,generation,agent,super::LEASE_SECONDS,run])?;
    event(tx, run, "dispatch", &route)?;
    event(
        tx,
        run,
        "claimed",
        &json!({"provider":main.provider,"source":"foreground"}),
    )?;
    if row["input"]["gitManaged"] == true {
        let mut workspace = row["workspace"].clone();
        if workspace["attempt"] != row["attempt"] {
            return Err(Error::Stale);
        }
        workspace["attempt"] = json!(attempt);
        event(tx, run, "workspace", &workspace)?;
    }
    main.summary = Some("前台接管".into());
    main.record(tx, run)?;
    requests::enqueue_task(tx, row, &route)?;
    if tx.execute("UPDATE session_requests SET status='running',received_at=unixepoch() WHERE id=? AND host_scope=?",
        params![id,item["hostScope"].as_str()])?!=1 {return Err(Error::Stale)}
    let mut result = result;
    result["leaseUntil"] = json!(tx.query_row(
        "SELECT lease_until FROM runs WHERE id=?",
        [run],
        |row| row.get::<_, i64>(0)
    )?);
    Ok(result)
}

impl Store {
    pub fn decide_assistance(
        &mut self,
        id: &str,
        actor: Option<&SessionIdentity>,
        action: AssistanceAction,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipt = Self::apply_assistance(&tx, id, actor, action)?;
        tx.commit()?;
        if receipt["mode"] == "takeover" && receipt["replayed"] != true {
            return self.workspace_receipt(receipt);
        }
        Ok(receipt)
    }

    // Only the desktop can submit a set of explicit user decisions. Validate
    // every ticket inside one write transaction before any wake is attempted.
    pub fn decide_assistance_batch(
        &mut self,
        workflow: &str,
        ids: &[String],
        action: AssistanceAction,
    ) -> Result<Vec<Value>> {
        use AssistanceAction::*;
        if ids.len() < 2
            || !matches!(
                action,
                Approve { .. } | Network { .. } | Background { .. } | Reject { .. } | Resume
            )
        {
            return Err(Error::Stale);
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expected = if matches!(action, Resume) {
            "paused"
        } else {
            "user"
        };
        let mut receipts = Vec::with_capacity(ids.len());
        for id in ids {
            let item = requests::record(&tx, id)?;
            let payload = &item["payload"];
            if item["workflow"] != workflow
                || item["status"] != expected
                || payload["permission"]["networkScope"] == "upload"
                || payload["requiresVerifier"] == true
                || payload["canTakeover"] == true
                || payload["phase"] == "verify"
            {
                return Err(Error::Stale);
            }
            receipts.push(Self::apply_assistance(&tx, id, None, action.clone())?);
        }
        tx.commit()?;
        Ok(receipts)
    }

    fn apply_assistance(
        tx: &Transaction,
        id: &str,
        actor: Option<&SessionIdentity>,
        action: AssistanceAction,
    ) -> Result<Value> {
        let item = requests::record(tx, id)?;
        if item["kind"] != "permission" {
            return Err(Error::Stale);
        }
        let status = item["status"].as_str().ok_or(Error::Stale)?;
        let user = actor.is_none();
        if let Some(actor) = actor {
            actor.verify(&item)?;
        }
        let mut answer = json!(action);
        answer["source"] = json!(if user {
            "user"
        } else if item["payload"]["approverSession"].is_object() {
            "verifier"
        } else {
            "main"
        });
        if item["endedAt"].is_number() {
            let previous: Option<String> = tx.query_row(
                "SELECT answer FROM session_requests WHERE id=?",
                [id],
                |r| r.get(0),
            )?;
            let submitted_before_resume = !user
                && matches!(action, AssistanceAction::Submit { .. })
                && item["result"]["report"] == answer["report"]
                && item["result"]["mode"] == "foreground";
            if status == "superseded" && previous.as_deref() == Some(&answer.to_string()) {
                let next = item["result"]["requestId"].as_str().ok_or(Error::Stale)?;
                return Ok(json!({"requestId":next,"previousRequestId":id,"replayed":true}));
            }
            if (previous.as_deref() == Some(&answer.to_string()) || submitted_before_resume)
                && matches!(status, "completed" | "failed" | "rejected")
            {
                let mut receipt = if item["result"]["mode"] == "takeover" {
                    item["result"].clone()
                } else {
                    item
                };
                receipt["replayed"] = json!(true);
                return Ok(receipt);
            }
            return Err(Error::Stale);
        }
        let row = check_pending(tx, &item)?;
        let mut payload = item["payload"].clone();
        let policy: AssistancePolicy = serde_json::from_value(payload["policy"].clone())?;
        // Recheck on claim too, including approvals remembered by an older runner.
        if matches!(
            action,
            AssistanceAction::Approve { .. }
                | AssistanceAction::ApproveWorkflow { .. }
                | AssistanceAction::ApproveVerification { .. }
                | AssistanceAction::Claim
                | AssistanceAction::Takeover
        ) && row["input"]["context"]["node"]["taskNetwork"] == "deny"
            && payload["permission"]["capabilities"]
                .as_array()
                .is_some_and(|caps| caps.contains(&json!("network")))
        {
            return Err(Error::invalid(
                "节点禁止联网，请改用离线操作或调整配置后重试",
            ));
        }
        let approved = payload["decision"]["action"] == "approve";
        let remember_workflow = matches!(action, AssistanceAction::ApproveWorkflow { .. });
        if remember_workflow && (!user || !grants::eligible(&payload)) {
            return Err(Error::invalid("此操作不支持工作流授权，请逐次确认"));
        }
        let repeated_approval = approved
            && remember_workflow == payload["workflowGrant"].is_object()
            && answer["source"] == payload["decision"]["source"]
            && answer["note"] == payload["decision"]["note"]
            && answer["session"] == payload["decision"]["session"]
            && matches!(
                action,
                AssistanceAction::Approve { .. }
                    | AssistanceAction::ApproveWorkflow { .. }
                    | AssistanceAction::ApproveVerification { .. }
            );
        if payload["decision"] == answer || repeated_approval {
            let mut receipt = item;
            receipt["replayed"] = json!(true);
            return Ok(receipt);
        }
        let ready = if user {
            matches!(
                status,
                "user"
                    | "created"
                    | "sending"
                    | "queued"
                    | "waiting"
                    | "received"
                    | "failed"
                    | "reconcile"
            )
        } else {
            status == "received" && policy.reviewer == Reviewer::Main && !approved
        };
        if let Some(note) = answer.get("note")
            && !note
                .as_str()
                .is_some_and(|value| text(value) && !sensitive_ticket(value))
        {
            return Err(Error::invalid("请提供简短审批依据"));
        }
        if !user && matches!(action, AssistanceAction::Claim) && status == "assisting" {
            let mut receipt = item;
            receipt["replayed"] = json!(true);
            return Ok(receipt);
        }
        if !user && matches!(action, AssistanceAction::Submit { .. }) && status == "paused" {
            if answer["report"] != item["result"]["report"] {
                return Err(Error::RequestMismatch);
            }
            let mut receipt = item;
            receipt["replayed"] = json!(true);
            return Ok(receipt);
        }
        let mut takeover = None;
        match action {
            AssistanceAction::Extend { permission } if !user && status == "assisting" => {
                let next = recovery::follow_up(tx, &item, &row, &answer, permission)?;
                return Ok(next);
            }
            AssistanceAction::Reject { note }
                if ready || status == "approved" || !user && status == "received" =>
            {
                close(
                    tx,
                    &item,
                    "rejected",
                    &answer,
                    &json!({"summary":note,"mode":"rejected"}),
                )?;
            }
            AssistanceAction::Escalate { note } if !user && ready => {
                payload["decision"] = answer;
                change(tx, &item, "user", &payload, &note)?;
            }
            AssistanceAction::Background { note } if ready && !approved => {
                let mut result = json!({"summary":note,"mode":"background","decision":answer});
                if payload["canRetryCache"] == true {
                    result["buildCache"] = json!(true);
                }
                close(tx, &item, "completed", &answer, &result)?;
            }
            AssistanceAction::Network { note }
                if ready && !approved && guidance::network_allowed(&payload, &policy, user) =>
            {
                close(
                    tx,
                    &item,
                    "completed",
                    &answer,
                    &json!({"summary":note,"mode":"network","decision":answer,
                        "networkScope":payload["permission"]["networkScope"],"access":"full_process"}),
                )?;
            }
            AssistanceAction::Approve { ref note }
            | AssistanceAction::ApproveWorkflow { ref note }
            | AssistanceAction::ApproveVerification { ref note, .. }
                if ready && !approved && policy.scope != Scope::Background =>
            {
                if !user && !guidance::foreground_allowed(&payload, &policy) {
                    return Err(Error::invalid("此联网用途需用户确认，请转交用户审批"));
                }
                if remember_workflow {
                    payload["workflowGrant"] = grants::key(&row, &item)?;
                    answer["rememberWorkflow"] = json!(true);
                }
                let verifier = match &action {
                    AssistanceAction::ApproveVerification { session, .. }
                        if user && payload["requiresVerifier"] == true =>
                    {
                        Some(session.clone())
                    }
                    AssistanceAction::ApproveVerification { .. } => return Err(Error::Stale),
                    _ if payload["requiresVerifier"] == true => {
                        return Err(Error::invalid("请先选择独立验收会话"));
                    }
                    _ if row["phase"] == "verify" => policy.verification_session.map(|s| *s),
                    _ => None,
                };
                answer["action"] = json!("approve");
                answer["reviewer"] = json!({"provider":item["provider"],"threadId":item["threadId"],"hostScope":item["hostScope"]});
                payload["decision"] = answer;
                let delegated = verifier.is_some();
                if let Some(session) = verifier {
                    route_verification(tx, &item, &row, &mut payload, session)?;
                }
                if user || delegated {
                    change(tx, &item, "created", &payload, note)?;
                } else {
                    change(tx, &item, "approved", &payload, note)?;
                }
            }
            AssistanceAction::Heartbeat | AssistanceAction::CheckHeartbeat
                if !user && status == "assisting" =>
            {
                let now: i64 = tx.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                if matches!(action, AssistanceAction::CheckHeartbeat)
                    && guidance::heartbeat_in(&item, now)? > 0
                {
                    return Ok(item);
                }
                let deadline = (now + 1800).min(
                    payload
                        .get("rootCreatedAt")
                        .unwrap_or(&item["createdAt"])
                        .as_i64()
                        .ok_or(Error::Stale)?
                        + 14400,
                );
                if row["execution"]["mode"] == "cli" {
                    tx.execute(
                        "UPDATE runs SET lease_until=max(lease_until,unixepoch()+?) WHERE id=?",
                        params![super::LEASE_SECONDS, item["runId"].as_str()],
                    )?;
                }
                payload["deadline"] = json!(deadline);
                payload["lastHeartbeat"] = json!(now);
                change(
                    tx,
                    &item,
                    status,
                    &payload,
                    "前台协助仍在执行，已更新有效期",
                )?;
            }
            AssistanceAction::Claim | AssistanceAction::Takeover
                if !user && approved && matches!(status, "approved" | "received") =>
            {
                if tx.prepare_cached("SELECT 1 FROM session_requests WHERE ended IS NULL AND kind='permission' AND status='assisting'
                    AND provider=? AND thread=? AND (host_scope='local' OR ?3='local' OR host_scope=?3)")?
                    .exists(params![item["provider"].as_str(),item["threadId"].as_str(),item["hostScope"].as_str()])? {
                    return Err(Error::SessionBusy);
                }
                let permission: AssistanceRequest =
                    serde_json::from_value(payload["permission"].clone())?;
                resolve(tx, &row, permission)?;
                if payload["decision"]["grantId"].is_string()
                    && grants::matching(tx, &row, &item)?.as_ref() != Some(&payload["decision"])
                {
                    return Err(Error::Stale);
                }
                if matches!(action, AssistanceAction::Takeover) {
                    if !can_take_over(&row, policy.scope) || payload["canTakeover"] != true {
                        return Err(Error::invalid("仅开启整项接管的独立 CLI 开发任务允许接管"));
                    }
                    takeover = Some(take_over(tx, &item, &row, &answer)?);
                } else {
                    if policy.scope == Scope::Background {
                        return Err(Error::Stale);
                    }
                    if row["phase"] != "verify" {
                        let mut main: AgentSession =
                            serde_json::from_value(payload["session"].clone())?;
                        main.summary = Some("参与前台协助，须由其他会话独立验收".into());
                        main.record(tx, item["runId"].as_str().ok_or(Error::Stale)?)?;
                    }
                    payload["executor"] = json!({"provider":item["provider"],"threadId":item["threadId"],"hostScope":item["hostScope"]});
                    let now: i64 = tx.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                    payload["claimedAt"] = json!(now);
                    payload["deadline"] = json!(
                        (now + 1800).min(
                            payload
                                .get("rootCreatedAt")
                                .unwrap_or(&item["createdAt"])
                                .as_i64()
                                .ok_or(Error::Stale)?
                                + 14400
                        )
                    );
                    change(
                        tx,
                        &item,
                        "assisting",
                        &payload,
                        if row["phase"] == "verify" {
                            "正在前台独立验收"
                        } else {
                            "总 Agent 正在前台代执行"
                        },
                    )?;
                }
            }
            AssistanceAction::Submit { report } if !user && status == "assisting" => {
                report::validate_fields(&report)?;
                super::recovery::validate_scenarios(&report)?;
                let encoded = report.to_string();
                validate_sensitive_fields(&report, &cache_roots(tx, &row)?)?;
                if !matches!(report["status"].as_str(), Some("completed" | "failed"))
                    || encoded.len() > 65536
                    || report["evidence"].as_array().is_none_or(Vec::is_empty)
                    || row["phase"] == "verify"
                        && report["files"].as_array().is_some_and(|v| !v.is_empty())
                {
                    return Err(Error::invalid(
                        "代执行结果需要 completed 或 failed、摘要和非空 evidence，验收不得修改源码，最大 64 KiB",
                    ));
                }
                if (policy.scope == Scope::Action
                    || payload["workflowGrant"].is_object()
                    || payload["decision"]["grantId"].is_string())
                    && report["executedCommand"] != payload["permission"]["command"]
                {
                    return Err(Error::invalid(
                        "单项操作需用 executedCommand 参数数组逐项核对获批命令",
                    ));
                }
                if report
                    .get("workingDirectory")
                    .is_some_and(|d| d != &payload["permission"]["workingDirectory"])
                    || report
                        .get("networkUsed")
                        .is_some_and(|value| !value.is_boolean())
                    || report["networkUsed"] == true
                        && (payload["networkDenied"] == true
                            || !payload["permission"]["capabilities"]
                                .as_array()
                                .is_some_and(|caps| caps.contains(&json!("network"))))
                    || report
                        .get("networkScope")
                        .is_some_and(|scope| scope != &payload["permission"]["networkScope"])
                {
                    return Err(Error::invalid("执行目录或联网情况与审批范围冲突"));
                }
                if let Some(permission) = recovery::infer(&item, &report) {
                    let next = recovery::follow_up(tx, &item, &row, &answer, permission)?;
                    return Ok(next);
                }
                let mut result = json!({"mode":"foreground","summary":report["summary"],"report":report,
                    "scope":policy.scope,"phase":payload["phase"],"executor":payload["executor"],
                    "decision":payload["decision"],"permission":payload["permission"]});
                if policy.auto_resume
                    && payload["permission"]["networkScope"] != "upload"
                    && super::recovery::eligible(&row, &report)
                {
                    if let Some(strategy) = report["recovery"]["strategy"].as_str() {
                        if payload["foregroundRetries"]
                            .as_array()
                            .is_some_and(|items| items.iter().any(|a| a["report"] == report))
                        {
                            let mut receipt = item;
                            receipt["replayed"] = json!(true);
                            return Ok(receipt);
                        }
                        if !matches!(policy.scope, Scope::Stage | Scope::Task)
                            || payload["workflowGrant"].is_object()
                            || payload["decision"]["grantId"].is_string()
                        {
                            return Err(Error::invalid(
                                "前台重试须有本阶段授权，请交回开发 Agent 或追加申请",
                            ));
                        }
                        let retry = super::recovery::start(
                            tx,
                            &row,
                            &report,
                            "foreground",
                            strategy,
                            Some(id),
                        )?
                        .ok_or_else(|| {
                            Error::invalid("恢复策略重复、无效或已达上限，请交回失败证据")
                        })?;
                        payload["recovery"]["foregroundRemaining"] = json!(
                            retry["limit"].as_u64().unwrap() - retry["round"].as_u64().unwrap()
                        );
                        let attempts = payload
                            .as_object_mut()
                            .unwrap()
                            .entry("foregroundRetries")
                            .or_insert_with(|| json!([]));
                        attempts.as_array_mut().ok_or(Error::Stale)?.push(retry);
                        change(
                            tx,
                            &item,
                            "assisting",
                            &payload,
                            "总 Agent 正在调整策略并补测",
                        )?;
                        return requests::record(tx, id);
                    }
                    let strategy = report["summary"].as_str().ok_or(Error::Stale)?;
                    if super::recovery::start(tx, &row, &report, "diagnosis", strategy, Some(id))?
                        .is_some()
                    {
                        result["resumeDevelopment"] = json!(true);
                    }
                }
                if payload["foregroundRetries"].is_array() {
                    result["foregroundRetries"] = payload["foregroundRetries"].clone();
                }
                if !policy.auto_resume && report["status"] == "completed" {
                    tx.execute(
                        "UPDATE session_requests SET result=?,answer=? WHERE id=?",
                        params![result.to_string(), answer.to_string(), id],
                    )?;
                    change(
                        tx,
                        &item,
                        "paused",
                        &payload,
                        "前台已提交结果，等待恢复后台",
                    )?;
                } else {
                    close(
                        tx,
                        &item,
                        if report["status"] == "completed" {
                            "completed"
                        } else {
                            "failed"
                        },
                        &answer,
                        &result,
                    )?;
                }
            }
            AssistanceAction::Resume if user && status == "paused" => {
                close(tx, &item, "completed", &answer, &item["result"])?;
            }
            _ => {
                return Err(Error::invalid(
                    "当前状态或审批策略不允许此操作，请重新核对协助请求",
                ));
            }
        }
        if let Some(lease) = takeover {
            return Ok(lease);
        }
        requests::record(tx, id)
    }
}
