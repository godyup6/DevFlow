//! Host discovery and delivery. Only the receiving Skill can acknowledge a request.
#[cfg(unix)]
mod antigravity;
#[cfg(unix)]
mod claude;
mod setup;

use devflow_core::{AgentSession, Error, Result, SessionIdentity, Store};
use serde_json::{Value, json};
pub use setup::{configure, update_skill};
use std::{
    env,
    path::{Path, PathBuf},
};

pub fn native_id() -> Option<(&'static str, String)> {
    let mut sessions = [
        ("codex", "CODEX_THREAD_ID"),
        ("claude", "CLAUDE_CODE_SESSION_ID"),
        ("antigravity", "ANTIGRAVITY_CONVERSATION_ID"),
    ]
    .into_iter()
    .filter_map(|(provider, key)| {
        env::var(key)
            .ok()
            .filter(|id| !id.is_empty())
            .map(|id| (provider, id))
    });
    let first = sessions.next()?;
    sessions.next().is_none().then_some(first)
}

fn home() -> Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::invalid("未找到用户目录"))
}

pub fn identity() -> Result<SessionIdentity> {
    let (provider, id) =
        native_id().ok_or_else(|| Error::invalid("请从目标原会话执行，宿主身份缺失或冲突"))?;
    let scope = match provider {
        "codex" => "local".into(),
        #[cfg(unix)]
        "claude" => claude::scope()?,
        #[cfg(unix)]
        "antigravity" => antigravity::current_scope(&id)?,
        _ => return Err(Error::invalid("当前系统暂不支持该宿主")),
    };
    Ok(SessionIdentity {
        provider: provider.into(),
        id,
        scope,
    })
}

pub fn claude_hook(store: &mut Store, payload: Value) -> Result<Value> {
    #[cfg(unix)]
    if payload["hook_event_name"] == "SessionStart"
        && env::var_os("CLAUDE_CODE_MESSAGING_SOCKET").is_some()
    {
        let cwd = Path::new(payload["cwd"].as_str().ok_or(Error::Stale)?).canonicalize()?;
        let id = payload["session_id"].as_str().ok_or(Error::Stale)?;
        if env::var("CLAUDE_CODE_SESSION_ID").is_ok_and(|current| current != id) {
            return Err(Error::Stale);
        }
        let session = AgentSession {
            provider: "claude".into(),
            source: "desktop".into(),
            session_id: id.into(),
            cwd: cwd.to_string_lossy().into_owned(),
            log_path: None,
            summary: None,
        };
        let groups = store.groups()?;
        for group in groups["groups"].as_array().into_iter().flatten() {
            if group["archivedAt"].is_null()
                && group["directories"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|dir| Path::new(dir).is_absolute() && cwd.starts_with(dir))
            {
                store.select_group(group["id"].as_str().ok_or(Error::Stale)?)?;
                store.register_session(
                    &session,
                    &claude::scope()?,
                    payload["session_title"].as_str().unwrap_or_default(),
                )?;
            }
        }
    }
    Ok(json!({}))
}

pub fn register(store: &Store, title: &str) -> Result<Value> {
    let native = identity()?;
    let session = AgentSession {
        provider: native.provider,
        session_id: native.id,
        source: "desktop".into(),
        cwd: env::current_dir()?.to_string_lossy().into_owned(),
        log_path: None,
        summary: None,
    };
    store.register_session(&session, &native.scope, title)?;
    Ok(json!({"session":session,"hostScope":native.scope}))
}

pub fn serve(store: &Store) -> Result<Value> {
    #[cfg(unix)]
    {
        antigravity::serve(store)
    }
    #[cfg(not(unix))]
    {
        let _ = store;
        Err(Error::invalid("Sidecar 需要 Unix Socket"))
    }
}

fn discovered(store: &Store, provider: &str) -> Result<Vec<Value>> {
    match provider {
        #[cfg(unix)]
        "claude" => claude::list(),
        #[cfg(unix)]
        "antigravity" => antigravity::list(store),
        "codex" => Ok(vec![]),
        _ => Err(Error::invalid("当前宿主不支持会话发现")),
    }
}

