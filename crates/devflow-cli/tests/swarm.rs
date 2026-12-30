mod common;
use common::Cli;
use serde_json::json;
use std::fs;

#[test]
fn native_host_availability_and_recovery_respect_all_source_policies() {
    for policy in [
        "smart",
        "prefer-native",
        "prefer-independent",
        "native-only",
        "independent-only",
    ] {
        let cli = Cli::new();
        fs::write(cli.0.path().join("Cargo.toml"), "[workspace]").unwrap();
        let args = [
            "swarm",
            "it",
            "筛选",
            "--root",
            cli.0.path().to_str().unwrap(),
            "--coordinator-provider",
            "custom",
            "--session-id",
            "host",
            "--native",
            "--source-policy",
            policy,
            "--provider",
            "custom",
            "--request-id",
            "start",
        ];
        let preview = cli.run(&[args.as_slice(), &["--dry-run"]].concat());
        assert_eq!(preview["sourcePolicy"], policy);
        assert_eq!(preview["nativeProvider"], "custom");
        assert_eq!(cli.db().revision().unwrap(), 0);
        let receipt = cli.run(&args);
        let id = receipt["workflow"].as_str().unwrap();
        let run = receipt["runs"][0]["run"].as_str().unwrap();
        let initial = cli.db().run(run).unwrap();
        assert_eq!(initial["status"], "queued");
        assert_eq!(initial["generation"], 0);
        assert_eq!(initial["sourcePolicy"], policy);
        if policy == "independent-only" {
            assert_eq!(initial["execution"]["source"], "independent");
            cli.call(
                &[
                    "agent",
                    "delegate",
                    "--run",
                    run,
                    "--source",
                    "native",
                    "--to",
                    "builder",
                    "--request-id",
                    "denied",
                ],
                Some("invalid_input"),
            );
            continue;
        }
        assert_eq!(initial["execution"]["mode"], "native");
        assert_eq!(
            initial["execution"]["fallback"].is_string(),
            policy == "prefer-independent"
        );
        let status = || cli.run(&["swarm", "status", "--id", id]);
        assert_eq!(
            status()["workflows"][0]["nodes"][0]["waitingFor"],
            "nativeDelegation"
        );
        assert!(cli.db().claim("direct", run, "builder").is_err());
        cli.run(&["agent", "recover"]);
        assert_eq!(cli.db().run(run).unwrap()["sequence"], initial["sequence"]);
        cli.run(&[
            "swarm",
            "host",
            "--id",
            id,
            "--provider",
            "custom",
            "--session-id",
            "host",
            "--ttl",
            "0",
        ]);
        assert_eq!(
            status()["workflows"][0]["nodes"][0]["waitingFor"],
            "nativeHost"
        );
        cli.run(&["agent", "recover"]);
        let after = cli.db().run(run).unwrap();
        if policy == "native-only" {
            assert_eq!(after["execution"]["mode"], "native");
            cli.call(
                &["agent", "execute", "--run", run, "--mode", "listener"],
                Some("invalid_input"),
            );
            cli.call(
                &[
                    "agent",
                    "delegate",
                    "--run",
                    run,
                    "--to",
                    "other",
                    "--source",
                    "independent",
                    "--request-id",
                    "switch",
                ],
                Some("invalid_input"),
            );
            assert_eq!(cli.db().run(run).unwrap()["sequence"], initial["sequence"]);
        } else {
            assert_eq!(after["execution"]["source"], "independent");
            assert_eq!(after["execution"]["mode"], "manual");
            assert!(after["execution"]["fallback"].is_string());
        }
        assert_eq!(cli.run(&args)["runs"], receipt["runs"]);
    }
}

