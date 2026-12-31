#![cfg(unix)]

mod common;

use common::Cli;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    thread,
    time::{Duration, Instant},
};

const SESSION: &str = "9b3a6d4f-8851-458d-8aa8-40566aa3524f";

fn setup(provider: &str, body: &str, timeout: u64) -> (Cli, String) {
    let cli = Cli::new();
    let dir = cli.0.path();
    let tool = dir.join("mock agent");
    fs::write(&tool,format!(r#"#!/bin/sh
set -eu
case "$*" in
    *--help*) echo 'resume --json --resume --desktop --print --verbose --input-format --output-format stream-json --conversation'; echo '  fork    Fork a previous session'; exit 0;;
esac
echo "$*" >> invocations
cat > prompt
{body}
"#)).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let input=cli.input(json!({"name":"客户端","mode":"semi","roles":["开发","跳过","开发"],
        "nodes":[{"key":"view","name":"列表","solution":"分页"},{"key":"test","name":"联调","solution":"测试","dependsOn":["view"]}]}));
    let flow = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &input,
        "--revision",
        "0",
        "--request-id",
        "generate",
    ]);
    let id = flow["workflow"].as_str().unwrap().to_owned();
    let project = cli.db().group(None).unwrap();
    let input=cli.input(json!({"bindings":[{"platform":"android","directory":dir},{"platform":"ohos","directory":dir}]}));
    cli.run(&[
        "project",
        "update",
        "--id",
        project["group"]["id"].as_str().unwrap(),
        "--input",
        &input,
        "--revision",
        "1",
        "--request-id",
        "bind",
    ]);
    cli.run(&[
        "agent",
        "configure",
        "--provider",
        provider,
        "--path",
        tool.to_str().unwrap(),
        "--timeout-seconds",
        &timeout.to_string(),
        "--revision",
        "2",
        "--request-id",
        "config",
    ]);
    (cli, id)
}

fn start(cli: &Cli, id: &str, provider: &str, mode: &str, platform: &str) -> Value {
    cli.run(&[
        "workflow",
        "run",
        "--id",
        id,
        "--platform",
        platform,
        "--draft",
        "--revision",
        "3",
        "--request-id",
        "begin",
        "--provider",
        provider,
        "--mode",
        mode,
    ])["runs"]
        .take()
}

fn wait(cli: &Cli, run: &str, status: &str) -> Value {
    let start = Instant::now();
    loop {
        let row = cli.db().run(run).unwrap();
        if row["status"] == status {
            return row;
        }
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "expected {status}, got {} {}",
            row["status"],
            row["result"]
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn queue_fixture(cli: &Cli) {
    fs::write(
        cli.0.path().join("mock agent"),
        r#"#!/bin/sh
case "$*" in
    "--version") echo 'codex-cli 0.180.0-test';;
    "exec --help") echo 'resume --json --remote';;
    "queue --help") echo 'queue --thread --message --resume';;
    "queue --thread "*)
        echo "$*" >> invocations
        echo "Queued message 0053681d-7446-49a4-b09c-c100ee1b1000 for thread $3."
        echo "Warning: message was queued, but could not resume thread $3" >&2;;
    *) exit 1;;
esac
"#,
    )
    .unwrap();
}

fn bind_desktop(cli: &Cli, flow: &str) {
    let mut db = cli.db();
    db.edit(
        db.revision().unwrap(),
        "bind-desktop",
        devflow_core::author::Edit::Agent {
            workflow: flow.to_string(),
            config: None,
            session: Some(devflow_core::AgentSession {
                provider: "codex".into(),
                session_id: SESSION.into(),
                source: "desktop".into(),
                cwd: cli.0.path().to_str().unwrap().into(),
                log_path: None,
                summary: None,
            }),
        },
        false,
    )
    .unwrap();
}

fn original_thread(cli: &Cli, thread: &str, args: &[&str]) -> Value {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_devflow"))
        .env("CODEX_THREAD_ID", thread)
        .current_dir(cli.0.path())
        .args(["--db", "test.db", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn independent_codex_failure_notifies_only_the_bound_desktop_once() {
    let (cli, flow) = setup("codex", "", 30);
    queue_fixture(&cli);
    bind_desktop(&cli, &flow);
    let path = cli.0.path().join("mock agent");
    let script=fs::read_to_string(&path).unwrap().replace("    *) exit 1;;", r#"
    "exec --sandbox workspace-write "*)
        cat > prompt
        echo '{"type":"thread.started","thread_id":"0053681d-7446-49a4-b09c-c100ee1b1000"}'
        echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"failed\",\"summary\":\"EPERM，缺少依赖\",\"next\":\"恢复锁定依赖\"}"} }'
        echo '{"type":"turn.completed"}';;
    *) exit 1;;"#);
    fs::write(path, script).unwrap();
    let result = cli.run(&[
        "workflow",
        "run",
        "--id",
        &flow,
        "--platform",
        "android",
        "--draft",
        "--revision",
        "4",
        "--request-id",
        "begin",
        "--provider",
        "codex",
        "--mode",
        "cli",
    ]);
    let run = result["runs"][0]["run"].as_str().unwrap();
    let failed = wait(&cli, run, "failed");
    assert_eq!(failed["result"]["summary"], "EPERM，缺少依赖");
    let id = failed["failureNotice"]["requestId"].as_str().unwrap();
    let start = Instant::now();
    while cli.db().session_status(id).unwrap()["status"] != "waiting" {
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "{}",
            cli.db().session_status(id).unwrap()
        );
        thread::sleep(Duration::from_millis(40));
    }
    cli.run(&["agent", "recover"]);
    let sent = fs::read_to_string(cli.0.path().join("invocations")).unwrap();
    assert_eq!(sent.lines().count(), 1);
    assert!(sent.contains(&format!("queue --thread {SESSION} --message")));
    assert!(sent.contains(run) && sent.contains(id));
    assert!(!sent.contains("EPERM"));
    let mut db = cli.db();
    let before = db.run(run).unwrap()["sequence"].as_u64();
    assert!(db.session_claim(id, "other-thread", None).is_err());
    let receipt = original_thread(&cli, SESSION, &["session", "claim", "--request-id", id]);
    assert_eq!(receipt["kind"], "failure");
    assert_eq!(receipt["payload"]["failure"]["next"], "恢复锁定依赖");
    assert_eq!(
        receipt["payload"]["failure"]["summary"],
        failed["result"]["summary"]
    );
    assert!(receipt["endedAt"].is_number());
    assert!(db.session_claim(id, SESSION, None).is_err());
    assert!(
        db.session_reply(id, SESSION, None, json!({"reply":"retry"}))
            .is_err()
    );
    assert!(db.session_inbox(Some(SESSION)).unwrap().is_empty());
    let update = db.run_updates(before).unwrap().unwrap();
    assert_eq!(update["runs"][0]["status"], "failed");
    assert_eq!(update["runs"][0]["failureNotice"]["status"], "received");
    assert_eq!(db.run(run).unwrap()["result"], failed["result"]);
    let retry = db.retry_run("retry", run, None, "补充要求").unwrap();
    let new = db.run(retry["run"].as_str().unwrap()).unwrap();
    assert_eq!(new["retryOf"], run);
    assert!(
        new["input"]["instruction"]
            .as_str()
            .unwrap()
            .contains("恢复锁定依赖")
    );
    assert!(new["failureNotice"].is_null());
}

#[test]
fn manual_review_notifies_by_default_and_can_be_sent_once_for_an_older_run() {
    for notifications in [
        None,
        Some("off"),
        Some("failed"),
        Some("intervention"),
        Some("review"),
    ] {
        let (cli, flow) = setup("codex", "", 30);
        queue_fixture(&cli);
        bind_desktop(&cli, &flow);
        let tool = cli.0.path().join("mock agent");
        let script = fs::read_to_string(&tool).unwrap().replace("    *) exit 1;;", r#"
    "exec --sandbox workspace-write "*)
        cat > prompt
        echo '{"type":"thread.started","thread_id":"0053681d-7446-49a4-b09c-c100ee1b1000"}'
        echo '{"type":"item.completed","item":{"type":"agent_message","text":{"status":"completed","summary":"Ready","evidence":["passed"],"files":[{"path":"demo.txt"}]}}}'
        echo '{"type":"turn.completed"}';;
    *) exit 1;;"#);
        fs::write(tool, script).unwrap();
        if let Some(events) = notifications {
            cli.run(&[
                "agent",
                "configure",
                "--provider",
                "codex",
                "--notifications",
                events,
                "--revision",
                "4",
                "--request-id",
                "policy",
            ]);
        }
        let revision = cli.db().revision().unwrap();
        let task = cli.run(&[
            "workflow",
            "run",
            "--id",
            &flow,
            "--draft",
            "--platform",
            "android",
            "--revision",
            &revision.to_string(),
            "--mode",
            "cli",
            "--provider",
            "codex",
            "--request-id",
            "start",
        ]);
        let run = task["runs"][0]["run"].as_str().unwrap();
        let review = wait(&cli, run, "review");
        let automatic = matches!(notifications, None | Some("review"));
        assert_eq!(
            review["taskNotice"].is_object(),
            automatic,
            "{notifications:?}"
        );
        let manual = ["session", "notify-review", "--run", run];
        if !automatic {
            cli.run(&manual);
        }
        let mut db = cli.db();
        let status = db.run(run).unwrap();
        let id = status["taskNotice"]["requestId"].as_str().unwrap();
        let start = Instant::now();
        while db.session_status(id).unwrap()["status"] != "waiting" {
            assert!(
                start.elapsed() < Duration::from_secs(6),
                "{notifications:?}"
            );
            thread::sleep(Duration::from_millis(40));
        }
        assert_eq!(cli.run(&manual)["requestId"], id);
        let sent = fs::read_to_string(cli.0.path().join("invocations")).unwrap();
        assert!(sent.contains(&format!(
            "queue --thread {SESSION} --message [DevFlow 任务待验收]"
        )));
        assert_eq!(sent.lines().count(), 1);
        let receipt = db.session_claim(id, SESSION, None).unwrap();
        assert_eq!(receipt["payload"]["notice"]["event"], "review");
        assert_eq!(receipt["payload"]["notice"]["summary"], "Ready");
        assert_eq!(cli.run(&manual)["status"], "received");
        assert_eq!(db.run(run).unwrap()["status"], "review");
        assert_eq!(
            fs::read_to_string(cli.0.path().join("invocations")).unwrap(),
            sent
        );
        db.review_run(
            "accept",
            &devflow_core::Decision {
                run: run.into(),
                revision,
                accept: true,
                note: "ok".into(),
            },
        )
        .unwrap();
        assert!(db.request_review_notice(run).is_err());
    }
}

#[test]
fn attention_and_acceptance_notifications_are_separate_from_development_leases() {
    let (cli, flow) = setup(
        "codex",
        r#"
echo '{"type":"thread.started","thread_id":"0053681d-7446-49a4-b09c-c100ee1b1000"}'
echo '{"type":"item.completed","item":{"type":"agent_message","text":{"status":"completed","summary":"OK","evidence":["passed"],"files":[{"path":"demo.txt"}]}}}'
echo '{"type":"turn.completed"}'"#,
        30,
    );
    bind_desktop(&cli, &flow);
    cli.run(&[
        "agent",
        "configure",
        "--provider",
        "codex",
        "--notifications",
        "attention,accepted",
        "--revision",
        "4",
        "--request-id",
        "events",
    ]);
    let task = cli.run(&[
        "workflow",
        "run",
        "--id",
        &flow,
        "--draft",
        "--platform",
        "android",
        "--revision",
        "5",
        "--mode",
        "cli",
        "--provider",
        "codex",
        "--request-id",
        "start",
    ]);
    let run = task["runs"][0]["run"].as_str().unwrap();
    let review = wait(&cli, run, "review");
    let mut db = cli.db();
    let id = review["taskNotice"]["requestId"].as_str().unwrap();
    assert_eq!(review["taskNotice"]["event"], "review");
    assert!(db.session_claim(id, "other", None).is_err());
    let notice = db.session_claim(id, SESSION, None).unwrap();
    assert_eq!(notice["payload"]["notice"]["event"], "review");
    assert!(notice["endedAt"].is_number());
    assert!(db.session_claim(id, SESSION, None).is_err());
    db.review_run(
        "approve",
        &devflow_core::Decision {
            run: run.into(),
            revision: 5,
            accept: true,
            note: "ok".into(),
        },
    )
    .unwrap();
    let accepted = db.run(run).unwrap();
    assert_eq!(accepted["taskNotice"]["event"], "accepted");
    let id = accepted["taskNotice"]["requestId"].as_str().unwrap();
    db.cancel_session(id).unwrap();
    assert_eq!(db.run(run).unwrap()["status"], "accepted");
    assert_eq!(db.session_receipts("codex").unwrap()["received"], 1);
}

#[test]
fn cancelled_failure_notice_does_not_cancel_a_run_or_redeliver() {
    let (cli, flow) = setup("codex", "exit 7", 10);
    bind_desktop(&cli, &flow);
    let result = cli.run(&[
        "workflow",
        "run",
        "--id",
        &flow,
        "--platform",
        "android",
        "--draft",
        "--revision",
        "4",
        "--request-id",
        "begin",
        "--provider",
        "codex",
        "--mode",
        "cli",
    ]);
    let run = result["runs"][0]["run"].as_str().unwrap();
    let failed = wait(&cli, run, "failed");
    let id = failed["failureNotice"]["requestId"].as_str().unwrap();
    let mut db = cli.db();
    assert_eq!(db.cancel_session(id).unwrap()["status"], "cancelled");
    assert!(db.session_claim(id, SESSION, None).is_err());
    assert!(db.unsent_sessions(0).unwrap().is_empty());
    assert_eq!(db.run(run).unwrap()["status"], "failed");
}

#[test]
fn queued_canvas_reply_is_fenced_and_restores_a_preview() {
    let (cli, flow) = setup("codex", "", 120);
    queue_fixture(&cli);
    bind_desktop(&cli, &flow);
    let caps = cli.run(&["agent", "detect", "--provider", "codex"])[0]["capabilities"].clone();
    assert_eq!(caps["queue"]["resume"], true);
    assert_eq!(caps["version"], "0.180.0-test");
    let args = [
        "session",
        "send",
        "--workflow",
        &flow,
        "--revision",
        "4",
        "--text",
        "private-prompt",
        "--request-id",
        "test-queue",
    ];
    let sent = cli.run(&args);
    assert_eq!(sent["status"], "waiting");
    assert_eq!(cli.run(&args), sent);
    let log = fs::read_to_string(cli.0.path().join("invocations")).unwrap();
    assert_eq!(log.lines().count(), 1);
    assert!(!log.contains("private-prompt"));
    assert!(log.contains("--resume"));
    assert!(cli.db().session_claim("test-queue", "wrong", None).is_err());
    let claimed = original_thread(
        &cli,
        SESSION,
        &[
            "session",
            "claim",
            "--request-id",
            "test-queue",
            "--turn-id",
            "t1",
        ],
    );
    assert_eq!(claimed["payload"]["text"], "private-prompt");
    let mut db = cli.db();
    let answer = json!({"reply":"新任务","operations":[{"AddNode":{"key":"third","name":"第三项","solution":"开发"}}]});
    assert!(
        db.session_reply("test-queue", SESSION, Some("t2"), answer.clone())
            .is_err()
    );
    let result = db
        .session_reply("test-queue", SESSION, Some("t1"), answer.clone())
        .unwrap();
    assert_eq!(
        db.session_reply("test-queue", SESSION, Some("t1"), answer)
            .unwrap(),
        result
    );
    assert!(
        db.session_reply("test-queue", SESSION, Some("t1"), json!({"reply":"late"}))
            .is_err()
    );
    assert_eq!(db.revision().unwrap(), 4);
    let recovered = cli.db().session_inbox(None).unwrap();
    assert_eq!(recovered[0]["result"]["operations"], result["operations"]);
    let proposal = json!({"requestId":"test-queue","workflow":flow,"revision":4,"operations":result["operations"]});
    db.proposal(serde_json::from_value(proposal.clone()).unwrap(), None)
        .unwrap();
    db.dismiss_session_preview("test-queue").unwrap();
    assert!(db.session_inbox(None).unwrap().is_empty());
    assert!(
        db.proposal(serde_json::from_value(proposal).unwrap(), None)
            .is_err()
    );
    let mut second = args;
    second[9] = "test-cancel";
    cli.run(&second);
    db.session_claim("test-cancel", SESSION, None).unwrap();
    db.cancel_session("test-cancel").unwrap();
    assert!(
        db.session_reply("test-cancel", SESSION, None, json!({"reply":"late"}))
            .is_err()
    );
    assert_eq!(
        db.latest_replies().unwrap()[&flow]["requestId"],
        "test-queue"
    );
}

