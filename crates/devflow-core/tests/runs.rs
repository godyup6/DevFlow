use devflow_core::{Action, Decision, Error, ListenerConfig, Ownership, PlanRef, Start, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

fn fixture(mode: u8) -> String {
    let task = json!({"id":"notes","name":"笔记列表","agent":"Codex","x":10,"y":10,"icon":"LayoutGrid",
        "states":["done","ready","ready"],"checks":["单元测试"],"live":[0,0,0],
        "plans":[{"id":"a","title":"按时间排列","description":"列表","targets":[0,1,2],"screenshot":0},
                 {"id":"b","title":"双列卡片","description":"网格","targets":[1,2],"draft":true,"base":0}]});
    let mut child = task.clone();
    child["id"] = json!("check");
    let mut blocked = task.clone();
    blocked["id"] = json!("blank");
    blocked["plans"] = json!([]);
    blocked["live"] = json!([null, null, null]);
    blocked["unconfigured"] = json!(true);
    json!({"project":"试验","images":["data:image/png;base64,AQ=="],"flows":[
        {"id":"flow","name":"详情","type":0,"mode":mode,"roles":["仅参考","开发","开发"],
        "nodes":[task,child,blocked],"edges":[["notes","check"]]}
    ]})
    .to_string()
}
fn setup(mode: u8) -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("test.db")).unwrap();
    db.import(&fixture(mode)).unwrap();
    db.publish("flow", 1).unwrap();
    (dir, db)
}
fn request(plan: &str, platform: &str) -> Start {
    serde_json::from_value(json!({"workflow":"flow","revision":1,"scope":"single",
        "targets":[{"node":"notes","plan":plan,"platform":platform}]}))
    .unwrap()
}
fn start(db: &mut Store, spec: &Start) -> String {
    db.start_runs("start", spec).unwrap()[0]["run"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn own(db: &mut Store, id: &str) -> Ownership {
    serde_json::from_value(db.claim("claim", id, "Codex").unwrap()).unwrap()
}
fn complete() -> Action {
    Action::Submit(
        json!({"status":"completed","summary":"复验完成","evidence":["测试通过"],
        "files":[{"path":"Notes.ets","lines":"2-4,7","oldLines":"2-5"}]}),
    )
}
fn review(db: &mut Store, id: &str, accept: bool) -> Value {
    let request = Decision {
        run: id.into(),
        revision: db.revision().unwrap(),
        accept,
        note: "已核对".into(),
    };
    db.review_run(&format!("review-{id}"), &request).unwrap()
}

fn listener_config() -> ListenerConfig {
    ListenerConfig {
        agent: "Codex".into(),
        workflow: Some("flow".into()),
        platforms: vec![devflow_core::Platform::Ohos],
        include_expired: false,
    }
}

#[test]
fn listeners_filter_route_and_release_without_losing_handoffs() {
    let (_dir, mut db) = setup(1);
    let ios = start(&mut db, &request("a", "ios"));
    let ohos = db.start_runs("h", &request("a", "ohos")).unwrap()[0]["run"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut other = listener_config();
    other.agent = "Claude Code".into();
    let wrong = db.start_listener("other", other).unwrap().instance;
    db.poll_listener(&wrong, 1).unwrap();
    assert_eq!(db.run(&ohos).unwrap()["status"], "queued");
    let first = db
        .start_listener("one", listener_config())
        .unwrap()
        .instance;
    let second = db
        .start_listener("two", listener_config())
        .unwrap()
        .instance;
    db.set_workflow_pause("pause", "flow", Some("暂停"))
        .unwrap();
    db.poll_listener(&first, 1).unwrap();
    assert_eq!(db.run(&ohos).unwrap()["status"], "queued");
    db.set_workflow_pause("resume", "flow", None).unwrap();
    db.poll_listener(&first, 1).unwrap();
    db.poll_listener(&second, 2).unwrap();
    assert_eq!(db.run(&ios).unwrap()["status"], "queued");
    assert_eq!(db.run(&ohos).unwrap()["agent"], "Codex@one");
    assert!(
        db.next_delivery("two", &second, "B", None)
            .unwrap()
            .is_none()
    );
    assert!(db.next_delivery("one", &first, "A", Some(&ios)).is_err());
    assert_eq!(db.run(&ohos).unwrap()["pendingListener"], "one");
    let lease = db
        .next_delivery("one", &first, "A", Some(&ohos))
        .unwrap()
        .unwrap();
    assert!(db.run(&ohos).unwrap()["pendingListener"].is_null());
    let owner = serde_json::from_value(lease).unwrap();
    db.task(
        "handoff",
        &owner,
        Action::Handoff(json!({"summary":"已分析","next":"校验"})),
    )
    .unwrap();
    db.poll_listener(&first, 1).unwrap();
    assert_eq!(db.run(&ohos).unwrap()["status"], "queued");
    db.poll_listener(&second, 2).unwrap();
    assert_eq!(db.run(&ohos).unwrap()["agent"], "Codex@two");
    db.stop_listener("two").unwrap();
    let row = db.run(&ohos).unwrap();
    assert_eq!(row["status"], "queued");
    assert_eq!(row["handoff"]["next"], "校验");
    assert!(!db.poll_listener(&second, 2).unwrap());
    let replacement = db
        .start_listener("two", listener_config())
        .unwrap()
        .instance;
    db.poll_listener(&replacement, 3).unwrap();
    assert!(db.next_delivery("two", &second, "B", None).is_err());
    let lease = db
        .next_delivery("two", &replacement, "C", None)
        .unwrap()
        .unwrap();
    let owner = serde_json::from_value(lease).unwrap();
    db.task("block", &owner, Action::Block("依赖".into()))
        .unwrap();
    db.poll_listener(&replacement, 3).unwrap();
    assert_eq!(db.run(&ohos).unwrap()["status"], "blocked");
}

#[test]
fn listener_expiry_recovery_does_not_renew_or_replay_an_old_lease() {
    let (dir, mut db) = setup(1);
    let id = start(&mut db, &request("a", "ohos"));
    let old = own(&mut db, &id);
    let sql = Connection::open(dir.path().join("test.db")).unwrap();
    let expire = || {
        sql.execute("UPDATE runs SET lease_until=unixepoch()-1", [])
            .unwrap()
    };
    expire();
    let config = listener_config();
    let normal = db.start_listener("normal", config).unwrap().instance;
    db.poll_listener(&normal, 11).unwrap();
    assert_eq!(db.run(&id).unwrap()["generation"], 1);
    let recover = || ListenerConfig {
        include_expired: true,
        ..listener_config()
    };
    let instance = db.start_listener("reclaim", recover()).unwrap().instance;
    db.poll_listener(&instance, 12).unwrap();
    let receipt = db
        .next_delivery("reclaim", &instance, "A", None)
        .unwrap()
        .unwrap();
    assert_eq!(receipt["generation"], 2);
    assert!(matches!(
        db.task("late", &old, complete()),
        Err(Error::LostLease)
    ));
    expire();
    assert!(!db.poll_listener(&instance, 12).unwrap());
    assert_eq!(
        db.listener_status(Some("reclaim")).unwrap()["status"],
        "stopped"
    );
    let restarted = db.start_listener("reclaim", recover()).unwrap().instance;
    db.poll_listener(&restarted, 13).unwrap();
    assert_eq!(
        db.next_delivery("reclaim", &restarted, "B", None)
            .unwrap()
            .unwrap()["generation"],
        3
    );
}

#[test]
fn offline_listener_restart_fences_old_process_and_preserves_busy_slot() {
    let (dir, mut db) = setup(1);
    let mut batch = request("a", "ios");
    batch.targets.extend(request("a", "ohos").targets);
    let runs = db.start_runs("batch", &batch).unwrap();
    let config = || ListenerConfig {
        platforms: vec![],
        ..listener_config()
    };
    let first = db.start_listener("mobile", config()).unwrap().instance;
    db.poll_listener(&first, 1).unwrap();
    db.poll_listener(&first, 1).unwrap();
    assert_eq!(
        db.run(runs[1]["run"].as_str().unwrap()).unwrap()["status"],
        "queued"
    );
    let sql = Connection::open(dir.path().join("test.db")).unwrap();
    sql.execute("UPDATE agent_listeners SET last_seen=unixepoch()-60", [])
        .unwrap();
    assert_eq!(
        db.listener_status(Some("mobile")).unwrap()["status"],
        "offline"
    );
    let second = db.start_listener("mobile", config()).unwrap().instance;
    assert!(!db.poll_listener(&first, 1).unwrap());
    db.poll_listener(&second, 2).unwrap();
    let delivered = db
        .next_delivery("mobile", &second, "A", None)
        .unwrap()
        .unwrap();
    assert_eq!(delivered["run"], runs[0]["run"]);
    assert_eq!(delivered["generation"], 2);
    db.stop_listener("mobile").unwrap();
    assert!(db.start_listener("mobile", listener_config()).is_err());
    let third = db.start_listener("mobile", config()).unwrap().instance;
    db.poll_listener(&third, 3).unwrap();
    assert_eq!(
        db.next_delivery("mobile", &third, "A", None)
            .unwrap()
            .unwrap(),
        delivered
    );
    db.cancel_run("cancel", delivered["run"].as_str().unwrap())
        .unwrap();
    db.poll_listener(&third, 3).unwrap();
    assert_eq!(
        db.listener_status(Some("mobile")).unwrap()["run"],
        runs[1]["run"]
    );
    db.set_workflow_pause("pause", "flow", Some("稍后"))
        .unwrap();
    assert!(
        db.next_delivery("mobile", &third, "A", None)
            .unwrap()
            .is_none()
    );
    db.poll_listener(&third, 3).unwrap();
    assert_eq!(
        db.run(runs[1]["run"].as_str().unwrap()).unwrap()["status"],
        "queued"
    );
}

#[test]
fn task_definition_on_a_blank_node_round_trips_through_proposals() {
    let (_dir, mut db) = setup(0);
    let proposal = || {
        serde_json::from_value(json!({
            "requestId":"spec","workflow":"flow","revision":2,
            "operations":[{"UpdateNode":{"node":"blank","fields":{
                "goal":"笔记保存可靠","requirements":"支持离线","materials":["spec.md"]
            }}}]
        }))
        .unwrap()
    };
    let preview = db.proposal(proposal(), None).unwrap();
    assert_eq!(
        preview["changes"][0]["after"]["materials"],
        json!(["spec.md"])
    );
    assert_eq!(preview["graph"]["nodes"][2]["goal"], "笔记保存可靠");
    db.proposal(proposal(), Some(preview["confirmation"].clone()))
        .unwrap();
    let state = db.read().unwrap();
    let node = &state.project.flows[0].draft.nodes[2];
    assert!(node.unconfigured && node.plans.is_empty());
    assert_eq!(node.requirements, "支持离线");
    db.publish("flow", 3).unwrap();
    let published = db.release("flow", None).unwrap();
    assert!(
        published["workflow"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["id"] != "blank")
    );
    let configure = serde_json::from_value(json!({"Modify":{"workflow":"flow","change":{
        "UpdateNode":{"node":"blank","fields":{"solution":"本机缓存","materials":[]}}
    }}}))
    .unwrap();
    db.edit(4, "configure", configure, false).unwrap();
    let state = db.read().unwrap();
    let node = &state.project.flows[0].draft.nodes[2];
    assert!(!node.unconfigured && node.materials.is_empty());
    assert_eq!(node.goal(), "笔记保存可靠");
    assert_eq!(node.plans[0].description, "本机缓存");
}

#[test]
fn task_definition_follows_the_node_and_preserves_each_review() {
    use devflow_core::author::Edit;
    let (dir, mut db) = setup(0);
    let update = |fields: Value| {
        serde_json::from_value(json!({
            "Modify":{"workflow":"flow","change":{"UpdateNode":{"node":"notes","fields":fields}}}
        }))
        .unwrap()
    };
    let define = update(json!({"goal":"可以编辑笔记","requirements":"支持取消",
        "materials":["docs/notes.md"],"checks":["取消后保留原文"]}));
    db.edit(2, "define", define, false).unwrap();
    db.publish("flow", 3).unwrap();
    let release = db.release("flow", None).unwrap();
    assert_eq!(release["workflow"]["nodes"][0]["goal"], "可以编辑笔记");
    let mut accepted = Vec::new();
    for (platform, plan, description) in [("ios", "a", "列表"), ("ohos", "b", "网格")] {
        let mut spec = request(plan, platform);
        spec.revision = 2;
        let receipt = db.start_runs(&format!("start-{platform}"), &spec).unwrap();
        let id = receipt[0]["run"].as_str().unwrap();
        let ctx = db.run_context(id).unwrap();
        let task = &ctx["taskDefinition"];
        assert_eq!(task["id"], "notes");
        assert_eq!(task["goal"], "可以编辑笔记");
        assert_eq!(task["requirements"], "支持取消");
        assert_eq!(task["materials"], json!(["docs/notes.md"]));
        assert_eq!(task["revision"], 2);
        assert_eq!(task["checks"], json!(["取消后保留原文"]));
        assert_eq!(task["planId"], plan);
        assert!(task["planRevision"].is_number());
        assert_eq!(ctx["description"], description);
        let owner = serde_json::from_value(
            db.claim(&format!("claim-{platform}"), id, "本机开发者")
                .unwrap(),
        )
        .unwrap();
        db.task(&format!("submit-{platform}"), &owner, complete())
            .unwrap();
        review(&mut db, id, true);
        accepted.push((id.to_owned(), task.clone()));
    }
    let revision = db.revision().unwrap();
    let snapshot = db
        .edit(
            revision,
            "save",
            Edit::Snapshot {
                workflow: "flow".into(),
                name: "分端生效".into(),
            },
            false,
        )
        .unwrap();
    let rev = db.revision().unwrap();
    let mut child = request("a", "ios");
    child.revision = rev;
    child.draft = true;
    child.targets[0].node = "check".into();
    let next = db.start_runs("child", &child).unwrap();
    let next_id = next[0]["run"].as_str().unwrap();
    let change = || update(json!({"goal":"自动保存笔记","checks":["校验自动保存"]}));
    let preview = db
        .desktop_change(rev, "amend", change(), true, None)
        .unwrap();
    assert_eq!(preview["staleRuns"], json!([next_id]));
    assert_eq!(preview["affectedResults"].as_array().unwrap().len(), 2);
    assert_eq!(preview["affectedResults"][0]["run"], accepted[0].0);
    assert_eq!(preview["affectedResults"][1]["run"], accepted[1].0);
    assert_eq!(db.revision().unwrap(), rev);
    assert_eq!(db.run(next_id).unwrap()["status"], "queued");
    db.cancel_run("cancel", next_id).unwrap();
    assert!(
        db.desktop_change(
            rev,
            "amend",
            change(),
            false,
            Some(preview["confirmation"].clone())
        )
        .is_err()
    );
    let preview = db
        .desktop_change(rev, "amend", change(), true, None)
        .unwrap();
    db.desktop_change(
        rev,
        "amend",
        change(),
        false,
        Some(preview["confirmation"].clone()),
    )
    .unwrap();
    let node = &db.read().unwrap().project.flows[0].draft.nodes[0];
    assert_eq!(node.goal(), "自动保存笔记");
    assert_eq!(&node.states[1..], ["verify", "verify"]);
    let mut new_spec = request("a", "ios");
    new_spec.draft = true;
    new_spec.revision = rev + 1;
    let latest = db.start_runs("latest", &new_spec).unwrap();
    let id = latest[0]["run"].as_str().unwrap();
    let owner = own(&mut db, id);
    db.task("submit", &owner, complete()).unwrap();
    review(&mut db, id, true);
    let latest = db.run_context(id).unwrap()["taskDefinition"].clone();
    assert_eq!(latest["checks"], json!(["校验自动保存"]));
    accepted.push((id.to_owned(), latest));
    db.edit(
        db.revision().unwrap(),
        "restore",
        Edit::RestoreSnapshot {
            workflow: "flow".into(),
            snapshot: snapshot["snapshot"].as_str().unwrap().into(),
        },
        false,
    )
    .unwrap();
    drop(db);
    let db = Store::open(&dir.path().join("test.db")).unwrap();
    let node = &db.read().unwrap().project.flows[0].draft.nodes[0];
    assert_eq!(node.goal(), "可以编辑笔记");
    assert_eq!(node.checks, ["取消后保留原文"]);
    assert_eq!(&node.states[1..], ["done", "done"]);
    assert_eq!(node.live[1], Some(PlanRef::Id("a".into())));
    assert_eq!(node.live[2], Some(PlanRef::Id("b".into())));
    for (id, definition) in accepted {
        assert_eq!(db.run(&id).unwrap()["status"], "accepted");
        assert_eq!(db.run_context(&id).unwrap()["taskDefinition"], definition);
    }
}

#[test]
fn released_definition_uses_confirmed_progress_and_keeps_snapshot_immutable() {
    let (_dir, mut db) = setup(0);
    let release = db.release("flow", None).unwrap();
    let id = start(&mut db, &request("a", "ohos"));
    let owner = own(&mut db, &id);
    db.task("submit", &owner, complete()).unwrap();
    review(&mut db, &id, true);
    let mut child = request("a", "ohos");
    child.targets[0].node = "check".into();
    let next = db.start_runs("child", &child).unwrap();
    let next_id = next[0]["run"].as_str().unwrap();
    assert_eq!(
        db.run(next_id).unwrap()["input"]["context"]["upstream"]["notes"]["acceptedRun"],
        id
    );
    assert_eq!(db.release("flow", None).unwrap(), release);
    let mut project = db.read().unwrap().project;
    project.flows[0].draft.archived_at = Some(123);
    db.save(3, project).unwrap();
    assert_eq!(db.run(next_id).unwrap()["status"], "stale");
    assert!(db.start_runs("archived", &child).is_err());
}

#[test]
fn changes_during_review_stop_promotion_and_downstream_edits_pause_workflow() {
    let (_dir, mut db) = setup(2);
    let id = start(&mut db, &request("b", "ios"));
    let owner = own(&mut db, &id);
    db.task("submit", &owner, complete()).unwrap();
    let mut project = db.read().unwrap().project;
    project.flows[0].draft.nodes[0]
        .checks
        .push("截图对比".into());
    db.save(2, project).unwrap();
    assert!(
        db.review_run(
            "confirm",
            &Decision {
                run: id.clone(),
                revision: 3,
                accept: true,
                note: String::new()
            }
        )
        .is_err()
    );
    assert_eq!(db.run(&id).unwrap()["status"], "stale");
    assert_eq!(db.run(&id).unwrap()["result"]["summary"], "复验完成");
    let mut spec = request("a", "ios");
    spec.scope = devflow_core::Scope::Workflow;
    spec.draft = true;
    spec.revision = 3;
    let rows = db.start_runs("flow", &spec).unwrap();
    let run = rows[0]["run"].as_str().unwrap();
    let owner = serde_json::from_value(db.claim("claim2", run, "agent").unwrap()).unwrap();
    db.task("submit2", &owner, complete()).unwrap();
    let mut project = db.read().unwrap().project;
    project.flows[0].draft.nodes[1].plans[0].description = "修改要求".into();
    db.save(3, project).unwrap();
    let receipt = review(&mut db, run, true);
    assert!(receipt["next"].is_null());
    assert_eq!(receipt["pausedReason"], "工作流配置已变更，请重新运行");
    assert_eq!(
        db.run_events(run, 0).unwrap().last().unwrap()["kind"],
        "paused"
    );
}

#[test]
fn upgrades_v1_without_rewriting_project() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let raw = fixture(1);
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../src/schema.sql")).unwrap();
    db.execute("INSERT INTO legacy_backup(id,original) VALUES(1,?)", [&raw])
        .unwrap();
    db.execute(
        "INSERT INTO project VALUES(1,17,?)",
        [r#"{"project":"试验","flows":[],"images":["data:image/png;base64,AQ=="]}"#],
    )
    .unwrap();
    db.execute(
        "INSERT INTO workflows VALUES('flow',0,json_extract(?,'$.flows[0]'))",
        [&raw],
    )
    .unwrap();
    drop(db);
    for _ in 0..2 {
        let db = Store::open(&path).unwrap();
        assert_eq!(db.backup().unwrap(), raw);
        assert_eq!(db.revision().unwrap(), 17);
        assert_eq!(db.read().unwrap().project.flows.len(), 1);
        assert!(db.list_runs(None, true).unwrap().is_empty());
    }
}

#[test]
fn recovery_budget_is_durable_and_partial_scenarios_cannot_pass() {
    let retry = |strategy: &str| {
        Action::Submit(json!({"status":"failed","summary":"test interrupted",
        "pendingScenarios":["input"],"evidence":["sample"],"recovery":{"strategy":strategy}}))
    };
    for (last, expected) in [("change  input", "failed"), ("change device", "claimed")] {
        let (dir, mut db) = setup(2);
        let run = start(&mut db, &request("a", "ios"));
        let owner = own(&mut db, &run);
        let first = db.task("try", &owner, retry("change input")).unwrap();
        assert_eq!(first["status"], "claimed");
        assert_eq!(first["recovery"]["stage"], "retesting");
        drop(db);
        let mut db = Store::open(&dir.path().join("test.db")).unwrap();
        assert_eq!(
            db.task("try", &owner, retry("change input")).unwrap(),
            first
        );
        assert!(db.task("incomplete", &owner, complete()).is_err());
        assert_eq!(
            db.task("again", &owner, retry(last)).unwrap()["status"],
            expected
        );
        if expected == "claimed" {
            assert_eq!(
                db.task("limit", &owner, retry("other device")).unwrap()["status"],
                "failed"
            );
        }
        assert_eq!(db.run(&run).unwrap()["repairs"], 0);
        assert_eq!(
            db.run_events(&run, 0)
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "failed")
                .count(),
            1
        );
    }
    let (_dir, mut db) = setup(0);
    let run = start(&mut db, &request("a", "ios"));
    let owner = own(&mut db, &run);
    assert_eq!(
        db.task("manual", &owner, retry("change input")).unwrap()["status"],
        "failed"
    );
}

#[test]
fn delivery_version_errors_handoff_and_failure_preserve_the_lease_and_history() {
    let (dir, mut db) = setup(1);
    let run = start(&mut db, &request("a", "ohos"));
    let owner = own(&mut db, &run);
    let base = json!({"reportVersion":1,"status":"completed","summary":"复验完成"});
    for (field, value, reason) in [
        ("reportVersion", json!(2), "reportVersion"),
        ("reportVersion", json!("1"), "reportVersion"),
        ("evidence", json!([]), "evidence"),
        ("evidence", json!(["测试通过", " "]), "evidence[1]"),
        ("evidence", json!([{"exitCode":0}]), "evidence[0]"),
        (
            "evidence",
            json!([{"command":"test","log":5}]),
            "evidence[0].log",
        ),
        (
            "files",
            json!([{"path":"a","oldLines":"0-1"}]),
            "files[0].oldLines",
        ),
    ] {
        let mut report = base.clone();
        report[field] = value;
        let err = db
            .task("submit", &owner, Action::Submit(report))
            .unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
    assert!(db.task("submit", &owner, Action::Submit(base)).is_err());
    let mut handoff = db.run_context(&run).unwrap()["reportProtocol"]["handoff"].clone();
    handoff["evidence"] = json!([{"text":"现场日志","log":"test.log"}]);
    db.task("pass", &owner, Action::Handoff(handoff.clone()))
        .unwrap();
    let next = serde_json::from_value(db.claim("next", &run, "QA").unwrap()).unwrap();
    let failed = json!({"reportVersion":1,"status":"failed","summary":"缺少设备"});
    assert_eq!(
        db.task("failed", &next, Action::Submit(failed.clone()))
            .unwrap()["status"],
        "failed"
    );
    drop(db);
    let db = Store::open(&dir.path().join("test.db")).unwrap();
    let row = db.run(&run).unwrap();
    assert_eq!(row["handoff"], handoff);
    assert_eq!(row["result"], failed);
}

#[test]
fn self_checks_require_frozen_names_and_real_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("test.db")).unwrap();
    let mut graph: Value = serde_json::from_str(&fixture(1)).unwrap();
    let node = &mut graph["flows"][0]["nodes"][0];
    node["checks"] = json!(["单元测试", "编译日志"]);
    node["acceptance"] = json!({"mode":"manual","rules":{"编译日志":{"evidence":"log"}}});
    db.import(&graph.to_string()).unwrap();
    db.publish("flow", 1).unwrap();
    let run = start(&mut db, &request("a", "ohos"));
    let lease = db.claim("claim", &run, "Codex").unwrap();
    let owner = serde_json::from_value(lease.clone()).unwrap();
    let protocol = &lease["reportProtocol"];
    assert_eq!(protocol["completed"], "checks");
    let mut report = protocol["example"].clone();
    report["evidence"] = json!(["已运行检查"]);
    let first = &report["checks"][0];
    let second = &report["checks"][1];
    for (checks, field, reason) in [
        (Value::Null, "checks", "编译日志"),
        (json!([first]), "checks", "编译日志"),
        (json!([first, first]), "checks[1].name", "重复"),
        (json!([{"name":"其他"}]), "checks[0].name", "其他"),
        (
            json!([first,{"name":"编译日志","status":"passed","summary":"编译通过"}]),
            "checks[1].files",
            "log",
        ),
        (json!([first, second]), "checks[1].files", "编译日志"),
    ] {
        let mut bad = report.clone();
        bad["checks"] = checks;
        let error = db
            .task("check", &owner, Action::Submit(bad))
            .unwrap_err()
            .to_string();
        assert!(error.contains(field) && error.contains(reason), "{error}");
    }
    let file = std::path::Path::new(lease["artifactDir"].as_str().unwrap())
        .join(second["files"][0].as_str().unwrap());
    std::fs::write(&file, "build ok").unwrap();
    let submit = || Action::Submit(report.clone());
    let receipt = db.task("check", &owner, submit()).unwrap();
    assert_eq!(receipt["status"], "review");
    std::fs::remove_file(file).unwrap();
    assert_eq!(db.task("check", &owner, submit()).unwrap(), receipt);
    let row = db.run(&run).unwrap();
    let id = row["result"]["checks"][1]["files"][0]["id"]
        .as_str()
        .unwrap();
    assert_eq!(db.artifact(&run, id).unwrap().1, b"build ok");
}

#[test]
fn menu_activity_tracks_external_updates_without_replaying_heartbeats() {
    let (dir, mut db) = setup(0);
    let mut monitor = devflow_core::ActivityMonitor::open(&dir.path().join("test.db")).unwrap();
    assert_eq!(monitor.poll(false).unwrap().unwrap()["flows"], json!([]));
    assert!(monitor.poll(false).unwrap().is_none());
    let id = start(&mut db, &request("a", "ohos"));
    let owner = own(&mut db, &id);
    let update = monitor.poll(false).unwrap().unwrap();
    let flow = &update["flows"][0];
    assert_eq!(flow["total"], 6);
    assert_eq!(flow["tasks"][0]["stage"], "running");
    db.task("beat", &owner, Action::Heartbeat).unwrap();
    assert_eq!(monitor.poll(false).unwrap().unwrap(), update);
    db.task("submit", &owner, complete()).unwrap();
    let waiting = monitor.poll(false).unwrap().unwrap();
    assert_eq!(waiting["flows"][0]["tasks"][0]["stage"], "review");
    assert!(waiting["flows"][0]["completion"].is_null());
    review(&mut db, &id, true);
    assert_eq!(monitor.poll(false).unwrap().unwrap()["flows"], json!([]));
}

#[test]
fn menu_completion_requires_the_entire_workflow_and_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut db = Store::open(&path).unwrap();
    let mut project: Value = serde_json::from_str(&fixture(0)).unwrap();
    let flow = &mut project["flows"][0];
    flow["edges"] = json!([]);
    flow["nodes"].as_array_mut().unwrap().truncate(1);
    flow["roles"] = json!(["仅参考", "仅参考", "开发"]);
    db.import(&project.to_string()).unwrap();
    db.publish("flow", 1).unwrap();
    let id = start(&mut db, &request("a", "ohos"));
    let owner = own(&mut db, &id);
    db.task("submit", &owner, complete()).unwrap();
    review(&mut db, &id, true);
    let mut monitor = devflow_core::ActivityMonitor::open(&path).unwrap();
    let snapshot = monitor.poll(false).unwrap().unwrap();
    assert_eq!(snapshot["flows"][0]["completion"]["run"], id);
    assert_eq!(snapshot["flows"][0]["done"], 1);
    assert_eq!(monitor.poll(true).unwrap().unwrap(), snapshot);
}

