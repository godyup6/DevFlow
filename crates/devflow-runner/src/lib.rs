pub mod composer;
pub mod coordination;
pub mod delivery;
mod logs;
mod provider;
pub mod session;
mod worker;
pub use provider::{PROVIDERS, detect, inventory, label};
pub use worker::supervise;

use devflow_core::{
    Action, Error, Execution, Ownership, ProjectConfig, Result, SourcePolicy, Store, Transfer,
};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    thread,
};
use uuid::Uuid;

fn config(store: &Store, row: &Value) -> Result<ProjectConfig> {
    Ok(serde_json::from_value(
        store.group(row["input"]["groupId"].as_str())?["group"]["config"].clone(),
    )?)
}

fn working_directory(row: &Value) -> Result<PathBuf> {
    let mut dirs = row["input"]["context"]["development"]["bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["role"] == "开发")
        .filter_map(|b| b["directory"].as_str());
    let cwd = dirs
        .next()
        .ok_or_else(|| Error::invalid("此平台尚未绑定工程目录"))?;
    if dirs.next().is_some() {
        return Err(Error::invalid(
            "此平台绑定了多个工程，请由 Agent 手动选择目录",
        ));
    }
    let path = Path::new(cwd);
    if !path.is_dir() || !path.is_absolute() || devflow_host::canonicalize(path)? != path {
        return Err(Error::invalid("工程目录不可用或已更换，请核对工程绑定"));
    }
    Ok(path.into())
}

fn matching_listener(store: &Store, row: &Value, agent: &str) -> Result<Option<String>> {
    let all = store.listener_status(None)?;
    Ok(all
        .as_array()
        .into_iter()
        .flatten()
        .find(|l| {
            let c = &l["config"];
            l["status"] == "listening"
                && c["agent"]
                    .as_str()
                    .is_some_and(|a| devflow_core::agent_key(a) == devflow_core::agent_key(agent))
                && (c["workflow"].is_null() || c["workflow"] == row["workflow"])
                && c["platforms"]
                    .as_array()
                    .is_some_and(|p| p.is_empty() || p.contains(&row["platform"]))
        })
        .and_then(|l| l["name"].as_str())
        .map(str::to_owned))
}

fn inherited_session(
    store: &Store,
    row: &Value,
    policy: &str,
    provider: &str,
    cwd: &Path,
    route: &Value,
) -> Result<Option<String>> {
    let context = &row["input"]["context"];
    if row["phase"] == "verify"
        || row["phase"] == "repair"
        || !matches!(policy, "smart" | "upstream")
    {
        return Ok(None);
    }
    let previous = if policy == "smart" && row["retryOf"].is_string() {
        row["retryOf"].as_str()
    } else if policy == "smart" && (row["expired"] == true || row["handoff"].is_object()) {
        row["run"].as_str()
    } else if policy == "smart" && row["input"]["rerun"] == true && context["candidate"] != true {
        context["acceptedRun"].as_str()
    } else {
        if context["candidate"] == true || context["state"] == "verify" {
            return Ok(None);
        }
        let Some([parent]) = context["node"]["dependencies"]
            .as_array()
            .map(Vec::as_slice)
        else {
            return Ok(None);
        };
        let graph = store
            .read()?
            .project
            .flows
            .into_iter()
            .find(|flow| row["workflow"] == flow.draft.id)
            .ok_or(Error::Stale)?
            .draft;
        if graph.edges.iter().filter(|edge| *parent == edge[0]).count() != 1 {
            return Ok(None);
        }
        context["upstream"][parent.as_str().ok_or(Error::Stale)?]["acceptedRun"].as_str()
    };
    let Some(id) = previous else { return Ok(None) };
    let prior = store.run(id)?;
    if prior["phase"] == "verify"
        || prior["workflow"] != row["workflow"]
        || prior["platform"] != row["platform"]
        || prior["input"]["groupId"] != row["input"]["groupId"]
    {
        return Ok(None);
    }
    let session =
        prior["sessions"]
            .as_array()
            .and_then(|list| {
                list.iter().rev().find(|session| {
                    prior["execution"]["mode"] != "cli" || session["source"] == "cli"
                })
            })
            .filter(|s| {
                s["provider"] == provider
                    && s["generation"] == prior["generation"]
                    && (s["resumeCommand"].is_string()
                        || (provider == "custom"
                            && route["path"].is_string()
                            && prior["execution"]["path"] == route["path"]
                            && prior["execution"]["adapter"] == route["adapter"]))
                    && s["cwd"].as_str().is_some_and(|dir| {
                        let original = &prior["input"]["context"]["development"]["bindings"];
                        let isolated = &prior["workspace"]["bindings"];
                        devflow_host::canonicalize(dir).is_ok_and(|d| d == cwd)
                            || isolated.as_array().into_iter().flatten().enumerate().any(
                                |(i, b)| {
                                    b["role"] == "开发"
                                        && b["directory"] == dir
                                        && original[i]["directory"] == json!(cwd)
                                },
                            )
                    })
            });
    Ok(session
        .and_then(|s| s["sessionId"].as_str())
        .map(str::to_owned))
}

fn plan(store: &Store, row: &Value, request: &Execution) -> Result<Value> {
    let preferred = row["preferredAgent"].as_str().ok_or(Error::Stale)?;
    let provider = request
        .provider
        .as_deref()
        .unwrap_or_else(|| provider::canonical(preferred));
    let agent = if request.provider.is_none() {
        preferred
    } else {
        provider::label(provider)
    };
    let mut route =
        json!({"request":request,"agent":agent,"provider":provider,"mode":request.mode});
    let swarm = row["instanceId"].is_string();
    let policy = if swarm && row["phase"] != "verify" && row["delegation"].is_null() {
        serde_json::from_value(row["sourcePolicy"].clone())?
    } else {
        SourcePolicy::IndependentOnly
    };
    policy.check_channel(request)?;
    if swarm {
        route["source"] = json!("independent");
    }
    let automatic = request.mode == "smart" && request.session_policy != "fixed";
    let native = (automatic || policy == SourcePolicy::NativeOnly)
        && policy != SourcePolicy::IndependentOnly
        && devflow_core::agent_key(agent) == provider
        && store
            .native_provider(row["workflow"].as_str().ok_or(Error::Stale)?)?
            .as_deref()
            == Some(provider);
    if policy == SourcePolicy::NativeOnly || (native && policy == SourcePolicy::PreferNative) {
        return Ok(native_queue(route, native));
    }
    if request.session_policy == "fixed" {
        let id = request.session_id.as_deref().ok_or(Error::Stale)?;
        route["sessionId"] = json!(id);
    }
    if request.mode == "smart"
        && request.session_policy != "fixed"
        && let Some(listener) = matching_listener(store, row, agent)?
    {
        route["mode"] = json!("listener");
        route["reason"] = json!(format!("匹配到空闲监听器 {listener}"));
    } else if native && policy == SourcePolicy::Smart {
        return Ok(native_queue(route, true));
    }
    let mut independent = match independent_plan(store, row, request, provider, route.clone()) {
        Ok(assignment) => assignment,
        Err(Error::Capacity) => return Err(Error::Capacity),
        Err(error) if native => {
            let mut assignment = native_queue(route, true);
            assignment["fallback"] = json!(format!("独立 Agent 不可用，{}", error));
            return Ok(assignment);
        }
        Err(error) if request.mode == "smart" => {
            route["mode"] = json!("manual");
            route["reason"] = json!(error.to_string());
            route
        }
        Err(error) => return Err(error),
    };
    if automatic && policy == SourcePolicy::PreferNative {
        independent["fallback"] = json!("没有匹配的在线原生宿主，改用独立 Agent");
    } else if row["execution"]["mode"] == "native" && automatic {
        independent["fallback"] = json!("原生宿主已离线或能力已变化，改用独立 Agent");
    }
    Ok(independent)
}

fn native_queue(mut route: Value, available: bool) -> Value {
    route["source"] = json!("native");
    route["mode"] = json!("native");
    route["reason"] = json!(if available {
        "等待总 Agent 创建并委派原生子代理"
    } else {
        "等待匹配的原生宿主上线并委派子代理"
    });
    route
}

fn independent_plan(
    store: &Store,
    row: &Value,
    request: &Execution,
    provider: &str,
    mut route: Value,
) -> Result<Value> {
    let preferred = row["preferredAgent"].as_str().ok_or(Error::Stale)?;
    if route["mode"] == "manual" || route["mode"] == "listener" {
        if route["sessionId"].is_null()
            && let Ok(cwd) = working_directory(row)
        {
            route["sessionId"] = json!(inherited_session(
                store,
                row,
                &request.session_policy,
                provider,
                &cwd,
                &route,
            )?);
        }
        return Ok(route);
    }
    if row["instanceId"].is_string()
        && row["status"] == "queued"
        && !store.capacity_available(row["run"].as_str().ok_or(Error::Stale)?, provider)?
    {
        return Err(Error::Capacity);
    }
    let settings = config(store, row)?
        .agents
        .get(provider)
        .cloned()
        .unwrap_or_default();
    let cwd = working_directory(row)?;
    let queue = (provider == "codex" && request.session_policy == "fixed")
        .then(|| provider::queue_cli(&settings))
        .flatten();
    if queue.is_some() || request.mode == "session" {
        if !settings.enabled {
            return Err(Error::invalid("目标 Agent 已停用"));
        }
        route["mode"] = json!("session");
        route["cwd"] = json!(cwd);
        route["requestId"] = json!(Uuid::new_v4().to_string());
        route["queue"] = json!(queue);
        route["timeoutSeconds"] = json!(settings.timeout_seconds);
        route["reason"] = json!("指定原会话领取");
        return Ok(route);
    }
    if provider == "custom"
        && request.provider.is_none()
        && !preferred.eq_ignore_ascii_case("custom")
    {
        return Err(Error::invalid("此 Agent 未配置 CLI 适配器"));
    }
    let caps = provider::detect_for(
        provider,
        &settings,
        request.session_policy == "fixed",
        false,
    )?;
    if !caps.cli {
        return Err(Error::invalid(caps.reason));
    }
    route["path"] = json!(caps.path);
    if let Some(adapter) = &settings.adapter {
        route["adapter"] = json!(adapter);
    }
    let session = if request.session_policy == "fixed" {
        if !caps.resume {
            return Err(Error::invalid("此 CLI 缺少恢复会话能力"));
        }
        request.session_id.clone()
    } else if caps.resume {
        inherited_session(store, row, &request.session_policy, provider, &cwd, &route)?
    } else {
        None
    };
    route["mode"] = json!("cli");
    if provider == "codex" {
        let isolated = row["input"]["gitManaged"] == true;
        route["sandbox"] = json!(if isolated || row["phase"] != "verify" {
            "workspace-write"
        } else {
            "read-only"
        });
        let access = match row["input"]["context"]["node"]["taskNetwork"].as_str() {
            Some("allow") => true,
            Some("deny") => false,
            _ => settings.task_network_access,
        };
        route["taskNetworkAccess"] = json!(isolated && access);
    }
    route["resumeSupported"] = json!(caps.resume);
    route["supervised"] = json!(true);
    route["cwd"] = json!(cwd);
    route["timeoutSeconds"] = json!(settings.timeout_seconds);
    route["sessionId"] = json!(session);
    route["reason"] = json!(match (session.is_some(), request.session_policy.as_str()) {
        (true, _) => "续接原生会话",
        (_, "new") => "新建独立会话",
        (_, "context") => "新建会话并传递任务摘要",
        _ => "没有可续接的匹配会话，使用任务摘要",
    });
    Ok(route)
}

pub fn execute(
    store: &mut Store,
    cli: &Path,
    run: &str,
    request: Execution,
    transfer: Option<Transfer>,
    foreground: bool,
) -> Result<Value> {
    let row = store.run(run)?;
    execute_row(store, cli, &row, request, transfer, foreground)
}

fn execute_row(
    store: &mut Store,
    cli: &Path,
    row: &Value,
    request: Execution,
    transfer: Option<Transfer>,
    foreground: bool,
) -> Result<Value> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    if row["status"] != "queued"
        && row["expired"] != true
        && transfer.is_none()
        && !row["pendingListener"].is_string()
    {
        return Err(Error::Occupied);
    }
    request.validate_agent(row["preferredAgent"].as_str().unwrap_or_default())?;
    let mut route = plan(store, row, &request)?;
    if row["phase"] != "verify" && row["delegation"].is_object() {
        route["agent"] = row["delegation"]["agent"].clone();
        route["delegationId"] = row["delegation"]["id"].clone();
    }
    let receipt = store.dispatch(
        run,
        row["sequence"].as_u64().ok_or(Error::Stale)?,
        &route,
        transfer,
    )?;
    let mut response = json!({"run":run,"status":receipt["status"],"execution":route});
    if route["mode"] == "session" {
        let id = route["requestId"].as_str().ok_or(Error::Stale)?;
        let mut scoped = Store::open(store.database_path()?)?;
        scoped.select_workflow_group(row["workflow"].as_str().ok_or(Error::Stale)?)?;
        response["sessionRequest"] = session::deliver(&scoped, cli, id)?;
    }
    if route["mode"] == "cli" {
        let owner: Ownership = serde_json::from_value(receipt)?;
        if foreground {
            response["status"] = work(store, run, &owner)?["status"].clone();
        } else {
            let result = spawn(store, cli, run, &owner);
            match result {
                Ok(pid) => response["pid"] = json!(pid),
                Err(error) => {
                    let _ = failure(store, &owner, &format!("后台进程启动失败，{error}"));
                    let _ = send_run_notice(store, cli, run);
                    return Err(error);
                }
            }
        }
    }
    Ok(response)
}

