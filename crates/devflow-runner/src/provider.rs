use devflow_core::{AgentConfig, CustomAdapter, Error, ProjectConfig, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub const PROVIDERS: [&str; 4] = ["codex", "claude", "antigravity", "custom"];

pub fn canonical(agent: &str) -> &'static str {
    match devflow_core::agent_key(agent).as_str() {
        "codex" => "codex",
        "claude" => "claude",
        "antigravity" => "antigravity",
        _ => "custom",
    }
}

pub fn label(provider: &str) -> &'static str {
    match provider {
        "codex" => "Codex",
        "claude" => "Claude Code",
        "antigravity" => "Antigravity",
        _ => "Custom",
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub provider: String,
    pub path: Option<PathBuf>,
    pub desktop: bool,
    pub cli: bool,
    pub resume: bool,
    pub fork: bool,
    pub version: Option<String>,
    pub remote: bool,
    pub queue: Option<QueueCli>,
    pub desktop_resume: bool,
    pub status: &'static str,
    pub reason: String,
}

pub(crate) use devflow_host::agent_command as command;

#[derive(Debug, Serialize, Clone, serde::Deserialize)]
pub struct QueueCli {
    pub path: PathBuf,
    pub version: Option<String>,
    pub resume: bool,
    pub remote: bool,
}

fn probe(path: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = command(path);
    let mut agent = devflow_host::ManagedChild::spawn(
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )?;
    let child = &mut agent.child;
    let output = child.stdout.take().unwrap();
    let (send, recv) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut help = String::new();
        let _ = output.take(256 * 1024).read_to_string(&mut help);
        let _ = send.send(help);
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return recv
                    .recv_timeout(Duration::from_millis(300))
                    .map_err(|_| Error::invalid("读取帮助超时"));
            }
            return Err(Error::invalid(format!("帮助命令退出异常 ({status})")));
        }
        if start.elapsed() > Duration::from_secs(4) {
            agent.stop();
            return Err(Error::invalid("CLI 能力探测超时"));
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn version(path: &Path) -> Option<String> {
    let output = probe(path, &["--version"]).ok()?;
    let version = output.split_whitespace().find(|word| {
        word.len() < 80
            && word.starts_with(|c: char| c.is_ascii_digit())
            && word.contains('.')
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
    })?;
    Some(version.to_string())
}

pub(crate) fn queue_cli(config: &AgentConfig) -> Option<QueueCli> {
    if !config.enabled {
        return None;
    }
    let mut paths = devflow_host::agent_paths("codex", &config.path);
    paths.sort_by_key(|path| !path.to_string_lossy().contains(".app/Contents/Resources/"));
    let mut best = None;
    for path in paths {
        let Ok(help) = probe(&path, &["queue", "--help"]) else {
            continue;
        };
        let supports = |flag: &str| {
            help.split_whitespace()
                .any(|word| word.trim_matches(['[', ']', ',']) == flag)
        };
        if !supports("--thread") || !supports("--message") {
            continue;
        }
        let resume = supports("--resume");
        if resume || best.is_none() {
            best = Some(QueueCli {
                version: version(&path),
                remote: probe(&path, &["exec", "--help"]).is_ok_and(|h| h.contains("--remote")),
                path,
                resume,
            });
        }
        if resume {
            break;
        }
    }
    best
}

pub fn detect(provider: &str, config: &AgentConfig) -> Result<Capabilities> {
    detect_for(provider, config, false, false)
}

pub(crate) fn detect_for(
    provider: &str,
    config: &AgentConfig,
    require_resume: bool,
    require_fork: bool,
) -> Result<Capabilities> {
    config.validate_for(provider)?;
    if !PROVIDERS.contains(&provider) {
        return Err(Error::invalid("未知 Agent"));
    }
    let desktop = provider != "custom" && devflow_host::desktop_installed(provider);
    let mut result = Capabilities {
        provider: provider.into(),
        path: None,
        desktop,
        cli: false,
        resume: false,
        fork: false,
        version: None,
        remote: false,
        queue: None,
        desktop_resume: desktop && provider == "codex",
        status: "missing",
        reason: "未找到可执行文件".into(),
    };
    if !config.enabled {
        result.status = "disabled";
        result.reason = "已停用 CLI".into();
        return Ok(result);
    }
    for path in devflow_host::agent_paths(provider, &config.path) {
        result.path = Some(path.clone());
        result.status = "limited";
        // Custom adapters implement DevFlow's stdin/stdout contract directly.
        if provider == "custom" {
            result.cli = true;
            result.resume = config
                .adapter
                .as_ref()
                .is_some_and(|a| !a.resume_args.is_empty());
        } else {
            let args: &[&str] = if provider == "codex" {
                &["exec", "--help"]
            } else {
                &["--help"]
            };
            let help = match probe(&path, args) {
                Ok(help) => help,
                Err(error) => {
                    result.reason = error.to_string();
                    continue;
                }
            };
            let required: &[&str] = match provider {
                "codex" => &["--json"],
                "claude" => &["--print", "--verbose", "--output-format", "stream-json"],
                _ => &["--input-format", "--output-format", "stream-json"],
            };
            result.resume = help.contains(match provider {
                "codex" => "resume",
                "claude" => "--resume",
                _ => "--conversation",
            });
            result.remote = provider == "codex" && help.contains("--remote");
            result.fork = provider == "codex"
                && help
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some("fork"));
            if provider == "claude" {
                result.desktop_resume = desktop && result.resume && help.contains("--desktop");
            }
            let missing: Vec<_> = required
                .iter()
                .filter(|opt| !help.contains(**opt))
                .copied()
                .collect();
            if !missing.is_empty() {
                result.reason = format!("CLI 缺少参数 {}", missing.join("、"));
                continue;
            }
            if require_resume && !result.resume || require_fork && !result.fork {
                result.reason = if require_fork {
                    "CLI 缺少原生会话分支能力"
                } else {
                    "CLI 缺少原生会话续接能力"
                }
                .into();
                continue;
            }
            result.cli = true;
        }
        result.status = "ready";
        result.reason = if provider == "custom" {
            "自定义可执行文件已就绪，运行时校验输出"
        } else {
            "支持非交互执行"
        }
        .into();
        break;
    }
    Ok(result)
}