#[test]
fn composer_resolves_category_rules_and_rechecks_pending_replies() {
    let (cli, flow) = setup("codex", "", 120);
    queue_fixture(&cli);
    bind_desktop(&cli, &flow);
    let mut db = cli.db();
    let group = db.read().unwrap().project.group_id;
    let update = |rule: &str, revision: &str| {
        let input = cli.input(json!({"upsert":[{"id":"business","name":"功能","rule":rule}]}));
        cli.run(&[
            "project",
            "categories",
            "--id",
            &group,
            "--input",
            &input,
            "--revision",
            revision,
            "--request-id",
            revision,
        ]);
    };
    update("先拆交互，再补验收", "4");
    cli.run(&[
        "session",
        "send",
        "--workflow",
        &flow,
        "--revision",
        "5",
        "--text",
        "增加任务",
        "--request-id",
        "plan",
    ]);
    let request = db.session_claim("plan", SESSION, None).unwrap();
    let context = &request["payload"]["context"];
    assert_eq!(context["categoryId"], "business");
    assert_eq!(context["type"], "功能");
    assert_eq!(context["splitRule"], "先拆交互，再补验收");
    update("按页面拆分", "5");
    let reply = db
        .session_reply(
            "plan",
            SESSION,
            None,
            json!({"reply":"任务","operations":[
                {"AddNode":{"key":"extra","name":"第三项","solution":"开发"}}
            ]}),
        )
        .unwrap();
    assert_eq!(reply["stale"], true);
}

#[test]
fn parallel_plan_preview_survives_unrelated_edits_and_project_switches() {
    use devflow_core::{GroupChange, author::Edit};
    let (cli, flow) = setup("codex", "", 120);
    queue_fixture(&cli);
    bind_desktop(&cli, &flow);
    let mut db = cli.db();
    let group = db.read().unwrap().project.group_id;
    let send = |id: &str, revision: u64| {
        cli.run(&[
            "session",
            "send",
            "--workflow",
            &flow,
            "--revision",
            &revision.to_string(),
            "--text",
            "新增平行方案",
            "--request-id",
            id,
        ]);
        let request = cli.db().session_claim(id, SESSION, None).unwrap();
        let node = &request["payload"]["context"]["nodes"][0];
        json!({"reply":"新增候选","operations":[{"AddPlan":{
            "node":node["id"],"input":{"title":"缓存","description":"缓存首屏",
                "base":node["plans"][0]["id"],"targets":["android"]}
        }}]})
    };
    let answer = send("candidate", 4);
    let other = serde_json::from_value(json!({
        "name":"另一个工作流",
        "nodes":[{"key":"check","name":"检查","solution":"检查输出"}]
    }))
    .unwrap();
    db.edit(4, "other-flow", Edit::Generate(other), false)
        .unwrap();
    let reply = db
        .session_reply("candidate", SESSION, None, answer)
        .unwrap();
    assert!(reply.get("stale").is_none());
    assert!(db.session_inbox(Some(SESSION)).unwrap().is_empty());
    let request = |revision| devflow_core::author::Proposal {
        request_id: "candidate".into(),
        workflow: flow.clone(),
        revision,
        operations: serde_json::from_value(reply["operations"].clone()).unwrap(),
    };
    let first = db.proposal(request(5), None).unwrap();
    db.change_group(
        "away",
        5,
        GroupChange::Create {
            name: "其他项目组".into(),
            config: None,
            activate: true,
        },
        false,
    )
    .unwrap();
    assert!(db.session_inbox(None).unwrap().is_empty());
    db.change_group("back", 6, GroupChange::Switch { id: group }, false)
        .unwrap();
    let mut db = cli.db();
    let restored = db.session_inbox(None).unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["result"], reply);
    assert!(
        db.proposal(request(5), Some(first["confirmation"].clone()))
            .is_err()
    );
    assert!(
        db.proposal(request(7), Some(first["confirmation"].clone()))
            .is_err()
    );
    let mut tampered = request(7);
    tampered.operations = vec![devflow_core::author::Change::DeleteNode(
        reply["operations"][0]["AddPlan"]["node"]
            .as_str()
            .unwrap()
            .into(),
    )];
    assert!(db.proposal(tampered, None).is_err());
    let preview = db.proposal(request(7), None).unwrap();
    assert_eq!(preview["changes"][0]["after"]["title"], "缓存");
    assert_eq!(db.revision().unwrap(), 7);
    let confirmation = Some(preview["confirmation"].clone());
    let applied = db.proposal(request(7), confirmation.clone()).unwrap();
    assert_eq!(db.proposal(request(7), confirmation).unwrap(), applied);
    assert!(cli.db().session_inbox(None).unwrap().is_empty());

    let answer = send("changed", 8);
    let mut state = db.read().unwrap();
    let target = state
        .project
        .flows
        .iter_mut()
        .find(|f| f.draft.id == flow)
        .unwrap();
    assert_eq!(target.draft.nodes[0].plans.len(), 2);
    target.draft.nodes[0].name = "新目标".into();
    db.save(8, state.project).unwrap();
    let reply = db.session_reply("changed", SESSION, None, answer).unwrap();
    assert_eq!(reply["stale"], true);
    let proposal = devflow_core::author::Proposal {
        request_id: "changed".into(),
        workflow: flow,
        revision: 9,
        operations: serde_json::from_value(reply["operations"].clone()).unwrap(),
    };
    let error = db.proposal(proposal, None).unwrap_err();
    assert!(error.to_string().contains("画布已更新"));
}

#[test]
fn queued_task_uses_real_leases_and_a_distinct_review_thread() {
    let (cli, flow) = setup("codex", "", 120);
    queue_fixture(&cli);
    let mut db = cli.db();
    let mut state = db.read().unwrap();
    let node = &mut state.project.flows[0].draft.nodes[0];
    node.checks = vec!["回归".into()];
    node.extra.insert(
        "acceptance".into(),
        json!({"mode":"agent","reviewer":"Codex"}),
    );
    db.save(state.revision, state.project).unwrap();
    let started = cli.run(&[
        "workflow",
        "run",
        "--id",
        &flow,
        "--platform",
        "android",
        "--draft",
        "--revision",
        "4",
        "--request-id",
        "start-original",
        "--mode",
        "session",
        "--session-policy",
        "fixed",
        "--provider",
        "codex",
        "--session-id",
        SESSION,
    ]);
    let run = started["runs"][0]["run"].as_str().unwrap();
    let row = db.run(run).unwrap();
    assert_eq!(row["status"], "queued");
    assert_eq!(row["execution"]["mode"], "session", "{started}");
    let id = row["execution"]["requestId"].as_str().unwrap();
    assert!(db.claim("unexpected", run, "Codex").is_err());
    db.session_claim(id, SESSION, None).unwrap();
    assert!(
        db.session_reply(id, SESSION, None, json!({"reply":"done"}))
            .is_err()
    );
    let claim = [
        "task",
        "claim",
        "--agent",
        "Codex",
        "--run",
        run,
        "--request-id",
        id,
    ];
    let lease = original_thread(&cli, SESSION, &claim);
    assert_eq!(original_thread(&cli, SESSION, &claim), lease);
    assert_eq!(db.session_status(id).unwrap()["status"], "running");
    let heartbeat = [
        "task",
        "heartbeat",
        "--attempt",
        lease["attempt"].as_str().unwrap(),
        "--generation",
        "1",
        "--request-id",
        "beat",
    ];
    cli.call(&heartbeat, Some("invalid_input"));
    original_thread(&cli, SESSION, &heartbeat);
    let owner = serde_json::from_value(lease).unwrap();
    db.task("implement", &owner, devflow_core::Action::Submit(report()))
        .unwrap();
    assert_eq!(db.session_status(id).unwrap()["status"], "completed");
    let reviewer = "1002681d-7446-49a4-b09c-c100ee1b1111";
    let mut assign = [
        "agent",
        "execute",
        "--run",
        run,
        "--mode",
        "session",
        "--provider",
        "codex",
        "--session-policy",
        "fixed",
        "--session-id",
        SESSION,
    ];
    cli.call(&assign, Some("invalid_input"));
    assign[11] = reviewer;
    let next = cli.run(&assign);
    let review = next["execution"]["requestId"].as_str().unwrap();
    assert_eq!(
        db.session_claim(review, reviewer, None).unwrap()["kind"],
        "verify"
    );
    let lease = original_thread(
        &cli,
        reviewer,
        &[
            "task",
            "claim",
            "--run",
            run,
            "--agent",
            "Codex",
            "--request-id",
            review,
        ],
    );
    let verified = json!({"status":"completed","summary":"已复验","checks":[{"name":"回归","status":"passed","summary":"通过"}]});
    db.task(
        "verify",
        &serde_json::from_value(lease).unwrap(),
        devflow_core::Action::Submit(verified),
    )
    .unwrap();
    assert_eq!(db.run(run).unwrap()["status"], "review");
    assert_eq!(db.session_status(review).unwrap()["status"], "completed");
    assert_eq!(
        db.session_status(review).unwrap()["result"]["summary"],
        "已复验"
    );
}

