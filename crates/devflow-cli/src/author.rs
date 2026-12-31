use std::{
    fs,
    path::{Path, PathBuf},
};

use clap::{Args, Subcommand};
use devflow_core::{
    Platform, Result, Store,
    author::{Change, Config, Definition, Edit},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

#[derive(Args)]
pub struct Write {
    /// workflow list 返回的工程修订号
    #[arg(long)]
    revision: u64,
    /// 同一次预览、提交和重试共用一个唯一请求 ID
    #[arg(long)]
    request_id: String,
    /// 在事务中预览修改及失效的运行，随后回滚
    #[arg(long)]
    dry_run: bool,
}

impl Write {
    fn execute(self, store: &mut Store, edit: Edit) -> Result<Value> {
        store.edit(self.revision, &self.request_id, edit, self.dry_run)
    }
}

#[derive(Args)]
pub struct Options {
    /// Git 工作树策略，isolated 按任务独立，shared 同一工作流同平台同仓串行共享
    #[arg(long, value_parser = ["isolated", "shared"])]
    worktree_mode: Option<String>,
    /// 根工作流允许的子工作流深度，默认 3
    #[arg(long)]
    max_subflow_depth: Option<u8>,
    /// 权限协助策略 JSON，字段 reviewer、scope、autoResume、remember、allowNetwork、allowDeviceTests、backgroundNetwork、foregroundNetwork
    #[arg(long, value_parser = parse_assistance)]
    assistance: Option<devflow_core::AssistancePolicy>,
    /// 增强模式，独立于手动、半自动和自动
    #[arg(long, value_parser=["normal","swarm"])]
    enhancement: Option<String>,
    /// Swarm 开发来源，smart、prefer-native、prefer-independent、native-only、independent-only 或 inherit
    #[arg(long)]
    source_policy: Option<devflow_core::SourceSetting>,
    /// Swarm 总并发，0 恢复项目组默认值
    #[arg(long)]
    max_concurrency: Option<u8>,
    /// Swarm 同一提供商并发，0 恢复项目组默认值
    #[arg(long)]
    max_per_provider: Option<u8>,
    /// 兼容原有工作流类型 business、technical
    #[arg(long = "type", value_parser = ["business", "technical"], conflicts_with = "category")]
    kind: Option<String>,
    /// 工作流组别 ID，见 project get 的 workflowCategories
    #[arg(long)]
    category: Option<String>,
    /// 单独设置任务划分规则，空字符串恢复沿用组别规则
    #[arg(long)]
    split_rule: Option<String>,
    #[arg(long,value_parser=["manual","semi","auto"])]
    mode: Option<String>,
    /// 按顺序指定开发目标 ID，例如 web,api,ios
    #[arg(long, value_delimiter = ',')]
    platforms: Option<Vec<Platform>>,
    /// 按开发目标顺序填写开发、仅参考或跳过，使用英文逗号分隔
    #[arg(long, value_delimiter = ',')]
    roles: Option<Vec<String>>,
}

fn parse_assistance(raw: &str) -> std::result::Result<devflow_core::AssistancePolicy, String> {
    serde_json::from_str(raw).map_err(|err| err.to_string())
}

impl Options {
    fn config(self, name: Option<String>) -> Config {
        Config {
            name,
            worktree_mode: self.worktree_mode,
            assistance: self.assistance,
            max_subflow_depth: self.max_subflow_depth,
            source_policy: self.source_policy,
            enhancement: self.enhancement.map(|mode| match mode.as_str() {
                "swarm" => devflow_core::Enhancement::Swarm,
                _ => devflow_core::Enhancement::Normal,
            }),
            max_concurrency: self.max_concurrency,
            max_per_provider: self.max_per_provider,
            kind: self.kind,
            category_id: self.category,
            split_rule: self.split_rule,
            mode: self.mode,
            platforms: self.platforms,
            roles: self.roles.map(|values| {
                values
                    .into_iter()
                    .map(|v| {
                        match v.trim() {
                            "develop" => "开发",
                            "reference" => "仅参考",
                            "skip" => "跳过",
                            role => role,
                        }
                        .to_owned()
                    })
                    .collect()
            }),
        }
    }
}

#[derive(Args)]
pub struct CreationSession {
    /// 跳过当前原生会话自动绑定
    #[arg(long)]
    no_bind: bool,
    #[command(flatten)]
    session: crate::session::SessionArgs,
}

impl CreationSession {
    fn create(self, definition: Definition) -> Result<Edit> {
        if !self.no_bind
            && let Some(session) = self.session.workflow()?
        {
            return Ok(Edit::GenerateBound {
                definition,
                session,
            });
        }
        Ok(Edit::Generate(definition))
    }
}

#[derive(Subcommand)]
pub enum WorkflowAgent {
    /// 查看工作流的总 Agent 会话
    Get {
        #[arg(long)]
        id: String,
    },
    /// 绑定或更换总 Agent，可自动识别 Codex、Claude Code 或 Antigravity 当前会话
    Bind {
        #[arg(long)]
        id: String,
        #[command(flatten)]
        session: crate::session::SessionArgs,
        #[command(flatten)]
        write: Write,
    },
    /// 解除绑定
    Unbind {
        #[arg(long)]
        id: String,
        #[command(flatten)]
        write: Write,
    },
}

impl WorkflowAgent {
    fn execute(self, store: &mut Store) -> Result<Value> {
        let (workflow, session, write) = match self {
            Self::Get { id } => {
                let state = store.read()?;
                let flow = state
                    .project
                    .flows
                    .iter()
                    .find(|f| f.draft.id == id)
                    .ok_or_else(|| devflow_core::Error::Missing("工作流不存在".into()))?;
                return Ok(
                    serde_json::json!({"workflow":id,"revision":state.revision,"mainAgent":flow.main_agent}),
                );
            }
            Self::Bind { id, session, write } => {
                let session = session.workflow()?.ok_or_else(|| {
                    devflow_core::Error::invalid("请指定 --provider 和 --session-id")
                })?;
                (id, Some(session), write)
            }
            Self::Unbind { id, write } => (id, None, write),
        };
        write.execute(
            store,
            Edit::Agent {
                workflow,
                session,
                config: None,
            },
        )
    }
}

#[derive(Subcommand)]
pub enum WorkflowEdits {
    /// 查看从指定工作流开始的完整子工作流层级
    Tree {
        #[arg(long, alias = "workflow")]
        id: String,
    },
    /// 管理工作流总 Agent
    Agent {
        #[command(subcommand)]
        command: WorkflowAgent,
    },
    /// 创建空白工作流。需要 --name，默认使用首个组别、手动模式和项目组开发目标
    Create {
        #[command(flatten)]
        binding: CreationSession,
        #[arg(long)]
        name: String,
        #[command(flatten)]
        options: Options,
        #[command(flatten)]
        write: Write,
    },
    /// 仅修改指定的工作流属性
    Update {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        options: Options,
        #[command(flatten)]
        write: Write,
    },
    /// 归档工作流并保留所有运行历史
    Archive {
        #[arg(long)]
        id: String,
        #[command(flatten)]
        write: Write,
    },
    /// 恢复归档，重名时用 --name 指定新名称
    Restore {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        write: Write,
    },
    /// 为当前草稿保存快照
    Snapshot {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[command(flatten)]
        write: Write,
    },
    /// 备份当前草稿并恢复指定快照
    RestoreSnapshot {
        #[arg(long)]
        id: String,
        #[arg(long)]
        snapshot: String,
        #[command(flatten)]
        write: Write,
    },
    /// 从含 name、nodes、依赖和候选方案的 JSON 创建完整草稿
    Generate {
        #[command(flatten)]
        binding: CreationSession,
        #[arg(long)]
        input: PathBuf,
        #[command(flatten)]
        write: Write,
    },
    /// 校验现有工作流或待生成的 JSON，列出待配置节点与受阻塞的下游
    Validate {
        #[arg(long, required_unless_present = "input", conflicts_with = "input")]
        id: Option<String>,
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// 查询编排回执，或比较草稿和最近发布版（未发布时以空白为基准）
    Diff {
        #[arg(
            long,
            required_unless_present = "request_id",
            conflicts_with = "request_id"
        )]
        id: Option<String>,
        #[arg(long, requires = "id")]
        version: Option<u32>,
        #[arg(long)]
        request_id: Option<String>,
    },
}