#[test]
fn concurrent_claim_handoff_receipts_and_events() {
    let (dir, mut db) = setup(1);
    let spec = request("a", "ohos");
    let id = start(&mut db, &spec);
    assert_eq!(db.start_runs("start", &spec).unwrap()[0]["run"], id);
    assert!(matches!(
        db.start_runs("start", &request("b", "ohos")),
        Err(Error::RequestMismatch)
    ));
    let barrier = Arc::new(Barrier::new(2));
    let workers = ["alice", "bob"].map(|agent| {
        let path = dir.path().join("test.db");
        let barrier = barrier.clone();
        let id = id.clone();
        std::thread::spawn(move || {
            let mut db = Store::open(&path).unwrap();
            barrier.wait();
            db.claim(agent, &id, agent)
        })
    });
    let results = workers.map(|w| w.join().unwrap());
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(Error::Occupied)))
            .count(),
        1
    );
    let first: Ownership =
        serde_json::from_value(results.into_iter().find_map(Result::ok).unwrap()).unwrap();
    db.task("beat", &first, Action::Heartbeat).unwrap();
    let seq = db.run_updates(None).unwrap().unwrap()["sequence"]
        .as_u64()
        .unwrap();
    assert!(db.run_updates(Some(seq)).unwrap().is_none());
    db.task(
        "pass",
        &first,
        Action::Handoff(json!({"summary":"已实现","next":"运行测试"})),
    )
    .unwrap();
    assert!(matches!(
        db.task("late", &first, complete()),
        Err(Error::LostLease)
    ));
    let next = own(&mut db, &id);
    assert_eq!(next.generation, 2);
    let run = db.run(&id).unwrap();
    assert_eq!(run["handoff"]["next"], "运行测试");
    assert_eq!(
        run["input"]["context"]["node"]["references"]["android"]["screenshot"],
        "data:image/png;base64,AQ=="
    );
    assert_eq!(run["input"]["context"]["plan"]["contentRevision"], 1);
    let wrong = Ownership {
        attempt: next.attempt.clone(),
        generation: 1,
    };
    assert!(matches!(
        db.task("wrong", &wrong, complete()),
        Err(Error::LostLease)
    ));
    assert!(
        db.task(
            "bad",
            &next,
            Action::Submit(
                json!({"summary":"ok","status":"completed","files":[{"path":"a","lines":"12-2"}]})
            )
        )
        .is_err()
    );
    let submitted = db.task("submit", &next, complete()).unwrap();
    assert_eq!(submitted, db.task("submit", &next, complete()).unwrap());
    assert_eq!(db.run_events(&id, seq).unwrap().len(), 3);
    assert_eq!(
        db.run_updates(Some(seq)).unwrap().unwrap()["runs"][0]["status"],
        "review"
    );
    assert_eq!(db.revision().unwrap(), 2);
    assert_eq!(
        db.read().unwrap().project.flows[0].draft.nodes[0].states[2],
        "ready"
    );
    review(&mut db, &id, false);
    assert_eq!(db.run(&id).unwrap()["status"], "rejected");
    assert!(db.list_runs(None, false).unwrap().is_empty());
}

