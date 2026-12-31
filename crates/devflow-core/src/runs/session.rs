use std::path::Path;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{event, run_by_id};
use crate::{Error, Result, Store};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSession {
    pub provider: String,
    pub session_id: String,
    pub source: String,
    pub cwd: String,
    pub log_path: Option<String>,
    pub summary: Option<String>,
}

impl AgentSession {
    pub fn resume_command(&self) -> Result<Option<String>> {
        let id = &self.session_id;
        let resume = match self.provider.as_str() {
            "codex" => Some(format!("codex resume {}", codex_id(id)?)),
            "claude" => Some(format!(
                "claude --resume {}",
                Uuid::parse_str(id).map_err(|_| Error::invalid("Claude Code 会话 ID 应为 UUID"))?
            )),
            "custom" if valid_conversation(id) => None,
            "antigravity" if valid_conversation(id) => {
                (self.source == "cli").then(|| format!("agy --conversation {id}"))
            }
            _ => {
                return Err(Error::invalid("请提供有效的原生会话 ID"));
            }
        };
        if !matches!(self.source.as_str(), "desktop" | "cli")
            || !Path::new(&self.cwd).is_absolute()
            || self
                .log_path
                .as_ref()
                .is_some_and(|p| !Path::new(p).is_absolute())
            || self
                .summary
                .as_ref()
                .is_some_and(|s| s.chars().count() > 2000)
        {
            return Err(Error::invalid(
                "请检查会话来源、绝对路径和摘要（最多 2000 字）",
            ));
        }
        Ok(resume)
    }

    pub(super) fn record(&self, tx: &Transaction, run: &str) -> Result<()> {
        let resume = self.resume_command()?;
        let mut detail = json!(self);
        detail["resumeCommand"] = json!(resume);
        event(tx, run, "session", &detail)
    }
}

fn codex_id(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| Error::invalid("Codex 会话 ID 应为线程 UUID"))
}