pub fn dispatch_resumed(store: &mut Store, cli: &Path, receipt: &mut Value) {
    if let Some(resumed) = receipt.get_mut("resumed").and_then(Value::as_array_mut) {
        for item in resumed {
            schedule_cleanup(store, cli, item);
            if item["pending"] == true || item["status"] == "queued" {
                item["status"] = json!("queued");
                dispatch_pending(store, cli, item);
            } else {
                dispatch_next(store, cli, item);
            }
        }
    }
}

// A review can be committed by the desktop, a short-lived CLI command or a
// detached worker. Run the sweep outside the reviewer and its Git locks.
pub fn schedule_cleanup(store: &Store, cli: &Path, receipt: &Value) {
    if receipt["status"] != "accepted" || receipt["dryRun"] == true {
        return;
    }
    let (Some(workflow), Ok(path)) = (receipt["workflow"].as_str(), store.database_path()) else {
        return;
    };
    let child = devflow_host::background_command(cli)
        .arg("--db")
        .arg(path)
        .args(["git", "clean-accepted", "--workflow", workflow])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match child {
        Ok(mut child) => {
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("工作区回收调度失败 {error}"),
    }
}

pub fn dispatch_next(store: &mut Store, cli: &Path, receipt: &mut Value) {
    if let Some(next) = receipt.get_mut("next").filter(|v| v.is_object()) {
        dispatch_pending(store, cli, next);
    }
    for next in receipt
        .get_mut("additionalNext")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        dispatch_pending(store, cli, next);
    }
}

