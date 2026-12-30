use std::time::{Duration, Instant};

use devflow_core::{Ownership, Result, Store};
use serde_json::Value;

// Discard entire sensitive lines, including quoted values, flags and proxy URLs.
fn sanitize(text: &str) -> String {
    if devflow_core::contains_credentials(text) {
        return "[已隐藏可能含凭据的输出]".into();
    }
    let mut cleaned: String = text.chars().filter(|c| !c.is_control()).take(600).collect();
    if text.chars().count() > 600 {
        cleaned.push('…');
    }
    cleaned
}

pub struct Logs {
    buffer: String,
    last_flush: Instant,
    pub last_error: Option<String>,
    private_key: bool,
    omitted: bool,
}

impl Logs {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
            last_flush: Instant::now(),
            last_error: None,
            private_key: false,
            omitted: false,
        }
    }

    pub fn line(&mut self, source: &str, text: &str) {
        for line in text.lines().filter(|s| !s.trim().is_empty()) {
            if line.contains("-----BEGIN") {
                self.private_key = true;
            }
            if self.private_key {
                if line.contains("-----END") {
                    self.private_key = false;
                }
                continue;
            }
            if self.omitted && !matches!(source, "error" | "stderr") {
                break;
            }
            let clean = sanitize(line);
            if matches!(source, "stderr" | "error") && !clean.starts_with("[已隐藏") {
                self.last_error = Some(clean.clone());
            }
            if self.buffer.len() + clean.len() > 3900 {
                self.omitted = true;
                continue;
            }
            self.buffer.push_str(&format!("[{source}] {clean}\n"));
        }
    }

    pub fn record(&mut self, provider: &str, event: &Value) {
        // Select only useful tool diagnostics. Never serialize prompts,
        // reasoning, raw session payloads or another copy of the final report.
        let kind = event["type"]
            .as_str()
            .or(event["event"].as_str())
            .unwrap_or_default();
        match (provider, kind) {
            (_, "error" | "turn.failed") => {
                if let Some(message) = event["message"]
                    .as_str()
                    .or(event["error"]["message"].as_str())
                {
                    self.line("error", message);
                }
            }
            ("codex", "item.started" | "item.completed") => {
                let item = &event["item"];
                if let Some(cmd) = item["command"].as_str() {
                    let exit = item["exit_code"]
                        .as_i64()
                        .map(|n| format!(" (exit {n})"))
                        .unwrap_or_default();
                    self.line("tool", &format!("{cmd}{exit}"));
                }
                if let Some(out) = item["aggregated_output"].as_str() {
                    self.line("stdout", out);
                }
            }
            ("claude", "assistant") => {
                if let Some(items) = event["message"]["content"].as_array() {
                    for tool in items.iter().filter(|t| t["type"] == "tool_use") {
                        if let Some(name) = tool["name"].as_str() {
                            self.line("tool", name);
                        }
                        if let Some(cmd) = tool["input"]["command"].as_str() {
                            self.line("tool", cmd);
                        }
                    }
                }
            }
            ("antigravity", "step_update") => {
                if let Some(name) = event["step"]["name"]
                    .as_str()
                    .or(event["step"]["type"].as_str())
                {
                    self.line("tool", name);
                }
            }
            _ => (),
        }
    }

    pub fn flush(
        &mut self,
        store: &mut Store,
        run: &str,
        owner: &Ownership,
        force: bool,
    ) -> Result<()> {
        if self.buffer.is_empty()
            || (!force && self.last_flush.elapsed() < Duration::from_millis(300))
        {
            return Ok(());
        }
        if self.omitted {
            self.buffer.push_str("[部分高频输出已省略]\n");
        }
        store.append_run_log(run, owner, self.buffer.trim_end())?;
        self.buffer.clear();
        self.omitted = false;
        self.last_flush = Instant::now();
        Ok(())
    }
}
