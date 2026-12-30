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

#[cfg(target_os = "macos")]
fn confirm(store: &mut Store, ticket: Ticket, decision: Decision) -> Result<Value> {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    let actor = session::identity()?;
    let item = store.confirmation_preview(&ticket.request_id, &actor)?;
    let payload = &item["payload"];
    let permission = &payload["permission"];
    let english = devflow_core::i18n::english();
    let tr = |zh: &'static str, en: &'static str| if english { en } else { zh };
    let label = match decision {
        Decision::Remember if payload["canRemember"] != true => {
            return Err(Error::invalid("此操作不支持工作流授权，请逐次确认"));
        }
        Decision::Foreground | Decision::Remember
            if payload["policy"]["scope"] == "background"
                || payload["requiresVerifier"] == true
                || (payload["networkDenied"] == true
                    && permission["capabilities"]
                        .as_array()
                        .is_some_and(|v| v.contains(&json!("network")))) =>
        {
            return Err(Error::invalid("请在 DevFlow 桌面端确认申请"));
        }
        Decision::Network if payload["canNetwork"] != true => {
            return Err(Error::invalid("当前申请不支持后台联网"));
        }
        Decision::Network => tr(
            "允许下一个后台进程完整联网",
            "Allow full network access for the next background process",
        ),
        Decision::Background => tr("按原权限重试", "Retry with existing permissions"),
        Decision::Remember => tr(
            "批准前台协助并记住本工作流的相同操作",
            "Approve foreground help and remember matching actions in this workflow",
        ),
        Decision::Foreground if payload["canTakeover"] == true => tr(
            "批准前台协助，允许接管剩余开发任务",
            "Approve foreground help including takeover of remaining work",
        ),
        Decision::Foreground => tr("批准本次前台协助", "Approve foreground help once"),
        Decision::Reject => tr("拒绝申请并停止任务", "Reject and stop the task"),
    };
    let purpose = match permission["networkScope"].as_str() {
        Some("local") => tr("本机通信", "Local connections"),
        Some("dependencies") => tr("依赖下载", "Dependency downloads"),
        Some("external") => tr("外网访问", "External access"),
        Some("upload") => tr("上传发布，仅本次", "Upload or publish once"),
        _ => tr("未指定", "Unspecified"),
    };
    let executor = if payload["phase"] == "verify" {
        payload["policy"]["verificationSession"]
            .get("sessionId")
            .unwrap_or(&item["threadId"])
    } else {
        &item["threadId"]
    };
    let scope = match payload["policy"]["scope"].as_str() {
        Some("action") => tr("单项操作", "Single action"),
        Some("background") => tr("仅后台重试", "Background retry only"),
        Some("task") if payload["canTakeover"] == true => {
            tr("整项开发任务", "Whole development task")
        }
        _ => tr("当前阶段", "Current stage"),
    };
    // JSON escapes line breaks in task data and preserves argument boundaries.
    let description = [
        format!(
            "{} · {} · {}",
            payload["nodeName"], payload["platform"], permission["operation"]
        ),
        format!("{}　{}", tr("原因", "Reason"), permission["reason"]),
        format!(
            "{}　{scope} · {}",
            tr("范围", "Scope"),
            permission["capabilities"]
        ),
        format!("{}　{purpose}", tr("联网用途", "Network use")),
        format!(
            "{}　{}",
            tr("目录", "Folder"),
            permission["workingDirectory"]
        ),
        format!("{}　{}", tr("命令", "Command"), permission["command"]),
        format!(
            "{}　{}",
            tr("预期产物", "Expected artifacts"),
            permission["expectedArtifacts"]
        ),
        format!("{}　{executor}", tr("执行会话", "Executor")),
        format!("{}　{}", tr("工作流", "Workflow"), item["workflow"]),
        format!("{}　{}", tr("申请", "Request"), item["requestId"]),
    ]
    .join("\n");
    if description.chars().count() > 1500 {
        return Err(Error::invalid("申请内容过长，请在 DevFlow 中核对"));
    }
    // Cancellation is the default button. No CLI input can provide the click.
    let later = tr("稍后处理", "Decide later");
    let cancel = tr("取消", "Cancel");
    let ok = tr("确认", "Confirm");
    let response = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(format!("DevFlow · {label}"))
        .set_description(description)
        .set_buttons(MessageButtons::YesNoCancelCustom(
            later.into(),
            cancel.into(),
            ok.into(),
        ))
        .show();
    if response != MessageDialogResult::Custom(ok.into()) {
        let status = store.session_status(&ticket.request_id)?;
        return Ok(
            json!({"requestId":ticket.request_id,"status":status["status"],"confirmed":false}),
        );
    }
    let note = label.to_owned();
    let action = match decision {
        Decision::Foreground => AssistanceAction::Approve { note },
        Decision::Remember => AssistanceAction::ApproveWorkflow { note },
        Decision::Network => AssistanceAction::Network { note },
        Decision::Background => AssistanceAction::Background { note },
        Decision::Reject => AssistanceAction::Reject { note },
    };
    let result = store.confirm_assistance(&item, &actor, action)?;
    if result["status"] == "created" {
        return session::deliver(store, &env::current_exe()?, &ticket.request_id);
    }
    Ok(result)
}

#[cfg(not(target_os = "macos"))]
fn confirm(_: &mut Store, _: Ticket, _: Decision) -> Result<Value> {
    Err(Error::invalid("请在 DevFlow 桌面端确认申请"))
}

#[derive(Subcommand)]
pub enum PermissionCommand {
    /// 按当前任务租约向总 Agent 申请协助
    Request(Request),
    /// 查看当前项目组的待办
    List,
    Inspect(Ticket),
    /// 从原总会话打开系统确认框，用户确认后生效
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
            Self::List => Ok(json!(store.assistance_list()?)),
            Self::Inspect(ticket) => store.assistance_detail(&ticket.request_id),
            Self::Confirm { ticket, decision } => confirm(store, ticket, decision),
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
