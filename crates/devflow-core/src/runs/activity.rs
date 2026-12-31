//! Read-only, cross-project activity for the menu bar. The caller owns a
//! dedicated connection so selecting a project never changes the user's view.
use crate::{Project, Result, Workflow};
use rusqlite::{Connection, OpenFlags, Transaction};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub struct ActivityMonitor {
    db: Connection,
    version: Option<u64>,
    revision: Option<u64>,
    catalog: BTreeMap<String, Flow>,
    next_expiry: Option<i64>,
}

#[derive(Clone)]
struct Flow {
    group: String,
    project: String,
    name: String,
    parent: Option<String>,
    slots: BTreeMap<(String, String), Slot>,
    active: Vec<Value>,
    last_acceptance: Option<(i64, String)>,
}

#[derive(Clone)]
struct Slot {
    name: String,
    platform: String,
    done: bool,
}

pub(super) fn active_projects(
    db: &Connection,
    workflow: Option<&str>,
) -> Result<BTreeMap<String, Project>> {
    let mut projects = BTreeMap::new();
    let mut query = db.prepare(
        "SELECT g.id, g.metadata->>'$.project', json_remove(w.body,'$.snapshots','$.history')
         FROM workflows w JOIN project_groups g ON g.id=w.group_id
         WHERE g.archived_at IS NULL AND w.body->>'$.archivedAt' IS NULL
           AND (?1 IS NULL OR g.id=(SELECT group_id FROM workflows WHERE id=?1))",
    )?;
    let mut rows = query.query([workflow])?;
    while let Some(row) = rows.next()? {
        let group: String = row.get(0)?;
        let project = projects.entry(group.clone()).or_insert(Project {
            group_id: group,
            project: row.get(1)?,
            flows: vec![],
            images: vec![],
            memory: vec![],
            preferences: Default::default(),
        });
        project
            .flows
            .push(serde_json::from_str::<Workflow>(&row.get::<_, String>(2)?)?);
    }
    Ok(projects)
}

fn catalog(tx: &Transaction) -> Result<BTreeMap<String, Flow>> {
    let mut result = BTreeMap::new();
    for project in active_projects(tx, None)?.values() {
        for flow in &project.flows {
            let graph = &flow.draft;
            let participants = project.participants(graph)?;
            let mut slots = BTreeMap::new();
            for node in &graph.nodes {
                let roles = node.roles(&graph.platforms, &graph.roles);
                for &i in &participants {
                    if roles[i] == "开发" {
                        let platform = &graph.platforms[i];
                        slots.insert(
                            (node.id.clone(), platform.name().to_owned()),
                            Slot {
                                name: node.name.clone(),
                                platform: platform.label().to_owned(),
                                done: !node.unconfigured && node.states[i] == "done",
                            },
                        );
                    }
                }
            }
            if !slots.is_empty() {
                result.insert(
                    graph.id.clone(),
                    Flow {
                        group: project.group_id.clone(),
                        project: project.project.clone(),
                        name: graph.name.clone(),
                        parent: graph.parent.as_ref().map(|link| link.workflow.clone()),
                        slots,
                        active: vec![],
                        last_acceptance: None,
                    },
                );
            }
        }
    }
    Ok(result)
}

