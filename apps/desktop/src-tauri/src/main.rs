#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod background;
mod code;
#[cfg(target_os = "macos")]
mod macos;

use std::{fs, path::PathBuf, sync::Mutex};

use devflow_core::{Project, Publication, Store, default_database, prototype};
use serde::Serialize;
use serde_json::Value;
use tauri::{
    Emitter, Manager, RunEvent, WindowEvent,
    menu::{MenuBuilder, MenuItem, SubmenuBuilder},
};

#[derive(Default)]
struct Database(Mutex<Option<Store>>);

#[derive(Serialize)]
struct Failure {
    code: &'static str,
    message: String,
}

impl From<devflow_core::Error> for Failure {
    fn from(error: devflow_core::Error) -> Self {
        Self {
            code: error.code(),
            message: diagnostic(error.to_string()),
        }
    }
}

impl Database {
    fn with<T>(
        &self,
        action: impl FnOnce(&mut Store) -> devflow_core::Result<T>,
    ) -> Result<T, Failure> {
        let mut guard = self.0.lock().map_err(|_| Failure {
            code: "database_error",
            message: diagnostic("请重启 DevFlow 以恢复数据库连接".into()),
        })?;
        if guard.is_none() {
            let mut path = default_database()?;
            if cfg!(debug_assertions)
                && let Some(test) = std::env::var_os("DEVFLOW_TEST_DB")
            {
                path = test.into();
            }
            *guard = Some(Store::open(&path)?);
        }
        Ok(action(guard.as_mut().unwrap())?)
    }
}

#[tauri::command]
async fn load_project(db: tauri::State<'_, Database>) -> Result<Option<Value>, Failure> {
    db.with(|store| {
        if store.revision()? == 0 {
            let Some(raw) = prototype()? else {
                return Ok(None);
            };
            store.import(&raw)?;
        }
        match store.read() {
            Ok(state) => {
                let mut value = serde_json::to_value(state)?;
                value["replies"] = store.latest_replies()?;
                value["sessionRequests"] = serde_json::json!(store.session_inbox(None)?);
                Ok(Some(value))
            }
            Err(devflow_core::Error::Missing(_)) => Ok(Some(
                serde_json::json!({"revision":store.revision()?,"project":null}),
            )),
            Err(error) => Err(error),
        }
    })
}

#[tauri::command]
async fn project_groups(db: tauri::State<'_, Database>) -> Result<Value, Failure> {
    db.with(|store| store.groups())
}

#[tauri::command]
async fn project_details(db: tauri::State<'_, Database>, id: String) -> Result<Value, Failure> {
    db.with(|store| store.group(Some(&id)))
}

#[tauri::command]
async fn change_project(
    db: tauri::State<'_, Database>,
    request_id: String,
    revision: u64,
    change: devflow_core::GroupChange,
    preview: bool,
) -> Result<Value, Failure> {
    db.with(|store| store.change_group(&request_id, revision, change, preview))
}

#[tauri::command]
async fn choose_source() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .pick_file()
        .await
        .map(|file| file.path().to_string_lossy().into_owned())
}

#[tauri::command]
async fn choose_directory() -> Option<String> {
    rfd::AsyncFileDialog::new()
        .pick_folder()
        .await
        .map(|dir| dir.path().to_string_lossy().into_owned())
}

