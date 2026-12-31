use crate::{Error, Result};
use serde_json::{Value, json};

pub const REPORT_VERSION: u64 = 1;

#[derive(PartialEq)]
enum Completion {
    Evidence,
    EvidenceOrChecks,
    Checks,
}

fn completion(row: &Value) -> Completion {
    if row["phase"] == "verify" || row["acceptance"]["mode"] == "manual" {
        Completion::Checks
    } else if row["acceptance"].is_object() {
        Completion::EvidenceOrChecks
    } else {
        Completion::Evidence
    }
}

pub(super) fn evaluates_checks(row: &Value, report: &Value) -> bool {
    report["status"] == "completed"
        && match completion(row) {
            Completion::Evidence => false,
            Completion::EvidenceOrChecks => report.get("checks").is_some(),
            Completion::Checks => true,
        }
}

/// Describe the current phase without changing the frozen input or past reports.
pub(super) fn protocol(row: &Value) -> Value {
    let mut example = json!({
        "reportVersion":REPORT_VERSION,"status":"completed","summary":"填写实际结果","files":[]
    });
    let requirement = completion(row);
    let (completed, instructions) = match requirement {
        Completion::Checks => {
            let mut checks = Vec::new();
            for (index, name) in row["input"]["context"]["node"]["checks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .enumerate()
            {
                if name == "人工确认" {
                    checks.push(json!({"name":name,"status":"skipped","summary":"等待人工确认"}));
                    continue;
                }
                let mut check = json!({"name":name,"status":"passed","summary":"填写实际依据"});
                let kind = &row["acceptance"]["rules"][name]["evidence"];
                let extension = match kind.as_str() {
                    Some("screenshot") => Some("png"),
                    Some("log") => Some("log"),
                    Some("report") => Some("txt"),
                    _ => None,
                };
                if let Some(ext) = extension {
                    check["files"] = json!([format!("check-{}.{ext}", index + 1)]);
                }
                checks.push(check);
            }
            example["checks"] = Value::Array(checks);
            let rule = concat!(
                "completed 必须按冻结名称逐项提交 checks，每项一次。",
                "status 为 passed、failed 或 skipped，summary 写实际依据或原因。",
                "可加 command、exitCode、device、duration。通过项的退出码如有填写必须为 0。",
                "按规则将截图或文本附件写到 artifactDir，checks[].files 只填文件名。",
                "人工确认填 skipped。发现问题用 completed 和逐项 failed。独立验收时顶层 files 置空。"
            );
            ("checks", rule.to_owned())
        }
        Completion::Evidence | Completion::EvidenceOrChecks => {
            example["evidence"] = json!(["填写实际检查结果",{"command":"实际命令","exitCode":0,"log":"本机日志路径"}]);
            let rule = "evidence 为非空数组，可混用非空文本与含 summary、text、command 或 log 的对象，exitCode 为整数。";
            if requirement == Completion::EvidenceOrChecks {
                (
                    "evidenceOrChecks",
                    format!("completed 提交 evidence 或完整的逐项 checks。{rule}"),
                )
            } else {
                ("evidence", format!("completed 提交 evidence。{rule}"))
            }
        }
    };
    let mut protocol = json!({
        "reportVersion":REPORT_VERSION,"completed":completed,"example":example,
        "instructions":format!("使用 reportVersion={REPORT_VERSION}，填写 status 和非空 summary。files 每项含 path，可用 lines 和 oldLines 标注新旧行号，如 12-18,25。{instructions} 整次执行异常用 failed 并说明原因。环境阻塞时加 failureKind=environment 和 next 恢复条件。示例仅供格式参考，请使用真实结果。"),
        "failed":{"reportVersion":REPORT_VERSION,"status":"failed","summary":"具体原因与未完成项"},
        "handoff":{"reportVersion":REPORT_VERSION,"summary":"已完成的工作","next":"接手步骤"}
    });
    if crate::i18n::english() {
        crate::i18n::english_protocol(&mut protocol);
    }
    if row["input"]["gitManaged"] == true && row["phase"] != "verify" {
        let guidance = crate::i18n::agent_text(
            "Git 开发或返工有代码改动时，请在顶层 commitMessage 中按项目规范和目标分支近期提交风格概述实际改动，可附正文。省略运行 ID 和内部快照标签。",
        );
        protocol["instructions"] = json!(format!(
            "{} {guidance}",
            protocol["instructions"].as_str().unwrap()
        ));
    }
    protocol
}

pub(super) fn commit_message(value: &str, run: &str) -> Result<String> {
    let message = value.replace("\r\n", "\n");
    let message = message.trim();
    if message.is_empty()
        || message.encode_utf16().count() > 4096
        || message
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(Error::invalid(
            "commitMessage 应为非空提交说明，最多 4096 字符",
        ));
    }
    if message
        .lines()
        .next()
        .is_some_and(|title| title.contains(run))
    {
        return Err(Error::invalid("Git 提交标题请描述实际改动，省略运行 ID"));
    }
    Ok(message.to_owned())
}

