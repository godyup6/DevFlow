use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CustomAdapter {
    pub args: Vec<String>,
    pub env_from: BTreeMap<String, String>,
    pub input: String,
    pub output: String,
    pub resume_args: Vec<String>,
    pub success_codes: Vec<u8>,
}

impl Default for CustomAdapter {
    fn default() -> Self {
        Self {
            args: vec![],
            env_from: BTreeMap::new(),
            input: "prompt".into(),
            output: "report".into(),
            resume_args: vec![],
            success_codes: vec![0],
        }
    }
}

fn environment_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 256
        && bytes
            .next()
            .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
}

impl CustomAdapter {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.input.as_str(), "prompt" | "json")
            || !matches!(self.output.as_str(), "report" | "jsonl")
        {
            return Err(Error::invalid(
                "自定义 Agent 输入支持 prompt 或 json，输出支持 report 或 jsonl",
            ));
        }
        if self.args.len() + self.resume_args.len() > 128
            || self
                .args
                .iter()
                .chain(&self.resume_args)
                .any(|s| s.len() > 8192 || s.contains('\0'))
        {
            return Err(Error::invalid("自定义 Agent 参数无效或超出长度限制"));
        }
        if (!self.resume_args.is_empty()
            && !self.resume_args.iter().any(|s| s.contains("{sessionId}")))
            || self.args.iter().any(|s| s.contains("{sessionId}"))
        {
            return Err(Error::invalid(
                "请仅在 resumeArgs 中使用 {sessionId} 指定续接会话",
            ));
        }
        if self.env_from.len() > 64
            || self
                .env_from
                .iter()
                .any(|(key, source)| !environment_name(key) || !environment_name(source))
        {
            return Err(Error::invalid(
                "envFrom 需要填写目标和来源环境变量名，最多 64 项",
            ));
        }
        if self.success_codes.is_empty() || self.success_codes.len() > 256 {
            return Err(Error::invalid("successCodes 需要填写有效的成功退出码"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn invalid_adapter_protocols_fail_before_dispatch() {
        for bad in [
            json!({"input":"raw"}),
            json!({"output":"unknown"}),
            json!({"args":["a\u{0}b"]}),
            json!({"resumeArgs":["--resume"]}),
            json!({"args":["--id={sessionId}"]}),
            json!({"successCodes":[]}),
            json!({"envFrom":{"API_KEY":"invalid-name"}}),
        ] {
            let adapter: CustomAdapter = serde_json::from_value(bad).unwrap();
            assert!(adapter.validate().is_err());
        }
    }
}