impl WorkflowEdits {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        match self {
            Self::Tree { id } => store.workflow_tree(&id),
            Self::Agent { command } => command.execute(store),
            Self::Create {
                binding,
                name,
                options,
                write,
            } => write.execute(
                store,
                binding.create(Definition::blank(options.config(Some(name))))?,
            ),
            Self::Update {
                id,
                name,
                options,
                write,
            } => write.execute(
                store,
                Edit::Modify {
                    workflow: id,
                    change: Change::Workflow(options.config(name)),
                },
            ),
            Self::Archive { id, write } => write.execute(store, Edit::Archive { workflow: id }),
            Self::Restore { id, name, write } => {
                write.execute(store, Edit::Restore { workflow: id, name })
            }
            Self::Snapshot { id, name, write } => {
                write.execute(store, Edit::Snapshot { workflow: id, name })
            }
            Self::RestoreSnapshot {
                id,
                snapshot,
                write,
            } => write.execute(
                store,
                Edit::RestoreSnapshot {
                    workflow: id,
                    snapshot,
                },
            ),
            Self::Generate {
                binding,
                input,
                write,
            } => write.execute(store, binding.create(read(&input)?)?),
            Self::Validate { id: Some(id), .. } => store.validate_workflow(&id),
            Self::Validate {
                input: Some(input), ..
            } => store.validate_definition(read(&input)?),
            Self::Diff {
                id: Some(id),
                version,
                ..
            } => store.workflow_diff(&id, version),
            Self::Diff {
                request_id: Some(id),
                ..
            } => store.edit_receipt(&id),
            _ => unreachable!("clap requires one selector"),
        }
    }
}

