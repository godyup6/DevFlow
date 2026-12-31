mod agent;
mod author;
mod collaboration;
mod groups;
mod language;
mod mailbox;
mod monitor;
mod permission;
mod session;
mod swarm;

use std::{fs, path::PathBuf, process::ExitCode};

use clap::{Args, Parser, Subcommand};
use devflow_core::{
    Action, Decision, Error, Ownership, Platform, Project, Result, RunFilter, Scope, Start, Store,
    Target, default_database, prototype,
};
use serde_json::{Value, json};

const STATUSES: [&str; 10] = [
    "waiting",
    "queued",
    "claimed",
    "blocked",
    "review",
    "accepted",
    "rejected",
    "failed",
    "stale",
    "cancelled",
];

#[derive(Parser)]
#[command(version, about = "DevFlow 本地工作流。默认返回 JSON")]
struct Cli {
    /// 指定命令行语言（默认跟随环境设置）
    #[arg(long, global = true, value_parser = ["zh-CN", "en-US", "en", "zh"])]
    lang: Option<String>,
    /// 仅为本条命令指定项目组 ID
    #[arg(long, global = true)]
    project: Option<String>,
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    /// 使用紧凑的单行 JSON
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 总 Agent 权限审批与前台协助
    #[command(subcommand)]
    Permission(permission::PermissionCommand),
    /// 查看本地 Git 应用日志和恢复中断的操作
    #[command(subcommand)]
    Git(GitCommand),
    #[command(subcommand)]
    Project(ProjectCommand),
    #[command(subcommand)]
    Workflow(WorkflowCommand),
    /// 自动配置、启动 Swarm 并跟踪整棵工作流树
    #[command(subcommand)]
    Swarm(swarm::SwarmCommand),
    /// 按父任务方案创建、查询子工作流
    #[command(subcommand)]
    Subflow(author::SubflowCommand),
    /// 新建、配置和删除任务节点
    #[command(subcommand)]
    Node(author::NodeCommand),
    /// 添加和移除依赖
    #[command(subcommand)]
    Edge(author::EdgeCommand),
    /// 创建候选方案和编辑方案信息
    #[command(subcommand)]
    Plan(author::PlanCommand),
    /// 启动、重试、监听、验收、导出报告或取消运行
    #[command(subcommand)]
    Run(RunCommand),
    /// 领取、续租、报告进度、阻塞、交接、验收和关联代码
    #[command(subcommand)]
    Task(TaskCommand),
    /// 原会话收件箱、投递状态与回执
    #[command(subcommand)]
    Session(mailbox::SessionCommand),
    /// 配置和检测 Agent、主动执行任务及管理常驻监听
    #[command(subcommand)]
    Agent(agent::AgentCommand),
    /// 查看指定方案的内容修订
    PlanHistory {
        #[arg(long)]
        workflow: String,
        #[arg(long)]
        node: String,
        #[arg(long)]
        plan: String,
    },
}

#[derive(Subcommand)]
enum GitCommand {
    /// 从已验收的 Git 快照重建独立工作区
    RestoreWorkspace {
        #[arg(long)]
        run: String,
    },
    #[command(hide = true)]
    CleanAccepted {
        #[arg(long)]
        workflow: String,
    },
    /// 预览所有项目组的工作区清理，支持用 --project 限定项目组
    Worktrees {
        /// 仅清理预览中选定的项目，传入对应 token，可重复指定
        #[arg(long, value_delimiter = ',')]
        apply: Vec<String>,
    },
    /// 最近 20 次 Git 操作、预期提交及逐仓进度
    Status,
    /// 核对旧提交和新提交，继续上次中断的本地应用
    Resume {
        #[arg(long)]
        request_id: String,
    },
}

