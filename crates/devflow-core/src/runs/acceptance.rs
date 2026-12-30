use super::{Decision, Platform, agent_key, event};
use crate::{Error, Node, ProjectConfig, Result, Store};
use rusqlite::{Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    mode: String,
    reviewer: Option<String>,
    #[serde(default)]
    max_repairs: u64,
    #[serde(default)]
    rules: BTreeMap<String, Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    required: Option<bool>,
    evidence: Option<String>,
}

impl Policy {
    fn required(&self, name: &str) -> bool {
        self.rules
            .get(name)
            .and_then(|r| r.required)
            .unwrap_or(true)
    }

    fn evidence(&self, name: &str) -> &str {
        self.rules
            .get(name)
            .and_then(|r| r.evidence.as_deref())
            .unwrap_or("text")
    }
}

pub(crate) fn validate_skills(names: &[String]) -> Result<()> {
    if names
        .iter()
        .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
    {
        return Err(Error::invalid("请每行填写一个有效 Skill 名称或路径"));
    }
    Ok(())
}

pub(crate) fn validate_node(node: &Node) -> Result<()> {
    if let Some(names) = node.extra.get("skills").filter(|v| !v.is_null()) {
        validate_skills(&Vec::<String>::deserialize(names)?)?;
    }
    let Some(value) = node.extra.get("acceptance").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let policy = Policy::deserialize(value)?;
    if !matches!(policy.mode.as_str(), "manual" | "agent" | "auto") || policy.max_repairs > 5 {
        return Err(Error::invalid(
            "验收模式应为 manual、agent 或 auto，自动返工上限为 0 至 5 次",
        ));
    }
    if policy.mode != "manual"
        && policy.reviewer.as_deref().is_none_or(|s| {
            s.trim().is_empty() || s.contains(['<', '>', '@']) || s.chars().any(char::is_control)
        })
    {
        return Err(Error::invalid("请指定独立验收 Agent"));
    }
    let mut seen = HashSet::new();
    if node
        .checks
        .iter()
        .any(|name| name.trim().is_empty() || !seen.insert(name))
        || policy.rules.keys().any(|name| {
            !seen.contains(name)
                || !matches!(
                    policy.evidence(name),
                    "text" | "screenshot" | "log" | "report"
                )
        })
    {
        return Err(Error::invalid("请核对验收项名称、重复项和证据类型"));
    }
    if !node.unconfigured && !node.checks.iter().any(|name| policy.required(name)) {
        return Err(Error::invalid("请至少保留一个必选验收项"));
    }
    Ok(())
}

pub(super) fn development(
    config: &ProjectConfig,
    platform: &Platform,
    platforms: &[Platform],
    roles: &Value,
    node: &Value,
) -> Value {
    if let Some(names) = node["skills"].as_array().filter(|names| !names.is_empty()) {
        let mut settings = config.clone();
        settings.skills = names
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        return settings.development(platform, platforms, roles, node);
    }
    config.development(platform, platforms, roles, node)
}

pub(super) fn require_reviewer(row: &Value, agent: &str) -> Result<()> {
    if row["phase"] == "verify"
        && agent_key(agent.split('@').next().unwrap_or_default())
            != agent_key(row["preferredAgent"].as_str().ok_or(Error::Stale)?)
    {
        return Err(Error::invalid("请使用节点指定的验收 Agent 领取"));
    }
    Ok(())
}

