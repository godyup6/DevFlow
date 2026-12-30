mod common;

use common::Cli;
use serde_json::{Value, json};

fn setup() -> (Cli, String, Vec<String>) {
    let cli = Cli::new();
    let input=cli.input(json!({"name":"协作任务","enhancement":"swarm","platforms":["web"],"roles":["开发"],
        "nodes":[{"key":"a","name":"布局","solution":"面板"},{"key":"b","name":"逻辑","solution":"数据"},
        {"key":"c","name":"验证","solution":"检查","checks":["回归"],
         "acceptance":{"mode":"agent","reviewer":"QA","maxRepairs":1}}]}));
    let root = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &input,
        "--no-bind",
        "--request-id",
        "create",
        "--revision",
        "0",
    ]);
    let workflow = root["workflow"].as_str().unwrap();
    let batch = cli.run(&[
        "workflow",
        "run",
        "--id",
        workflow,
        "--draft",
        "--revision",
        "1",
        "--request-id",
        "begin",
    ]);
    let runs = batch["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["run"].as_str().unwrap().to_owned())
        .collect();
    (cli, workflow.into(), runs)
}

fn inbox(cli: &Cli, flow: &str, agent: &str) -> Value {
    cli.run(&["agent", "inbox", "--workflow", flow, "--agent", agent])["messages"].take()
}

fn act<'a>(action: &'a str, lease: &'a Value, id: &'a str) -> [&'a str; 8] {
    [
        "task",
        action,
        "--attempt",
        lease["attempt"].as_str().unwrap(),
        "--generation",
        "1",
        "--request-id",
        id,
    ]
}

#[test]
fn independent_verification_and_repair_keep_their_own_actors() {
    let (cli, flow, runs) = setup();
    let run = &runs[2];
    cli.run(&[
        "agent",
        "delegate",
        "--run",
        run,
        "--source",
        "native",
        "--via-parent",
        "--to",
        "builder",
        "--request-id",
        "assign",
    ]);
    let claim = |id: &str| {
        cli.run(&[
            "task",
            "claim",
            "--run",
            run,
            "--agent",
            "main",
            "--on-behalf-of",
            "builder",
            "--request-id",
            id,
        ])
    };
    let submit = |lease: &Value, id: &str, report: Value| {
        cli.run(&[
            "task",
            "submit",
            "--attempt",
            lease["attempt"].as_str().unwrap(),
            "--generation",
            &lease["generation"].to_string(),
            "--request-id",
            id,
            "--input",
            &cli.input(report),
        ])
    };
    let developed = json!({"status":"completed","summary":"已实现","evidence":["测试通过"]});
    assert_eq!(
        submit(&claim("start"), "done", developed.clone())["phase"],
        "verify"
    );
    assert!(cli.db().claim("wrong", run, "builder").is_err());
    let qa = cli.db().claim("qa", run, "QA").unwrap();
    assert_eq!(cli.db().run_context(run).unwrap()["inbox"], json!([]));
    let invalid = cli.input(json!({"reportVersion":1,"status":"completed",
        "summary":"仅提交开发证据","evidence":["测试通过"]}));
    let error = cli.call(
        &[
            "task",
            "submit",
            "--attempt",
            qa["attempt"].as_str().unwrap(),
            "--generation",
            &qa["generation"].to_string(),
            "--request-id",
            "incomplete",
            "--input",
            &invalid,
        ],
        Some("invalid_input"),
    );
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("checks") && message.contains("回归"),
        "{message}"
    );
    let failed = json!({"status":"completed","summary":"需要修改",
        "checks":[{"name":"回归","status":"failed","summary":"缺少字段"}]});
    assert_eq!(submit(&qa, "feedback", failed)["phase"], "repair");
    assert_eq!(inbox(&cli, &flow, "builder")[1]["phase"], "repair");
    let repair = claim("again");
    assert_eq!(repair["agent"], "builder");
    assert_eq!(submit(&repair, "fixed", developed)["phase"], "verify");
    let messages = inbox(&cli, &flow, "main");
    assert_eq!(messages[1]["sender"], "QA");
    assert!(messages[1]["reporter"].is_null());
    assert_eq!(messages[2]["sender"], "builder");
    assert_eq!(messages[2]["reporter"], "main");
}