// These receipts can be replayed. Only the original pending event may launch work.
pub fn dispatch_pending(store: &mut Store, cli: &Path, created: &mut Value) {
    if let Some(children) = created.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            dispatch_pending(store, cli, child);
        }
        return;
    }
    let Some(run) = created["run"].as_str() else {
        return;
    };
    let Ok(row) = store.run(run) else { return };
    if row["workflowPaused"] == true {
        return;
    }
    if created["delegation"]["id"].is_string()
        && created["delegation"]["id"] != row["delegation"]["id"]
    {
        return;
    }
    if created["phase"].is_string()
        && (created["phase"] != row["phase"] || created["generation"] != row["generation"])
    {
        return;
    }
    // Replaying an old launch receipt must not turn a reservation into a new claim.
    let recheck_native = created["recheckNative"] == true
        && row["execution"]["mode"] == "native"
        && row["status"] == "queued"
        && row["execution"]["request"]["mode"] == "smart";
    if !recheck_native && (row["execution"]["mode"] != "pending" || row["status"] != "queued") {
        if row["execution"]["mode"] == "native" && row["input"]["execution"].is_null() {
            created["execution"] = row["execution"].clone();
            return;
        }
        // Replaying creation returns its original assignment, even after a later transfer.
        if row["input"]["execution"].is_object()
            && created["status"] == "queued"
            && let Ok(events) = store.run_events(run, 0)
            && let Some(assignment) = events.iter().find(|e| e["kind"] == "dispatch")
        {
            created["execution"] = assignment["detail"].clone();
            if let Some(reason) = assignment["detail"].get("dispatchError") {
                created["status"] = json!("failed");
                created["dispatchError"] = reason.clone();
            } else if assignment["detail"]["mode"] == "cli" {
                created["status"] = json!("claimed");
            }
        }
        return;
    }
    let Ok(request) = serde_json::from_value(row["execution"]["request"].clone()) else {
        return;
    };
    if let Some(group) = row["input"]["groupId"].as_str()
        && let Err(error) = store.select_group(group)
    {
        created["dispatchError"] = json!(error.to_string());
        return;
    }
    if recheck_native {
        let Some(id) = row["workflow"].as_str() else {
            return;
        };
        let host = match store.native_provider(id) {
            Ok(provider) => provider,
            Err(error) => {
                created["dispatchError"] = json!(error.to_string());
                return;
            }
        };
        if row["sourcePolicy"] == "native-only"
            || host
                .as_deref()
                .is_some_and(|provider| row["execution"]["provider"] == provider)
        {
            created["execution"] = row["execution"].clone();
            return;
        }
    }
    match execute_row(store, cli, &row, request, None, false) {
        Ok(response) => {
            created["execution"] = response["execution"].clone();
            created["status"] = response["status"].clone();
        }
        Err(Error::Capacity) => {
            created["execution"] = row["execution"].clone();
            created["waitingFor"] = json!("capacity");
        }
        Err(Error::Occupied)
            if row["instanceId"].is_string() || row["worktreeMode"] == "shared" =>
        {
            created["execution"] = row["execution"].clone();
            created["waitingFor"] = json!("workspace");
        }
        Err(error) => {
            let reason = error.to_string();
            let sequence = row["sequence"].as_u64().unwrap_or_default();
            match store.fail_pending(run, sequence, &reason) {
                Ok(Some(route)) => {
                    let _ = send_run_notice(store, cli, run);
                    created["execution"] = route;
                    created["status"] = json!("failed");
                    created["dispatchError"] = json!(reason);
                }
                Ok(None) if row["instanceId"].is_string() => {
                    // A competing dispatcher may already have started this same assignment.
                    if let Ok(latest) = store.run(run) {
                        created["execution"] = latest["execution"].clone();
                        created["status"] = latest["status"].clone();
                        if latest["status"] == "failed" {
                            created["dispatchError"] = latest["result"]["summary"].clone();
                        }
                    }
                }
                _ => created["dispatchError"] = json!(reason),
            }
        }
    }
}