#[test]
fn expired_leases_and_cancellations_fence_previous_owner() {
    let (dir, mut db) = setup(1);
    let id = start(&mut db, &request("a", "ohos"));
    let old = own(&mut db, &id);
    Connection::open(dir.path().join("test.db"))
        .unwrap()
        .execute("UPDATE runs SET lease_until=unixepoch()-1", [])
        .unwrap();
    assert!(matches!(
        db.task("late", &old, Action::Heartbeat),
        Err(Error::LostLease)
    ));
    assert_eq!(db.run(&id).unwrap()["expired"], true);
    let new: Ownership = serde_json::from_value(db.claim("reclaim", &id, "B").unwrap()).unwrap();
    assert_eq!(new.generation, 2);
    assert!(db.task("late", &old, complete()).is_err());
    db.cancel_run("cancel", &id).unwrap();
    assert!(db.task("late", &new, complete()).is_err());
}

#[test]
fn guards_platform_dependency_version_and_atomic_batch() {
    let (_dir, mut db) = setup(0);
    let mut spec = request("a", "ohos");
    spec.targets.push(request("a", "android").targets.remove(0));
    assert!(db.start_runs("mixed", &spec).is_err());
    assert!(db.list_runs(None, true).unwrap().is_empty());
    spec.targets.pop();
    for id in ["blank", "check"] {
        spec.targets[0].node = id.into();
        assert!(db.start_runs(id, &spec).is_err());
    }
    spec.targets[0].node = "notes".into();
    db.publish("flow", 2).unwrap();
    assert!(matches!(db.start_runs("old", &spec), Err(Error::Stale)));
    spec.draft = true;
    assert!(matches!(
        db.start_runs("old", &spec),
        Err(Error::Conflict { .. })
    ));
    spec.revision = 3;
    let id = start(&mut db, &spec);
    let owner = own(&mut db, &id);
    let mut project = db.read().unwrap().project;
    project.flows[0].draft.nodes[0].x += 42.;
    project.flows[0].draft.nodes[0].plans[0].extra.insert(
        "codeLinks".into(),
        json!([{"platform":1,"name":"Panel.swift"}]),
    );
    db.save(3, project).unwrap();
    db.task("beat", &owner, Action::Heartbeat).unwrap();
    let mut project = db.read().unwrap().project;
    project.flows[0].draft.nodes[0].plans[0].description = "新实现".into();
    db.save(4, project).unwrap();
    assert!(matches!(
        db.task("submit", &owner, complete()),
        Err(Error::Stale)
    ));
    let run = db.run(&id).unwrap();
    assert_eq!(run["status"], "stale");
    assert_eq!(run["input"]["context"]["plan"]["description"], "列表");
}

#[test]
fn single_never_auto_advances_and_failed_rerun_preserves_approval() {
    for mode in 0..=2 {
        let (_dir, mut db) = setup(mode);
        let mut spec = request("b", "ohos");
        spec.targets.push(request("b", "ios").targets.remove(0));
        let runs = db.start_runs("multiple", &spec).unwrap();
        for row in runs.as_array().unwrap() {
            let id = row["run"].as_str().unwrap();
            let owner =
                serde_json::from_value(db.claim(&format!("c{id}"), id, "A").unwrap()).unwrap();
            db.task(&format!("s{id}"), &owner, complete()).unwrap();
            assert!(review(&mut db, id, true)["next"].is_null());
        }
        assert!(db.list_runs(None, false).unwrap().is_empty());
        let mut rerun = request("b", "ios");
        rerun.draft = true;
        rerun.revision = db.revision().unwrap();
        rerun.rerun = true;
        let id = start(&mut db, &rerun);
        let owner = own(&mut db, &id);
        db.task(
            "fail",
            &owner,
            Action::Submit(json!({"status":"failed","summary":"构建失败"})),
        )
        .unwrap();
        let node = &db.read().unwrap().project.flows[0].draft.nodes[0];
        assert_eq!(node.states[1], "done");
        assert!(matches!(&node.live[1],Some(PlanRef::Id(v)) if v=="b"));
        assert!(matches!(&node.live[0],Some(PlanRef::Id(v)) if v=="a"));
        assert_eq!(node.extra["acceptedRuns"]["ios"], runs[1]["run"]);
    }
}

#[test]
fn workflow_advances_after_review_and_invalidates_changed_upstream() {
    for mode in 0..=2 {
        let (_dir, mut db) = setup(mode);
        let mut spec = request("a", "ohos");
        spec.scope = devflow_core::Scope::Workflow;
        let id = start(&mut db, &spec);
        let owner = own(&mut db, &id);
        db.task("submit", &owner, complete()).unwrap();
        assert_eq!(db.list_runs(None, false).unwrap().len(), 1);
        let response = review(&mut db, &id, true);
        if mode == 0 {
            assert!(response["next"].is_null());
            continue;
        }
        let next = response["next"]["run"].as_str().unwrap();
        let child = db.run(next).unwrap();
        assert_eq!(child["node"], "check");
        assert_eq!(
            child["input"]["context"]["upstream"]["notes"]["acceptedRun"],
            id
        );
        let mut project = db.read().unwrap().project;
        project.flows[0].draft.nodes[0].plans[0].title = "新规格".into();
        db.save(3, project).unwrap();
        assert_eq!(db.run(next).unwrap()["status"], "stale");
    }
}

#[test]
fn fixed_session_survives_expiry_and_rejects_mismatched_session_updates() {
    let (dir, mut db) = setup(1);
    let mut spec = request("a", "ohos");
    let session = devflow_core::AgentSession {
        provider: "codex".into(),
        session_id: "9b3a6d4f-8851-458d-8aa8-40566aa3524f".into(),
        source: "cli".into(),
        cwd: dir.path().to_string_lossy().into_owned(),
        log_path: None,
        summary: None,
    };
    spec.execution = Some(devflow_core::Execution {
        mode: "manual".into(),
        provider: Some("codex".into()),
        session_policy: "fixed".into(),
        session_id: Some(session.session_id.clone()),
    });
    let id = start(&mut db, &spec);
    let seq = db.run(&id).unwrap()["sequence"].as_u64().unwrap();
    db.dispatch(
        &id,
        seq,
        &json!({"agent":"Codex","provider":"codex","mode":"manual","request":spec.execution}),
        None,
    )
    .unwrap();
    db.claim_with_session("first", &id, "Codex", Some(&session))
        .unwrap();
    let sql = Connection::open(dir.path().join("test.db")).unwrap();
    sql.execute("UPDATE runs SET lease_until=unixepoch()-1", [])
        .unwrap();
    assert!(db.claim("wrong", &id, "other").is_err());
    let owner: Ownership = serde_json::from_value(
        db.claim_with_session("second", &id, "Codex", Some(&session))
            .unwrap(),
    )
    .unwrap();
    let other = devflow_core::AgentSession {
        session_id: "9b3a6d4f-8851-458d-8aa8-40566aa3524e".into(),
        ..session
    };
    assert!(db.task("mismatch", &owner, Action::Session(other)).is_err());
    assert_eq!(
        db.task("submit", &owner, complete()).unwrap()["status"],
        "review"
    );
}

#[test]
fn desktop_actions_follow_workflow_status_and_platform_occupancy() {
    for mode in 0..=2 {
        let (_dir, mut db) = setup(mode);
        let query =
            |db: &Store, node: &str| db.execution_options("flow", 2, &[], Some(node)).unwrap();
        let ready = query(&db, "notes");
        assert_eq!(
            ready["ready"],
            db.workflow_status("flow", &[]).unwrap()["ready"]
        );
        assert_eq!(ready["suggested"].as_array().unwrap().len(), 2);
        assert_eq!(ready["actions"].as_array().unwrap().len(), 4);
        assert!(
            ready["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["plan"] == "b"
                    && item["candidate"] == true
                    && item["preferredAgent"] == "Codex")
        );
        assert_eq!(query(&db, "check")["actions"], json!([]));
        assert!(matches!(
            db.execution_options("flow", 1, &[], None),
            Err(Error::Conflict { actual: 2 })
        ));
        db.set_workflow_pause("hold", "flow", Some("暂停检查"))
            .unwrap();
        let paused = query(&db, "notes");
        assert_eq!(paused["pauseReason"], "暂停检查");
        for key in ["suggested", "actions", "ready"] {
            assert_eq!(paused[key], json!([]));
        }
        db.set_workflow_pause("go", "flow", None).unwrap();
        let run = start(&mut db, &request("a", "ios"));
        let occupied = query(&db, "notes");
        assert_eq!(occupied["ready"].as_array().unwrap().len(), 1);
        assert!(
            occupied["actions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["platform"] == "ohos")
        );
        let owner = own(&mut db, &run);
        db.task("done", &owner, complete()).unwrap();
        review(&mut db, &run, true);
        let after = db
            .execution_options(
                "flow",
                db.revision().unwrap(),
                &[devflow_core::Platform::Ios],
                Some("notes"),
            )
            .unwrap();
        assert_eq!(after["ready"][0]["node"], "check");
        assert_eq!(after["actions"][0]["plan"], "a");
        assert_eq!(after["actions"][0]["candidate"], false);
    }
}

fn swarm_workflow(mode: &str) -> (TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("swarm.db")).unwrap();
    let mut definition = json!({"name":"并行交付","mode":mode,"enhancement":"swarm","maxConcurrency":2,"maxPerProvider":1,
    "platforms":["ohos"],"roles":["开发"],"nodes":[
        {"key":"a","name":"入口","solution":"准备"},
        {"key":"b","name":"登录","solution":"登录","dependsOn":["a"]},
        {"key":"c","name":"首页","solution":"首页","dependsOn":["a"]},
        {"key":"d","name":"联调","solution":"联调","dependsOn":["b","c"]},
        {"key":"e","name":"文档","solution":"文档"},
        {"key":"f","name":"工具","solution":"工具"}
    ]});
    // These scheduler tests drive manual acceptance, even in auto mode.
    for node in definition["nodes"].as_array_mut().unwrap() {
        node["acceptance"] = json!(false);
    }
    let receipt = db
        .edit(
            0,
            "create",
            devflow_core::author::Edit::Generate(serde_json::from_value(definition).unwrap()),
            false,
        )
        .unwrap();
    let workflow = receipt["workflow"].as_str().unwrap().to_string();
    db.publish(&workflow, 1).unwrap();
    (dir, db, workflow)
}