#[derive(Subcommand)]
enum ProjectCommand {
    #[command(flatten)]
    Groups(groups::Groups),
    /// 只读扫描本地工程与 Git 仓库，默认当前工作目录
    Scan {
        #[arg(long = "root", default_value = ".")]
        roots: Vec<PathBuf>,
        /// 额外的工程识别规则 JSON 数组，可与 --project 中的规则组合
        #[arg(long)]
        rules: Option<PathBuf>,
    },
    /// 从旧版 WebKit 或完整工程 JSON 首次迁移
    Import {
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// 读取完整工程、修订号和图片表
    Show,
    /// 获取迁移前的原始工程
    Backup,
    /// 保存完整工程，支持直接编辑 project show 输出中的 project
    Save {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        revision: u64,
    },
}

#[derive(Subcommand)]
enum WorkflowCommand {
    /// 查看 Swarm 执行实例、冻结的调度范围、额度和各任务的当前状态
    Instances {
        #[arg(long, alias = "workflow")]
        id: String,
        #[arg(long)]
        instance: Option<String>,
    },
    #[command(flatten)]
    Edit(Box<author::WorkflowEdits>),
    /// 查看各开发平台的节点状态、进度、阻塞原因和就绪列表
    Status {
        #[arg(long, alias = "workflow")]
        id: String,
        #[arg(long, value_delimiter = ',')]
        platform: Vec<Platform>,
    },
    /// 检查节点配置、依赖、工程目录和 Git 仓库绑定
    Doctor {
        #[arg(long, alias = "workflow")]
        id: String,
    },
    /// 调度就绪节点，Swarm 可同时调度同一开发端的多个节点
    Run {
        #[arg(long, alias = "workflow")]
        id: String,
        /// 最新发布编号。指定 --draft 时使用当前工程修订号
        #[arg(long)]
        revision: u64,
        #[arg(long)]
        draft: bool,
        #[command(flatten)]
        routing: agent::Routing,
        /// 默认全部开发端，多个平台用逗号分隔
        #[arg(long, value_delimiter = ',')]
        platform: Vec<Platform>,
        #[arg(long, default_value = "")]
        instruction: String,
        #[arg(long)]
        request_id: String,
    },
    /// 暂停新建、领取和验收后的自动调度
    Pause {
        #[arg(long, alias = "workflow")]
        id: String,
        #[arg(long, default_value = "手动暂停")]
        reason: String,
        #[arg(long)]
        request_id: String,
    },
    /// 恢复领取并重新检查等待调度的下游
    Resume {
        #[arg(long, alias = "workflow")]
        id: String,
        #[arg(long)]
        request_id: String,
    },
    /// 列出使用中的根工作流，--all 包括子工作流和归档
    List {
        #[arg(long)]
        all: bool,
    },
    /// 查看草稿
    Get {
        #[arg(long)]
        id: String,
    },
    /// 获取最近的实际发布快照，或指定的历史版本
    Latest {
        #[arg(long)]
        id: String,
        #[arg(long)]
        version: Option<u32>,
    },
    Versions {
        #[arg(long)]
        id: String,
    },
    Publish {
        #[arg(long)]
        id: String,
        #[arg(long)]
        revision: u64,
    },
}

#[derive(Subcommand)]
enum RunCommand {
    /// 启动任务。多个平台使用逗号分隔，同一批次原子创建
    Start {
        #[arg(long)]
        workflow: String,
        /// 最新发布编号。指定 --draft 时为工程修订号
        #[arg(long)]
        revision: u64,
        #[arg(long)]
        draft: bool,
        #[arg(long)]
        node: String,
        #[arg(long)]
        plan: String,
        #[arg(long, value_delimiter = ',', required = true)]
        platform: Vec<Platform>,
        #[command(flatten)]
        routing: agent::Routing,
        #[arg(long, default_value = "single")]
        scope: Scope,
        #[arg(long)]
        rerun: bool,
        #[arg(long, default_value = "")]
        instruction: String,
        #[arg(long)]
        request_id: String,
    },
    /// 默认列出待领取、执行中和待验收的任务
    List {
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        platform: Option<Platform>,
        /// 指定状态时可直接查询已结束的运行
        #[arg(long, value_parser = STATUSES)]
        status: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// 查看冻结输入、提交证据、当前工程修订号 projectRevision 和验收记录
    Get {
        #[arg(long)]
        run: String,
    },
    /// 查看跨会话交接摘要、已验收的上游改动和历次会话
    Context {
        #[arg(long)]
        run: String,
    },
    /// 读取调度、进度、结果和异常记录
    Logs {
        #[arg(long)]
        run: String,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// 按时间查看登记的原生会话与恢复命令
    Sessions {
        #[arg(long)]
        run: String,
    },
    /// 转派待领取任务，或用当前租约提交交接后转派
    Transfer(agent::TransferArgs),
    /// 在桌面端打开 Codex 或 Claude 会话，或创建交接对话
    Open {
        #[arg(long)]
        run: String,
        #[arg(long, default_value = "resume", value_parser = ["resume", "codex", "antigravity","claude"])]
        target: String,
        /// 恢复指定的会话事件，默认最近一次
        #[arg(long)]
        sequence: Option<u64>,
        /// 仅返回将打开的地址
        #[arg(long)]
        dry_run: bool,
    },
    /// 通过或退回待验收结果，同 task review
    Review(Review),
    /// 重新发起失败、退回或取消的运行。失败任务默认全新重试并回收旧工作区
    Retry {
        #[arg(long)]
        run: String,
        /// 在上次开发失败的 Git 隔离目录继续，保留未提交修改和依赖
        #[arg(long)]
        reuse_workspace: bool,
        /// 在绑定的桌面总会话接手，需明确指定其 ID
        #[arg(long)]
        main_session: Option<String>,
        /// 可指定当前工程修订号 projectRevision
        #[arg(long)]
        revision: Option<u64>,
        #[arg(long, default_value = "")]
        instruction: String,
        #[arg(long)]
        request_id: String,
    },
    /// 等待新事件、指定状态或运行结束，返回增量事件与最新序号
    Watch {
        #[arg(long)]
        run: String,
        #[arg(long)]
        after: Option<u64>,
        #[arg(long,value_parser=STATUSES)]
        until: Option<String>,
        /// 等待秒数，0 表示立即查询
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// 按运行与归档 ID 导出验收附件到新文件
    Artifact {
        #[arg(long)]
        run: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        output: PathBuf,
    },
    /// 输出 Markdown 运行报告，--output 可写入新文件
    Report {
        #[arg(long)]
        run: String,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    Events {
        #[arg(long)]
        run: String,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    Cancel {
        #[arg(long)]
        run: String,
        #[arg(long)]
        request_id: String,
    },
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("decision").required(true).args(["accept", "reject"])))]
struct Review {
    #[arg(long)]
    run: String,
    /// 目标已前进时，填写预览后复验过的目标提交，可重复
    #[arg(long)]
    verified_head: Vec<String>,
    /// 确认逐项验收通过，Git 工程将自动应用到本地目标分支
    #[arg(long)]
    accept: bool,
    /// 退回本次结果，须用 --note 填写原因
    #[arg(long)]
    reject: bool,
    /// 验收依据或退回原因，最多 1000 字符
    #[arg(long, default_value = "")]
    note: String,
    /// 通过 Git 验收时覆盖正式提交说明，最多 4096 字符
    #[arg(long, requires = "accept")]
    commit_message: Option<String>,
    /// 记录在执行历史中的验收人或 Agent 名称
    #[arg(long, default_value = "CLI")]
    reviewer: String,
    /// run get 返回的当前工程修订号 projectRevision
    #[arg(long)]
    revision: u64,
    #[arg(long)]
    request_id: String,
    /// 预览验收影响和后续调度
    #[arg(long)]
    dry_run: bool,
}

impl Review {
    fn execute(self, store: &mut Store) -> Result<Value> {
        let decision = Decision {
            run: self.run,
            revision: self.revision,
            accept: self.accept,
            note: self.note,
        };
        let receipt = store.review_with_message(
            &self.request_id,
            &decision,
            Some(&self.reviewer),
            self.dry_run,
            &self.verified_head,
            self.commit_message.as_deref(),
        );
        if receipt.is_err() {
            devflow_runner::coordination::schedule(store, &std::env::current_exe()?, false)?;
        }
        receipt
    }
}

#[derive(Args)]
struct Lease {
    #[arg(long)]
    attempt: String,
    #[arg(long)]
    generation: u64,
    #[arg(long)]
    request_id: String,
}

impl Lease {
    fn update(self, store: &mut Store, action: Action) -> Result<Value> {
        let owner = Ownership {
            attempt: self.attempt,
            generation: self.generation,
        };
        store.check_task_thread(&owner, devflow_runner::session::identity().ok().as_ref())?;
        store.task(&self.request_id, &owner, action)
    }
}

#[derive(Subcommand)]
enum TaskCommand {
    /// 暂停当前手动任务，申请协助
    Assist(permission::Request),
    /// 总会话领取已批准的前台工作
    AssistClaim(permission::Ticket),
    /// 前台代执行时续期（最多四小时）
    AssistHeartbeat {
        #[command(flatten)]
        ticket: permission::Ticket,
        /// 核对领取状态，仅在需要续期时更新心跳
        #[arg(long)]
        if_due: bool,
    },
    /// 提交代执行结果与证据
    AssistSubmit {
        #[command(flatten)]
        ticket: permission::Ticket,
        #[command(flatten)]
        input: permission::Input,
    },
    /// 使用新租约接管剩余开发工作
    Takeover(permission::Ticket),
    Claim {
        #[arg(long)]
        run: String,
        #[arg(long)]
        agent: String,
        /// 直属上级代领时填写原生子代理 ID
        #[arg(long)]
        on_behalf_of: Option<String>,
        #[command(flatten)]
        session: session::SessionArgs,
        #[arg(long)]
        request_id: String,
    },
    /// 按有效租约补录原生会话、日志位置和上下文摘要
    Session {
        #[command(flatten)]
        lease: Lease,
        #[command(flatten)]
        session: session::SessionArgs,
    },
    Heartbeat(Lease),
    /// 向直属上级汇报，或向同级任务发送接口变更
    Notify {
        #[command(flatten)]
        lease: Lease,
        #[arg(long,value_parser=["decision","conflict","interface","message"])]
        kind: String,
        #[arg(long)]
        note: String,
        #[arg(long)]
        to_run: Option<String>,
    },
    /// 记录执行进度，租约需另行续期
    Progress {
        #[command(flatten)]
        lease: Lease,
        #[arg(long, alias = "summary")]
        note: String,
        #[arg(long)]
        percent: Option<u8>,
    },
    /// 记录外部依赖并释放当前租约
    Block {
        #[command(flatten)]
        lease: Lease,
        #[arg(long)]
        reason: String,
    },
    /// 解除阻塞，重新开放领取
    Unblock {
        #[arg(long)]
        run: String,
        #[arg(long, default_value = "")]
        note: String,
        #[arg(long)]
        request_id: String,
    },
    /// 根据已验收报告关联源文件、关键行和只读快照
    LinkCode {
        #[arg(long)]
        run: String,
        /// 代码根目录，可重复。默认读取运行绑定的开发端与公共工程，未绑定时使用当前目录
        #[arg(long = "root")]
        roots: Vec<PathBuf>,
        #[arg(long)]
        revision: u64,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// 交接 JSON 需含 summary 和 next，示例见 run context 的 reportProtocol.handoff
    Handoff {
        #[command(flatten)]
        lease: Lease,
        #[arg(long)]
        input: PathBuf,
    },
    /// 提交交付报告，按 run context 的 reportProtocol 选择 evidence 或逐项 checks
    Submit {
        #[command(flatten)]
        lease: Lease,
        #[arg(long)]
        input: PathBuf,
    },
    /// 通过或退回待验收结果，支持 --dry-run 预览
    Review(Review),
}

fn execute(cli: Cli, english: bool) -> Result<Value> {
    if let Command::Project(ProjectCommand::Scan { roots, rules }) = &cli.command {
        let mut active_rules = Vec::new();
        if let Some(id) = cli.project.as_deref() {
            let path = match cli.db.as_ref() {
                Some(path) => path.clone(),
                None => default_database()?,
            };
            let group = Store::open(&path)?.group(Some(id))?;
            let config: devflow_core::ProjectConfig =
                serde_json::from_value(group["group"]["config"].clone())?;
            active_rules = config.scan_rules;
        }
        if let Some(path) = rules {
            active_rules.extend(serde_json::from_slice::<Vec<devflow_core::ScanRule>>(
                &fs::read(path)?,
            )?);
        }
        return Ok(serde_json::to_value(
            devflow_core::scan_projects_with_rules(roots, &active_rules)?,
        )?);
    }
    let path = match cli.db {
        Some(path) => path,
        None => default_database()?,
    };
    if let Command::Git(GitCommand::Worktrees { apply }) = &cli.command {
        return devflow_core::worktree_storage(&path, cli.project.as_deref(), apply);
    }
    if let Command::Git(GitCommand::CleanAccepted { workflow }) = &cli.command {
        return devflow_core::clean_after_acceptance(&path, workflow);
    }
    let mut store = Store::open(&path)?;
    if let Some(id) = &cli.project {
        store.select_group(id)?;
    }
    let submitting = matches!(&cli.command, Command::Task(TaskCommand::Submit { .. }));
    let schedule_coordination = !matches!(&cli.command,Command::Session(action) if !matches!(action,mailbox::SessionCommand::Reply{..}|mailbox::SessionCommand::Cancel{..}))
        && !matches!(
            &cli.command,
            Command::Permission(_)
                | Command::Task(TaskCommand::AssistHeartbeat { .. } | TaskCommand::AssistClaim(_))
                | Command::Agent(agent::AgentCommand::Recover)
                | Command::Swarm(swarm::SwarmCommand::Wake { .. })
        );
    let releases_lease = matches!(
        &cli.command,
        Command::Task(
            TaskCommand::Submit { .. } | TaskCommand::Handoff { .. } | TaskCommand::Block { .. }
        ) | Command::Run(RunCommand::Cancel { .. } | RunCommand::Transfer(_))
            | Command::Agent(agent::AgentCommand::Delegate(_))
    );
    let schedule = matches!(
        &cli.command,
        Command::Run(RunCommand::Start { .. } | RunCommand::Retry { .. } | RunCommand::Review(_))
            | Command::Task(TaskCommand::Review(_) | TaskCommand::Submit { .. })
            | Command::Git(GitCommand::Resume { .. })
            | Command::Workflow(WorkflowCommand::Run { .. } | WorkflowCommand::Resume { .. })
    );
    let assistance_receipt = matches!(
        &cli.command,
        Command::Permission(_)
            | Command::Session(
                mailbox::SessionCommand::Claim(_) | mailbox::SessionCommand::Get { .. }
            )
            | Command::Task(
                TaskCommand::Assist(_)
                    | TaskCommand::AssistHeartbeat { .. }
                    | TaskCommand::AssistClaim(_)
                    | TaskCommand::AssistSubmit { .. }
            )
    );
    let mut result = match cli.command {
        Command::Permission(action) => action.execute(&mut store)?,
        Command::Session(action) => action.execute(&mut store, english)?,
        Command::Swarm(action) => action.execute(&mut store, cli.project.is_some())?,
        Command::Git(GitCommand::Status) => store.git_status()?,
        Command::Git(GitCommand::Worktrees { .. } | GitCommand::CleanAccepted { .. }) => {
            unreachable!()
        }
        Command::Git(GitCommand::RestoreWorkspace { run }) => store.restore_worktree(&run)?,
        Command::Git(GitCommand::Resume { request_id }) => store.resume_git(&request_id)?,
        Command::Agent(action) => action.execute(&mut store, &path)?,
        Command::Node(action) => action.execute(&mut store)?,
        Command::Subflow(action) => action.execute(&mut store)?,
        Command::Edge(action) => action.execute(&mut store)?,
        Command::Plan(action) => action.execute(&mut store)?,
        Command::Run(action) => match action {
            RunCommand::Start {
                workflow,
                revision,
                draft,
                node,
                plan,
                platform,
                scope,
                rerun,
                instruction,
                routing,
                request_id,
            } => {
                let start = Start {
                    workflow,
                    revision,
                    draft,
                    scope,
                    rerun,
                    instruction,
                    execution: routing.optional(),
                    workflow_platforms: vec![],
                    targets: platform
                        .into_iter()
                        .map(|platform| Target {
                            node: node.clone(),
                            plan: plan.clone(),
                            platform,
                        })
                        .collect(),
                };
                let mut created = store.start_runs(&request_id, &start)?;
                if start.targets.len() == 1 {
                    created[0].take()
                } else {
                    created
                }
            }
            RunCommand::List {
                workflow,
                node,
                platform,
                status,
                all,
            } => json!(store.filter_runs(RunFilter {
                workflow: workflow.as_deref(),
                node: node.as_deref(),
                platform,
                status: status.as_deref(),
                all,
            })?),
            RunCommand::Get { run } => store.run(&run)?,
            RunCommand::Context { run } => store.run_context(&run)?,
            RunCommand::Logs { run, after } => {
                let (_, mut events) = store.run_history(&run, after)?;
                events.retain(|e| e["kind"] != "heartbeat");
                for e in &mut events {
                    e.as_object_mut().unwrap().remove("attempt");
                }
                json!(events)
            }
            RunCommand::Sessions { run } => store.run(&run)?["sessions"].take(),
            RunCommand::Transfer(args) => args.run(&mut store)?,
            RunCommand::Open {
                run,
                target,
                sequence,
                dry_run,
            } => devflow_runner::open_session(&store, &run, &target, sequence, dry_run)?,
            RunCommand::Review(review) => review.execute(&mut store)?,
            RunCommand::Retry {
                run,
                reuse_workspace,
                main_session,
                revision,
                instruction,
                request_id,
            } => store.retry_assigned(
                &request_id,
                &run,
                revision,
                &instruction,
                reuse_workspace,
                main_session.as_deref(),
            )?,
            RunCommand::Watch {
                run,
                after,
                until,
                timeout,
            } => monitor::watch(&store, &run, after, until.as_deref(), timeout)?,
            RunCommand::Report { run, output } => {
                monitor::report(&store, &run, output.as_deref(), english)?
            }
            RunCommand::Artifact { run, id, output } => {
                use std::io::Write;
                let (mime, bytes) = store.artifact(&run, &id)?;
                let mut file = fs::File::create_new(&output)?;
                if let Err(error) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
                    let _ = fs::remove_file(&output);
                    return Err(error.into());
                }
                json!({"run":run,"id":id,"mime":mime,"size":bytes.len(),"output":output})
            }
            RunCommand::Events { run, after } => json!(store.run_events(&run, after)?),
            RunCommand::Cancel { run, request_id } => store.cancel_run(&request_id, &run)?,
        },
        Command::Task(action) => match action {
            TaskCommand::Assist(request) => request.execute(&mut store)?,
            TaskCommand::AssistHeartbeat { ticket, if_due } => {
                let action = if if_due {
                    devflow_core::AssistanceAction::CheckHeartbeat
                } else {
                    devflow_core::AssistanceAction::Heartbeat
                };
                ticket.decide(&mut store, action)?
            }
            TaskCommand::AssistClaim(ticket) => {
                ticket.decide(&mut store, devflow_core::AssistanceAction::Claim)?
            }
            TaskCommand::AssistSubmit { ticket, input } => ticket.submit(&mut store, input)?,
            TaskCommand::Takeover(ticket) => {
                ticket.decide(&mut store, devflow_core::AssistanceAction::Takeover)?
            }
            TaskCommand::Claim {
                run,
                agent,
                on_behalf_of,
                session,
                request_id,
            } => {
                let inferred = if on_behalf_of.is_some() { "" } else { &agent };
                let session = session.resolve(inferred)?;
                let row = store.run(&run)?;
                if row["execution"]["mode"] == "session"
                    || store.session_status(&request_id).is_ok()
                {
                    let native = devflow_runner::session::identity()?;
                    let delivery = store.session_get(&request_id, native.clone())?;
                    if delivery["runId"] != run
                        || delivery["endedAt"].is_number()
                        || row["expired"] == true
                        || !session.as_ref().is_some_and(|s| {
                            s.provider == native.provider && s.session_id == native.id
                        })
                    {
                        return Err(Error::invalid("请核对接收请求的原生线程、运行和租约状态"));
                    }
                }
                store.claim_for(
                    &request_id,
                    &run,
                    &agent,
                    session.as_ref(),
                    on_behalf_of.as_deref(),
                )?
            }
            TaskCommand::Notify {
                lease,
                kind,
                note,
                to_run,
            } => lease.update(&mut store, Action::Notify { kind, note, to_run })?,
            TaskCommand::Session { lease, session } => {
                let session = session
                    .resolve("")?
                    .ok_or_else(|| Error::invalid("请指定原生会话信息"))?;
                lease.update(&mut store, Action::Session(session))?
            }
            TaskCommand::Heartbeat(lease) => lease.update(&mut store, Action::Heartbeat)?,
            TaskCommand::Progress {
                lease,
                note,
                percent,
            } => {
                let mut detail = json!({"summary":note});
                if let Some(percent) = percent {
                    detail["percent"] = json!(percent);
                }
                lease.update(&mut store, Action::Progress(detail))?
            }
            TaskCommand::Block { lease, reason } => {
                lease.update(&mut store, Action::Block(reason))?
            }
            TaskCommand::Unblock {
                run,
                note,
                request_id,
            } => store.unblock_run(&request_id, &run, &note)?,
            TaskCommand::LinkCode {
                run,
                roots,
                revision,
                request_id,
                dry_run,
            } => {
                let cwd = std::env::current_dir()?;
                let roots: Vec<_> = roots.into_iter().map(|p| cwd.join(p)).collect();
                store.link_code(&request_id, &run, revision, &roots, dry_run)?
            }
            TaskCommand::Handoff { lease, input } => lease.update(
                &mut store,
                Action::Handoff(serde_json::from_slice(&fs::read(input)?)?),
            )?,
            TaskCommand::Submit { lease, input } => lease.update(
                &mut store,
                Action::Submit(serde_json::from_slice(&fs::read(input)?)?),
            )?,
            TaskCommand::Review(review) => review.execute(&mut store)?,
        },
        Command::Project(action) => match action {
            ProjectCommand::Groups(groups) => groups.execute(&mut store)?,
            ProjectCommand::Scan { .. } => unreachable!("scan handled above"),
            ProjectCommand::Import { input } => {
                let raw = match input {
                    Some(path) => fs::read_to_string(path)?,
                    None => prototype()?.ok_or_else(|| Error::Missing("未找到旧版存档".into()))?,
                };
                json!({"revision":store.import(&raw)?})
            }
            ProjectCommand::Show => serde_json::to_value(store.read()?)?,
            ProjectCommand::Backup => serde_json::from_str(&store.backup()?)?,
            ProjectCommand::Save { input, revision } => {
                let mut value: Value = serde_json::from_slice(&fs::read(input)?)?;
                if value["project"].is_object() {
                    value = value["project"].take();
                }
                let project: Project = serde_json::from_value(value)?;
                json!({"revision":store.save(revision, project)?})
            }
        },
        Command::Workflow(action) => match action {
            WorkflowCommand::Edit(edit) => edit.execute(&mut store)?,
            WorkflowCommand::Status { id, platform } => store.workflow_status(&id, &platform)?,
            WorkflowCommand::Instances { id, instance } => {
                store.workflow_instances(&id, instance.as_deref())?
            }
            WorkflowCommand::Doctor { id } => store.workflow_doctor(&id)?,
            WorkflowCommand::Run {
                id,
                revision,
                draft,
                platform,
                instruction,
                routing,
                request_id,
            } => store.run_workflow_with(
                &request_id,
                &id,
                revision,
                draft,
                &platform,
                (&instruction, routing.optional()),
            )?,
            WorkflowCommand::Pause {
                id,
                reason,
                request_id,
            } => store.set_workflow_pause(&request_id, &id, Some(&reason))?,
            WorkflowCommand::Resume { id, request_id } => {
                store.set_workflow_pause(&request_id, &id, None)?
            }
            WorkflowCommand::List { all } => {
                let state = match store.read() {
                    Ok(state) => state,
                    Err(Error::Missing(_)) => {
                        return Ok(json!({"revision":store.revision()?,"workflows":[]}));
                    }
                    Err(error) => return Err(error),
                };
                let flows: Vec<_> = state
                    .project
                    .flows
                    .iter()
                    .map(|flow| &flow.draft)
                    .filter(|f| all || f.archived_at.is_none() && f.parent.is_none())
                    .map(|f| {
                        let mut entry = json!({
                            "id":f.id,"name":f.name,"type":f.kind,"nodes":f.nodes.len(),
                            "categoryId":f.category_id(),
                            "published":f.published,"archivedAt":f.archived_at,"enhancement":f.enhancement
                        });
                        if let Some(parent) = &f.parent {
                            entry["parent"] = json!(parent);
                        }
                        entry
                    })
                    .collect();
                json!({"revision":state.revision,"projectId":state.project.group_id,"workflows":flows})
            }
            WorkflowCommand::Get { id } => {
                let state = store.read()?;
                let flow = state
                    .project
                    .flows
                    .iter()
                    .find(|f| f.draft.id == id)
                    .ok_or_else(|| Error::Missing("工作流不存在".into()))?;
                json!({"revision":state.revision,"projectId":state.project.group_id,"workflow":flow,
                    "planning":flow.draft.planning(&state.config),"images":state.project.images})
            }
            WorkflowCommand::Latest { id, version } => store.release(&id, version)?,
            WorkflowCommand::Versions { id } => json!(store.versions(&id)?),
            WorkflowCommand::Publish { id, revision } => {
                serde_json::to_value(store.publish(&id, revision)?)?
            }
        },
        Command::PlanHistory {
            workflow,
            node,
            plan,
        } => json!(store.plan_history(&workflow, &node, &plan)?),
    };
    if assistance_receipt {
        if let Some(items) = result.as_array_mut() {
            for item in items {
                store.explain_assistance(item)?;
            }
        } else {
            store.explain_assistance(&mut result)?;
        }
    }
    if releases_lease && let Some(run) = result["run"].as_str() {
        devflow_runner::refill(&mut store, &std::env::current_exe()?, run);
    }
    if schedule {
        let cli = std::env::current_exe()?;
        devflow_runner::schedule_cleanup(&store, &cli, &result);
        if result["dryRun"] != true
            && let Some(run) = result["run"].as_str()
        {
            let _ = devflow_runner::send_run_notice(&store, &cli, run);
        }
        let mut launch =
            |created: &mut Value| devflow_runner::dispatch_pending(&mut store, &cli, created);
        if let Some(runs) = result.as_array_mut() {
            for run in runs {
                launch(run);
            }
        } else if let Some(runs) = result.get_mut("runs").and_then(Value::as_array_mut) {
            for run in runs {
                launch(run);
            }
        } else if result["resumed"].is_array() {
            devflow_runner::dispatch_resumed(&mut store, &cli, &mut result);
        } else if submitting {
            // A replay must still return the original submission receipt.
            if result["next"].is_object() {
                devflow_runner::dispatch_next(&mut store, &cli, &mut result.clone());
            } else if result["status"] == "queued" {
                launch(&mut result.clone());
            }
        } else if result["next"].is_object() {
            devflow_runner::dispatch_next(&mut store, &cli, &mut result);
        } else if result["dryRun"] != true {
            launch(&mut result);
        }
    }
    if schedule_coordination {
        devflow_runner::coordination::schedule(&store, &std::env::current_exe()?, false)?;
    }
    Ok(result)
}

fn main() -> ExitCode {
    let (cli, english) = language::parse();
    devflow_core::i18n::set_english(english);
    let compact = cli.json;
    let markdown = !compact
        && matches!(
            &cli.command,
            Command::Run(RunCommand::Report { output: None, .. })
        );
    match execute(cli, english) {
        Ok(value) => {
            if markdown {
                print!("{}", value["markdown"].as_str().unwrap_or_default());
            } else if compact {
                println!("{value}");
            } else {
                println!("{value:#}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!(
                "{}",
                json!({"error":error.code(),"message": if english { devflow_core::i18n::english_error(&error.to_string()) } else { error.to_string() }})
            );
            ExitCode::FAILURE
        }
    }
}