// The run transition is committed. Delivery errors must not replace that result.
// Recovery can retry a created request, never a send with an ambiguous receipt.
pub fn send_run_notice(store: &Store, cli: &Path, run: &str) -> Result<()> {
    let row = store.run(run)?;
    let notice = if row["failureNotice"].is_object() {
        &row["failureNotice"]
    } else {
        &row["taskNotice"]
    };
    if notice["status"] == "created"
        && let Some(id) = notice["requestId"].as_str()
    {
        let mut scoped = Store::open(store.database_path()?)?;
        scoped.select_workflow_group(row["workflow"].as_str().ok_or(Error::Stale)?)?;
        session::deliver(&scoped, cli, id)?;
    }
    Ok(())
}

// A detached CLI worker can be the only running DevFlow process.
// On lease release, give older pending work in its workflow another turn.
pub fn refill(store: &mut Store, cli: &Path, run: &str) {
    if let Ok(mut pending) = store.pending_queue(0, Some(run)) {
        for task in &mut pending {
            dispatch_pending(store, cli, task);
        }
    }
}

pub fn recover(store: &mut Store, cli: &Path, min_age: u64) -> Result<Vec<Value>> {
    store.expire_assistance()?;
    let mut recovered = store.recover_acceptance()?;
    for receipt in &recovered {
        schedule_cleanup(store, cli, receipt);
    }
    for (run, owner) in store.recover_workers()? {
        recovered.push(match spawn(store, cli, &run, &owner) {
            Ok(pid) => json!({"run":run,"pid":pid,"resumedAssistance":true}),
            Err(error) => json!({"run":run,"dispatchError":error.to_string()}),
        });
    }
    for (id, group) in store.unsent_sessions(min_age)? {
        let mut scoped = Store::open(store.database_path()?)?;
        scoped.select_group(&group)?;
        recovered.push(
            session::deliver(&scoped, cli, &id)
                .unwrap_or_else(|err| json!({"requestId":id,"dispatchError":err.to_string()})),
        );
    }
    store.recover_supervisors()?;
    recovered.extend(coordination::schedule(store, cli, true)?);
    let mut pending = store.pending_dispatches(min_age)?;
    for row in &mut pending {
        let group = row["projectId"].as_str().ok_or(Error::Stale)?;
        if let Err(error) = store.select_group(group) {
            row["dispatchError"] = json!(error.to_string());
            continue;
        }
        dispatch_pending(store, cli, row);
    }
    recovered.extend(pending);
    Ok(recovered)
}