#[test]
fn coordinator_queue_waits_for_matching_batch_and_does_not_redeliver() {
    let (cli, flow, _run, owner) = coordinator("");
    queue_fixture(&cli);
    let tool = cli.0.path().join("mock agent");
    cli.run(&[
        "agent",
        "configure",
        "--provider",
        "codex",
        "--path",
        tool.to_str().unwrap(),
        "--revision",
        &cli.db().revision().unwrap().to_string(),
        "--request-id",
        "codex",
    ]);
    bind_desktop(&cli, &flow);
    let first = notice(&cli, &owner, "decision-1");
    let wake = ["swarm", "wake", "--id", &flow];
    cli.run(&wake);
    cli.run(&wake);
    let mut db = cli.db();
    let pending = db.session_inbox(Some(SESSION)).unwrap();
    assert_eq!(pending.len(), 1);
    let id = pending[0]["requestId"].as_str().unwrap();
    assert_eq!(
        db.session_claim(id, SESSION, None).unwrap()["kind"],
        "coordinate"
    );
    let later = notice(&cli, &owner, "decision-2");
    let reply =
        |msg: &Value| json!({"summary":"决策","replies":[{"id":msg["id"],"text":"采用 A"}]});
    assert!(db.session_reply(id, SESSION, None, reply(&later)).is_err());
    db.session_reply(id, SESSION, None, reply(&first)).unwrap();
    assert_eq!(db.coordination(&flow).unwrap()[0]["pending"], 1);
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

fn report() -> Value {
    json!({"status":"completed","summary":"已验证","evidence":["测试通过"],"files":[{"path":"page.kt","lines":"7-12"}]})
}

fn coordinator(body: &str) -> (Cli, String, String, devflow_core::Ownership) {
    let (cli, _) = setup("custom", body, 8);
    let adapter = cli.input(json!({"input":"json","resumeArgs":["--resume={sessionId}"]}));
    cli.run(&[
        "agent",
        "configure",
        "--provider",
        "custom",
        "--adapter",
        &adapter,
        "--revision",
        "3",
        "--request-id",
        "adapter",
    ]);
    let group = cli.db().group(None).unwrap();
    let file = cli.input(
        json!({"name":"协调测试","platforms":["android"],"roles":["开发"],
        "nodes":[{"key":"a","name":"接口","solution":"实现接口","acceptance":false}]}),
    );
    let launch = cli.run(&[
        "swarm",
        "it",
        "--project",
        group["group"]["id"].as_str().unwrap(),
        "--input",
        &file,
        "--provider",
        "custom",
        "--mode",
        "manual",
        "--no-bind",
    ]);
    let id = launch["workflow"].as_str().unwrap().to_owned();
    let run = launch["runs"][0]["run"].as_str().unwrap().to_owned();
    let mut db = cli.db();
    let edit = devflow_core::author::Edit::Agent {
        workflow: id.clone(),
        config: None,
        session: Some(devflow_core::AgentSession {
            provider: "custom".into(),
            session_id: "lead".into(),
            source: "cli".into(),
            cwd: cli.0.path().to_str().unwrap().into(),
            log_path: None,
            summary: None,
        }),
    };
    db.edit(db.revision().unwrap(), "coordinator", edit, false)
        .unwrap();
    let owner = serde_json::from_value(db.claim("take", &run, "builder").unwrap()).unwrap();
    (cli, id, run, owner)
}

fn notice(cli: &Cli, owner: &devflow_core::Ownership, id: &str) -> Value {
    cli.db()
        .task(
            id,
            owner,
            devflow_core::Action::Notify {
                kind: "decision".into(),
                note: id.into(),
                to_run: None,
            },
        )
        .unwrap()["message"]
        .take()
}

fn wait_for_summary(cli: &Cli, flow: &str, expected: &str) {
    let start = Instant::now();
    loop {
        let status = cli.db().coordination(flow).unwrap();
        if status[0]["last"]["summary"] == expected {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(8), "{status:?}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn offline_wake_batches_decisions_and_only_replies_to_explicit_ids() {
    let (cli, flow, run, owner) = coordinator(
        r#"
test "$DEVFLOW_PHASE" = coordinate
test "$1" = --resume=lead
echo "{\"sessionId\":\"lead\",\"summary\":\"建议已记录\",\"replies\":[{\"id\":\"$(cat decision)\",\"text\":\"按接口 A 实现\"}]}"
"#,
    );
    let first = notice(&cli, &owner, "技术选型");
    fs::write(cli.0.path().join("decision"), first["id"].as_str().unwrap()).unwrap();
    notice(&cli, &owner, "需要用户确认范围");
    cli.run(&[
        "swarm",
        "host",
        "--id",
        &flow,
        "--provider",
        "custom",
        "--session-id",
        "lead",
        "--ttl",
        "2",
    ]);
    assert_eq!(cli.db().coordination(&flow).unwrap()[0]["status"], "host");
    cli.run(&["agent", "recover"]);
    cli.run(&["agent", "recover"]);
    wait_for_summary(&cli, &flow, "建议已记录");
    let status = cli.db().swarm_status(&flow).unwrap();
    assert_eq!(
        status["workflows"][0]["requests"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        cli.db().run_context(&run).unwrap()["inbox"][0]["summary"],
        "按接口 A 实现"
    );
    let prompt: Value =
        serde_json::from_slice(&fs::read(cli.0.path().join("prompt")).unwrap()).unwrap();
    assert_eq!(prompt["context"]["messages"].as_array().unwrap().len(), 2);
    assert!(!prompt.to_string().contains(&owner.attempt));
    assert_eq!(
        cli.run(&["swarm", "wake", "--id", &flow])["turns"],
        json!([])
    );
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn composer_forks_a_busy_codex_session_only_on_explicit_retry() {
    use devflow_runner::composer;
    let (cli, workflow) = setup(
        "codex",
        r#"
case "$*" in
  "exec --sandbox read-only --skip-git-repo-check resume "*" --json -")
    echo "Error: thread/resume: thread/resume failed: thread $6 already has an active writer (code -32600)" >&2
    exit 1;;
  "exec --sandbox read-only --skip-git-repo-check fork "*" --json -")
    echo '{"type":"thread.started","thread_id":"019a28a3-9a37-709c-af0c-41744741a713"}'
    echo '{"type":"item.completed","item":{"type":"agent_message","text":"已创建分支"}}'
    echo '{"type":"turn.completed"}';;
  *) exit 2;;
esac
"#,
        8,
    );
    let mut db = cli.db();
    let binding = devflow_core::AgentSession {
        provider: "codex".into(),
        session_id: SESSION.into(),
        source: "desktop".into(),
        cwd: cli.0.path().to_str().unwrap().into(),
        log_path: None,
        summary: None,
    };
    let edit = devflow_core::author::Edit::Agent {
        workflow: workflow.clone(),
        config: None,
        session: Some(binding.clone()),
    };
    db.edit(db.revision().unwrap(), "bind-main", edit, false)
        .unwrap();
    let send = |db: &mut devflow_core::Store, request: &str, parent: Option<&str>| {
        let message: composer::Message = serde_json::from_value(json!({
            "workflow":workflow,"requestId":request,"revision":db.revision().unwrap(),
            "text":"检查画布","agent":"main","selection":[],"targets":[],"mode":"add","forkFrom":parent,
            "cliResume":if request=="original"{Some(SESSION)}else{None}
        })).unwrap();
        message.register(db).unwrap();
        composer::send(db, message)
    };
    let manual = send(&mut db, "desktop", None).unwrap();
    assert_eq!(manual["status"], "created");
    assert_eq!(manual["responseMode"], "skill");
    assert!(
        manual["delivery"]["warning"]
            .as_str()
            .unwrap()
            .contains("Queue")
    );
    db.cancel_session("desktop").unwrap();
    let failure = send(&mut db, "original", None).unwrap_err();
    assert_eq!(failure.code(), "session_busy");
    assert!(!failure.to_string().contains(SESSION));
    assert!(!db.message_pending(&workflow, "original").unwrap());
    assert!(send(&mut db, "stale", Some("wrong-parent")).is_err());
    let reply = send(&mut db, "branch", Some(SESSION)).unwrap();
    assert_eq!(reply["forkedFrom"], SESSION);
    assert_eq!(reply["text"], "已创建分支");
    assert_eq!(
        db.latest_replies().unwrap()[&workflow]["session"]["sessionId"],
        "019a28a3-9a37-709c-af0c-41744741a713"
    );
    assert_eq!(
        db.read().unwrap().project.flows[0].main_agent.as_ref(),
        Some(&binding)
    );
    let calls = fs::read_to_string(cli.0.path().join("invocations")).unwrap();
    assert_eq!(calls.lines().count(), 2);
    assert!(calls.lines().all(|line| line.contains(SESSION)));
}

#[test]
fn coordinator_replaces_only_a_missing_session_and_resumes_it_for_delivery() {
    let (cli, flow, run, owner) = coordinator(
        r#"
case "${1:-}" in
  --resume=lead) echo '{"type":"error","code":"session_not_found"}'; exit 1;;
  --resume=new) grep -q 'swarm_complete' prompt; echo '{"sessionId":"new","summary":"交付完成"}';;
  "") grep -q '"takeover":true' prompt; grep -q '接口约定' prompt; echo '{"sessionId":"new","summary":"接管完成"}';;
esac
"#,
    );
    let args = [
        "task",
        "notify",
        "--attempt",
        &owner.attempt,
        "--generation",
        "1",
        "--request-id",
        "notice",
        "--kind",
        "decision",
        "--note",
        "接口约定",
    ];
    cli.run(&args);
    cli.run(&args);
    wait_for_summary(&cli, &flow, "接管完成");
    let mut db = cli.db();
    let mail = db.coordination(&flow).unwrap();
    assert_eq!(mail[0]["last"]["takeover"], true);
    assert_eq!(
        db.read()
            .unwrap()
            .project
            .flows
            .iter()
            .find(|f| f.draft.id == flow)
            .unwrap()
            .main_agent
            .as_ref()
            .unwrap()
            .session_id,
        "new"
    );
    db.task("done", &owner, devflow_core::Action::Submit(report()))
        .unwrap();
    assert_eq!(db.run(&run).unwrap()["status"], "review");
    cli.run(&[
        "task",
        "review",
        "--run",
        &run,
        "--accept",
        "--revision",
        &db.revision().unwrap().to_string(),
        "--request-id",
        "accept",
    ]);
    wait_for_summary(&cli, &flow, "交付完成");
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[test]
fn offline_error_preserves_the_binding_and_retry_survives_restart() {
    let (cli, flow, _, owner) = coordinator(
        r#"
test "$1" = --resume=lead
if ! test -e online; then echo '{"error":"auth_failure"}'; exit 1; fi
echo '{"sessionId":"lead","summary":"恢复成功"}'
"#,
    );
    notice(&cli, &owner, "需要决策");
    let wake = ["swarm", "wake", "--id", &flow];
    cli.call(&wake, Some("invalid_input"));
    let status = cli.db().coordination(&flow).unwrap();
    assert_eq!(status[0]["status"], "retry");
    assert_eq!(status[0]["pending"], 1);
    fs::write(cli.0.path().join("online"), "").unwrap();
    let result = cli.run(&wake);
    assert_eq!(result["turns"][0]["summary"], "恢复成功");
    assert_eq!(result["turns"][0]["takeover"], false);
    assert_eq!(result["coordination"][0]["pending"], 0);
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn three_adapters_receive_stdin_and_require_review() {
    let output = report().to_string();
    for (provider, args, events) in [
        (
            "codex",
            "exec --sandbox workspace-write --cd {cwd} -c sandbox_workspace_write.network_access=false --json -",
            vec![
                json!({"type":"thread.started","thread_id":SESSION}),
                json!({"type":"item.completed","item":{"type":"agent_message","text":output}}),
                json!({"type":"turn.completed"}),
            ],
        ),
        (
            "claude",
            "--print --verbose --output-format stream-json",
            vec![
                json!({"type":"system","session_id":SESSION}),
                json!({"type":"result","subtype":"success","session_id":SESSION,"result":output}),
            ],
        ),
        (
            "antigravity",
            "--input-format stream-json --output-format stream-json",
            vec![
                json!({"event":"init","conversation_id":SESSION}),
                json!({"event":"result","result":{"status":"SUCCESS","conversation_id":SESSION,"response":output}}),
            ],
        ),
    ] {
        let records = events
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let (cli, id) = setup(provider, &format!("cat <<'EVENTS'\n{records}\nEVENTS"), 10);
        let runs = start(&cli, &id, provider, "cli", "android");
        assert_eq!(runs[0]["status"], "claimed");
        assert_eq!(runs, start(&cli, &id, provider, "cli", "android"));
        let run = runs[0]["run"].as_str().unwrap();
        let row = wait(&cli, run, "review");
        assert_eq!(row["result"], report());
        let sessions = cli.run(&["run", "sessions", "--run", run]);
        assert_eq!(sessions.as_array().unwrap().len(), 1);
        assert_eq!(sessions[0]["sessionId"], SESSION);
        let dir = cli.0.path();
        assert_eq!(
            fs::read_to_string(dir.join("invocations")).unwrap().trim(),
            args.replace("{cwd}", dir.canonicalize().unwrap().to_str().unwrap())
        );
        let input = fs::read_to_string(dir.join("prompt")).unwrap();
        assert!(input.contains("分页"));
        if provider == "antigravity" {
            assert_eq!(
                serde_json::from_str::<Value>(&input).unwrap()["event"],
                "user"
            );
        }
        if provider == "claude" {
            assert_eq!(
                cli.run(&["run", "open", "--run", run, "--dry-run"])["args"],
                json!(["--desktop", "--resume", SESSION])
            );
            let result = cli.run(&[
                "run",
                "review",
                "--run",
                run,
                "--accept",
                "--revision",
                "3",
                "--request-id",
                "review",
            ]);
            let child = result["next"]["run"].as_str().unwrap();
            let next = wait(&cli, child, "review");
            assert_eq!(next["execution"]["sessionId"], SESSION);
            assert!(
                fs::read_to_string(dir.join("invocations"))
                    .unwrap()
                    .contains(&format!("--resume {SESSION}"))
            );
            assert!(
                fs::read_to_string(dir.join("prompt"))
                    .unwrap()
                    .contains("page.kt")
            );
        }
    }
}

#[test]
fn direct_and_supervised_reports_preserve_the_same_evidence() {
    let mut legacy = report();
    legacy["evidence"] = json!([{"command":"test","exitCode":0,"log":"build.log"}]);
    let mut versioned = legacy.clone();
    versioned["reportVersion"] = json!(1);
    versioned["evidence"]
        .as_array_mut()
        .unwrap()
        .push(json!("  真机复验通过  "));
    versioned["evidence"][0]["device"] = json!("开发机");
    for expected in [legacy, versioned] {
        for mode in ["manual", "cli"] {
            let (cli, id) = setup("custom", &format!("echo '{expected}'"), 8);
            let runs = start(&cli, &id, "custom", mode, "android");
            let run = runs[0]["run"].as_str().unwrap();
            let context = cli.run(&["run", "context", "--run", run]);
            assert_eq!(context["reportProtocol"]["completed"], "evidence");
            if mode == "manual" {
                let lease = cli.run(&[
                    "task",
                    "claim",
                    "--run",
                    run,
                    "--agent",
                    "Custom",
                    "--request-id",
                    "claim",
                ]);
                assert_eq!(lease["reportProtocol"], context["reportProtocol"]);
                let file = cli.input(expected.clone());
                let args = [
                    "task",
                    "submit",
                    "--attempt",
                    lease["attempt"].as_str().unwrap(),
                    "--generation",
                    "1",
                    "--request-id",
                    "submit",
                    "--input",
                    &file,
                ];
                let receipt = cli.run(&args);
                assert_eq!(receipt["status"], "review");
                assert_eq!(cli.run(&args), receipt);
            }
            let row = wait(&cli, run, "review");
            assert_eq!(row["result"], expected);
            if mode == "cli" {
                let prompt = fs::read_to_string(cli.0.path().join("prompt")).unwrap();
                assert!(prompt.contains(&context["reportProtocol"].to_string()));
            }
        }
    }
}

#[test]
fn invalid_output_exit_failure_and_timeout_never_reach_review() {
    for (body, reason) in [
        ("exit 0", "完成事件"),
        (
            "echo '{\"status\":\"completed\",\"summary\":\"done\"}'",
            "验收证据",
        ),
        (
            "echo '{\"reportVersion\":1,\"status\":\"completed\",\"summary\":\"done\",\"evidence\":[{\"command\":\"test\",\"exitCode\":\"0\"}]}'",
            "evidence[0].exitCode",
        ),
        ("exit 7", "异常退出"),
        ("sleep 15", "超时"),
    ] {
        let (cli, id) = setup("custom", body, 1);
        let runs = start(&cli, &id, "custom", "manual", "android");
        let run = runs[0]["run"].as_str().unwrap();
        let response = cli.run(&[
            "agent",
            "execute",
            "--run",
            run,
            "--provider",
            "custom",
            "--mode",
            "cli",
            "--foreground",
        ]);
        assert_eq!(response["status"], "failed");
        let row = wait(&cli, run, "failed");
        assert!(
            row["result"]["summary"].as_str().unwrap().contains(reason),
            "{row}"
        );
    }
}

#[test]
fn same_workspace_is_serialized_and_cancellation_releases_it() {
    let (cli, id) = setup(
        "custom",
        &format!(
            "if [ ! -e first ]; then touch first; sleep 15; fi\necho '{}'",
            report()
        ),
        25,
    );
    let runs = start(&cli, &id, "custom", "cli", "android,ohos");
    let dir = cli.0.path();
    let started = Instant::now();
    while !dir.join("first").exists() {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(50));
    }
    let prompt = fs::read_to_string(dir.join("prompt")).unwrap();
    let first = usize::from(prompt.contains("\"platform\":\"ohos\""));
    let run = runs[first]["run"].as_str().unwrap();
    let other = runs[1 - first]["run"].as_str().unwrap();
    thread::sleep(Duration::from_millis(350));
    assert_eq!(
        fs::read_to_string(dir.join("invocations"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    cli.run(&["run", "cancel", "--run", run, "--request-id", "cancel"]);
    wait(&cli, other, "review");
    assert_eq!(cli.db().run(run).unwrap()["status"], "cancelled");
}

#[test]
fn smart_prefers_idle_listener_and_unread_reservations_can_be_reassigned() {
    let (cli, id) = setup("claude", "exit 1", 5);
    let mut db = cli.db();
    let listener = db
        .start_listener(
            "desktop",
            devflow_core::ListenerConfig {
                agent: "Claude Code".into(),
                workflow: Some(id.clone()),
                platforms: vec![devflow_core::Platform::Android],
                include_expired: false,
            },
        )
        .unwrap();
    db.poll_listener(&listener.instance, 12345).unwrap();
    let runs = start(&cli, &id, "claude", "smart", "android");
    let run = runs[0]["run"].as_str().unwrap();
    assert_eq!(runs[0]["execution"]["mode"], "listener");
    db.poll_listener(&listener.instance, 12345).unwrap();
    assert_eq!(db.run(run).unwrap()["pendingListener"], "desktop");
    cli.run(&[
        "run",
        "transfer",
        "--run",
        run,
        "--mode",
        "manual",
        "--provider",
        "claude",
        "--session-policy",
        "fixed",
        "--session-id",
        SESSION,
    ]);
    db.poll_listener(&listener.instance, 12345).unwrap();
    assert_eq!(db.run(run).unwrap()["status"], "queued");
    let claim = [
        "task",
        "claim",
        "--run",
        run,
        "--agent",
        "Claude Code",
        "--request-id",
        "claim",
    ];
    cli.call(
        &[
            &claim[..],
            &["--session-id", "9b3a6d4f-8851-458d-8aa8-40566aa3524e"],
        ]
        .concat(),
        Some("invalid_input"),
    );
    cli.run(&[&claim[..], &["--session-id", SESSION]].concat());
    assert_eq!(db.run(run).unwrap()["sessions"][0]["provider"], "claude");
    assert!(!cli.0.path().join("invocations").exists());
}

#[test]
fn smart_records_manual_fallback_and_replays_without_running_again() {
    let (cli, id) = setup("claude", "exit 1", 5);
    fs::remove_file(cli.0.path().join("mock agent")).unwrap();
    let runs = start(&cli, &id, "claude", "smart", "android");
    assert_eq!(runs[0]["execution"]["mode"], "manual");
    assert!(runs[0]["execution"]["reason"].is_string());
    assert_eq!(runs, start(&cli, &id, "claude", "smart", "android"));
    let run = runs[0]["run"].as_str().unwrap();
    let logs = cli.run(&["run", "logs", "--run", run]);
    assert_eq!(
        logs.as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "dispatch")
            .count(),
        1
    );
}

#[test]
fn transfer_requires_current_owner_and_routes_only_to_matching_listener() {
    let (cli, id) = setup("custom", "exit 1", 1);
    let runs = start(&cli, &id, "custom", "manual", "android");
    let run = runs[0]["run"].as_str().unwrap();
    let owner = cli.run(&[
        "task",
        "claim",
        "--run",
        run,
        "--agent",
        "A",
        "--request-id",
        "claim",
    ]);
    let transfer = [
        "run",
        "transfer",
        "--run",
        run,
        "--mode",
        "listener",
        "--provider",
        "claude",
    ];
    cli.call(&transfer, Some("busy"));
    cli.run(
        &[
            &transfer[..],
            &[
                "--attempt",
                owner["attempt"].as_str().unwrap(),
                "--generation",
                "1",
                "--summary",
                "初步完成",
                "--next",
                "请复验",
            ],
        ]
        .concat(),
    );
    let mut db = cli.db();
    for agent in ["Codex", "Claude Code"] {
        let registration = db
            .start_listener(
                agent,
                devflow_core::ListenerConfig {
                    agent: agent.into(),
                    workflow: None,
                    platforms: vec![],
                    include_expired: false,
                },
            )
            .unwrap();
        db.poll_listener(&registration.instance, 12345).unwrap();
        let row = db.run(run).unwrap();
        assert_eq!(row["handoff"]["next"], "请复验");
        assert_eq!(row["pendingListener"].is_string(), agent == "Claude Code");
    }
}

#[test]
fn explicit_cli_failure_is_stable_and_only_smart_falls_back() {
    let (cli, id) = setup("custom", "exit 7", 5);
    fs::remove_file(cli.0.path().join("mock agent")).unwrap();
    let created = start(&cli, &id, "custom", "cli", "android");
    assert_eq!(created[0]["status"], "failed");
    assert!(created[0]["dispatchError"].is_string());
    assert_eq!(created, start(&cli, &id, "custom", "cli", "android"));
    assert_eq!(cli.run(&["agent", "recover"]), json!([]));
    let run = created[0]["run"].as_str().unwrap();
    assert_eq!(cli.db().run(run).unwrap()["status"], "failed");
}

#[test]
fn fixed_session_requires_confirmation_and_reconnect_does_not_end_a_turn() {
    for confirmed in [false, true] {
        let mut events = vec![json!({"type":"error","message":"Reconnecting... 1/5"})];
        if confirmed {
            events.push(json!({"type":"thread.started","thread_id":SESSION}));
        }
        events.push(json!({"type":"item.completed","item":{"type":"agent_message","text":report().to_string()}}));
        events.push(json!({"type":"turn.completed"}));
        let lines = events
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let (cli, id) = setup("codex", &format!("cat <<'END'\n{lines}\nEND"), 8);
        let runs = start(&cli, &id, "codex", "manual", "android");
        let run = runs[0]["run"].as_str().unwrap();
        let result = cli.run(&[
            "agent",
            "execute",
            "--run",
            run,
            "--provider",
            "codex",
            "--mode",
            "cli",
            "--session-policy",
            "fixed",
            "--session-id",
            SESSION,
            "--foreground",
        ]);
        assert_eq!(
            result["status"],
            if confirmed { "review" } else { "failed" }
        );
        assert!(
            cli.run(&["run", "logs", "--run", run])
                .to_string()
                .contains("Reconnecting")
        );
    }
}

#[test]
fn new_session_transfer_keeps_handoff_and_filters_diagnostics() {
    let (cli, id) = setup(
        "custom",
        "echo 'network unavailable' >&2\necho 'Authorization: Bearer private-example' >&2\nexit 7",
        8,
    );
    let runs = start(&cli, &id, "custom", "manual", "android");
    let run = runs[0]["run"].as_str().unwrap();
    let owner = cli.db().claim("lease", run, "tester").unwrap();
    cli.run(&[
        "run",
        "transfer",
        "--run",
        run,
        "--mode",
        "cli",
        "--provider",
        "custom",
        "--session-policy",
        "new",
        "--attempt",
        owner["attempt"].as_str().unwrap(),
        "--generation",
        "1",
        "--summary",
        "previous change",
        "--next",
        "remaining check",
        "--foreground",
    ]);
    let prompt = fs::read_to_string(cli.0.path().join("prompt")).unwrap();
    assert!(prompt.contains("previous change") && prompt.contains("remaining check"));
    let log = cli.run(&["run", "logs", "--run", run]).to_string();
    assert!(log.contains("network unavailable") && !log.contains("private-example"));
    assert!(log.contains("异常退出"));
}

#[test]
fn interruption_stops_agent_and_releases_workspace_for_other_claimants() {
    let (cli, id) = setup("custom", "touch started\nsleep 1.5\ntouch late-write", 8);
    let runs = start(&cli, &id, "custom", "manual", "android,ohos");
    let first = runs[0]["run"].as_str().unwrap();
    let other = runs[1]["run"].as_str().unwrap();
    let worker = cli.run(&[
        "agent",
        "execute",
        "--run",
        first,
        "--mode",
        "cli",
        "--provider",
        "custom",
    ]);
    let started = Instant::now();
    while !cli.0.path().join("started").exists() {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(20));
    }
    let mut db = cli.db();
    assert!(matches!(
        db.claim("busy", other, "B"),
        Err(devflow_core::Error::Occupied)
    ));
    cli.run(&[
        "run",
        "transfer",
        "--run",
        other,
        "--mode",
        "listener",
        "--provider",
        "claude",
    ]);
    let listener = db
        .start_listener(
            "other",
            devflow_core::ListenerConfig {
                agent: "Claude".into(),
                workflow: None,
                platforms: vec![],
                include_expired: false,
            },
        )
        .unwrap();
    db.poll_listener(&listener.instance, 123).unwrap();
    assert_eq!(db.run(other).unwrap()["status"], "queued");
    let pid = worker["pid"].as_u64().unwrap();
    assert!(
        std::process::Command::new("/bin/kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait(&cli, first, "failed");
    db.poll_listener(&listener.instance, 123).unwrap();
    assert_eq!(db.run(other).unwrap()["pendingListener"], "other");
    thread::sleep(Duration::from_millis(1600));
    assert!(!cli.0.path().join("late-write").exists());
}

#[test]
fn swarm_cli_workers_share_a_repository_but_not_their_worktrees() {
    // Both real subprocesses must reach this barrier before either can finish.
    let (cli, _) = setup(
        "custom",
        &format!(
            r#"
barrier="$(dirname "$0")/workers"
pwd >> "$barrier"
while [ "$(wc -l < "$barrier")" -lt 2 ]; do sleep 0.05; done
echo '{}'"#,
            report()
        ),
        5,
    );
    let repo = cli.0.path().join("client");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "base",
        "--allow-empty",
    ]);
    let mut db = cli.db();
    let change = devflow_core::GroupChange::Update {
        id: db.read().unwrap().project.group_id,
        name: None,
        config: Some(json!({"bindings":[{"platform":"android","directory":repo}]})),
    };
    db.change_group("repo", 3, change, false).unwrap();
    let definition = json!({"name":"同仓并行","enhancement":"swarm","mode":"semi",
    "platforms":["android"],"roles":["开发"],"nodes":[
        {"key":"left","name":"列表","solution":"实现列表"},
        {"key":"right","name":"搜索","solution":"实现搜索"}
    ]});
    let created = db
        .edit(
            4,
            "flow",
            devflow_core::author::Edit::Generate(serde_json::from_value(definition).unwrap()),
            false,
        )
        .unwrap();
    let batch = cli.run(&[
        "workflow",
        "run",
        "--id",
        created["workflow"].as_str().unwrap(),
        "--draft",
        "--revision",
        "5",
        "--request-id",
        "start-both",
        "--mode",
        "cli",
        "--provider",
        "custom",
    ]);
    let tasks = batch["runs"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    let rows: Vec<_> = tasks
        .iter()
        .map(|task| wait(&cli, task["run"].as_str().unwrap(), "review"))
        .collect();
    let a = &rows[0]["result"]["git"][0];
    let b = &rows[1]["result"]["git"][0];
    assert_eq!(a["base"], b["base"]);
    assert_ne!(a["root"], b["root"]);
    assert!(!repo.join("invocations").exists());
}

#[test]
fn swarm_skips_busy_workspace_to_run_an_independent_branch_in_parallel() {
    // The first two workers must actually overlap. A serial queue times out here.
    let (cli, _) = setup(
        "custom",
        &format!(
            r#"
echo ready > started
while [ ! -f ../left/started ] || [ ! -f ../right/started ]; do sleep 0.05; done
echo '{}'"#,
            report()
        ),
        4,
    );
    let left = cli.0.path().join("left");
    let right = cli.0.path().join("right");
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    let group = cli.db().group(None).unwrap();
    let config = cli.input(json!({"maxConcurrency":2,"maxPerProvider":2,"bindings":[
        {"platform":"android","directory":left},
        {"platform":"android","directory":right}
    ]}));
    cli.run(&[
        "project",
        "update",
        "--id",
        group["group"]["id"].as_str().unwrap(),
        "--input",
        &config,
        "--revision",
        "3",
        "--request-id",
        "roots",
    ]);
    let bindings = cli.db().read().unwrap().config.bindings;
    let nodes: Vec<_> = [
        &bindings[0].directory,
        &bindings[0].directory,
        &bindings[1].directory,
    ]
    .iter()
    .enumerate()
    .map(|(i, dir)| {
        json!({
            "key":format!("node{i}"),"name":format!("模块 {i}"),"solution":"实现",
            "targetRoles":{"android":"开发"},"targetDirectories":{"android":[dir]}
        })
    })
    .collect();
    let input = cli.input(
        json!({"name":"独立分支","enhancement":"swarm","mode":"semi",
        "platforms":["android"],"roles":["开发"],"nodes":nodes}),
    );
    let flow = cli.run(&[
        "workflow",
        "generate",
        "--no-bind",
        "--input",
        &input,
        "--revision",
        "4",
        "--request-id",
        "parallel",
    ]);
    let started = cli.run(&[
        "workflow",
        "run",
        "--id",
        flow["workflow"].as_str().unwrap(),
        "--draft",
        "--revision",
        "5",
        "--request-id",
        "dispatch",
        "--mode",
        "cli",
        "--provider",
        "custom",
    ]);
    assert_eq!(started["runs"][1]["waitingFor"], "workspace");
    assert_eq!(started["runs"][2]["status"], "claimed");
    for task in started["runs"].as_array().unwrap() {
        wait(&cli, task["run"].as_str().unwrap(), "review");
    }
    assert_eq!(
        fs::read_to_string(left.join("invocations"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert_eq!(
        fs::read_to_string(right.join("invocations"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn delegated_cli_replays_one_assignment_and_reports_to_main() {
    let (cli, id) = setup("custom", &format!("echo '{}'", report()), 8);
    cli.run(&[
        "workflow",
        "update",
        "--id",
        &id,
        "--enhancement",
        "swarm",
        "--revision",
        "3",
        "--request-id",
        "swarm",
    ]);
    let started = cli.run(&[
        "workflow",
        "run",
        "--id",
        &id,
        "--draft",
        "--platform",
        "android",
        "--revision",
        "4",
        "--request-id",
        "start",
        "--mode",
        "manual",
    ]);
    let run = started["runs"][0]["run"].as_str().unwrap();
    let assign = [
        "agent",
        "delegate",
        "--run",
        run,
        "--source",
        "independent",
        "--to",
        "worker-a",
        "--mode",
        "cli",
        "--provider",
        "custom",
        "--request-id",
        "delegate",
    ];
    let first = cli.run(&assign);
    let row = wait(&cli, run, "review");
    assert_eq!(row["execution"]["agent"], "worker-a");
    assert_eq!(cli.run(&assign), first);
    let invocations = fs::read_to_string(cli.0.path().join("invocations")).unwrap();
    assert_eq!(invocations.lines().count(), 1);
    let prompt = fs::read_to_string(cli.0.path().join("prompt")).unwrap();
    assert!(prompt.contains("worker-a") && prompt.contains("assigned"));
    let mail = cli.run(&["agent", "inbox", "--workflow", &id]);
    let messages = mail["messages"].as_array().unwrap();
    assert!(messages.iter().any(|m| m["kind"] == "progress"));
    assert!(messages.iter().all(|m| m["sender"] == "worker-a"));
    assert_eq!(messages.last().unwrap()["kind"], "review");
}

#[test]
fn swarm_refills_after_worker_exit_without_a_desktop() {
    let (cli, id) = setup("custom", &format!("sleep 0.35\necho '{}'", report()), 8);
    cli.run(&[
        "workflow",
        "update",
        "--id",
        &id,
        "--enhancement",
        "swarm",
        "--max-per-provider",
        "1",
        "--revision",
        "3",
        "--request-id",
        "swarm",
    ]);
    let args = [
        "workflow",
        "run",
        "--id",
        &id,
        "--draft",
        "--revision",
        "4",
        "--request-id",
        "both",
        "--mode",
        "cli",
        "--provider",
        "custom",
    ];
    let started = cli.run(&args);
    assert_eq!(started["runs"][0]["status"], "claimed");
    assert_eq!(started["runs"][1]["waitingFor"], "capacity");
    assert_eq!(cli.run(&args)["instanceId"], started["instanceId"]);
    for task in started["runs"].as_array().unwrap() {
        wait(&cli, task["run"].as_str().unwrap(), "review");
    }
    let instances = cli.run(&["workflow", "instances", "--id", &id]);
    assert_eq!(
        instances["instances"][0]["runs"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn pending_assignment_is_dispatched_once_after_resume() {
    let (cli, id) = setup("custom", &format!("echo '{}'", report()), 8);
    let mut db = cli.db();
    let execution = devflow_core::Execution {
        provider: Some("custom".into()),
        mode: "cli".into(),
        session_policy: "smart".into(),
        session_id: None,
    };
    let result = db
        .run_workflow_with(
            "start",
            &id,
            3,
            true,
            &[devflow_core::Platform::Android],
            ("", Some(execution)),
        )
        .unwrap();
    let run = result["runs"][0]["run"].as_str().unwrap();
    db.set_workflow_pause("pause", &id, Some("hold")).unwrap();
    assert_eq!(cli.run(&["agent", "recover"]), json!([]));
    let args = [
        "workflow",
        "resume",
        "--id",
        &id,
        "--request-id",
        "continue",
    ];
    let resumed = cli.run(&args);
    assert_eq!(resumed["resumed"][0]["status"], "claimed");
    wait(&cli, run, "review");
    assert_eq!(cli.run(&args), resumed);
    assert_eq!(cli.run(&["agent", "recover"]), json!([]));
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn source_preferences_choose_among_available_listener_host_and_cli() {
    let (cli, _) = setup("custom", &format!("echo '{}'", report()), 10);
    let mut db = cli.db();
    let group = db.read().unwrap().project.group_id;
    let listener = db
        .start_listener(
            "available",
            devflow_core::ListenerConfig {
                agent: "Custom".into(),
                workflow: None,
                platforms: vec![],
                include_expired: false,
            },
        )
        .unwrap();
    db.poll_listener(&listener.instance, 1).unwrap();
    let launch = |policy: &str| {
        let input = cli.input(
            json!({"name":"优先级","platforms":["android"],"roles":["开发"],
            "nodes":[{"key":"a","name":"列表","solution":"测试","acceptance":false}]}),
        );
        cli.run(&[
            "swarm",
            "it",
            "--project",
            &group,
            "--input",
            &input,
            "--source-policy",
            policy,
            "--provider",
            "custom",
            "--native",
            "--coordinator-provider",
            "custom",
            "--session-id",
            "coordinator",
        ])
    };
    for (policy, expected) in [
        ("smart", "listener"),
        ("prefer-native", "native"),
        ("prefer-independent", "listener"),
    ] {
        let started = launch(policy);
        assert_eq!(started["runs"][0]["execution"]["mode"], expected);
        db.cancel_run(policy, started["runs"][0]["run"].as_str().unwrap())
            .unwrap();
    }
    db.stop_listener("available").unwrap();
    let independent = launch("prefer-independent");
    assert_eq!(independent["runs"][0]["execution"]["mode"], "cli");
    wait(
        &cli,
        independent["runs"][0]["run"].as_str().unwrap(),
        "review",
    );
    let waiting = launch("smart");
    assert_eq!(waiting["runs"][0]["execution"]["mode"], "native");
    cli.run(&[
        "swarm",
        "host",
        "--id",
        waiting["workflow"].as_str().unwrap(),
        "--provider",
        "custom",
        "--session-id",
        "coordinator",
    ]);
    cli.run(&["agent", "recover"]);
    let fallback = wait(&cli, waiting["runs"][0]["run"].as_str().unwrap(), "review");
    assert_eq!(fallback["execution"]["mode"], "cli");
    assert!(fallback["execution"]["fallback"].is_string());
}

#[test]
fn native_developer_keeps_repairs_and_uses_independent_verification() {
    let (cli, _) = setup(
        "custom",
        r#"
if test -f checked; then
    echo '{"status":"completed","summary":"复验通过","checks":[{"name":"回归","status":"passed","summary":"符合条件"}]}'
else
    touch checked
    echo '{"status":"completed","summary":"验收失败","checks":[{"name":"回归","status":"failed","summary":"缺少字段"}]}'
fi"#,
        10,
    );
    let group = cli.db().read().unwrap().project.group_id;
    let input = cli.input(
        json!({"name":"验收","platforms":["android"],"roles":["开发"],
        "nodes":[{"key":"a","name":"接口","solution":"实现接口","checks":["回归"]}]}),
    );
    let started = cli.run(&[
        "swarm",
        "it",
        "--project",
        &group,
        "--input",
        &input,
        "--source-policy",
        "native-only",
        "--provider",
        "custom",
        "--native",
        "--coordinator-provider",
        "custom",
        "--session-id",
        "coordinator",
    ]);
    let run = started["runs"][0]["run"].as_str().unwrap();
    assert_eq!(started["runs"][0]["execution"]["mode"], "native");
    let delegated = cli.run(&[
        "agent",
        "delegate",
        "--run",
        run,
        "--source",
        "native",
        "--to",
        "builder",
        "--provider",
        "custom",
        "--via-parent",
        "--request-id",
        "delegate",
    ]);
    for (round, generation) in [("first", "1"), ("second", "3")] {
        let lease = cli.run(&[
            "task",
            "claim",
            "--agent",
            "main",
            "--on-behalf-of",
            "builder",
            "--run",
            run,
            "--request-id",
            &format!("claim-{round}"),
        ]);
        assert_eq!(lease["delegation"]["id"], delegated["delegation"]["id"]);
        cli.run(&[
            "task",
            "submit",
            "--attempt",
            lease["attempt"].as_str().unwrap(),
            "--generation",
            generation,
            "--request-id",
            round,
            "--input",
            &cli.input(report()),
        ]);
        if round == "first" {
            let repair = wait(&cli, run, "queued");
            assert_eq!(repair["phase"], "repair");
            assert_eq!(repair["execution"]["source"], "native");
        }
    }
    let result = wait(&cli, run, "accepted");
    assert_eq!(result["execution"]["source"], "independent");
    assert_eq!(result["execution"]["request"]["sessionPolicy"], "new");
    let sources = cli
        .db()
        .run_events(run, 0)
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "claimed")
        .map(|e| e["detail"]["source"].clone())
        .collect::<Vec<_>>();
    assert_eq!(sources, ["native", "independent", "native", "independent"]);
}

#[test]
fn swarm_it_detects_and_integrates_two_git_repositories() {
    let (cli, _) = setup("custom", "", 15);
    let base = cli.0.path().canonicalize().unwrap();
    let db = cli.db();
    let group = db.read().unwrap().project.group_id;
    fs::write(base.join("mock agent"),r#"#!/bin/sh
set -eu
if grep -q '"phase":"verify"'; then
    test -f delivered.txt
    echo '{"status":"completed","summary":"复验","checks":[{"name":"交付文件","status":"passed","summary":"已在独立快照检查文件"}]}'
else
    echo "ok" > delivered.txt
    echo '{"status":"completed","summary":"已交付","evidence":["已生成文件"]}'
fi"#).unwrap();
    let rust = base.join("api");
    let python = base.join("tools");
    for (repo, marker) in [(&rust, "Cargo.toml"), (&python, "pyproject.toml")] {
        fs::create_dir(repo).unwrap();
        fs::write(repo.join(marker), "").unwrap();
        for args in [
            vec!["init", "-b", "main", "-q"],
            vec!["add", marker],
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@example.invalid"],
            vec!["commit", "-qm", "base"],
        ] {
            assert!(
                std::process::Command::new("git")
                    .current_dir(repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }
    let input=cli.input(json!({"name":"双仓交付","nodes":[
        {"key":"server","name":"接口","solution":"生成交付文件","checks":["交付文件"],"targetRoles":{"rust":"开发"}},
        {"key":"tool","name":"工具","solution":"生成交付文件","checks":["交付文件"],"targetRoles":{"python":"开发"}}
    ]}));
    let result = cli.run(&[
        "swarm",
        "it",
        "--input",
        &input,
        "--root",
        rust.to_str().unwrap(),
        "--root",
        python.to_str().unwrap(),
        "--project",
        &group,
        "--provider",
        "custom",
        "--mode",
        "cli",
    ]);
    assert_eq!(result["runs"].as_array().unwrap().len(), 2);
    let status = cli.run(&[
        "swarm",
        "status",
        "--id",
        result["workflow"].as_str().unwrap(),
        "--timeout",
        "20",
    ]);
    assert_eq!(status["stage"], "complete", "{status}");
    for run in result["runs"].as_array().unwrap() {
        let row = db.run(run["run"].as_str().unwrap()).unwrap();
        assert_eq!(row["status"], "accepted");
        assert_eq!(row["generation"], 2);
        let repo = if row["platform"] == "rust" {
            &rust
        } else {
            &python
        };
        assert_eq!(
            row["input"]["context"]["development"]["bindings"][0]["repository"],
            json!(repo)
        );
        assert_eq!(
            fs::read_to_string(repo.join("delivered.txt")).unwrap(),
            "ok\n"
        );
    }
}

#[test]
fn swarm_worker_splits_and_returns_to_the_same_parent_for_integration() {
    let (cli, _) = setup(
        "custom",
        r#"
if grep -q '"phase":"verify"' prompt; then
    echo '{"status":"completed","summary":"独立验收","checks":[{"name":"回归","status":"passed","summary":"通过"}]}'
elif test ! -e split_once; then
    touch split_once
    echo '{"status":"split","subflow":{"nodes":[{"key":"child","name":"接口","solution":"实现接口","checks":["回归"]}]}}'
else
    echo '{"status":"completed","summary":"实现完成","evidence":["开发自测"]}'
fi"#,
        10,
    );
    let group = cli.db().group(None).unwrap();
    let file = cli.input(
        json!({"name":"分层","platforms":["android"],"roles":["开发"],"maxConcurrency":1,
        "nodes":[{"key":"root","name":"列表","solution":"展示接口数据","checks":["回归"]}]}),
    );
    let launch = cli.run(&[
        "swarm",
        "it",
        "--project",
        group["group"]["id"].as_str().unwrap(),
        "--input",
        &file,
        "--provider",
        "custom",
        "--mode",
        "cli",
        "--request-id",
        "launch",
    ]);
    let id = launch["workflow"].as_str().unwrap();
    let status = cli.run(&["swarm", "status", "--id", id, "--timeout", "12"]);
    assert_eq!(status["stage"], "complete", "{status}");
    assert_eq!(status["done"], 2);
    let run = cli
        .db()
        .run(launch["runs"][0]["run"].as_str().unwrap())
        .unwrap();
    assert_eq!(run["generation"], 3);
    assert_eq!(
        run["input"]["context"]["subflow"]["tasks"][0]["run"],
        status["workflows"][1]["nodes"][0]["acceptedRun"]
    );
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        5
    );
}

#[test]
fn swarm_it_drives_development_independent_checks_repair_and_join() {
    let (cli, _) = setup(
        "custom",
        r#"
if grep -q '"phase":"verify"' prompt; then
    grep -q '"sessionPolicy":"new"' prompt
    grep -q '"completed":"checks"' prompt
    if test -e failed_once; then
        echo '{"reportVersion":1,"status":"completed","summary":"独立验收通过","checks":[{"name":"回归","status":"passed","summary":"通过"}]}'
    else
        touch failed_once
        echo '{"reportVersion":1,"status":"completed","summary":"需修复","checks":[{"name":"回归","status":"failed","summary":"断言失败"}]}'
    fi
else
    grep -q '"completed":"evidenceOrChecks"' prompt
    echo '{"reportVersion":1,"status":"completed","summary":"实现完成","evidence":[{"command":"test","exitCode":0,"log":"test.log"}]}'
fi"#,
        10,
    );
    let group = cli.db().group(None).unwrap();
    let file = cli.input(
        json!({"name":"端到端","platforms":["android"],"roles":["开发"],"nodes":[
            {"key":"a","name":"列表","solution":"分页","checks":["回归"]},
            {"key":"b","name":"集成","solution":"联调","checks":["回归"],"dependsOn":["a"]}
        ]}),
    );
    let args = [
        "swarm",
        "it",
        "--project",
        group["group"]["id"].as_str().unwrap(),
        "--input",
        &file,
        "--provider",
        "custom",
        "--mode",
        "cli",
        "--request-id",
        "swarm-run",
    ];
    let launched = cli.run(&args);
    let first = launched["runs"][0]["run"].as_str().unwrap();
    let accepted = wait(&cli, first, "accepted");
    assert_eq!(accepted["generation"], 4);
    assert_eq!(accepted["repairs"], 1);
    assert_eq!(accepted["result"]["evidence"][0]["exitCode"], 0);
    assert_eq!(accepted["result"]["verification"]["reportVersion"], 1);
    let flow = launched["workflow"].as_str().unwrap();
    let status = cli.run(&["swarm", "status", "--id", flow, "--timeout", "10"]);
    assert_eq!(status["stage"], "complete", "{status}");
    assert_eq!(status["done"], 2);
    assert!(status["unread"].as_u64().unwrap() > 0);
    assert_eq!(cli.run(&args)["instanceId"], launched["instanceId"]);
    assert_eq!(cli.db().list_runs(Some(flow), true).unwrap().len(), 2);
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        6
    );
}

#[test]
fn automatic_review_starts_a_fresh_worker_then_dispatches_the_next_node() {
    let (cli, flow) = setup(
        "custom",
        r#"
if grep -q '"phase":"verify"' prompt; then
    grep -q '"sessionPolicy":"new"' prompt
    grep -q '"skills":\["view-check"\]' prompt
    echo '{"status":"completed","summary":"独立通过","checks":[{"name":"回归","status":"passed","summary":"测试通过"}]}'
else
    echo '{"status":"completed","summary":"开发完成","evidence":["已自测"]}'
fi"#,
        10,
    );
    let mut db = cli.db();
    let mut state = db.read().unwrap();
    let graph = &mut state.project.flows[0].draft;
    graph.mode = 2;
    let node = &mut graph.nodes[0];
    node.checks = vec!["回归".into()];
    node.extra.insert("skills".into(), json!(["view-check"]));
    node.extra.insert(
        "acceptance".into(),
        json!({"mode":"auto","reviewer":"Custom"}),
    );
    let revision = db.save(state.revision, state.project).unwrap();
    let started = cli.run(&[
        "workflow",
        "run",
        "--id",
        &flow,
        "--platform",
        "android",
        "--draft",
        "--revision",
        &revision.to_string(),
        "--request-id",
        "start-auto",
        "--mode",
        "cli",
        "--provider",
        "custom",
    ]);
    let run = started["runs"][0]["run"].as_str().unwrap();
    let accepted = wait(&cli, run, "accepted");
    assert_eq!(accepted["generation"], 2);
    let next = db.list_runs(Some(&flow), false).unwrap().pop().unwrap();
    let reviewed = wait(&cli, next["run"].as_str().unwrap(), "review");
    assert_eq!(reviewed["phase"], "develop");
    assert_eq!(reviewed["input"]["previous"], run);
    assert_eq!(
        fs::read_to_string(cli.0.path().join("invocations"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[test]
fn custom_adapter_requires_a_single_final_report_and_confirms_resumed_session() {
    let result = json!({"type":"result","report":report()});
    for (events, expected) in [
        (result.to_string(), "review"),
        (format!("{result}\n{result}"), "failed"),
        (
            json!({"type":"progress","summary":"检查中"}).to_string(),
            "failed",
        ),
        (
            json!({"type":"result","sessionId":"wrong","report":report()}).to_string(),
            "failed",
        ),
    ] {
        let body = format!(
            r#"test "$AGENT_DIR" = "$HOME"
test "$1" = 'with spaces'
test "$2" = '--resume=work-1'
cat <<'END'
{{"type":"session","sessionId":"work-1"}}
{{"type":"progress","summary":"执行测试"}}
{events}
END
exit 7"#
        );
        let (cli, id) = setup("custom", &body, 8);
        let config = cli.input(json!({"args":["with spaces"],"envFrom":{"AGENT_DIR":"HOME"},
            "input":"json","output":"jsonl","successCodes":[7],"resumeArgs":["--resume={sessionId}"]}));
        cli.run(&[
            "agent",
            "configure",
            "--provider",
            "custom",
            "--adapter",
            &config,
            "--revision",
            "3",
            "--request-id",
            "adapter",
        ]);
        let runs = cli.run(&[
            "workflow",
            "run",
            "--id",
            &id,
            "--platform",
            "android",
            "--draft",
            "--revision",
            "4",
            "--request-id",
            "begin",
            "--provider",
            "custom",
            "--mode",
            "manual",
        ]);
        let run = runs["runs"][0]["run"].as_str().unwrap();
        let receipt = cli.run(&[
            "agent",
            "execute",
            "--run",
            run,
            "--provider",
            "custom",
            "--mode",
            "cli",
            "--session-policy",
            "fixed",
            "--session-id",
            "work-1",
            "--foreground",
        ]);
        let row = cli.db().run(run).unwrap();
        assert_eq!(receipt["status"], expected, "{}", row["result"]);
        assert_eq!(row["sessions"][0]["sessionId"], "work-1");
        let input: Value =
            serde_json::from_slice(&fs::read(cli.0.path().join("prompt")).unwrap()).unwrap();
        assert_eq!(input["sessionId"], "work-1");
        assert_eq!(input["run"], run);
        assert_eq!(
            input["input"]["context"]["development"]["bindings"][0]["role"],
            "开发"
        );
        assert!(input["protocol"].as_str().unwrap().contains("result"));
    }
}

#[test]
fn claude_desktop_claim_uses_real_lease_and_rejects_wrong_provider_or_profile() {
    use std::process::Command;
    let (cli, flow) = setup("claude", "exit 1", 120);
    let mut db = cli.db();
    let mut state = db.read().unwrap();
    let task = &mut state.project.flows[0].draft.nodes[0];
    task.checks = vec!["回归".into()];
    task.extra.insert(
        "acceptance".into(),
        json!({"mode":"agent","reviewer":"Claude Code"}),
    );
    db.save(state.revision, state.project).unwrap();
    let started = cli.run(&[
        "workflow",
        "run",
        "--id",
        &flow,
        "--platform",
        "android",
        "--draft",
        "--revision",
        "4",
        "--request-id",
        "start-claude",
        "--mode",
        "session",
        "--session-policy",
        "fixed",
        "--provider",
        "claude",
        "--session-id",
        SESSION,
    ]);
    let run = started["runs"][0]["run"].as_str().unwrap();
    let row = db.run(run).unwrap();
    let id = row["execution"]["requestId"].as_str().unwrap();
    assert_eq!(db.session_status(id).unwrap()["transport"], "claude_socket");
    let from_claude = |session: &str, profile: &str, args: &[&str], ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_devflow"))
            .current_dir(cli.0.path())
            .env_remove("CODEX_THREAD_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env("CLAUDE_CODE_SESSION_ID", session)
            .env("CLAUDE_CONFIG_DIR", cli.0.path().join(profile))
            .args(["--db", "test.db", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(if ok { &out.stdout } else { &out.stderr }).unwrap()
    };
    assert!(db.session_claim(id, SESSION, None).is_err());
    let accept = ["session", "claim", "--request-id", id];
    let accepted = from_claude(SESSION, "original", &accept, true);
    assert_eq!(accepted["kind"], "develop");
    from_claude(SESSION, "other", &accept, false);
    let claim = [
        "task",
        "claim",
        "--provider",
        "claude",
        "--session-source",
        "desktop",
        "--run",
        run,
        "--agent",
        "Claude Code",
        "--request-id",
        id,
    ];
    from_claude(SESSION, "other", &claim, false);
    let lease = from_claude(SESSION, "original", &claim, true);
    let beat = [
        "task",
        "heartbeat",
        "--attempt",
        lease["attempt"].as_str().unwrap(),
        "--generation",
        "1",
        "--request-id",
        "pulse",
    ];
    from_claude(SESSION, "other", &beat, false);
    from_claude(SESSION, "original", &beat, true);
    let file = cli.input(report());
    from_claude(
        SESSION,
        "original",
        &[
            "task",
            "submit",
            "--attempt",
            lease["attempt"].as_str().unwrap(),
            "--generation",
            "1",
            "--request-id",
            "deliver",
            "--input",
            &file,
        ],
        true,
    );
    assert_eq!(db.session_status(id).unwrap()["status"], "completed");
    let mut assign = [
        "agent",
        "execute",
        "--run",
        run,
        "--mode",
        "session",
        "--provider",
        "claude",
        "--session-policy",
        "fixed",
        "--session-id",
        SESSION,
    ];
    cli.call(&assign, Some("invalid_input"));
    let reviewer = "14a45ba1-916d-4111-9cab-929dff3c592e";
    assign[11] = reviewer;
    let next = cli.run(&assign);
    let review = next["execution"]["requestId"].as_str().unwrap();
    let verify = ["session", "claim", "--request-id", review];
    from_claude(SESSION, "original", &verify, false);
    assert_eq!(
        from_claude(reviewer, "original", &verify, true)["kind"],
        "verify"
    );
    let lease = from_claude(
        reviewer,
        "original",
        &[
            "task",
            "claim",
            "--run",
            run,
            "--agent",
            "Claude Code",
            "--provider",
            "claude",
            "--request-id",
            review,
        ],
        true,
    );
    let file = cli.input(json!({"status":"completed","summary":"核对通过",
        "checks":[{"name":"回归","status":"passed","summary":"通过"}]}));
    from_claude(
        reviewer,
        "original",
        &[
            "task",
            "submit",
            "--attempt",
            lease["attempt"].as_str().unwrap(),
            "--generation",
            &lease["generation"].to_string(),
            "--request-id",
            "review",
            "--input",
            &file,
        ],
        true,
    );
    assert_eq!(db.session_status(review).unwrap()["status"], "completed");
    assert_eq!(db.run(run).unwrap()["status"], "review");
}

#[test]
fn antigravity_coordination_recovers_only_the_bound_batch_and_never_creates_a_cli_session() {
    let (cli, flow, _run, owner) = coordinator("exit 91");
    let mut db = cli.db();
    let session = devflow_core::AgentSession {
        provider: "antigravity".into(),
        session_id: SESSION.into(),
        source: "desktop".into(),
        cwd: cli.0.path().to_string_lossy().into_owned(),
        log_path: None,
        summary: None,
    };
    let edit = devflow_core::author::Edit::Agent {
        workflow: flow.clone(),
        config: None,
        session: Some(session.clone()),
    };
    db.edit(db.revision().unwrap(), "bind-ag", edit, false)
        .unwrap();
    db.register_session(&session, "project-and-env", "AG")
        .unwrap();
    let first = notice(&cli, &owner, "question");
    let wake = ["swarm", "wake", "--id", &flow];
    cli.run(&wake);
    cli.run(&wake);
    let identity = devflow_core::SessionIdentity {
        provider: "antigravity".into(),
        id: SESSION.into(),
        scope: "project-and-env".into(),
    };
    let pending = db.session_inbox_for(Some(&identity)).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["transport"], "antigravity_sidecar");
    assert_eq!(pending[0]["status"], "created");
    let id = pending[0]["requestId"].as_str().unwrap();
    assert!(db.session_claim(id, SESSION, None).is_err());
    assert_eq!(
        db.session_claim(id, identity.clone(), None).unwrap()["kind"],
        "coordinate"
    );
    let later = notice(&cli, &owner, "later");
    let reply = |message: &Value| json!({"summary":"处理完成","replies":[{"id":message["id"],"text":"已确认"}]});
    assert!(
        db.session_reply(id, identity.clone(), None, reply(&later))
            .is_err()
    );
    db.session_reply(id, identity, None, reply(&first)).unwrap();
    assert_eq!(db.coordination(&flow).unwrap()[0]["pending"], 1);
    assert!(!cli.0.path().join("invocations").exists());
}

const BACKGROUND_THREAD: &str = "0053681d-7446-49a4-b09c-c100ee1b1000";

fn assistance_fixture(policy: Value) -> (Cli, String, String) {
    start_assistance(policy, false)
}

fn start_assistance(policy: Value, isolated: bool) -> (Cli, String, String) {
    assistance_scenario(policy, isolated, "normal")
}

fn assistance_scenario(policy: Value, isolated: bool, scenario: &str) -> (Cli, String, String) {
    let (cli, flow) = setup("codex", "", 10);
    bind_desktop(&cli, &flow);
    queue_fixture(&cli);
    let tool = cli.0.path().join("mock agent");
    let script=fs::read_to_string(&tool).unwrap().replace("    *) exit 1;;", r#"
    "exec --sandbox workspace-write "*)
        echo "$*" >> invocations
        cat > prompt
        echo '{"type":"thread.started","thread_id":"0053681d-7446-49a4-b09c-c100ee1b1000"}'
        if test "SCENARIO" = patch && ! test -f denied; then
            touch denied
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"failed\",\"summary\":\"Chromium 启动时 Permission denied\",\"next\":\"申请权限\"}"}}'
        elif test "SCENARIO" = patch && ! test -f corrected; then
            grep -q 'assistanceCorrection' prompt || exit 5
            touch corrected
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"permission_request\",\"permission\":{\"operation\":\"browser_test\",\"command\":[\"--password=private\"],\"reason\":\"EPERM\",\"checkpoint\":\"已完成编译\"}}"}}'
        elif test "SCENARIO" = local && ! test -f checkpoint; then
            touch checkpoint
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"permission_request\",\"permission\":{\"operation\":\"local_build\",\"command\":[\"tool\",\"build\"],\"reason\":\"EPERM\",\"checkpoint\":\"已离线准备\",\"networkScope\":\"local\"}}"}}'
        elif test "SCENARIO" = dependencies && ! test -f checkpoint; then
            touch checkpoint
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"permission_request\",\"permission\":{\"operation\":\"dependency_install\",\"command\":[\"tool\",\"install\"],\"reason\":\"EPERM\",\"checkpoint\":\"已核对锁文件\",\"capabilities\":[\"filesystem_write\"]}}"}}'
        elif test "SCENARIO" = blocked && ! test -f checkpoint; then
            touch checkpoint
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"failed\",\"failureKind\":\"environment\",\"summary\":\"依赖下载受限\",\"next\":\"恢复依赖\",\"permission\":{\"operation\":\"dependency_install\",\"command\":[\"tool\",\"install\"],\"reason\":\"network access denied\",\"checkpoint\":\"锁定依赖\"}}"}}'
        elif test "SCENARIO" = cache && ! test -f checkpoint; then
            touch checkpoint
            cache=$(sed -n 's/.*"cacheDir":"\([^"]*\)".*/\1/p' prompt | head -1)
            test -n "$cache" || exit 5
            printf '%s%s%s%s%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"permission_request\",\"permission\":{\"operation\":\"browser_test\",\"command\":[\"node\",\"' "$cache" '/playwright\"],\"reason\":\"EPERM\",\"checkpoint\":\"' "$cache" '\"}}"}}'
            echo '{"type":"turn.completed"}'
            exit 1
        elif test -f checkpoint && test "SCENARIO" = recover; then
            grep -q '11 samples' prompt || exit 5
            if ! test -f diagnosed; then
                touch diagnosed
                echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"failed\",\"summary\":\"IME unavailable\",\"pendingScenarios\":[\"keyboard\"],\"evidence\":[\"focus trace\"],\"recovery\":{\"askMain\":true}}"}}'
            else
                grep -q 'switch IME' prompt || exit 6
                echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"completed\",\"summary\":\"retested\",\"completedScenarios\":[\"keyboard\"],\"evidence\":[\"11 samples and new trace\"]}"}}'
            fi
        elif test -f checkpoint; then
            if test "SCENARIO" = dependencies && test -n "$CLANG_MODULE_CACHE_PATH"; then
                printf '%s\n' "$XDG_CACHE_HOME" > retry-cache
            fi
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"completed\",\"summary\":\"续作完成\",\"evidence\":[\"已核对报告\"]}"}}'
        else
            touch checkpoint
            echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"permission_request\",\"permission\":{\"operation\":\"browser_test\",\"command\":[\"node\",\"test.js\"],\"reason\":\"EPERM\",\"checkpoint\":\"已完成编译\",\"capabilities\":[\"browser_launch\",\"network\"]}}"}}'
        fi
        echo '{"type":"turn.completed"}';;
    *) exit 1;;"#);
    let script = if matches!(scenario, "device" | "recover") {
        script
            .replace("browser_test", "android_device_test")
            .replace(r#"\"browser_launch\""#, r#"\"device_access\""#)
            .replace(
                r#"\"network\"]"#,
                r#"\"network\"],\"networkScope\":\"local\""#,
            )
    } else if scenario == "legacy-network" {
        script
    } else {
        script.replace(r#",\"network\""#, "")
    };
    fs::write(tool, script.replace("SCENARIO", scenario)).unwrap();
    if isolated {
        let repo = cli.0.path().join("client");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("test.lock"), "cache").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "test.lock"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "base",
                "--allow-empty",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(&repo)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let mut db = cli.db();
        let change = devflow_core::GroupChange::Update {
            id: db.read().unwrap().project.group_id,
            name: None,
            config: Some(
                json!({"bindings":[{"platform":"android","directory":repo,"lockFile":"test.lock"}]}),
            ),
        };
        db.change_group("isolate", 4, change, false).unwrap();
    }
    let revision = cli.db().revision().unwrap();
    cli.run(&[
        "workflow",
        "update",
        "--id",
        &flow,
        "--revision",
        &revision.to_string(),
        "--request-id",
        "set-policy",
        "--assistance",
        &policy.to_string(),
        "--enhancement",
        if scenario == "recover" {
            "swarm"
        } else {
            "normal"
        },
        "--mode",
        if scenario == "recover" {
            "auto"
        } else {
            "semi"
        },
    ]);
    let result = cli.run(&[
        "workflow",
        "run",
        "--id",
        &flow,
        "--platform",
        "android",
        "--draft",
        "--revision",
        &(revision + 1).to_string(),
        "--request-id",
        "begin",
        "--provider",
        "codex",
        "--mode",
        "cli",
    ]);
    let run = result["runs"][0]["run"].as_str().unwrap().to_owned();
    let start = Instant::now();
    loop {
        let row = cli.db().run(&run).unwrap();
        if matches!(
            row["assistance"]["status"].as_str(),
            Some("waiting" | "user")
        ) {
            let id = row["assistance"]["requestId"].as_str().unwrap().to_owned();
            return (cli, run, id);
        }
        assert!(
            start.elapsed() < Duration::from_secs(6) && row["status"] == "claimed",
            "{} {} {}",
            row["status"],
            row["assistance"],
            row["result"]
        );
        thread::sleep(Duration::from_millis(40));
    }
}

#[test]
fn recovery_keeps_worktree_session_and_evidence_across_foreground_and_coordinator() {
    let (cli, run, id) = assistance_scenario(json!({"allowDeviceTests":true}), true, "recover");
    let main = |args: &[&str]| original_thread(&cli, SESSION, args);
    let mut db = cli.db();
    let before = db.run(&run).unwrap();
    main(&["session", "claim", "--request-id", &id]);
    main(&[
        "permission",
        "approve",
        "--request-id",
        &id,
        "--note",
        "device",
    ]);
    let claim = main(&["task", "assist-claim", "--request-id", &id]);
    assert_eq!(claim["payload"]["recovery"]["canRetryForeground"], true);
    let submit = |report: Value| {
        main(&[
            "task",
            "assist-submit",
            "--request-id",
            &id,
            "--input",
            &cli.input(report),
        ])
    };
    let mut failure = json!({"status":"failed","summary":"IME did not open","evidence":["11 samples"],
        "completedScenarios":["gesture"],"pendingScenarios":["keyboard","navigation"],
        "recovery":{"strategy":"check focus and continue navigation"}});
    let retry = submit(failure.clone());
    assert_eq!(retry["status"], "assisting");
    assert_eq!(retry["nextAction"], "retry_foreground");
    assert_eq!(submit(failure.clone())["replayed"], true);
    failure["completedScenarios"] = json!(["navigation"]);
    failure["pendingScenarios"] = json!(["keyboard"]);
    failure.as_object_mut().unwrap().remove("recovery");
    let failed = submit(failure.clone());
    assert_eq!(failed["result"]["resumeDevelopment"], true);
    assert_eq!(submit(failure)["replayed"], true);
    let start = Instant::now();
    let request = loop {
        if let Some(turn) = db
            .session_inbox(Some(SESSION))
            .unwrap()
            .into_iter()
            .find(|r| r["kind"] == "coordinate")
        {
            break turn["requestId"].as_str().unwrap().to_owned();
        }
        let row = db.run(&run).unwrap();
        assert!(
            row["status"] == "claimed" && start.elapsed() < Duration::from_secs(8),
            "{} {}",
            row["progress"],
            row["result"]
        );
        thread::sleep(Duration::from_millis(50));
    };
    let turn = db.session_claim(&request, SESSION, None).unwrap();
    let message = &turn["payload"]["context"]["messages"][0];
    assert_eq!(message["kind"], "recovery");
    assert_eq!(message["pendingScenarios"], json!(["keyboard"]));
    restart_assistance_worker(&cli, &run);
    let reply =
        json!({"summary":"retain evidence","replies":[{"id":message["id"],"text":"switch IME"}]});
    let receipt = db
        .session_reply(&request, SESSION, None, reply.clone())
        .unwrap();
    assert_eq!(receipt["resumed"][0], message["id"]);
    assert_eq!(
        db.session_reply(&request, SESSION, None, reply).unwrap(),
        receipt
    );
    let row = wait(&cli, &run, "review");
    assert_eq!(row["workspace"], before["workspace"]);
    assert_eq!(row["attempt"], before["attempt"]);
    assert_eq!(row["generation"], 1);
    assert_eq!(row["repairs"], 0);
    let context = db.run_context(&run).unwrap();
    assert_eq!(context["recovery"]["remaining"], 0);
    assert_eq!(context["recovery"]["foregroundRemaining"], 1);
    let events = db.run_events(&run, 0).unwrap();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e["kind"].as_str(), Some("failed" | "failure_notice")))
    );
    let root = std::path::Path::new(
        row["workspace"]["bindings"][0]["directory"]
            .as_str()
            .unwrap(),
    );
    let calls = fs::read_to_string(root.join("invocations")).unwrap();
    assert_eq!(
        calls
            .matches(&format!("resume {BACKGROUND_THREAD}"))
            .count(),
        2
    );
    assert!(!calls.contains("network_access=true"));
}

