use clap::{Args, Subcommand};
use devflow_core::{Error, Result, Store};
use devflow_runner::{composer, session};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Read},
    path::PathBuf,
};

#[derive(Args)]
pub struct Receipt {
    #[arg(long)]
    request_id: String,
    /// 可用时使用当前原生轮次 ID，领取和回复保持一致
    #[arg(long)]
    turn_id: Option<String>,
}

#[derive(Subcommand)]
pub enum SessionCommand {
    /// 查找当前项目可用的原生会话
    List {
        #[arg(long)]
        provider: String,
    },
    Inspect {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        session_id: String,
    },
    Doctor {
        #[arg(long)]
        provider: String,
    },
    /// 在原会话内登记当前宿主身份
    Register {
        #[arg(long, default_value = "")]
        title: String,
    },
    /// 配置或移除本地 Skill 和宿主集成
    Setup {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        remove: bool,
        /// 备份现有安装后更新 Skill，保留宿主集成设置
        #[arg(long, conflicts_with = "remove")]
        update_skill: bool,
    },
    /// 仅对当前项目中的指定 Antigravity 会话设置用户消息权限
    Authorize {
        #[arg(long)]
        session_id: String,
        #[arg(long,action=clap::ArgAction::Set)]
        as_user: bool,
    },
    #[command(hide = true)]
    Sidecar,
    /// Claude SessionStart 注册，仅处理目录匹配的项目组
    Hook,
    /// 向工作流总 Agent 投递编排请求
    Send {
        #[arg(long)]
        workflow: String,
        #[arg(long)]
        revision: u64,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        node: Vec<String>,
        /// 显式选择 CLI 续接，填写已绑定的 Codex 会话 ID
        #[arg(long)]
        cli_resume: Option<String>,
    },
    /// 向派发时绑定的桌面总会话补发一次待验收通知，已有通知则返回原回执
    NotifyReview {
        #[arg(long)]
        run: String,
    },
    /// 核对原会话后重新唤醒，沿用请求 ID
    Redeliver {
        #[arg(long)]
        request_id: String,
    },
    /// 当前线程待处理请求
    Inbox,
    Get {
        #[arg(long)]
        request_id: String,
    },
    /// 接收请求，开发和验收需继续领取任务租约
    Claim(Receipt),
    /// 标记编排或协调已开始
    Progress(Receipt),
    /// 编排或协调回执，--input 指定 JSON 文件或 - 从标准输入读取
    Reply {
        #[command(flatten)]
        receipt: Receipt,
        #[arg(long, default_value = "-")]
        input: PathBuf,
    },
    Status {
        #[arg(long)]
        request_id: String,
    },
    /// 取消投递，开发或验收请求将同时取消对应运行
    Cancel {
        #[arg(long)]
        request_id: String,
    },
}

impl SessionCommand {
    pub fn execute(self, store: &mut Store, english: bool) -> Result<Value> {
        match self {
            Self::List { provider } => session::list(store, &provider),
            Self::Inspect {
                provider,
                session_id,
            } => session::inspect(store, &provider, &session_id),
            Self::Doctor { provider } => session::doctor(store, &provider),
            Self::Register { title } => session::register(store, &title),
            Self::Setup {
                provider,
                remove,
                update_skill,
            } => {
                if update_skill {
                    return session::update_skill(&env::current_exe()?, &provider);
                }
                session::configure(store, &env::current_exe()?, &provider, remove)
            }
            Self::Authorize {
                session_id,
                as_user,
            } => session::authorize(store, &session_id, as_user),
            Self::Sidecar => session::serve(store),
            Self::Hook => {
                session::claude_hook(store, serde_json::from_reader(io::stdin().take(1048576))?)
            }
            Self::Send {
                workflow,
                revision,
                request_id,
                text,
                node,
                cli_resume,
            } => {
                if let Ok(prior) = store.session_status(&request_id) {
                    let request = store.session_get(
                        &request_id,
                        devflow_core::SessionIdentity {
                            provider: prior["provider"].as_str().ok_or(Error::Stale)?.into(),
                            id: prior["threadId"].as_str().ok_or(Error::Stale)?.into(),
                            scope: prior["hostScope"].as_str().ok_or(Error::Stale)?.into(),
                        },
                    )?;
                    if prior["kind"] != "compose"
                        || prior["workflow"] != workflow
                        || prior["revision"] != revision
                        || request["payload"]["text"] != text
                        || request["payload"]["context"]["selection"] != json!(node)
                        || cli_resume.as_ref().is_some_and(|id| {
                            prior["threadId"] != *id || prior["responseMode"] != "process"
                        })
                    {
                        return Err(Error::RequestMismatch);
                    }
                    if prior["responseMode"] == "process" && prior["status"] == "completed" {
                        return Ok(prior["result"].clone());
                    }
                    return Ok(prior);
                }
                let message: composer::Message = serde_json::from_value(
                    json!({"workflow":workflow,"requestId":request_id,
                   "locale":if english {"en-US"}else{"zh-CN"},"revision":revision,"agent":"main","cliResume":cli_resume,"text":text,"selection":node,"targets":[],
                   "mode":if node.is_empty(){"add"}else{"edit"}}),
                )?;
                message.register(store)?;
                composer::send(store, message)
            }
            Self::NotifyReview { run } => session::notify_review(store, &env::current_exe()?, &run),
            Self::Redeliver { request_id } => {
                session::redeliver(store, &env::current_exe()?, &request_id)
            }
            Self::Inbox => Ok(json!(store.session_inbox_for(Some(&session::identity()?))?)),
            Self::Get { request_id } => store.session_get(&request_id, session::identity()?),
            Self::Claim(r) => {
                let native = session::identity()?;
                let item = store.session_status(&r.request_id)?;
                if native.provider != "codex"
                    && item["provider"] == native.provider
                    && item["threadId"] == native.id
                    && item["hostScope"] == "local"
                    && item["status"] == "created"
                {
                    session::register(store, "")?;
                    store.pin_session_scope(&r.request_id, &native)?;
                }
                store.session_claim(&r.request_id, native, r.turn_id.as_deref())
            }
            Self::Progress(r) => {
                store.session_progress(&r.request_id, session::identity()?, r.turn_id.as_deref())
            }
            Self::Reply { receipt: r, input } => {
                let mut bytes = vec![];
                let data: Box<dyn Read> = if input.as_os_str() == "-" {
                    Box::new(io::stdin())
                } else {
                    Box::new(fs::File::open(input)?)
                };
                data.take(2_097_153).read_to_end(&mut bytes)?;
                if bytes.len() > 2_097_152 {
                    return Err(Error::invalid("回复超过 2 MiB"));
                }
                store.session_reply(
                    &r.request_id,
                    session::identity()?,
                    r.turn_id.as_deref(),
                    serde_json::from_slice(&bytes)?,
                )
            }
            Self::Status { request_id } => store.session_status(&request_id),
            Self::Cancel { request_id } => store.cancel_session(&request_id),
        }
    }
}