#[test]
fn native_proxy_scoped_mailbox_and_receipts_survive_reopening() {
    let (cli, flow, runs) = setup();
    let run = &runs[0];
    let assignment = [
        "agent",
        "delegate",
        "--run",
        run,
        "--to",
        "layout",
        "--source",
        "native",
        "--via-parent",
        "--capability",
        "build,test",
        "--request-id",
        "assign",
    ];
    let first = cli.run(&assignment);
    assert_eq!(first, cli.run(&assignment));
    assert_eq!(
        first["delegation"]["capabilities"],
        json!(["build", "test"])
    );
    assert_eq!(inbox(&cli, &flow, "layout").as_array().unwrap().len(), 1);
    cli.call(
        &[
            "task",
            "claim",
            "--run",
            run,
            "--agent",
            "layout",
            "--request-id",
            "steal",
        ],
        Some("invalid_input"),
    );
    let lease = cli.run(&[
        "task",
        "claim",
        "--run",
        run,
        "--agent",
        "main",
        "--on-behalf-of",
        "layout",
        "--request-id",
        "own",
    ]);
    assert_eq!(lease["agent"], "layout");
    let progress = [
        &act("progress", &lease, "half")[..],
        &["--note", "已完成布局", "--percent", "50"],
    ]
    .concat();
    assert_eq!(cli.run(&progress), cli.run(&progress));
    let notify = [
        &act("notify", &lease, "question")[..],
        &["--kind", "decision", "--note", "选择哪套接口？"],
    ]
    .concat();
    let sent = cli.run(&notify);
    assert_eq!(sent, cli.run(&notify));
    let mail = inbox(&cli, &flow, "main");
    assert_eq!(mail.as_array().unwrap().len(), 2);
    assert_eq!(mail[0]["sender"], "layout");
    assert_eq!(mail[0]["reporter"], "main");
    assert_eq!(mail[0]["percent"], 50);
    let page = cli.run(&["agent", "inbox", "--workflow", &flow, "--limit", "1"]);
    assert_eq!(page["hasMore"], true);
    let tail = cli.run(&[
        "agent",
        "inbox",
        "--workflow",
        &flow,
        "--after",
        &page["after"].to_string(),
    ]);
    assert_eq!(tail["messages"], json!([mail[1]]));
    let message = mail[1]["id"].as_str().unwrap();
    let ack = [
        "agent",
        "ack",
        "--workflow",
        &flow,
        "--message",
        message,
        "--reply",
        "使用第二版",
        "--request-id",
        "answer",
    ];
    cli.call(
        &[&ack[..], &["--agent", "other"]].concat(),
        Some("not_found"),
    );
    assert_eq!(cli.run(&ack), cli.run(&ack));
    let mut duplicate = ack;
    *duplicate.last_mut().unwrap() = "another-answer";
    cli.call(&duplicate, Some("invalid_input"));
    assert_eq!(inbox(&cli, &flow, "layout").as_array().unwrap().len(), 2);
    assert_eq!(inbox(&cli, &flow, "main"), json!([mail[0]]));
    assert_eq!(
        cli.db().run_context(run).unwrap()["inbox"][1]["summary"],
        "使用第二版"
    );
    let input =
        cli.input(json!({"status":"completed","summary":"实现完成","evidence":["测试通过"]}));
    let submit = [&act("submit", &lease, "submit")[..], &["--input", &input]].concat();
    assert_eq!(cli.run(&submit), cli.run(&submit));
    cli.run(&[
        "task",
        "review",
        "--run",
        run,
        "--accept",
        "--revision",
        "1",
        "--request-id",
        "accept",
    ]);
    let mail = inbox(&cli, &flow, "main");
    assert_eq!(mail[1]["kind"], "review");
    assert_eq!(mail[2]["kind"], "accepted");
    assert_eq!(mail.as_array().unwrap().len(), 3);
}