// A failed attempt stops being actionable when the same node/platform is retried.
// Ignore heartbeats, logs and notification delivery events when identifying a notice.
const LATEST: &str = "
    WITH latest AS (
      SELECT max(rowid) AS last FROM runs GROUP BY workflow,node,platform
    )
    SELECT r.id, r.workflow, r.node, r.platform, r.status, r.phase, r.generation,
      r.lease_until, r.block_reason IS NOT NULL AS blocked,
      r.input->>'$.context.waitingForSubflow' IS NOT NULL AS waiting,
      r.auto_submit IS NOT NULL AS automatic, r.progress->>'$.percent' AS percent,
      substr(r.progress->>'$.summary',1,120) AS summary, r.agent,
      r.progress->>'$.recovery.stage' AS recovery_stage,r.progress->>'$.recovery.requestId' AS recovery_request,
      p.workflow IS NOT NULL AS paused, s.id AS ticket, s.status AS permission,
      s.updated AS permission_time, s.payload->>'$.deadline' AS deadline,
      m.id AS message, m.created_at AS message_time,
      m.body->>'$.kind' AS message_kind, e.sequence, coalesce(e.created_at,r.created_at) AS stamp,
      (SELECT CASE kind WHEN 'queued' THEN detail->>'$.execution.mode'
              WHEN 'dispatch' THEN detail->>'$.mode' END
         FROM run_events WHERE run=r.id AND kind IN ('queued','dispatch','handoff')
         ORDER BY sequence DESC LIMIT 1) AS route
    FROM latest JOIN runs r ON r.rowid=latest.last
    LEFT JOIN workflow_pauses p ON p.workflow=r.workflow
    LEFT JOIN session_requests s ON s.run=r.id AND s.kind='permission' AND s.ended IS NULL
      AND r.status='claimed' AND r.lease_until>unixepoch() AND s.payload->>'$.deadline'>unixepoch()
      AND s.payload->>'$.owner.attempt'=r.attempt AND s.payload->>'$.owner.generation'=r.generation
      AND NOT EXISTS(SELECT 1 FROM invalid_proxy_leases WHERE run=r.id)
    LEFT JOIN agent_messages m ON m.sequence=(
      SELECT max(sequence) FROM agent_messages WHERE workflow=r.workflow AND run=r.id
        AND recipient='main' AND acknowledged_at IS NULL AND body->>'$.kind' IN ('decision','conflict'))
    LEFT JOIN run_events e ON e.sequence=(
      SELECT max(sequence) FROM run_events WHERE run=r.id AND kind IN
        ('queued','claimed','review','failed','accepted','rejected','blocked','unblocked',
         'auto_paused','handoff','released','git_interrupted','checks_failed','implemented'))
    WHERE r.status IN ('claimed','queued','review','failed','rejected','accepted')
    ORDER BY r.rowid DESC";

