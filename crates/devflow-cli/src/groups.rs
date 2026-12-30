use clap::{Args, Subcommand};
use devflow_core::{GroupChange, Result, Store};
use serde_json::Value;
use std::{fs, path::PathBuf};

#[derive(Args)]
pub struct Write {
    #[arg(long)]
    revision: u64,
    #[arg(long)]
    request_id: String,
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
pub struct Target {
    #[arg(long)]
    id: String,
    #[command(flatten)]
    write: Write,
}

#[derive(Subcommand)]
pub enum Groups {
    /// 批量配置工作流组别和任务划分规则，--input 接收 JSON 文件或 - 标准输入
    Categories {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        input: PathBuf,
    },
    /// 列出项目组、当前项目组 ID 和修订号
    List {
        #[arg(long)]
        all: bool,
    },
    /// 查询指定或当前项目组的配置、有效角色及知识库
    Get {
        #[arg(long)]
        id: Option<String>,
    },
    /// 创建空项目组。--input 接收项目组配置 JSON
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        input: Option<PathBuf>,
        /// 同时切换桌面端到新项目组
        #[arg(long)]
        activate: bool,
        #[command(flatten)]
        write: Write,
    },
    /// 修改名称或合并配置 JSON，数组整组替换
    Update {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// 扫描工作目录，自动补全尚未配置且只有一个候选的开发平台
    Configure {
        #[command(flatten)]
        target: Target,
        /// 可重复指定，默认当前工作目录
        #[arg(long = "root", default_value = ".")]
        roots: Vec<PathBuf>,
    },
    /// 切换桌面当前项目组
    Switch(Target),
    /// 归档项目组，保留工作流和历史，停止在途任务
    Archive(Target),
    /// 恢复归档，同名时通过 --name 指定新名称
    Restore {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        name: Option<String>,
    },
}

fn config(path: Option<PathBuf>) -> Result<Option<Value>> {
    path.map(|path| Ok(serde_json::from_slice(&fs::read(path)?)?))
        .transpose()
}

impl Groups {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        let (write, change) = match self {
            Self::Categories { target, input } => {
                let changes = if input.as_os_str() == "-" {
                    serde_json::from_reader(std::io::stdin().lock())?
                } else {
                    serde_json::from_slice(&fs::read(input)?)?
                };
                (
                    target.write,
                    GroupChange::Categories {
                        id: target.id,
                        changes,
                    },
                )
            }
            Self::List { all } => {
                let mut list = store.groups()?;
                if !all && let Some(groups) = list["groups"].as_array_mut() {
                    groups.retain(|g| g["archivedAt"].is_null());
                }
                return Ok(list);
            }
            Self::Get { id } => return store.group(id.as_deref()),
            Self::Create {
                name,
                input,
                activate,
                write,
            } => (
                write,
                GroupChange::Create {
                    name,
                    config: config(input)?,
                    activate,
                },
            ),
            Self::Update {
                target,
                name,
                input,
            } => (
                target.write,
                GroupChange::Update {
                    id: target.id,
                    name,
                    config: config(input)?,
                },
            ),
            Self::Configure { target, roots } => {
                let cwd = std::env::current_dir()?;
                let roots = roots.into_iter().map(|root| cwd.join(root)).collect();
                (
                    target.write,
                    GroupChange::Configure {
                        id: target.id,
                        roots,
                    },
                )
            }
            Self::Switch(target) => (target.write, GroupChange::Switch { id: target.id }),
            Self::Archive(target) => (target.write, GroupChange::Archive { id: target.id }),
            Self::Restore { target, name } => (
                target.write,
                GroupChange::Restore {
                    id: target.id,
                    name,
                },
            ),
        };
        store.change_group(&write.request_id, write.revision, change, write.dry_run)
    }
}