#[tauri::command]
async fn scan_projects(
    root: String,
    rules: Option<Vec<devflow_core::ScanRule>>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        devflow_core::scan_projects_with_rules(&[root.into()], rules.as_deref().unwrap_or_default())
            .and_then(|scan| Ok(serde_json::to_value(scan)?))
            .map_err(|e| diagnostic(e.to_string()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_project(
    db: tauri::State<'_, Database>,
    revision: u64,
    document: String,
) -> Result<u64, Failure> {
    let project: Project = serde_json::from_str(&document).map_err(devflow_core::Error::from)?;
    db.with(|store| store.save(revision, project))
}

#[tauri::command]
async fn save_view(
    db: tauri::State<'_, Database>,
    group_id: String,
    view: devflow_core::ProjectView,
) -> Result<(), Failure> {
    db.with(|store| store.save_view(&group_id, view))
}

#[tauri::command]
async fn save_drafts(
    db: tauri::State<'_, Database>,
    revision: u64,
    update: devflow_core::DraftUpdate,
) -> Result<u64, Failure> {
    db.with(|store| store.save_drafts(revision, update))
}

#[tauri::command]
async fn edit_workflow(
    db: tauri::State<'_, Database>,
    revision: u64,
    request_id: String,
    edit: devflow_core::author::Edit,
    preview: Option<bool>,
    confirmation: Option<Value>,
) -> Result<Value, Failure> {
    db.with(|store| {
        store.desktop_change(
            revision,
            &request_id,
            edit,
            preview.unwrap_or(false),
            confirmation,
        )
    })
}

#[tauri::command]
async fn send_message(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    message: devflow_runner::composer::Message,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    let group = db.with(|store| {
        message.register(store)?;
        Ok(store.read()?.project.group_id)
    })?;
    runner_call(&db, move |store| {
        store.select_group(&group)?;
        devflow_runner::composer::send_with_cli(store, message, &cli)
    })
    .await
}

#[tauri::command]
async fn assistance_grants(
    db: tauri::State<'_, Database>,
    group: String,
    workflow: String,
) -> Result<Vec<Value>, Failure> {
    runner_call(&db, move |store| {
        store.select_group(&group)?;
        store.assistance_grants(&workflow)
    })
    .await
}

#[tauri::command]
async fn revoke_assistance_grant(
    db: tauri::State<'_, Database>,
    group: String,
    workflow: String,
    request_id: String,
) -> Result<(), Failure> {
    runner_call(&db, move |store| {
        store.select_group(&group)?;
        store.revoke_assistance_grant(&workflow, &request_id)
    })
    .await
}

#[tauri::command]
async fn decide_assistance(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    group: String,
    request_id: String,
    decision: devflow_core::AssistanceAction,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        store.select_group(&group)?;
        let item = store.decide_assistance(&request_id, None, decision)?;
        if item["status"] == "created" {
            return devflow_runner::session::deliver(store, &cli, &request_id);
        }
        Ok(item)
    })
    .await
}

#[tauri::command]
async fn decide_assistance_batch(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    group: String,
    workflow: String,
    request_ids: Vec<String>,
    decision: devflow_core::AssistanceAction,
) -> Result<usize, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        store.select_group(&group)?;
        let receipts = store.decide_assistance_batch(&workflow, &request_ids, decision)?;
        // The batch is committed. Recovery retries unsent wakes independently.
        let mut pending = 0;
        for receipt in receipts {
            if receipt["status"] == "created"
                && let Some(id) = receipt["requestId"].as_str()
                && devflow_runner::session::deliver(store, &cli, id).is_err()
            {
                pending += 1;
            }
        }
        Ok(pending)
    })
    .await
}

#[tauri::command]
async fn session_requests(
    db: tauri::State<'_, Database>,
    ids: Vec<String>,
) -> Result<Value, Failure> {
    db.with(|store| {
        let mut items = store.session_inbox(None)?;
        for id in ids {
            if !items.iter().any(|item| item["requestId"] == id)
                && let Ok(item) = store.session_status(&id)
            {
                items.push(item);
            }
        }
        Ok(serde_json::json!(items))
    })
}

#[tauri::command]
async fn dismiss_session_preview(
    db: tauri::State<'_, Database>,
    request_id: String,
) -> Result<(), Failure> {
    db.with(|store| store.dismiss_session_preview(&request_id))
}

#[tauri::command]
async fn cancel_session(
    db: tauri::State<'_, Database>,
    request_id: String,
) -> Result<Value, Failure> {
    db.with(|store| store.cancel_session(&request_id))
}

#[tauri::command]
async fn cancel_message(
    db: tauri::State<'_, Database>,
    workflow: String,
    request_id: String,
) -> Result<bool, Failure> {
    db.with(|store| store.cancel_message(&workflow, &request_id))
}

#[tauri::command]
async fn open_agent_session(
    db: tauri::State<'_, Database>,
    session: devflow_core::AgentSession,
) -> Result<(), Failure> {
    runner_call(&db, move |store| {
        devflow_runner::composer::open(&store.read()?.config, session)
    })
    .await
}