fn spawn(store: &Store, cli: &Path, run: &str, owner: &Ownership) -> Result<u32> {
    let path = devflow_host::canonicalize(store.database_path()?)?;
    let mut child = devflow_host::background_command(cli)
        .env("DEVFLOW_LANG", devflow_core::i18n::locale())
        .arg("--db")
        .arg(path)
        .args(["agent", "worker", "--run", run])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let id = child.id();
    let mut input = child.stdin.take().unwrap();
    thread::spawn(move || {
        let _ = child.wait();
    });
    input.write_all(&serde_json::to_vec(owner)?)?;
    Ok(id)
}

// A separate supervisor owns the Agent group. If this foreground command or
// detached worker is interrupted (even SIGKILL), reparenting stops the Agent.
pub fn work(store: &mut Store, run: &str, owner: &Ownership) -> Result<Value> {
    let mut result = match wait_for_supervisor(store, run, owner) {
        Err(Error::Occupied) => return Err(Error::Occupied),
        Err(error) if store.owns_run(run, owner)? => {
            if store.assistance_wait(run, owner)?.is_some_and(|item| {
                item["endedAt"].is_null()
                    || item["status"] == "completed"
                    || item["result"]["resumeDevelopment"] == true
            }) {
                return Err(error);
            }
            failure(store, owner, &error.to_string())
        }
        other => other,
    };
    if result
        .as_ref()
        .is_ok_and(|receipt| receipt["mode"] == "takeover")
    {
        return result;
    }
    let cli = std::env::current_exe()?;
    if result.is_ok() {
        let _ = send_run_notice(store, &cli, run);
    }
    refill(store, &cli, run);
    if let Ok(receipt) = &mut result {
        schedule_cleanup(store, &cli, receipt);
        if let Some(children) = receipt.get_mut("runs").and_then(Value::as_array_mut) {
            for child in children {
                dispatch_pending(store, &cli, child);
            }
        } else if receipt["next"].is_object() {
            dispatch_next(store, &cli, receipt);
        } else if receipt["status"] == "queued" {
            dispatch_pending(store, &cli, receipt);
        }
    }
    result
}

