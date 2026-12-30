use super::*;
use std::{
    fs,
    io::Write,
    os::unix::{fs::FileTypeExt, net::UnixStream},
    time::Duration,
};

pub(super) fn config() -> Result<PathBuf> {
    let dir = env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or(home()?.join(".claude"));
    if !dir.is_absolute() {
        return Err(Error::invalid("Claude 配置目录需要绝对路径"));
    }
    Ok(dir)
}

pub(super) fn scope() -> Result<String> {
    let dir = config()?;
    let key = dir.canonicalize().unwrap_or(dir);
    Ok(format!(
        "claude-{}",
        uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_URL,
            key.as_os_str().as_encoded_bytes()
        )
    ))
}

// Session files and the wire envelope are version-specific. Never cache a
// socket or copy the target's authentication token into a third-party message.
fn inbound(path: &Path) -> Option<String> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 1048576 {
        return None;
    }
    let settings: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    match settings["crossSessionInbound"].as_str()? {
        value @ ("accept" | "hold" | "refuse") => Some(value.into()),
        _ => None,
    }
}

fn policy(cwd: &Path) -> Option<String> {
    let mut result = inbound(&config().ok()?.join("settings.json"));
    if cwd.is_absolute() {
        for path in [".claude/settings.json", ".claude/settings.local.json"] {
            match inbound(&cwd.join(path)).as_deref() {
                Some("refuse") => return Some("refuse".into()),
                Some("hold") if result.as_deref() != Some("refuse") => result = Some("hold".into()),
                _ => {}
            }
        }
    }
    result
}

fn endpoints() -> Result<Vec<(Value, PathBuf)>> {
    let dir = config()?.join("sessions");
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(vec![]);
    };
    let scope = scope()?;
    let mut sessions = vec![];
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(pid) = path
            .file_stem()
            .and_then(|v| v.to_str())
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if path.extension().is_none_or(|s| s != "json") || !devflow_host::worker_alive(pid, None) {
            continue;
        }
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() > 262144 || !devflow_host::owned_by_user(&meta) {
            continue;
        }
        let Some(data) = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        let Some(id) = data["sessionId"]
            .as_str()
            .filter(|s| uuid::Uuid::parse_str(s).is_ok())
        else {
            continue;
        };
        if data["pid"].as_u64().is_some_and(|p| p != pid as u64) {
            continue;
        }
        let socket = PathBuf::from(data["messagingSocketPath"].as_str().unwrap_or_default());
        let cwd = data["cwd"].as_str().unwrap_or_default();
        let inbound = policy(Path::new(cwd));
        let has_socket = !matches!(inbound.as_deref(), Some("refuse" | "hold"))
            && socket.is_absolute()
            && socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket() && devflow_host::owned_by_user(&m));
        let status = match data["status"].as_str() {
            Some("idle") => "idle",
            Some("busy" | "running" | "waiting" | "waiting_for_input") => "busy",
            _ => "unknown",
        };
        sessions.push((
            json!({"provider":"claude","source":"desktop","sessionId":id,"hostScope":scope,
            "title":data["name"].as_str().unwrap_or_default(),"cwd":cwd,"inbound":inbound,
            "status":status,"available":has_socket && status!="unknown","version":data["version"].as_str(),
            "entrypoint":data["entrypoint"].as_str()}),
            socket,
        ));
    }
    let mut seen = std::collections::HashSet::new();
    let mut duplicates = std::collections::HashSet::new();
    for (item, _) in &sessions {
        let id = item["sessionId"].as_str().ok_or(Error::Stale)?;
        if !seen.insert(id) {
            duplicates.insert(id.to_owned());
        }
    }
    for (item, _) in &mut sessions {
        if duplicates.contains(item["sessionId"].as_str().ok_or(Error::Stale)?) {
            item["status"] = json!("ambiguous");
            item["available"] = json!(false);
        }
    }
    Ok(sessions)
}

pub(super) fn list() -> Result<Vec<Value>> {
    Ok(endpoints()?.into_iter().map(|(info, _)| info).collect())
}

pub(super) fn notify(target: &SessionIdentity, prompt: &str) -> Result<Value> {
    let mut matches = endpoints()?.into_iter().filter(|(s, _)| {
        s["sessionId"] == target.id && s["hostScope"] == target.scope && s["available"] == true
    });
    let (info, path) = matches.next().ok_or(Error::Stale)?;
    if matches.next().is_some() || info["status"] == "busy" {
        return Err(Error::Occupied);
    }
    let mut socket = UnixStream::connect(path)?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let message = json!({"type":"user","message":{"role":"user","content":prompt}});
    writeln!(socket, "{message}")?;
    let observed = list()
        .ok()
        .and_then(|items| {
            items
                .into_iter()
                .find(|info| info["sessionId"] == target.id)
        })
        .map(|item| item["status"].clone());
    Ok(
        json!({"wakeObservation":observed,"warning":"已写入消息，等待原会话领取。请核对 Claude 的接收策略"}),
    )
}
