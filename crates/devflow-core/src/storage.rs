use std::{collections::HashMap, fs, path::Path, time::Duration};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Error, Graph, Project, ProjectView, Record, Result, Snapshot, Workflow};

pub struct Store(pub(crate) Connection);

/// A canvas edit replaces only the changed draft(s), each with a local image table.
/// Stored snapshots and all other workflows remain owned by the store.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftUpdate {
    pub group_id: String,
    pub drafts: Vec<Draft>,
    pub memory: Option<Vec<Value>>,
    pub view: ProjectView,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub graph: Graph,
    pub images: Vec<String>,
}

fn remap_images(graph: &mut Graph, source: &[String], images: &mut Vec<String>) -> Result<()> {
    for plan in graph.nodes.iter_mut().flat_map(|node| &mut node.plans) {
        if let Some(index) = &mut plan.screenshot {
            let image = source
                .get(*index)
                .ok_or_else(|| Error::invalid("图片索引错误"))?;
            *index = match images.iter().position(|item| item == image) {
                Some(id) => id,
                None => {
                    images.push(image.clone());
                    images.len() - 1
                }
            };
        }
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct State {
    pub revision: u64,
    pub project: Project,
    pub config: crate::ProjectConfig,
}

#[derive(Debug, Serialize)]
pub struct Publication {
    pub revision: u64,
    pub snapshot: Snapshot,
    pub event: Record,
}

pub(crate) fn revision(db: &Connection) -> Result<u64> {
    Ok(
        db.query_row("SELECT coalesce(max(revision), 0) FROM project", [], |r| {
            r.get(0)
        })?,
    )
}

pub(crate) fn check_revision(db: &Connection, expected: u64) -> Result<()> {
    let actual = revision(db)?;
    if expected != actual {
        return Err(Error::Conflict { actual });
    }
    Ok(())
}

pub(crate) fn read_project(db: &Connection) -> Result<State> {
    let (revision, meta, group_id, config): (u64, String, String, String) = db
        .query_row(
            "SELECT revision, metadata, g.id, config FROM project CROSS JOIN selected_group g",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| Error::Missing("尚未创建项目".into()))?;
    let mut project: Project = serde_json::from_str(&meta)?;
    project.group_id = group_id;
    let mut query = db.prepare("SELECT body FROM workflows WHERE group_id=? ORDER BY position")?;
    for row in query.query_map([&project.group_id], |r| r.get::<_, String>(0))? {
        project.flows.push(serde_json::from_str(&row?)?);
    }
    if let Some(view) = ProjectView::load(db, &project.group_id)? {
        view.apply(&mut project)?;
    }
    Ok(State {
        revision,
        project,
        config: serde_json::from_str(&config)?,
    })
}

impl Store {
    pub fn database_path(&self) -> Result<&Path> {
        self.0
            .path()
            .filter(|p| !p.is_empty())
            .map(Path::new)
            .ok_or_else(|| Error::invalid("后台运行需要本机数据库文件"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        // SQLite requires foreign keys to be disabled outside the transaction
        // while replacing the runs table referenced by events and schedules.
        db.pragma_update(None, "foreign_keys", false)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = tx.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))?;
        if version > 20 {
            return Err(Error::invalid("数据库版本较新，请升级 DevFlow"));
        }
        if version == 0 {
            tx.execute_batch(include_str!("schema.sql"))?;
        }
        if version < 2 {
            tx.execute_batch(include_str!("runs.sql"))?;
        }
        if version < 3 {
            crate::groups::migrate(&tx)?;
        }
        if version < 4 {
            tx.execute_batch(include_str!("execution.sql"))?;
        }
        if version < 5 {
            tx.execute_batch(include_str!("listeners.sql"))?;
        }
        if version < 6 {
            tx.execute_batch(include_str!("workers.sql"))?;
        }
        if version < 7 {
            tx.execute_batch(include_str!("git.sql"))?;
        }
        if version < 8 {
            tx.execute_batch(include_str!("acceptance.sql"))?;
        }
        if version < 9 {
            // Existing inline layouts remain readable until the next save.
            tx.execute_batch(
                "CREATE TABLE project_views (
                group_id TEXT PRIMARY KEY REFERENCES project_groups(id),
                body TEXT NOT NULL CHECK(json_valid(body))
            );
            PRAGMA user_version = 9;",
            )?;
        }
        if version < 10 {
            let objects = tx
                .prepare(
                    "SELECT sql FROM sqlite_schema WHERE tbl_name='runs'
                AND type IN ('index','trigger') AND sql IS NOT NULL",
                )?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            tx.execute_batch(include_str!("platforms.sql"))?;
            for sql in objects {
                tx.execute_batch(&sql)?;
            }
            if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
                return Err(Error::invalid("数据库迁移失败，任务引用不完整"));
            }
            tx.pragma_update(None, "user_version", 10)?;
        }
        if version < 11 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS composer_replies(
                workflow TEXT PRIMARY KEY REFERENCES workflows(id),
                request_id TEXT NOT NULL, reply TEXT CHECK(json_valid(reply))
            );
            PRAGMA user_version = 11;",
            )?;
        }
        if version < 12 {
            tx.execute_batch(include_str!("swarm.sql"))?;
        }
        if version < 13 {
            tx.execute_batch(include_str!("collaboration.sql"))?;
        }
        if version < 14 {
            tx.execute_batch(include_str!("coordination.sql"))?;
        }
        if version < 15 {
            if !tx
                .prepare(
                    "SELECT 1 FROM pragma_table_info('coordinator_hosts') WHERE name='native'",
                )?
                .exists([])?
            {
                tx.execute_batch(
                    "ALTER TABLE coordinator_hosts ADD COLUMN native INTEGER NOT NULL DEFAULT 0",
                )?;
            }
            tx.pragma_update(None, "user_version", 15)?;
        }
        if version < 20 {
            let existing = tx
                .prepare("SELECT 1 FROM pragma_table_info('session_requests') WHERE name='thread'")?
                .exists([])?;
            let legacy = existing
                && !tx
                    .prepare(
                        "SELECT 1 FROM pragma_table_info('session_requests') WHERE name='provider'",
                    )?
                    .exists([])?;
            if existing {
                tx.execute_batch(
                    "DROP TRIGGER IF EXISTS composer_superseded;
                    DROP TRIGGER IF EXISTS session_binding_changed;
                    DROP TRIGGER IF EXISTS session_run_event;
                    DROP INDEX IF EXISTS session_inbox;
                    DROP INDEX IF EXISTS session_workflow;
                    DROP INDEX IF EXISTS session_task;
                    DROP INDEX IF EXISTS session_wake;
                    DROP TRIGGER IF EXISTS failure_delivery_changed;
                    DROP TRIGGER IF EXISTS notice_resolved;
                    DROP INDEX IF EXISTS session_failure;
                    DROP INDEX IF EXISTS session_notice;
                    DROP INDEX IF EXISTS active_assistance;
                    DROP TRIGGER IF EXISTS assistance_invalidated;
                    DROP TRIGGER IF EXISTS assistance_policy_changed;
                    DROP TRIGGER IF EXISTS assistance_closed;
                    ALTER TABLE session_requests RENAME TO session_requests_old;",
                )?;
            }
            tx.execute_batch(include_str!("session_requests.sql"))?;
            if legacy {
                tx.execute_batch("INSERT INTO session_requests
                    (id,workflow,run,node,kind,provider,thread,transport,revision,payload,status,delivery,
                     turn,answer,result,created,updated,ended,dismissed)
                    SELECT id,workflow,run,node,kind,'codex',thread,
                      CASE transport WHEN 'queue' THEN 'codex_queue' ELSE 'cli_resume' END,
                      revision,payload,status,delivery,turn,answer,result,created,updated,ended,dismissed
                    FROM session_requests_old ORDER BY rowid;")?;
            } else if existing {
                // response_mode is generated. Keep FIFO order for outstanding native tasks.
                tx.execute_batch("INSERT INTO session_requests
                    (id,workflow,run,node,kind,provider,thread,host_scope,transport,received_at,
                     revision,payload,status,delivery,turn,answer,result,created,updated,ended,dismissed)
                    SELECT id,workflow,run,node,kind,provider,thread,host_scope,transport,received_at,
                     revision,payload,status,delivery,turn,answer,result,created,updated,ended,dismissed
                    FROM session_requests_old ORDER BY rowid;")?;
            }
            if existing {
                tx.execute_batch("DROP TABLE session_requests_old;")?;
            }
        }
        // Older versions omitted false when saving the setting. A recorded
        // group edit distinguishes an explicit opt-out from a missing default.
        tx.execute(
            "UPDATE project_groups AS g SET config=json_set(config,'$.autoCleanWorktrees',
               json(coalesce((SELECT request->'$.group.config.autoCleanWorktrees'
                  FROM run_requests WHERE response->>'$.group.id'=g.id
                    AND json_type(request,'$.group.config.autoCleanWorktrees') IN ('true','false')
                  ORDER BY rowid DESC LIMIT 1),'true')))
             WHERE json_type(config,'$.autoCleanWorktrees') IS NULL",
            [],
        )?;
        tx.commit()?;
        db.pragma_update(None, "foreign_keys", true)?;
        // Per-connection targeting lets the CLI work in a group without
        // changing the desktop's selected group.
        db.execute_batch(
            "CREATE TEMP TABLE group_scope(slot INTEGER PRIMARY KEY, id TEXT NOT NULL);
            CREATE TEMP VIEW selected_group AS SELECT * FROM project_groups
            WHERE id=coalesce((SELECT id FROM group_scope),(SELECT current_group FROM project))
            AND archived_at IS NULL;
            CREATE TEMP VIEW group_workflows_view AS SELECT * FROM workflows
            WHERE group_id=(SELECT id FROM selected_group);
            CREATE TEMP VIEW pending_session_previews AS
            SELECT s.id,s.workflow,s.payload,s.result FROM session_requests s
            JOIN group_workflows_view w ON w.id=s.workflow
            JOIN composer_replies c ON c.workflow=s.workflow AND c.request_id=''
              AND c.reply->>'$.requestId'=s.id
            WHERE s.kind='compose' AND s.status='completed' AND s.dismissed=0
              AND json_array_length(s.result,'$.operations')>0
              AND w.body->>'$.archivedAt' IS NULL
              AND w.body->>'$.mainAgent.provider'=s.provider
              AND w.body->>'$.mainAgent.sessionId'=s.thread
              AND w.body->>'$.mainAgent.source'=s.payload->>'$.session.source'
              AND w.body->>'$.mainAgent.cwd'=s.payload->>'$.session.cwd'
              AND NOT EXISTS(SELECT 1 FROM run_requests r WHERE r.id=s.id);
            CREATE TEMP VIEW routed_runs AS SELECT r.rowid AS rowid,r.*,
            (SELECT coalesce(settings->>'$.sourcePolicy','smart') FROM workflow_instances
             WHERE id=r.input->>'$.instanceId') AS source_policy,
            (SELECT CASE e.kind WHEN 'dispatch' THEN e.detail
                WHEN 'queued' THEN json_extract(e.detail,'$.execution') END
             FROM run_events e WHERE e.run=r.id AND e.kind IN ('dispatch','queued','handoff')
             ORDER BY e.sequence DESC LIMIT 1) AS route FROM runs r;",
        )?;
        db.execute_batch(LEASE_VIEWS)?;
        db.execute_batch(include_str!("wake_queue.sql"))?;
        let mut store = Self(db);
        store.recover_git()?;
        Ok(store)
    }

    pub(crate) fn request_receipt(
        tx: &Connection,
        request_id: &str,
        request: Value,
        preview: bool,
    ) -> Result<(String, Option<Value>)> {
        if request_id.trim().is_empty() {
            return Err(Error::invalid("请求 ID 不能为空"));
        }
        let mut request = request;
        if let Some(scope) = tx
            .query_row("SELECT id FROM group_scope", [], |r| r.get::<_, String>(0))
            .optional()?
        {
            request["projectId"] = json!(scope);
        }
        let request = request.to_string();
        let receipt: Option<(String, String)> = tx
            .query_row(
                "SELECT request,response FROM run_requests WHERE id=?",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((original, response)) = receipt {
            if original != request {
                return Err(Error::RequestMismatch);
            }
            if preview {
                return Err(Error::invalid(
                    "请求已提交，可使用原参数去掉 --dry-run 重试以获取回执",
                ));
            }
            return Ok((request, Some(serde_json::from_str(&response)?)));
        }
        Ok((request, None))
    }

    // The request receipt, state transition and events commit together. Reads
    // and retries never extend an owner's lease implicitly.
    pub(crate) fn write_request(
        &mut self,
        request_id: &str,
        request: Value,
        preview: bool,
        operation: impl FnOnce(&Transaction) -> Result<Value>,
    ) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (request, cached) = Self::request_receipt(&tx, request_id, request, preview)?;
        if let Some(response) = cached {
            return Ok(response);
        }
        let response = operation(&tx)?;
        if preview {
            tx.rollback()?;
            return Ok(response);
        }
        tx.execute(
            "INSERT INTO run_requests(id,request,response) VALUES(?,?,?)",
            params![request_id, request, response.to_string()],
        )?;
        tx.commit()?;
        Ok(response)
    }

    pub fn revision(&self) -> Result<u64> {
        revision(&self.0)
    }

    pub fn read(&self) -> Result<State> {
        let tx = self.0.unchecked_transaction()?;
        let state = read_project(&tx)?;
        tx.commit()?;
        Ok(state)
    }

    pub fn backup(&self) -> Result<String> {
        self.0
            .query_row("SELECT original FROM legacy_backup", [], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::Missing("未找到迁移前的备份".into()))
    }

    pub fn import(&mut self, raw: &str) -> Result<u64> {
        let (mut project, catalog) = Project::parse_backup(raw)?;
        for flow in &mut project.flows {
            let mut highest = flow.draft.published;
            for snap in &mut flow.snapshots {
                mark_demo(&mut snap.body);
                if is_release(snap) {
                    highest = highest.max(snap.body.published);
                }
            }
            flow.draft.published = highest;
            mark_demo(&mut flow.draft);
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_revision(&tx, 0)?;
        tx.execute("INSERT INTO legacy_backup(id,original) VALUES(1,?)", [raw])?;
        project.group_id = crate::groups::initialize(&tx, &project.project)?;
        if let Some(mut catalog) = catalog {
            crate::categories::normalize(&mut catalog)?;
            tx.execute(
                "UPDATE project_groups SET config=? WHERE id=?",
                params![
                    json!({"workflowCategories":catalog}).to_string(),
                    project.group_id
                ],
            )?;
        }
        let revision = persist(&tx, project, 0, "import", None)?;
        tx.commit()?;
        Ok(revision)
    }

    pub fn save(&mut self, expected: u64, mut project: Project) -> Result<u64> {
        project.normalize()?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_revision(&tx, expected)?;
        guard_git_history(&tx, &project)?;
        let revision = persist(&tx, project, expected, "save", None)?;
        tx.commit()?;
        Ok(revision)
    }

    pub fn save_drafts(&mut self, expected: u64, update: DraftUpdate) -> Result<u64> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_revision(&tx, expected)?;
        let mut project = read_project(&tx)?.project;
        if project.group_id != update.group_id {
            return Err(Error::invalid("草稿属于另一项目组"));
        }
        // A replacement graph has no coordinates. Keep existing positions when
        // the client only sends a partial layout or updates project memory.
        let prior_view = ProjectView::take(&mut project);
        if let Some(memory) = update.memory {
            project.memory = memory;
        }
        let mut seen = std::collections::HashSet::new();
        for Draft { mut graph, images } in update.drafts {
            if graph.extra.contains_key("snapshots") {
                return Err(Error::invalid("草稿不能覆盖工作流快照"));
            }
            if !seen.insert(graph.id.clone()) || graph.archived_at.is_some() {
                return Err(Error::invalid("重复或已归档的草稿"));
            }
            remap_images(&mut graph, &images, &mut project.images)?;
            if let Some(flow) = project.flows.iter_mut().find(|f| f.draft.id == graph.id) {
                if flow.draft.archived_at.is_some() {
                    return Err(Error::invalid("请先恢复已归档的工作流"));
                }
                flow.draft = graph;
            } else {
                project.flows.push(Workflow {
                    draft: graph,
                    snapshots: vec![],
                    main_agent: None,
                });
            }
        }
        // Removing the last reference to an image must not shift snapshot references.
        compact_images(&mut project)?;
        prior_view.apply(&mut project)?;
        update.view.apply(&mut project)?;
        project.normalize()?;
        guard_git_history(&tx, &project)?;
        let revision = persist(&tx, project, expected, "save", None)?;
        tx.commit()?;
        Ok(revision)
    }

    pub fn publish(&mut self, id: &str, expected: u64) -> Result<Publication> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_revision(&tx, expected)?;
        let mut project = read_project(&tx)?.project;
        let index = project
            .flows
            .iter()
            .position(|f| f.draft.id == id)
            .ok_or_else(|| Error::Missing("工作流不存在".into()))?;
        let draft = &mut project.flows[index].draft;
        draft.published = draft
            .published
            .checked_add(1)
            .ok_or_else(|| Error::invalid("版本号超出范围"))?;
        let graph = draft.release()?;
        let subflows = project.release_children(&graph)?;
        let workflow = &mut project.flows[index];
        let time: String = tx.query_row(
            "SELECT strftime('%m/%d %H:%M','now','localtime')",
            [],
            |r| r.get(0),
        )?;
        let event = Record {
            label: format!("发布本地版本 v{}", graph.published),
            note: format!("包含 {} 个节点", graph.nodes.len()),
            time: format!("{time} · 本地"),
            extra: Default::default(),
        };
        workflow.draft.history.insert(0, event.clone());
        let snapshot = Snapshot {
            id: Uuid::new_v4().to_string(),
            name: format!("发布 v{}", graph.published),
            time,
            body: graph,
            subflows,
        };
        insert_release(&tx, &snapshot, &project.images, "local")?;
        workflow.snapshots.insert(0, snapshot.clone());
        let revision = persist(&tx, project, expected, "publish", Some(id))?;
        tx.commit()?;
        Ok(Publication {
            revision,
            snapshot,
            event,
        })
    }

    pub fn release(&self, id: &str, version: Option<u32>) -> Result<Value> {
        let result = self.0.query_row(
            "SELECT body, source, created_at FROM releases WHERE workflow=?1 AND workflow IN (SELECT id FROM group_workflows_view) AND (?2 IS NULL OR version=?2)
             ORDER BY version DESC LIMIT 1", params![id,version],
            |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,i64>(2)?))
        ).optional()?.ok_or_else(|| Error::Missing("找不到对应的发布快照，请先发布工作流".into()))?;
        let body: Value = serde_json::from_str(&result.0)?;
        Ok(json!({"workflow":body, "source":result.1, "createdAt":result.2}))
    }

    pub fn versions(&self, id: &str) -> Result<Vec<Value>> {
        let mut query = self.0.prepare(
            "SELECT version, source, created_at FROM releases WHERE workflow=? AND workflow IN (SELECT id FROM group_workflows_view) ORDER BY version DESC")?;
        let rows = query.query_map([id], |r| Ok(json!({
            "version":r.get::<_,u32>(0)?, "source":r.get::<_,String>(1)?, "createdAt":r.get::<_,i64>(2)?
        })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn plan_history(&self, workflow: &str, node: &str, plan: &str) -> Result<Vec<Value>> {
        let mut query = self.0.prepare(
            "SELECT revision, content FROM plan_revisions WHERE workflow=? AND node=? AND plan=? AND workflow IN (SELECT id FROM group_workflows_view) ORDER BY revision")?;
        let mut history = Vec::new();
        for row in query.query_map([workflow, node, plan], |r| {
            Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?))
        })? {
            let (revision, content) = row?;
            let content: Value = serde_json::from_str(&content)?;
            history.push(json!({"revision":revision,"content":content}));
        }
        Ok(history)
    }
}