#[test]
fn swarm_fanout_and_paused_join_share_one_instance_across_restarts() {
    let (dir, mut db, id) = swarm_workflow("semi");
    let options = db
        .execution_options(&id, db.revision().unwrap(), &[], None)
        .unwrap();
    assert_eq!(options["suggested"].as_array().unwrap().len(), 3);
    let begin = db.run_workflow("begin", &id, 1, false, &[], "").unwrap();
    assert_eq!(begin["runs"].as_array().unwrap().len(), 3);
    assert_eq!(
        begin,
        db.run_workflow("begin", &id, 1, false, &[], "").unwrap()
    );
    let fork = finish_scoped_run(&mut db, &begin["runs"][0]);
    assert_eq!(fork["additionalNext"].as_array().unwrap().len(), 1);
    assert_eq!(fork["next"]["instanceId"], begin["instanceId"]);
    let branches = [&fork["next"], &fork["additionalNext"][0]];
    for task in branches {
        let run = task["run"].as_str().unwrap();
        let owner = serde_json::from_value(db.claim(&format!("take-{run}"), run, "Codex").unwrap())
            .unwrap();
        db.task(&format!("done-{run}"), &owner, complete()).unwrap();
    }
    db.set_workflow_pause("hold", &id, Some("暂停")).unwrap();
    assert!(review(&mut db, branches[0]["run"].as_str().unwrap(), true)["next"].is_null());
    let last = branches[1]["run"].as_str().unwrap();
    let result = review(&mut db, last, true);
    assert!(result["pausedReason"].is_string());
    drop(db);
    let mut db = Store::open(&dir.path().join("swarm.db")).unwrap();
    let resumed = db.set_workflow_pause("resume", &id, None).unwrap();
    assert_eq!(resumed["resumed"].as_array().unwrap().len(), 1);
    assert_eq!(resumed, db.set_workflow_pause("resume", &id, None).unwrap());
    let join = &resumed["resumed"][0]["next"];
    assert_eq!(join["instanceId"], begin["instanceId"]);
    assert_eq!(
        db.run(join["run"].as_str().unwrap()).unwrap()["nodeName"],
        "联调"
    );
    let history = db
        .workflow_instances(&id, begin["instanceId"].as_str())
        .unwrap();
    assert_eq!(history["instances"][0]["runs"].as_array().unwrap().len(), 6);
    assert_eq!(history["instances"][0]["limits"]["maxPerProvider"], 1);
    assert_eq!(
        history["instances"][0]["counts"],
        json!({"accepted":3,"queued":3})
    );
    assert_eq!(
        history["instances"][0]["workflowPlatforms"],
        json!(["ohos"])
    );
}

#[test]
fn recovery_advice_requires_a_live_bound_coordinator_and_a_current_request() {
    use devflow_core::{AgentSession, Mailbox, SessionIdentity, author::Edit};
    for decision in ["resume", "stop", "cancel", "expire"] {
        let (dir, mut db, workflow) = swarm_workflow("auto");
        let start = db
            .run_workflow("start", &workflow, 1, false, &[], "")
            .unwrap();
        let run = start["runs"][0]["run"].as_str().unwrap();
        let owner = own(&mut db, run);
        let main = AgentSession {
            provider: "codex".into(),
            session_id: "094a3d4b-4c91-41fa-9739-1c3b272cb337".into(),
            source: "desktop".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            log_path: None,
            summary: None,
        };
        db.edit(
            db.revision().unwrap(),
            "bind",
            Edit::Agent {
                workflow: workflow.clone(),
                session: Some(main.clone()),
                config: None,
            },
            false,
        )
        .unwrap();
        db.swarm_host(&workflow, &main, 90).unwrap();
        let attempt = db
            .task(
                "ask",
                &owner,
                Action::Submit(json!({"status":"failed","summary":"device busy",
            "evidence":["log"],"recovery":{"askMain":true}})),
            )
            .unwrap();
        let message = attempt["recovery"]["requestId"].as_str().unwrap();
        let mailbox = Mailbox {
            workflow: workflow.clone(),
            agent: "main".into(),
        };
        let actor = SessionIdentity::from(main.session_id.as_str());
        assert!(
            db.acknowledge("spoof", &mailbox, message, Some("try"))
                .is_err()
        );
        assert!(
            db.acknowledge_as(
                "wrong",
                &mailbox,
                message,
                Some("try"),
                Some(&"other".into())
            )
            .is_err()
        );
        if decision == "cancel" {
            db.cancel_run("cancel", run).unwrap();
        } else if decision == "expire" {
            Connection::open(dir.path().join("swarm.db")).unwrap().execute(
                "UPDATE runs SET progress=json_set(progress,'$.recovery.deadline',0) WHERE id=?",[run]).unwrap();
        }
        let reply = (decision != "stop").then_some("switch simulator");
        let result = db.acknowledge_as("resolve", &mailbox, message, reply, Some(&actor));
        if matches!(decision, "cancel" | "expire") {
            assert!(matches!(result, Err(Error::LostLease)));
        } else {
            let receipt = result.unwrap();
            assert_eq!(receipt["resumed"], decision == "resume");
            assert_eq!(
                receipt,
                db.acknowledge_as("resolve", &mailbox, message, reply, Some(&actor))
                    .unwrap()
            );
            let row = db.run(run).unwrap();
            assert_eq!(
                row["progress"]["recovery"]["stage"],
                if decision == "resume" {
                    "recovering"
                } else {
                    "stopped"
                }
            );
            assert_eq!(row["attempt"], owner.attempt);
        }
    }
}

