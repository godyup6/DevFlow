use crate::session::SessionArgs;
use clap::{Args, Subcommand};
use devflow_core::{
    Error, Execution, Ownership, Result, Store, SwarmControl, SwarmEdit, SwarmLaunch,
};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Subcommand)]
pub enum SwarmCommand {
    /// 探测工作目录，或为目标、Agent 生成的任务图配置项目组并启动自动验收
    It(Box<It>),
    /// 在线总 Agent 登记或续期，避免与后台协调重复回复。传 0 主动离线
    Host {
        /// 当前宿主可以创建并跟踪原生子代理。续期时再次提供
        #[arg(long)]
        native: bool,
        #[arg(long, alias = "workflow")]
        id: String,
        #[arg(long, default_value_t=90,value_parser=clap::value_parser!(u32).range(0..=300))]
        ttl: u32,
        #[arg(long,value_parser=devflow_runner::PROVIDERS)]
        provider: Option<String>,
        #[arg(long)]
        session_id: Option<String>,
    },
    /// 立即重试该工作流的待处理协调，同一会话在线或占用时保留请求
    Wake {
        #[arg(long, alias = "workflow")]
        id: String,
        #[arg(long, hide = true)]
        scheduled: bool,
    },
    /// 持开发租约将当前任务拆分为子工作流，提交后自动开始执行
    Split(Planning),
    /// 使用拆分回执的 coordination 凭据调整直属子图
    Amend(Planning),
    /// 持开发租约为当前任务添加候选方案
    Candidate(Planning),
    /// 查看当前工作流及其子工作流的进度、阻塞与待处理项
    Status {
        #[arg(long, alias = "workflow")]
        id: String,
        /// 最多等待指定秒数，完成、暂停或需要处理时提前返回
        #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=300))]
        timeout: u64,
        /// 由已绑定的总会话在等待时同步登记在线
        #[arg(long)]
        keep_online: bool,
        /// 当前总会话支持原生子代理
        #[arg(long, requires = "keep_online")]
        native: bool,
    },
    /// 暂停整棵工作流树的调度，已领取任务可以提交
    Pause {
        #[command(flatten)]
        target: Control,
        #[arg(long)]
        reason: Option<String>,
    },
    /// 恢复整棵树的调度和待生效验收
    Resume(Control),
    /// 取消整棵树所有在途任务和等待调度的后续任务
    Cancel(Control),
}

#[derive(Args)]
pub struct Planning {
    #[arg(long)]
    attempt: String,
    #[arg(long)]
    generation: u64,
    #[arg(long)]
    revision: u64,
    #[arg(long)]
    request_id: String,
    #[arg(long)]
    input: PathBuf,
    #[arg(long)]
    dry_run: bool,
}

impl Planning {
    fn execute(self, store: &mut Store, kind: &str) -> Result<Value> {
        let input: Value = serde_json::from_slice(&fs::read(self.input)?)?;
        let edit: SwarmEdit = serde_json::from_value(json!({(kind):input}))?;
        let owner = Ownership {
            attempt: self.attempt,
            generation: self.generation,
        };
        let mut result =
            store.plan_swarm(&self.request_id, &owner, self.revision, edit, self.dry_run)?;
        let parent = result["run"].as_str().ok_or(Error::Stale)?.to_owned();
        if !self.dry_run
            && let Some(runs) = result.get_mut("runs").and_then(Value::as_array_mut)
        {
            let cli = env::current_exe()?;
            devflow_runner::refill(store, &cli, &parent);
            for run in runs {
                devflow_runner::dispatch_pending(store, &cli, run);
            }
        }
        Ok(result)
    }
}

#[derive(Args)]
pub struct Control {
    #[arg(long, alias = "workflow")]
    id: String,
    #[arg(long)]
    request_id: Option<String>,
}

#[derive(Args)]
pub struct It {
    /// Swarm 开发来源，smart、prefer-native、prefer-independent、native-only、independent-only 或 inherit
    #[arg(long)]
    source_policy: Option<devflow_core::SourceSetting>,
    /// 当前总 Agent 具备原生子代理能力，同时登记在线 90 秒
    #[arg(long, conflicts_with = "no_bind")]
    native: bool,
    /// 单项开发目标。与 --input 同用时作为全局指令
    goal: Option<String>,
    /// 工作流 JSON，节点可通过 subflow 嵌套子工作流，格式同 workflow generate
    #[arg(long)]
    input: Option<PathBuf>,
    /// 开发目录，可重复。默认当前目录，指定 --project 时默认使用已配置的绑定
    #[arg(long)]
    root: Vec<PathBuf>,
    #[arg(long)]
    revision: Option<u64>,
    /// 同一预览、提交及重试共用的唯一 ID
    #[arg(long)]
    request_id: Option<String>,
    #[arg(long)]
    dry_run: bool,
    #[arg(long,default_value="smart",value_parser=["smart","cli","listener","manual"])]
    mode: String,
    #[arg(long,value_parser=devflow_runner::PROVIDERS)]
    provider: Option<String>,
    /// 默认独立验收 Agent，节点上的显式策略优先
    #[arg(long)]
    reviewer: Option<String>,
    #[arg(long,default_value_t=2,value_parser=clap::value_parser!(u8).range(0..=5))]
    max_repairs: u8,
    /// 关闭发起会话的自动绑定
    #[arg(long,conflicts_with_all=["coordinator_provider","session_id"])]
    no_bind: bool,
    #[arg(long,value_parser=devflow_runner::PROVIDERS)]
    coordinator_provider: Option<String>,
    #[arg(long)]
    session_id: Option<String>,
}