fn filled(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

fn valid_lines(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.split(',').all(|range| {
            let mut ends = range.trim().split('-').map(|n| n.trim().parse::<u32>());
            let Some(Ok(start)) = ends.next() else {
                return false;
            };
            start > 0
                && ends.next().is_none_or(|n| n.is_ok_and(|end| end >= start))
                && ends.next().is_none()
        })
    })
}

fn validate_evidence(item: &Value, index: usize) -> Result<()> {
    if filled(item) {
        return Ok(());
    }
    let mut described = false;
    for key in ["summary", "text", "command", "log"] {
        if let Some(field) = item.get(key) {
            if !filled(field) {
                return Err(Error::invalid(format!(
                    "evidence[{index}].{key} 应为非空文本"
                )));
            }
            described = true;
        }
    }
    if !described {
        return Err(Error::invalid(format!(
            "evidence[{index}] 应为非空文本或含 summary、text、command 或 log 的证据对象"
        )));
    }
    if item.get("exitCode").is_some_and(|code| !code.is_i64()) {
        return Err(Error::invalid(format!(
            "evidence[{index}].exitCode 应为整数"
        )));
    }
    Ok(())
}

// Validate in place so evidence, extension fields and request identities round-trip unchanged.
pub(super) fn validate_fields(report: &Value) -> Result<()> {
    if report
        .get("reportVersion")
        .is_some_and(|v| v.as_u64() != Some(REPORT_VERSION))
    {
        return Err(Error::invalid(format!(
            "reportVersion 仅支持整数 {REPORT_VERSION}"
        )));
    }
    if !filled(&report["summary"]) {
        return Err(Error::invalid("summary 应为非空文本"));
    }
    if let Some(files) = report.get("files") {
        let files = files
            .as_array()
            .ok_or_else(|| Error::invalid("files 应为文件数组"))?;
        for (index, file) in files.iter().enumerate() {
            if !filled(&file["path"]) {
                return Err(Error::invalid(format!("files[{index}].path 应为非空路径")));
            }
            for key in ["lines", "oldLines"] {
                if file.get(key).is_some_and(|value| !valid_lines(value)) {
                    return Err(Error::invalid(format!(
                        "files[{index}].{key} 使用正整数或范围，例如 12-18,25"
                    )));
                }
            }
        }
    }
    if let Some(evidence) = report.get("evidence") {
        let items = evidence
            .as_array()
            .ok_or_else(|| Error::invalid("evidence 应为数组"))?;
        for (index, item) in items.iter().enumerate() {
            validate_evidence(item, index)?;
        }
    }
    Ok(())
}

pub(super) fn validate_handoff(report: &Value) -> Result<()> {
    validate_fields(report)?;
    if !filled(&report["next"]) {
        return Err(Error::invalid("交接时 next 应为非空文本"));
    }
    Ok(())
}

pub(super) fn validate_submission(row: &Value, report: &Value) -> Result<()> {
    validate_fields(report)?;
    super::recovery::validate_scenarios(report)?;
    if row["phase"] == "verify" && report["files"].as_array().is_some_and(|f| !f.is_empty()) {
        return Err(Error::invalid(
            "独立验收的 files 应为空数组，源码修改应交回开发 Agent",
        ));
    }
    if report["failureKind"] == "environment"
        && (report["status"] != "failed" || !filled(&report["next"]))
    {
        return Err(Error::invalid(
            "环境阻塞报告需填 status=failed 和 next 恢复条件",
        ));
    }
    match report["status"].as_str() {
        Some("failed") => return Ok(()),
        Some("completed") => {}
        _ => return Err(Error::invalid("status 应为 completed 或 failed")),
    }
    if row["input"]["gitManaged"] == true
        && row["phase"] != "verify"
        && let Some(message) = report.get("commitMessage")
    {
        commit_message(
            message.as_str().unwrap_or_default(),
            row["run"].as_str().ok_or(Error::Stale)?,
        )?;
    }
    if evaluates_checks(row, report) {
        // Attachment names are resolved before the frozen checks are evaluated.
        return Ok(());
    }
    // Legacy direct clients could omit evidence. Supervised CLI agents always required it.
    let legacy = report.get("reportVersion").is_none()
        && row["execution"]["mode"] != "cli"
        && report.get("evidence").is_none();
    if !legacy && report["evidence"].as_array().is_none_or(Vec::is_empty) {
        return Err(Error::invalid("evidence 缺少有效验收证据，请提交非空数组"));
    }
    Ok(())
}