fn evaluate(row: &Value, report: &Value, policy: &Policy) -> Result<bool> {
    let expected = row["input"]["context"]["node"]["checks"]
        .as_array()
        .ok_or(Error::Stale)?;
    let checks = report["checks"].as_array().ok_or_else(|| {
        Error::invalid(format!(
            "checks 应为数组，需覆盖冻结验收项 {}",
            row["input"]["context"]["node"]["checks"]
        ))
    })?;
    let mut seen = HashSet::new();
    let mut passed = true;
    for (index, check) in checks.iter().enumerate() {
        let name = check["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| Error::invalid(format!("checks[{index}].name 应为非空文本")))?;
        if !expected.contains(&check["name"]) {
            return Err(Error::invalid(format!(
                "checks[{index}].name「{name}」不在冻结验收项中"
            )));
        }
        if !seen.insert(name) {
            return Err(Error::invalid(format!(
                "checks[{index}].name 重复提交「{name}」"
            )));
        }
        if check["summary"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
        {
            return Err(Error::invalid(format!(
                "checks[{index}].summary 请提供「{name}」的实际依据或跳过原因"
            )));
        }
        match check["status"].as_str() {
            Some("passed") => {
                let kind = policy.evidence(name);
                if check
                    .get("exitCode")
                    .is_some_and(|code| code.as_i64() != Some(0))
                {
                    return Err(Error::invalid(format!(
                        "checks[{index}].exitCode「{name}」通过项的退出码应为 0"
                    )));
                }
                if kind != "text"
                    && !check["files"].as_array().into_iter().flatten().any(|f| {
                        let mime = f["mime"].as_str().unwrap_or_default();
                        if kind == "screenshot" {
                            mime.starts_with("image/")
                        } else {
                            mime == "text/plain"
                        }
                    })
                {
                    return Err(Error::invalid(format!(
                        "checks[{index}].files「{name}」缺少 {kind} 类型附件"
                    )));
                }
            }
            Some("skipped") if name == "人工确认" => {}
            Some("failed" | "skipped") => passed &= !policy.required(name),
            _ => {
                return Err(Error::invalid(format!(
                    "checks[{index}].status「{name}」应为 passed、failed 或 skipped"
                )));
            }
        }
    }
    if seen.len() != expected.len() {
        let missing = expected
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| !seen.contains(name))
            .collect::<Vec<_>>()
            .join("、");
        return Err(Error::invalid(format!(
            "checks 缺少「{missing}」，未执行的可选项请填写 skipped 和原因"
        )));
    }
    Ok(passed)
}

pub(super) fn validate_submission(row: &Value, report: &Value) -> Result<()> {
    if super::report::evaluates_checks(row, report) {
        evaluate(row, report, &Policy::deserialize(&row["acceptance"])?)?;
    }
    Ok(())
}

pub(super) fn guard(tx: &Transaction, row: &Value) -> Result<()> {
    if !row["acceptance"].is_object() {
        return Ok(());
    }
    let policy = Policy::deserialize(&row["acceptance"])?;
    let report = if policy.mode == "manual" {
        &row["result"]
    } else {
        &row["result"]["verification"]
    };
    if report["status"] != "completed" || !evaluate(row, report, &policy)? {
        return Err(Error::invalid("必选验收项尚未通过，请退回修复"));
    }
    for file in report["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|check| check["files"].as_array().into_iter().flatten())
    {
        let present: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_artifacts
            WHERE id=? AND run=? AND generation=? AND mime=? AND length(content)=?)",
            params![
                file["id"].as_str(),
                row["run"].as_str(),
                row["generation"].as_u64(),
                file["mime"].as_str(),
                file["size"].as_u64()
            ],
            |r| r.get(0),
        )?;
        if !present {
            return Err(Error::invalid("验收附件归档缺失，请重新验收"));
        }
    }
    Ok(())
}

fn queue(
    tx: &Transaction,
    row: &Value,
    result: &Value,
    phase: &str,
    repairs: u64,
) -> Result<Value> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let mut request = row["input"]["execution"].clone();
    if phase == "verify" {
        // Use the developer's delivery channel, never the developer's session.
        if row["delegation"]["source"] == "native" && request.is_object() {
            request = json!({"mode":request["mode"],"sessionPolicy":"new"});
        } else if let Some(mode) = row["execution"]["mode"].as_str() {
            let channel = row["execution"]["request"]["mode"].as_str().unwrap_or(mode);
            let channel = if channel == "session" {
                "manual"
            } else {
                channel
            };
            request = json!({"mode":channel,"sessionPolicy":"new"});
        }
    } else if result["developerRequest"].is_object() {
        request = result["developerRequest"].clone();
    }
    let mut detail = json!({"phase":phase,"repairs":repairs});
    if let Some(round) = result["integrationCheck"].get("round") {
        detail["integrationRound"] = round.clone();
    }
    if request.is_object() {
        detail["execution"] = json!({"mode":"pending","request":request});
    }
    if phase == "repair" && row["delegation"].is_object() {
        detail["execution"] = super::collaboration::assignment_route(&row["delegation"]);
    }
    tx.execute(
        "UPDATE runs SET phase=?,repairs=?,result=?,status='queued',
        attempt=NULL,agent=NULL,lease_until=NULL,progress=NULL,handoff=NULL WHERE id=?",
        params![phase, repairs, result.to_string(), run],
    )?;
    event(tx, run, "queued", &detail)?;
    if phase == "repair" && row["delegation"].is_object() {
        super::collaboration::announce_assignment(tx, row, &row["delegation"], phase)?;
    }
    Ok(
        json!({"run":run,"phase":phase,"status":"queued","repairs":repairs,"generation":row["generation"]}),
    )
}