#[tauri::command]
async fn workflow_proposal(
    db: tauri::State<'_, Database>,
    proposal: devflow_core::author::Proposal,
    confirmation: Option<Value>,
) -> Result<Value, Failure> {
    db.with(|store| store.proposal(proposal, confirmation))
}

#[tauri::command]
async fn execution_options(
    db: tauri::State<'_, Database>,
    workflow: String,
    revision: u64,
    platforms: Vec<devflow_core::Platform>,
    node: Option<String>,
) -> Result<Value, Failure> {
    db.with(|store| store.execution_options(&workflow, revision, &platforms, node.as_deref()))
}

#[tauri::command]
async fn project_revision(db: tauri::State<'_, Database>) -> Result<u64, Failure> {
    db.with(|store| store.revision())
}

#[tauri::command]
async fn publish_workflow(
    db: tauri::State<'_, Database>,
    id: String,
    revision: u64,
) -> Result<Publication, Failure> {
    db.with(|store| store.publish(&id, revision))
}

fn cli_path(app: &tauri::AppHandle) -> Result<PathBuf, Failure> {
    let cli = format!("devflow{}", std::env::consts::EXE_SUFFIX);
    if cfg!(debug_assertions) {
        let current = std::env::current_exe().map_err(devflow_core::Error::from)?;
        return Ok(current.with_file_name(cli));
    }
    Ok(app
        .path()
        .resource_dir()
        .map_err(|e| devflow_core::Error::invalid(e.to_string()))?
        .join(cli))
}

// A slow CLI probe must not hold the desktop's connection mutex.
async fn runner_call<T: Send + 'static>(
    db: &Database,
    operation: impl FnOnce(&mut Store) -> devflow_core::Result<T> + Send + 'static,
) -> Result<T, Failure> {
    let path = db.with(|store| Ok(store.database_path()?.to_path_buf()))?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut store = Store::open(&path)?;
        operation(&mut store)
    })
    .await
    .map_err(|e| devflow_core::Error::invalid(e.to_string()))?
    .map_err(Into::into)
}

#[tauri::command]
async fn native_sessions(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    provider: String,
    action: String,
    group: Option<String>,
    session_id: Option<String>,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        use devflow_runner::session;
        if let Some(group) = group {
            store.select_group(&group)?;
        }
        match action.as_str() {
            "redeliver" => session::redeliver(
                store,
                &cli,
                session_id.as_deref().ok_or(devflow_core::Error::Stale)?,
            ),
            "list" => session::list(store, &provider),
            "doctor" => session::doctor(store, &provider),
            "updateSkill" => session::update_skill(&cli, &provider),
            "install" | "remove" => session::configure(store, &cli, &provider, action == "remove"),
            "allow" | "revoke" if provider == "antigravity" => session::authorize(
                store,
                session_id.as_deref().ok_or(devflow_core::Error::Stale)?,
                action == "allow",
            ),
            _ => Err(devflow_core::Error::invalid("未知的会话管理操作")),
        }
    })
    .await
}

#[tauri::command]
async fn detect_agents(config: devflow_core::ProjectConfig) -> Result<Value, Failure> {
    tauri::async_runtime::spawn_blocking(move || devflow_runner::inventory(&config, None, true))
        .await
        .map_err(|e| devflow_core::Error::invalid(e.to_string()))?
        .map_err(Into::into)
}

#[tauri::command]
async fn execute_agent(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    run: String,
    execution: devflow_core::Execution,
    transfer: Option<devflow_core::Transfer>,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        let row = store.run(&run)?;
        if transfer.is_some() && row["agent"] != DEVELOPER {
            return Err(devflow_core::Error::LostLease);
        }
        if let Some(id) = row["input"]["groupId"].as_str() {
            store.select_group(id)?;
        }
        let handing_off = transfer.is_some();
        let result = devflow_runner::execute(store, &cli, &run, execution, transfer, false)?;
        if handing_off {
            devflow_runner::refill(store, &cli, &run);
            devflow_runner::coordination::schedule(store, &cli, false)?;
        }
        Ok(result)
    })
    .await
}

