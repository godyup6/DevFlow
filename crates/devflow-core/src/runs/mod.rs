pub(crate) mod acceptance;
mod activity;
pub use activity::ActivityMonitor;
mod assistance;
mod cascade;
mod planning;
pub use assistance::{AssistanceAction, AssistancePolicy, AssistanceRequest, contains_credentials};
pub use planning::SwarmEdit;
mod artifacts;
mod collaboration;
pub use collaboration::{Delegation, Mailbox, Wake, WakeReply};
mod dispatch;
mod environment;
pub use dispatch::{Execution, Transfer, agent_key};
mod git;
pub use git::{
    Rollback, clean_accepted_worktrees, clean_after_acceptance, clean_failed_worktrees,
    worktree_storage,
};
mod input;
mod launch;
pub use launch::SwarmLaunch;
mod links;
mod listener;
mod recovery;
mod registry;
mod report;
mod requests;
pub use registry::SessionIdentity;
pub use report::REPORT_VERSION;
mod resources;
mod review;
mod session;
mod swarm;
mod tree;
pub use tree::SwarmControl;
mod workflow;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::Platform;
use crate::{
    Error, Graph, Result, Store,
    storage::{check_revision, read_project},
};
use input::Inputs;
pub use input::{Scope, Start, Target};
pub use listener::{ListenerConfig, ListenerStart};
pub use resources::isolated_worktree;
pub use review::Decision;
pub use session::{AgentSession, open_desktop};

const LEASE_SECONDS: i64 = 900;
const ACTIVE: &str = "status IN ('queued','claimed','review')";

#[derive(Debug, Serialize, Deserialize)]
pub struct Ownership {
    pub attempt: String,
    pub generation: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Heartbeat,
    Session(AgentSession),
    Progress(Value),
    Notify {
        kind: String,
        note: String,
        to_run: Option<String>,
    },
    Block(String),
    Handoff(Value),
    Submit(Value),
}

fn event(tx: &Transaction, run: &str, kind: &str, detail: &Value) -> Result<()> {
    tx.execute(
        "INSERT INTO run_events(run,kind,agent,attempt,generation,detail)
        SELECT id,?2,agent,CASE WHEN input->>'$.context.waitingForSubflow' IS NULL THEN attempt END,
            generation,?3 FROM runs WHERE id=?1",
        params![run, kind, detail.to_string()],
    )?;
    if matches!(
        kind,
        "failed" | "accepted" | "auto_paused" | "blocked" | "rejected"
    ) {
        requests::enqueue_notice(tx, run, kind, detail)?;
    }
    collaboration::report(tx, run, kind, detail)
}

fn occupied(db: &Connection, workflow: &str, target: &Target) -> Result<bool> {
    Ok(db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM runs WHERE workflow=? AND node=? AND platform=? AND {ACTIVE})"),
        params![workflow,target.node,target.platform.name()],|r|r.get(0))?)
}

fn platform_busy(db: &Connection, workflow: &str, platform: &Platform) -> Result<bool> {
    Ok(db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM runs WHERE workflow=? AND platform=? AND {ACTIVE})"),
        params![workflow, platform.name()],
        |r| r.get(0),
    )?)
}

fn prepare_input(tx: &Transaction, input: &mut Value, target: &Target) -> Result<()> {
    input.as_object_mut().unwrap().remove("worktreeMode");
    input.as_object_mut().unwrap().remove("gitManaged");
    input.as_object_mut().unwrap().remove("gitBases");
    if input["context"]["waitingForSubflow"].is_string() {
        return Ok(());
    }
    if git::managed(input) {
        input["gitManaged"] = json!(true);
        // Execution policy is frozen on enqueue. Changing how future tasks
        // share disk must not invalidate a running task's development context.
        let mode: String = tx.query_row(
            "SELECT coalesce(n.value->>'$.worktreeMode', w.body->>'$.worktreeMode','isolated')
             FROM workflows w, json_each(w.body,'$.nodes') n
             WHERE w.id=? AND n.value->>'$.id'=?",
            params![input["workflow"].as_str(), target.node],
            |row| row.get(0),
        )?;
        input["worktreeMode"] = json!(mode);
    }
    if (input["gitManaged"] == true || input["context"]["subflow"].is_object())
        && let Some(bases) = git::freeze(tx, input, target.platform.name())?
    {
        input["gitBases"] = bases;
    }
    Ok(())
}

fn enqueue(
    tx: &Transaction,
    input: &Value,
    target: &Target,
    schedule: Option<&str>,
) -> Result<Value> {
    let id = Uuid::new_v4().to_string();
    let mut input = input.clone();
    prepare_input(tx, &mut input, target)?;
    // Older frozen contexts only include workflowMode when acceptance is configured.
    let mode: u8 = tx.query_row(
        "SELECT coalesce(body->>'$.mode',0) FROM workflows WHERE id=?",
        [input["workflow"].as_str()],
        |r| r.get(0),
    )?;
    input["autoRecovery"] = json!(mode == 2 || (mode == 1 && input["instanceId"].is_string()));
    let workflow = input["workflow"].as_str().unwrap();
    if occupied(tx, workflow, target)? {
        return Err(Error::Occupied);
    }
    tx.execute(
        "INSERT INTO runs(id,workflow,node,plan,platform,input,schedule,status)
        VALUES(?,?,?,?,?,?,?,'queued')",
        params![
            id,
            workflow,
            target.node,
            target.plan,
            target.platform.name(),
            input.to_string(),
            schedule
        ],
    )?;
    let mut receipt = json!({"run":id,"node":target.node,"plan":target.plan,"platform":target.platform,"status":"queued"});
    if let Some(child) = input["context"]["waitingForSubflow"].as_str() {
        cascade::wait(tx, &id, child, &input)?;
        receipt["status"] = json!("waiting");
        receipt["waitingForSubflow"] = json!(child);
    } else {
        queued_event(tx, &id, &input)?;
    }
    if let Some(instance) = input.get("instanceId") {
        receipt["instanceId"] = instance.clone();
        receipt["phase"] = json!("develop");
        receipt["generation"] = json!(0);
    }
    Ok(receipt)
}

