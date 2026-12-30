use std::{
    fmt::Write as _,
    fs,
    io::Write as _,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use devflow_core::{Result, Store};
use serde_json::{Value, json};

pub fn watch(
    store: &Store,
    run: &str,
    after: Option<u64>,
    until: Option<&str>,
    timeout: u64,
) -> Result<Value> {
    let started = Instant::now();
    let limit = Duration::from_secs(timeout);
    let mut sequence = store.run_sequence(run)?;
    let cursor = after.unwrap_or(sequence);
    let mut row = store.run(run)?;
    loop {
        let status = row["status"].as_str().unwrap_or_default();
        let terminal = matches!(
            status,
            "accepted" | "rejected" | "cancelled" | "stale" | "failed"
        );
        let changed = until.map_or(sequence > cursor, |expected| status == expected);
        if changed || terminal || started.elapsed() >= limit {
            let (latest, events) = store.run_history(run, cursor)?;
            if latest["sequence"] != sequence {
                sequence = latest["sequence"].as_u64().unwrap_or_default();
                row = latest;
                continue;
            }
            return Ok(
                json!({"run":run,"status":status,"sequence":sequence,"events":events,
                "phase":latest["phase"],"repairs":latest["repairs"],"autoPaused":latest["autoPaused"],
                "matched":changed,"terminal":terminal,"timedOut":!changed && !terminal,
                "workflowPaused":latest["workflowPaused"],"progress":latest["progress"],
                "blockReason":latest["blockReason"],"waitingForSubflow":latest["waitingForSubflow"],
                "review":latest["review"],"sessions":latest["sessions"]}),
            );
        }
        thread::sleep(Duration::from_millis(250).min(limit.saturating_sub(started.elapsed())));
        let current = store.run_sequence(run)?;
        if current != sequence {
            row = store.run(run)?;
            sequence = row["sequence"].as_u64().unwrap_or(current);
        }
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("—")
}

fn section(output: &mut String, title: &str, value: &Value) -> Result<()> {
    if let Some(message) = value.as_str() {
        if !message.trim().is_empty() {
            writeln!(output, "\n## {title}\n").unwrap();
            for line in message.lines() {
                writeln!(output, "> {line}").unwrap();
            }
        }
    } else if !value.is_null() && value.as_array().is_none_or(|items| !items.is_empty()) {
        let data = serde_json::to_string_pretty(value)?;
        writeln!(output, "\n## {title}\n").unwrap();
        for line in data.lines() {
            writeln!(output, "    {line}").unwrap();
        }
    }
    Ok(())
}

pub fn report(store: &Store, run: &str, path: Option<&Path>, english: bool) -> Result<Value> {
    let label = |source: &'static str| super::language::label(source, english);
    let (row, events) = store.run_history(run, 0)?;
    let input = &row["input"];
    let context = &input["context"];
    let mut out = format!(
        "# {} · {}\n\n",
        text(&input["workflowName"]),
        text(&row["nodeName"])
    );
    writeln!(out, "- {}  `{run}`", label("运行 ID")).unwrap();
    writeln!(
        out,
        "- {}  {}\n- {}  {}\n- {}  {}\n- {}  {}",
        label("平台"),
        text(&row["platform"]),
        label("方案"),
        text(&row["planTitle"]),
        label("执行者"),
        text(&row["agent"]),
        label("状态"),
        text(&row["status"])
    )
    .unwrap();
    writeln!(
        out,
        "- {}  {} {}\n- {}  {}",
        label("来源"),
        text(&row["source"]),
        row["revision"],
        label("工程"),
        text(&input["project"])
    )
    .unwrap();
    let result = &row["result"];
    for (title, value) in [
        (
            "任务目标",
            context["node"]
                .get("goal")
                .unwrap_or(&context["node"]["name"]),
        ),
        ("需求说明", &context["node"]["requirements"]),
        ("参考资料", &context["node"]["materials"]),
        ("开发平台", &context["platforms"]),
        ("平台角色", &context["roles"]),
        ("节点开发范围", &context["node"]["targetRoles"]),
        ("本次工程绑定", &context["development"]["bindings"]),
        ("指定工程目录", &context["node"]["targetDirectories"]),
        ("方案修订", &context["plan"]["contentRevision"]),
        ("实现要求", &context["plan"]["description"]),
        ("执行说明", &input["instruction"]),
        ("验收项", &context["node"]["checks"]),
        ("项目或节点 Skill", &context["development"]["skills"]),
        ("验收策略", &row["acceptance"]),
        ("交付协议版本", &result["reportVersion"]),
        ("开发者", &result["developer"]),
        ("返工次数", &row["repairs"]),
        ("逐项自检", &result["checks"]),
        ("独立验收与附件", &result["verification"]),
        ("自动验收暂停原因", &row["autoPaused"]),
        ("最近交接", &row["handoff"]),
        ("执行分配", &row["execution"]),
        ("Agent 会话与日志", &row["sessions"]),
        ("委派", &row["delegation"]),
        ("进度", &row["progress"]),
        ("阻塞原因", &row["blockReason"]),
        ("实现摘要", &result["summary"]),
        ("Git 隔离工作区", &row["workspace"]),
        ("Git 方案快照与补丁", &result["git"]),
        ("关键代码与行号", &result["files"]),
        ("代码链接与快照", &row["codeLinks"]),
        ("验证证据", &result["evidence"]),
        ("后续事项", &result["next"]),
        ("验收结论", &row["review"]),
    ] {
        section(&mut out, label(title), value)?;
    }
    writeln!(out, "\n## {}\n", label("运行记录")).unwrap();
    for event in events {
        let kind = text(&event["kind"]);
        if kind == "heartbeat" {
            continue;
        }
        writeln!(
            out,
            "- #{} · {} · {} · {}",
            event["sequence"],
            event["createdAt"],
            kind,
            event["detail"]["reviewer"]
                .as_str()
                .unwrap_or_else(|| text(&event["agent"]))
        )
        .unwrap();
        if matches!(
            kind,
            "blocked"
                | "waiting"
                | "integrating"
                | "split"
                | "amended"
                | "replanned"
                | "delegated"
                | "notified"
                | "unblocked"
                | "progress"
                | "advanced"
                | "paused"
                | "workflow_paused"
                | "checks_failed"
                | "retried"
        ) {
            writeln!(out, "\n      {}\n", event["detail"]).unwrap();
        }
    }
    if let Some(path) = path {
        let mut file = fs::File::create_new(path)?;
        if let Err(error) = file.write_all(out.as_bytes()).and_then(|_| file.sync_all()) {
            let _ = fs::remove_file(path);
            return Err(error.into());
        }
        return Ok(json!({"run":run,"status":row["status"],"output":path}));
    }
    Ok(json!({"run":run,"status":row["status"],"markdown":out}))
}