#[test]
fn assistance_resumes_original_thread_only_after_foreground_evidence() {
    let (cli, run, id) = assistance_fixture(json!({}));
    let before = cli.db().run(&run).unwrap();
    assert!(
        cli.db()
            .session_claim(&id, BACKGROUND_THREAD, None)
            .is_err()
    );
    let main = |args: &[&str]| original_thread(&cli, SESSION, args);
    let claim = ["session", "claim", "--request-id", &id];
    let receipt = main(&claim);
    assert_eq!(receipt["replayed"], false);
    assert_eq!(receipt["nextAction"], "review_foreground");
    assert!(receipt["timing"]["remainingSeconds"].as_i64().unwrap() > 1700);
    assert_eq!(main(&["permission", "list", "--mine"])[0]["requestId"], id);
    assert_eq!(
        original_thread(&cli, BACKGROUND_THREAD, &["permission", "list", "--mine"]),
        json!([])
    );
    assert_eq!(main(&claim)["replayed"], true);
    main(&[
        "permission",
        "approve",
        "--request-id",
        &id,
        "--note",
        "同意浏览器测试",
    ]);
    let claim = ["task", "assist-claim", "--request-id", &id];
    assert_eq!(main(&claim)["status"], "assisting");
    assert_eq!(main(&claim)["replayed"], true);
    let check = ["task", "assist-heartbeat", "--if-due", "--request-id", &id];
    let idle = main(&check);
    assert_eq!(idle["timing"]["heartbeatDue"], false);
    assert!(idle["payload"]["lastHeartbeat"].is_null());
    let sql = rusqlite::Connection::open(cli.0.path().join("test.db")).unwrap();
    sql.execute("UPDATE session_requests SET payload=json_set(payload,'$.claimedAt',unixepoch()-601) WHERE id=?",[&id]).unwrap();
    let renewed = main(&check);
    assert!(renewed["payload"]["lastHeartbeat"].is_number());
    assert!(renewed["timing"]["heartbeatInSeconds"].as_i64().unwrap() > 590);
    assert_eq!(
        main(&check)["payload"]["lastHeartbeat"],
        renewed["payload"]["lastHeartbeat"]
    );
    assert_eq!(cli.db().run(&run).unwrap()["status"], "claimed");
    let input=cli.input(json!({"status":"completed","summary":"浏览器启动成功","evidence":[{"command":"node test.js","exitCode":0}]}));
    let submit = [
        "task",
        "assist-submit",
        "--request-id",
        &id,
        "--input",
        &input,
    ];
    assert_eq!(main(&submit)["status"], "completed");
    assert_eq!(main(&submit)["replayed"], true);
    let row = wait(&cli, &run, "review");
    assert_eq!(row["generation"], before["generation"]);
    assert_eq!(row["sessions"][1]["sessionId"], SESSION);
    assert_eq!(row["sessions"][2]["sessionId"], BACKGROUND_THREAD);
    let log = fs::read_to_string(cli.0.path().join("invocations")).unwrap();
    assert_eq!(log.matches("queue --thread").count(), 1);
    assert_eq!(
        log.matches(&format!("resume {BACKGROUND_THREAD}")).count(),
        1
    );
    let prompt = fs::read_to_string(cli.0.path().join("prompt")).unwrap();
    assert!(prompt.contains("已完成编译") && prompt.contains("浏览器启动成功"));
}