pub(super) fn queue_integration_check(
    tx: &Transaction,
    row: &Value,
    check: Value,
) -> Result<Value> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let mut result = row["result"].clone();
    // The preceding review event retains the checks and evidence for that exact snapshot.
    result
        .as_object_mut()
        .ok_or(Error::Stale)?
        .remove("verification");
    result["integrationCheck"] = check;
    let mut receipt = queue(
        tx,
        row,
        &result,
        "verify",
        row["repairs"].as_u64().ok_or(Error::Stale)?,
    )?;
    receipt["integrationCheck"] = result["integrationCheck"].clone();
    store_decision(tx, run, &receipt)?;
    Ok(receipt)
}

pub(super) fn submit(tx: &Transaction, row: &Value, mut report: Value) -> Result<Value> {
    let run = row["run"].as_str().ok_or(Error::Stale)?;
    let policy = Policy::deserialize(&row["acceptance"])?;
    let repairs = row["repairs"].as_u64().ok_or(Error::Stale)?;
    let verifying = row["phase"] == "verify";
    let completed = report["status"] == "completed";
    let delegated = policy.mode != "manual";
    let passed = if super::report::evaluates_checks(row, &report) {
        evaluate(row, &report, &policy)?
    } else {
        completed
    };
    let result = if verifying {
        let mut result = row["result"].clone();
        report["reviewer"] = row["agent"].clone();
        result["verification"] = report;
        result
    } else {
        report["developer"] = row["agent"].clone();
        report["developerRequest"] = row["execution"]["request"].clone();
        report
    };
    if passed && delegated && !verifying {
        event(tx, run, "implemented", &result)?;
        return queue(tx, row, &result, "verify", repairs);
    }
    if completed && !passed && repairs < policy.max_repairs {
        event(tx, run, "checks_failed", &result)?;
        return queue(tx, row, &result, "repair", repairs + 1);
    }
    let status = if passed { "review" } else { "failed" };
    let automatic = status == "review"
        && policy.mode == "auto"
        && row["input"]["context"]["workflowMode"] == 2
        && !row["input"]["context"]["node"]["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| s == "人工确认");
    tx.execute(
        "UPDATE runs SET status=?,result=?,lease_until=NULL WHERE id=?",
        params![status, result.to_string(), run],
    )?;
    event(tx, run, status, &result)?;
    if status == "review" && !automatic {
        super::requests::enqueue_notice(tx, run, status, &result)?;
    }
    let mut receipt = json!({"run":run,"phase":row["phase"],"status":status,"repairs":repairs});
    if automatic {
        receipt["autoPending"] = json!(true);
    }
    Ok(receipt)
}

// The submit transaction durably records the decision to try integration.
// Use the normal revision, Git journal and downstream scheduling checks.
impl Store {
    fn auto_review(
        &mut self,
        id: &str,
        decision: &Decision,
        reviewer: &str,
        row: &Value,
    ) -> Result<Value> {
        if row["instanceId"].is_string() && row["input"]["gitManaged"] == true {
            let request =
                json!({"review":decision,"reviewer":reviewer,"autoSubmit":row["autoSubmit"]});
            return self.integrate_review(id, request, false, row, &[]);
        }
        self.review_run_as(id, decision, Some(reviewer), false)
    }

    pub(super) fn finish_auto(&mut self, receipt: Value) -> Result<Value> {
        if receipt["autoPending"] != true {
            return Ok(receipt);
        }
        let run = receipt["run"].as_str().ok_or(Error::Stale)?;
        let row = self.run(run)?;
        if row["workflowPaused"] == true && row["autoSubmit"].is_string() {
            return Ok(receipt);
        }
        let Some(submit) = row["autoSubmit"]
            .as_str()
            .filter(|_| row["status"] == "review")
        else {
            return Ok(json!({"run":run,"status":row["status"]}));
        };
        let mut decision = Decision {
            run: run.into(),
            revision: row["projectRevision"].as_u64().ok_or(Error::Stale)?,
            accept: true,
            note: "必选验收项已通过，按节点策略自动生效".into(),
        };
        let reviewer = format!("{} · 自动验收", row["agent"].as_str().unwrap_or_default());
        let request = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("devflow/auto/{run}").as_bytes(),
        )
        .to_string();
        // Other branches may hold the integration lock or advance the project
        // revision. Retry outside all transactions, including Git preflight.
        let mut outcome = self.auto_review(&request, &decision, &reviewer, &row);
        if row["instanceId"].is_string() {
            for attempt in 1..=8 {
                match outcome {
                    Err(Error::Conflict { actual }) => decision.revision = actual,
                    Err(Error::Occupied) if row["input"]["gitManaged"] == true => {
                        std::thread::sleep(std::time::Duration::from_millis(100 * attempt));
                        decision.revision = self.revision()?;
                    }
                    _ => break,
                }
                outcome = self.auto_review(&request, &decision, &reviewer, &row);
            }
        }
        match outcome {
            Ok(result) => Ok(result),
            Err(error) => {
                let tx = self.0.transaction()?;
                let reason = error.to_string();
                let response = json!({"run":run,"status":"review","autoPaused":reason});
                let changed=tx.execute(
                    "UPDATE runs SET auto_submit=NULL WHERE id=? AND status='review' AND auto_submit=?
                     AND workflow NOT IN (SELECT workflow FROM workflow_pauses)
                     AND NOT EXISTS(SELECT 1 FROM git_operations WHERE phase='pending' AND request_id=?)",
                    params![run,submit,request],
                )?;
                if changed == 1 {
                    event(&tx, run, "auto_paused", &json!({"reason":reason}))?;
                    tx.execute(
                        "UPDATE run_requests SET response=? WHERE id=?",
                        params![response.to_string(), submit],
                    )?;
                } else if let Some(cached) = tx.query_row(
                    "SELECT response FROM run_requests WHERE id=?",
                    [submit],
                    |r| r.get::<_, Option<String>>(0),
                )? {
                    let latest: Value = serde_json::from_str(&cached)?;
                    if latest["autoPending"] != true {
                        return Ok(latest);
                    }
                }
                tx.commit()?;
                Ok(response)
            }
        }
    }

    pub(super) fn resume_acceptance(
        &mut self,
        result: &mut Value,
        workflows: &[String],
    ) -> Result<()> {
        let resumed = result["resumed"].as_array_mut().ok_or(Error::Stale)?;
        resumed.extend(self.recover_selected(Some(workflows))?);
        Ok(())
    }

    pub fn recover_acceptance(&mut self) -> Result<Vec<Value>> {
        self.recover_selected(None)
    }

    fn recover_selected(&mut self, workflows: Option<&[String]>) -> Result<Vec<Value>> {
        let pending = {
            let mut query=self.0.prepare("SELECT id FROM runs WHERE status='review' AND auto_submit IS NOT NULL
                AND workflow NOT IN (SELECT workflow FROM workflow_pauses)
                AND (?1 IS NULL OR workflow IN (SELECT value FROM json_each(?1)))
                AND (NOT EXISTS(SELECT 1 FROM group_scope) OR workflow IN (SELECT id FROM group_workflows_view))
                AND NOT EXISTS(SELECT 1 FROM git_operations WHERE phase='pending')")?;
            query
                .query_map([workflows.map(|ids| json!(ids).to_string())], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        pending
            .into_iter()
            .map(|run| self.finish_auto(json!({"run":run,"autoPending":true})))
            .collect()
    }
}

pub(super) fn store_decision(tx: &Transaction, run: &str, result: &Value) -> Result<()> {
    let submit: Option<String> =
        tx.query_row("SELECT auto_submit FROM runs WHERE id=?", [run], |r| {
            r.get(0)
        })?;
    if let Some(submit) = submit {
        tx.execute(
            "UPDATE run_requests SET response=? WHERE id=?",
            params![result.to_string(), submit],
        )?;
        tx.execute("UPDATE runs SET auto_submit=NULL WHERE id=?", [run])?;
    }
    Ok(())
}