#[tauri::command]
async fn swarm_status(
    db: tauri::State<'_, Database>,
    project: String,
    workflow: String,
) -> Result<Value, Failure> {
    runner_call(&db, move |store| {
        store.select_group(&project)?;
        store.swarm_status(&workflow)
    })
    .await
}

#[tauri::command]
async fn retry_coordination(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    project: String,
    workflow: String,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        store.select_group(&project)?;
        store.retry_coordination(&workflow)?;
        let started = devflow_runner::coordination::schedule(store, &cli, false)?;
        Ok(started
            .into_iter()
            .next()
            .unwrap_or_else(|| serde_json::json!({})))
    })
    .await
}

#[tauri::command]
async fn control_swarm(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    request_id: String,
    project: String,
    workflow: String,
    action: devflow_core::SwarmControl,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        store.select_group(&project)?;
        let mut result = store.control_swarm(&request_id, &workflow, action, None)?;
        devflow_runner::dispatch_resumed(store, &cli, &mut result);
        devflow_runner::coordination::schedule(store, &cli, false)?;
        Ok(result)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum RetryInstruction {
    Text(String),
    Foreground { text: String, main_session: String },
}

#[tauri::command]
async fn retry_run(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    request_id: String,
    project: String,
    run: String,
    instruction: RetryInstruction,
    reuse_workspace: Option<bool>,
) -> Result<Value, Failure> {
    let (instruction, main_session) = match instruction {
        RetryInstruction::Text(text) => (text, None),
        RetryInstruction::Foreground { text, main_session } => (text, Some(main_session)),
    };
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        store.select_group(&project)?;
        let mut result = store.retry_assigned(
            &request_id,
            &run,
            None,
            &instruction,
            reuse_workspace.unwrap_or(false),
            main_session.as_deref(),
        )?;
        devflow_runner::dispatch_pending(store, &cli, &mut result);
        Ok(result)
    })
    .await
}

#[tauri::command]
async fn notify_review(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    project: String,
    run: String,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        store.select_group(&project)?;
        devflow_runner::session::notify_review(store, &cli, &run)
    })
    .await
}

#[tauri::command]
async fn unblock_run(
    db: tauri::State<'_, Database>,
    request_id: String,
    project: String,
    run: String,
    note: String,
) -> Result<Value, Failure> {
    runner_call(&db, move |store| {
        store.select_group(&project)?;
        store.unblock_run(&request_id, &run, &note)
    })
    .await
}

#[tauri::command]
async fn respond_swarm(
    db: tauri::State<'_, Database>,
    request_id: String,
    project: String,
    workflow: String,
    message: String,
    reply: Option<String>,
) -> Result<Value, Failure> {
    runner_call(&db, move |store| {
        store.select_group(&project)?;
        let mailbox = devflow_core::Mailbox {
            workflow,
            agent: "main".into(),
        };
        store.acknowledge(&request_id, &mailbox, &message, reply.as_deref())
    })
    .await
}

#[tauri::command]
async fn start_runs(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    request_id: String,
    start: devflow_core::Start,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        let mut created = store.start_runs(&request_id, &start)?;
        if let Some(runs) = created.as_array_mut() {
            for run in runs {
                devflow_runner::dispatch_pending(store, &cli, run);
            }
        }
        Ok(created)
    })
    .await
}

const DEVELOPER: &str = "本机开发者";

#[tauri::command]
async fn claim_task(
    db: tauri::State<'_, Database>,
    request_id: String,
    run: String,
) -> Result<Value, Failure> {
    runner_call(&db, move |store| store.claim(&request_id, &run, DEVELOPER)).await
}

