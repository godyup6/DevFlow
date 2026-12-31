use crate::Lease;
use clap::{Args, Subcommand};
use devflow_core::{AssistanceAction, Error, Ownership, Result, Store};
use devflow_runner::session;
use serde_json::{Value, json};
use std::{
    env,
    fs::File,
    io::{self, Read},
    path::PathBuf,
};

#[derive(Args)]
pub struct Input {
    /// JSON 文件或 - 从标准输入读取
    #[arg(long, default_value = "-")]
    input: PathBuf,
}

impl Input {
    fn read(self) -> Result<Value> {
        let reader: Box<dyn Read> = if self.input.as_os_str() == "-" {
            Box::new(io::stdin())
        } else {
            Box::new(File::open(self.input)?)
        };
        let mut bytes = Vec::new();
        reader.take(131073).read_to_end(&mut bytes)?;
        if bytes.len() > 131072 {
            return Err(Error::invalid("输入过长"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

#[derive(Args)]
pub struct Request {
    #[arg(long)]
    run: String,
    #[command(flatten)]
    lease: Lease,
    #[command(flatten)]
    input: Input,
}

impl Request {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        let owner = Ownership {
            attempt: self.lease.attempt,
            generation: self.lease.generation,
        };
        store.check_task_thread(&owner, session::identity().ok().as_ref())?;
        let id = &self.lease.request_id;
        let item = store.request_assistance(
            id,
            &self.run,
            &owner,
            serde_json::from_value(self.input.read()?)?,
        )?;
        if item["status"] == "created" {
            session::deliver(store, &env::current_exe()?, id)?;
        }
        store.assistance_detail(id)
    }
}

#[derive(Args)]
pub struct Ticket {
    #[arg(long)]
    request_id: String,
}

impl Ticket {
    pub fn decide(self, store: &mut Store, action: AssistanceAction) -> Result<Value> {
        let item =
            store.decide_assistance(&self.request_id, Some(&session::identity()?), action)?;
        if item["status"] == "created" && item["replayed"] != true {
            let id = item["requestId"].as_str().ok_or(Error::Stale)?;
            session::deliver(store, &env::current_exe()?, id)?;
            return store.assistance_detail(id);
        }
        Ok(item)
    }
    pub fn submit(self, store: &mut Store, input: Input) -> Result<Value> {
        self.decide(
            store,
            AssistanceAction::Submit {
                report: input.read()?,
            },
        )
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Decision {
    Foreground,
    Remember,
    Network,
    Background,
    Reject,
}

// Older queued instructions still call "confirm". Never open a window or
// turn an Agent argument into a user decision. Desktop owns that interaction.
fn confirmation_status(store: &Store, ticket: Ticket) -> Result<Value> {
    let mut item = store.session_get(&ticket.request_id, session::identity()?)?;
    if item["kind"] != "permission" {
        return Err(Error::Stale);
    }
    store.explain_assistance(&mut item)?;
    Ok(json!({
        "requestId":ticket.request_id, "status":item["status"], "confirmed":false,
        "nextAction":item["nextAction"], "timing":item["timing"], "approvalSurface":"desktop"
    }))
}

#[derive(Subcommand)]
pub enum PermissionCommand {
    /// 按当前任务租约向总 Agent 申请协助
    Request(Request),
    /// 查看当前项目组的待办
    List {
        /// 仅查看本会话可处理的协助请求
        #[arg(long)]
        mine: bool,
    },
    Inspect(Ticket),
    /// 兼容旧调用，只返回审批状态，用户在桌面端处理
    Confirm {
        #[command(flatten)]
        ticket: Ticket,
        #[arg(long, value_enum, default_value = "foreground")]
        decision: Decision,
    },
    /// 前台遇到新权限需求时暂停并提交新的申请
    Extend {
        #[command(flatten)]
        ticket: Ticket,
        #[command(flatten)]
        input: Input,
    },
    /// 查看工作流已记住的前台授权
    Grants {
        #[arg(long)]
        workflow: String,
    },
    /// 在已签收的总会话批准前台代执行，或选择一次后台重试
    Approve {
        #[command(flatten)]
        ticket: Ticket,
        #[arg(long)]
        note: String,
        #[arg(long, conflicts_with = "network")]
        background: bool,
        /// 限工作流明确授权的隔离 Codex 任务
        #[arg(long)]
        network: bool,
    },
    Reject {
        #[command(flatten)]
        ticket: Ticket,
        #[arg(long)]
        note: String,
    },
    /// 交给 DevFlow 桌面用户裁定
    Escalate {
        #[command(flatten)]
        ticket: Ticket,
        #[arg(long)]
        note: String,
    },
}
impl PermissionCommand {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        store.expire_assistance()?;
        match self {
            Self::Request(request) => request.execute(store),
            Self::List { mine: false } => Ok(json!(store.assistance_list()?)),
            Self::List { mine: true } => {
                let actor = session::identity()?;
                let items = store
                    .session_inbox_for(Some(&actor))?
                    .into_iter()
                    .filter(|item| item["kind"] == "permission")
                    .map(|item| {
                        store.session_get(
                            item["requestId"].as_str().ok_or(Error::Stale)?,
                            actor.clone(),
                        )
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(json!(items))
            }
            Self::Inspect(ticket) => store.assistance_detail(&ticket.request_id),
            Self::Confirm { ticket, .. } => confirmation_status(store, ticket),
            Self::Extend { ticket, input } => ticket.decide(
                store,
                AssistanceAction::Extend {
                    permission: serde_json::from_value(input.read()?)?,
                },
            ),
            Self::Grants { workflow } => Ok(json!(store.assistance_grants(&workflow)?)),
            Self::Approve {
                ticket,
                note,
                background,
                network,
            } => {
                let action = if network {
                    AssistanceAction::Network { note }
                } else if background {
                    AssistanceAction::Background { note }
                } else {
                    AssistanceAction::Approve { note }
                };
                ticket.decide(store, action)
            }
            Self::Reject { ticket, note } => {
                ticket.decide(store, AssistanceAction::Reject { note })
            }
            Self::Escalate { ticket, note } => {
                ticket.decide(store, AssistanceAction::Escalate { note })
            }
        }
    }
}