#[test]
fn assistance_user_decision_and_resume_are_fenced() {
    use devflow_core::AssistanceAction::*;
    let (cli, run, id) = assistance_fixture(json!({"autoResume":false}));
    let mut db = cli.db();
    let actor = devflow_core::SessionIdentity::from(SESSION);
    db.session_claim(&id, SESSION, None).unwrap();
    db.decide_assistance(
        &id,
        Some(&actor),
        Escalate {
            note: "需要用户确认".into(),
        },
    )
    .unwrap();
    assert!(db.session_claim(&id, SESSION, None).is_err());
    assert!(db.decide_assistance(&id, Some(&actor), Claim).is_err());
    db.decide_assistance(
        &id,
        None,
        Approve {
            note: "批准当前阶段".into(),
        },
    )
    .unwrap();
    db.session_claim(&id, SESSION, None).unwrap();
    db.decide_assistance(&id, Some(&actor), Claim).unwrap();
    assert!(
        db.decide_assistance(
            &id,
            Some(&actor),
            Submit {
                report: json!({"status":"completed","summary":"无证据"})
            }
        )
        .is_err()
    );
    db.decide_assistance(&id, Some(&actor), Submit { report: report() })
        .unwrap();
    assert_eq!(db.run(&run).unwrap()["assistance"]["status"], "paused");
    assert!(db.decide_assistance(&id, Some(&actor), Resume).is_err());
    db.decide_assistance(&id, None, Resume).unwrap();
    wait(&cli, &run, "review");
}