#[test]
fn wake_leases_fence_late_replies_and_preserve_new_mail() {
    use devflow_core::{AgentSession, SwarmControl, WakeReply, author::Edit};
    let (dir, mut db, id) = swarm_workflow("manual");
    let path = dir.path().join("swarm.db");
    let make_session = |name: &str| AgentSession {
        provider: "custom".into(),
        session_id: name.into(),
        source: "cli".into(),
        cwd: dir.path().to_str().unwrap().into(),
        log_path: None,
        summary: None,
    };
    let bind = |db: &mut Store, name: &str| {
        db.edit(
            db.revision().unwrap(),
            name,
            Edit::Agent {
                workflow: id.clone(),
                session: Some(make_session(name)),
                config: None,
            },
            false,
        )
        .unwrap();
    };
    let batch = db.run_workflow("start", &id, 1, false, &[], "").unwrap();
    let run = batch["runs"][0]["run"].as_str().unwrap();
    let owner = own(&mut db, run);
    let notify = |db: &mut Store, request: &str| {
        db.task(
            request,
            &owner,
            Action::Notify {
                kind: "decision".into(),
                note: request.into(),
                to_run: None,
            },
        )
        .unwrap()["message"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = notify(&mut db, "方案");
    assert_eq!(db.coordination(&id).unwrap()[0]["status"], "inbox");
    bind(&mut db, "original");
    let stale = db.claim_wake(&id, "", false).unwrap().unwrap();
    let mut other = Store::open(&path).unwrap();
    assert!(other.claim_wake(&id, "", true).unwrap().is_none());
    bind(&mut other, "changed");
    assert!(matches!(
        db.finish_wake(&stale, "迟到", &[], Some(make_session("invalid"))),
        Err(Error::LostLease)
    ));
    let interrupted = db.claim_wake(&id, "", false).unwrap().unwrap();
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE wake_state SET lease_until=0", [])
        .unwrap();
    let current = other.claim_wake(&id, "", false).unwrap().unwrap();
    assert_eq!(current.session.session_id, "changed");
    assert!(matches!(db.renew_wake(&interrupted), Err(Error::LostLease)));
    let new = notify(&mut db, "新请求");
    let reply = |id: String| WakeReply {
        id,
        text: "处理结论".into(),
    };
    assert!(
        other
            .finish_wake(
                &current,
                "无效",
                &[reply(first.clone()), reply(new.clone())],
                None
            )
            .is_err()
    );
    assert_eq!(db.coordination(&id).unwrap()[0]["pending"], 2);
    other
        .finish_wake(&current, "已处理", &[reply(first)], None)
        .unwrap();
    let next = db.claim_wake(&id, "", false).unwrap().unwrap();
    assert_eq!(next.messages.len(), 1);
    assert_eq!(next.messages[0]["id"], new);
    other
        .control_swarm("hold", &id, SwarmControl::Pause, None)
        .unwrap();
    assert!(db.claim_wake(&id, "", true).unwrap().is_none());
    other
        .control_swarm("resume", &id, SwarmControl::Resume, None)
        .unwrap();
    assert!(matches!(
        db.finish_wake(&next, "失效", &[], None),
        Err(Error::LostLease)
    ));
    assert_eq!(db.coordination(&id).unwrap()[0]["pending"], 1);
    db.control_swarm("cancel", &id, SwarmControl::Cancel, None)
        .unwrap();
    assert_eq!(db.coordination(&id).unwrap()[0]["pending"], 0);
}

#[test]
fn expired_supervisor_revokes_proxy_and_releases_capacity_after_v12_upgrade() {
    let (dir, mut db, id) = swarm_workflow("manual");
    let batch = db.run_workflow("begin", &id, 1, false, &[], "").unwrap();
    let lead = batch["runs"][0]["run"].as_str().unwrap();
    let child = batch["runs"][1]["run"].as_str().unwrap();
    let queue = batch["runs"][2]["run"].as_str().unwrap();
    drop(db);
    let path = dir.path().join("swarm.db");
    let sql = Connection::open(&path).unwrap();
    sql.execute_batch(
        "DROP TABLE agent_messages; DROP TABLE run_delegations; PRAGMA user_version=12;",
    )
    .unwrap();
    let mut db = Store::open(&path).unwrap();
    assert_eq!(
        sql.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))
            .unwrap(),
        20
    );
    let supervisor = devflow_core::AgentSession {
        provider: "custom".into(),
        session_id: "lead-session".into(),
        source: "cli".into(),
        cwd: dir.path().to_str().unwrap().into(),
        log_path: None,
        summary: None,
    };
    let parent = db
        .claim_with_session("lead", lead, "lead", Some(&supervisor))
        .unwrap();
    let mut spec = devflow_core::Delegation {
        run: child.into(),
        to: "layout".into(),
        source: "native".into(),
        mode: "manual".into(),
        provider: Some("codex".into()),
        via_parent: true,
        capabilities: vec![],
        parent: Some(serde_json::from_value(parent).unwrap()),
        replace: None,
        summary: None,
        next: None,
    };
    let assignment = db.delegate("assign", &spec).unwrap();
    let lease = db
        .claim_for("take", child, "lead", None, Some("layout"))
        .unwrap();
    let owner: Ownership = serde_json::from_value(lease).unwrap();
    db.task(
        "half",
        &owner,
        Action::Progress(json!({"summary":"已完成 3 项"})),
    )
    .unwrap();
    let question = db
        .task(
            "decision",
            &owner,
            Action::Notify {
                kind: "decision".into(),
                note: "确认范围".into(),
                to_run: None,
            },
        )
        .unwrap();
    assert_eq!(db.coordination(&id).unwrap()[1]["target"], lead);
    let turn = db.claim_wake(&id, lead, false).unwrap().unwrap();
    assert_eq!(turn.session, supervisor);
    assert_eq!(turn.messages[0]["recipient"], "lead");
    assert!(db.owns_run(child, &owner).unwrap());
    sql.execute(
        "UPDATE runs SET lease_until=unixepoch()-1 WHERE id=?",
        [lead],
    )
    .unwrap();
    assert!(!db.owns_run(child, &owner).unwrap());
    db.recover_supervisors().unwrap();
    assert!(matches!(
        db.finish_wake(&turn, "过期回复", &[], None),
        Err(Error::LostLease)
    ));
    assert_eq!(db.coordination(&id).unwrap()[0]["pending"], 1);
    assert!(matches!(
        db.task("late", &owner, complete()),
        Err(Error::LostLease)
    ));
    assert!(
        db.claim_for("stale", child, "lead", None, Some("layout"))
            .is_err()
    );
    let mailbox = devflow_core::Mailbox {
        workflow: id.clone(),
        agent: "main".into(),
    };
    let mail = db.inbox(&mailbox, None, 0, false, 20).unwrap();
    assert_eq!(mail["messages"][0]["id"], question["message"]["id"]);
    assert_eq!(mail["expired"].as_array().unwrap().len(), 2);
    let instances = db.workflow_instances(&id, None).unwrap();
    assert_eq!(instances["instances"][0]["counts"]["expired"], 2);
    assert_eq!(
        instances["instances"][0]["runs"][1]["delegation"]["parentInactive"],
        true
    );
    assert_eq!(db.run(child).unwrap()["delegation"]["parentInactive"], true);
    assert!(db.capacity_available(queue, "codex").unwrap());
    spec.parent = None;
    spec.replace = Some(assignment["delegation"]["id"].as_str().unwrap().into());
    spec.via_parent = false;
    spec.to = "replacement".into();
    let replaced = db.delegate("replace", &spec).unwrap();
    assert_eq!(replaced["handoff"]["summary"], "已完成 3 项");
    let lease = db.claim("new", child, "replacement").unwrap();
    assert_eq!(lease["generation"], 2);
    assert!(matches!(
        db.task("later", &owner, Action::Heartbeat),
        Err(Error::LostLease)
    ));
    assert!(
        db.inbox(&mailbox, Some(child), 0, false, 20).unwrap()["expired"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    spec.run = queue.into();
    spec.to = "watcher".into();
    spec.mode = "listener".into();
    spec.source = "independent".into();
    spec.replace = None;
    db.delegate("listen", &spec).unwrap();
    let mut config = listener_config();
    config.workflow = Some(id);
    config.agent = "watcher".into();
    let instance = db.start_listener("pool", config).unwrap().instance;
    db.poll_listener(&instance, 1).unwrap();
    assert_eq!(db.run(queue).unwrap()["status"], "queued");
    assert!(db.claim("wrong", queue, "watcher").is_err());
    db.task("done", &serde_json::from_value(lease).unwrap(), complete())
        .unwrap();
    db.poll_listener(&instance, 1).unwrap();
    let delivery = db
        .next_delivery("pool", &instance, "consumer", Some(queue))
        .unwrap()
        .unwrap();
    assert_eq!(delivery["delegation"]["agent"], "watcher");
    assert_eq!(delivery["agent"], "watcher@pool");
}

#[test]
fn swarm_listener_and_racing_claims_obey_the_same_provider_and_total_limits() {
    let (dir, mut db, id) = swarm_workflow("manual");
    let start = db.run_workflow("begin", &id, 1, false, &[], "").unwrap();
    let tasks = start["runs"].as_array().unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let workers: Vec<_> = tasks[..2]
        .iter()
        .map(|task| {
            let run = task["run"].as_str().unwrap().to_owned();
            let barrier = barrier.clone();
            let mut store = Store::open(&dir.path().join("swarm.db")).unwrap();
            std::thread::spawn(move || {
                barrier.wait();
                store.claim(&format!("take-{run}"), &run, "Codex@terminal")
            })
        })
        .collect();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    let winner = results.iter().position(Result::is_ok).unwrap();
    assert!(matches!(results[1 - winner], Err(Error::Capacity)));
    let mut config = listener_config();
    config.workflow = Some(id.clone());
    let listener = db.start_listener("watch", config).unwrap().instance;
    db.poll_listener(&listener, 1).unwrap();
    let other = tasks[1 - winner]["run"].as_str().unwrap();
    assert_eq!(db.run(other).unwrap()["status"], "queued");
    let claude = tasks[2]["run"].as_str().unwrap();
    db.claim("claude", claude, "Claude Code").unwrap();
    assert!(matches!(
        db.claim("full", other, "agy"),
        Err(Error::Capacity)
    ));
    let owner = serde_json::from_value(results[winner].as_ref().unwrap().clone()).unwrap();
    db.task("done", &owner, complete()).unwrap();
    db.poll_listener(&listener, 1).unwrap();
    assert_eq!(db.run(other).unwrap()["agent"], "Codex@watch");
    let accepted = review(&mut db, tasks[winner]["run"].as_str().unwrap(), true);
    assert!(accepted["next"].is_null());
}

#[test]
fn swarm_multiple_pause_cursors_replay_a_shared_successor_only_once() {
    let (_dir, mut db, id) = swarm_workflow("auto");
    let mut project = db.read().unwrap().project;
    let flow = &mut project.flows[0].draft;
    // Both branches also unlock their own tasks when accepted while paused.
    for (from, to) in [(1, 4), (2, 5)] {
        flow.edges
            .push([flow.nodes[from].id.clone(), flow.nodes[to].id.clone()]);
    }
    db.save(db.revision().unwrap(), project).unwrap();
    let begin = db
        .run_workflow("begin", &id, db.revision().unwrap(), true, &[], "")
        .unwrap();
    let fork = finish_scoped_run(&mut db, &begin["runs"][0]);
    let branches = [&fork["next"], &fork["additionalNext"][0]];
    for branch in branches {
        let run = branch["run"].as_str().unwrap();
        let owner = serde_json::from_value(db.claim(&format!("take-{run}"), run, "Codex").unwrap())
            .unwrap();
        db.task(&format!("submit-{run}"), &owner, complete())
            .unwrap();
    }
    db.set_workflow_pause("pause", &id, Some("稍后执行"))
        .unwrap();
    for branch in branches {
        let result = review(&mut db, branch["run"].as_str().unwrap(), true);
        assert!(result["pausedReason"].is_string());
    }
    let resumed = db.set_workflow_pause("resume", &id, None).unwrap();
    assert_eq!(resumed["resumed"].as_array().unwrap().len(), 3);
    let active = db.list_runs(Some(&id), false).unwrap();
    assert_eq!(active.len(), 3);
    assert_eq!(
        active
            .iter()
            .filter(|task| task["nodeName"] == "联调")
            .count(),
        1
    );
}

#[test]
fn swarm_single_stays_single_and_retry_keeps_the_instance() {
    let (_dir, mut db, id) = swarm_workflow("auto");
    let ready = db.workflow_status(&id, &[]).unwrap()["ready"][0].clone();
    let start: Start = serde_json::from_value(
        json!({"workflow":id,"scope":"single","revision":1,"targets":[ready]}),
    )
    .unwrap();
    let first = db.start_runs("single", &start).unwrap();
    db.cancel_run("cancel", first[0]["run"].as_str().unwrap())
        .unwrap();
    let again = db
        .retry_run("retry", first[0]["run"].as_str().unwrap(), None, "")
        .unwrap();
    assert_eq!(again["instanceId"], first[0]["instanceId"]);
    assert!(finish_scoped_run(&mut db, &again)["next"].is_null());
    assert_eq!(db.list_runs(Some(&id), true).unwrap().len(), 2);
}

fn scoped_workflow() -> (TempDir, Store, String, Value) {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("scoped.db")).unwrap();
    let definition = json!({
        "name":"跨仓开发","mode":"auto","platforms":["android","ios","web"],
        "roles":["开发","开发","跳过"],
        "nodes":[
            {"key":"web","name":"Web 页面","solution":"页面","targetRoles":{"web":"开发"}},
            {"key":"clients","name":"客户端","solution":"打开页面","dependsOn":["web"],
             "targetRoles":{"android":"开发","ios":"开发","web":"仅参考","shared":"仅参考"},
             "plans":[{"title":"候选","description":"替代实现"}]},
            {"key":"test","name":"验收","solution":"联调","dependsOn":["clients"],"targetRoles":{"web":"开发"}}
        ]
    });
    let receipt = db
        .edit(
            0,
            "create",
            devflow_core::author::Edit::Generate(serde_json::from_value(definition).unwrap()),
            false,
        )
        .unwrap();
    let workflow = receipt["workflow"].as_str().unwrap().to_string();
    let mut bindings = Vec::new();
    for platform in ["android", "ios", "web", "shared"] {
        let folder = dir.path().join(platform);
        std::fs::create_dir(&folder).unwrap();
        bindings.push(json!({"platform":platform,"directory":folder}));
    }
    let change = devflow_core::GroupChange::Update {
        id: db.read().unwrap().project.group_id,
        name: None,
        config: Some(json!({"platforms":["android","ios","web"],"bindings":bindings})),
    };
    db.change_group("bind", 1, change, false).unwrap();
    db.publish(&workflow, 2).unwrap();
    (dir, db, workflow, receipt["nodeIds"].clone())
}

fn finish_scoped_run(db: &mut Store, task: &Value) -> Value {
    let id = task["run"].as_str().unwrap();
    let owner =
        serde_json::from_value(db.claim(&format!("claim-{id}"), id, "Codex").unwrap()).unwrap();
    db.task(&format!("submit-{id}"), &owner, complete())
        .unwrap();
    review(db, id, true)
}

#[test]
fn deferred_swarm_child_starts_after_parent_unlocks_during_a_tree_pause() {
    use devflow_core::{ParentPlan, SwarmControl, author::Edit};
    let (_dir, mut db, id) = swarm_workflow("semi");
    let state = db.read().unwrap();
    let node = &state.project.flows[0].draft.nodes[1];
    let edit = Edit::Subflow {
        parent: ParentPlan {
            workflow: id.clone(),
            node: node.id.clone(),
            plan: node.plans[0].id.clone(),
        },
        definition: serde_json::from_value(
            json!({"nodes":[{"key":"login","name":"账号","solution":"登录"}]}),
        )
        .unwrap(),
    };
    let child = db.edit(state.revision, "attach", edit, false).unwrap();
    let child = child["workflow"].as_str().unwrap();
    let start = db
        .run_workflow("begin", &id, db.revision().unwrap(), true, &[], "")
        .unwrap();
    let origin = start["runs"][0]["run"].as_str().unwrap();
    let lease = serde_json::from_value(db.claim("take", origin, "Dev").unwrap()).unwrap();
    db.control_swarm("hold", &id, SwarmControl::Pause, None)
        .unwrap();
    db.task("submit", &lease, complete()).unwrap();
    assert!(review(&mut db, origin, true)["pausedReason"].is_string());
    assert!(db.list_runs(Some(child), true).unwrap().is_empty());
    db.control_swarm("resume", &id, SwarmControl::Resume, None)
        .unwrap();
    let children = db.list_runs(Some(child), false).unwrap();
    assert_eq!(children.len(), 1);
    let returned = finish_scoped_run(&mut db, &children[0]);
    assert_eq!(returned["next"]["node"], node.id);
    let accepted = finish_scoped_run(&mut db, &returned["next"]);
    assert!(accepted["next"].is_null());
    let runs = db.list_runs(Some(&id), false).unwrap();
    let other = runs.iter().find(|row| row["nodeName"] == "首页").unwrap();
    let join = finish_scoped_run(&mut db, other);
    assert_eq!(
        db.run(join["next"]["run"].as_str().unwrap()).unwrap()["nodeName"],
        "联调"
    );
}

#[test]
fn swarm_replanning_rechecks_accepted_dependencies_and_rejects_old_submissions() {
    use devflow_core::SwarmEdit;
    let (_dir, mut db, id) = swarm_workflow("semi");
    let start = db
        .run_workflow("begin", &id, db.revision().unwrap(), true, &[], "")
        .unwrap();
    let parent = start["runs"][0]["run"].as_str().unwrap();
    let owner = serde_json::from_value(db.claim("lease", parent, "Dev").unwrap()).unwrap();
    let graph = json!({"nodes":[
        {"key":"api","name":"接口","solution":"实现"},
        {"key":"ui","name":"界面","solution":"渲染","dependsOn":["api"]}
    ]});
    let split = db
        .plan_swarm(
            "split",
            &owner,
            db.revision().unwrap(),
            SwarmEdit::Split(serde_json::from_value(graph).unwrap()),
            false,
        )
        .unwrap();
    let child = split["workflow"].as_str().unwrap();
    let api = &split["runs"][0];
    let next = finish_scoped_run(&mut db, api);
    let old = next["next"]["run"].as_str().unwrap();
    let old_owner = serde_json::from_value(db.claim("old", old, "Dev").unwrap()).unwrap();
    let change = json!({"amend":{"operations":[
        {"AddNode":{"key":"schema","name":"数据结构","solution":"确定契约"}},
        {"Connect":["schema",api["node"]]}
    ]}});
    let coord = serde_json::from_value(split["coordination"].clone()).unwrap();
    let updated = db
        .plan_swarm(
            "adjust",
            &coord,
            db.revision().unwrap(),
            serde_json::from_value(change).unwrap(),
            false,
        )
        .unwrap();
    assert_eq!(updated["staleRuns"], json!([old]));
    assert!(matches!(
        db.task("late", &old_owner, complete()),
        Err(Error::Stale)
    ));
    let nodes = db.workflow_status(child, &[]).unwrap()["nodes"].take();
    let recheck = nodes
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["node"] == api["node"])
        .unwrap();
    assert_eq!(recheck["state"], "verify");
    assert_eq!(recheck["acceptedRun"], api["run"]);
    let schema = finish_scoped_run(&mut db, &updated["runs"][0]);
    assert_eq!(schema["next"]["node"], api["node"]);
    let again = finish_scoped_run(&mut db, &schema["next"]);
    assert_ne!(again["next"]["run"], old);
    let final_result = finish_scoped_run(&mut db, &again["next"]);
    assert_eq!(final_result["next"]["run"], parent);
    assert_eq!(db.list_runs(Some(child), true).unwrap().len(), 5);
}

