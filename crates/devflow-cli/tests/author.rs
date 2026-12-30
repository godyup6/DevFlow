mod common;
use common::Cli;
use serde_json::{Value, json};

fn example() -> Value {
    json!({"name":"笔记列表","type":"business","roles":["仅参考","跳过","开发"],"nodes":[
        {"key":"verify","name":"联调","solution":"模拟笔记保存","dependsOn":["panel"]},
        {"key":"panel","name":"笔记","icon":"LayoutGrid","solution":"列表","checks":["保存后可重开"],
        "plans":[{"title":"网格","description":"双列显示摘要","targets":["ohos"]}]}
    ]})
}

#[test]
fn subflows_belong_to_one_plan_and_restore_with_parent() {
    let cli = Cli::new();
    let file = cli.input(example());
    let root = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &file,
        "--no-bind",
        "--request-id",
        "root",
        "--revision",
        "0",
    ]);
    let id = root["workflow"].as_str().unwrap();
    let graph = cli.run(&["workflow", "get", "--id", id]);
    let node = &graph["workflow"]["nodes"][1];
    let node_id = node["id"].as_str().unwrap();
    let plan = node["plans"][0]["id"].as_str().unwrap();
    let input = cli.input(json!({"nodes":[
        {"key":"first","name":"布局","solution":"实现布局"},
        {"key":"blank"},
        {"key":"later","name":"验收","solution":"验证笔记排序","dependsOn":["blank"]}
    ]}));
    let create = [
        "subflow",
        "create",
        "--workflow",
        id,
        "--node",
        node_id,
        "--plan",
        plan,
        "--name",
        "笔记列表",
        "--input",
        &input,
    ];
    let params = [&create[..], &["--request-id", "sub", "--revision", "1"]].concat();
    let preview = cli.run(&[&params[..], &["--dry-run"]].concat());
    let result = cli.run(&params);
    assert_eq!(result["workflow"], preview["workflow"]);
    assert_eq!(cli.run(&params), result);
    let child = result["workflow"].as_str().unwrap();
    cli.call(
        &[&create[..], &["--request-id", "again", "--revision", "2"]].concat(),
        Some("invalid_input"),
    );
    let list = cli.run(&[
        "subflow",
        "list",
        "--workflow",
        id,
        "--node",
        node_id,
        "--plan",
        plan,
    ]);
    assert_eq!(list["subflows"][0]["id"], child);
    assert_eq!(
        list["subflows"][0]["roles"],
        json!(["仅参考", "跳过", "开发"])
    );
    assert_eq!(
        cli.run(&["workflow", "list"])["workflows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let candidate = node["plans"][1]["id"].as_str().unwrap();
    let second = cli.run(&[
        "subflow",
        "create",
        "--workflow",
        id,
        "--node",
        node_id,
        "--plan",
        candidate,
        "--revision",
        "2",
        "--request-id",
        "candidate",
    ]);
    assert_ne!(second["workflow"], child);
    let tree = cli.run(&["workflow", "tree", "--id", id]);
    assert_eq!(tree["workflow"]["children"].as_array().unwrap().len(), 2);
    cli.call(
        &[
            "workflow",
            "update",
            "--id",
            child,
            "--roles",
            "开发,跳过,开发",
            "--revision",
            "3",
            "--request-id",
            "broaden",
        ],
        Some("invalid_input"),
    );
    cli.call(
        &[
            "node",
            "delete",
            "--workflow",
            id,
            "--node",
            node_id,
            "--revision",
            "3",
            "--request-id",
            "orphan",
        ],
        Some("invalid_input"),
    );
    let snap = cli.run(&[
        "workflow",
        "snapshot",
        "--id",
        id,
        "--name",
        "原版",
        "--revision",
        "3",
        "--request-id",
        "pin",
    ]);
    cli.run(&["workflow", "publish", "--id", id, "--revision", "4"]);
    cli.run(&[
        "workflow",
        "update",
        "--id",
        child,
        "--name",
        "改名",
        "--revision",
        "5",
        "--request-id",
        "mv",
    ]);
    let release = cli.run(&["workflow", "latest", "--id", id]);
    assert_eq!(release["workflow"]["subflows"][0]["name"], "笔记列表");
    assert_eq!(
        release["workflow"]["subflows"][0]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    cli.run(&[
        "workflow",
        "restore-snapshot",
        "--id",
        id,
        "--snapshot",
        snap["snapshot"].as_str().unwrap(),
        "--revision",
        "6",
        "--request-id",
        "back",
    ]);
    assert_eq!(
        cli.run(&["workflow", "get", "--id", child])["workflow"]["name"],
        "笔记列表"
    );
    assert_eq!(
        cli.run(&["workflow", "get", "--id", child])["workflow"]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    cli.run(&[
        "workflow",
        "archive",
        "--id",
        id,
        "--revision",
        "7",
        "--request-id",
        "archive",
    ]);
    assert!(cli.run(&["workflow", "get", "--id", child])["workflow"]["archivedAt"].is_number());
    cli.run(&[
        "workflow",
        "restore",
        "--id",
        id,
        "--revision",
        "8",
        "--request-id",
        "restore",
    ]);
    assert!(cli.run(&["workflow", "get", "--id", child])["workflow"]["archivedAt"].is_null());
}

#[test]
fn generate_preview_retry_diff_and_conflict_with_desktop() {
    let cli = Cli::new();
    let file = cli.input(example());
    let args = [
        "workflow",
        "generate",
        "--input",
        &file,
        "--revision",
        "0",
        "--request-id",
        "generate",
    ];
    let preview = cli.run(&[&args[..], &["--dry-run"]].concat());
    assert_eq!(preview["validation"]["complete"], true);
    assert_eq!(
        cli.run(&["workflow", "list"]),
        json!({"revision":0,"workflows":[]})
    );
    cli.call(
        &["workflow", "diff", "--request-id", "generate"],
        Some("not_found"),
    );
    let result = cli.run(&args);
    assert_eq!(result["changes"], preview["changes"]);
    assert_eq!(cli.run(&args), result);
    assert_eq!(
        cli.run(&["workflow", "diff", "--request-id", "generate"]),
        result
    );
    let flow = result["workflow"].as_str().unwrap();
    let graph = &cli.run(&["workflow", "get", "--id", flow])["workflow"];
    assert_eq!(graph["published"], 0);
    assert_eq!(graph["mode"], 0);
    assert_eq!(graph["nodes"][0]["y"], 226.);
    let node = &graph["nodes"][1];
    assert_eq!(node["id"], result["nodeIds"]["panel"]);
    assert_eq!(node["plans"][1]["base"], node["live"][2]);
    assert_eq!(node["plans"][1]["draft"], true);
    assert_eq!(node["plans"][1]["targets"], json!([2]));
    assert_eq!(
        cli.run(&["workflow", "diff", "--id", flow])["changes"],
        result["changes"]
    );
    assert_eq!(cli.run(&["run", "list", "--all"]), json!([]));

    let mut db = cli.db();
    let mut desktop = db.read().unwrap().project;
    desktop.flows[0].draft.nodes[0].x = 100.;
    assert_eq!(db.save(1, desktop).unwrap(), 1);
    let mut desktop = db.read().unwrap().project;
    desktop.flows[0].draft.nodes[0].name = "联调验证".into();
    assert_eq!(db.save(1, desktop).unwrap(), 2);
    cli.call(
        &[
            "workflow",
            "update",
            "--id",
            flow,
            "--name",
            "改名",
            "--revision",
            "1",
            "--request-id",
            "update",
        ],
        Some("conflict"),
    );
    let desktop = db.read().unwrap().project;
    cli.run(&[
        "workflow",
        "update",
        "--id",
        flow,
        "--name",
        "改名",
        "--type",
        "technical",
        "--mode",
        "auto",
        "--roles",
        "开发,仅参考,开发",
        "--revision",
        "2",
        "--request-id",
        "update",
    ]);
    assert!(matches!(
        db.save(2, desktop),
        Err(devflow_core::Error::Conflict { actual: 3 })
    ));
    let updated = &db.read().unwrap().project.flows[0].draft;
    assert_eq!(updated.nodes[0].x, 100.);
    assert_eq!(updated.roles, ["开发", "仅参考", "开发"]);
    assert_eq!((updated.kind, updated.mode), (1, 2));
    assert_eq!(cli.run(&args), result);
    cli.input(json!({"name":"不同请求","nodes":[]}));
    cli.call(&args, Some("request_mismatch"));
}

#[test]
fn blank_tasks_block_descendants_until_configured_and_edges_are_atomic() {
    let cli = Cli::new();
    let created = cli.run(&[
        "workflow",
        "create",
        "--name",
        "功能",
        "--revision",
        "0",
        "--request-id",
        "new",
    ]);
    assert_eq!(created["validation"]["publishable"], false);
    let flow = created["workflow"].as_str().unwrap();
    let blank = cli.run(&[
        "node",
        "create",
        "--workflow",
        flow,
        "--revision",
        "1",
        "--request-id",
        "blank",
    ]);
    let parent = blank["node"].as_str().unwrap();
    let file = cli.input(json!({"name":"下游","solution":"校验","dependsOn":[parent]}));
    let child = cli.run(&[
        "node",
        "create",
        "--workflow",
        flow,
        "--input",
        &file,
        "--revision",
        "2",
        "--request-id",
        "child",
    ]);
    let target = child["node"].as_str().unwrap();
    let report = &cli.run(&["workflow", "validate", "--id", flow])["validation"];
    assert_eq!(
        report["unconfigured"][0]["missing"],
        json!(["name", "solution"])
    );
    assert_eq!(report["blocked"], json!([target]));
    assert_eq!(report["includedNodes"], 0);
    for (from, to) in [(parent, target), (target, parent), (target, "absent")] {
        cli.call(
            &[
                "edge",
                "connect",
                "--workflow",
                flow,
                "--from",
                from,
                "--to",
                to,
                "--revision",
                "3",
                "--request-id",
                "edge",
            ],
            Some("invalid_input"),
        );
    }
    let disconnected = cli.run(&[
        "edge",
        "disconnect",
        "--workflow",
        flow,
        "--from",
        parent,
        "--to",
        target,
        "--revision",
        "3",
        "--request-id",
        "edge",
    ]);
    assert_eq!(disconnected["validation"]["includedNodes"], 1);
    cli.run(&[
        "edge",
        "connect",
        "--workflow",
        flow,
        "--from",
        parent,
        "--to",
        target,
        "--revision",
        "4",
        "--request-id",
        "connect",
    ]);
    cli.input(
        json!({"name":"接口","solution":"新增字段","agent":"Custom Agent","checks":["协议一致"]}),
    );
    let configured = cli.run(&[
        "node",
        "update",
        "--workflow",
        flow,
        "--node",
        parent,
        "--input",
        &file,
        "--revision",
        "5",
        "--request-id",
        "configure",
    ]);
    assert_eq!(configured["validation"]["complete"], true);
    assert_eq!(configured["validation"]["includedNodes"], 2);
    let node = &cli.db().read().unwrap().project.flows[0].draft.nodes[0];
    assert_eq!(node.plans.len(), 1);
    assert_eq!(node.states, ["ready", "ready", "ready"]);
    assert_eq!(node.checks, ["协议一致"]);
    assert_eq!(node.agent, "Custom Agent");
}

#[test]
fn candidate_and_live_edits_preserve_publication_and_deleted_node_runs() {
    let cli = Cli::new();
    let file = cli.input(example());
    let generated = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &file,
        "--revision",
        "0",
        "--request-id",
        "generate",
    ]);
    let flow = generated["workflow"].as_str().unwrap();
    let node = generated["nodeIds"]["panel"].as_str().unwrap();
    let published = cli.run(&["workflow", "publish", "--id", flow, "--revision", "1"]);
    let live = published["snapshot"]["body"]["nodes"][1]["live"][2]
        .as_str()
        .unwrap();
    assert_eq!(
        cli.run(&["workflow", "diff", "--id", flow])["changes"],
        json!([])
    );
    let run = cli.run(&[
        "run",
        "start",
        "--workflow",
        flow,
        "--revision",
        "1",
        "--node",
        node,
        "--plan",
        live,
        "--platform",
        "ohos",
        "--request-id",
        "run",
    ]);
    let id = run["run"].as_str().unwrap();
    let create = [
        "plan",
        "create",
        "--workflow",
        flow,
        "--node",
        node,
        "--input",
        &file,
        "--revision",
        "2",
        "--request-id",
        "new-plan",
    ];
    cli.input(json!({"title":"时间线","description":"按日期分组","targets":["android"]}));
    cli.call(&create, Some("invalid_input"));
    cli.input(json!({"title":"时间线","description":"按日期分组","targets":["ohos"]}));
    let candidate = cli.run(&create);
    assert_eq!(candidate["staleRuns"], json!([]));
    cli.input(json!({"note":"支持关闭"}));
    cli.run(&[
        "plan",
        "update",
        "--workflow",
        flow,
        "--node",
        node,
        "--plan",
        candidate["plan"].as_str().unwrap(),
        "--input",
        &file,
        "--revision",
        "3",
        "--request-id",
        "note",
    ]);
    cli.input(json!({"description":"改为按标题排序"}));
    let update = [
        "plan",
        "update",
        "--workflow",
        flow,
        "--node",
        node,
        "--plan",
        live,
        "--input",
        &file,
        "--revision",
        "4",
        "--request-id",
        "edit",
    ];
    let preview = cli.run(&[&update[..], &["--dry-run"]].concat());
    assert_eq!(preview["staleRuns"], json!([id]));
    assert_eq!(cli.db().run(id).unwrap()["status"], "queued");
    assert_eq!(cli.db().plan_history(flow, node, live).unwrap().len(), 1);
    assert_eq!(cli.run(&update)["staleRuns"], json!([id]));
    assert_eq!(cli.db().plan_history(flow, node, live).unwrap().len(), 2);
    assert_eq!(
        cli.db().release(flow, None).unwrap()["workflow"]["nodes"][1]["plans"][0]["description"],
        "列表"
    );
    let second = cli.run(&[
        "run",
        "start",
        "--workflow",
        flow,
        "--draft",
        "--revision",
        "5",
        "--node",
        node,
        "--plan",
        live,
        "--platform",
        "ohos",
        "--request-id",
        "draft",
    ]);
    let deleted = cli.run(&[
        "node",
        "delete",
        "--workflow",
        flow,
        "--node",
        node,
        "--revision",
        "5",
        "--request-id",
        "delete",
    ]);
    assert_eq!(deleted["staleRuns"], json!([second["run"]]));
    assert_eq!(deleted["validation"]["edges"], 0);
    assert_eq!(cli.db().run(id).unwrap()["status"], "stale");
    assert_eq!(cli.db().plan_history(flow, node, live).unwrap().len(), 2);
    assert_eq!(
        cli.db().workflow_diff(flow, Some(1)).unwrap()["changes"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn invalid_definitions_and_archived_name_reuse() {
    let cli = Cli::new();
    let file = cli.input(example());
    assert_eq!(
        cli.run(&["workflow", "validate", "--input", &file])["validation"]["complete"],
        true
    );
    for invalid in [
        json!({"name":"a","nodes":[{"key":"a","dependsOn":["b"]}]}),
        json!({"name":"a","nodes":[{"key":"a"},{"key":"a"}]}),
        json!({"name":"a","nodes":[{"key":"a","dependsOn":["a"]}]}),
        json!({"name":"a","nodes":[{"key":"a","live":[]}]}),
        json!({"name":"a","nodes":[{"key":"a","name":"n","solution":"s","plans":[{"title":"t","description":"d","draft":false}]}]}),
        json!({"name":"a","nodes":[],"unknown":0}),
        json!({"name":"a","nodes":[],"roles":["仅参考","跳过","跳过"]}),
    ] {
        cli.input(invalid);
        cli.call(
            &[
                "workflow",
                "generate",
                "--input",
                &file,
                "--revision",
                "0",
                "--request-id",
                "bad",
            ],
            Some("invalid_input"),
        );
        assert_eq!(cli.db().revision().unwrap(), 0);
    }
    let first = cli.run(&[
        "workflow",
        "create",
        "--name",
        "同名",
        "--revision",
        "0",
        "--request-id",
        "first",
    ]);
    cli.call(
        &[
            "workflow",
            "create",
            "--name",
            " 同名 ",
            "--revision",
            "1",
            "--request-id",
            "again",
        ],
        Some("invalid_input"),
    );
    let mut db = cli.db();
    let mut project = db.read().unwrap().project;
    project.flows[0].draft.archived_at = Some(100);
    db.save(1, project).unwrap();
    cli.call(
        &[
            "workflow",
            "update",
            "--id",
            first["workflow"].as_str().unwrap(),
            "--mode",
            "auto",
            "--revision",
            "2",
            "--request-id",
            "archived",
        ],
        Some("invalid_input"),
    );
    cli.run(&[
        "workflow",
        "create",
        "--name",
        "同名",
        "--revision",
        "2",
        "--request-id",
        "again",
    ]);
    assert_eq!(db.read().unwrap().project.flows.len(), 2);
}

#[test]
fn snapshots_archive_restore_and_name_conflicts_share_one_edit_history() {
    let cli = Cli::new();
    let created = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &cli.input(example()),
        "--revision",
        "0",
        "--request-id",
        "create",
    ]);
    let flow = created["workflow"].as_str().unwrap();
    let save = [
        "workflow",
        "snapshot",
        "--id",
        flow,
        "--name",
        "原版",
        "--revision",
        "1",
        "--request-id",
        "snapshot",
    ];
    let preview = cli.run(&[&save[..], &["--dry-run"]].concat());
    assert_eq!(cli.db().revision().unwrap(), 1);
    let snapshot = cli.run(&save);
    assert_eq!(snapshot["snapshot"], preview["snapshot"]);
    assert_eq!(cli.run(&save), snapshot);
    cli.run(&[
        "workflow",
        "archive",
        "--id",
        flow,
        "--revision",
        "2",
        "--request-id",
        "archive",
    ]);
    assert_eq!(cli.run(&["workflow", "list"])["workflows"], json!([]));
    cli.run(&[
        "workflow",
        "create",
        "--name",
        "笔记列表",
        "--revision",
        "3",
        "--request-id",
        "another",
    ]);
    let restore = [
        "workflow",
        "restore",
        "--id",
        flow,
        "--revision",
        "4",
        "--request-id",
        "restore",
    ];
    cli.call(&restore, Some("invalid_input"));
    cli.run(&[&restore[..], &["--name", "旧笔记"]].concat());
    let revert = [
        "workflow",
        "restore-snapshot",
        "--id",
        flow,
        "--snapshot",
        snapshot["snapshot"].as_str().unwrap(),
        "--revision",
        "5",
        "--request-id",
        "revert",
    ];
    let result = cli.run(&revert);
    assert_eq!(cli.run(&revert), result);
    let current = cli.run(&["workflow", "get", "--id", flow]);
    assert_eq!(current["revision"], 6);
    assert_eq!(current["workflow"]["name"], "旧笔记");
    let snapshots = current["workflow"]["snapshots"].as_array().unwrap();
    assert_eq!(snapshots.len(), 2);
    assert_eq!(snapshots[0]["body"]["name"], "旧笔记");
    assert_eq!(snapshots[1]["body"]["name"], "笔记列表");
}