#[test]
fn source_policy_is_pinned_and_blocks_implicit_listener_claims() {
    let cli = Cli::new();
    let mut db = cli.db();
    let graph = cli.input(
        json!({"name":"继承","enhancement":"swarm","platforms":["web"],"roles":["开发"],
        "nodes":[{"key":"a","name":"卡片","solution":"显示进度","agent":"Custom"}]}),
    );
    let created = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &graph,
        "--revision",
        "0",
        "--request-id",
        "graph",
    ]);
    let group = db.read().unwrap().project.group_id;
    cli.run(&[
        "project",
        "update",
        "--id",
        &group,
        "--input",
        &cli.input(json!({"sourcePolicy":"native-only"})),
        "--revision",
        "1",
        "--request-id",
        "set",
    ]);
    let id = created["workflow"].as_str().unwrap();
    let first = db.run_workflow("start", id, 2, true, &[], "").unwrap();
    let run = first["runs"][0]["run"].as_str().unwrap();
    let update = |policy: &str, revision: &str| {
        cli.run(&[
            "workflow",
            "update",
            "--id",
            id,
            "--source-policy",
            policy,
            "--revision",
            revision,
            "--request-id",
            policy,
        ])
    };
    update("independent-only", "2");
    assert_eq!(db.run_context(run).unwrap()["sourcePolicy"], "native-only");
    assert_eq!(
        db.workflow_instances(id, None).unwrap()["instances"][0]["sourcePolicy"],
        "native-only"
    );
    let listener = db
        .start_listener(
            "local",
            devflow_core::ListenerConfig {
                agent: "Custom".into(),
                workflow: Some(id.into()),
                platforms: vec![],
                include_expired: true,
            },
        )
        .unwrap();
    db.poll_listener(&listener.instance, 1).unwrap();
    assert_eq!(db.run(run).unwrap()["status"], "queued");
    db.cancel_run("cancel", run).unwrap();
    let next = db.run_workflow("again", id, 3, true, &[], "").unwrap();
    let independent = next["runs"][0]["run"].as_str().unwrap();
    db.poll_listener(&listener.instance, 1).unwrap();
    assert_eq!(db.run(independent).unwrap()["status"], "claimed");
    assert_eq!(
        db.run(independent).unwrap()["sourcePolicy"],
        "independent-only"
    );
    update("inherit", "3");
    let current = cli.run(&["workflow", "get", "--id", id]);
    assert!(current["workflow"]["sourcePolicy"].is_null());
}