#[tauri::command]
async fn update_task(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    request_id: String,
    run: String,
    owner: devflow_core::Ownership,
    action: devflow_core::Action,
) -> Result<Value, Failure> {
    use devflow_core::Action;
    if !matches!(action, Action::Submit(_) | Action::Heartbeat) {
        return Err(devflow_core::Error::invalid("请选择交付或续租").into());
    }
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        let row = store.run(&run)?;
        if row["agent"] != DEVELOPER
            || row["attempt"] != owner.attempt
            || row["generation"] != owner.generation
        {
            return Err(devflow_core::Error::LostLease);
        }
        if matches!(action, Action::Heartbeat) {
            return store.task(&request_id, &owner, action);
        }
        let receipt = store.task(&request_id, &owner, action)?;
        devflow_runner::schedule_cleanup(store, &cli, &receipt);
        devflow_runner::refill(store, &cli, &run);
        if receipt["next"].is_object() {
            devflow_runner::dispatch_next(store, &cli, &mut receipt.clone());
        } else if receipt["status"] == "queued" {
            devflow_runner::dispatch_pending(store, &cli, &mut receipt.clone());
        }
        devflow_runner::coordination::schedule(store, &cli, false)?;
        Ok(receipt)
    })
    .await
}

#[tauri::command]
async fn link_delivery(
    db: tauri::State<'_, Database>,
    request_id: String,
    run: String,
    revision: u64,
    root: Option<PathBuf>,
) -> Result<Value, Failure> {
    runner_call(&db, move |store| {
        store.link_code(&request_id, &run, revision, root.as_slice(), false)
    })
    .await
}

#[tauri::command]
async fn recover_runs(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    startup: bool,
) -> Result<Vec<Value>, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        devflow_runner::recover(store, &cli, if startup { 0 } else { 30 })
    })
    .await
}

#[tauri::command]
async fn run_updates(
    db: tauri::State<'_, Database>,
    after: Option<u64>,
) -> Result<Option<Value>, Failure> {
    db.with(|store| store.run_updates(after))
}

#[tauri::command]
async fn run_artifact(
    db: tauri::State<'_, Database>,
    run: String,
    id: String,
) -> Result<Value, Failure> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    db.with(|store| {
        let (mime, bytes) = store.artifact(&run, &id)?;
        if mime == "text/plain" {
            return Ok(serde_json::json!({"text":String::from_utf8_lossy(&bytes)}));
        }
        Ok(serde_json::json!({"image":format!("data:{mime};base64,{}",STANDARD.encode(bytes))}))
    })
}

#[tauri::command]
async fn run_events(db: tauri::State<'_, Database>, run: String) -> Result<Vec<Value>, Failure> {
    db.with(|store| store.run_events(&run, 0))
}

#[tauri::command]
async fn run_context(db: tauri::State<'_, Database>, run: String) -> Result<Value, Failure> {
    db.with(|store| store.run_context(&run))
}

#[tauri::command]
async fn open_run_session(
    db: tauri::State<'_, Database>,
    run: String,
    target: String,
    sequence: Option<u64>,
) -> Result<(), Failure> {
    runner_call(&db, move |store| {
        devflow_runner::open_session(store, &run, &target, sequence, false).map(|_| ())
    })
    .await
}

#[tauri::command]
async fn cancel_run(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    request_id: String,
    run: String,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        let result = store.cancel_run(&request_id, &run)?;
        devflow_runner::refill(store, &cli, &run);
        Ok(result)
    })
    .await
}

#[tauri::command]
async fn review_run(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    request_id: String,
    decision: devflow_core::Decision,
    preview: Option<bool>,
    verified_heads: Option<Vec<String>>,
    commit_message: Option<String>,
) -> Result<Value, Failure> {
    let cli = cli_path(&app)?;
    runner_call(&db, move |store| {
        let receipt = store.review_with_message(
            &request_id,
            &decision,
            None,
            preview.unwrap_or(false),
            &verified_heads.unwrap_or_default(),
            commit_message.as_deref(),
        );
        devflow_runner::coordination::schedule(store, &cli, false)?;
        let mut result = receipt?;
        devflow_runner::schedule_cleanup(store, &cli, &result);
        if !preview.unwrap_or(false) {
            let _ = devflow_runner::send_run_notice(store, &cli, &decision.run);
        }
        devflow_runner::dispatch_next(store, &cli, &mut result);
        Ok(result)
    })
    .await
}

#[tauri::command]
async fn restore_worktree(db: tauri::State<'_, Database>, run: String) -> Result<Value, Failure> {
    runner_call(&db, move |store| {
        let mut report = store.restore_worktree(&run)?;
        if let Some(root) = report["roots"][0].as_str() {
            let opened = devflow_host::open_file(std::path::Path::new(root), false).is_ok();
            report["opened"] = Value::Bool(opened);
        }
        Ok(report)
    })
    .await
}