pub fn inventory(config: &ProjectConfig, provider: Option<&str>, check: bool) -> Result<Value> {
    let mut rows = Vec::new();
    for id in PROVIDERS {
        if provider.is_some_and(|filter| filter != id) {
            continue;
        }
        let settings = config.agents.get(id).cloned().unwrap_or_default();
        let mut item = json!({"provider":id,"name":label(id),"config":settings});
        if check {
            let mut caps = detect(id, &settings)?;
            if id == "codex" {
                caps.queue = queue_cli(&settings);
                if caps.cli {
                    caps.version = caps.path.as_deref().and_then(version);
                }
            }
            item["capabilities"] = json!(caps);
        }
        rows.push(item);
    }
    Ok(json!(rows))
}

pub(crate) fn session_id<'a>(provider: &str, event: &'a Value) -> Option<&'a str> {
    match provider {
        "custom" => event["sessionId"].as_str(),
        "codex" if event["type"] == "thread.started" => event["thread_id"].as_str(),
        "claude" => event["session_id"].as_str(),
        "antigravity" => event["conversation_id"]
            .as_str()
            .or(event["result"]["conversation_id"].as_str()),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Invocation<'a> {
    Task(&'a Value),
    Plan,
    Fork,
}

// Resolve these paths only after prepare_workspace has replaced the original bindings.
fn codex_task(cmd: &mut Command, row: &Value) -> Result<()> {
    let route = &row["execution"];
    if route["sandbox"] != "workspace-write" {
        cmd.args(["--sandbox", "read-only"]);
        return Ok(());
    }
    let isolated = row["input"]["gitManaged"] == true;
    if isolated
        && (!row["workspace"]["bindings"].is_array()
            || row["workspace"]["bindings"] != row["input"]["context"]["development"]["bindings"]
            || row["workspace"]["attempt"] != row["attempt"])
    {
        return Err(Error::invalid("无法核对本次隔离工作区，请检查工程绑定"));
    }
    let cwd = super::working_directory(row)?;
    cmd.args(["--sandbox", "workspace-write", "--cd"]).arg(&cwd);
    let network = isolated && route["taskNetworkAccess"] == true;
    cmd.arg("-c")
        .arg(format!("sandbox_workspace_write.network_access={network}"));
    let bindings = row["input"]["context"]["development"]["bindings"]
        .as_array()
        .ok_or(Error::Stale)?;
    let mut dirs = vec![cwd];
    if let Some(cache) = row["buildCacheDir"].as_str() {
        let root = Path::new(cache);
        cmd.env("XDG_CACHE_HOME", root)
            .env("CLANG_MODULE_CACHE_PATH", root.join("clang"))
            .env("SWIFT_MODULECACHE_PATH", root.join("swift"));
    }
    for path in bindings
        .iter()
        .filter(|b| matches!(b["role"].as_str(), Some("开发" | "公共")))
        .map(|b| &b["directory"])
        .chain(row.get("artifactDir"))
        .chain(row.get("buildCacheDir"))
        .chain(
            row["environment"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e.get("cacheDir")),
        )
    {
        let dir = Path::new(path.as_str().ok_or(Error::Stale)?);
        if !dir.is_absolute() || !dir.is_dir() || devflow_host::canonicalize(dir)? != dir {
            return Err(Error::invalid(
                "任务写入目录已更换，请核对本次工程和产物目录",
            ));
        }
        if !dirs.iter().any(|root| dir.starts_with(root)) {
            cmd.arg("--add-dir").arg(dir);
            dirs.push(dir.to_owned());
        }
    }
    Ok(())
}

pub(crate) fn invocation(
    provider: &str,
    path: &Path,
    session: Option<&str>,
    prompt: String,
    adapter: Option<&CustomAdapter>,
    mode: Invocation<'_>,
) -> Result<(Command, String)> {
    if mode == Invocation::Fork && (provider != "codex" || session.is_none()) {
        return Err(Error::invalid("请指定要创建分支的 Codex 会话"));
    }
    let planning = !matches!(mode, Invocation::Task(_));
    let mut cmd = command(path);
    match provider {
        "codex" => {
            cmd.arg("exec");
            if let Invocation::Task(row) = mode {
                codex_task(&mut cmd, row)?;
            } else {
                cmd.args(["--sandbox", "read-only", "--skip-git-repo-check"]);
            }
            if let Some(id) = session {
                let action = if mode == Invocation::Fork {
                    "fork"
                } else {
                    "resume"
                };
                cmd.args([action, id]);
            }
            cmd.args(["--json", "-"]);
        }
        "claude" => {
            cmd.args(["--print", "--verbose", "--output-format", "stream-json"]);
            if planning {
                cmd.args(["--tools", ""]);
            }
            if let Some(id) = session {
                cmd.args(["--resume", id]);
            }
        }
        "antigravity" => {
            cmd.args([
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ]);
            if let Some(id) = session {
                cmd.args(["--conversation", id]);
            }
            return Ok((
                cmd,
                format!("{}\n", json!({"event":"user","message":{"content":prompt}})),
            ));
        }
        "custom" => {
            if let Some(adapter) = adapter {
                adapter.validate()?;
                cmd.args(&adapter.args);
                if let Some(id) = session {
                    cmd.args(
                        adapter
                            .resume_args
                            .iter()
                            .map(|arg| arg.replace("{sessionId}", id)),
                    );
                }
                for (key, source) in &adapter.env_from {
                    let value = std::env::var_os(source)
                        .ok_or_else(|| Error::invalid(format!("缺少环境变量 {source}")))?;
                    cmd.env(key, value);
                }
            }
        }
        _ => return Err(Error::invalid("未知 Agent")),
    }
    Ok((cmd, prompt))
}