#[test]
fn leased_split_and_replan_are_scoped_and_replayable() {
    use devflow_core::{Action, Decision, Ownership};
    let cli = Cli::new();
    let input = cli.input(
        json!({"name":"动态编排","mode":"semi","enhancement":"swarm","platforms":["web"],
        "roles":["开发"],"nodes":[{"key":"root","name":"入口","solution":"实现"}]}),
    );
    let root = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &input,
        "--request-id",
        "create",
        "--revision",
        "0",
    ]);
    let id = root["workflow"].as_str().unwrap();
    let mut db = cli.db();
    let batch = db.run_workflow("start", id, 1, true, &[], "").unwrap();
    let parent = batch["runs"][0]["run"].as_str().unwrap();
    let assignment = cli.run(&[
        "agent",
        "delegate",
        "--run",
        parent,
        "--source",
        "native",
        "--to",
        "Dev",
        "--request-id",
        "assign",
    ]);
    let claim = db.claim("take", parent, "Dev").unwrap();
    let lease: Ownership = serde_json::from_value(claim).unwrap();
    let args = |kind: &str,
                owner: &Ownership,
                req: &str,
                revision: u64,
                data: serde_json::Value,
                preview: bool,
                error: Option<&str>| {
        let file = cli.input(data);
        let version = revision.to_string();
        let mut args = vec![
            "swarm",
            kind,
            "--attempt",
            &owner.attempt,
            "--generation",
            "1",
            "--revision",
            &version,
            "--request-id",
            req,
            "--input",
            &file,
        ];
        if preview {
            args.push("--dry-run");
        }
        cli.call(&args, error)
    };
    let candidate = args(
        "candidate",
        &lease,
        "draft",
        1,
        json!({"title":"备选","description":"可选实现"}),
        false,
        None,
    );
    assert!(candidate["plan"].is_string());
    assert_eq!(db.run(parent).unwrap()["status"], "claimed");
    let split = json!({"nodes":[{"key":"api","name":"接口","solution":"实现接口"}]});
    let preview = args("split", &lease, "split", 2, split.clone(), true, None);
    assert_eq!(db.revision().unwrap(), 2);
    assert_eq!(db.run(parent).unwrap()["status"], "claimed");
    let result = args("split", &lease, "split", 2, split.clone(), false, None);
    assert_eq!(preview["nodeIds"], result["nodeIds"]);
    assert_eq!(
        result,
        args("split", &lease, "split", 2, split, false, None)
    );
    assert!(db.task("late", &lease, Action::Heartbeat).is_err());
    let coord: Ownership = serde_json::from_value(result["coordination"].clone()).unwrap();
    assert!(db.task("fake", &coord, Action::Heartbeat).is_err());
    let api = &result["nodeIds"]["api"];
    let original = result["runs"][0]["run"].as_str().unwrap();
    let owned = db.claim("child", original, "Dev").unwrap();
    let forbidden = [
        json!({"DeleteNode":api}),
        json!({"Connect":[api,api]}),
        json!({"UpdatePlan":{"node":api,"plan":result["runs"][0]["plan"],"fields":{"title":"替换"}}}),
        json!({"AddNode":{"name":"越界","solution":"扩大范围","targetRoles":{"android":"开发"}}}),
    ];
    for invalid in forbidden {
        args(
            "amend",
            &coord,
            "bad",
            3,
            json!({"operations":[invalid]}),
            false,
            Some("invalid_input"),
        );
    }
    let operations = json!({"operations":[{"AddNode":{"key":"check","name":"联调","solution":"联调","dependsOn":[api]}}]});
    args(
        "amend",
        &lease,
        "lost",
        3,
        operations.clone(),
        false,
        Some("lost_lease"),
    );
    args(
        "amend",
        &coord,
        "wrong",
        2,
        operations.clone(),
        false,
        Some("conflict"),
    );
    let change = args(
        "amend",
        &coord,
        "append",
        3,
        operations.clone(),
        false,
        None,
    );
    assert_eq!(change["staleRuns"], json!([]));
    assert_eq!(change["runs"], json!([]));
    let finish = |db: &mut devflow_core::Store, run: &str, owner| {
        db.task(
            &format!("submit-{run}"),
            &owner,
            Action::Submit(json!({"status":"completed","summary":"完成"})),
        )
        .unwrap();
        db.review_run(
            &format!("review-{run}"),
            &Decision {
                run: run.into(),
                revision: db.revision().unwrap(),
                accept: true,
                note: String::new(),
            },
        )
        .unwrap()
    };
    let next = finish(&mut db, original, serde_json::from_value(owned).unwrap());
    let check = next["next"]["run"].as_str().unwrap();
    let owner = serde_json::from_value(db.claim("check", check, "Dev").unwrap()).unwrap();
    let wake = finish(&mut db, check, owner);
    assert_eq!(wake["next"]["run"], parent);
    assert_eq!(
        db.run(parent).unwrap()["execution"]["delegationId"],
        assignment["delegation"]["id"]
    );
    assert!(db.claim("other", parent, "Other").is_err());
    assert_eq!(
        db.claim("integrate", parent, "Dev").unwrap()["generation"],
        2
    );
    assert_eq!(
        db.run(parent).unwrap()["input"]["context"]["subflow"]["tasks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    args(
        "amend",
        &coord,
        "closed",
        db.revision().unwrap(),
        operations,
        false,
        Some("lost_lease"),
    );
}

#[test]
fn nested_launch_is_atomic_scoped_and_replayable() {
    let cli = Cli::new();
    fs::write(cli.0.path().join("Cargo.toml"), "[workspace]").unwrap();
    let graph = json!({"name":"多层交付","sourcePolicy":"independent-only","nodes":[
        {"key":"main","name":"集成","solution":"汇总","checks":["通过"],
         "subflow":{"nodes":[{"key":"main","name":"功能","solution":"中间层",
            "subflow":{"nodes":[{"key":"main","name":"实现","solution":"叶节点"}]}}]}}
    ]});
    let file = cli.input(graph.clone());
    let args = [
        "swarm",
        "it",
        "--root",
        cli.0.path().to_str().unwrap(),
        "--input",
        &file,
        "--mode",
        "manual",
        "--reviewer",
        "Custom",
        "--request-id",
        "tree",
    ];
    let mut invalid = graph.clone();
    invalid["maxSubflowDepth"] = json!(1);
    cli.input(invalid);
    cli.call(&args, Some("invalid_input"));
    let mut invalid = graph.clone();
    let leaf = &mut invalid["nodes"][0]["subflow"]["nodes"][0]["subflow"]["nodes"][0];
    leaf["targetRoles"] = json!({"rust":"开发"});
    leaf["targetDirectories"] = json!({"rust":["/other"]});
    cli.input(invalid);
    cli.call(&args, Some("invalid_input"));
    let mut invalid = graph.clone();
    invalid["nodes"][0]["subflow"]["nodes"][0]["subflow"]["nodes"][0]["solution"] = json!(null);
    cli.input(invalid);
    cli.call(&args, Some("invalid_input"));
    cli.input(graph);
    let preview = cli.run(&[args.as_slice(), &["--dry-run"]].concat());
    assert_eq!(cli.db().revision().unwrap(), 0);
    let created = cli.run(&args);
    assert_eq!(created["subflows"], preview["subflows"]);
    let child = &created["subflows"][0];
    let leaf = &created["subflows"][1];
    assert_eq!(child["parent"]["node"], created["nodeIds"]["main"]);
    assert_eq!(leaf["parent"]["workflow"], child["workflow"]);
    assert_ne!(child["nodeIds"]["main"], leaf["nodeIds"]["main"]);
    assert_eq!(
        preview["wouldQueue"][0]["children"][0]["children"][0]["node"],
        leaf["nodeIds"]["main"]
    );
    assert_eq!(created["runs"][0]["status"], "waiting");
    let queued = &created["runs"][0]["children"][0]["children"][0];
    assert_eq!(queued["execution"]["mode"], "manual");
    let row = cli.db().run(queued["run"].as_str().unwrap()).unwrap();
    assert_eq!(row["sourcePolicy"], "independent-only");
    assert_eq!(row["acceptance"]["reviewer"], "Custom");
    assert_eq!(cli.run(&args)["runs"], created["runs"]);
    assert_eq!(cli.db().read().unwrap().project.flows.len(), 3);
}