// Restoring a canvas snapshot must not silently promote an older plan
// while the target branch still contains the newer implementation.
pub(crate) fn guard_git_history(db: &Connection, project: &Project) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT node,platform,json_extract(body,'$.toPlan'),json_extract(body,'$.toRun')
        FROM git_operations WHERE seq IN (SELECT max(seq) FROM git_operations
        WHERE workflow=? AND phase='applied' GROUP BY node,platform)",
    )?;
    for flow in &project.flows {
        let mut rows = stmt.query([&flow.draft.id])?;
        while let Some(row) = rows.next()? {
            let node_id: String = row.get(0)?;
            let Some(node) = flow.draft.nodes.iter().find(|n| n.id == node_id) else {
                continue;
            };
            let platform: crate::Platform = row.get::<_, String>(1)?.parse()?;
            let live = &node.live[platform.index_in(&flow.draft.platforms)?];
            let expected: Option<String> = row.get(3)?;
            let run = node
                .extra
                .get("acceptedRuns")
                .and_then(|runs| runs[platform.name()].as_str());
            if live != &Some(crate::PlanRef::Id(row.get(2)?)) || run != expected.as_deref() {
                return Err(Error::invalid(format!(
                    "「{}」已有 Git 生效记录，请通过方案回退切换版本",
                    node.name
                )));
            }
        }
    }
    Ok(())
}