#[test]
fn assistance_rejection_closes_the_ticket_and_preserves_the_checkpoint() {
    let (cli, run, id) = assistance_fixture(json!({"reviewer":"user"}));
    let mut db = cli.db();
    assert!(db.session_claim(&id, SESSION, None).is_err());
    db.decide_assistance(
        &id,
        None,
        devflow_core::AssistanceAction::Reject {
            note: "暂缓测试".into(),
        },
    )
    .unwrap();
    assert_eq!(wait(&cli, &run, "failed")["failureKind"], "environment");
    let item = db.assistance_detail(&id).unwrap();
    assert_eq!(item["status"], "rejected");
    assert_eq!(item["payload"]["permission"]["checkpoint"], "已完成编译");
    assert_eq!(
        db.run_context(&run).unwrap()["checkpoint"]["summary"],
        "已完成编译"
    );
}

#[test]
fn assistance_takeover_replaces_the_lease() {
    let (cli, run, id) = start_assistance(json!({"scope":"task"}), true);
    let before = cli.db().run(&run).unwrap();
    let main = |args: &[&str]| original_thread(&cli, SESSION, args);
    main(&["session", "claim", "--request-id", &id]);
    main(&[
        "permission",
        "approve",
        "--request-id",
        &id,
        "--note",
        "接管",
    ]);
    let lease = main(&["task", "takeover", "--request-id", &id]);
    assert_ne!(lease["attempt"], before["attempt"]);
    assert_eq!(
        lease["workspace"]["bindings"],
        before["workspace"]["bindings"]
    );
    assert_eq!(lease["workspace"]["attempt"], lease["attempt"]);
    assert!(lease["leaseUntil"].is_number());
    assert_eq!(
        lease["generation"],
        before["generation"].as_u64().unwrap() + 1
    );
    let input = cli.input(report());
    let command = [
        "task",
        "submit",
        "--request-id",
        "foreground-task",
        "--attempt",
        lease["attempt"].as_str().unwrap(),
        "--generation",
        "2",
        "--input",
        &input,
    ];
    cli.call(&command, Some("invalid_input"));
    main(&command);
    wait(&cli, &run, "review");
}