#[test]
fn discovery_preview_atomic_launch_and_replay() {
    let cli = Cli::new();
    let root = cli.0.path().to_str().unwrap();
    fs::write(cli.0.path().join("Cargo.toml"), "[workspace]").unwrap();
    let planning = cli.run(&["swarm", "it", "--root", root]);
    assert_eq!(planning["stage"], "planning");
    assert_eq!(planning["revision"], 0);
    assert!(planning["directories"]["rust"].is_array());
    let args = [
        "swarm",
        "it",
        "联调",
        "--mode",
        "manual",
        "--root",
        root,
        "--request-id",
        "launch",
        "--revision",
        "0",
        "--coordinator-provider",
        "custom",
        "--session-id",
        "host-thread",
    ];
    let preview = cli.run(&[args.as_slice(), &["--dry-run"]].concat());
    assert_eq!(preview["wouldQueue"].as_array().unwrap().len(), 1);
    assert!(preview["runs"].is_null());
    assert_eq!(cli.db().revision().unwrap(), 0);
    let result = cli.run(&args);
    assert_eq!(result["workflow"], preview["workflow"]);
    assert_eq!(result["projectId"], preview["projectId"]);
    assert_eq!(result["mainAgent"]["sessionId"], "host-thread");
    assert_eq!(
        result["nodes"][0]["acceptance"],
        json!({"mode":"auto","reviewer":"Codex","maxRepairs":2})
    );
    assert_eq!(result["runs"][0]["execution"]["mode"], "manual");
    assert_eq!(cli.run(&args)["runs"], result["runs"]);
    let id = result["workflow"].as_str().unwrap();
    let report = cli.run(&["swarm", "status", "--id", id]);
    assert_eq!(report["stage"], "attention");
    assert_eq!(report["total"], 1);
    assert!(!report.to_string().contains("attempt"));
    let more = cli.run(&[
        "swarm",
        "it",
        "联调",
        "--mode",
        "manual",
        "--root",
        root,
        "--no-bind",
    ]);
    assert_eq!(more["projectCreated"], false);
    assert_eq!(more["name"], "联调 (2)");
    assert_eq!(more["projectId"], result["projectId"]);
    assert_eq!(cli.db().list_runs(None, true).unwrap().len(), 2);
    cli.call(
        &[
            "swarm",
            "it",
            "另一需求",
            "--request-id",
            "launch",
            "--root",
            root,
            "--mode",
            "manual",
        ],
        Some("request_mismatch"),
    );
}