fn is_release(snap: &Snapshot) -> bool {
    snap.body.published > 0 && snap.name == format!("发布 v{}", snap.body.published)
}

// The old app could reuse a version after restoring a snapshot. Keep all
// originals, but only offer unambiguous published graphs to agent readers.
fn migrate_releases(tx: &Transaction, flow: &Workflow, images: &[String]) -> Result<()> {
    let mut releases = HashMap::new();
    for snap in flow.snapshots.iter().filter(|s| is_release(s)) {
        releases
            .entry(snap.body.published)
            .and_modify(|candidate| *candidate = None)
            .or_insert(Some(snap));
    }
    for snap in releases.into_values().flatten() {
        let graph = &snap.body;
        if !graph.nodes.is_empty()
            && graph
                .nodes
                .iter()
                .all(|node| !node.unconfigured && node.plans.iter().all(|plan| !plan.unconfigured))
        {
            insert_release(tx, snap, images, "prototype")?;
        }
    }
    Ok(())
}

fn mark_demo(graph: &mut Graph) {
    let history = graph
        .history
        .iter_mut()
        .chain(graph.nodes.iter_mut().flat_map(|n| &mut n.history));
    for record in history {
        record
            .extra
            .entry("source")
            .or_insert_with(|| json!("prototype"));
    }
}

