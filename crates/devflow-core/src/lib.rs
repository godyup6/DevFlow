pub mod author;
mod categories;
pub use categories::{CategoryChanges, WorkflowCategory};
pub mod code;
mod groups;
pub mod i18n;
pub use groups::{
    AgentConfig, CustomAdapter, GroupChange, ProjectConfig, ScanRule, scan_projects,
    scan_projects_with_rules,
};
#[cfg(target_os = "macos")]
mod legacy;
mod model;
mod platform;
pub use platform::Platform;
mod runs;
mod storage;
mod subflows;
pub use subflows::ParentPlan;
mod views;
#[cfg(target_os = "macos")]
pub use legacy::prototype;
#[cfg(not(target_os = "macos"))]
pub fn prototype() -> Result<Option<String>> {
    Ok(None)
}
pub use model::*;
pub use runs::*;
pub use storage::*;
pub use views::ProjectView;

use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    AssistanceInput(String),
    #[error("工作流已被其他进程更新，当前修订为 {actual}，请重新载入")]
    Conflict { actual: u64 },
    #[error("{0}")]
    Missing(String),
    #[error("任务正在执行或等待验收，请查看运行记录")]
    Occupied,
    #[error("原会话正被其他进程占用，请在会话释放后重试")]
    SessionBusy,
    #[error("Swarm 并发额度已满，等待空闲名额")]
    Capacity,
    #[error("领取已失效，请重新查询运行详情和领取代次")]
    LostLease,
    #[error("任务输入已变更，请按当前方案重新发起")]
    Stale,
    #[error("请求 ID 已用于其他操作或参数")]
    RequestMismatch,
    #[error("数据库错误 {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("数据格式错误 {0}")]
    Json(#[from] serde_json::Error),
    #[error("文件访问失败 {0}")]
    Io(#[from] std::io::Error),
}

impl Error {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) | Self::AssistanceInput(_) | Self::Json(_) => "invalid_input",
            Self::Conflict { .. } => "conflict",
            Self::Missing(_) => "not_found",
            Self::Occupied => "busy",
            Self::SessionBusy => "session_busy",
            Self::Capacity => "capacity",
            Self::LostLease => "lost_lease",
            Self::Stale => "stale_input",
            Self::RequestMismatch => "request_mismatch",
            Self::Sql(_) => "database_error",
            Self::Io(_) => "io_error",
        }
    }
}

pub fn default_database() -> Result<PathBuf> {
    Ok(devflow_host::data_directory()?.join("devflow.sqlite3"))
}