#[test]
fn assistance_network_is_limited_to_the_next_isolated_process() {
    let (cli, run, id) = assistance_scenario(json!({"allowNetwork":true}), true, "legacy-network");
    let mut db = cli.db();
    let before = db.run(&run).unwrap();
    assert_eq!(before["assistance"]["canNetwork"], true);
    db.session_claim(&id, SESSION, None).unwrap();
    original_thread(
        &cli,
        SESSION,
        &[
            "permission",
            "approve",
            "--request-id",
            &id,
            "--network",
            "--note",
            "同意单次联网",
        ],
    );
    let after = wait(&cli, &run, "review");
    assert_eq!(before["workspace"], after["workspace"]);
    assert_eq!(after["execution"]["taskNetworkAccess"], false);
    let dir = std::path::Path::new(
        after["workspace"]["bindings"][0]["directory"]
            .as_str()
            .unwrap(),
    );
    let args = fs::read_to_string(dir.join("invocations")).unwrap();
    let mut calls = args.lines();
    assert!(calls.next().unwrap().contains("network_access=false"));
    assert!(calls.next().unwrap().contains("network_access=true"));
    assert!(calls.next().is_none());
    assert!(!cli.0.path().join("client/checkpoint").exists());
}

#[test]
fn swarm_status_can_renew_only_the_bound_lead_while_watching() {
    let cli = Cli::new();
    fs::write(cli.0.path().join("Cargo.toml"), "[workspace]").unwrap();
    let receipt = original_thread(
        &cli,
        SESSION,
        &[
            "swarm",
            "it",
            "测试",
            "--root",
            cli.0.path().to_str().unwrap(),
            "--mode",
            "manual",
            "--request-id",
            "start",
        ],
    );
    let id = receipt["workflow"].as_str().unwrap();
    let status = original_thread(
        &cli,
        SESSION,
        &["swarm", "status", "--id", id, "--keep-online", "--native"],
    );
    let host = &status["workflows"][0]["coordination"][0];
    assert_eq!(host["native"], true);
    assert!(host["hostRemainingSeconds"].as_i64().unwrap() > 80);
    let denied = std::process::Command::new(env!("CARGO_BIN_EXE_devflow"))
        .env("CODEX_THREAD_ID", BACKGROUND_THREAD)
        .current_dir(cli.0.path())
        .args([
            "--db",
            "test.db",
            "--json",
            "swarm",
            "status",
            "--id",
            id,
            "--keep-online",
        ])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    let report = cli.run(&["swarm", "status", "--id", id]);
    assert_eq!(report["workflows"][0]["coordination"][0]["native"], true);
}

#[test]
fn assistance_scoped_network_requires_explicit_process_authority() {
    use devflow_core::AssistanceAction::Network;
    for (scope, scenario) in [("local", "local"), ("dependencies", "blocked")] {
        let (cli, run, id) =
            assistance_scenario(json!({"backgroundNetwork":[scope]}), true, scenario);
        let receipt = original_thread(&cli, SESSION, &["session", "claim", "--request-id", &id]);
        assert_eq!(receipt["nextAction"], "approve_network");
        assert_eq!(receipt["payload"]["mainCanNetwork"], true);
        let approve = [
            "permission",
            "approve",
            "--network",
            "--request-id",
            &id,
            "--note",
            "仅本轮完整联网",
        ];
        let result = original_thread(&cli, SESSION, &approve);
        assert_eq!(result["result"]["access"], "full_process");
        assert_eq!(result["result"]["networkScope"], scope);
        assert_eq!(original_thread(&cli, SESSION, &approve)["replayed"], true);
        let row = wait(&cli, &run, "review");
        assert_eq!(row["execution"]["taskNetworkAccess"], false);
        let root = std::path::Path::new(
            row["workspace"]["bindings"][0]["directory"]
                .as_str()
                .unwrap(),
        );
        let calls = fs::read_to_string(root.join("invocations")).unwrap();
        assert_eq!(calls.matches("network_access=true").count(), 1);
        assert_eq!(
            calls
                .matches(&format!("resume {BACKGROUND_THREAD}"))
                .count(),
            1
        );
        assert!(
            !row["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["sessionId"] == SESSION)
        );
    }
    let (cli, run, id) = assistance_scenario(
        json!({"foregroundNetwork":["local"],"allowNetwork":true,"backgroundNetwork":["dependencies"]}),
        true,
        "local",
    );
    let mut db = cli.db();
    let receipt = original_thread(&cli, SESSION, &["session", "claim", "--request-id", &id]);
    assert_eq!(receipt["nextAction"], "review_foreground");
    assert_eq!(receipt["payload"]["canConfirmNetwork"], true);
    let action = || Network {
        note: "本轮联网".into(),
    };
    assert!(
        db.decide_assistance(&id, Some(&SESSION.into()), action())
            .is_err()
    );
    db.decide_assistance(&id, None, action()).unwrap();
    wait(&cli, &run, "review");
}

#[test]
fn assistance_device_tests_have_a_scoped_foreground_grant() {
    use devflow_core::AssistanceAction::*;
    for enabled in [false, true] {
        let (cli, run, id) = assistance_scenario(
            json!({"allowDeviceTests":enabled, "backgroundNetwork":["local"]}),
            true,
            "device",
        );
        let mut db = cli.db();
        let actor = SESSION.into();
        let receipt = original_thread(&cli, SESSION, &["session", "claim", "--request-id", &id]);
        assert_eq!(receipt["payload"]["mainCanNetwork"], false);
        assert_eq!(receipt["payload"]["mainCanForeground"], enabled);
        let approved = db.decide_assistance(
            &id,
            Some(&actor),
            Approve {
                note: "核对设备测试".into(),
            },
        );
        if enabled {
            assert_eq!(receipt["nextAction"], "review_foreground");
            assert_eq!(approved.unwrap()["status"], "approved");
            db.decide_assistance(&id, Some(&actor), Claim).unwrap();
            db.decide_assistance(&id,Some(&actor),Submit{report:json!({
                "status":"completed","summary":"完成","evidence":["设备测量"],"networkScope":"local","networkUsed":true
            })}).unwrap();
            wait(&cli, &run, "review");
        } else {
            assert_eq!(receipt["nextAction"], "escalate_or_reject");
            assert!(approved.is_err());
            db.decide_assistance(
                &id,
                Some(&actor),
                Reject {
                    note: "未授权".into(),
                },
            )
            .unwrap();
            wait(&cli, &run, "failed");
        }
    }
}

#[test]
fn assistance_cache_retry_is_temporary_and_stays_offline() {
    let (cli, run, id) = assistance_scenario(json!({}), true, "dependencies");
    let receipt = original_thread(&cli, SESSION, &["session", "claim", "--request-id", &id]);
    assert_eq!(receipt["nextAction"], "retry_cache");
    original_thread(
        &cli,
        SESSION,
        &[
            "permission",
            "approve",
            "--request-id",
            &id,
            "--background",
            "--note",
            "仅重试缓存写入",
        ],
    );
    let row = wait(&cli, &run, "review");
    let root = std::path::Path::new(
        row["workspace"]["bindings"][0]["directory"]
            .as_str()
            .unwrap(),
    );
    let cache = fs::read_to_string(root.join("retry-cache")).unwrap();
    assert!(cache.contains("devflow-build-"));
    assert!(!std::path::Path::new(cache.trim()).exists());
    assert!(
        fs::read_to_string(root.join("prompt"))
            .unwrap()
            .contains("buildCacheDir")
    );
    let calls = fs::read_to_string(root.join("invocations")).unwrap();
    assert!(calls.contains(cache.trim()));
    assert_eq!(calls.matches("network_access=false").count(), 2);
}

#[test]
fn assistance_late_actions_fail_after_cancellation_or_rebinding() {
    use devflow_core::AssistanceAction::*;
    for cancel in [true, false] {
        let (cli, run, id) = assistance_fixture(json!({}));
        let mut db = cli.db();
        let row = db.run(&run).unwrap();
        let actor = devflow_core::SessionIdentity::from(SESSION);
        db.session_claim(&id, SESSION, None).unwrap();
        assert!(
            db.decide_assistance(
                &id,
                Some(&actor),
                Network {
                    note: "联网".into()
                }
            )
            .is_err()
        );
        db.decide_assistance(
            &id,
            Some(&actor),
            Approve {
                note: "测试".into(),
            },
        )
        .unwrap();
        db.decide_assistance(&id, Some(&actor), Claim).unwrap();
        if cancel {
            db.cancel_run("cancel", &run).unwrap();
        } else {
            db.edit(
                db.revision().unwrap(),
                "unbind",
                devflow_core::author::Edit::Agent {
                    workflow: row["workflow"].as_str().unwrap().into(),
                    session: None,
                    config: None,
                },
                false,
            )
            .unwrap();
        }
        assert_eq!(db.assistance_detail(&id).unwrap()["status"], "cancelled");
        assert!(
            db.decide_assistance(&id, Some(&actor), Submit { report: report() })
                .is_err()
        );
        if !cancel {
            wait(&cli, &run, "failed");
        }
        let log = fs::read_to_string(cli.0.path().join("invocations")).unwrap();
        assert!(!log.contains(&format!("resume {BACKGROUND_THREAD}")));
    }
}

#[test]
fn assistance_actual_cache_path_is_accepted_but_unrelated_secrets_are_rejected() {
    use devflow_core::AssistanceAction::*;
    let (cli, run, id) = assistance_scenario(json!({"scope":"action"}), true, "cache");
    let mut db = cli.db();
    let actor = SESSION.into();
    let item = db.session_claim(&id, SESSION, None).unwrap();
    assert!(item["delivery"]["warning"].is_null());
    let command = &item["payload"]["permission"]["command"];
    let path = command[1].as_str().unwrap();
    assert!(path.contains("/DependencyCache/"));
    db.decide_assistance(
        &id,
        Some(&actor),
        Approve {
            note: "浏览器".into(),
        },
    )
    .unwrap();
    db.decide_assistance(&id, Some(&actor), Claim).unwrap();
    let heartbeat = original_thread(
        &cli,
        SESSION,
        &["task", "assist-heartbeat", "--request-id", &id],
    );
    assert!(heartbeat["payload"]["lastHeartbeat"].is_number());
    let mut report = json!({"status":"completed","summary":"完成","executedCommand":["other"],"evidence":[path]});
    assert!(
        db.decide_assistance(
            &id,
            Some(&actor),
            Submit {
                report: report.clone()
            }
        )
        .is_err()
    );
    report["executedCommand"] = command.clone();
    report["evidence"] = json!([format!("{path}/{}", "a".repeat(64))]);
    assert!(
        db.decide_assistance(
            &id,
            Some(&actor),
            Submit {
                report: report.clone()
            }
        )
        .is_err()
    );
    report["evidence"] = json!([path]);
    db.decide_assistance(&id, Some(&actor), Submit { report })
        .unwrap();
    wait(&cli, &run, "review");
}

#[test]
fn assistance_permission_failure_and_rejected_fields_get_bounded_corrections() {
    let (cli, run, id) = assistance_scenario(json!({}), false, "patch");
    let mut db = cli.db();
    let events = db.run_events(&run, 0).unwrap();
    assert!(!json!(events).to_string().contains("--password=private"));
    assert_eq!(
        events
            .iter()
            .filter(|e| e["detail"]["summary"]
                .as_str()
                .is_some_and(|s| s.contains("补正申请")))
            .count(),
        2
    );
    assert!(
        fs::read_to_string(cli.0.path().join("prompt"))
            .unwrap()
            .contains("command 中的凭据")
    );
    db.decide_assistance(
        &id,
        None,
        devflow_core::AssistanceAction::Reject {
            note: "停止".into(),
        },
    )
    .unwrap();
    wait(&cli, &run, "failed");
}

#[test]
fn assistance_adds_a_dependency_review_and_recovers_only_the_child_after_restart() {
    use devflow_core::AssistanceAction::*;
    let (cli, run, id) = assistance_scenario(json!({"allowNetwork":true}), true, "dependencies");
    let mut db = cli.db();
    let actor = SESSION.into();
    let before = db.run(&run).unwrap();
    db.session_claim(&id, SESSION, None).unwrap();
    db.decide_assistance(
        &id,
        Some(&actor),
        Approve {
            note: "仅本地写入".into(),
        },
    )
    .unwrap();
    db.decide_assistance(&id, Some(&actor), Claim).unwrap();
    let failure = || Submit {
        report: json!({"status":"failed","summary":"离线缓存缺失",
        "networkUsed":false,"evidence":["fatal: transport 'https' not allowed"]}),
    };
    let next = db.decide_assistance(&id, Some(&actor), failure()).unwrap();
    let child = next["requestId"].as_str().unwrap();
    assert_ne!(child, id);
    assert_eq!(next["payload"]["previousRequestId"], id);
    assert_eq!(
        next["payload"]["permission"]["networkScope"],
        "dependencies"
    );
    assert_eq!(next["payload"]["canNetwork"], false);
    assert_eq!(next["payload"]["permission"]["checkpoint"], "已核对锁文件");
    assert_eq!(db.assistance_detail(&id).unwrap()["status"], "superseded");
    assert!(db.decide_assistance(&id, Some(&actor), Heartbeat).is_err());
    let replay = db.decide_assistance(&id, Some(&actor), failure()).unwrap();
    assert_eq!(replay["requestId"], child);
    assert_eq!(replay["replayed"], true);
    db.session_claim(child, SESSION, None).unwrap();
    assert!(
        db.decide_assistance(
            child,
            Some(&actor),
            Network {
                note: "整进程".into()
            }
        )
        .is_err()
    );
    assert!(
        db.decide_assistance(
            child,
            Some(&actor),
            Approve {
                note: "自行批准".into()
            }
        )
        .is_err()
    );
    db.decide_assistance(
        child,
        Some(&actor),
        Escalate {
            note: "需要下载锁定依赖".into(),
        },
    )
    .unwrap();
    // A queued prompt from an older worker may still call the legacy CLI.
    // It must return immediately and leave the decision with the desktop.
    let legacy = original_thread(
        &cli,
        SESSION,
        &[
            "permission",
            "confirm",
            "--request-id",
            child,
            "--decision",
            "foreground",
        ],
    );
    assert_eq!(legacy["status"], "user");
    assert_eq!(legacy["nextAction"], "wait_user");
    assert_eq!(legacy["confirmed"], false);
    assert!(db.session_get(child, BACKGROUND_THREAD).is_err());
    let approval = || Approve {
        note: "仅本次下载依赖".into(),
    };
    assert!(
        db.decide_assistance(child, Some(&actor), approval())
            .is_err()
    );
    let confirmed = db.decide_assistance(child, None, approval()).unwrap();
    assert_eq!(confirmed["payload"]["decision"]["source"], "user");
    assert_eq!(confirmed["status"], "created");
    db.session_claim(child, SESSION, None).unwrap();
    db.decide_assistance(child, Some(&actor), Claim).unwrap();
    restart_assistance_worker(&cli, &run);
    assert_eq!(db.run(&run).unwrap()["assistance"]["requestId"], child);
    db.decide_assistance(child,Some(&actor),Submit{report:json!({"status":"completed",
        "networkUsed":true,"networkScope":"dependencies","summary":"已下载","evidence":["锁文件一致"]})}).unwrap();
    let after = wait(&cli, &run, "review");
    assert_eq!(before["workspace"], after["workspace"]);
    assert_eq!(before["generation"], after["generation"]);
    let events = db.run_events(&run, 0).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "assistance_resumed")
            .count(),
        1
    );
    assert_eq!(events.iter().filter(|e| e["kind"] == "process").count(), 2);
}