pub(crate) fn frozen_graph(graph: &Graph, images: &[String]) -> Result<Value> {
    // Published versions own their images. Reordering a draft's image table
    // later must never change historical evidence.
    let mut body = serde_json::to_value(graph)?;
    for node in body["nodes"].as_array_mut().unwrap() {
        for plan in node["plans"].as_array_mut().unwrap() {
            if let Some(index) = plan["screenshot"].as_u64() {
                plan["screenshot"] = Value::String(images[index as usize].clone());
            }
        }
    }
    Ok(body)
}

fn insert_release(
    tx: &Transaction,
    snapshot: &Snapshot,
    images: &[String],
    source: &str,
) -> Result<()> {
    let graph = &snapshot.body;
    let mut body = frozen_graph(graph, images)?;
    if !snapshot.subflows.is_empty() {
        body["subflows"] = Value::Array(
            snapshot
                .subflows
                .iter()
                .map(|child| frozen_graph(child, images))
                .collect::<Result<_>>()?,
        );
    }
    tx.execute(
        "INSERT INTO releases(workflow,version,source,body) VALUES(?,?,?,?)",
        params![graph.id, graph.published, source, body.to_string()],
    )?;
    Ok(())
}

fn record_plans(tx: &Transaction, workflow: &Workflow, revision: u64) -> Result<()> {
    let mut query = tx.prepare_cached(
        "INSERT INTO plan_revisions(workflow,node,plan,revision,content)
         SELECT ?1,?2,?3,?4,?5 WHERE ?5 IS NOT (
              SELECT content FROM plan_revisions WHERE workflow=?1 AND node=?2 AND plan=?3
              ORDER BY revision DESC LIMIT 1)",
    )?;
    for node in &workflow.draft.nodes {
        for plan in node.plans.iter().filter(|p| !p.unconfigured) {
            let mut content =
                json!({"title":plan.title,"description":plan.description,"note":plan.note});
            if let Some(diagram) = &plan.diagram {
                content["diagram"] = json!(diagram);
            }
            query.execute(params![
                workflow.draft.id,
                node.id,
                plan.id,
                revision,
                content.to_string()
            ])?;
        }
    }
    Ok(())
}