#[test]
fn a_second_project_can_be_managed_without_switching_the_desktop() {
    let cli = Cli::new();
    let launch = |folder: &str| {
        let root = cli.0.path().join(folder).join("client");
        fs::create_dir_all(&root).unwrap();
        cli.run(&[
            "swarm",
            "it",
            "联调",
            "--root",
            root.to_str().unwrap(),
            "--mode",
            "manual",
        ])
    };
    let original = launch("a");
    let second = launch("b");
    let id = second["workflow"].as_str().unwrap();
    assert_eq!(second["project"], "client (2)");
    assert_ne!(original["projectId"], second["projectId"]);
    assert_eq!(
        cli.run(&["swarm", "status", "--id", id])["projectId"],
        second["projectId"]
    );
    cli.call(
        &[
            "--project",
            original["projectId"].as_str().unwrap(),
            "swarm",
            "cancel",
            "--id",
            id,
        ],
        Some("not_found"),
    );
    assert_eq!(
        cli.run(&["swarm", "pause", "--id", id])["workflows"],
        json!([id])
    );
    assert_eq!(
        cli.db().read().unwrap().project.group_id,
        original["projectId"]
    );
    assert_eq!(
        cli.db().list_runs(None, false).unwrap()[0]["workflowPaused"],
        false
    );
}

#[test]
fn auto_swarm_new_nodes_default_to_verification_and_allow_opt_out() {
    let cli = Cli::new();
    let plan = cli.input(json!({
        "name":"默认验收","mode":"auto","enhancement":"swarm",
        "nodes":[
            {"key":"a","name":"列表","solution":"开发","agent":"Claude Code"},
            {"key":"b","name":"确认","solution":"检查","acceptance":false}
        ]
    }));
    let result = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &plan,
        "--revision",
        "0",
        "--request-id",
        "auto",
    ]);
    let graph = cli.run(&[
        "workflow",
        "get",
        "--id",
        result["workflow"].as_str().unwrap(),
    ]);
    let nodes = &graph["workflow"]["nodes"];
    assert_eq!(
        nodes[0]["acceptance"],
        json!({"mode":"auto","reviewer":"Claude Code","maxRepairs":2})
    );
    assert!(nodes[1]["acceptance"].is_null());
}

#[test]
fn invalid_plan_rolls_back_and_scope_restricts_writes() {
    let cli = Cli::new();
    let root = cli.0.path().to_str().unwrap();
    fs::write(cli.0.path().join("Cargo.toml"), "[workspace]").unwrap();
    let input=cli.input(json!({"name":"越界","nodes":[{"key":"ui","name":"界面","solution":"确认","targetDirectories":{"rust":["/"]}}]}));
    let args = [
        "swarm",
        "it",
        "--root",
        root,
        "--input",
        &input,
        "--mode",
        "manual",
        "--request-id",
        "invalid",
    ];
    cli.call(&args, Some("invalid_input"));
    cli.input(json!({"name":"回环","nodes":[{"key":"ui","name":"界面","solution":"确认","dependsOn":["ui"]}]}));
    cli.call(&args, Some("invalid_input"));
    assert_eq!(cli.db().revision().unwrap(), 0);
    assert!(cli.db().read().is_err());
    cli.input(json!({"name":"保留确认","nodes":[{"key":"ui","name":"界面","solution":"确认","acceptance":false},
        {"key":"api","name":"接口","solution":"导出","acceptance":{"mode":"agent","reviewer":"Claude Code"}}
    ]}));
    let created = cli.run(&args);
    assert!(created["nodes"][0]["acceptance"].is_null());
    assert_eq!(created["nodes"][1]["acceptance"]["mode"], "agent");
    assert_eq!(created["nodes"][1]["acceptance"]["reviewer"], "Claude Code");
    assert_eq!(created["runs"].as_array().unwrap().len(), 2);
    assert_eq!(
        created["runs"][0]["instanceId"],
        created["runs"][1]["instanceId"]
    );
}

