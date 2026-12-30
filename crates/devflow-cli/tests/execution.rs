mod common;

use common::Cli;
use serde_json::{Value, json};
use std::fs;

fn setup() -> (Cli, String) {
    let cli = Cli::new();
    let spec = cli.input(
        json!({"name":"界面","mode":"semi","roles":["开发","仅参考","开发"],
        "nodes":[{"key":"view","name":"页面","solution":"展示内容"},
                 {"key":"test","name":"测试","solution":"校验","dependsOn":["view"]}]}),
    );
    let flow = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &spec,
        "--revision",
        "0",
        "--request-id",
        "new",
    ]);
    let id = flow["workflow"].as_str().unwrap().to_owned();
    cli.run(&["workflow", "publish", "--id", &id, "--revision", "1"]);
    (cli, id)
}

fn begin(cli: &Cli, id: &str) -> String {
    let args = [
        "workflow",
        "run",
        "--id",
        id,
        "--platform",
        "android",
        "--revision",
        "1",
        "--request-id",
        "run",
    ];
    let result = cli.run(&args);
    assert_eq!(cli.run(&args), result);
    result["runs"][0]["run"].as_str().unwrap().to_owned()
}

#[test]
fn background_listener_claims_new_work_and_continues_after_review() {
    let (cli, id) = setup();
    let start = [
        "agent",
        "start",
        "--agent",
        "Codex",
        "--name",
        "mobile",
        "--workflow",
        &id,
        "--platform",
        "android",
    ];
    let stop = ["agent", "stop", "--name", "mobile"];
    let next = [
        "agent",
        "next",
        "--name",
        "mobile",
        "--session",
        "one",
        "--session-id",
        "bb849fef-f552-49b2-bd5c-f82bd02610a7",
        "--session-source",
        "desktop",
        "--timeout",
        "6",
    ];
    let status = ["agent", "status", "--name", "mobile"];
    let registered = cli.run(&start);
    let result = std::panic::catch_unwind(|| {
        assert_eq!(registered["status"], "listening");
        assert_eq!(cli.run(&start)["pid"], registered["pid"]);
        assert_eq!(
            cli.run(&[&next[..next.len() - 1], &["0"]].concat())["timedOut"],
            true
        );
        let run = begin(&cli, &id);
        let delivery = cli.run(&next);
        assert_eq!(delivery["run"], run);
        assert_eq!(delivery["agent"], "Codex@mobile");
        assert_eq!(cli.run(&next), delivery);
        let context = cli.run(&["run", "context", "--run", &run]);
        assert_eq!(context["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(context["sessions"][0]["source"], "desktop");
        assert_eq!(
            context["sessions"][0]["sessionId"],
            "bb849fef-f552-49b2-bd5c-f82bd02610a7"
        );
        assert_eq!(cli.run(&status)["status"], "working");
        cli.call(
            &[
                "agent",
                "next",
                "--name",
                "mobile",
                "--session",
                "two",
                "--timeout",
                "0",
            ],
            Some("busy"),
        );
        let report = cli.input(json!({"status":"completed","summary":"已完成"}));
        let attempt = delivery["attempt"].as_str().unwrap();
        cli.run(&[
            "task",
            "submit",
            "--attempt",
            attempt,
            "--generation",
            "1",
            "--request-id",
            "submit",
            "--input",
            &report,
        ]);
        assert_eq!(cli.run(&status)["status"], "listening");
        let child = review(&cli, &run, "--accept")["next"]["run"].clone();
        assert!(child.is_string());
        let child_context = cli.run(&["run", "context", "--run", child.as_str().unwrap()]);
        assert_eq!(child_context["upstream"][0]["run"], run);
        assert_eq!(child_context["upstream"][0]["summary"], "已完成");
        assert_eq!(child_context["sessions"], json!([]));
        let received = cli.run(&next);
        assert_eq!(received["run"], child);
        assert_ne!(received["attempt"], attempt);
        assert_eq!(cli.run(&stop)["status"], "stopped");
        assert_eq!(
            cli.db().run(child.as_str().unwrap()).unwrap()["status"],
            "claimed"
        );
        assert_eq!(cli.run(&start)["status"], "working");
        assert_eq!(cli.run(&next), received);
    });
    cli.run(&stop);
    if let Err(error) = result {
        std::panic::resume_unwind(error)
    }
}

#[test]
fn native_sessions_follow_their_attempt_and_can_be_reopened_individually() {
    let (cli, id) = setup();
    let run = begin(&cli, &id);
    let open = ["run", "open", "--run", &run, "--dry-run"];
    cli.call(&open, Some("not_found"));
    for (target, prefix) in [
        ("codex", "codex://threads/new?prompt="),
        ("antigravity", "antigravity://open?prompt="),
    ] {
        let draft = cli.run(&[&open[..], &["--target", target]].concat());
        let url = draft["url"].as_str().unwrap();
        assert!(url.starts_with(prefix) && url.contains("%24devflow"));
    }
    cli.call(
        &[
            "task",
            "claim",
            "--run",
            &run,
            "--agent",
            "Codex",
            "--session-id",
            "../bad",
            "--request-id",
            "bad",
        ],
        Some("invalid_input"),
    );
    assert_eq!(cli.db().run(&run).unwrap()["status"], "queued");
    let thread = "1bf179f4-bcdf-4f2b-928a-39be8d6a1118";
    let log = cli.0.path().join("codex.jsonl");
    fs::write(
        &log,
        format!(
            "{}\n{}\n",
            json!({"type":"thread.started","thread_id":thread}),
            json!({"text":"private transcript"})
        ),
    )
    .unwrap();
    let args = [
        "task",
        "claim",
        "--run",
        &run,
        "--agent",
        "Codex",
        "--request-id",
        "owner",
        "--log-path",
        log.to_str().unwrap(),
    ];
    let first = cli.run(&args);
    assert_eq!(cli.run(&args), first);
    assert_eq!(cli.run(&open)["url"], format!("codex://threads/{thread}"));
    let lease = [
        "--attempt",
        first["attempt"].as_str().unwrap(),
        "--generation",
        "1",
    ];
    let handoff = cli.input(json!({"summary":"已完成布局","next":"校验交互"}));
    cli.run(
        &[
            &["task", "handoff"][..],
            &lease,
            &["--input", &handoff, "--request-id", "handoff"],
        ]
        .concat(),
    );
    let second = claim(&cli, &run, "other");
    let agy =
        cli.input(json!({"conversation_id":"conversation-2","response":"private transcript"}));
    let bind = [
        "task",
        "session",
        "--provider",
        "antigravity",
        "--log-path",
        &agy,
        "--summary",
        "已接手",
        "--request-id",
        "bind",
    ];
    cli.call(&[&bind[..], &lease].concat(), Some("lost_lease"));
    let lease = [
        "--attempt",
        second["attempt"].as_str().unwrap(),
        "--generation",
        "2",
    ];
    let request = [&bind[..], &lease].concat();
    assert_eq!(cli.run(&request), cli.run(&request));
    let context = cli.run(&["run", "context", "--run", &run]);
    assert!(!context.to_string().contains("private transcript"));
    assert!(context.get("attempt").is_none());
    assert_eq!(context["handoff"]["next"], "校验交互");
    let sessions = context["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0]["generation"], 1);
    assert_eq!(sessions[1]["generation"], 2);
    assert_eq!(
        sessions[1]["resumeCommand"],
        "agy --conversation conversation-2"
    );
    cli.call(&open, Some("invalid_input"));
    let resume = cli.run(
        &[
            &open[..],
            &["--sequence", &sessions[0]["sequence"].to_string()],
        ]
        .concat(),
    );
    assert_eq!(resume["url"], format!("codex://threads/{thread}"));
    let report = cli.run(&["run", "report", "--run", &run]);
    assert!(
        report["markdown"]
            .as_str()
            .unwrap()
            .contains("conversation-2")
    );
}

fn claim(cli: &Cli, run: &str, request: &str) -> Value {
    cli.run(&[
        "task",
        "claim",
        "--run",
        run,
        "--agent",
        "Agent",
        "--request-id",
        request,
    ])
}

fn submit(cli: &Cli, run: &str, files: Value) {
    let owner = claim(cli, run, "claim");
    let report = cli.input(
        json!({"status":"completed","summary":"已完成","files":files,"evidence":["测试通过"]}),
    );
    cli.run(&[
        "task",
        "submit",
        "--attempt",
        owner["attempt"].as_str().unwrap(),
        "--generation",
        "1",
        "--request-id",
        "submit",
        "--input",
        &report,
    ]);
}

fn review(cli: &Cli, run: &str, choice: &str) -> Value {
    cli.run(&[
        "task",
        "review",
        "--run",
        run,
        choice,
        "--revision",
        "2",
        "--note",
        "校验说明",
        "--request-id",
        "decision",
    ])
}

#[test]
fn readiness_diagnostics_and_atomic_multi_platform_start() {
    let (cli, id) = setup();
    let ready = cli.run(&["node", "ready", "--workflow", &id]);
    assert_eq!(ready["ready"].as_array().unwrap().len(), 2);
    let target = &ready["ready"][0];
    assert_eq!(target["name"], "页面");
    let doctor = cli.run(&["workflow", "doctor", "--id", &id]);
    assert_eq!(doctor["validation"]["complete"], true);
    assert_eq!(doctor["warnings"].as_array().unwrap().len(), 2);
    let batch = |platforms: &str| {
        let mut args = vec![
            "run",
            "start",
            "--workflow",
            &id,
            "--node",
            target["node"].as_str().unwrap(),
            "--plan",
            target["plan"].as_str().unwrap(),
            "--revision",
            "1",
            "--request-id",
            "create",
            "--platform",
        ];
        args.push(platforms);
        cli.call(
            &args,
            if platforms.contains("ios") {
                Some("invalid_input")
            } else {
                None
            },
        )
    };
    batch("android,ios");
    assert_eq!(cli.run(&["run", "list"]), json!([]));
    let runs = batch("android,ohos");
    assert_eq!(runs.as_array().unwrap().len(), 2);
    assert_eq!(runs, batch("android,ohos"));
    let status = cli.run(&["workflow", "status", "--id", &id]);
    assert_eq!(status["ready"], json!([]));
    assert_eq!(status["platforms"]["ohos"]["queued"], 1);
    assert_eq!(status["platforms"]["android"]["blocked"], 1);
    assert!(status["platforms"]["ios"].is_null());
}

#[test]
fn progress_and_block_release_the_lease_and_watch_returns_only_new_events() {
    let (cli, id) = setup();
    let run = begin(&cli, &id);
    let owner = claim(&cli, &run, "claim");
    let attempt = owner["attempt"].as_str().unwrap();
    let lease = ["--attempt", attempt, "--generation", "1"];
    let cursor = cli.db().run(&run).unwrap()["sequence"].to_string();
    let progress = [
        "task",
        "progress",
        "--note",
        "等待接口",
        "--percent",
        "65",
        "--request-id",
        "progress",
    ];
    cli.run(&[&progress[..], &lease].concat());
    let watch = ["run", "watch", "--run", &run, "--timeout", "0"];
    let events = cli.run(&[&watch[..], &["--after", &cursor]].concat());
    assert_eq!(events["events"].as_array().unwrap().len(), 1);
    assert_eq!(events["progress"]["percent"], 65);
    assert_eq!(cli.run(&watch)["timedOut"], true);
    let block = [
        "task",
        "block",
        "--reason",
        "依赖服务异常",
        "--request-id",
        "block",
    ];
    cli.run(&[&block[..], &lease].concat());
    let status = cli.run(&["run", "list", "--status", "blocked"]);
    assert_eq!(status[0]["blockReason"], "依赖服务异常");
    assert_eq!(cli.run(&["run", "list", "--status", "queued"]), json!([]));
    cli.call(
        &[
            "task",
            "claim",
            "--run",
            &run,
            "--agent",
            "B",
            "--request-id",
            "next",
        ],
        Some("invalid_input"),
    );
    cli.run(&[
        "task",
        "unblock",
        "--run",
        &run,
        "--note",
        "已恢复",
        "--request-id",
        "unblock",
    ]);
    assert_eq!(claim(&cli, &run, "next")["generation"], 2);
    cli.call(
        &[&["task", "heartbeat", "--request-id", "old"][..], &lease].concat(),
        Some("lost_lease"),
    );
}

#[test]
fn pause_defers_downstream_and_resume_only_schedules_once() {
    let (cli, id) = setup();
    let run = begin(&cli, &id);
    submit(&cli, &run, json!([]));
    cli.run(&["workflow", "pause", "--id", &id, "--request-id", "pause"]);
    cli.call(
        &[
            "workflow",
            "run",
            "--id",
            &id,
            "--revision",
            "1",
            "--platform",
            "ohos",
            "--request-id",
            "paused-start",
        ],
        Some("invalid_input"),
    );
    let receipt = review(&cli, &run, "--accept");
    assert!(receipt["pausedReason"].is_string());
    assert!(receipt["next"].is_null());
    assert_eq!(
        cli.run(&["workflow", "status", "--id", &id])["paused"],
        true
    );
    let resume = ["workflow", "resume", "--id", &id, "--request-id", "resume"];
    let result = cli.run(&resume);
    assert_eq!(result["resumed"][0]["next"]["platform"], "android");
    assert_eq!(result, cli.run(&resume));
    let child = result["resumed"][0]["next"]["run"].as_str().unwrap();
    assert_eq!(cli.run(&["run", "list"]).as_array().unwrap().len(), 1);
    cli.run(&["workflow", "pause", "--id", &id, "--request-id", "pause2"]);
    cli.call(
        &[
            "task",
            "claim",
            "--run",
            child,
            "--agent",
            "B",
            "--request-id",
            "locked",
        ],
        Some("invalid_input"),
    );
}

#[test]
fn retry_preserves_the_original_result_and_links_the_new_run() {
    let (cli, id) = setup();
    let run = begin(&cli, &id);
    submit(&cli, &run, json!([]));
    review(&cli, &run, "--reject");
    let args = [
        "run",
        "retry",
        "--run",
        &run,
        "--request-id",
        "retry",
        "--instruction",
        "复验",
    ];
    let retry = cli.run(&args);
    assert_eq!(retry, cli.run(&args));
    let row = cli.db().run(retry["run"].as_str().unwrap()).unwrap();
    assert_eq!(row["input"]["instruction"], "校验说明\n复验");
    assert_eq!(row["retryOf"], run);
    assert_eq!(row["input"]["scope"], "workflow");
    assert_eq!(cli.db().run(&run).unwrap()["status"], "rejected");
    cli.call(
        &["run", "retry", "--run", &run, "--request-id", "again"],
        Some("invalid_input"),
    );
}

#[test]
fn linked_evidence_is_isolated_from_future_work_and_report_export() {
    let (cli, id) = setup();
    let run = begin(&cli, &id);
    let folder = cli.0.path().join("source");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("Main.kt"), "a\nb\n").unwrap();
    fs::write(folder.join("Next.kt"), "a\n").unwrap();
    fs::write(cli.0.path().join("Other.kt"), "outside").unwrap();
    submit(
        &cli,
        &run,
        json!([{"path":"Main.kt","lines":"2","oldLines":"1-2"},
        {"path":"Next.kt","lines":"1-2"},{"path":"../Other.kt","lines":"1"}]),
    );
    let accepted = review(&cli, &run, "--accept");
    let child = accepted["next"]["run"].as_str().unwrap();
    let args = [
        "task",
        "link-code",
        "--run",
        &run,
        "--revision",
        "3",
        "--request-id",
        "link",
        "--root",
        folder.to_str().unwrap(),
    ];
    cli.call(&args, Some("invalid_input"));
    assert_eq!(cli.db().revision().unwrap(), 3);
    assert_eq!(
        fs::read_dir(cli.0.path().join("CodeLinks"))
            .unwrap()
            .count(),
        0
    );
    fs::write(folder.join("Next.kt"), "a\nb\n").unwrap();
    let preview = cli.run(&[&args[..], &["--dry-run"]].concat());
    assert_eq!(preview["skipped"][0]["path"], "../Other.kt");
    assert_eq!(cli.db().revision().unwrap(), 3);
    let links = cli.run(&args);
    assert_eq!(links, cli.run(&args));
    assert_eq!(links["linked"].as_array().unwrap().len(), 2);
    let link = &links["linked"][0];
    assert_eq!(link["marks"], "2");
    fs::write(folder.join("Main.kt"), "updated").unwrap();
    assert_eq!(
        fs::read_to_string(link["current"].as_str().unwrap()).unwrap(),
        "updated"
    );
    assert_eq!(
        fs::read_to_string(link["snapshot"].as_str().unwrap()).unwrap(),
        "a\nb\n"
    );
    assert_eq!(cli.db().run(child).unwrap()["status"], "queued");
    assert_eq!(cli.db().run(&run).unwrap()["codeLinks"], links["linked"]);
    let report = cli.0.path().join("review.md");
    let export = [
        "run",
        "report",
        "--run",
        &run,
        "--output",
        report.to_str().unwrap(),
    ];
    cli.run(&export);
    let markdown = fs::read_to_string(&report).unwrap();
    assert!(markdown.contains("Main.kt") && markdown.contains("校验说明"));
    cli.call(&export, Some("io_error"));
}

#[test]
fn custom_targets_keep_their_graph_order_through_review_and_linking() {
    let cli = Cli::new();
    let platforms = json!(["ios", "web", "android", "api", "worker-2"]);
    let spec = cli.input(json!({
        "name":"跨工程联调", "mode":"semi", "platforms":platforms,
        "roles":["开发","开发","仅参考","开发","开发"],
        "nodes":[{"key":"first","name":"接口","solution":"首版",
            "plans":[{"title":"重写","description":"新实现","targets":["worker-2"]}]},
            {"key":"second","name":"验证","solution":"联调","dependsOn":["first"]}]
    }));
    let result = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &spec,
        "--revision",
        "0",
        "--request-id",
        "new",
    ]);
    let id = result["workflow"].as_str().unwrap();
    let graph = cli.db().read().unwrap().project.flows.remove(0).draft;
    assert_eq!(graph.nodes[0].plans[1].targets, vec![4]);
    cli.run(&["workflow", "publish", "--id", id, "--revision", "1"]);
    cli.call(
        &["workflow", "status", "--id", id, "--platform", "unknown"],
        Some("invalid_input"),
    );
    let start = cli.run(&[
        "workflow",
        "run",
        "--id",
        id,
        "--revision",
        "1",
        "--request-id",
        "run",
    ]);
    let runs = start["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 4);
    let run = runs[3]["run"].as_str().unwrap();
    let row = cli.db().run(run).unwrap();
    assert_eq!(row["platform"], "worker-2");
    let context = &row["input"]["context"];
    assert_eq!(context["platforms"], platforms);
    assert_eq!(
        context["node"]["references"]["android"]["id"],
        graph.nodes[0].plans[0].id
    );
    let folder = cli.0.path().join("source");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("worker.py"), "print(1)\n").unwrap();
    fs::write(folder.join("Makefile"), "all:\n\techo ok\n").unwrap();
    fs::write(folder.join("rules.flowdsl"), "line\n").unwrap();
    fs::write(folder.join("fake.txt"), b"head\0data").unwrap();
    submit(
        &cli,
        run,
        json!([{"path":"worker.py","lines":"1"},
        {"path":"Makefile","lines":"2"},{"path":"rules.flowdsl","lines":"1"},{"path":"fake.txt"}]),
    );
    let receipt = review(&cli, run, "--accept");
    assert_eq!(receipt["next"]["platform"], "worker-2");
    let batch = cli.run(&[
        "task",
        "link-code",
        "--run",
        run,
        "--revision",
        "3",
        "--request-id",
        "link",
        "--root",
        folder.to_str().unwrap(),
    ]);
    assert_eq!(batch["linked"].as_array().unwrap().len(), 3);
    assert_eq!(batch["linked"][1]["marks"], "2");
    assert_eq!(batch["skipped"][0]["path"], "fake.txt");
    let graph = cli.db().read().unwrap().project.flows.remove(0).draft;
    assert_eq!(
        graph.nodes[0].states,
        ["ready", "ready", "ready", "ready", "done"]
    );
    assert_eq!(graph.nodes[0].plans[0].extra["codeLinks"][0]["platform"], 4);
    let status = cli.run(&["workflow", "status", "--id", id]);
    assert_eq!(status["platformIds"], platforms);
    for target in ["ios", "web", "api", "worker-2"] {
        assert_eq!(status["platforms"][target]["queued"], 1);
    }
}
