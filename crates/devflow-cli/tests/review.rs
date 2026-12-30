mod common;
use common::Cli;
use serde_json::json;

fn setup() -> Cli {
    let cli = Cli::new();
    let mut db = cli.db();
    let task = json!({
        "id":"panel", "name":"笔记列表", "agent":"执行者", "checks":["回归测试"], "icon":"LayoutGrid",
        "states":["ready","ready","ready"], "live":[0,0,0], "x":10, "y":10,
        "plans":[{"id":"a","title":"列表","description":"按编辑时间排序","targets":[0,1,2]},
                 {"id":"b","title":"双列卡片","description":"网格","targets":[2],"draft":true,"base":0}]
    });
    let mut child = task.clone();
    child["id"] = json!("verify");
    db.import(
        &json!({"project":"移动端","flows":[{
            "id":"flow","name":"笔记","type":0,"mode":2,"roles":["开发","开发","开发"],
            "nodes":[task,child],"edges":[["panel","verify"]]
        }]})
        .to_string(),
    )
    .unwrap();
    db.publish("flow", 1).unwrap();
    cli
}

fn start(cli: &Cli, plan: &str, scope: &str) -> String {
    let request = format!("start-{plan}");
    let run = cli.run(&[
        "run",
        "start",
        "--workflow",
        "flow",
        "--node",
        "panel",
        "--plan",
        plan,
        "--platform",
        "ohos",
        "--revision",
        "1",
        "--scope",
        scope,
        "--request-id",
        &request,
    ]);
    run["run"].as_str().unwrap().to_owned()
}

fn submit(cli: &Cli, run: &str) {
    let claim = cli.run(&[
        "task",
        "claim",
        "--run",
        run,
        "--agent",
        "执行者",
        "--request-id",
        &format!("claim-{run}"),
    ]);
    let file = cli.input(json!({
        "status":"completed","summary":"列表完成","files":[{"path":"Notes.ets","lines":"3-7"}],
        "evidence":[{"command":"test","exitCode":0}]
    }));
    let result = cli.run(&[
        "task",
        "submit",
        "--attempt",
        claim["attempt"].as_str().unwrap(),
        "--generation",
        &claim["generation"].to_string(),
        "--input",
        &file,
        "--request-id",
        &format!("submit-{run}"),
    ]);
    assert_eq!(result["status"], "review");
}

fn accept<'a>(run: &'a str, revision: &'a str, request: &'a str) -> Vec<&'a str> {
    vec![
        "task",
        "review",
        "--run",
        run,
        "--accept",
        "--revision",
        revision,
        "--reviewer",
        "验收者",
        "--note",
        "已核对测试",
        "--request-id",
        request,
    ]
}

#[test]
fn review_filters_previews_and_advances_exactly_once() {
    let cli = setup();
    let run = start(&cli, "a", "workflow");
    let request = accept(&run, "2", "approve");
    cli.call(&request, Some("invalid_input"));
    submit(&cli, &run);
    let filter = [
        "run",
        "list",
        "--workflow",
        "flow",
        "--node",
        "panel",
        "--status",
        "review",
    ];
    assert_eq!(
        cli.run(&[&filter[..], &["--platform", "ohos"]].concat())[0]["run"],
        run
    );
    assert_eq!(
        cli.run(&[&filter[..], &["--platform", "ios"]].concat()),
        json!([])
    );
    assert_eq!(cli.run(&["run", "list", "--node", "verify"]), json!([]));

    let get = ["run", "get", "--run", &run];
    let before = cli.run(&get);
    assert_eq!(before["revision"], 1);
    assert_eq!(before["projectRevision"], 2);
    assert_eq!(before["result"]["files"][0]["lines"], "3-7");
    assert!(before["review"].is_null());
    cli.call(&accept(&run, "1", "approve"), Some("conflict"));
    let events = ["run", "events", "--run", &run];
    let initial_events = cli.run(&events);
    let preview = cli.run(&[&request[..], &["--dry-run"]].concat());
    assert_eq!(preview["dryRun"], true);
    assert_eq!(preview["revision"], 2);
    assert_eq!(preview["status"], "review");
    assert_eq!(preview["wouldSetStatus"], "accepted");
    assert_eq!(preview["wouldQueue"]["node"], "verify");
    assert!(preview["wouldQueue"].get("run").is_none());
    assert_eq!(cli.run(&events), initial_events);
    assert_eq!(cli.run(&get), before);
    assert_eq!(
        cli.run(&["run", "list", "--all"]).as_array().unwrap().len(),
        1
    );

    let result = cli.run(&request);
    assert_eq!(result["status"], "accepted");
    assert_eq!(result["requestId"], "approve");
    assert_eq!(result["platform"], "ohos");
    assert_eq!(result["revision"], 3);
    assert_eq!(result["next"]["node"], "verify");
    assert_eq!(cli.run(&request), result);
    assert_eq!(cli.run(&["run", "list"])[0]["run"], result["next"]["run"]);
    assert_eq!(cli.run(&filter), json!([]));
    assert_eq!(
        cli.run(&["run", "list", "--status", "accepted"])[0]["run"],
        run
    );
    let detail = cli.run(&get);
    assert_eq!(detail["projectRevision"], 3);
    assert_eq!(detail["review"]["note"], "已核对测试");
    assert_eq!(detail["review"]["reviewer"], "验收者");
    assert_eq!(detail["review"]["status"], "accepted");
    assert!(detail["review"]["createdAt"].is_number());
    assert_eq!(cli.run(&events).as_array().unwrap().len(), 5);
    cli.call(&accept(&run, "3", "approve"), Some("request_mismatch"));
    cli.call(&accept(&run, "3", "again"), Some("invalid_input"));
}

