//! Localize diagnostics at the presentation boundary. Stored run data, error
//! codes and the strings used to validate workflow input stay locale independent.
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

static ENGLISH: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/en-US/errors.json"))
        .expect("invalid English error catalog")
});

// Match contextual prefixes before generic suffixes such as "{field}不能为空".
static TEMPLATES: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    let mut templates: Vec<_> = ENGLISH
        .iter()
        .filter(|(source, _)| source.contains('{'))
        .map(|(source, translated)| (source.as_str(), translated.as_str()))
        .collect();
    templates.sort_by_key(|(source, _)| std::cmp::Reverse(source.find('{')));
    templates
});

pub fn english_error(message: &str) -> String {
    translate_error(message, true)
}

fn translate_error(message: &str, nested: bool) -> String {
    if let Some(translated) = ENGLISH.get(message) {
        return translated.clone();
    }
    if message.is_ascii() {
        return message.to_owned();
    }
    for &(source, translated) in TEMPLATES.iter() {
        if let Some(text) = format_diagnostic(source, translated, message, nested) {
            return text;
        }
    }
    message.to_owned()
}

// Rust error messages have already been formatted by the time they reach
// the CLI or Tauri. Match a whole known template and copy its values verbatim.
fn format_diagnostic(
    source: &str,
    translated: &str,
    message: &str,
    nested: bool,
) -> Option<String> {
    let mut literals = source.split('{');
    let mut rest = message.strip_prefix(literals.next()?)?;
    let mut output = translated;
    let mut result = String::new();
    let mut slots = literals.peekable();
    while let Some(slot) = slots.next() {
        let (name, suffix) = slot.split_once('}')?;
        let value;
        if slots.peek().is_none() {
            value = rest.strip_suffix(suffix)?;
            rest = "";
        } else {
            (value, rest) = rest.split_once(suffix)?;
        }
        let (prefix, tail) = output.split_once(&format!("{{{name}}}"))?;
        result.push_str(prefix);
        if name == "e" && nested && source.starts_with("第 {} 项操作") {
            result.push_str(&translate_error(value, false));
        } else if name == "field" && source == "{field}不能为空" {
            result.push_str(ENGLISH.get(value).map_or(value, String::as_str));
        } else {
            result.push_str(value);
        }
        output = tail;
    }
    result.push_str(output);
    Some(result)
}

// The desktop and each CLI process have one presentation language. Pass it
// to DevFlow child processes explicitly, without modifying the user's shell.
static USE_ENGLISH: AtomicBool = AtomicBool::new(false);
static AGENT: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/en-US/agent.json"))
        .expect("invalid English agent catalog")
});

pub fn set_english(enabled: bool) {
    USE_ENGLISH.store(enabled, Ordering::Relaxed);
}

pub fn english() -> bool {
    USE_ENGLISH.load(Ordering::Relaxed)
}

pub fn locale() -> &'static str {
    if english() { "en-US" } else { "zh-CN" }
}

pub fn agent_text(source: &str) -> &str {
    if english() {
        AGENT.get(source).map_or(source, String::as_str)
    } else {
        source
    }
}

// This is the generated example in a claim receipt or handoff, never the run's
// actual report. Frozen check names are needed verbatim to submit results.
pub(crate) fn english_protocol(protocol: &mut Value) {
    let rule = match protocol["completed"].as_str() {
        Some("checks") => "checks",
        Some("evidenceOrChecks") => "evidenceOrChecks",
        Some("evidence") => "evidence",
        _ => return,
    };
    let instructions = format!(
        "Use reportVersion={}, status and a nonempty summary. Each files entry needs path. Use lines and oldLines for ranges such as 12-18,25. {} Report execution failures as failed with the cause. For environment blockers include failureKind=environment and next steps. Use actual results, never copy example data.",
        protocol["reportVersion"], AGENT[rule]
    );
    protocol["instructions"] = Value::String(instructions);
    let example = &mut protocol["example"];
    example["summary"] = "Actual result".into();
    if let Some(checks) = example["checks"].as_array_mut() {
        for check in checks {
            check["summary"] = if check["status"] == "skipped" {
                "Awaiting manual confirmation"
            } else {
                "Observed evidence"
            }
            .into();
        }
    }
    if example["evidence"].is_array() {
        example["evidence"] = serde_json::json!(["Observed result",{"command":"Actual command","exitCode":0,"log":"Local log path"}]);
    }
    protocol["failed"]["summary"] = "Cause and unfinished work".into();
    protocol["handoff"]["summary"] = "Completed steps".into();
    protocol["handoff"]["next"] = "Next steps".into();
}

#[cfg(test)]
mod protocol_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn translating_instructions_preserves_frozen_checks_and_attachment_names() {
        let mut protocol = json!({
            "reportVersion":1, "completed":"checks",
            "example":{"checks":[{"name":"人工确认","status":"skipped"},
                {"name":"Unit tests","status":"passed","files":["check-2.log"]}]}
        });
        english_protocol(&mut protocol);
        assert!(
            protocol["instructions"]
                .as_str()
                .unwrap()
                .contains("reportVersion=1")
        );
        let checks = &protocol["example"]["checks"];
        assert_eq!(checks[0]["name"], "人工确认");
        assert_eq!(checks[1]["name"], "Unit tests");
        assert_eq!(checks[1]["files"], json!(["check-2.log"]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_keep_user_data_and_only_translate_known_messages() {
        assert_eq!(english_error("工作流不存在"), "Workflow not found");
        assert_eq!(
            english_error("第 2 项操作：已有同名工作流「任务 {0}」"),
            "Operation 2: Workflow “任务 {0}” already exists"
        );
        assert_eq!(english_error("来自用户的说明"), "来自用户的说明");
        assert_eq!(
            english_error("节点名称不能为空"),
            "Task name cannot be empty"
        );
        assert_eq!(
            english_error("第 4 项操作：节点名称不能为空"),
            "Operation 4: Task name cannot be empty"
        );
    }
}
