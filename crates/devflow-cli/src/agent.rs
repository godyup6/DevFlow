use std::{
    env,
    path::Path,
    process::{self, Stdio},
    thread,
    time::{Duration, Instant},
};

use clap::{Args, Subcommand};
use devflow_core::{Error, ListenerConfig, Platform, Result, Store};
use devflow_core::{Execution, GroupChange, Ownership, ProjectConfig, Transfer};
use serde_json::{Value, json};

#[derive(Args)]
pub struct Routing {
    /// 指定执行方式。创建任务时省略所有调度参数沿用普通队列
    #[arg(long,value_parser=["smart","cli","listener","manual","session"])]
    mode: Option<String>,
    #[arg(long,value_parser=devflow_runner::PROVIDERS)]
    provider: Option<String>,
    #[arg(long,value_parser=["smart","new","upstream","fixed","context"])]
    session_policy: Option<String>,
    /// 固定策略使用的原生会话 ID
    #[arg(long)]
    session_id: Option<String>,
}

impl Routing {
    pub fn optional(self) -> Option<Execution> {
        if self.mode.is_none()
            && self.provider.is_none()
            && self.session_policy.is_none()
            && self.session_id.is_none()
        {
            return None;
        }
        Some(self.request())
    }
    fn request(self) -> Execution {
        Execution {
            provider: self.provider,
            mode: self.mode.unwrap_or_else(|| "smart".into()),
            session_policy: self.session_policy.unwrap_or_else(|| "smart".into()),
            session_id: self.session_id,
        }
    }
}

#[derive(Args)]
pub struct Execute {
    #[arg(long)]
    run: String,
    #[command(flatten)]
    routing: Routing,
    /// 在前台等待本次 CLI 执行结束
    #[arg(long)]
    foreground: bool,
}

impl Execute {
    pub fn run(self, store: &mut Store, transfer: Option<Transfer>) -> Result<Value> {
        let row = store.run(&self.run)?;
        if let Some(id) = row["input"]["groupId"].as_str() {
            store.select_group(id)?;
        }
        devflow_runner::execute(
            store,
            &env::current_exe()?,
            &self.run,
            self.routing.request(),
            transfer,
            self.foreground,
        )
    }
}

#[derive(Args)]
pub struct TransferArgs {
    #[command(flatten)]
    execute: Execute,
    /// 已领取的任务需要当前租约和交接说明
    #[arg(long,requires_all=["generation","summary","next"])]
    attempt: Option<String>,
    #[arg(long, requires = "attempt")]
    generation: Option<u64>,
    #[arg(long, requires = "attempt")]
    summary: Option<String>,
    #[arg(long, requires = "attempt")]
    next: Option<String>,
}

impl TransferArgs {
    pub fn run(self, store: &mut Store) -> Result<Value> {
        let transfer = self.attempt.map(|attempt| Transfer {
            owner: Ownership {
                attempt,
                generation: self.generation.unwrap(),
            },
            summary: self.summary.unwrap(),
            next: self.next.unwrap(),
        });
        self.execute.run(store, transfer)
    }
}

