use std::{
    env,
    fs::File,
    io::{BufReader, Read},
    path::PathBuf,
};

use clap::Args;
use devflow_core::{AgentSession, Error, Result};
use serde_json::Value;

#[derive(Args, Default)]
pub struct SessionArgs {
    /// 原生会话所属应用。可从领取者名称推断
    #[arg(long, value_parser = ["codex", "antigravity", "claude", "custom"])]
    provider: Option<String>,
    /// 原生线程或对话 ID，独立于监听器 --session
    #[arg(long)]
    session_id: Option<String>,
    #[arg(long, value_parser = ["cli", "desktop"])]
    session_source: Option<String>,
    /// Agent 实际工作目录，默认使用当前目录
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// 本机执行日志。省略 --session-id 时从 JSON 或 JSONL 提取 ID
    #[arg(long)]
    log_path: Option<PathBuf>,
    /// 给后续会话的简短说明
    #[arg(long)]
    summary: Option<String>,
}

impl SessionArgs {
    pub fn coordinator(
        provider: Option<String>,
        session_id: Option<String>,
    ) -> Result<Option<AgentSession>> {
        Self {
            provider,
            session_id,
            ..Default::default()
        }
        .workflow()
    }

    pub fn workflow(self) -> Result<Option<AgentSession>> {
        let native = devflow_runner::session::native_id();
        let inferred = native.as_ref().map_or("", |s| s.0);
        let auto = self.provider.is_none() && self.session_id.is_none() && self.log_path.is_none();
        let session = self.resolve(inferred)?;
        if auto
            && session
                .as_ref()
                .is_some_and(|s| s.resume_command().is_err())
        {
            return Ok(None);
        }
        Ok(session)
    }

    pub fn resolve(self, agent: &str) -> Result<Option<AgentSession>> {
        let inferred = agent
            .split(['@', ':', '/', ' '])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let provider = self.provider.as_deref().unwrap_or(&inferred);
        let explicit = self.provider.is_some()
            || self.session_id.is_some()
            || self.log_path.is_some()
            || self.cwd.is_some()
            || self.session_source.is_some()
            || self.summary.is_some();
        let detected = self.session_id.is_none() && self.log_path.is_none();
        let session_id = if let Some(id) = self.session_id {
            id
        } else if let Some(path) = &self.log_path {
            read_session_id(path, provider)?
        } else if let Some((_, id)) =
            devflow_runner::session::native_id().filter(|(name, _)| *name == provider)
        {
            id
        } else if !explicit {
            return Ok(None);
        } else {
            return Err(Error::invalid("请指定 --session-id 或 --log-path"));
        };
        if !matches!(provider, "codex" | "antigravity" | "claude" | "custom") {
            return Err(Error::invalid(
                "请指定 --provider codex、claude、antigravity 或 custom",
            ));
        }
        let source = self.session_source.unwrap_or_else(|| {
            if detected
                && match provider {
                    "codex" => {
                        env::var("CODEX_INTERNAL_ORIGINATOR_OVERRIDE").as_deref()
                            == Ok("Codex Desktop")
                    }
                    "claude" => env::var_os("CLAUDE_CODE_MESSAGING_SOCKET").is_some(),
                    "antigravity" => env::var_os("ANTIGRAVITY_LS_ADDRESS").is_some(),
                    _ => false,
                }
            {
                "desktop".into()
            } else {
                "cli".into()
            }
        });
        let current = env::current_dir()?;
        let cwd = self
            .cwd
            .map_or_else(|| current.clone(), |p| current.join(p));
        Ok(Some(AgentSession {
            provider: provider.into(),
            session_id,
            source,
            cwd: cwd.to_string_lossy().into_owned(),
            log_path: self
                .log_path
                .map(|p| current.join(p).to_string_lossy().into_owned()),
            summary: self.summary,
        }))
    }
}

// Read only the structured header, never import the transcript into DevFlow.
fn read_session_id(path: &std::path::Path, provider: &str) -> Result<String> {
    let reader = BufReader::new(File::open(path)?.take(1024 * 1024));
    let records = serde_json::Deserializer::from_reader(reader).into_iter::<Value>();
    for record in records {
        let Ok(record) = record else { break };
        let id = match provider {
            "codex" if record["type"] == "thread.started" => record["thread_id"].as_str(),
            "custom" => record["sessionId"].as_str(),
            "claude" => record["session_id"].as_str(),
            "antigravity" if record["event"] == "result" => {
                record["result"]["conversation_id"].as_str()
            }
            "antigravity" => record["conversation_id"].as_str(),
            _ => None,
        };
        if let Some(id) = id {
            return Ok(id.to_owned());
        }
    }
    Err(Error::invalid(
        "日志开头未识别到会话 ID，请指定 --provider 和 --session-id",
    ))
}