#[test]
fn swarm_waits_recursively_and_integrates_once_after_resume() {
    use devflow_core::{ParentPlan, SwarmControl, author::Edit};
    let (dir, mut db, id) = swarm_workflow("semi");
    let attach = |db: &mut Store, workflow: &str, index: usize, name: &str| {
        let state = db.read().unwrap();
        let owner = &state
            .project
            .flows
            .iter()
            .find(|f| f.draft.id == workflow)
            .unwrap()
            .draft;
        let task = &owner.nodes[index];
        let edit = Edit::Subflow {
            parent: ParentPlan {
                workflow: workflow.into(),
                node: task.id.clone(),
                plan: task.plans[0].id.clone(),
            },
            definition: serde_json::from_value(json!({"name":name,"nodes":[
                {"key":"a","name":name,"solution":"实现","acceptance":false}
            ]}))
            .unwrap(),
        };
        db.edit(state.revision, name, edit, false).unwrap()["workflow"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let child = attach(&mut db, &id, 0, "子模块");
    let leaf = attach(&mut db, &child, 0, "底层");
    let revision = db.revision().unwrap();
    let options = db.execution_options(&id, revision, &[], None).unwrap();
    assert_eq!(options["suggested"][0]["startsSubflow"], child);
    assert_eq!(options["ready"].as_array().unwrap().len(), 2);
    let begin = db
        .run_workflow("begin", &id, revision, true, &[], "")
        .unwrap();
    let root = &begin["runs"][0];
    let branch = &root["children"][0];
    let target = &branch["children"][0];
    assert_eq!(root["status"], "waiting");
    assert_eq!(branch["waitingForSubflow"], leaf);
    let root_id = root["run"].as_str().unwrap();
    assert!(db.claim("early", root_id, "Codex").is_err());
    assert!(db.unblock_run("skip", root_id, "").is_err());
    let owner = db
        .claim("leaf", target["run"].as_str().unwrap(), "Codex")
        .unwrap();
    db.control_swarm("pause", &id, SwarmControl::Pause, None)
        .unwrap();
    db.task(
        "submit-leaf",
        &serde_json::from_value(owner).unwrap(),
        complete(),
    )
    .unwrap();
    let accepted = review(&mut db, target["run"].as_str().unwrap(), true);
    assert!(accepted["next"].is_null());
    drop(db);
    let mut db = Store::open(&dir.path().join("swarm.db")).unwrap();
    let resume = db
        .control_swarm("resume", &id, SwarmControl::Resume, None)
        .unwrap();
    assert_eq!(resume["resumed"].as_array().unwrap().len(), 1, "{resume}");
    assert_eq!(resume["resumed"][0]["next"]["run"], branch["run"]);
    assert_eq!(
        db.control_swarm("resume", &id, SwarmControl::Resume, None)
            .unwrap(),
        resume
    );
    let release = finish_scoped_run(&mut db, branch);
    assert_eq!(release["next"]["run"], root_id);
    assert_eq!(db.coordination(&child).unwrap()[0]["pending"], 0);
    assert_eq!(db.coordination(&id).unwrap()[0]["pending"], 0);
    assert_eq!(
        db.run_context(root_id).unwrap()["subflow"]["tasks"][0]["run"],
        branch["run"]
    );
    let downstream = finish_scoped_run(&mut db, root);
    assert_eq!(downstream["additionalNext"].as_array().unwrap().len(), 1);
    assert_eq!(db.list_runs(Some(&child), true).unwrap().len(), 1);
}

#[test]
fn subflow_acceptance_unlocks_a_single_parent_integration() {
    use devflow_core::{ParentPlan, author::Edit};
    let (_dir, mut db) = setup(0);
    let edit = Edit::Subflow {
        parent: ParentPlan {
            workflow: "flow".into(),
            node: "notes".into(),
            plan: "a".into(),
        },
        definition: serde_json::from_value(json!({"nodes":[
            {"key":"layout","name":"布局","solution":"实现布局"}
        ]}))
        .unwrap(),
    };
    let result = db.edit(2, "attach", edit, false).unwrap();
    let child = result["workflow"].as_str().unwrap();
    let parent = Start {
        draft: true,
        revision: 3,
        ..request("a", "ios")
    };
    assert!(db.start_runs("early", &parent).is_err());
    let start = db.run_workflow("child", child, 3, true, &[], "").unwrap();
    let runs = start["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let first = runs[0]["run"].as_str().unwrap();
    assert_eq!(
        db.run_context(first).unwrap()["ancestors"][0]["parent"]["node"],
        "notes"
    );
    finish_scoped_run(&mut db, &runs[0]);
    assert!(
        db.workflow_status("flow", &[]).unwrap()["ready"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    finish_scoped_run(&mut db, &runs[1]);
    let parent = Start {
        revision: db.revision().unwrap(),
        ..parent
    };
    let id = db.start_runs("integrate", &parent).unwrap()[0]["run"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        db.run_context(&id).unwrap()["subflow"]["tasks"][0]["summary"],
        "复验完成"
    );
    assert_eq!(
        db.run_context(&id).unwrap()["subflow"]["tasks"][0]["files"][0]["lines"],
        "2-4,7"
    );
    assert_eq!(
        db.run_context(&id).unwrap()["subflow"]["tasks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        db.desktop_edit(
            parent.revision,
            "delete-parent",
            Edit::Delete {
                workflow: "flow".into()
            }
        )
        .is_err()
    );
    assert_eq!(
        db.workflow_tree("flow").unwrap()["workflow"]["children"][0]["id"],
        child
    );
    finish_scoped_run(&mut db, &json!({"run":id}));
    assert_eq!(
        db.workflow_status("flow", &[]).unwrap()["nodes"][0]["status"],
        "done"
    );
    let mut second = parent;
    second.revision = db.revision().unwrap();
    second.workflow = child.to_owned();
    second.rerun = true;
    second.targets[0] = serde_json::from_value(runs[0].clone()).unwrap();
    let rerun = db.start_runs("repeat-child", &second).unwrap();
    finish_scoped_run(&mut db, &rerun[0]);
    assert_eq!(
        db.workflow_status("flow", &[]).unwrap()["nodes"][0]["state"],
        "verify"
    );
    db.desktop_edit(
        db.revision().unwrap(),
        "delete-after",
        Edit::Delete {
            workflow: "flow".into(),
        },
    )
    .unwrap();
    assert!(db.read().unwrap().project.flows.is_empty());
}

#[test]
fn nested_subflows_follow_platform_switches_and_pin_the_entire_release() {
    use devflow_core::{ParentPlan, author::Edit};
    let (_dir, mut db) = setup(0);
    let mut parent = ParentPlan {
        workflow: "flow".into(),
        node: "notes".into(),
        plan: "a".into(),
    };
    let mut ids = Vec::new();
    for key in ["first", "second"] {
        let definition = serde_json::from_value(json!({"nodes":[
            {"key":"part","name":"组件","solution":"实现组件"}
        ]}))
        .unwrap();
        let result = db
            .edit(
                db.revision().unwrap(),
                key,
                Edit::Subflow { parent, definition },
                false,
            )
            .unwrap();
        let state = db.read().unwrap();
        let graph = &state.project.flows.last().unwrap().draft;
        assert_eq!(result["workflow"], graph.id);
        ids.push(graph.id.clone());
        parent = ParentPlan {
            workflow: graph.id.clone(),
            node: graph.nodes[0].id.clone(),
            plan: graph.nodes[0].plans[0].id.clone(),
        };
    }
    let switch = Start {
        draft: true,
        revision: db.revision().unwrap(),
        ..request("b", "ios")
    };
    let candidate = db.start_runs("switch", &switch).unwrap();
    finish_scoped_run(&mut db, &candidate[0]);
    let mut leaf = Value::Null;
    for id in ids.iter().rev() {
        let status = db.workflow_status(id, &[]).unwrap();
        assert_eq!(status["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(status["ready"][0]["platform"], "ohos");
        let started = db
            .run_workflow(id, id, db.revision().unwrap(), true, &[], "")
            .unwrap();
        let task = &started["runs"][0];
        if id == &ids[1] {
            leaf = task.clone();
            assert_eq!(
                db.run_context(task["run"].as_str().unwrap()).unwrap()["ancestors"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
        }
        finish_scoped_run(&mut db, task);
    }
    let published = db.publish("flow", db.revision().unwrap()).unwrap();
    let root = Start {
        revision: published.snapshot.body.published.into(),
        ..request("a", "ohos")
    };
    let repeat = Start {
        draft: true,
        rerun: true,
        revision: db.revision().unwrap(),
        workflow: ids[1].clone(),
        targets: vec![serde_json::from_value(leaf).unwrap()],
        ..request("a", "ohos")
    };
    let recheck = db.start_runs("recheck", &repeat).unwrap();
    assert!(matches!(
        db.start_runs("busy", &root),
        Err(Error::Invalid(_))
    ));
    finish_scoped_run(&mut db, &recheck[0]);
    let rerun = db
        .run_workflow(
            "integrate-child",
            &ids[0],
            db.revision().unwrap(),
            true,
            &[],
            "",
        )
        .unwrap();
    finish_scoped_run(&mut db, &rerun["runs"][0]);
    let mut state = db.read().unwrap();
    state.project.flows[2].draft.name = "改名".into();
    db.save(state.revision, state.project).unwrap();
    assert!(matches!(
        db.start_runs("old-release", &root),
        Err(Error::Stale)
    ));
    let new_release = db.publish("flow", db.revision().unwrap()).unwrap();
    let mut state = db.read().unwrap();
    state.project.flows[2].draft.category_id = Some("ungrouped".into());
    state.project.flows[2].draft.split_rule = Some("按接口拆分".into());
    db.save(state.revision, state.project).unwrap();
    let root = Start {
        revision: new_release.snapshot.body.published.into(),
        ..root
    };
    assert!(db.start_runs("new-release", &root).is_ok());
}

#[test]
fn swarm_cross_platform_fanout_respects_selected_scope_and_shared_instance() {
    for restricted in [true, false] {
        let (_dir, mut db, id, ids) = scoped_workflow();
        let mut project = db.read().unwrap().project;
        project.flows[0].draft.enhancement = devflow_core::Enhancement::Swarm;
        let rev = db.save(db.revision().unwrap(), project).unwrap();
        let platforms = if restricted {
            vec!["web".parse().unwrap(), devflow_core::Platform::Android]
        } else {
            vec![]
        };
        let start = db
            .run_workflow("start", &id, rev, true, &platforms, "")
            .unwrap();
        let fork = finish_scoped_run(&mut db, &start["runs"][0]);
        assert_eq!(fork["next"]["platform"], "android");
        assert_eq!(fork["next"]["instanceId"], start["instanceId"]);
        assert!(finish_scoped_run(&mut db, &fork["next"])["next"].is_null());
        if restricted {
            assert!(fork["additionalNext"].is_null());
            assert!(db.list_runs(Some(&id), false).unwrap().is_empty());
        } else {
            let join = finish_scoped_run(&mut db, &fork["additionalNext"][0]);
            assert_eq!(join["next"]["node"], ids["test"]);
            assert_eq!(join["next"]["instanceId"], start["instanceId"]);
        }
    }
}

#[test]
fn scoped_workflow_fans_out_and_waits_for_both_clients() {
    let (_dir, mut db, id, ids) = scoped_workflow();
    let status = db.workflow_status(&id, &[]).unwrap();
    assert_eq!(status["nodes"].as_array().unwrap().len(), 4);
    assert_eq!(status["ready"].as_array().unwrap().len(), 1);
    assert_eq!(status["ready"][0]["platform"], "web");
    let graph = db.read().unwrap().project.flows.remove(0).draft;
    assert_eq!(graph.nodes[1].plans[1].targets, vec![0, 1]);
    let mut wrong = request(&graph.nodes[0].plans[0].id, "android");
    wrong.workflow = id.clone();
    wrong.targets[0].node = ids["web"].as_str().unwrap().to_owned();
    assert!(db.start_runs("wrong", &wrong).is_err());
    let start = db.run_workflow("start", &id, 1, false, &[], "").unwrap();
    let web = &start["runs"][0];
    let input = &db.run(web["run"].as_str().unwrap()).unwrap()["input"];
    assert_eq!(
        input["context"]["development"]["bindings"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(input["context"]["roles"], json!(["跳过", "跳过", "开发"]));
    let children = finish_scoped_run(&mut db, web);
    let android = &children["next"];
    let ios = &children["additionalNext"][0];
    assert_eq!(android["platform"], "android");
    assert_eq!(ios["platform"], "ios");
    let android_id = android["run"].as_str().unwrap();
    let input = &db.run(android_id).unwrap()["input"]["context"];
    let bindings = input["development"]["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 3);
    assert_eq!(bindings[0]["platform"], "android");
    assert_eq!(bindings[1]["platform"], "web");
    assert_eq!(bindings[2]["platform"], "shared");
    assert!(bindings[1..].iter().all(|b| b["role"] == "仅参考"));
    assert_eq!(
        db.run_context(android_id).unwrap()["upstream"][0]["run"],
        web["run"]
    );
    let first = finish_scoped_run(&mut db, ios);
    assert!(first["next"].is_null());
    assert!(
        db.workflow_status(&id, &[]).unwrap()["ready"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let result = finish_scoped_run(&mut db, android);
    let end = &result["next"];
    assert_eq!(end["node"], ids["test"]);
    let parents = db.run_context(end["run"].as_str().unwrap()).unwrap()["upstream"].clone();
    assert_eq!(parents.as_array().unwrap().len(), 3);
    assert!(
        parents
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["run"].is_string())
    );
    finish_scoped_run(&mut db, end);
    assert_eq!(db.workflow_status(&id, &[]).unwrap()["complete"], true);
    let mut rerun = wrong;
    rerun.revision = db.revision().unwrap();
    rerun.draft = true;
    rerun.rerun = true;
    rerun.targets[0].platform = "web".parse().unwrap();
    let restarted = db.start_runs("rerun", &rerun).unwrap();
    let decision = finish_scoped_run(&mut db, &restarted[0]);
    assert_eq!(
        decision["verifyNodes"],
        json!([ids["clients"], ids["test"]])
    );
    assert!(decision["next"].is_null());
    let after = db.read().unwrap().project.flows.remove(0).draft;
    assert_eq!(after.nodes[1].states, ["verify", "verify", "ready"]);
    assert_eq!(after.nodes[2].states, ["ready", "ready", "verify"]);
}

#[test]
fn node_role_edits_are_validated_reversible_and_respect_run_filters() {
    let (_dir, mut db, id, ids) = scoped_workflow();
    let web = "web".parse().unwrap();
    let start = db.run_workflow("start", &id, 1, false, &[web], "").unwrap();
    let result = finish_scoped_run(&mut db, &start["runs"][0]);
    assert!(result["next"].is_null());
    let edit = |roles: Value| {
        serde_json::from_value(json!({"Modify":{"workflow":id,
        "change":{"UpdateNode":{"node":ids["clients"],"fields":{"targetRoles":roles}}}}}))
        .unwrap()
    };
    let rev = db.revision().unwrap();
    for roles in [
        json!({"other":"开发"}),
        json!({"shared":"开发"}),
        json!({"web":"仅参考"}),
        json!({"ios":"未知"}),
    ] {
        assert!(db.edit(rev, "invalid", edit(roles), false).is_err());
    }
    let open = db.run_workflow("second", &id, rev, true, &[], "").unwrap();
    let changed = db.edit(rev, "inherit", edit(json!({})), true).unwrap();
    assert_eq!(changed["staleRuns"].as_array().unwrap().len(), 2);
    assert!(
        db.read().unwrap().project.flows[0].draft.nodes[1]
            .target_roles
            .is_some()
    );
    db.edit(rev, "inherit", edit(json!({})), false).unwrap();
    assert!(
        db.read().unwrap().project.flows[0].draft.nodes[1]
            .target_roles
            .is_none()
    );
    for task in open["runs"].as_array().unwrap() {
        assert_eq!(
            db.run(task["run"].as_str().unwrap()).unwrap()["status"],
            "stale"
        );
    }
}

#[test]
fn selected_directories_limit_bindings_and_preferred_agent() {
    let (dir, mut db, id, ids) = scoped_workflow();
    let folder = dir.path().join("admin");
    std::fs::create_dir(&folder).unwrap();
    let group = db.read().unwrap().project.group_id;
    let change = devflow_core::GroupChange::Update {
        id: group.clone(),
        name: None,
        config: Some(json!({"bindings":[
            {"platform":"web","directory":dir.path().join("web"),"agent":"Front"},
            {"platform":"web","directory":folder,"agent":"Admin"},
            {"platform":"shared","directory":dir.path().join("shared")}
        ]})),
    };
    db.change_group("add", 3, change, false).unwrap();
    let directory = db.read().unwrap().config.bindings[1].directory.clone();
    let edit=serde_json::from_value(json!({"Modify":{"workflow":id,
        "change":{"UpdateNode":{"node":ids["web"],"fields":{"targetDirectories":{"web":[directory]}}}}}})).unwrap();
    db.edit(4, "restrict", edit, false).unwrap();
    let result = db.run_workflow("selected", &id, 5, true, &[], "").unwrap();
    let job = result["runs"][0]["run"].as_str().unwrap();
    let context = &db.run(job).unwrap()["input"]["context"];
    assert_eq!(context["agent"], "Admin");
    assert_eq!(
        context["development"]["bindings"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        context["development"]["bindings"][0]["directory"],
        json!(directory)
    );
    db.change_group(
        "remove",
        5,
        devflow_core::GroupChange::Update {
            id: group,
            name: None,
            config: Some(
                json!({"bindings":[{"platform":"web","directory":dir.path().join("web")}]}),
            ),
        },
        false,
    )
    .unwrap();
    assert_eq!(db.run(job).unwrap()["status"], "stale");
    assert!(
        db.run_workflow("wrong-directory", &id, 6, true, &[], "")
            .is_err()
    );
    assert_eq!(
        db.workflow_doctor(&id).unwrap()["issues"][0]["node"],
        ids["web"]
    );
}

#[test]
fn deleting_a_workflow_fences_active_runs_and_removes_only_its_history() {
    let (dir, mut db) = setup(2);
    let mut project = db.read().unwrap().project;
    let mut keep = devflow_core::Workflow {
        draft: project.flows[0].draft.clone(),
        snapshots: vec![],
        main_agent: None,
    };
    keep.draft.id = "keep".into();
    keep.draft.name = "其他工作流".into();
    keep.draft.published = 0;
    for node in &mut keep.draft.nodes {
        if let Some(plan) = node.plans.first_mut() {
            plan.screenshot = Some(1);
        }
    }
    project.images.push("data:image/png;base64,Ag==".into());
    project.flows.push(keep);
    db.save(2, project).unwrap();
    db.begin_message("flow", "turn", 3).unwrap();
    let listener = db.start_listener("only", listener_config()).unwrap();
    let mut spec = request("a", "ohos");
    spec.scope = devflow_core::Scope::Workflow;
    let run = start(&mut db, &spec);
    let delete = || devflow_core::author::Edit::Delete {
        workflow: "flow".into(),
    };
    assert!(db.desktop_edit(3, "remove", delete()).is_err());
    let owner = own(&mut db, &run);
    assert!(db.desktop_edit(3, "remove", delete()).is_err());
    db.task("submit", &owner, complete()).unwrap();
    assert!(db.desktop_edit(3, "remove", delete()).is_err());
    db.cancel_run("cancel", &run).unwrap();
    assert!(db.desktop_edit(2, "remove", delete()).is_err());
    assert!(db.release("flow", None).is_ok());
    let result = db.desktop_edit(3, "remove", delete()).unwrap();
    assert_eq!(db.desktop_edit(3, "remove", delete()).unwrap(), result);
    assert_eq!(result["revision"], 4);
    assert!(!db.poll_listener(&listener.instance, 1).unwrap());
    drop(db);

    let db = Store::open(&dir.path().join("test.db")).unwrap();
    assert!(db.run(&run).is_err());
    assert!(db.release("flow", None).is_err());
    assert!(!db.message_pending("flow", "turn").unwrap());
    let project = db.read().unwrap().project;
    assert_eq!(project.flows.len(), 1);
    assert_eq!(project.flows[0].draft.id, "keep");
    assert_eq!(project.flows[0].draft.nodes[0].plans[0].screenshot, Some(0));
    assert_eq!(project.images, ["data:image/png;base64,Ag=="]);
    let sql = Connection::open(dir.path().join("test.db")).unwrap();
    assert!(
        !sql.prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
    assert!(
        !sql.prepare("SELECT 1 FROM run_schedules")
            .unwrap()
            .exists([])
            .unwrap()
    );
}

fn parallel_assistance() -> (TempDir, Store, String, &'static str) {
    use devflow_core::{AgentSession, author::Edit};
    let (dir, mut db, workflow, _) = scoped_workflow();
    let thread = "094a3d4b-4c91-41fa-9739-1c3b272cb337";
    db.edit(
        3,
        "main",
        Edit::Agent {
            workflow: workflow.clone(),
            session: Some(AgentSession {
                provider: "codex".into(),
                source: "desktop".into(),
                session_id: thread.into(),
                cwd: dir.path().to_string_lossy().into_owned(),
                log_path: None,
                summary: None,
            }),
            config: None,
        },
        false,
    )
    .unwrap();
    let start = db
        .run_workflow("start", &workflow, 4, true, &[], "")
        .unwrap();
    let jobs = finish_scoped_run(&mut db, &start["runs"][0]);
    let path = dir.path().join("scoped.db");
    let sql = Connection::open(&path).unwrap();
    for (id, job) in [
        ("first", &jobs["next"]),
        ("second", &jobs["additionalNext"][0]),
    ] {
        let run = job["run"].as_str().unwrap();
        let owner = serde_json::from_value(db.claim(&format!("claim-{id}"), run, "Codex").unwrap())
            .unwrap();
        let request = serde_json::from_value(json!({
            "operation":"browser_test","reason":"EPERM","checkpoint":"built","command":["test"]
        }))
        .unwrap();
        db.request_assistance(id, run, &owner, request).unwrap();
        // Simulate the durable wait marker from the CLI worker.
        sql.execute("UPDATE session_requests SET payload=json_set(payload,'$.awaitingSupervisor',json('true')) WHERE id=?",[id]).unwrap();
    }
    (dir, db, workflow, thread)
}

#[test]
fn foreground_recovery_enforces_the_limit_and_ends_on_explicit_stop() {
    use devflow_core::AssistanceAction::*;
    let (_dir, mut db, _, thread) = parallel_assistance();
    let main = thread.into();
    db.session_claim("first", thread, None).unwrap();
    db.decide_assistance(
        "first",
        Some(&main),
        Approve {
            note: "test".into(),
        },
    )
    .unwrap();
    db.decide_assistance("first", Some(&main), Claim).unwrap();
    let retry = |strategy: &str| Submit {
        report: json!({"status":"failed","evidence":["trace"],"summary":"IME unavailable",
        "recovery":{"strategy":strategy}}),
    };
    for strategy in ["focus field", "change IME"] {
        let item = db
            .decide_assistance("first", Some(&main), retry(strategy))
            .unwrap();
        assert_eq!(item["status"], "assisting");
    }
    assert!(
        db.decide_assistance("first", Some(&main), retry("extra retry"))
            .is_err()
    );
    let stopped = db
        .decide_assistance(
            "first",
            Some(&main),
            Submit {
                report: json!({"status":"failed",
        "summary":"user input needed","recoverable":false,"evidence":["trace"]}),
            },
        )
        .unwrap();
    assert_eq!(stopped["status"], "failed");
    assert!(stopped["result"]["resumeDevelopment"].is_null());
}

#[test]
fn desktop_batch_requires_live_user_tickets_and_commits_all_decisions_together() {
    use devflow_core::{AssistanceAction::*, SessionIdentity};
    let (dir, mut db, workflow, thread) = parallel_assistance();
    let actor = SessionIdentity::from(thread);
    let ids = ["first".to_owned(), "second".to_owned()];
    let approve = || Approve {
        note: "用户核对后批准".into(),
    };
    for id in &ids {
        db.session_claim(id, thread, None).unwrap();
        db.decide_assistance(
            id,
            Some(&actor),
            Escalate {
                note: "需要审批".into(),
            },
        )
        .unwrap();
    }
    assert!(
        db.decide_assistance_batch("other", &ids, approve())
            .is_err()
    );
    assert!(
        db.decide_assistance_batch(&workflow, &["first".into(), "first".into()], approve())
            .is_err()
    );
    let path = dir.path().join("scoped.db");
    let sql = Connection::open(&path).unwrap();
    let mut monitor = devflow_core::ActivityMonitor::open(&path).unwrap();
    let set_expiry = |seconds: i64| {
        sql.execute("UPDATE session_requests SET payload=json_set(payload,'$.deadline',unixepoch()+?) WHERE id='second'",[seconds]).unwrap();
    };
    set_expiry(-1);
    assert!(
        db.decide_assistance_batch(&workflow, &ids, approve())
            .is_err()
    );
    assert_eq!(db.session_status("first").unwrap()["status"], "user");
    let snapshot = monitor.poll(true).unwrap().unwrap();
    let tasks = snapshot["flows"][0]["tasks"].as_array().unwrap();
    assert_eq!(
        tasks.iter().filter(|t| t["stage"] == "permission").count(),
        1
    );
    set_expiry(600);
    let receipts = db
        .decide_assistance_batch(&workflow, &ids, approve())
        .unwrap();
    assert_eq!(receipts.len(), 2);
    assert!(
        receipts
            .iter()
            .all(|r| r["status"] == "created" && r["payload"]["decision"]["source"] == "user")
    );
    assert!(
        db.decide_assistance_batch(&workflow, &ids, approve())
            .is_err()
    );
    db.session_claim("first", thread, None).unwrap();
    db.session_claim("second", thread, None).unwrap();
    db.decide_assistance("first", Some(&actor), Claim).unwrap();
    assert!(db.decide_assistance("second", Some(&actor), Claim).is_err());
}

#[test]
fn parallel_assistance_coalesces_wakes_without_combining_decisions() {
    use devflow_core::{AssistanceAction::*, SessionIdentity};
    let (dir, mut db, _, thread) = parallel_assistance();
    let path = dir.path().join("scoped.db");
    let sql = Connection::open(&path).unwrap();
    let actor = SessionIdentity::from(thread);
    assert!(db.start_delivery("first", &json!({})).unwrap());
    assert!(!db.start_delivery("second", &json!({})).unwrap());
    assert_eq!(
        db.session_status("second").unwrap()["delivery"]["batched"],
        true
    );
    assert_eq!(
        db.session_inbox_for(Some(&actor))
            .unwrap()
            .iter()
            .filter(|s| s["kind"] == "permission")
            .count(),
        2
    );
    db.session_claim("first", thread, None).unwrap();
    db.decide_assistance(
        "first",
        Some(&actor),
        Approve {
            note: "本次验证".into(),
        },
    )
    .unwrap();
    db.decide_assistance("first", Some(&actor), Claim).unwrap();
    sql.execute(
        "UPDATE session_requests SET updated=unixepoch()-150 WHERE id='first'",
        [],
    )
    .unwrap();
    assert!(!db.start_delivery("second", &json!({})).unwrap());
    let mut monitor = devflow_core::ActivityMonitor::open(&path).unwrap();
    let snapshot = monitor.poll(true).unwrap().unwrap();
    let tasks = snapshot["flows"][0]["tasks"].as_array().unwrap();
    assert!(tasks.iter().any(|t| t["stage"] == "assisting"));
    assert!(tasks.iter().all(|t| t["stage"] != "permission"));
    db.decide_assistance(
        "first",
        Some(&actor),
        Submit {
            report: json!({
        "status":"completed","summary":"通过","evidence":["tested"]}),
        },
    )
    .unwrap();
    assert!(db.start_delivery("second", &json!({})).unwrap());
    assert!(!db.start_delivery("second", &json!({})).unwrap());
    let second = db.session_claim("second", thread, None).unwrap();
    assert!(second["payload"]["decision"].is_null());
    db.decide_assistance(
        "second",
        Some(&actor),
        Escalate {
            note: "用户裁定".into(),
        },
    )
    .unwrap();
    let snapshot = monitor.poll(true).unwrap().unwrap();
    assert_eq!(
        snapshot["flows"][0]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["stage"] == "permission")
            .count(),
        1
    );
}

#[test]
fn assistance_is_bound_to_the_checkout_and_separate_from_independent_review() {
    use devflow_core::{AgentSession, AssistanceAction::*, SessionIdentity, author::Edit};
    let (dir, mut db, workflow, ids) = scoped_workflow();
    let main = AgentSession {
        provider: "codex".into(),
        source: "desktop".into(),
        session_id: "094a3d4b-4c91-41fa-9739-1c3b272cb337".into(),
        cwd: dir.path().to_string_lossy().into_owned(),
        log_path: None,
        summary: None,
    };
    let actor = SessionIdentity::from(main.session_id.as_str());
    db.edit(
        3,
        "bind-main",
        Edit::Agent {
            workflow: workflow.clone(),
            session: Some(main.clone()),
            config: Some(serde_json::from_value(json!({"assistance":{"remember":true}})).unwrap()),
        },
        false,
    )
    .unwrap();
    let edit=serde_json::from_value(json!({"Modify":{"workflow":workflow,
        "change":{"UpdateNode":{"node":ids["web"],"fields":{"checks":["浏览器"],"acceptance":{"mode":"agent","reviewer":"Codex"}}}}}})).unwrap();
    db.edit(4, "independent", edit, false).unwrap();
    let jobs = db
        .run_workflow("start", &workflow, 5, true, &[], "")
        .unwrap();
    let run = jobs["runs"][0]["run"].as_str().unwrap();
    let owner = own(&mut db, run);
    let request = |command: &str, folder: &str| {
        serde_json::from_value(json!({
        "operation":"browser_test","reason":"EPERM","checkpoint":"已编译","command":[command],
        "workingDirectory":dir.path().join(folder).canonicalize().unwrap()}))
        .unwrap()
    };
    assert!(
        db.request_assistance("wrong", run, &owner, request("test", "ios"))
            .is_err()
    );
    assert!(
        db.request_assistance("secret", run, &owner, request("--password=invalid", "web"))
            .is_err()
    );
    db.request_assistance("test", run, &owner, request("test", "web"))
        .unwrap();
    assert!(db.task("early", &owner, complete()).is_err());
    db.task("heartbeat", &owner, Action::Heartbeat).unwrap();
    db.session_claim("test", &*main.session_id, None).unwrap();
    db.decide_assistance(
        "test",
        Some(&actor),
        Approve {
            note: "核对页面".into(),
        },
    )
    .unwrap();
    db.decide_assistance("test", Some(&actor), Claim).unwrap();
    let report = json!({"status":"completed","summary":"已检查","evidence":["通过"]});
    db.decide_assistance("test", Some(&actor), Submit { report })
        .unwrap();
    let repeat = db
        .request_assistance("repeat", run, &owner, request("test", "web"))
        .unwrap();
    assert_eq!(repeat["payload"]["decision"]["action"], "approve");
    let sql = Connection::open(dir.path().join("scoped.db")).unwrap();
    sql.execute(
        "UPDATE session_requests SET payload=json_set(payload,'$.deadline',0) WHERE id='repeat'",
        [],
    )
    .unwrap();
    db.expire_assistance().unwrap();
    assert_eq!(db.session_status("repeat").unwrap()["status"], "expired");
    assert!(db.session_claim("repeat", &*main.session_id, None).is_err());
    let different = db
        .request_assistance("different", run, &owner, request("other", "web"))
        .unwrap();
    assert!(different["payload"]["decision"].is_null());
    db.session_claim("different", &*main.session_id, None)
        .unwrap();
    db.decide_assistance(
        "different",
        Some(&actor),
        Background {
            note: "按原权限继续".into(),
        },
    )
    .unwrap();
    db.task("submit", &owner, complete()).unwrap();
    assert_eq!(db.run(run).unwrap()["phase"], "verify");
    assert!(
        db.claim_with_session("cannot-verify", run, "Codex", Some(&main))
            .is_err()
    );
    let independent = AgentSession {
        session_id: "a1fb024e-09ef-4cd7-a6fe-d8306e67df96".into(),
        ..main
    };
    let verifier = serde_json::from_value(
        db.claim_with_session("verify", run, "Codex", Some(&independent))
            .unwrap(),
    )
    .unwrap();
    assert!(
        db.request_assistance("conflict", run, &verifier, request("test", "web"))
            .is_err()
    );
}

#[test]
fn workflow_grants_require_success_and_match_across_runs_until_revoked() {
    use devflow_core::{AgentSession, AssistanceAction::*, SessionIdentity, author::Edit};
    let (dir, mut db, workflow, _) = scoped_workflow();
    let thread = "094a3d4b-4c91-41fa-9739-1c3b272cb337";
    let actor = SessionIdentity::from(thread);
    let main = AgentSession {
        provider: "codex".into(),
        source: "desktop".into(),
        session_id: thread.into(),
        cwd: dir.path().to_string_lossy().into_owned(),
        log_path: None,
        summary: None,
    };
    db.edit(
        3,
        "lead",
        Edit::Agent {
            workflow: workflow.clone(),
            session: Some(main),
            config: None,
        },
        false,
    )
    .unwrap();
    let jobs = db
        .run_workflow("start", &workflow, 4, true, &[], "")
        .unwrap();
    let run = jobs["runs"][0]["run"].as_str().unwrap();
    let owner = own(&mut db, run);
    let request = |arg: &str, folder: &str, scope: &str| {
        serde_json::from_value(json!({
        "operation":"dependency_install","reason":"EPERM","checkpoint":"已检查","command":["tool",arg],
        "networkScope":scope,"workingDirectory":dir.path().join(folder).canonicalize().unwrap()
    })).unwrap()
    };
    db.request_assistance(
        "grant",
        run,
        &owner,
        request("install", "web", "dependencies"),
    )
    .unwrap();
    db.session_claim("grant", thread, None).unwrap();
    let remember = || ApproveWorkflow {
        note: "已核实命令".into(),
    };
    assert!(
        db.decide_assistance("grant", Some(&actor), remember())
            .is_err()
    );
    db.decide_assistance("grant", None, remember()).unwrap();
    db.session_claim("grant", thread, None).unwrap();
    db.decide_assistance("grant", Some(&actor), Claim).unwrap();
    assert!(db.assistance_grants(&workflow).unwrap().is_empty());
    let done = |arg: &str| Submit {
        report: json!({"status":"completed","summary":"完成",
        "executedCommand":["tool",arg],"networkUsed":true,"evidence":["已核实"]}),
    };
    assert!(
        db.decide_assistance("grant", Some(&actor), done("changed"))
            .is_err()
    );
    db.decide_assistance("grant", Some(&actor), done("install"))
        .unwrap();
    assert_eq!(db.assistance_grants(&workflow).unwrap().len(), 1);
    db.task("submit", &owner, complete()).unwrap();
    let clients = review(&mut db, run, true);
    finish_scoped_run(&mut db, &clients["next"]);
    let last = finish_scoped_run(&mut db, &clients["additionalNext"][0]);
    let run = last["next"]["run"].as_str().unwrap();
    let owner = serde_json::from_value(db.claim("last", run, "Codex").unwrap()).unwrap();
    std::fs::create_dir(dir.path().join("web/sub")).unwrap();
    for (id, arg, folder, scope) in [
        ("different-command", "update", "web", "dependencies"),
        ("different-dir", "install", "web/sub", "dependencies"),
        ("different-purpose", "install", "web", "external"),
    ] {
        let ticket = db
            .request_assistance(id, run, &owner, request(arg, folder, scope))
            .unwrap();
        assert!(ticket["payload"]["decision"].is_null());
        db.decide_assistance(
            id,
            None,
            Background {
                note: "保持现状".into(),
            },
        )
        .unwrap();
    }
    let reuse = db
        .request_assistance(
            "reuse",
            run,
            &owner,
            request("install", "web", "dependencies"),
        )
        .unwrap();
    assert_eq!(reuse["payload"]["decision"]["grantId"], "grant");
    db.session_claim("reuse", thread, None).unwrap();
    db.revoke_assistance_grant(&workflow, "grant").unwrap();
    assert!(db.assistance_grants(&workflow).unwrap().is_empty());
    assert_eq!(db.assistance_detail("reuse").unwrap()["status"], "user");
    assert!(db.decide_assistance("reuse", Some(&actor), Claim).is_err());
    db.decide_assistance(
        "reuse",
        None,
        Background {
            note: "按原权限".into(),
        },
    )
    .unwrap();
    let fresh = db
        .request_assistance(
            "fresh",
            run,
            &owner,
            request("install", "web", "dependencies"),
        )
        .unwrap();
    assert!(fresh["payload"]["decision"].is_null());
}

#[test]
fn independent_foreground_assistance_is_approved_and_executed_by_distinct_sessions() {
    use devflow_core::{AgentSession, AssistanceAction::*, SessionIdentity, author::Edit};
    let (dir, mut db, workflow, ids) = scoped_workflow();
    let main = AgentSession {
        provider: "codex".into(),
        source: "desktop".into(),
        session_id: "094a3d4b-4c91-41fa-9739-1c3b272cb337".into(),
        cwd: dir.path().to_string_lossy().into_owned(),
        log_path: None,
        summary: None,
    };
    let independent = AgentSession {
        session_id: "a1fb024e-09ef-4cd7-a6fe-d8306e67df96".into(),
        ..main.clone()
    };
    let background = AgentSession {
        session_id: "4bec2501-cf25-4a7b-97cf-619f04497cd4".into(),
        ..main.clone()
    };
    let config =
        serde_json::from_value(json!({"assistance":{"verificationSession":independent}})).unwrap();
    db.edit(
        3,
        "bind-review-main",
        Edit::Agent {
            workflow: workflow.clone(),
            config: Some(config),
            session: Some(main.clone()),
        },
        false,
    )
    .unwrap();
    let edit=serde_json::from_value(json!({"Modify":{"workflow":workflow,
        "change":{"UpdateNode":{"node":ids["web"],"fields":{"checks":["浏览器"],"acceptance":{"mode":"agent","reviewer":"Codex"}}}}}})).unwrap();
    db.edit(4, "checks", edit, false).unwrap();
    let jobs = db
        .run_workflow("start", &workflow, 5, true, &[], "")
        .unwrap();
    let run = jobs["runs"][0]["run"].as_str().unwrap();
    let owner = serde_json::from_value(
        db.claim_with_session("developer", run, "Codex", Some(&main))
            .unwrap(),
    )
    .unwrap();
    db.task("submit", &owner, complete()).unwrap();
    let owner = serde_json::from_value(
        db.claim_with_session("review", run, "Codex", Some(&background))
            .unwrap(),
    )
    .unwrap();
    let request=serde_json::from_value(json!({"operation":"browser_test","reason":"EPERM","checkpoint":"已编译","command":["node","verify.js"]})).unwrap();
    let id = "independent-check";
    db.request_assistance(id, run, &owner, request).unwrap();
    let reviewer = SessionIdentity::from(main.session_id.as_str());
    let executor = SessionIdentity::from(independent.session_id.as_str());
    db.session_claim(id, reviewer.clone(), None).unwrap();
    let transfer = db
        .decide_assistance(
            id,
            Some(&reviewer),
            Approve {
                note: "验证".into(),
            },
        )
        .unwrap();
    assert_eq!(transfer["threadId"], independent.session_id);
    assert_eq!(transfer["status"], "created");
    assert!(
        db.start_delivery_for(id, Some(&reviewer), &json!({}))
            .is_err()
    );
    assert_eq!(db.session_status(id).unwrap()["status"], "created");
    assert!(db.decide_assistance(id, Some(&reviewer), Claim).is_err());
    assert!(db.decide_assistance(id, Some(&executor), Claim).is_err());
    let offline = json!({"warning":"原会话离线"});
    let deferred = db.defer_session(id, &offline).unwrap();
    assert!(deferred["delivery"]["deferredAt"].is_number());
    assert_eq!(
        db.defer_session(id, &offline).unwrap()["delivery"],
        deferred["delivery"]
    );
    let events = db.run_events(run, 0).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "assistance_delivery")
            .count(),
        1
    );
    assert!(
        db.start_delivery_for(id, Some(&executor), &json!({"attempt":"new"}))
            .unwrap()
    );
    let late = db
        .record_delivery_attempt(id, "failed", &json!({"error":"old"}), Some("old"))
        .unwrap();
    assert_eq!(late["status"], "sending");
    db.session_claim(id, executor.clone(), None).unwrap();
    db.decide_assistance(id, Some(&executor), Claim).unwrap();
    let report = json!({"status":"completed","summary":"验证成功","evidence":["通过"]});
    let result = db
        .decide_assistance(id, Some(&executor), Submit { report })
        .unwrap();
    assert_eq!(
        result["result"]["decision"]["reviewer"]["threadId"],
        main.session_id
    );
    assert_eq!(
        result["result"]["executor"]["threadId"],
        independent.session_id
    );
    assert_eq!(db.run(run).unwrap()["phase"], "verify");
}