pub(super) fn valid_conversation(id: &str) -> bool {
    id.len() <= 128
        && id.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn directories(row: &Value) -> impl Iterator<Item = &str> {
    row["workspace"]
        .get("bindings")
        .unwrap_or(&row["input"]["context"]["development"]["bindings"])
        .as_array()
        .into_iter()
        .flatten()
        .filter(|binding| binding["role"] == "开发" && row["workspaceRemoved"] != true)
        .filter_map(|binding| binding["directory"].as_str())
}

impl Store {
    // Only include routing information and fixed instructions in desktop links.
    fn session_prompt(&self, row: &Value) -> String {
        use crate::i18n::{agent_text, english};
        let run = row["run"].as_str().unwrap();
        let action = if row["workflowPaused"] == true {
            "仅查看任务进度和交接记录。"
        } else if row["status"] == "waiting" {
            "等待子工作流验收，请跟踪子任务和收件箱。验收通过后系统将重新分派集成任务。"
        } else if super::collaboration::lost_reporter(row)
            && (row["status"] == "queued" || row["expired"] == true)
        {
            "代报上级已失效，请由总 Agent 核对进度并使用 agent delegate --replace 重新委派。"
        } else if row["phase"] != "verify" && row["delegation"]["mode"] == "cli" {
            "核对 Runner 状态和日志，过期时由上级重新委派。"
        } else if row["phase"] != "verify"
            && row["delegation"]["reporter"].is_string()
            && (row["status"] == "queued" || row["expired"] == true)
        {
            "由 delegation.reporter 用 task claim 代领，--agent 填代报者，--on-behalf-of 填 delegation.agent，核对执行结果后代报。"
        } else if row["phase"] != "verify"
            && row["delegation"]["mode"] == "listener"
            && (row["status"] == "queued" || row["expired"] == true)
        {
            "核对 delegation.agent 并通过匹配的监听器领取，使用 agent next 接手。"
        } else if row["status"] == "queued" && row["execution"]["mode"] == "listener" {
            "核对指定 Agent 和监听器状态，通过匹配的常驻监听器领取，再用 agent next 接手。"
        } else if row["status"] == "queued" && row["execution"]["mode"] == "native" {
            "请由总 Agent 核对宿主能力，创建真实原生子代理并用 agent delegate --source native 委派后再领取。"
        } else if row["status"] == "queued" || row["expired"] == true {
            "核对最新状态，成功领取后按冻结输入执行并提交验收证据。"
        } else if row["pendingListener"].is_string() {
            "核对 pendingListener，用 agent next 指定此运行，接手成功后执行并提交验收证据。"
        } else {
            "仅查看任务进度、交接和验收记录。"
        };
        let mut prompt = if english() {
            format!(
                "Use $devflow to read the run (run context --run {run}). {}",
                agent_text(action)
            )
        } else {
            format!("用 $devflow 读取运行（run context --run {run}），{action}")
        };
        if row["instanceId"].is_string() {
            prompt.push_str(agent_text("核对 delegation 和 inbox，按工作流 ID 读取 agent inbox。决策和冲突用 task notify 向上级汇报。"));
        }
        if row["input"]["context"]["subflow"].is_object() {
            prompt.push_str(agent_text(
                "父任务负责集成验收，核对 subflow.tasks 中已验收的子任务结果后汇总。",
            ));
        } else if row["phase"] == "develop"
            && row["instanceId"].is_string()
            && row["input"]["source"] == "draft"
            && row["input"]["autoAdvance"] == true
        {
            prompt.push_str(agent_text("若拆分或调整子工作流，建议用 dependsOn 将各分支末项接到同一个汇总验收任务，复用已有收尾任务。逐项提交验收证据，向父任务统一汇报结果与风险，阻塞及时上报。"));
            prompt.push_str(agent_text("父任务或子工作流负责人按改动范围和职责选择 worktreeMode。同一基线的测试场景优先 shared 串行共享，需要独立并行修改的节点指定 isolated。"));
        }
        if row["phase"] == "verify" {
            prompt.push_str(agent_text(
                "请用独立新会话验收，按冻结规则提交 checks，禁止修改源码。",
            ));
            if row["integrationRound"].is_number() {
                prompt.push_str(agent_text("本轮为 Git 试集成复验，在新领取目录核对 result.integrationCheck 的各仓 new 提交并重跑全部检查。"));
            }
        } else if row["phase"] == "repair" {
            prompt.push_str(agent_text("请依据上次验收失败项修复，提交后等待复验。"));
        }
        if row["input"]["gitManaged"] == true {
            prompt.push_str(agent_text("只在本次领取返回的 workspace.bindings 开发目录工作。缺少隔离目录时停止并检查 workspaceError。核对 environment 和 environmentError，根据工程规范恢复缺少的依赖。环境阻塞时提交 failed、failureKind=environment 及 next 恢复条件。"));
            if row["phase"] != "verify" && row["input"]["context"]["subflow"].is_object() {
                prompt.push_str(agent_text("核对子图增量 incoming，按 workspace.repositories 的 conflicts 解决冲突并用 git add 标记，再验证集成结果。"));
            }
        }
        if let Some(path) = self.0.path()
            && !path.is_empty()
            && crate::default_database().ok().as_deref() != Some(Path::new(path))
        {
            let database = json!(path);
            if english() {
                prompt.push_str(&format!(" Use --db {database} for every DevFlow command."));
            } else {
                prompt.push_str(&format!(
                    "每条 DevFlow 命令用 --db 指定数据库路径 {database}。"
                ));
            }
        }
        prompt
    }

    /// Small handoff packet. Do not copy screenshots, lease credentials or terminal transcripts.
    pub fn run_context(&self, run: &str) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        let row = run_by_id(&tx, run)?;
        let input = &row["input"];
        let context = &input["context"];
        let mut upstream = Vec::new();
        if let Some(parents) = context["upstream"].as_object() {
            for (key, parent) in parents {
                let node = parent["id"].as_str().unwrap_or(key);
                let platform = parent.get("platform").unwrap_or(&row["platform"]);
                let mut entry = json!({"node":node,"platform":platform,"name":parent["name"],"plan":parent["livePlan"]["title"]});
                if let Some(id) = parent["acceptedRun"].as_str() {
                    let result = tx
                        .query_row(
                            "SELECT result FROM runs WHERE id=? AND workflow=? AND node=?
                         AND platform=? AND status='accepted'",
                            params![id, row["workflow"].as_str(), node, platform.as_str()],
                            |r| r.get::<_, Option<String>>(0),
                        )
                        .optional()?
                        .flatten();
                    if let Some(result) = result {
                        let result: Value = serde_json::from_str(&result)?;
                        entry["run"] = json!(id);
                        for key in ["summary", "files", "next"] {
                            entry[key] = result[key].clone();
                        }
                    }
                }
                upstream.push(entry);
            }
        }
        let mut subflow = context["subflow"].clone();
        if let Some(workflow) = subflow["workflow"].as_str().map(str::to_owned) {
            for task in subflow["tasks"].as_array_mut().ok_or(Error::Stale)? {
                let result: Option<String> = tx
                    .query_row(
                        "SELECT result FROM runs
                         WHERE id=? AND workflow=? AND node=? AND platform=? AND plan=? AND status='accepted'",
                        params![
                            task["run"].as_str(),
                            workflow,
                            task["node"].as_str(),
                            task["platform"].as_str(),
                            task["plan"].as_str()
                        ],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten();
                if let Some(result) = result {
                    let result: Value = serde_json::from_str(&result)?;
                    for key in ["summary", "files", "next"] {
                        task[key] = result[key].clone();
                    }
                }
            }
        }
        let checkpoint:Option<String>=tx.query_row(
            "SELECT json_object('requestId',id,'summary',payload->>'$.permission.checkpoint',
             'operation',payload->>'$.permission.operation','status',status,'result',result->>'$.summary')
             FROM session_requests WHERE kind='permission' AND
             ((run=?1 AND payload->>'$.owner.attempt'=?2) OR
              (run=?3 AND payload->>'$.owner.attempt'=?4 AND ?4 IS NOT NULL) OR
              (run=?1 AND result->>'$.mode'='takeover' AND result->>'$.attempt'=?2))
             ORDER BY rowid DESC LIMIT 1",
            params![run,row["attempt"].as_str(),row["retryOf"].as_str(),input["resumeWorkspace"].as_str()],
            |r|r.get(0)).optional()?;
        let inbox = super::collaboration::run_inbox(&tx, run, &row)?;
        let recovery = super::recovery::context(&tx, &row)?;
        let planning =
            crate::categories::run_planning(&tx, row["workflow"].as_str().ok_or(Error::Stale)?)?;
        tx.commit()?;
        let directories: Vec<_> = directories(&row).collect();
        let mut result = json!({
            "run":run,"projectId":input["groupId"],"workflow":input["workflowName"],
            "workflowId":row["workflow"],"instanceId":input["instanceId"],
            "execution":row["execution"],"delegation":row["delegation"],"inbox":inbox,
            "node":row["nodeName"],"platform":row["platform"],"plan":row["planTitle"],
            "description":context["plan"]["description"],"checks":context["node"]["checks"],
            "ancestors":context["ancestors"],"subflow":subflow,
            "waitingForSubflow":context["waitingForSubflow"],
            "phase":row["phase"],"repairs":row["repairs"],"acceptance":row["acceptance"],
            "skills":context["development"]["skills"],"artifactDir":row["artifactDir"],"autoPaused":row["autoPaused"],
            "instruction":input["instruction"],"gitBases":input["gitBases"],"workspace":row["workspace"],"directories":directories,"upstream":upstream,
            "retryOf":row["retryOf"],"status":row["status"],"workflowPaused":row["workflowPaused"],
            "pendingListener":row["pendingListener"],"expired":row["expired"],"generation":row["generation"],
            "handoff":row["handoff"],"blockReason":row["blockReason"],"progress":row["progress"],
            "codeLinks":row["codeLinks"],"result":row["result"],"review":row["review"],"sessions":row["sessions"],"prompt":self.session_prompt(&row)
        });
        result["planning"] = json!(planning);
        if recovery.is_object() {
            result["recovery"] = recovery;
        }
        if let Some(attempt) = row["attempt"].as_str() {
            let raw:Option<String>=self.0.query_row(
                "SELECT CASE kind WHEN 'environment' THEN detail ELSE detail->'$.environment' END
                FROM run_events WHERE run=? AND attempt=? AND
                (kind='environment' OR (kind='progress' AND json_type(detail,'$.environment')='array'))
                ORDER BY sequence LIMIT 1",params![run,attempt],|r|r.get(0)).optional()?;
            if let Some(raw) = raw {
                result["environment"] = serde_json::from_str(&raw)?;
            }
        }
        if let Some(checkpoint) = checkpoint {
            result["checkpoint"] = serde_json::from_str(&checkpoint)?;
        }
        result["failureKind"] = row["failureKind"].clone();
        if row["status"] == "failed" {
            result["canResumeWorkspace"] = row["canResumeWorkspace"].clone();
        }
        if let Some(mode) = input.get("worktreeMode") {
            result["worktreeMode"] = mode.clone();
        }
        if row["workspaceRemoved"] == true {
            result["workspaceRemoved"] = json!(true);
            result["workspace"] = Value::Null;
        }
        result["reportProtocol"] = super::report::protocol(&row);
        result["gitManaged"] = json!(input["gitManaged"] == true);
        result["taskDefinition"] = json!({
            "id":row["node"],"name":row["nodeName"],
            "goal":context["node"].get("goal").unwrap_or(&row["nodeName"]),
            "requirements":context["node"]["requirements"].as_str().unwrap_or_default(),
            "materials":context["node"]["materials"].as_array().map(Vec::as_slice).unwrap_or_default(),
            "roles":context["roles"],"platforms":context.get("platforms").cloned().unwrap_or_else(|| json!(crate::platform::legacy())),
            "targetRoles":context["node"]["targetRoles"],"workflowMode":context["workflowMode"],
            "bindings":context["development"]["bindings"],"taskNetwork":context["node"]["taskNetwork"],
            "targetDirectories":context["node"]["targetDirectories"],"checks":context["node"]["checks"],
            "acceptance":row["acceptance"],"source":row["source"],"revision":row["revision"],
            "planId":row["plan"],"planRevision":context["plan"]["contentRevision"]
        });
        if let Some(policy) = row.get("sourcePolicy") {
            result["sourcePolicy"] = policy.clone();
        }
        if let Some(round) = row.get("integrationRound") {
            result["integrationRound"] = round.clone();
        }
        Ok(result)
    }

    pub fn desktop_link(&self, run: &str, target: &str, sequence: Option<u64>) -> Result<String> {
        let row = self.run(run)?;
        if target == "resume" {
            let sessions = row["sessions"].as_array().ok_or(Error::Stale)?;
            let session = sessions
                .iter()
                .rev()
                .find(|s| sequence.is_none_or(|n| s["sequence"] == n))
                .ok_or_else(|| Error::Missing("此运行没有匹配的会话记录".into()))?;
            if session["provider"] != "codex" {
                return Err(Error::invalid(
                    "请用 --target antigravity 打开交接草稿，CLI 原会话可通过 run context 中的 resumeCommand 续接",
                ));
            }
            let id = codex_id(session["sessionId"].as_str().unwrap_or_default())?;
            return Ok(format!("codex://threads/{id}"));
        }
        if sequence.is_some() {
            return Err(Error::invalid("仅恢复原会话时可指定记录序号"));
        }
        let text = self.session_prompt(&row);
        let encoded = utf8_percent_encode(&text, NON_ALPHANUMERIC);
        match target {
            "codex" => {
                let mut url = format!("codex://threads/new?prompt={encoded}");
                let mut directories = directories(&row);
                if let Some(path) = directories.next()
                    && directories.next().is_none()
                    && Path::new(path).is_dir()
                {
                    url.push_str(&format!(
                        "&path={}",
                        utf8_percent_encode(path, NON_ALPHANUMERIC)
                    ));
                }
                Ok(url)
            }
            "antigravity" => Ok(format!("antigravity://open?prompt={encoded}")),
            _ => Err(Error::invalid("目标应为 resume、codex 或 antigravity")),
        }
    }
}

pub fn open_desktop(url: &str) -> Result<()> {
    if !url.starts_with("codex://threads/") && !url.starts_with("antigravity://open?prompt=") {
        return Err(Error::invalid("无效的会话地址"));
    }
    devflow_host::open_uri(url)
        .map_err(|_| Error::invalid("系统打开失败，请检查应用安装或复制上下文"))
}