fn stage(row: &rusqlite::Row<'_>, status: &str, expired: bool) -> rusqlite::Result<&'static str> {
    let recovery = match row.get::<_, Option<String>>("recovery_stage")?.as_deref() {
        Some("diagnosing") => Some("diagnosing"),
        Some("retesting") => Some("retesting"),
        Some("recovering") => Some("recovering"),
        Some("coordinating") => Some("coordinating"),
        _ => None,
    };
    if let Some(permission) = row.get::<_, Option<String>>("permission")? {
        return Ok(match permission.as_str() {
            "assisting"
                if row.get::<_, Option<String>>("recovery_request")?
                    == row.get::<_, Option<String>>("ticket")? =>
            {
                recovery.unwrap_or("assisting")
            }
            "user" => "permission",
            "paused" => "resume",
            "assisting" => "assisting",
            _ => "assistance",
        });
    }
    if let Some(kind) = row.get::<_, Option<String>>("message_kind")?
        && matches!(status, "claimed" | "queued" | "review")
    {
        return Ok(if kind == "conflict" {
            "conflict"
        } else {
            "decision"
        });
    }
    Ok(match status {
        "failed" => "failed",
        "rejected" => "rejected",
        "review" if row.get("automatic")? => "applying",
        "review" => "review",
        "queued" if row.get("blocked")? => "blocked",
        "queued" if row.get("paused")? => "paused",
        "queued" if row.get("waiting")? => "waiting",
        "queued" if row.get::<_, Option<String>>("route")?.as_deref() == Some("manual") => "manual",
        "queued" => "queued",
        _ if expired => "expired",
        "claimed" if recovery.is_some() => recovery.unwrap(),
        _ => match row.get::<_, String>("phase")?.as_str() {
            "repair" => "repair",
            "verify" => "verify",
            _ => "running",
        },
    })
}

impl ActivityMonitor {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(crate::storage::LEASE_VIEWS)?;
        Ok(Self {
            db,
            version: None,
            revision: None,
            catalog: BTreeMap::new(),
            next_expiry: None,
        })
    }

    /// None means no change. data_version is meaningful only on this connection.
    pub fn poll(&mut self, force: bool) -> Result<Option<Value>> {
        let version: u64 = self.db.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        let now: i64 = self.db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
        if !force && self.version == Some(version) && self.next_expiry.is_none_or(|time| time > now)
        {
            return Ok(None);
        }
        let tx = self.db.transaction()?;
        let revision = crate::storage::revision(&tx)?;
        if self.revision != Some(revision) {
            self.catalog = catalog(&tx)?;
            self.revision = Some(revision);
        }
        let mut flows = self.catalog.clone();
        let mut next_expiry = None;
        let mut query = tx.prepare_cached(LATEST)?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let workflow: String = row.get("workflow")?;
            let Some(flow) = flows.get_mut(&workflow) else {
                continue;
            };
            let node: String = row.get("node")?;
            let key = (node.clone(), row.get("platform")?);
            let Some(slot) = flow.slots.get_mut(&key) else {
                continue;
            };
            let status: String = row.get("status")?;
            let run: String = row.get("id")?;
            let stamp: i64 = row.get("stamp")?;
            if status == "accepted" {
                if slot.done
                    && flow
                        .last_acceptance
                        .as_ref()
                        .is_none_or(|(at, _)| *at < stamp)
                {
                    flow.last_acceptance = Some((stamp, run));
                }
                continue;
            }
            slot.done = false;
            let lease: Option<i64> = row.get("lease_until")?;
            let deadline: Option<i64> = row.get("deadline")?;
            for time in [lease, deadline].into_iter().flatten().filter(|t| *t > now) {
                next_expiry = Some(next_expiry.map_or(time, |previous: i64| previous.min(time)));
            }
            let stage = stage(row, &status, lease.is_some_and(|t| t <= now))?;
            let (event, time) = match stage {
                "decision" | "conflict" => {
                    (row.get::<_, String>("message")?, row.get("message_time")?)
                }
                "permission" | "resume" => (row.get("ticket")?, row.get("permission_time")?),
                _ => (
                    row.get::<_, Option<u64>>("sequence")?
                        .unwrap_or_default()
                        .to_string(),
                    stamp,
                ),
            };
            let generation: u64 = row.get("generation")?;
            flow.active.push(json!({
                "id":run, "node":node, "name":slot.name,"platform":slot.platform,
                "stage":stage, "event":format!("{run}/{generation}/{stage}/{event}"), "time":time,
                "agent":row.get::<_, Option<String>>("agent")?,
                "percent":row.get::<_, Option<f64>>("percent")?,
                "summary":row.get::<_, Option<String>>("summary")?
            }));
        }
        // A parent still needs integration while an applicable child is in progress.
        let mut incomplete = std::collections::BTreeSet::new();
        for (id, flow) in &flows {
            if flow.slots.values().any(|slot| !slot.done) {
                let mut current = Some(id);
                while let Some(key) = current {
                    if !incomplete.insert(key) {
                        break;
                    }
                    current = flows.get(key).and_then(|f| f.parent.as_ref());
                }
            }
        }
        let mut items = vec![];
        for (id, flow) in &flows {
            let done = flow.slots.values().filter(|s| s.done).count();
            let complete = !incomplete.contains(id);
            if flow.active.is_empty() && (!complete || flow.last_acceptance.is_none()) {
                continue;
            }
            items.push(json!({
                "id":id, "name":flow.name, "group":flow.group, "project":flow.project,
                "parent":flow.parent, "done":done, "total":flow.slots.len(), "tasks":flow.active,
                "completion":flow.last_acceptance.as_ref().filter(|_| complete)
                    .map(|(time,run)| json!({"time":time,"run":run}))
            }));
        }
        self.version = Some(version);
        self.next_expiry = next_expiry;
        Ok(Some(json!({"flows":items})))
    }
}