fn queued_event(tx: &Transaction, id: &str, input: &Value) -> Result<()> {
    let mut detail = json!({"previous":input["previous"]});
    if let Some(execution) = input.get("execution") {
        detail["execution"] = json!({"mode":"pending","request":execution});
    }
    event(tx, id, "queued", &detail)
}

fn stale(tx: &Transaction, id: &str) -> Result<()> {
    tx.execute(
        "UPDATE runs SET status='stale',lease_until=NULL WHERE id=?",
        [id],
    )?;
    event(tx, id, "stale", &json!({}))
}

pub(crate) fn invalidate_group(
    tx: &Transaction,
    group: &str,
    config: Option<&crate::ProjectConfig>,
) -> Result<Vec<String>> {
    let mut query = tx.prepare(&format!(
        "SELECT id,platform,input FROM runs WHERE workflow IN
      (SELECT id FROM workflows WHERE group_id=?) AND {ACTIVE} ORDER BY id"
    ))?;
    let rows = query
        .query_map([group], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut affected = Vec::new();
    for (id, platform, raw) in rows {
        let input: Value = serde_json::from_str(&raw)?;
        let context = &input["context"];
        if let Some(config) = config
            && acceptance::development(
                config,
                &platform.parse()?,
                &context
                    .get("platforms")
                    .map(|value| serde_json::from_value(value.clone()))
                    .transpose()?
                    .unwrap_or_else(crate::platform::legacy),
                &context["roles"],
                &context["node"],
            ) == context["development"]
        {
            continue;
        }
        stale(tx, &id)?;
        affected.push(id);
    }
    Ok(affected)
}

pub(crate) fn invalidate_changed(
    tx: &Transaction,
    graph: &Graph,
    project: &crate::Project,
) -> Result<()> {
    let mut query = tx.prepare(&format!(
        "SELECT id,node,plan,platform,input FROM runs WHERE workflow=? AND {ACTIVE}"
    ))?;
    let rows = query
        .query_map([&graph.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(());
    }
    let current = Inputs::draft(tx, graph, project)?;
    for (id, node, plan, platform, raw) in rows {
        let input: Value = serde_json::from_str(&raw)?;
        let target = Target {
            node,
            plan,
            platform: platform.parse()?,
        };
        if !cascade::matches_input(&current, &target, &input) {
            stale(tx, &id)?;
        }
    }
    Ok(())
}

fn optional_json(value: Option<String>) -> Result<Value> {
    Ok(value
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or(Value::Null))
}

#[derive(Default)]
pub struct RunFilter<'a> {
    pub workflow: Option<&'a str>,
    pub node: Option<&'a str>,
    pub platform: Option<Platform>,
    pub status: Option<&'a str>,
    pub all: bool,
}

fn runs(
    db: &Connection,
    id: Option<&str>,
    filter: RunFilter<'_>,
    after: Option<u64>,
) -> Result<Vec<Value>> {
    let mut stmt=db.prepare(&format!("SELECT id,workflow,node,plan,platform,
        CASE WHEN status='queued' AND input->>'$.context.waitingForSubflow' IS NOT NULL THEN 'waiting'
             WHEN status='queued' AND block_reason IS NOT NULL THEN 'blocked' ELSE status END AS visible_status,
        agent,CASE WHEN input->>'$.context.waitingForSubflow' IS NULL THEN attempt END,generation,lease_until,
        coalesce(lease_until<=unixepoch(),0),created_at,handoff,result,
        json_extract(input,'$.context.node.name'),json_extract(input,'$.context.plan.title'),
        json_extract(input,'$.context.agent'),json_extract(input,'$.source'),json_extract(input,'$.revision'),
        CASE WHEN ?1 IS NOT NULL THEN input END,
        (SELECT revision FROM project),
        CASE WHEN ?1 IS NOT NULL AND status IN ('accepted','rejected') THEN
            (SELECT json_set(detail,'$.status',kind,'$.createdAt',created_at) FROM run_events
             WHERE run=runs.id AND kind IN ('accepted','rejected') ORDER BY sequence DESC LIMIT 1)
        END,block_reason,progress,EXISTS(SELECT 1 FROM workflow_pauses p WHERE p.workflow=runs.workflow),
        (SELECT max(sequence) FROM run_events WHERE run=runs.id),
        json_extract(input,'$.retryOf'),
        CASE WHEN ?1 IS NOT NULL THEN (
            SELECT json_group_array(json(detail) ORDER BY sequence) FROM run_events
            WHERE run=runs.id AND kind='code_linked'
        ) END,
        CASE WHEN status='claimed' THEN
          (SELECT name FROM agent_listeners l WHERE l.attempt=runs.attempt AND l.session IS NULL)
        END,
        CASE WHEN ?1 IS NOT NULL THEN (
            SELECT json_group_array(json_set(detail,'$.generation',generation,'$.sequence',sequence,
                '$.createdAt',created_at) ORDER BY sequence)
            FROM run_events WHERE run=runs.id AND kind='session'
        ) END,route,
        CASE WHEN ?1 IS NOT NULL THEN (
          SELECT detail FROM run_events WHERE run=runs.id AND kind='workspace'
          AND sequence>coalesce((SELECT max(sequence) FROM run_events WHERE run=runs.id AND kind='waiting'),0)
          ORDER BY sequence DESC LIMIT 1
        ) END,phase,repairs,json_extract(input,'$.context.node.acceptance'),
        CASE WHEN ?1 IS NOT NULL THEN auto_submit END,
        (SELECT json_extract(detail,'$.reason') FROM run_events
         WHERE run=runs.id AND kind='auto_paused' ORDER BY sequence DESC LIMIT 1),
        json_extract(input,'$.instanceId'),
        (SELECT detail FROM current_delegations WHERE run=runs.id),
        input->>'$.context.waitingForSubflow',source_policy,
        (SELECT json_object('requestId',id,'status',status,'provider',provider,'warning',CASE WHEN received_at IS NULL THEN delivery->>'$.warning' END,'error',CASE WHEN received_at IS NULL THEN delivery->>'$.error' END)
         FROM session_requests WHERE run=runs.id AND kind='failure'),
        (SELECT min(sequence) FROM run_events WHERE run=runs.id),
        CASE WHEN status='failed' AND phase='develop' AND attempt IS NOT NULL
          AND NOT EXISTS(SELECT 1 FROM run_events e WHERE e.run=runs.id AND e.kind='retried')
          THEN (SELECT json_group_array(j.value->>'$.root') FROM run_events e,
                  json_each(e.detail,'$.repositories') j
                WHERE e.run=runs.id AND e.kind='workspace' AND e.attempt=runs.attempt)
        END,
        (SELECT json_object('requestId',id,'status',status,'provider',provider,'warning',CASE WHEN received_at IS NULL THEN delivery->>'$.warning' END,'error',CASE WHEN received_at IS NULL THEN delivery->>'$.error' END,'event',payload->>'$.notice.event')
         FROM session_requests WHERE run=runs.id AND kind='notice'
           AND (runs.status<>'review' OR (payload->>'$.notice.generation'=runs.generation
                AND payload->>'$.notice.event' IN ('review','auto_paused')))
         ORDER BY rowid DESC LIMIT 1),
        (SELECT json_object('requestId',id,'status',status,'provider',provider,'threadId',thread,
          'permission',payload->'$.permission','policy',payload->'$.policy','decision',payload->'$.decision',
          'previousRequestId',payload->>'$.previousRequestId','followupDepth',payload->>'$.followupDepth',
          'canRemember',payload->'$.canRemember','canTakeover',payload->'$.canTakeover',
          'deadline',payload->>'$.deadline','requiresVerifier',payload->'$.requiresVerifier','executor',payload->'$.executor',
          'lastHeartbeat',payload->>'$.lastHeartbeat','networkDenied',payload->'$.networkDenied',
          'error',CASE WHEN received_at IS NULL THEN delivery->>'$.error' END,
          'warning',CASE WHEN received_at IS NULL THEN delivery->>'$.warning' END,
          'result',json(result),'canNetwork',payload->'$.canNetwork',
          'canConfirmNetwork',payload->'$.canConfirmNetwork','canRetryCache',payload->'$.canRetryCache',
          'mainCanNetwork',payload->'$.mainCanNetwork')
         FROM session_requests WHERE run=runs.id AND kind='permission' AND ended IS NULL LIMIT 1),
        status='review' AND auto_submit IS NOT NULL,
        status='failed' AND EXISTS(SELECT 1 FROM run_events e WHERE e.run=runs.id
            AND e.kind='workspace_removed' AND e.attempt=runs.attempt),
        CASE WHEN input->>'$.gitManaged'=1 THEN coalesce(input->>'$.worktreeMode','isolated') END,
        CASE WHEN ?1 IS NOT NULL AND status IN ('failed','accepted','rejected','cancelled','stale')
          THEN EXISTS(SELECT 1 FROM run_events other, json_each(other.detail,'$.repositories') j
            WHERE other.kind='workspace' AND other.run<>runs.id AND j.value->>'$.reusedFrom'=runs.id)
          ELSE 0 END
        FROM routed_runs runs WHERE (?1 IS NULL OR id=?1) AND (?2 IS NULL OR workflow=?2) AND (?3 OR {ACTIVE})
        AND ((?1 IS NOT NULL AND NOT EXISTS(SELECT 1 FROM group_scope)) OR workflow IN (SELECT id FROM group_workflows_view))
        AND (?4 IS NULL OR id IN (SELECT run FROM run_events WHERE sequence>?4))
        AND (?5 IS NULL OR visible_status=?5) AND (?6 IS NULL OR node=?6) AND (?7 IS NULL OR platform=?7)
        ORDER BY rowid DESC"))?;
    let mut rows = stmt.query(params![
        id,
        filter.workflow,
        id.is_some() || filter.all || filter.status.is_some(),
        after,
        filter.status,
        filter.node,
        filter.platform.as_ref().map(Platform::name)
    ])?;
    let mut results = Vec::new();
    while let Some(row) = rows.next()? {
        let mut summary = json!({
            "run":row.get::<_,String>(0)?, "workflow":row.get::<_,String>(1)?,
            "node":row.get::<_,String>(2)?, "plan":row.get::<_,String>(3)?,
            "platform":row.get::<_,String>(4)?, "status":row.get::<_,String>(5)?,
            "agent":row.get::<_,Option<String>>(6)?, "attempt":row.get::<_,Option<String>>(7)?,
            "generation":row.get::<_,u64>(8)?, "leaseUntil":row.get::<_,Option<i64>>(9)?,
            "expired":row.get::<_,bool>(10)?, "createdAt":row.get::<_,i64>(11)?,
            "handoff":optional_json(row.get(12)?)?, "result":optional_json(row.get(13)?)?,
            "nodeName":row.get::<_,String>(14)?, "planTitle":row.get::<_,String>(15)?,
            "preferredAgent":row.get::<_,String>(16)?, "source":row.get::<_,String>(17)?,
            "revision":row.get::<_,u64>(18)?,
            "blockReason":row.get::<_,Option<String>>(22)?, "progress":optional_json(row.get(23)?)?,
            "workflowPaused":row.get::<_,bool>(24)?, "sequence":row.get::<_,Option<u64>>(25)?,
            "retryOf":row.get::<_,Option<String>>(26)?
        });
        if let Some(raw) = row.get::<_, Option<String>>(45)? {
            summary["assistance"] = serde_json::from_str(&raw)?;
        }
        summary["phase"] = json!(row.get::<_, String>(32)?);
        if let Some(mode) = row.get::<_, Option<String>>(48)? {
            summary["worktreeMode"] = json!(mode);
        }
        if row.get::<_, bool>(46)? {
            summary["autoPending"] = json!(true);
        }
        if summary["status"] == "failed" {
            let result = &summary["result"];
            let kind = if result["failureKind"] == "environment"
                || result["verification"]["failureKind"] == "environment"
            {
                "environment"
            } else if summary["phase"] == "verify" || result["status"] == "completed" {
                "verification"
            } else {
                "development"
            };
            summary["failureKind"] = json!(kind);
            let removed = row.get::<_, bool>(47)?;
            if removed {
                summary["workspaceRemoved"] = json!(true);
            }
            // A process can stop between Git removal and recording the event.
            // Every repository must still exist for a multi-repository retry.
            let roots = optional_json(row.get(43)?)?;
            let available = !removed
                && roots.as_array().is_some_and(|paths| {
                    !paths.is_empty()
                        && paths.iter().all(|path| {
                            path.as_str().is_some_and(|root| {
                                std::path::Path::new(root).join(".git").is_file()
                            })
                        })
                });
            summary["canResumeWorkspace"] = json!(available);
        }
        summary["startSequence"] = json!(row.get::<_, Option<u64>>(42)?);
        if let Some(raw) = row.get::<_, Option<String>>(41)? {
            summary["failureNotice"] = serde_json::from_str(&raw)?;
        }
        if let Some(raw) = row.get::<_, Option<String>>(44)? {
            summary["taskNotice"] = serde_json::from_str(&raw)?;
        }
        if let Some(round) = summary["result"]["integrationCheck"]
            .get("round")
            .and_then(Value::as_u64)
        {
            summary["integrationRound"] = json!(round);
        }
        if summary["status"] == "waiting" {
            summary["waitingForSubflow"] = json!(row.get::<_, String>(39)?);
        }
        if let Some(instance) = row.get::<_, Option<String>>(37)? {
            summary["instanceId"] = json!(instance);
            summary["sourcePolicy"] = json!(row.get::<_, String>(40)?);
        }
        if let Some(raw) = row.get::<_, Option<String>>(38)? {
            summary["delegation"] = serde_json::from_str(&raw)?;
            if summary["status"] == "claimed" && collaboration::lost_reporter(&summary) {
                summary["expired"] = json!(true);
            }
        }
        summary["repairs"] = json!(row.get::<_, u64>(33)?);
        if let Some(policy) = row.get::<_, Option<String>>(34)? {
            summary["acceptance"] = serde_json::from_str(&policy)?;
            if summary["phase"] == "verify" && summary["acceptance"]["reviewer"].is_string() {
                summary["preferredAgent"] = summary["acceptance"]["reviewer"].clone();
            }
            if let Some(reason) = row.get::<_, Option<String>>(36)? {
                summary["autoPaused"] = json!(reason);
            }
            if let Some(submit) = row.get::<_, Option<String>>(35)? {
                summary["autoSubmit"] = json!(submit);
            }
        }
        if let Some(route) = row.get::<_, Option<String>>(30)? {
            summary["execution"] = serde_json::from_str(&route)?;
        }
        if summary["status"] == "queued"
            && summary["phase"] != "verify"
            && summary["sourcePolicy"] == "native-only"
            && summary["delegation"].is_null()
            && summary["execution"].is_null()
        {
            summary["execution"] =
                json!({"mode":"native","source":"native","reason":"等待总 Agent 委派原生子代理"});
        }
        if id.is_some() {
            summary["input"] = optional_json(row.get(19)?)?;
            if summary["status"] == "claimed" && summary["acceptance"].is_object() {
                summary["artifactDir"] = json!(artifacts::directory(
                    summary["attempt"].as_str().ok_or(Error::Stale)?
                )?);
            }
            summary["projectRevision"] = json!(row.get::<_, u64>(20)?);
            summary["review"] = optional_json(row.get(21)?)?;
            summary["codeLinks"] = optional_json(row.get(27)?)?;
            if summary["status"] == "accepted"
                && let Some(path) = db.path()
            {
                let folder = std::path::Path::new(path).with_file_name("CodeLinks");
                for detail in summary["codeLinks"].as_array_mut().into_iter().flatten() {
                    if let Some(link) = detail["id"]
                        .as_str()
                        .and_then(|id| crate::code::CodeLink::load(&folder, id).ok())
                    {
                        detail["source"] = json!(link.source());
                        detail["current"] = link.reference()["current"].clone();
                    }
                }
            }
            summary["sessions"] = optional_json(row.get(29)?)?;
            if let Some(workspace) = row.get::<_, Option<String>>(31)? {
                summary["workspace"] = serde_json::from_str(&workspace)?;
                // Older manual sweeps did not write removal events. Keep the
                // historical archive but never advertise a missing lease path.
                let removed = summary["status"] == "accepted"
                    && summary["workspace"]["repositories"]
                        .as_array()
                        .is_some_and(|repos| {
                            repos.iter().any(|repo| {
                                repo["root"].as_str().is_some_and(|root| {
                                    matches!(std::path::Path::new(root).try_exists(), Ok(false))
                                })
                            })
                        });
                if removed || row.get::<_, bool>(49)? {
                    summary["workspaceRemoved"] = json!(true);
                    summary["canResumeWorkspace"] = json!(false);
                } else if summary["execution"]["mode"] == "cli"
                    && summary["workspace"]["attempt"] == summary["attempt"]
                    && let Some(binding) = summary["workspace"]["bindings"]
                        .as_array()
                        .and_then(|list| list.iter().find(|b| b["role"] == "开发"))
                {
                    summary["execution"]["cwd"] = binding["directory"].clone();
                }
            }
        }
        if let Some(name) = row.get::<_, Option<String>>(28)? {
            summary["pendingListener"] = json!(name);
        }
        results.push(summary);
    }
    Ok(results)
}

fn run_by_id(db: &Connection, id: &str) -> Result<Value> {
    runs(db, Some(id), RunFilter::default(), None)?
        .pop()
        .ok_or_else(|| Error::Missing("运行不存在".into()))
}

// Look up the run in the caller's explicit scope first. With only a run ID,
// select its owning group for the transaction, including pre-v3 inputs.
fn with_run_project(
    tx: &Transaction,
    id: &str,
    operation: impl FnOnce(Value) -> Result<Value>,
) -> Result<Value> {
    let row = run_by_id(tx, id)?;
    let scoped = tx.execute(
        "INSERT INTO group_scope SELECT 1,group_id FROM workflows
         WHERE id=? AND NOT EXISTS(SELECT 1 FROM group_scope)",
        [row["workflow"].as_str().ok_or(Error::Stale)?],
    )?;
    let result = operation(row)?;
    if scoped == 1 {
        tx.execute("DELETE FROM group_scope WHERE slot=1", [])?;
    }
    Ok(result)
}

impl Store {
    fn write_run(
        &mut self,
        request_id: &str,
        request: Value,
        operation: impl FnOnce(&Transaction) -> Result<Value>,
    ) -> Result<Value> {
        self.write_request(request_id, request, false, operation)
    }

    pub fn start_runs(&mut self, request_id: &str, start: &Start) -> Result<Value> {
        self.write_run(request_id, json!({"start":start}), |tx| {
            start_runs(tx, start)
        })
    }

    pub fn list_runs(&self, workflow: Option<&str>, all: bool) -> Result<Vec<Value>> {
        self.filter_runs(RunFilter {
            workflow,
            all,
            ..Default::default()
        })
    }

    pub fn filter_runs(&self, filter: RunFilter<'_>) -> Result<Vec<Value>> {
        runs(&self.0, None, filter, None)
    }

    pub fn run(&self, id: &str) -> Result<Value> {
        run_by_id(&self.0, id)
    }

    pub fn run_history(&self, id: &str, after: u64) -> Result<(Value, Vec<Value>)> {
        let tx = self.0.unchecked_transaction()?;
        let run = run_by_id(&tx, id)?;
        let events = self.run_events(id, after)?;
        tx.commit()?;
        Ok((run, events))
    }

    pub fn run_sequence(&self, id: &str) -> Result<u64> {
        self.0.query_row("SELECT max(sequence) FROM run_events
            WHERE run=? AND (NOT EXISTS(SELECT 1 FROM group_scope)
            OR run IN (SELECT id FROM runs WHERE workflow IN (SELECT id FROM group_workflows_view)))",
            [id], |row| row.get::<_,Option<u64>>(0))?
            .ok_or_else(||Error::Missing("运行不存在".into()))
    }

    pub fn run_events(&self, run: &str, after: u64) -> Result<Vec<Value>> {
        let mut query = self.0.prepare(
            "SELECT sequence,kind,agent,attempt,generation,detail,created_at FROM run_events
            WHERE run=? AND sequence>? AND (NOT EXISTS(SELECT 1 FROM group_scope) OR run IN (SELECT id FROM runs WHERE workflow IN (SELECT id FROM group_workflows_view))) ORDER BY sequence",
        )?;
        let mut rows = query.query(params![run, after])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.push(
                json!({"sequence":row.get::<_,u64>(0)?,"kind":row.get::<_,String>(1)?,
                "agent":row.get::<_,Option<String>>(2)?,"attempt":row.get::<_,Option<String>>(3)?,
                "generation":row.get::<_,u64>(4)?,"detail":optional_json(row.get(5)?)?,
                "createdAt":row.get::<_,i64>(6)?}),
            );
        }
        Ok(events)
    }

    pub fn run_updates(&self, after: Option<u64>) -> Result<Option<Value>> {
        let tx = self.0.unchecked_transaction()?;
        let sequence: u64 = tx.query_row(
            "SELECT coalesce(max(sequence),0) FROM run_events",
            [],
            |r| r.get(0),
        )?;
        if after == Some(sequence) {
            return Ok(None);
        }
        let updated = runs(
            &tx,
            None,
            RunFilter {
                all: true,
                ..Default::default()
            },
            after,
        )?;
        Ok(Some(json!({"sequence":sequence,"runs":updated})))
    }

    pub fn claim(&mut self, request_id: &str, run: &str, agent: &str) -> Result<Value> {
        self.claim_with_session(request_id, run, agent, None)
    }

    pub fn claim_with_session(
        &mut self,
        request_id: &str,
        run: &str,
        agent: &str,
        session: Option<&AgentSession>,
    ) -> Result<Value> {
        self.claim_for(request_id, run, agent, session, None)
    }

    pub fn claim_for(
        &mut self,
        request_id: &str,
        run: &str,
        agent: &str,
        session: Option<&AgentSession>,
        on_behalf_of: Option<&str>,
    ) -> Result<Value> {
        let mut request = json!({"claim":run,"agent":agent});
        if let Some(worker) = on_behalf_of {
            request["onBehalfOf"] = json!(worker);
        }
        if let Some(session) = session {
            request["session"] = json!(session);
        }
        let lease = self.write_run(request_id, request, |tx| {
            let row = run_by_id(tx, run)?;
            let agent = collaboration::manual_worker(&row, agent, on_behalf_of)?;
            requests::check_task_claim(tx, &row, request_id)?;
            if row["execution"]["mode"] == "native" {
                return Err(Error::invalid(
                    "等待原生子代理委派，请由总 Agent 使用 agent delegate 分派",
                ));
            }
            if row["execution"]["mode"] == "pending" && row["status"] == "queued" {
                return Err(Error::invalid("正在分配执行方式，请稍后重试"));
            }
            if row["execution"]["mode"] == "listener" && row["status"] == "queued" {
                return Err(Error::invalid("任务已分配给监听器，请先转为手动接手"));
            }
            if row["status"] == "queued" || row["expired"] == true {
                dispatch::check_session(&row, session)?;
                if !resources::available(tx, run)? {
                    return Err(Error::Occupied);
                }
            }
            let provider = session.map(|s| s.provider.as_str()).unwrap_or(agent);
            let mut receipt = claim(tx, run, agent, provider)?;
            if row["delegation"].is_object() && row["phase"] != "verify" {
                receipt["delegation"] = row["delegation"].clone();
            }
            if row["expired"] == true && row["execution"].is_object() {
                let mut route = row["execution"].clone();
                route["mode"] = json!("manual");
                route["agent"] = json!(agent);
                route["reason"] = json!("租约到期后手动接手");
                event(tx, run, "dispatch", &route)?;
            }
            if let Some(session) = session {
                session.record(tx, run)?;
            }
            Ok(receipt)
        })?;
        self.workspace_receipt(lease)
    }

    pub fn task(&mut self, request_id: &str, owner: &Ownership, action: Action) -> Result<Value> {
        let request = json!({"owner":owner,"action":action});
        let mut action = action;
        let mut attachments = Vec::new();
        if let Action::Submit(report) = &mut action {
            if let Some(receipt) =
                Self::request_receipt(&self.0, request_id, request.clone(), false)?.1
            {
                return self.finish_auto(receipt);
            }
            attachments = self.capture_report(owner, report)?;
        }
        let receipt = self.write_run(request_id, request, |tx| {
            let output = task(tx, owner, action)?;
            if output["autoPending"] == true {
                tx.execute(
                    "UPDATE runs SET auto_submit=? WHERE id=?",
                    params![request_id, output["run"].as_str()],
                )?;
            }
            for item in attachments {
                item.save(
                    tx,
                    output["run"].as_str().ok_or(Error::Stale)?,
                    owner.generation,
                )?;
            }
            Ok(output)
        })?;
        self.finish_auto(receipt)
    }

    pub fn cancel_run(&mut self, request_id: &str, run: &str) -> Result<Value> {
        let mut receipt = self.write_run(request_id, json!({"cancel":run}), |tx| {
            let changed = tx.execute(
                &format!(
                    "UPDATE runs SET status='cancelled',lease_until=NULL WHERE id=? AND {ACTIVE}
                     AND (NOT EXISTS(SELECT 1 FROM group_scope) OR workflow IN (SELECT id FROM group_workflows_view))"
                ),
                [run],
            )?;
            if changed != 1 {
                return Err(Error::invalid("运行已结束或不存在"));
            }
            event(tx, run, "cancelled", &json!({}))?;
            Ok(json!({"run":run,"status":"cancelled"}))
        })?;
        // Commit the cancellation before waiting: the supervisor needs to
        // observe lease loss and release its reservation on another connection.
        if !self.wait_for_shutdown(run)? {
            receipt["stopping"] = json!(true);
        }
        Ok(receipt)
    }

    pub fn unblock_run(&mut self, request_id: &str, run: &str, note: &str) -> Result<Value> {
        self.write_run(request_id, json!({"unblock":run,"note":note}), |tx| {
            let row = run_by_id(tx, run)?;
            if row["status"] != "blocked" {
                return Err(Error::invalid("只有已阻塞的任务可以解除阻塞"));
            }
            tx.execute("UPDATE runs SET block_reason=NULL WHERE id=?", [run])?;
            event(tx, run, "unblocked", &json!({"note":note}))?;
            Ok(json!({"run":run, "status":"queued", "workflowPaused":row["workflowPaused"]}))
        })
    }
}

fn start_runs(tx: &Transaction, start: &Start) -> Result<Value> {
    start_with_retry(tx, start, None)
}

fn start_with_retry(tx: &Transaction, start: &Start, retry: Option<&str>) -> Result<Value> {
    if start.targets.is_empty() {
        return Err(Error::invalid("请至少选择一个开发目标"));
    }
    if (start.targets.len() > 1 || start.workflow_platforms.len() > 1)
        && start
            .execution
            .as_ref()
            .is_some_and(|request| request.session_policy == "fixed")
    {
        return Err(Error::invalid("固定会话时请只选择一项任务"));
    }
    if start.draft {
        check_revision(tx, start.revision)?
    }
    let state = read_project(tx)?;
    let project = state.project;
    let flow = project
        .flows
        .iter()
        .find(|f| f.draft.id == start.workflow)
        .ok_or_else(|| Error::Missing("工作流不存在".into()))?;
    workflow::ensure_running(tx, &start.workflow)?;
    let draft = Inputs::draft(tx, &flow.draft, &project)?;
    let published = if start.draft {
        None
    } else {
        Some(draft.published(tx, start, &project, &flow.draft)?)
    };
    let source = published.as_ref().unwrap_or(&draft);
    if !start.workflow_platforms.is_empty() {
        let mut unique = std::collections::HashSet::new();
        for platform in &start.workflow_platforms {
            if !draft.develops(platform)? || !unique.insert(platform) {
                return Err(Error::invalid("请核对工作流调度范围中的开发对象"));
            }
        }
        if start.scope != Scope::Workflow
            || start.targets.iter().any(|t| !unique.contains(&t.platform))
        {
            return Err(Error::invalid("任务超出工作流调度范围"));
        }
    }
    let instance = if flow.draft.enhancement == crate::Enhancement::Swarm {
        Some(swarm::create(
            tx,
            start,
            &flow.draft,
            &state.config,
            source,
            &draft,
            retry,
        )?)
    } else {
        None
    };
    let parallel = instance.is_some() && start.scope == Scope::Workflow;
    let advance = start.scope == Scope::Workflow && flow.draft.mode != 0;
    let mut created = Vec::new();
    let mut platforms = std::collections::HashSet::new();
    for target in &start.targets {
        let platform = &target.platform;
        if !parallel && !platforms.insert(platform) {
            return Err(Error::invalid("平台重复"));
        }
        let context = source.scheduled_context(target, parallel && advance)?;
        if !start.draft
            && draft
                .scheduled_context(target, parallel && advance)
                .ok()
                .as_ref()
                != Some(&context)
        {
            return Err(Error::Stale);
        }
        if !start.rerun && context["state"] == "done" && context["candidate"] != true {
            return Err(Error::invalid("该任务已完成，请使用重新执行方案"));
        }
        if advance && (context["candidate"] == true || start.rerun) {
            return Err(Error::invalid("候选方案或重跑请使用单节点模式"));
        }
        let schedule = if advance && !parallel {
            if platform_busy(tx, &start.workflow, platform)? {
                return Err(Error::Occupied);
            }
            let definition = source.schedule(platform)?;
            if !start.draft && draft.schedule(platform)? != definition {
                return Err(Error::Stale);
            }
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO run_schedules(id,definition) VALUES(?,?)",
                params![id, definition.to_string()],
            )?;
            Some(id)
        } else {
            None
        };
        let mut input = json!({"workflow":start.workflow,"workflowName":flow.draft.name,"project":project.project,"groupId":project.group_id,
                    "source":if start.draft{"draft"}else{"release"},"revision":start.revision,"scope":start.scope,
                    "instruction":start.instruction,"rerun":start.rerun,"context":context});
        if let Some(id) = &instance {
            input["instanceId"] = json!(id);
            input["autoAdvance"] = json!(advance);
        }
        if advance && source.custom_targets() && !start.workflow_platforms.is_empty() {
            input["workflowPlatforms"] = json!(start.workflow_platforms);
        }
        if let Some(execution) = &start.execution {
            execution.validate_agent(input["context"]["agent"].as_str().unwrap_or_default())?;
            input["execution"] = json!(execution);
        }
        if let Some(previous) = retry {
            input["retryOf"] = json!(previous);
            if let Some(snapshots) = run_by_id(tx, previous)?["input"].get("splitSnapshots") {
                input["splitSnapshots"] = snapshots.clone();
            }
        }
        created.push(enqueue(tx, &input, target, schedule.as_deref())?);
    }
    cascade::start_children(tx, &mut created)?;
    Ok(json!(created))
}

fn claim(tx: &Transaction, run: &str, agent: &str, provider: &str) -> Result<Value> {
    if agent.trim().is_empty() {
        return Err(Error::invalid("请填写领取者名称"));
    }
    let row = run_by_id(tx, run)?;
    if resources::shared_busy(tx, &row)? {
        return Err(Error::Occupied);
    }
    acceptance::require_reviewer(&row, agent)?;
    let native = row["phase"] != "verify" && row["delegation"]["source"] == "native";
    swarm::check_source(&row, native)?;
    let provider = if row["phase"] == "verify" {
        provider
    } else {
        row["delegation"]["provider"].as_str().unwrap_or(provider)
    };
    if !swarm::available(tx, run, provider)? {
        return Err(Error::Capacity);
    }
    let attempt = Uuid::new_v4().to_string();
    let changed = tx.execute(
        "UPDATE runs SET status='claimed',agent=?,attempt=?,progress=NULL,
            generation=generation+1,lease_until=unixepoch()+?
         WHERE id=? AND block_reason IS NULL
         AND workflow NOT IN (SELECT workflow FROM workflow_pauses)
         AND (status='queued' OR (status='claimed' AND lease_until<=unixepoch()))
         AND (NOT EXISTS(SELECT 1 FROM group_scope) OR workflow IN (SELECT id FROM group_workflows_view))",
        params![agent, attempt, LEASE_SECONDS, run],
    )?;
    if changed != 1 {
        let row = run_by_id(tx, run)?;
        return Err(match row["status"].as_str() {
            Some("stale") => Error::Stale,
            Some("blocked") => Error::invalid("任务已阻塞，请先解除阻塞"),
            _ if row["workflowPaused"] == true => Error::invalid("工作流已暂停"),
            _ => Error::Occupied,
        });
    }
    let mut detail = json!({"provider":swarm::provider_key(provider)});
    if row["instanceId"].is_string() {
        detail["source"] = json!(if native { "native" } else { "independent" });
        detail["sourcePolicy"] = row["sourcePolicy"].clone();
    }
    event(tx, run, "claimed", &detail)?;
    let (generation, until): (u64, i64) = tx.query_row(
        "SELECT generation,lease_until FROM runs WHERE id=?",
        [run],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(
        json!({"run":run,"attempt":attempt,"generation":generation,"leaseUntil":until,"agent":agent}),
    )
}

fn task(tx: &Transaction, owner: &Ownership, action: Action) -> Result<Value> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT id,status FROM runs WHERE attempt=? AND generation=?
         AND (NOT EXISTS(SELECT 1 FROM group_scope) OR workflow IN (SELECT id FROM group_workflows_view))
         AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=runs.id)
         AND (status='stale' OR (status='claimed' AND lease_until>unixepoch()))",
            params![owner.attempt, owner.generation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (run, status) = row.ok_or(Error::LostLease)?;
    if status == "stale" {
        return Err(Error::Stale);
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_listeners WHERE attempt=? AND session IS NULL)",
        [&owner.attempt],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(Error::invalid("请先使用 agent next 接收监听器领取的任务"));
    }
    if !matches!(action, Action::Heartbeat) && assistance::pending(tx, &run)? {
        return Err(Error::invalid(
            "等待总 Agent 协助，期间只允许续租或取消任务",
        ));
    }
    let next = match action {
        Action::Notify { kind, note, to_run } => {
            return collaboration::notify(tx, &run, &kind, &note, to_run.as_deref());
        }
        Action::Session(session) => {
            dispatch::check_session(&run_by_id(tx, &run)?, Some(&session))?;
            session.record(tx, &run)?;
            "claimed"
        }
        Action::Progress(mut detail) => {
            if detail["summary"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
            {
                return Err(Error::invalid("请填写进度说明"));
            }
            if detail
                .get("percent")
                .is_some_and(|v| v.as_u64().is_none_or(|n| n > 100))
            {
                return Err(Error::invalid("进度须在 0 到 100 之间"));
            }
            // Recovery is controlled by the lease state machine, never by a progress message.
            detail
                .as_object_mut()
                .ok_or(Error::Stale)?
                .remove("recovery");
            tx.execute(
                "UPDATE runs SET progress=CASE WHEN json_type(progress,'$.recovery')='object'
                 THEN json_set(?1,'$.recovery',progress->'$.recovery') ELSE ?1 END WHERE id=?2",
                params![detail.to_string(), run],
            )?;
            event(tx, &run, "progress", &detail)?;
            "claimed"
        }
        Action::Block(reason) => {
            let reason = reason.trim();
            if reason.is_empty() {
                return Err(Error::invalid("请填写阻塞原因"));
            }
            event(tx, &run, "blocked", &json!({"reason":reason}))?;
            tx.execute(
                "UPDATE runs SET status='queued',block_reason=?,lease_until=NULL,
                attempt=NULL,agent=NULL WHERE id=?",
                params![reason, run],
            )?;
            "blocked"
        }
        Action::Heartbeat => {
            let until: i64 = tx.query_row(
                "UPDATE runs SET lease_until=unixepoch()+? WHERE id=? RETURNING lease_until",
                params![LEASE_SECONDS, run],
                |r| r.get(0),
            )?;
            event(tx, &run, "heartbeat", &json!({"leaseUntil":until}))?;
            return Ok(json!({"run":run,"status":"claimed","leaseUntil":until}));
        }
        Action::Handoff(detail) => {
            report::validate_handoff(&detail)?;
            event(tx, &run, "handoff", &detail)?;
            tx.execute(
                "UPDATE runs SET status='queued',handoff=?,agent=NULL,attempt=NULL,
                 lease_until=NULL WHERE id=?",
                params![detail.to_string(), run],
            )?;
            "queued"
        }
        Action::Submit(report) => {
            let row = run_by_id(tx, &run)?;
            if let Some(receipt) = recovery::submit(tx, &row, &report)? {
                return Ok(receipt);
            }
            if report["status"] == "completed"
                && (row["execution"]["request"]["sessionPolicy"] == "fixed"
                    || row["phase"] == "verify")
            {
                let session = row["sessions"]
                    .as_array()
                    .and_then(|s| s.last())
                    .filter(|s| s["generation"] == owner.generation)
                    .map(|s| serde_json::from_value(s.clone()))
                    .transpose()?;
                dispatch::check_session(&row, session.as_ref())?;
            }
            if row["acceptance"].is_object() {
                return acceptance::submit(tx, &row, report);
            }
            let next = if report["status"] == "failed" {
                "failed"
            } else {
                "review"
            };
            tx.execute(
                "UPDATE runs SET status=?,result=?,lease_until=NULL WHERE id=?",
                params![next, report.to_string(), run],
            )?;
            event(tx, &run, next, &report)?;
            if next == "review" {
                requests::enqueue_notice(tx, &run, next, &report)?;
            }
            next
        }
    };
    Ok(json!({"run":run,"status":next}))
}