fn wait_for_supervisor(store: &Store, run: &str, owner: &Ownership) -> Result<Value> {
    let mut supervisor = devflow_host::background_command(std::env::current_exe()?)
        .env("DEVFLOW_LANG", devflow_core::i18n::locale())
        .arg("--db")
        .arg(store.database_path()?)
        .args(["--json", "agent", "worker", "--run", run, "--parent"])
        .arg(std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    supervisor
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(owner)?)?;
    let output = supervisor.wait_with_output()?;
    if !output.status.success() {
        #[cfg(unix)]
        worker::stop_orphan(&output.stderr);
        if !store.owns_run(run, owner)? {
            return Err(Error::LostLease);
        }
        let detail = output
            .stderr
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .next_back()
            .unwrap_or_default();
        if detail["error"] == "busy" {
            return Err(Error::Occupied);
        }
        return Err(Error::invalid(
            detail["message"].as_str().unwrap_or("执行监护进程意外退出"),
        ));
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn failure(store: &mut Store, owner: &Ownership, message: &str) -> Result<Value> {
    store.task(
        &Uuid::new_v4().to_string(),
        owner,
        Action::Submit(json!({"reportVersion":devflow_core::REPORT_VERSION,"status":"failed","summary":message})),
    )
}

pub fn open_session(
    store: &Store,
    run: &str,
    target: &str,
    sequence: Option<u64>,
    dry_run: bool,
) -> Result<Value> {
    let row = store.run(run)?;
    let session = row["sessions"].as_array().and_then(|list| {
        list.iter()
            .rev()
            .find(|s| sequence.is_none_or(|n| s["sequence"] == n))
    });
    if target == "claude"
        || (target == "resume" && session.is_some_and(|s| s["provider"] == "claude"))
    {
        if target == "claude" && sequence.is_some() {
            return Err(Error::invalid("仅原会话可指定序号"));
        }
        let mut args = vec!["--desktop".to_string()];
        let cwd = if target == "resume" {
            let session = session.ok_or(Error::Stale)?;
            let id = Uuid::parse_str(session["sessionId"].as_str().unwrap_or_default())
                .map_err(|_| Error::Stale)?;
            args.extend(["--resume".into(), id.to_string()]);
            Some(PathBuf::from(session["cwd"].as_str().ok_or(Error::Stale)?))
        } else {
            working_directory(&row).ok()
        };
        if !dry_run {
            let settings = config(store, &row)?
                .agents
                .get("claude")
                .cloned()
                .unwrap_or_default();
            let caps = detect("claude", &settings)?;
            if target == "claude" && caps.desktop && (!caps.desktop_resume || cwd.is_none()) {
                let (program, args) = devflow_host::open_claude()?;
                return Ok(json!({"run":run,"command":program,"args":args,"dryRun":false}));
            }
            if !caps.desktop_resume {
                return Err(Error::invalid(
                    "请检查 Claude Desktop 和支持 --desktop 的 Claude Code，或复制 CLI 续接命令",
                ));
            }
            let status = provider::command(&caps.path.ok_or(Error::Stale)?)
                .args(&args)
                .current_dir(cwd.as_ref().ok_or(Error::Stale)?)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if !status.success() {
                return Err(Error::invalid(
                    "Claude Desktop 未接手，请核对账号和会话，或复制上下文",
                ));
            }
        }
        return Ok(json!({"run":run,"cwd":cwd,"command":"claude","args":args,"dryRun":dry_run}));
    }
    let url = store.desktop_link(run, target, sequence)?;
    if !dry_run {
        devflow_core::open_desktop(&url)?;
    }
    Ok(json!({"run":run,"url":url,"dryRun":dry_run}))
}