#[derive(Args)]
pub struct Target {
    #[arg(long)]
    workflow: String,
    #[command(flatten)]
    write: Write,
}

#[derive(Subcommand)]
pub enum SubflowCommand {
    /// 绑定到指定任务的具体方案。省略 --input 时创建空白子画布
    Create {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        node: String,
        #[arg(long)]
        plan: String,
        #[arg(long)]
        name: Option<String>,
        /// 使用 workflow generate 的 JSON，可省略平台、角色、类型和执行模式
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// 按父工作流、任务和方案筛选直接子工作流
    List {
        #[arg(long)]
        workflow: String,
        #[arg(long)]
        node: Option<String>,
        #[arg(long, requires = "node")]
        plan: Option<String>,
    },
}

impl SubflowCommand {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        match self {
            Self::Create {
                target,
                node,
                plan,
                name,
                input,
            } => {
                let mut definition = match input {
                    Some(path) => read(&path)?,
                    None => Definition::blank(Config::default()),
                };
                if name.is_some() {
                    definition.config.name = name;
                }
                let parent = devflow_core::ParentPlan {
                    workflow: target.workflow,
                    node,
                    plan,
                };
                target
                    .write
                    .execute(store, Edit::Subflow { parent, definition })
            }
            Self::List {
                workflow,
                node,
                plan,
            } => store.subflows(&workflow, node.as_deref(), plan.as_deref()),
        }
    }
}

impl Target {
    fn apply(self, store: &mut Store, change: Change) -> Result<Value> {
        self.write.execute(
            store,
            Edit::Modify {
                workflow: self.workflow,
                change,
            },
        )
    }
}