#[test]
fn promotion_previews_downstream_rechecks_in_an_explicit_project() {
    let cli = setup();
    let first = start(&cli, "a", "workflow");
    submit(&cli, &first);
    let accepted = cli.run(&accept(&first, "2", "first"));
    let child = accepted["next"]["run"].as_str().unwrap();
    submit(&cli, child);
    cli.run(&accept(child, "3", "child"));
    let candidate = start(&cli, "b", "single");
    submit(&cli, &candidate);
    let group = cli.db().read().unwrap().project.group_id;
    let request = [
        &["--project", group.as_str()][..],
        &accept(&candidate, "4", "promote"),
    ]
    .concat();
    let preview = cli.run(&[&request[..], &["--dry-run"]].concat());
    assert_eq!(preview["verifyNodes"], json!(["verify"]));
    assert_eq!(
        cli.db().read().unwrap().project.flows[0].draft.nodes[1].states[2],
        "done"
    );
    assert_eq!(cli.run(&request)["verifyNodes"], preview["verifyNodes"]);
    assert_eq!(
        cli.db().read().unwrap().project.flows[0].draft.nodes[1].states[2],
        "verify"
    );
}

#[test]
fn reject_in_original_project_preserves_accepted_plan_and_tracks_reviewer() {
    let cli = setup();
    let first = start(&cli, "a", "single");
    submit(&cli, &first);
    cli.run(&accept(&first, "2", "accept"));
    let run = start(&cli, "b", "single");
    submit(&cli, &run);
    let other = cli.run(&[
        "project",
        "create",
        "--name",
        "另一个项目",
        "--activate",
        "--revision",
        "3",
        "--request-id",
        "other",
    ]);
    let current = other["currentId"].as_str().unwrap();
    let args = [
        "run",
        "review",
        "--run",
        &run,
        "--reject",
        "--revision",
        "4",
        "--request-id",
        "reject",
    ];
    cli.call(&args, Some("invalid_input"));
    for invalid in ["  ", &"长".repeat(1001)] {
        cli.call(
            &[&args[..], &["--note", invalid]].concat(),
            Some("invalid_input"),
        );
    }
    let request = [&args[..], &["--note", "  笔记顺序未更新  "]].concat();
    cli.call(
        &[&["--project", current][..], &request].concat(),
        Some("not_found"),
    );
    let result = cli.run(&request);
    assert_eq!(result["status"], "rejected");
    assert!(result["next"].is_null());
    assert_eq!(cli.run(&request), result);
    let detail = cli.run(&["run", "get", "--run", &run]);
    assert_eq!(detail["review"]["note"], "笔记顺序未更新");
    assert_eq!(detail["review"]["reviewer"], "CLI");
    let group = detail["input"]["groupId"].as_str().unwrap();
    assert_ne!(current, group);
    assert_eq!(cli.db().read().unwrap().project.group_id, current);
    let graph = cli.run(&["--project", group, "workflow", "get", "--id", "flow"]);
    let node = &graph["workflow"]["nodes"][0];
    assert_eq!(node["acceptedRuns"]["ohos"], first);
    assert_eq!(node["live"][2], "a");
    assert_eq!(node["states"][2], "done");
    assert_eq!(node["plans"][1]["draft"], true);
}

#[test]
fn preview_identifies_invalidated_runs_without_changing_them() {
    let cli = setup();
    let first = start(&cli, "a", "workflow");
    submit(&cli, &first);
    let accepted = cli.run(&accept(&first, "2", "first"));
    let child = accepted["next"]["run"].as_str().unwrap();
    submit(&cli, child);
    let candidate = start(&cli, "b", "single");
    submit(&cli, &candidate);
    let request = accept(&candidate, "3", "promote");
    let preview = cli.run(&[&request[..], &["--dry-run"]].concat());
    assert_eq!(preview["staleRuns"], json!([child]));
    assert_eq!(cli.db().run(child).unwrap()["status"], "review");
    let result = cli.run(&request);
    assert_eq!(result["staleRuns"], preview["staleRuns"]);
    cli.call(&accept(child, "4", "obsolete"), Some("stale_input"));
    let graph = cli.run(&["workflow", "get", "--id", "flow"]);
    assert_eq!(
        graph["workflow"]["nodes"][0]["live"],
        json!(["a", "a", "b"])
    );
}
