use devflow_core::Store;
use serde_json::Value;
use std::{fs, process::Command};
use tempfile::TempDir;

pub struct Cli(pub TempDir);

impl Cli {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub fn db(&self) -> Store {
        Store::open(&self.0.path().join("test.db")).unwrap()
    }

    pub fn input(&self, value: Value) -> String {
        let file = self.0.path().join("input.json");
        fs::write(&file, value.to_string()).unwrap();
        file.to_str().unwrap().into()
    }

    pub fn call(&self, args: &[&str], expected_error: Option<&str>) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_devflow"))
            .env("DEVFLOW_LANG", "zh-CN")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .arg("--db")
            .arg(self.0.path().join("test.db"))
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.success(),
            expected_error.is_none(),
            "{args:?} {error}"
        );
        if let Some(code) = expected_error {
            let response: Value = serde_json::from_str(&error).unwrap();
            assert_eq!(response["error"], code, "{args:?} {response}");
            response
        } else {
            serde_json::from_slice(&output.stdout).unwrap()
        }
    }

    pub fn run(&self, args: &[&str]) -> Value {
        self.call(args, None)
    }
}