#[derive(Subcommand)]
pub enum NodeCommand {
    /// 按依赖顺序列出当前草稿可启动的节点与对应生效方案
    Ready {
        #[arg(long, alias = "id")]
        workflow: String,
        #[arg(long, value_delimiter = ',')]
        platform: Vec<Platform>,
    },
    /// 输入可含 name、solution、diagram、targetRoles、targetDirectories、taskNetwork、agent、checks、acceptance、skills、dependsOn 和 plans。省略输入创建空白节点
    Create {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// 更新 name、agent、checks、acceptance、skills、icon、taskNetwork（inherit/allow/deny），或用 solution 完成待配置节点
    Update {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        node: String,
        #[arg(long)]
        input: PathBuf,
    },
    /// 从草稿移除节点和相连的依赖，保留历史执行记录
    Delete {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        node: String,
    },
}

impl NodeCommand {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        match self {
            Self::Ready { workflow, platform } => {
                let mut result = store.workflow_status(&workflow, &platform)?;
                result.as_object_mut().unwrap().remove("nodes");
                Ok(result)
            }
            Self::Create { target, input } => {
                let input = input.as_deref().map(read).transpose()?.unwrap_or_default();
                target.apply(store, Change::AddNode(input))
            }
            Self::Update {
                target,
                node,
                input,
            } => target.apply(
                store,
                Change::UpdateNode {
                    node,
                    fields: read(&input)?,
                },
            ),
            Self::Delete { target, node } => target.apply(store, Change::DeleteNode(node)),
        }
    }
}

#[derive(Args)]
pub struct Endpoints {
    #[command(flatten)]
    target: Target,
    /// 上游节点 ID
    #[arg(long)]
    from: String,
    /// 下游节点 ID
    #[arg(long)]
    to: String,
}

#[derive(Subcommand)]
pub enum EdgeCommand {
    /// 增加依赖
    Connect(Endpoints),
    /// 删除依赖
    Disconnect(Endpoints),
}

impl EdgeCommand {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        let (target, change) = match self {
            Self::Connect(e) => (e.target, Change::Connect([e.from, e.to])),
            Self::Disconnect(e) => (e.target, Change::Disconnect([e.from, e.to])),
        };
        target.apply(store, change)
    }
}

#[derive(Subcommand)]
pub enum PlanCommand {
    /// 在本地目标分支生成恢复提交，只反做指定节点和平台的变更
    Rollback {
        /// 核对预览中的目标提交，多仓库按顺序重复传入
        #[arg(long)]
        expected_head: Vec<String>,
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        node: String,
        #[arg(long)]
        plan: String,
        #[arg(long)]
        platform: Platform,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// 创建候选方案，JSON 含 title、description，可选 note、base、agent、targets 和 diagram
    Create {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        node: String,
        #[arg(long)]
        input: PathBuf,
    },
    /// 修改指定方案的信息或 diagram 图示，保留方案 ID、生效状态和执行历史
    Update {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        node: String,
        #[arg(long)]
        plan: String,
        #[arg(long)]
        input: PathBuf,
    },
}

impl PlanCommand {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        match self {
            Self::Rollback {
                expected_head,
                target,
                node,
                plan,
                platform,
                note,
            } => store.rollback_plan(
                &target.write.request_id,
                &devflow_core::Rollback {
                    expected_heads: expected_head,
                    workflow: target.workflow,
                    node,
                    plan,
                    platform,
                    note,
                    revision: target.write.revision,
                },
                target.write.dry_run,
            ),
            Self::Create {
                target,
                node,
                input,
            } => target.apply(
                store,
                Change::AddPlan {
                    node,
                    input: read(&input)?,
                },
            ),
            Self::Update {
                target,
                node,
                plan,
                input,
            } => target.apply(
                store,
                Change::UpdatePlan {
                    node,
                    plan,
                    fields: read(&input)?,
                },
            ),
        }
    }
}