#[derive(Subcommand)]
pub enum AgentCommand {
    /// 将已入队的 Swarm 任务委派给原生子代理或独立 Agent
    Delegate(Box<crate::collaboration::Delegate>),
    /// 读取当前工作流的持久化收件箱，也可等待新消息
    Inbox(crate::collaboration::Inbox),
    /// 确认消息，可同时回复
    Ack(crate::collaboration::Acknowledge),
    /// 显示当前项目组的 Agent 配置
    List,
    /// 检查 CLI 参数、桌面应用及原生续接能力
    Detect {
        #[arg(long,value_parser=devflow_runner::PROVIDERS)]
        provider: Option<String>,
    },
    /// 检查执行能力、工程绑定与常驻监听器状态
    Doctor {
        #[arg(long,value_parser=devflow_runner::PROVIDERS)]
        provider: Option<String>,
    },
    /// 设置当前项目组 CLI 绝对路径、超时或启用状态
    Configure {
        #[arg(long,value_parser=devflow_runner::PROVIDERS)]
        provider: String,
        #[arg(long)]
        path: Option<String>,
        /// 自定义 Agent 的协议配置文件，传入 JSON null 可重置
        #[arg(long)]
        adapter: Option<std::path::PathBuf>,
        #[arg(long)]
        timeout_seconds: Option<u64>,
        /// 允许本项目组的 Codex CLI 在隔离工作区内联网执行开发和验收
        #[arg(long,action=clap::ArgAction::Set)]
        task_network_access: Option<bool>,
        /// 总会话通知默认 failed,review。可加 intervention、accepted，attention 包含 review 和 intervention，off 关闭
        #[arg(long,value_delimiter=',',value_parser=["failed","review","intervention","accepted","attention","off"])]
        notifications: Option<Vec<String>>,
        #[arg(long,action=clap::ArgAction::Set)]
        enabled: Option<bool>,
        #[arg(long)]
        revision: u64,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// 调度指定任务，默认智能选择
    Execute(Execute),
    /// 恢复任务分配、自动验收与 Swarm 协调，可用 --project 限定项目组
    Recover,
    #[command(hide = true)]
    Worker {
        #[arg(long)]
        run: String,
        #[arg(long)]
        parent: Option<u32>,
    },
    /// 启动本机后台监听器，固定当前项目组，每次领取一项匹配任务
    Start {
        /// 项目组内唯一的监听器名
        #[arg(long)]
        name: String,
        /// 匹配任务指定的执行 Agent，如 Codex 或 "Claude Code"
        #[arg(long)]
        agent: String,
        /// 只领取此工作流的任务
        #[arg(long)]
        workflow: Option<String>,
        /// 限定平台，多个使用逗号分隔，默认所有开发端
        #[arg(long, value_delimiter = ',')]
        platform: Vec<Platform>,
        /// 同时接管租约已过期的任务
        #[arg(long)]
        include_expired: bool,
        /// 在前台运行，适用于由外部进程管理的监听器
        #[arg(long)]
        foreground: bool,
    },
    /// 查询项目组内的所有监听器或指定监听器
    Status {
        #[arg(long)]
        name: Option<String>,
    },
    /// 等待并接收监听器已领取的任务，返回可直接使用的租约
    Next {
        #[arg(long)]
        name: String,
        /// 当前 Agent 会话的唯一 ID，重试和后续接单时复用
        #[arg(long)]
        session: String,
        #[command(flatten)]
        conversation: crate::session::SessionArgs,
        /// 接手指定运行时校验 ID，避免误取另一项任务
        #[arg(long)]
        run: Option<String>,
        /// 最长等待秒数，0 表示立即返回，超时可继续调用
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// 停止接单，退回尚未交给会话的任务，已交付的任务可继续提交
    Stop {
        #[arg(long)]
        name: String,
    },
    #[command(hide = true)]
    Serve {
        #[arg(long)]
        instance: String,
    },
}

impl AgentCommand {
    pub fn execute(self, store: &mut Store, path: &Path) -> Result<Value> {
        match &self {
            Self::Recover => {
                return Ok(json!(devflow_runner::recover(
                    store,
                    &env::current_exe()?,
                    0
                )?));
            }
            Self::Worker { run, parent } => {
                let owner: Ownership = serde_json::from_reader(std::io::stdin().lock())?;
                if let Some(parent) = parent {
                    return devflow_runner::supervise(store, run, &owner, *parent);
                }
                return devflow_runner::work(store, run, &owner);
            }
            Self::Detect { provider } if store.revision()? == 0 => {
                return devflow_runner::inventory(
                    &ProjectConfig::default(),
                    provider.as_deref(),
                    true,
                );
            }
            _ => (),
        }
        if let Self::Execute(args) = self {
            return args.run(store, None);
        }
        // Pin waits and the child process even if the desktop switches groups.
        let group = store.group(None)?["group"]["id"]
            .as_str()
            .ok_or(Error::Stale)?
            .to_owned();
        store.select_group(&group)?;
        match self {
            Self::Delegate(args) => args.execute(store),
            Self::Inbox(args) => args.execute(store),
            Self::Ack(args) => args.execute(store),
            Self::Execute(_) | Self::Recover | Self::Worker { .. } => unreachable!(),
            Self::List | Self::Detect { .. } | Self::Doctor { .. } => {
                let settings: ProjectConfig =
                    serde_json::from_value(store.group(None)?["group"]["config"].clone())?;
                let provider = match &self {
                    Self::Detect { provider } | Self::Doctor { provider } => provider.as_deref(),
                    _ => None,
                };
                let agents =
                    devflow_runner::inventory(&settings, provider, !matches!(self, Self::List))?;
                if matches!(self, Self::Doctor { .. }) {
                    let directories: Vec<_> = settings
                        .bindings
                        .iter()
                        .map(|b| {
                            json!({"platform":b.platform,
                        "directory":b.directory,"available":b.directory.is_dir()})
                        })
                        .collect();
                    return Ok(
                        json!({"projectId":group,"agents":agents,"directories":directories,"listeners":store.listener_status(None)?}),
                    );
                }
                Ok(agents)
            }
            Self::Configure {
                provider,
                path,
                adapter,
                timeout_seconds,
                task_network_access,
                notifications,
                enabled,
                revision,
                request_id,
                dry_run,
            } => {
                let mut settings: ProjectConfig =
                    serde_json::from_value(store.group(None)?["group"]["config"].clone())?;
                let agent = settings.agents.entry(provider).or_default();
                if let Some(file) = adapter {
                    agent.adapter = serde_json::from_slice(&std::fs::read(file)?)?;
                }
                if let Some(path) = path {
                    agent.path = path;
                }
                if let Some(value) = timeout_seconds {
                    agent.timeout_seconds = value;
                }
                if let Some(mut events) = notifications {
                    if events == ["off"] {
                        events.clear();
                    }
                    agent.notifications = Some(events);
                }
                if let Some(value) = task_network_access {
                    agent.task_network_access = value;
                }
                if let Some(value) = enabled {
                    agent.enabled = value;
                }
                let change = GroupChange::Update {
                    id: group,
                    name: None,
                    config: Some(json!({"agents":settings.agents})),
                };
                store.change_group(&request_id, revision, change, dry_run)
            }
            Self::Start {
                name,
                agent,
                workflow,
                platform,
                include_expired,
                foreground,
            } => {
                let config = ListenerConfig {
                    agent,
                    workflow,
                    platforms: platform,
                    include_expired,
                };
                let registration = store.start_listener(&name, config)?;
                if !registration.created {
                    return store.listener_status(Some(&name));
                }
                let instance = registration.instance;
                if foreground {
                    return serve(store, &instance);
                }
                let result = launch(store, path, &group, &name, &instance);
                if let Err(error) = &result {
                    store.fail_listener(&instance, &error.to_string())?;
                }
                result
            }
            Self::Serve { instance } => serve(store, &instance),
            Self::Status { name } => store.listener_status(name.as_deref()),
            Self::Stop { name } => {
                let prior = store.listener_status(Some(&name))?;
                let result = store.stop_listener(&name)?;
                if prior["delivered"] == false
                    && let Some(run) = prior["run"].as_str()
                {
                    devflow_runner::refill(store, &env::current_exe()?, run);
                }
                Ok(result)
            }
            Self::Next {
                name,
                session,
                conversation,
                run,
                timeout,
            } => {
                let started = Instant::now();
                let limit = Duration::from_secs(timeout);
                let instance = store.listener_instance(&name)?;
                let listener = store.listener_status(Some(&name))?;
                let conversation = conversation
                    .resolve(listener["config"]["agent"].as_str().unwrap_or_default())?;
                loop {
                    if let Some(claim) = store.next_delivery_with_session(
                        &name,
                        &instance,
                        &session,
                        run.as_deref(),
                        conversation.as_ref(),
                    )? {
                        return Ok(claim);
                    }
                    let remaining = limit.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        return Ok(json!({"name":name,"projectId":group,"timedOut":true}));
                    }
                    thread::sleep(Duration::from_millis(500).min(remaining));
                }
            }
        }
    }
}

fn launch(store: &Store, path: &Path, group: &str, name: &str, instance: &str) -> Result<Value> {
    let mut command = devflow_host::background_command(env::current_exe()?);
    command
        .env("DEVFLOW_LANG", devflow_core::i18n::locale())
        .arg("--db")
        .arg(devflow_host::canonicalize(path)?)
        .args(["--project", group, "agent", "serve", "--instance", instance])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn()?;
    let started = Instant::now();
    loop {
        let status = store.listener_status(Some(name))?;
        if status["pid"] == child.id() {
            return Ok(status);
        }
        if child.try_wait()?.is_some() || started.elapsed() >= Duration::from_secs(10) {
            return Err(Error::invalid(
                status["reason"]
                    .as_str()
                    .unwrap_or("监听器启动失败，请使用 --foreground 查看错误"),
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn serve(store: &mut Store, instance: &str) -> Result<Value> {
    loop {
        match store.poll_listener(instance, process::id()) {
            Ok(true) => thread::sleep(Duration::from_secs(1)),
            Ok(false) => return Ok(json!({"status":"stopped"})),
            Err(error) => {
                store.fail_listener(instance, &error.to_string())?;
                return Err(error);
            }
        }
    }
}