#[tauri::command]
async fn worktree_storage(
    db: tauri::State<'_, Database>,
    apply: Vec<String>,
) -> Result<Value, Failure> {
    let path = db.with(|store| Ok(store.database_path()?.to_owned()))?;
    tauri::async_runtime::spawn_blocking(move || {
        devflow_core::worktree_storage(&path, None, &apply)
    })
    .await
    .map_err(|e| devflow_core::Error::invalid(e.to_string()))?
    .map_err(Into::into)
}

#[tauri::command]
async fn git_commit(
    db: tauri::State<'_, Database>,
    workflow: String,
    commit: String,
) -> Result<Value, Failure> {
    runner_call(&db, move |store| store.git_commit(&workflow, &commit)).await
}

#[tauri::command]
async fn rollback_plan(
    db: tauri::State<'_, Database>,
    request_id: String,
    rollback: devflow_core::Rollback,
    preview: bool,
) -> Result<Value, Failure> {
    runner_call(&db, move |store| {
        store.rollback_plan(&request_id, &rollback, preview)
    })
    .await
}

#[tauri::command]
async fn export_file(name: String, contents: String) -> Result<bool, String> {
    let name = name.replace(['/', ':'], "-");
    let file = rfd::AsyncFileDialog::new()
        .set_file_name(name)
        .save_file()
        .await;
    let Some(file) = file else { return Ok(false) };
    fs::write(file.path(), contents).map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
fn take_activity_target() -> Option<Value> {
    #[cfg(target_os = "macos")]
    return background::take_target();
    #[cfg(not(target_os = "macos"))]
    None
}

#[tauri::command]
fn status_appearance(mode: u8) {
    #[cfg(target_os = "macos")]
    background::appearance(mode);
    #[cfg(not(target_os = "macos"))]
    let _ = mode;
}

#[tauri::command]
fn show_desktop(_app: tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    background::show(&_app);
}

#[tauri::command]
fn close_desktop(app: tauri::AppHandle, quit: Option<bool>) {
    if cfg!(target_os = "macos")
        && !quit.unwrap_or(false)
        && let Some(window) = app.get_webview_window("main")
        && window.hide().is_ok()
    {
        return;
    }
    app.exit(0);
}

fn request_close(app: &tauri::AppHandle, quit: bool) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.eval(format!(
            "window.devflowClose ? window.devflowClose({quit}) : window.__TAURI__.core.invoke('close_desktop', {{quit:{quit}}})"
        ));
    }
}

const DESKTOP_EN: &str = include_str!("../../../../locales/en-US/desktop.json");
const NATIVE_EN: &str = include_str!("../../../../locales/en-US/native.json");

fn diagnostic(message: String) -> String {
    if devflow_core::i18n::english() {
        devflow_core::i18n::english_error(&message)
    } else {
        message
    }
}

fn native_label(key: &'static str, english: bool) -> &'static str {
    use std::{collections::HashMap, sync::LazyLock};

    // Escaped JSON strings such as the multiline status tooltip need owned storage.
    static LABELS: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
        serde_json::from_str(NATIVE_EN).unwrap_or_else(|error| {
            eprintln!("Invalid native menu catalog: {error}");
            HashMap::new()
        })
    });
    if english {
        LABELS.get(key).map_or(key, String::as_str)
    } else {
        key
    }
}

fn build_menu(
    app: &tauri::AppHandle,
    english: bool,
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let tr = |key| native_label(key, english);
    let application = SubmenuBuilder::new(app, "DevFlow");
    #[cfg(target_os = "macos")]
    let application = application
        .item(&MenuItem::with_id(
            app,
            "activity",
            tr("工作流状态"),
            true,
            Some("CmdOrCtrl+Shift+J"),
        )?)
        .separator()
        .hide_with_text(tr("隐藏 DevFlow"))
        .separator();
    let application = application.quit_with_text(tr("退出 DevFlow")).build()?;
    let new = MenuItem::with_id(app, "new", tr("新建工作流"), true, Some("CmdOrCtrl+N"))?;
    let snap = MenuItem::with_id(app, "snapshot", tr("保存快照"), true, Some("CmdOrCtrl+S"))?;
    let file = SubmenuBuilder::new(app, tr("文件"))
        .item(&new)
        .item(&snap)
        .separator()
        .close_window_with_text(tr("关闭"))
        .build()?;
    let edit = SubmenuBuilder::new(app, tr("编辑"))
        .undo_with_text(tr("撤销"))
        .redo_with_text(tr("重做"))
        .separator()
        .cut_with_text(tr("剪切"))
        .copy_with_text(tr("复制"))
        .paste_with_text(tr("粘贴"))
        .select_all_with_text(tr("全选"))
        .build()?;
    MenuBuilder::new(app)
        .items(&[&application, &file, &edit])
        .build()
}