pub(crate) fn persist_with_stale_runs(
    tx: &Transaction,
    project: Project,
    previous: u64,
    kind: &str,
) -> Result<(u64, Vec<String>)> {
    let sequence: i64 = tx.query_row(
        "SELECT coalesce(max(sequence),0) FROM run_events",
        [],
        |r| r.get(0),
    )?;
    let revision = persist(tx, project, previous, kind, None)?;
    let mut query =
        tx.prepare("SELECT run FROM run_events WHERE sequence>? AND kind='stale' ORDER BY run")?;
    let stale = query
        .query_map([sequence], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((revision, stale))
}

fn compact_images(project: &mut Project) -> Result<()> {
    let previous = std::mem::take(&mut project.images);
    for flow in &mut project.flows {
        remap_images(&mut flow.draft, &previous, &mut project.images)?;
        for snapshot in &mut flow.snapshots {
            remap_images(&mut snapshot.body, &previous, &mut project.images)?;
            for child in &mut snapshot.subflows {
                remap_images(child, &previous, &mut project.images)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn delete_workflow(
    tx: &Transaction,
    mut project: Project,
    index: usize,
    expected: u64,
) -> Result<u64> {
    project.recheck_parents(project.flows[index].draft.parent.clone())?;
    let mut removal = project.descendants(&project.flows[index].draft.id);
    removal.push(index);
    removal.sort_unstable();
    for index in removal.into_iter().rev() {
        let id = project.flows.remove(index).draft.id;
        delete_workflow_records(tx, &mut project, id)?;
    }
    compact_images(&mut project)?;
    persist(tx, project, expected, "delete", None)
}

fn delete_workflow_records(tx: &Transaction, project: &mut Project, id: String) -> Result<()> {
    // The same write transaction fences off new claims, worker starts and Git decisions.
    if tx
        .prepare(
            "SELECT 1 FROM runs r WHERE r.workflow=?1 AND (
            r.status IN ('queued','claimed','review') OR EXISTS(
                SELECT 1 FROM runner_workers w WHERE w.run=r.id))
         UNION ALL SELECT 1 FROM git_operations WHERE workflow=?1 AND phase='pending'",
        )?
        .exists([&id])?
    {
        return Err(Error::invalid(
            "请先完成或取消工作流中的任务，并等待 Agent 退出及 Git 操作完成",
        ));
    }
    tx.execute(
        "UPDATE agent_listeners SET stopped_reason='工作流已删除',pid=NULL,attempt=NULL,session=NULL
         WHERE group_id=? AND json_extract(config,'$.workflow')=?",
        params![project.group_id, id],
    )?;
    // A paused schedule points back at its last run. Delete both ends together.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    for statement in [
        "DELETE FROM run_schedules WHERE id IN (SELECT schedule FROM runs WHERE workflow=?)",
        "DELETE FROM run_artifacts WHERE run IN (SELECT id FROM runs WHERE workflow=?)",
        "DELETE FROM run_events WHERE run IN (SELECT id FROM runs WHERE workflow=?)",
        "DELETE FROM runs WHERE workflow=?",
        "DELETE FROM workflow_instances WHERE workflow=?",
        "DELETE FROM workflow_pauses WHERE workflow=?",
        "DELETE FROM git_operations WHERE workflow=?",
        "DELETE FROM releases WHERE workflow=?",
        "DELETE FROM plan_revisions WHERE workflow=?",
        "DELETE FROM composer_replies WHERE workflow=?",
        "DELETE FROM workflows WHERE id=?",
    ] {
        tx.execute(statement, [&id])?;
    }
    if project.preferences.get("current").and_then(Value::as_str) == Some(&id) {
        let next = project
            .flows
            .iter()
            .find(|f| f.draft.archived_at.is_none() && f.draft.parent.is_none());
        project
            .preferences
            .insert("current".into(), json!(next.map(|f| &f.draft.id)));
        project.preferences.insert("selection".into(), Value::Null);
        project.preferences.insert("focused".into(), json!(-1));
        project.preferences.remove("focusedPlan");
    }
    if let Some(agents) = project
        .preferences
        .get_mut("composerAgents")
        .and_then(Value::as_object_mut)
    {
        agents.remove(&id);
    }
    Ok(())
}

pub(crate) fn persist(
    tx: &Transaction,
    mut project: Project,
    previous: u64,
    kind: &str,
    publishing: Option<&str>,
) -> Result<u64> {
    let group_id = if previous == 0 && kind != "import" {
        crate::groups::initialize(tx, &project.project)?
    } else {
        let id = crate::groups::selected(tx)?;
        if !project.group_id.is_empty() && project.group_id != id {
            return Err(Error::invalid("工程存档属于另一项目组"));
        }
        id
    };
    project.group_id = group_id.clone();
    let view = ProjectView::take(&mut project);
    if kind == "author" && !project.images.is_empty() {
        // Replacing a picture with a diagram may release the draft's last image reference.
        compact_images(&mut project)?;
    }
    let mut images_changed = false;
    if previous == 0 {
        let raw: String = tx.query_row(
            "SELECT config FROM project_groups WHERE id=?",
            [&group_id],
            |r| r.get(0),
        )?;
        let config: crate::ProjectConfig = serde_json::from_str(&raw)?;
        for flow in &project.flows {
            config.check_category(flow.draft.category_id())?;
        }
    }
    if kind == "save" && previous > 0 {
        let State {
            project: mut prior,
            config,
            ..
        } = read_project(tx)?;
        ProjectView::take(&mut prior);
        // Raw project/draft saves also serve undo and redo. A shorter prefix
        // can undo an append, but existing slots must never change identity.
        let old_graphs: HashMap<_, _> = prior
            .flows
            .iter()
            .map(|flow| (&flow.draft.id, &flow.draft))
            .collect();
        for flow in &mut project.flows {
            let draft = &mut flow.draft;
            config.check_category(draft.category_id())?;
            let new_tree = !old_graphs.contains_key(&draft.id)
                && draft
                    .parent
                    .as_ref()
                    .is_some_and(|p| !old_graphs.contains_key(&p.workflow));
            if !new_tree
                && draft.parent.as_ref()
                    != old_graphs.get(&draft.id).and_then(|g| g.parent.as_ref())
            {
                return Err(Error::invalid("请通过子工作流操作更改归属"));
            }
            if let Some(old) = old_graphs.get(&draft.id)
                && !old.nodes.is_empty()
                && !draft.nodes.is_empty()
                && old
                    .platforms
                    .iter()
                    .zip(&draft.platforms)
                    .any(|(a, b)| a != b)
            {
                return Err(Error::invalid("已有任务的工作流不能替换或重排开发目标"));
            }
            if let Some(old) = old_graphs.get(&draft.id) {
                draft.recheck_definitions(old)?;
            }
        }
        images_changed = project.images != prior.images;
        if project == prior {
            view.write(tx, &group_id)?;
            return Ok(previous);
        }
    }
    view.write(tx, &group_id)?;
    let mut query =
        tx.prepare("SELECT id, json_extract(body,'$.published') FROM group_workflows_view")?;
    let mut existing = query
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let revision = previous + 1;
    let hierarchy = project.flows.iter().any(|flow| flow.draft.parent.is_some());
    let mut revalidate = Vec::new();
    for (position, flow) in project.flows.iter().enumerate() {
        let draft = &flow.draft;
        let prior = existing.remove(&draft.id);
        if prior.is_none()
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflows WHERE id=?)",
                [&draft.id],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(Error::invalid("工作流 ID 已属于其他项目组"));
        }
        let old = prior.unwrap_or(0);
        if kind != "import" && draft.published != old + u32::from(publishing == Some(&draft.id)) {
            return Err(Error::invalid("发布编号只能通过发布操作更新"));
        }
        let changes = tx.execute(
            "INSERT INTO workflows(id,position,body,group_id) VALUES(?,?,?,?)
             ON CONFLICT(id) DO UPDATE SET position=excluded.position,body=excluded.body
             WHERE position<>excluded.position OR body<>excluded.body",
            params![draft.id, position, serde_json::to_string(&flow)?, group_id],
        )?;
        if changes > 0 {
            record_plans(tx, flow, revision)?;
        }
        if changes > 0 || images_changed || hierarchy || kind == "delete" {
            revalidate.push(draft);
        }
        if kind == "import" {
            migrate_releases(tx, flow, &project.images)?;
        }
    }
    if !existing.is_empty() {
        return Err(Error::invalid("保存缺少已有工作流，请使用归档功能"));
    }
    // All relations and plan revisions must be visible before comparing frozen inputs.
    for graph in revalidate {
        crate::runs::invalidate_changed(tx, graph, &project)?;
    }
    project.flows.clear();
    crate::groups::save_metadata(tx, &group_id, &project)?;
    tx.execute("UPDATE project SET revision=?", [revision])?;
    tx.execute(
        "INSERT INTO events(revision,kind,workflow) VALUES(?,?,?)",
        params![revision, kind, publishing],
    )?;
    Ok(revision)
}

pub(crate) const LEASE_VIEWS: &str = "
CREATE TEMP VIEW current_delegations AS
SELECT d.run, CASE WHEN d.detail->>'$.parentRun' IS NOT NULL AND p.id IS NULL
  THEN json_set(d.detail,'$.parentInactive',json('true')) ELSE d.detail END AS detail
FROM run_delegations d LEFT JOIN runs p ON p.id=d.detail->>'$.parentRun'
  AND p.generation=d.detail->>'$.parentGeneration' AND p.status='claimed'
  AND p.lease_until>unixepoch() AND p.phase<>'verify';
CREATE TEMP VIEW invalid_proxy_leases AS
SELECT d.run FROM current_delegations d JOIN runs r ON r.id=d.run
WHERE r.phase<>'verify' AND d.detail->>'$.reporter' IS NOT NULL
  AND d.detail->>'$.parentInactive'=1;";