pub fn list(store: &Store, provider: &str) -> Result<Value> {
    let mut items = store.registered_sessions(provider)?;
    let (live, warning) = match discovered(store, provider) {
        Ok(live) => (live, None),
        Err(e) => (vec![], Some(e.to_string())),
    };
    let state = if store.revision()? == 0 {
        None
    } else {
        Some(store.read()?)
    };
    for binding in state
        .iter()
        .flat_map(|s| s.project.flows.iter())
        .filter_map(|flow| flow.main_agent.as_ref())
        .filter(|s| s.provider == provider)
    {
        if !items.iter().any(|v| v["sessionId"] == binding.session_id) {
            items.push(
                json!({"provider":provider,"sessionId":binding.session_id,"cwd":binding.cwd,
                "source":binding.source,"status":"unknown","title":binding.summary}),
            );
        }
    }
    for mut info in live {
        if let Some(index) = items
            .iter()
            .position(|v| v["sessionId"] == info["sessionId"])
        {
            let previous = items.remove(index);
            if previous["hostScope"].is_string() && previous["hostScope"] != info["hostScope"] {
                info["status"] = json!("scope_changed");
                info["available"] = json!(false);
            } else {
                for key in ["asUser", "lastSeen", "recent", "expiresAt"] {
                    if let Some(value) = previous.get(key) {
                        info[key] = value.clone();
                    }
                }
                for key in ["title", "cwd"] {
                    if info[key].as_str().unwrap_or_default().is_empty() {
                        info[key] = previous[key].clone();
                    }
                }
            }
        }
        items.push(info);
    }
    for item in &mut items {
        let local = item["cwd"].as_str().is_some_and(|dir| {
            !dir.is_empty()
                && state
                    .iter()
                    .flat_map(|s| s.config.bindings.iter())
                    .any(|b| {
                        Path::new(dir).starts_with(&b.directory) || b.directory.starts_with(dir)
                    })
        });
        item["inProject"] = json!(local || item["lastSeen"].is_number());
    }
    items.sort_by_key(|v| (v["inProject"] != true, v["available"] != true));
    Ok(json!({"provider":provider,"sessions":items,"warning":warning}))
}

pub fn inspect(store: &Store, provider: &str, id: &str) -> Result<Value> {
    list(store, provider)?["sessions"]
        .as_array_mut()
        .and_then(|items| items.drain(..).find(|v| v["sessionId"] == id))
        .ok_or_else(|| Error::invalid("未发现目标会话，请检查宿主或在原会话注册"))
}

pub fn doctor(store: &Store, provider: &str) -> Result<Value> {
    let settings = if store.revision()? == 0 {
        Default::default()
    } else {
        store
            .read()?
            .config
            .agents
            .remove(provider)
            .unwrap_or_default()
    };
    let sessions = list(store, provider)?;
    let live = sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["available"] == true)
        .count();
    let ready = sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["available"] == true && s["status"] == "idle")
        .count();
    let mut info = json!({"provider":provider,"enabled":settings.enabled,"liveSessions":live,
        "readySessions":ready,"busySessions":live-ready,
        "support":if provider=="codex"{"native"}else{"experimental"},
        "transport":match provider{"codex"=>"codex_queue","claude"=>"claude_socket","antigravity"=>"antigravity_sidecar",_=>"manual"},
        "warning":sessions["warning"],"automaticDelivery":ready>0 && settings.enabled,
        "wake":"unverified","responseMode":"skill","integration":setup::status(provider)?});
    info["desktopInstalled"] = json!(devflow_host::desktop_installed(provider));
    #[cfg(target_os = "macos")]
    {
        info["desktopVersion"] = json!(devflow_host::desktop_version(provider));
    }
    if provider == "codex" {
        let queue = crate::provider::queue_cli(&settings);
        info["automaticDelivery"] = json!(settings.enabled && queue.is_some());
        info["queue"] = json!(queue);
    }
    if store.revision()? > 0 {
        info["receipts"] = store.session_receipts(provider)?;
    }
    Ok(info)
}

pub fn authorize(store: &Store, id: &str, allow: bool) -> Result<Value> {
    let info = inspect(store, "antigravity", id)?;
    if allow && info["available"] != true {
        return Err(Error::invalid("请先连接 Sidecar 并确认目标环境"));
    }
    let scope = info["hostScope"].as_str().ok_or(Error::Stale)?;
    if allow {
        register_info(store, &info, scope)?;
    }
    store.authorize_user_message(id, scope, allow)?;
    Ok(json!({"sessionId":id,"asUser":allow}))
}