#[tauri::command]
fn set_language(app: tauri::AppHandle, locale: String) -> Result<(), String> {
    let english = locale == "en-US";
    if devflow_core::i18n::english() != english {
        let menu = build_menu(&app, english).map_err(|e| e.to_string())?;
        app.set_menu(menu).map_err(|e| e.to_string())?;
        devflow_core::i18n::set_english(english);
    }
    #[cfg(target_os = "macos")]
    background::language(if english { NATIVE_EN } else { "{}" });
    Ok(())
}

fn main() {
    let context = tauri::generate_context!();
    #[cfg(target_os = "macos")]
    let context = macos::configure(context);
    let app = tauri::Builder::default()
        .append_invoke_initialization_script(format!("\n;window.__DEVFLOW_EN__={DESKTOP_EN};"))
        .manage(Database::default())
        .setup(|_app| {
            #[cfg(target_os = "macos")]
            background::install(_app.handle());
            Ok(())
        })
        .menu(|app| build_menu(app, false))
        .on_menu_event(|app, event| {
            #[cfg(target_os = "macos")]
            if event.id().as_ref() == "activity" {
                background::toggle();
            }
            if matches!(event.id().as_ref(), "new" | "snapshot") {
                let _ = app.emit("devflow-menu", event.id().as_ref());
            }
        })
        .invoke_handler(tauri::generate_handler![
            load_project,
            project_groups,
            project_details,
            change_project,
            choose_directory,
            choose_source,
            scan_projects,
            save_project,
            save_view,
            save_drafts,
            edit_workflow,
            send_message,
            session_requests,
            decide_assistance,
            decide_assistance_batch,
            assistance_grants,
            revoke_assistance_grant,
            dismiss_session_preview,
            cancel_session,
            cancel_message,
            open_agent_session,
            workflow_proposal,
            execution_options,
            project_revision,
            publish_workflow,
            start_runs,
            claim_task,
            update_task,
            link_delivery,
            swarm_status,
            retry_coordination,
            control_swarm,
            retry_run,
            notify_review,
            unblock_run,
            respond_swarm,
            native_sessions,
            detect_agents,
            execute_agent,
            recover_runs,
            run_updates,
            run_events,
            run_artifact,
            run_context,
            open_run_session,
            cancel_run,
            review_run,
            rollback_plan,
            git_commit,
            worktree_storage,
            restore_worktree,
            export_file,
            code::code_link,
            take_activity_target,
            status_appearance,
            set_language,
            show_desktop,
            close_desktop
        ])
        .build(context)
        .expect("无法启动 DevFlow");
    app.run(|handle, event| match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == "main" => {
            api.prevent_close();
            request_close(handle, !cfg!(target_os = "macos"));
        }
        RunEvent::ExitRequested {
            api, code: None, ..
        } if handle.get_webview_window("main").is_some() => {
            api.prevent_exit();
            request_close(handle, true);
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => background::show(handle),
        _ => {}
    });
}

#[test]
fn native_menu_loads_catalog_with_escaped_tooltip_and_falls_back_to_source() {
    assert_eq!(native_label("文件", false), "文件");
    assert_eq!(native_label("文件", true), "File");
    assert_eq!(
        native_label("DevFlow\n%d 个工作流 · %d 项待处理 · %d 条未读通知", true),
        "DevFlow %d workflows · %d pending · %d unread"
    );
    assert_eq!(native_label("unlisted", true), "unlisted");
}