#[test]
fn direct_worker_delegates_one_level_and_peers_keep_their_own_inboxes() {
    let (cli, flow, runs) = setup();
    for (worker, run) in [("lead", &runs[0]), ("peer", &runs[1])] {
        cli.run(&[
            "agent",
            "delegate",
            "--run",
            run,
            "--to",
            worker,
            "--source",
            "independent",
            "--request-id",
            worker,
        ]);
    }
    let lead = cli.db().claim("own", &runs[0], "lead").unwrap();
    let notice = [
        &act("notify", &lead, "api")[..],
        &[
            "--kind",
            "interface",
            "--note",
            "数据字段变更",
            "--to-run",
            &runs[1],
        ],
    ]
    .concat();
    cli.run(&notice);
    assert_eq!(inbox(&cli, &flow, "peer")[1]["summary"], "数据字段变更");
    assert_eq!(inbox(&cli, &flow, "main"), json!([]));
    let parent = lead["attempt"].as_str().unwrap();
    let assigned = cli.run(&[
        "agent",
        "delegate",
        "--run",
        &runs[2],
        "--source",
        "native",
        "--to",
        "tester",
        "--parent-attempt",
        parent,
        "--parent-generation",
        "1",
        "--request-id",
        "nested",
    ]);
    assert_eq!(assigned["delegation"]["depth"], 3);
    assert_eq!(assigned["delegation"]["parent"], "lead");
    let tester = cli.db().claim("take", &runs[2], "tester").unwrap();
    cli.call(
        &[
            "agent",
            "delegate",
            "--run",
            &runs[1],
            "--source",
            "native",
            "--to",
            "too-deep",
            "--parent-attempt",
            tester["attempt"].as_str().unwrap(),
            "--parent-generation",
            "1",
            "--request-id",
            "too-deep",
            "--replace",
            cli.db().run(&runs[1]).unwrap()["delegation"]["id"]
                .as_str()
                .unwrap(),
        ],
        Some("invalid_input"),
    );
    cli.run(
        &[
            &act("notify", &tester, "conflict")[..],
            &["--kind", "conflict", "--note", "文件冲突"],
        ]
        .concat(),
    );
    cli.run(
        &[
            &act("block", &tester, "block")[..],
            &["--reason", "等待接口"],
        ]
        .concat(),
    );
    let mail = inbox(&cli, &flow, "lead");
    assert_eq!(mail[1]["kind"], "conflict");
    assert_eq!(mail[2]["kind"], "blocked");
    assert_eq!(inbox(&cli, &flow, "main"), json!([]));
    cli.call(&notice_with_new_id(&tester), Some("lost_lease"));
    cli.run(&[
        "task",
        "unblock",
        "--run",
        &runs[2],
        "--request-id",
        "unblock",
    ]);
    let replacement = cli.run(&[
        "agent",
        "delegate",
        "--run",
        &runs[2],
        "--source",
        "native",
        "--to",
        "next",
        "--replace",
        assigned["delegation"]["id"].as_str().unwrap(),
        "--request-id",
        "transfer",
        "--summary",
        "已完成单测",
        "--next",
        "解决冲突",
    ]);
    assert_eq!(replacement["handoff"]["next"], "解决冲突");
    let reply = cli.run(&[
        "agent",
        "ack",
        "--workflow",
        &flow,
        "--agent",
        "lead",
        "--message",
        mail[1]["id"].as_str().unwrap(),
        "--reply",
        "使用新协议",
        "--request-id",
        "resolve",
    ]);
    assert_eq!(reply["reply"]["recipient"], "next");
    assert_eq!(inbox(&cli, &flow, "tester"), json!([]));
    assert!(cli.db().claim("late", &runs[2], "tester").is_err());
    assert_eq!(
        cli.db().claim("new", &runs[2], "next").unwrap()["generation"],
        2
    );
    let input = cli.input(json!({"status":"completed","summary":"已完成","evidence":["已验证"]}));
    cli.run(&[&act("submit", &lead, "finish")[..], &["--input", &input]].concat());
    let escalated = inbox(&cli, &flow, "main");
    assert_eq!(escalated[0]["id"], mail[2]["id"]);
    assert_eq!(escalated[1]["kind"], "review");
    assert_eq!(inbox(&cli, &flow, "lead").as_array().unwrap().len(), 1);
}

fn notice_with_new_id(lease: &Value) -> Vec<&str> {
    [
        &act("notify", lease, "late")[..],
        &["--kind", "message", "--note", "迟到"],
    ]
    .concat()
}

#[test]
fn replacement_takes_unread_messages_and_waiting_main_receives_new_decisions() {
    let (cli, flow, runs) = setup();
    let lead = cli.run(&[
        "agent",
        "delegate",
        "--run",
        &runs[0],
        "--source",
        "independent",
        "--to",
        "lead",
        "--request-id",
        "assign",
    ]);
    let lease = cli.db().claim("own", &runs[0], "lead").unwrap();
    cli.run(&[
        "agent",
        "delegate",
        "--run",
        &runs[1],
        "--source",
        "native",
        "--to",
        "worker",
        "--parent-attempt",
        lease["attempt"].as_str().unwrap(),
        "--parent-generation",
        "1",
        "--request-id",
        "child",
    ]);
    let child = cli.db().claim("work", &runs[1], "worker").unwrap();
    let question = [
        &act("notify", &child, "choose")[..],
        &["--kind", "decision", "--note", "确认方案"],
    ]
    .concat();
    let sent = cli.run(&question);
    let input = cli.input(json!({"summary":"完成调研","next":"准备实施"}));
    cli.run(&[&act("handoff", &lease, "handoff")[..], &["--input", &input]].concat());
    let replacement = cli.run(&[
        "agent",
        "delegate",
        "--run",
        &runs[0],
        "--source",
        "independent",
        "--to",
        "new",
        "--replace",
        lead["delegation"]["id"].as_str().unwrap(),
        "--request-id",
        "replace",
    ]);
    assert_eq!(replacement["handoff"]["next"], "准备实施");
    assert_eq!(inbox(&cli, &flow, "lead"), json!([]));
    let moved = inbox(&cli, &flow, "new");
    assert_eq!(moved[0]["id"], sent["message"]["id"]);
    assert!(moved[0]["sequence"].as_u64() > sent["message"]["sequence"].as_u64());
    let cursor = inbox(&cli, &flow, "main")[0]["sequence"].to_string();
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            cli.run(&[
                "agent",
                "inbox",
                "--workflow",
                &flow,
                "--after",
                &cursor,
                "--timeout",
                "4",
            ])
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        cli.run(
            &[
                &act("notify", &child, "decide")[..],
                &["--kind", "decision", "--note", "上级已变更"],
            ]
            .concat(),
        );
        let received = waiter.join().unwrap();
        assert_eq!(received["timedOut"], false);
        assert_eq!(received["messages"][0]["summary"], "上级已变更");
    });
}
