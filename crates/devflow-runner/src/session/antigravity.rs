//! Agent API and language-server credentials stay in the host process.
use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::SocketAddr,
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use uuid::Uuid;

fn rpc(method: &str, body: Value) -> Result<Value> {
    let addr = env::var("ANTIGRAVITY_LS_ADDRESS")
        .unwrap_or_default()
        .replace("localhost:", "127.0.0.1:")
        .parse::<SocketAddr>()
        .map_err(|_| Error::invalid("缺少本机 Antigravity 服务地址"))?;
    let token = env::var("ANTIGRAVITY_CSRF_TOKEN").unwrap_or_default();
    if !addr.ip().is_loopback() || token.is_empty() || token.contains(['\r', '\n']) {
        return Err(Error::invalid("请在 Antigravity 宿主环境内执行"));
    }
    // Pass headers over stdin. Disable curl config, forwarding and use of proxies.
    let mut child = Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "-q",
            "--noproxy",
            "*",
            "--fail",
            "--silent",
            "--max-time",
            "3",
            "--max-filesize",
            "4194304",
            "--header",
            "Content-Type: application/json",
            "--header",
            "Connect-Protocol-Version: 1",
            "--header",
            "@-",
            "--data-binary",
            &body.to_string(),
        ])
        .arg(format!(
            "http://{addr}/product.v1.ConversationService/{method}"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    writeln!(
        child.stdin.take().ok_or(Error::Stale)?,
        "x-antigravity-csrf-token: {token}"
    )?;
    let response = child.wait_with_output()?;
    if !response.status.success() {
        return Err(Error::invalid("Antigravity 会话服务未响应或拒绝访问"));
    }
    Ok(serde_json::from_slice(&response.stdout)?)
}

fn metadata(c: &Value) -> Result<Value> {
    let m = &c["metadata"];
    let id = c["id"].as_str().ok_or(Error::Stale)?;
    let project = m["projectId"].as_str().unwrap_or_default();
    let environment = m["environmentId"].as_str().unwrap_or_default();
    let scope = format!(
        "ag-{}",
        Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            json!([project, environment]).to_string().as_bytes()
        )
    );
    let status = match c["state"]["runState"].as_str() {
        Some("RUN_STATE_IDLE") => "idle",
        Some("RUN_STATE_RUNNING") => "running",
        Some("RUN_STATE_CANCELLING") => "cancelling",
        _ => "unknown",
    };
    if c["annotations"]["archived"] == true
        || m["parentConversationId"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    {
        return Err(Error::invalid("该会话已归档、属于子会话或超出宿主范围"));
    }
    let title = c["annotations"]["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| c["state"]["summary"].as_str())
        .unwrap_or_default();
    Ok(
        json!({"provider":"antigravity","source":"desktop","cwd":"","sessionId":id,"hostScope":scope,
        "projectId":project,"environmentId":environment,"status":status,"title":title.chars().take(160).collect::<String>(),
        "available":status!="unknown" && (!project.is_empty() || !environment.is_empty())}),
    )
}

fn get(id: &str) -> Result<Value> {
    let response = rpc("GetConversation", json!({"conversationId":id}))?;
    let info = metadata(&response["conversation"])?;
    if info["sessionId"] != id {
        return Err(Error::Stale);
    }
    Ok(info)
}

pub(super) fn current_scope(id: &str) -> Result<String> {
    let info = get(id)?;
    for (name, key) in [
        ("ANTIGRAVITY_PROJECT_ID", "projectId"),
        ("ANTIGRAVITY_ENVIRONMENT_ID", "environmentId"),
    ] {
        if let Ok(value) = env::var(name)
            && !value.is_empty()
            && info[key] != value
        {
            return Err(Error::invalid("会话项目或执行环境不匹配"));
        }
    }
    Ok(info["hostScope"].as_str().ok_or(Error::Stale)?.into())
}

fn conversations() -> Result<Value> {
    let mut body = json!({"parentConversationId":"","includeArchived":false,"pageSize":100});
    // The sidecar's own project can differ from the target. Only the receiver
    // inherits the conversation's native project. Recheck that scope at send time.
    let mut items = vec![];
    for _ in 0..20 {
        let response = rpc("ListConversations", body.clone())?;
        for c in response["conversations"].as_array().into_iter().flatten() {
            if let Ok(info) = metadata(c) {
                items.push(info);
            }
        }
        let Some(next) = response["nextPageToken"].as_str().filter(|s| !s.is_empty()) else {
            break;
        };
        body["pageToken"] = json!(next);
    }
    Ok(json!(items))
}

fn socket_path(store: &Store) -> Result<PathBuf> {
    let parent =
        devflow_host::artifact_root()?.join(format!("devflow-session-{}", devflow_host::user_id()));
    if let Err(error) = devflow_host::create_private_dir(&parent)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    let meta = parent.symlink_metadata()?;
    if !meta.is_dir()
        || !devflow_host::owned_by_user(&meta)
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err(Error::invalid(
            "请检查 ~/.devflow 目录归属及权限，需要 0700",
        ));
    }
    let db = store.database_path()?.canonicalize()?;
    let key = Uuid::new_v5(&Uuid::NAMESPACE_URL, db.as_os_str().as_encoded_bytes());
    Ok(parent.join(format!("ag-{key}.sock")))
}

fn communicate(store: &Store, request: Value) -> Result<Value> {
    let mut socket = UnixStream::connect(socket_path(store)?)
        .map_err(|_| Error::invalid("Antigravity Sidecar 未连接"))?;
    socket.set_read_timeout(Some(Duration::from_secs(15)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    writeln!(socket, "{request}")?;
    let mut line = String::new();
    BufReader::new(socket.take(4194304)).read_line(&mut line)?;
    let mut response: Value = serde_json::from_str(&line)?;
    if response["result"].is_null() {
        return Err(Error::invalid("Sidecar 未确认请求，请核对会话与项目权限"));
    }
    Ok(response["result"].take())
}

pub(super) fn list(store: &Store) -> Result<Vec<Value>> {
    Ok(serde_json::from_value(communicate(
        store,
        json!({"action":"list"}),
    )?)?)
}

pub(super) fn notify(store: &Store, item: &Value) -> Result<Value> {
    communicate(
        store,
        json!({"action":"deliver","group":item["projectId"],"requestId":item["requestId"]}),
    )
}

// agentapi 2.43 reports the recipient alongside the full prompt. Keep only
// the match result. Older clients may exit without a structured receipt.
fn recipient_confirmed(response: &str, target: &str) -> Result<bool> {
    let Ok(data) = serde_json::from_str::<Value>(response) else {
        return Ok(false);
    };
    if data["error"].as_str().is_some_and(|s| !s.is_empty()) {
        return Err(Error::Stale);
    }
    match data["response"]["sendMessage"]["recipientId"].as_str() {
        Some(id) if id == target => Ok(true),
        Some(_) => Err(Error::Stale),
        None => Ok(false),
    }
}

fn send(store: &Store, id: &str) -> Result<Value> {
    let item = store.session_status(id)?;
    let target = item["threadId"].as_str().ok_or(Error::Stale)?;
    if item["status"] != "sending"
        || item["transport"] != "antigravity_sidecar"
        || item["endedAt"].is_number()
    {
        return Err(Error::Stale);
    }
    let info = get(target)?;
    if item["hostScope"] != info["hostScope"]
        || info["status"] != "idle"
        || info["available"] != true
    {
        return Err(Error::Occupied);
    }
    let as_user = item["delivery"]["asUser"] == true;
    if !store
        .registered_sessions("antigravity")?
        .iter()
        .any(|entry| {
            entry["sessionId"] == target
                && entry["hostScope"] == info["hostScope"]
                && (!as_user || entry["asUser"] == true)
        })
    {
        return Err(Error::Stale);
    }
    let prompt = crate::delivery::instruction(store, &env::current_exe()?, &item)?;
    let mut command = match env::var_os("ANTIGRAVITY_AGENTAPI_EXE") {
        Some(exe) if Path::new(&exe).is_absolute() => {
            let mut cmd = devflow_host::background_command(exe);
            cmd.arg("agentapi");
            cmd
        }
        _ => devflow_host::background_command("agentapi"),
    };
    command.arg("send-message");
    if as_user {
        command.arg("--as-user");
    }
    if let Some(project) = info["projectId"].as_str().filter(|s| !s.is_empty()) {
        command.env("ANTIGRAVITY_PROJECT_ID", project);
    }
    if !store.reserve_sidecar_send(id)? {
        return Err(Error::Stale);
    }
    let mut child = devflow_host::ManagedChild::spawn(
        command
            .args([target, &prompt])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )?;
    let stdout = crate::delivery::capture(child.child.stdout.take().ok_or(Error::Stale)?);
    let start = Instant::now();
    loop {
        if let Some(status) = child.child.try_wait()? {
            if !status.success() {
                return Err(Error::invalid("agentapi 未确认投递"));
            }
            let response = stdout
                .recv_timeout(Duration::from_millis(500))
                .unwrap_or_default();
            let confirmed = recipient_confirmed(&response, target)?;
            let observation = get(target)
                .ok()
                .and_then(|v| v["status"].as_str().map(str::to_owned));
            return Ok(
                json!({"wakeObservation":observation,"asUser":as_user,"recipientConfirmed":confirmed,
                    "warning":if confirmed {"宿主已确认目标，等待原会话领取"} else {"已调用宿主，等待原会话领取"}}),
            );
        }
        if start.elapsed() > Duration::from_secs(6) {
            child.stop();
            return Err(Error::Stale);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[cfg(test)]
#[test]
fn native_receipt_checks_recipient_without_assuming_wake() {
    let response = r#"{"response":{"sendMessage":{"recipientId":"test","content":"private"}}}"#;
    assert!(recipient_confirmed(response, "test").unwrap());
    assert!(recipient_confirmed(response, "other").is_err());
    assert!(recipient_confirmed(r#"{"error":"refused"}"#, "test").is_err());
    assert!(!recipient_confirmed("", "test").unwrap());
}

// IPC accepts identifiers only. The bridge independently loads the frozen
// request from its configured database and constructs the notification.
fn handle(store: &mut Store, request: Value) -> Result<Value> {
    match request["action"].as_str() {
        Some("list") => conversations(),
        Some("deliver") => {
            store.select_group(request["group"].as_str().ok_or(Error::Stale)?)?;
            send(store, request["requestId"].as_str().ok_or(Error::Stale)?)
        }
        _ => Err(Error::Stale),
    }
}

pub(super) fn serve(store: &Store) -> Result<Value> {
    if env::var_os("ANTIGRAVITY_LS_ADDRESS").is_none()
        || env::var_os("ANTIGRAVITY_CSRF_TOKEN").is_none()
    {
        return Err(Error::invalid("请从 Antigravity Sidecar 启动"));
    }
    let mut db = Store::open(store.database_path()?)?;
    let path = socket_path(store)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.try_lock().map_err(|_| Error::Occupied)?;
    if let Ok(meta) = path.symlink_metadata() {
        if !meta.file_type().is_socket() || !devflow_host::owned_by_user(&meta) {
            return Err(Error::Occupied);
        }
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    for stream in listener.incoming() {
        let mut socket = stream?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut line = String::new();
        if BufReader::new((&socket).take(8192))
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let result = serde_json::from_str(&line)
            .map_err(Error::from)
            .and_then(|v| handle(&mut db, v));
        let _ = writeln!(socket, "{}", json!({"result":result.ok()}));
    }
    Ok(json!(null))
}