fn request_id(id: Option<String>) -> String {
    id.unwrap_or_else(|| Uuid::new_v4().to_string())
}

impl It {
    fn execute(mut self, store: &mut Store, scoped: bool) -> Result<Value> {
        if self.root.is_empty() && !scoped {
            self.root.push(env::current_dir()?);
        }
        for path in &mut self.root {
            *path = std::path::absolute(&*path)?;
        }
        let instruction = self.goal.unwrap_or_default().trim().to_owned();
        let mut definition: devflow_core::author::Definition = if let Some(file) = self.input {
            serde_json::from_slice(&fs::read(file)?)?
        } else if instruction.is_empty() {
            return store.swarm_discovery(&self.root);
        } else {
            let name = instruction
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(40)
                .collect::<String>();
            serde_json::from_value(
                json!({"name":name,"nodes":[{"key":"task","name":name,"solution":instruction}]}),
            )?
        };
        if self.source_policy.is_some() {
            definition.config.source_policy = self.source_policy;
        }
        let inferred = !self.no_bind && self.session_id.is_none();
        let coordinator = if self.no_bind {
            None
        } else {
            SessionArgs::coordinator(self.coordinator_provider, self.session_id)?
        };
        let reviewer = self.reviewer.or_else(|| {
            self.provider
                .as_deref()
                .map(|p| devflow_runner::label(p).into())
        });
        let spec = SwarmLaunch {
            roots: self.root,
            definition,
            instruction,
            coordinator,
            native: self.native,
            reviewer,
            max_repairs: self.max_repairs,
            revision: self.revision,
            execution: Execution {
                mode: self.mode,
                provider: self.provider,
                session_policy: "new".into(),
                session_id: None,
            },
        };
        let mut result = store.launch_swarm_from_host(
            &request_id(self.request_id),
            spec,
            self.dry_run,
            inferred,
        )?;
        if !self.dry_run {
            let cli = env::current_exe()?;
            for run in result["runs"].as_array_mut().ok_or(Error::Stale)? {
                devflow_runner::dispatch_pending(store, &cli, run);
            }
        }
        Ok(result)
    }
}

impl SwarmCommand {
    pub fn execute(self, store: &mut Store, scoped: bool) -> Result<Value> {
        let (target, action, reason) = match self {
            Self::It(input) => return input.execute(store, scoped),
            Self::Host {
                native,
                id,
                ttl,
                provider,
                session_id,
            } => {
                store.select_workflow_group(&id)?;
                let session = SessionArgs::coordinator(provider, session_id)?.ok_or_else(|| {
                    Error::invalid("请提供当前总 Agent 的 --provider 和 --session-id")
                })?;
                return store.swarm_host_capabilities(&id, &session, ttl, native);
            }
            Self::Wake { id, scheduled } => {
                return devflow_runner::coordination::drain(store, &id, scheduled);
            }
            Self::Split(input) => return input.execute(store, "split"),
            Self::Amend(input) => return input.execute(store, "amend"),
            Self::Candidate(input) => return input.execute(store, "candidate"),
            Self::Status {
                id,
                timeout,
                keep_online,
                native,
            } => {
                store.select_workflow_group(&id)?;
                let host =
                    if keep_online {
                        Some(SessionArgs::coordinator(None, None)?.ok_or_else(|| {
                            Error::invalid("请从目标原会话执行，宿主身份缺失或冲突")
                        })?)
                    } else {
                        None
                    };
                let deadline = Instant::now() + Duration::from_secs(timeout);
                let mut renew = Instant::now();
                loop {
                    if let Some(host) = &host
                        && Instant::now() >= renew
                    {
                        store.swarm_host_capabilities(&id, host, 90, native)?;
                        renew = Instant::now() + Duration::from_secs(45);
                    }
                    let report = store.swarm_status(&id)?;
                    if report["stage"] != "running" || Instant::now() >= deadline {
                        return Ok(report);
                    }
                    thread::sleep(
                        Duration::from_millis(750)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
            }
            Self::Pause { target, reason } => (target, SwarmControl::Pause, reason),
            Self::Resume(target) => (target, SwarmControl::Resume, None),
            Self::Cancel(target) => (target, SwarmControl::Cancel, None),
        };
        store.select_workflow_group(&target.id)?;
        let mut receipt = store.control_swarm(
            &request_id(target.request_id),
            &target.id,
            action,
            reason.as_deref(),
        )?;
        devflow_runner::dispatch_resumed(store, &env::current_exe()?, &mut receipt);
        Ok(receipt)
    }
}