#[test]
fn pause_during_verification_delays_auto_acceptance_and_preserves_manual_gates() {
    let cli = Cli::new();
    let file = cli.input(json!({"name":"受控验收","nodes":[
        {"key":"a","name":"交付","solution":"实现","checks":["回归"]},
        {"key":"b","name":"检查","solution":"检查","dependsOn":["a"],"checks":["人工确认"]}
    ]}));
    let issued = cli.run(&[
        "swarm",
        "it",
        "--root",
        cli.0.path().to_str().unwrap(),
        "--input",
        &file,
        "--mode",
        "manual",
    ]);
    let id = issued["workflow"].as_str().unwrap();
    let mut db = cli.db();
    for (index, check) in ["回归", "人工确认"].iter().enumerate() {
        let queued = db.list_runs(Some(id), false).unwrap().pop().unwrap();
        let run = queued["run"].as_str().unwrap();
        let take = |db: &mut devflow_core::Store, agent: &str| {
            serde_json::from_value(
                db.claim(&format!("claim-{index}-{agent}"), run, agent)
                    .unwrap(),
            )
            .unwrap()
        };
        let dev = take(&mut db, "Codex@dev");
        let mut assigned = db
            .task(
                &format!("submit-{index}"),
                &dev,
                devflow_core::Action::Submit(json!({"status":"completed","summary":"开发完成"})),
            )
            .unwrap();
        devflow_runner::dispatch_pending(
            &mut db,
            std::path::Path::new(env!("CARGO_BIN_EXE_devflow")),
            &mut assigned,
        );
        let reviewer = take(&mut db, "Codex@verify");
        cli.run(&["swarm", "pause", "--id", id]);
        db.task(
            &format!("verify-{index}"),
            &reviewer,
            devflow_core::Action::Submit(json!({"status":"completed","summary":"检查完成",
            "checks":[{"name":check,"status":"passed","summary":"测试通过"}]})),
        )
        .unwrap();
        assert_eq!(db.run(run).unwrap()["status"], "review");
        assert!(db.recover_acceptance().unwrap().is_empty());
        cli.run(&["swarm", "resume", "--id", id]);
        if index == 0 {
            assert_eq!(db.run(run).unwrap()["status"], "accepted");
        } else {
            assert_eq!(db.run(run).unwrap()["status"], "review");
            assert_eq!(db.swarm_status(id).unwrap()["stage"], "attention");
        }
    }
}

#[test]
fn tree_controls_cover_child_and_leave_unrelated_workflows_running() {
    let cli = Cli::new();
    let file=cli.input(json!({"name":"整树","enhancement":"swarm","platforms":["ios"],"roles":["开发"],
        "nodes":[{"key":"a","name":"列表","solution":"开发"},{"key":"b","name":"文档","solution":"更新"}]}));
    let root = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &file,
        "--revision",
        "0",
        "--request-id",
        "root",
    ]);
    let id = root["workflow"].as_str().unwrap();
    let graph = cli.run(&["workflow", "get", "--id", id]);
    let node = &graph["workflow"]["nodes"][0];
    cli.input(json!({"nodes":[{"key":"a","name":"分页","solution":"接入"}]}));
    let child = cli.run(&[
        "subflow",
        "create",
        "--workflow",
        id,
        "--node",
        node["id"].as_str().unwrap(),
        "--plan",
        node["plans"][0]["id"].as_str().unwrap(),
        "--input",
        &file,
        "--revision",
        "1",
        "--request-id",
        "child",
    ]);
    for flow in [id, child["workflow"].as_str().unwrap()] {
        cli.run(&[
            "workflow",
            "run",
            "--draft",
            "--id",
            flow,
            "--revision",
            "2",
            "--request-id",
            flow,
        ]);
    }
    let unrelated = cli.run(&[
        "swarm",
        "it",
        "另一个工作流",
        "--project",
        cli.db().group(None).unwrap()["group"]["id"]
            .as_str()
            .unwrap(),
        "--root",
        cli.0.path().to_str().unwrap(),
        "--mode",
        "manual",
    ]);
    let other = unrelated["runs"][0]["run"].as_str().unwrap();
    let pause = cli.run(&["swarm", "pause", "--id", id]);
    assert_eq!(pause["workflows"].as_array().unwrap().len(), 2);
    let paused = cli.run(&["swarm", "status", "--id", id]);
    assert_eq!(paused["stage"], "paused");
    assert_eq!(paused["workflows"][1]["paused"], true);
    assert_eq!(cli.db().run(other).unwrap()["workflowPaused"], false);
    cli.run(&["swarm", "resume", "--id", id]);
    assert_eq!(
        cli.run(&["swarm", "status", "--id", id])["workflows"][1]["paused"],
        false
    );
    let cancel = ["swarm", "cancel", "--id", id, "--request-id", "stop"];
    let receipt = cli.run(&cancel);
    assert_eq!(receipt["cancelled"].as_array().unwrap().len(), 2);
    assert_eq!(receipt, cli.run(&cancel));
    let status = cli.run(&["swarm", "status", "--id", id]);
    assert_eq!(status["active"], 0);
    assert_eq!(
        status["workflows"][1]["nodes"][0]["lastAttempt"]["status"],
        "cancelled"
    );
    assert_eq!(cli.db().run(other).unwrap()["status"], "queued");
}