fn register_info(store: &Store, info: &Value, scope: &str) -> Result<()> {
    let session: AgentSession = serde_json::from_value(info.clone())?;
    store.register_session(&session, scope, info["title"].as_str().unwrap_or_default())
}

pub fn notify_review(store: &mut Store, cli: &Path, run: &str) -> Result<Value> {
    let id = store.request_review_notice(run)?;
    deliver(store, cli, &id)
}

pub fn redeliver(store: &Store, cli: &Path, id: &str) -> Result<Value> {
    store.request_redelivery(id)?;
    deliver(store, cli, id)
}

pub fn deliver(store: &Store, cli: &Path, id: &str) -> Result<Value> {
    let item = store.session_status(id)?;
    if item["status"] != "created" {
        return Ok(item);
    }
    let provider = item["provider"].as_str().ok_or(Error::Stale)?;
    let target = item["threadId"].as_str().ok_or(Error::Stale)?;
    let prompt = crate::delivery::instruction(store, cli, &item)?;
    let defer =
        |reason: &str| store.defer_session(id, &json!({"instruction":prompt,"warning":reason}));
    let settings = store
        .read()?
        .config
        .agents
        .remove(provider)
        .unwrap_or_default();
    if !settings.enabled {
        return defer("该提供商已停用，请检查项目组配置");
    }
    if provider == "codex" {
        return match crate::provider::queue_cli(&settings) {
            Some(tool) => crate::delivery::deliver(store, cli, id, &tool),
            None => defer("未检测到 Queue，请手动领取。如需 CLI 续接，请将总会话来源改为终端"),
        };
    }
    let info = match inspect(store, provider, target) {
        Ok(info) if info["available"] == true => info,
        Ok(info) if info["inbound"] == "refuse" => {
            return defer("Claude 已设置拒收，请核对目标会话权限");
        }
        Ok(info) if info["inbound"] == "hold" => {
            return defer("Claude 已暂缓接收，可在原会话手动领取");
        }
        Ok(info) if info["status"] == "ambiguous" => {
            return defer("检测到多个同 ID 的 Claude 进程，请在目标会话手动领取");
        }
        Ok(info) if info["status"] == "scope_changed" => {
            return defer("宿主环境变化，请核对原绑定");
        }
        _ => return defer("原会话离线或未开启消息，等待连接或手动领取"),
    };
    let scope = info["hostScope"].as_str().ok_or(Error::Stale)?;
    if item["hostScope"] != "local" && item["hostScope"] != scope {
        return defer("原会话环境已变化");
    }
    let mut entry = info.clone();
    if entry["cwd"].as_str().unwrap_or_default().is_empty() {
        entry["cwd"] = item["session"]["cwd"].clone();
    }
    register_info(store, &entry, scope)?;
    let identity = SessionIdentity {
        provider: provider.into(),
        id: target.into(),
        scope: scope.into(),
    };
    store.pin_session_scope(id, &identity)?;
    if matches!(
        info["status"].as_str(),
        Some("busy" | "running" | "cancelling")
    ) {
        return defer("原会话忙碌，等待空闲");
    }
    let attempt = uuid::Uuid::new_v4().to_string();
    if !store.start_delivery_for(
        id,
        Some(&identity),
        &json!({"attempt":attempt,"instruction":prompt,"asUser":info["asUser"]==true}),
    )? {
        return defer("等待当前会话释放任务");
    }
    let result = match provider {
        #[cfg(unix)]
        "claude" => claude::notify(&identity, &prompt),
        #[cfg(unix)]
        "antigravity" => antigravity::notify(store, &item),
        _ => Err(Error::invalid("当前宿主无法投递")),
    };
    match result {
        Ok(details) => store.record_delivery_attempt(id, "waiting", &details, Some(&attempt)),
        Err(_) => store.record_delivery_attempt(
            id,
            "reconcile",
            &json!({"error":"未确认消息投递，请先核对原会话"}),
            Some(&attempt),
        ),
    }
}