#[test]
fn assistance_recovers_structured_failures_and_limits_explicit_extensions() {
    use devflow_core::AssistanceAction::*;
    let (cli, run, id) = assistance_scenario(
        json!({"foregroundNetwork":["dependencies","local"],"allowNetwork":true}),
        true,
        "blocked",
    );
    let mut db = cli.db();
    let actor = SESSION.into();
    let main = |args: &[&str]| original_thread(&cli, SESSION, args);
    let grant = |id: &str| {
        main(&["session", "claim", "--request-id", id]);
        main(&[
            "permission",
            "approve",
            "--request-id",
            id,
            "--note",
            "已检查范围",
        ]);
        main(&["task", "assist-claim", "--request-id", id]);
    };
    let request = |scope: &str| {
        json!({"operation":"preview","reason":"需要新能力","checkpoint":"已完成依赖安装",
        "command":["tool","preview"],"networkScope":scope})
    };
    let extend = |id: &str, scope: &str| {
        let input = cli.input(request(scope));
        main(&[
            "permission",
            "extend",
            "--request-id",
            id,
            "--input",
            &input,
        ])
    };
    let ticket = db.assistance_detail(&id).unwrap();
    assert_eq!(
        ticket["payload"]["permission"]["networkScope"],
        "dependencies"
    );
    assert_eq!(ticket["payload"]["canNetwork"], false);
    grant(&id);
    let next = extend(&id, "local");
    let child = next["requestId"].as_str().unwrap();
    assert_eq!(extend(&id, "local")["requestId"], child);
    assert_eq!(next["payload"]["canNetwork"], false);
    grant(child);
    let upload = extend(child, "upload");
    let final_id = upload["requestId"].as_str().unwrap();
    assert_eq!(upload["payload"]["followupDepth"], 2);
    assert_eq!(upload["payload"]["canRemember"], false);
    assert_eq!(upload["payload"]["canNetwork"], false);
    db.session_claim(final_id, SESSION, None).unwrap();
    assert!(
        db.decide_assistance(
            final_id,
            Some(&actor),
            Approve {
                note: "越权".into()
            }
        )
        .is_err()
    );
    assert!(
        db.decide_assistance(
            final_id,
            None,
            ApproveWorkflow {
                note: "记住".into()
            }
        )
        .is_err()
    );
    db.decide_assistance(
        final_id,
        None,
        Approve {
            note: "单次".into(),
        },
    )
    .unwrap();
    db.session_claim(final_id, SESSION, None).unwrap();
    db.decide_assistance(final_id, Some(&actor), Claim).unwrap();
    assert!(
        db.decide_assistance(
            final_id,
            Some(&actor),
            Extend {
                permission: serde_json::from_value(request("external")).unwrap()
            }
        )
        .is_err()
    );
    db.decide_assistance(
        final_id,
        Some(&actor),
        Submit {
            report: json!({"status":"failed",
        "summary":"普通测试失败","evidence":["断言不匹配"]}),
        },
    )
    .unwrap();
    wait(&cli, &run, "failed");
}

fn restart_assistance_worker(cli: &Cli, run: &str) {
    let events = cli.db().run_events(run, 0).unwrap();
    let worker = events.iter().find(|e| e["kind"] == "process").unwrap()["detail"]["workerPid"]
        .as_u64()
        .unwrap();
    assert!(worker > 1);
    assert!(
        std::process::Command::new("/bin/kill")
            .args(["-TERM", &worker.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let start = Instant::now();
    loop {
        let recovered = cli.run(&["agent", "recover"]);
        if recovered.to_string().contains("resumedAssistance") {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(6), "{recovered}");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn assistance_recovery_rejects_a_changed_dependency_cache_once() {
    let (cli, run, id) = start_assistance(json!({}), true);
    let db = cli.db();
    let prior = db.run(&run).unwrap();
    let root = prior["workspace"]["bindings"][0]["directory"]
        .as_str()
        .unwrap();
    fs::write(
        std::path::Path::new(root).join("test.lock"),
        "new dependencies",
    )
    .unwrap();
    restart_assistance_worker(&cli, &run);
    let result = wait(&cli, &run, "failed");
    assert!(
        result["result"]["summary"]
            .as_str()
            .unwrap()
            .contains("依赖缓存")
    );
    assert_eq!(db.assistance_detail(&id).unwrap()["status"], "failed");
    assert!(
        !cli.run(&["agent", "recover"])
            .to_string()
            .contains("resumedAssistance")
    );
    assert_eq!(
        db.run_events(&run, 0)
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "process")
            .count(),
        1
    );
}

#[test]
fn assistance_crash_recovers_a_single_wait_and_preserves_evidence() {
    use devflow_core::AssistanceAction::*;
    let (cli, run, id) = start_assistance(json!({}), true);
    let mut db = cli.db();
    let before = db.run(&run).unwrap();
    let actor = SESSION.into();
    db.session_claim(&id, SESSION, None).unwrap();
    db.decide_assistance(
        &id,
        Some(&actor),
        Approve {
            note: "同意".into(),
        },
    )
    .unwrap();
    db.decide_assistance(&id, Some(&actor), Claim).unwrap();
    restart_assistance_worker(&cli, &run);
    cli.run(&["agent", "recover"]);
    assert_eq!(db.assistance_detail(&id).unwrap()["status"], "assisting");
    db.decide_assistance(
        &id,
        Some(&actor),
        Submit {
            report: json!({"status":"completed","summary":"浏览器已验证","evidence":["检查通过"]}),
        },
    )
    .unwrap();
    let after = wait(&cli, &run, "review");
    assert_eq!(before["workspace"], after["workspace"]);
    let events = db.run_events(&run, 0).unwrap();
    assert_eq!(events.iter().filter(|e| e["kind"] == "process").count(), 2);
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "assistance_resumed")
            .count(),
        1
    );
}

#[test]
fn explicit_skill_update_preserves_existing_files() {
    let cli = Cli::new();
    let root = cli.0.path();
    let local = root.join("skills/devflow");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("SKILL.md"), "local customizations").unwrap();
    let res = std::process::Command::new(env!("CARGO_BIN_EXE_devflow"))
        .current_dir(root)
        .env("CODEX_HOME", root)
        .args([
            "--db",
            "test.db",
            "--json",
            "session",
            "setup",
            "--provider",
            "codex",
            "--update-skill",
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let result: Value = serde_json::from_slice(&res.stdout).unwrap();
    assert_eq!(result["skillCurrent"], true);
    assert_eq!(
        fs::read_to_string(
            std::path::Path::new(result["backup"].as_str().unwrap()).join("SKILL.md")
        )
        .unwrap(),
        "local customizations"
    );
}

#[test]
fn manual_redelivery_reuses_the_request_and_stops_at_receipt() {
    let (cli, run, id) = assistance_fixture(json!({}));
    let mut db = cli.db();
    assert_eq!(
        cli.run(&["session", "redeliver", "--request-id", &id])["requestId"],
        id
    );
    db.session_claim(&id, SESSION, None).unwrap();
    assert!(db.request_redelivery(&id).is_err());
    assert!(db.run(&run).unwrap()["assistance"]["warning"].is_null());
    db.decide_assistance(
        &id,
        None,
        devflow_core::AssistanceAction::Reject {
            note: "结束".into(),
        },
    )
    .unwrap();
    wait(&cli, &run, "failed");
}

#[test]
fn cli_failure_notices_follow_the_bound_host_and_allow_explicit_foreground_retry() {
    for (provider, transport) in [
        ("claude", "claude_socket"),
        ("antigravity", "antigravity_sidecar"),
    ] {
        let (cli, workflow) = setup("codex", "exit 7", 10);
        let mut db = cli.db();
        let main = devflow_core::AgentSession {
            provider: provider.into(),
            session_id: SESSION.into(),
            source: "desktop".into(),
            cwd: cli.0.path().to_string_lossy().into_owned(),
            log_path: None,
            summary: None,
        };
        db.edit(
            3,
            "bind-notices",
            devflow_core::author::Edit::Agent {
                workflow: workflow.clone(),
                config: None,
                session: Some(main.clone()),
            },
            false,
        )
        .unwrap();
        db.register_session(&main, "only-this-profile", "").unwrap();
        let jobs = cli.run(&[
            "workflow",
            "run",
            "--id",
            &workflow,
            "--platform",
            "android",
            "--draft",
            "--revision",
            "4",
            "--request-id",
            "begin",
            "--provider",
            "codex",
            "--mode",
            "cli",
        ]);
        let run = jobs["runs"][0]["run"].as_str().unwrap();
        let failed = wait(&cli, run, "failed");
        let id = failed["failureNotice"]["requestId"].as_str().unwrap();
        let item = db.session_status(id).unwrap();
        assert_eq!(item["provider"], provider);
        assert_eq!(item["transport"], transport);
        assert_eq!(item["hostScope"], "only-this-profile");
        assert!(db.session_claim(id, SESSION, None).is_err());
        let identity = devflow_core::SessionIdentity {
            provider: provider.into(),
            id: SESSION.into(),
            scope: "only-this-profile".into(),
        };
        assert_eq!(
            db.session_claim(id, identity, None).unwrap()["status"],
            "received"
        );
        assert!(
            db.retry_assigned("wrong", run, None, "", false, Some("other"))
                .is_err()
        );
        let next = db
            .retry_assigned("retry-main", run, None, "", false, Some(SESSION))
            .unwrap();
        let row = db.run(next["run"].as_str().unwrap()).unwrap();
        assert_eq!(row["execution"]["request"]["sessionId"], SESSION);
        assert_eq!(row["execution"]["request"]["mode"], "session");
        assert_eq!(row["execution"]["request"]["provider"], provider);
    }
}
