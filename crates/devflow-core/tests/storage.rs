use devflow_core::{Error, PlanRef, Store};
use serde_json::{Value, json};

fn fixture() -> Value {
    let task = json!({
        "id":"task","name":"笔记","x":0,"y":246.50600090848855,"icon":"LayoutGrid","agent":"Codex",
        "states":["done","ready","ready"],"checks":["编译检查"],"live":[0,0,2],
        "plans":[
            {"title":"A","description":"列表","targets":[0,1,2]},
            {"title":"","description":"","draft":true,"unconfigured":true,"targets":[]},
            {"title":"C","description":"网格","targets":[2],"base":0,"screenshot":0,
             "codeLinks":[{"id":"link","marks":"12-15","platform":2}]}
        ]
    });
    let mut pending = task.clone();
    pending["id"] = json!("blank");
    pending["unconfigured"] = json!(true);
    pending["live"] = json!([null, null, null]);
    pending["plans"] = json!([]);
    let mut blocked = task.clone();
    blocked["id"] = json!("blocked");
    let mut flow = json!({
        "id":"flow","name":"应用","type":0,"mode":1,"roles":["仅参考","仅参考","开发"],
        "nodes":[task,pending,blocked],"edges":[["blank","blocked"]],"published":1
    });
    flow["snapshots"] = json!([{"id":"s","name":"手工快照","time":"今天","body":flow}]);
    json!({"project":"测试","flows":[flow],"images":["data:image/png;base64,AA=="],"memory":["记忆"]})
}

#[test]
fn subflow_limits_and_scope_apply_to_full_project_writes() {
    use devflow_core::Project;
    let mut project = fixture();
    let root = &mut project["flows"][0];
    root["nodes"][0]["plans"][2]["id"] = json!("c");
    root["nodes"][0]["targetRoles"] = json!({"ohos":"开发","shared":"仅参考"});
    root["nodes"][0]["targetDirectories"] = json!({"ohos":["/work/one"]});
    let child = |id: &str, parent: &str| {
        json!({
            "id":id,"name":"子流程","type":0,"mode":1,
            "parent":{"workflow":parent,"node":"task","plan":"c"},
            "roles":["跳过","跳过","开发"],"edges":[],
            "nodes":[{"id":"task","name":"页面","icon":"Box","agent":"Codex","checks":["编译"],
                "states":["ready","ready","ready"],"live":[0,0,0],
                "plans":[{"id":"c","title":"实现","description":"原生实现","targets":[0,1,2]}]}]
        })
    };
    let flows = project["flows"].as_array_mut().unwrap();
    flows.extend([
        child("first", "flow"),
        child("second", "first"),
        child("third", "second"),
    ]);
    let parsed = Project::parse(&project.to_string()).unwrap();
    let leaf = &parsed.flows[3].draft.nodes[0];
    assert_eq!(leaf.target_directories["ohos"], ["/work/one"]);
    assert_eq!(leaf.target_roles.as_ref().unwrap()["shared"], "仅参考");
    let mut fourth = project.clone();
    fourth["flows"]
        .as_array_mut()
        .unwrap()
        .push(child("fourth", "third"));
    assert!(Project::parse(&fourth.to_string()).is_err());
    fourth["flows"][0]["maxSubflowDepth"] = json!(4);
    Project::parse(&fourth.to_string()).unwrap();
    let mut cycle = project.clone();
    cycle["flows"][1]["parent"]["workflow"] = json!("third");
    assert!(Project::parse(&cycle.to_string()).is_err());
    let leaf = &mut project["flows"][3]["nodes"][0];
    leaf["targetRoles"] = json!({"ohos":"开发"});
    leaf["targetDirectories"] = json!({"ohos":["/work/two"]});
    assert!(Project::parse(&project.to_string()).is_err());
}

#[test]
fn restoring_pre_subflow_snapshot_archives_and_can_recover_the_new_branch() {
    use devflow_core::{ParentPlan, author::Edit};
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("devflow.db")).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let plan = db.read().unwrap().project.flows[0].draft.nodes[0].plans[2]
        .id
        .clone();
    let edit = Edit::Subflow {
        parent: ParentPlan {
            workflow: "flow".into(),
            node: "task".into(),
            plan,
        },
        definition: serde_json::from_value(json!({"nodes":[]})).unwrap(),
    };
    let created = db.edit(1, "create", edit, false).unwrap();
    let child = created["workflow"].as_str().unwrap();
    let restore = |id: &str| Edit::RestoreSnapshot {
        workflow: "flow".into(),
        snapshot: id.into(),
    };
    let backup = db.edit(2, "back", restore("s"), false).unwrap();
    let archived = db.read().unwrap();
    let detached = &archived.project.flows[1].draft;
    assert!(detached.parent.is_none() && detached.archived_at.is_some());
    assert_eq!(detached.id, child);
    let restore_tree = || restore(backup["snapshot"].as_str().unwrap());
    db.edit(
        3,
        "independent",
        Edit::Restore {
            workflow: child.into(),
            name: Some("独立工作流".into()),
        },
        false,
    )
    .unwrap();
    assert!(db.edit(4, "overlap", restore_tree(), false).is_err());
    assert_eq!(db.read().unwrap().project.flows[1].draft.name, "独立工作流");
    db.edit(
        4,
        "archive",
        Edit::Archive {
            workflow: child.into(),
        },
        false,
    )
    .unwrap();
    db.edit(5, "recover", restore_tree(), false).unwrap();
    let restored = db.workflow_tree("flow").unwrap();
    assert_eq!(restored["workflow"]["children"][0]["id"], child);
    assert!(restored["workflow"]["children"][0]["archivedAt"].is_null());
}

#[test]
fn migration_and_release_preserve_refs_and_freeze_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devflow.db");
    let raw = fixture().to_string();
    let mut db = Store::open(&path).unwrap();
    db.import(&raw).unwrap();
    assert!(db.import(&raw).is_err());
    assert_eq!(db.backup().unwrap(), raw);
    assert!(db.release("flow", None).is_err());
    let publication = db.publish("flow", 1).unwrap();
    let graph = publication.snapshot.body;
    assert_eq!(graph.nodes.len(), 1);
    assert!(graph.edges.is_empty());
    let node = &graph.nodes[0];
    assert_eq!(node.y, 246.50600090848855);
    assert_eq!(node.plans.len(), 2);
    let id = &node.plans[1].id;
    assert!(matches!(&node.live[2],Some(PlanRef::Id(v)) if v==id));
    assert!(matches!(&node.plans[1].base,Some(PlanRef::Id(v)) if v==&node.plans[0].id));
    let mut project = db.read().unwrap().project;
    assert_eq!(project.flows[0].snapshots[1].body.nodes[0].plans[2].id, *id);
    project.flows[0].draft.nodes[0].plans[2].title = "改动".into();
    project.images[0] = "data:image/png;base64,AQ==".into();
    db.save(2, project).unwrap();
    drop(db);
    let db = Store::open(&path).unwrap();
    let frozen = db.release("flow", Some(2)).unwrap();
    let plan = &frozen["workflow"]["nodes"][0]["plans"][1];
    assert_eq!(plan["title"], "C");
    assert_eq!(plan["screenshot"], "data:image/png;base64,AA==");
    assert_eq!(plan["codeLinks"][0]["marks"], "12-15");
    assert_eq!(db.plan_history("flow", "task", id).unwrap().len(), 2);
}

#[test]
fn reject_stale_and_invalid_writes_without_partial_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devflow.db");
    let mut db = Store::open(&path).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let mut other = Store::open(&path).unwrap();
    let mut project = db.read().unwrap().project;
    project.flows[0]
        .draft
        .edges
        .push(["blocked".into(), "blank".into()]);
    assert!(db.save(1, project).is_err());
    let mut project = db.read().unwrap().project;
    project.flows[0].draft.published = 2;
    assert!(db.save(1, project).is_err());
    assert_eq!(db.revision().unwrap(), 1);
    db.publish("flow", 1).unwrap();
    assert!(matches!(
        other.publish("flow", 1),
        Err(Error::Conflict { actual: 2 })
    ));
    assert_eq!(other.versions("flow").unwrap().len(), 1);
}

#[test]
fn ambiguous_legacy_publications_remain_available_as_snapshots_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("legacy.db")).unwrap();
    let mut raw = fixture();
    let mut one = raw["flows"][0]["snapshots"][0].clone();
    one["name"] = json!("发布 v1");
    one["body"]["nodes"].as_array_mut().unwrap().truncate(1);
    one["body"]["edges"] = json!([]);
    one["body"]["nodes"][0]["plans"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    one["body"]["nodes"][0]["live"] = json!([0, 0, 0]);
    let mut two = one.clone();
    two["id"] = json!("s2");
    two["body"]["name"] = json!("另一个版本");
    raw["flows"][0]["snapshots"] = json!([one, two]);
    db.import(&raw.to_string()).unwrap();
    assert_eq!(db.read().unwrap().project.flows[0].snapshots.len(), 2);
    assert!(db.release("flow", None).is_err());
    assert_eq!(db.publish("flow", 1).unwrap().snapshot.body.published, 2);
}

#[test]
fn archived_names_may_be_reused_until_restore() {
    let mut fixture = fixture();
    let mut other = fixture["flows"][0].clone();
    other["id"] = json!("archive");
    other["archivedAt"] = json!(42);
    other["snapshots"] = json!([]);
    fixture["flows"][0]["name"] = json!("Café");
    other["name"] = json!("Cafe\u{301} ");
    fixture["flows"].as_array_mut().unwrap().push(other);
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("test.db")).unwrap();
    db.import(&fixture.to_string()).unwrap();
    assert!(db.publish("archive", 1).is_err());
    let mut project = db.read().unwrap().project;
    project.flows[1].draft.archived_at = None;
    assert!(db.save(1, project).is_err());
    let mut project = db.read().unwrap().project;
    project.flows[1].draft.archived_at = None;
    project.flows[1].draft.name = "恢复".into();
    assert_eq!(db.save(1, project).unwrap(), 2);
}

#[test]
fn late_view_changes_survive_agent_edits_without_overwriting_work_or_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("views.db");
    let mut desktop = Store::open(&path).unwrap();
    desktop.import(&fixture().to_string()).unwrap();
    let mut agent = Store::open(&path).unwrap();
    let state = agent.read().unwrap();
    let group = state.project.group_id.clone();
    let incoming = json!({
        "preferences":{"theme":"深色","current":"flow","selection":"blank","expandedPlans":["task","blank"]},
        "layouts":{"flow":{"arranged":true,"nodes":{"task":{"x":305,"y":34,"cardWidth":301},"blank":{"x":1,"y":2}}}}
    });
    let save_view = |db: &mut Store, input: &Value| {
        db.save_view(&group, serde_json::from_value(input.clone()).unwrap())
    };
    save_view(&mut desktop, &incoming).unwrap();
    assert_eq!(agent.revision().unwrap(), 1);
    let delete = json!({"Modify":{"workflow":"flow","change":{"DeleteNode":"blank"}}});
    agent
        .edit(1, "delete", serde_json::from_value(delete).unwrap(), false)
        .unwrap();
    let add = json!({"Modify":{"workflow":"flow","change":{"AddNode":{"name":"新增","solution":"新方案"}}}});
    let added = agent
        .edit(2, "add", serde_json::from_value(add).unwrap(), false)
        .unwrap();
    let before = agent.read().unwrap().project.flows[0].draft.nodes[2].y;
    let mut later = incoming;
    later["layouts"]["flow"]["nodes"]["task"]["x"] = json!(501);
    save_view(&mut desktop, &later).unwrap();
    let state = agent.read().unwrap();
    assert_eq!(state.revision, 3);
    let flow = &state.project.flows[0];
    let nodes = &flow.draft.nodes;
    assert_eq!(nodes[0].x, 501.);
    assert_eq!(nodes[0].extra["cardWidth"], 301);
    assert_eq!(nodes[2].id, added["node"]);
    assert_eq!(nodes[2].y, before);
    assert_eq!(flow.snapshots[0].body.nodes[0].x, 0.);
    assert_eq!(state.project.preferences["theme"], "深色");
    assert!(state.project.preferences["selection"].is_null());
    assert_eq!(state.project.preferences["expandedPlans"], json!(["task"]));
    later["layouts"]["flow"]["nodes"]["task"]["name"] = json!("错误");
    assert!(save_view(&mut desktop, &later).is_err());
    assert_eq!(desktop.revision().unwrap(), 3);
    let change =
        serde_json::from_value(json!({"action":"create","name":"另一组","activate":true})).unwrap();
    agent.change_group("create", 3, change, false).unwrap();
    assert!(matches!(
        save_view(&mut desktop, &json!({"preferences":{},"layouts":{}})),
        Err(Error::Conflict { actual: 4 })
    ));
    assert_eq!(desktop.read().unwrap().project.preferences["theme"], "自动");
}

#[test]
fn draft_local_images_preserve_snapshots_and_validate_indices_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("images.db")).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let state = db.read().unwrap();
    let graph = &state.project.flows[0].draft;
    let mut update = json!({
        "groupId":state.project.group_id,
        "drafts":[{"graph":graph,"images":["data:image/png;base64,AQ=="]}],
        "view":{"preferences":{},"layouts":{"flow":{"nodes":{"task":{"x":81,"y":92}}}}}
    });
    let save = |db: &mut Store, revision, input: &Value| {
        db.save_drafts(revision, serde_json::from_value(input.clone()).unwrap())
    };
    assert_eq!(save(&mut db, 1, &update).unwrap(), 2);
    let state = db.read().unwrap();
    let flow = &state.project.flows[0];
    let image =
        |g: &devflow_core::Graph| &state.project.images[g.nodes[0].plans[2].screenshot.unwrap()];
    assert_eq!(image(&flow.draft), "data:image/png;base64,AQ==");
    assert_eq!(image(&flow.snapshots[0].body), "data:image/png;base64,AA==");
    assert_eq!(flow.draft.nodes[0].x, 81.);
    assert_eq!(flow.snapshots[0].body.nodes[0].x, 0.);
    assert_eq!(save(&mut db, 2, &update).unwrap(), 2);
    assert!(matches!(
        save(&mut db, 1, &update),
        Err(Error::Conflict { actual: 2 })
    ));
    update["drafts"][0]["graph"]["snapshots"] = json!([]);
    assert!(save(&mut db, 2, &update).is_err());
    update["drafts"][0]["graph"]
        .as_object_mut()
        .unwrap()
        .remove("snapshots");
    update["drafts"][0]["images"] = json!([]);
    assert!(save(&mut db, 2, &update).is_err());
    assert_eq!(db.read().unwrap().project, state.project);
}

#[test]
fn v8_inline_layout_survives_view_only_save_and_later_business_edit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("migration.db");
    let mut db = Store::open(&path).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let mut project = db.read().unwrap().project;
    let id = project.group_id.clone();
    drop(db);
    let old = rusqlite::Connection::open(&path).unwrap();
    let mut flow = project.flows.remove(0);
    flow.draft.nodes[0].x = 42.;
    project.preferences.insert("theme".into(), json!("深色"));
    old.execute(
        "UPDATE workflows SET body=?",
        [serde_json::to_string(&flow).unwrap()],
    )
    .unwrap();
    old.execute(
        "UPDATE project_groups SET metadata=?",
        [serde_json::to_string(&project).unwrap()],
    )
    .unwrap();
    old.execute_batch("DROP TABLE project_views; PRAGMA user_version=8;")
        .unwrap();
    drop(old);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(db.read().unwrap().project.flows[0].draft.nodes[0].x, 42.);
    db.save_view(
        &id,
        serde_json::from_value(json!({"preferences":{"theme":"浅色"},"layouts":{}})).unwrap(),
    )
    .unwrap();
    let mut project = db.read().unwrap().project;
    assert_eq!(project.preferences["theme"], "浅色");
    assert_eq!(db.revision().unwrap(), 1);
    project.flows[0].draft.name = "新名称".into();
    assert_eq!(db.save(1, project).unwrap(), 2);
    drop(db);
    let db = Store::open(&path).unwrap();
    let state = db.read().unwrap();
    assert_eq!(state.project.flows[0].draft.nodes[0].x, 42.);
    assert_eq!(state.project.preferences["theme"], "浅色");
    let raw = rusqlite::Connection::open(&path).unwrap();
    let metadata: String = raw
        .query_row("SELECT metadata FROM project_groups", [], |row| row.get(0))
        .unwrap();
    assert!(!metadata.contains("theme"));
    let rows: i64 = raw
        .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 2);
}

#[test]
fn raw_saves_reject_misaligned_targets_and_reassigned_code_links() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("project.db")).unwrap();
    store.import(&fixture().to_string()).unwrap();
    let mut project = store.read().unwrap().project;
    let draft = &mut project.flows[0].draft;
    draft.platforms.swap(0, 2);
    assert!(matches!(store.save(1, project), Err(Error::Invalid(_))));
    let original = store.read().unwrap().project;
    for field in ["live", "states"] {
        let mut value = json!(original);
        value["flows"][0]["nodes"][0][field]
            .as_array_mut()
            .unwrap()
            .pop();
        let project = serde_json::from_value(value).unwrap();
        assert!(matches!(store.save(1, project), Err(Error::Invalid(_))));
    }
    let mut project = store.read().unwrap().project;
    project.flows[0].draft.nodes[0].plans[2].extra["codeLinks"][0]["platform"] = json!(3);
    assert!(matches!(store.save(1, project), Err(Error::Invalid(_))));
    assert_eq!(store.read().unwrap().project, original);
    assert_eq!(store.revision().unwrap(), 1);
}

#[test]
fn proposals_are_atomic_repeatable_and_guarded_by_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("devflow.db")).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let request = || {
        serde_json::from_value(json!({
            "workflow":"flow","requestId":"batch","revision":1,
            "operations":[
                {"AddNode":{"key":"one","name":"设计","solution":"设计接口"}},
                {"AddNode":{"key":"two","name":"实施","solution":"开发接口","dependsOn":["one"]}},
                {"UpdateNode":{"node":"task","fields":{"name":"新名称"}}},
                {"AddPlan":{"node":"task","input":{"title":"新方案","description":"实现"}}},
                {"DeleteNode":"blank"}
            ]
        }))
        .unwrap()
    };
    let before = db.read().unwrap().project;
    let preview = db.proposal(request(), None).unwrap();
    assert_eq!(db.read().unwrap().project, before);
    let mut changed = preview["confirmation"].clone();
    changed["staleRuns"] = json!(["new-run"]);
    assert!(db.proposal(request(), Some(changed)).is_err());
    assert_eq!(db.revision().unwrap(), 1);
    let confirmation = Some(preview["confirmation"].clone());
    let receipt = db.proposal(request(), confirmation.clone()).unwrap();
    assert_eq!(receipt["revision"], 2);
    assert_eq!(receipt["changes"], preview["changes"]);
    assert_eq!(db.proposal(request(), confirmation).unwrap(), receipt);
    let state = db.read().unwrap();
    let graph = &state.project.flows[0].draft;
    assert_eq!(graph.nodes[0].name, "新名称");
    assert_eq!(
        graph.edges,
        vec![[graph.nodes[2].id.clone(), graph.nodes[3].id.clone()]]
    );
    assert_eq!(graph.nodes[0].plans.len(), 4);
    let cycle = serde_json::from_value(json!({"workflow":"flow","requestId":"cycle","revision":2,
        "operations":[{"DeleteNode":"task"},{"Connect":[graph.nodes[3].id,graph.nodes[2].id]}]}))
    .unwrap();
    assert!(db.proposal(cycle, None).is_err());
    assert_eq!(state.project, db.read().unwrap().project);
}

#[test]
fn nested_proposal_previews_and_confirms_the_same_tree() {
    use devflow_core::author::Edit;

    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("devflow.db")).unwrap();
    let mut project = fixture();
    let mut other = project["flows"][0].clone();
    other["id"] = json!("other");
    other["name"] = json!("其他");
    other["snapshots"] = json!([]);
    project["flows"].as_array_mut().unwrap().push(other);
    db.import(&project.to_string()).unwrap();
    let before = db.read().unwrap().project;
    let mut tasks: Vec<_> = (0..16)
        .map(|i| {
            json!({"key":format!("page{i}"), "name":format!("页面{i}"),
            "solution":"实施", "checks":["验收"]})
        })
        .collect();
    tasks[1]["dependsOn"] = json!(["page0"]);
    tasks[1]["subflow"] =
        json!({"nodes":[{"key":"page0","name":"检查","solution":"检查详情","checks":["记录"]}]});
    let input = json!({"workflow":"flow","requestId":"nested","revision":1,
    "operations":[
        {"AddNode":{"key":"parent","name":"汇总","solution":"集成","checks":["整体验收"],
            "subflow":{"name":"页面集","nodes":tasks}}},
        {"Connect":["parent","blocked"]},{"DeleteNode":"blank"}
    ]});
    let request = || serde_json::from_value(input.clone()).unwrap();
    let preview = db.proposal(request(), None).unwrap();
    assert_eq!(preview["subflows"].as_array().unwrap().len(), 2);
    let child = &preview["subflows"][0];
    assert_eq!(child["nodes"].as_array().unwrap().len(), 16);
    assert_eq!(child["parent"]["node"], preview["graph"]["nodes"][2]["id"]);
    assert_eq!(
        child["parent"]["plan"],
        preview["graph"]["nodes"][2]["plans"][0]["id"]
    );
    assert_eq!(
        child["edges"],
        json!([[child["nodes"][0]["id"], child["nodes"][1]["id"]]])
    );
    assert_eq!(preview["subflows"][1]["parent"]["workflow"], child["id"]);
    assert_eq!(child["nodes"][0]["plans"][0]["description"], "实施");
    // WebKit serializes an integral JS number as 0, even if Rust sent 0.0.
    let mut confirmation = preview["confirmation"].clone();
    fn webview_numbers(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(webview_numbers),
            Value::Object(fields) => fields.values_mut().for_each(webview_numbers),
            Value::Number(number) if number.is_f64() => {
                let n = number.as_f64().unwrap();
                if n.fract() == 0.0 {
                    *value = json!(n as i64);
                }
            }
            _ => {}
        }
    }
    webview_numbers(&mut confirmation);
    let confirmation = Some(confirmation);
    let mut changed = input.clone();
    changed["operations"][0]["AddNode"]["subflow"]["nodes"][1]["checks"] = json!(["替换"]);
    assert!(
        db.proposal(
            serde_json::from_value(changed).unwrap(),
            confirmation.clone()
        )
        .is_err()
    );
    for invalid in [
        json!({"dependsOn":["parent"]}),
        json!({"subflow":{"mode":"auto","nodes":[]}}),
    ] {
        let mut changed = input.clone();
        changed["operations"][0]["AddNode"]["subflow"]["nodes"][1]
            .as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        assert!(
            db.proposal(serde_json::from_value(changed).unwrap(), None)
                .is_err()
        );
    }
    assert_eq!(db.read().unwrap().project, before);
    let result = db.proposal(request(), confirmation.clone()).unwrap();
    assert_eq!(result["subflows"], preview["subflows"]);
    assert_eq!(db.proposal(request(), confirmation).unwrap(), result);
    let after = db.read().unwrap().project;
    assert_eq!(after.flows.len(), 4);
    assert_eq!(after.flows[1], before.flows[1]);
    let backup = &after.flows[0].snapshots[0];
    assert_eq!(backup.body, before.flows[0].draft);
    db.edit(
        2,
        "restore-nested",
        Edit::RestoreSnapshot {
            workflow: "flow".into(),
            snapshot: backup.id.clone(),
        },
        false,
    )
    .unwrap();
    let restored = db.read().unwrap().project;
    assert_eq!(restored.flows[0].draft.nodes, before.flows[0].draft.nodes);
    assert!(
        restored.flows[2..]
            .iter()
            .all(|flow| flow.draft.archived_at.is_some())
    );
}

#[test]
fn replies_and_binding_are_independent_of_graph_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devflow.db");
    let mut db = Store::open(&path).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let session = json!({"provider":"custom","sessionId":"first","cwd":dir.path(),"source":"cli"});
    let edit =
        serde_json::from_value(json!({"Agent":{"workflow":"flow","session":session}})).unwrap();
    db.edit(1, "binding", edit, false).unwrap();
    db.begin_message("flow", "old", 2).unwrap();
    db.begin_message("flow", "new", 2).unwrap();
    let reply = json!({"text":"收到","session":session});
    db.finish_message("flow", "new", &reply).unwrap();
    assert!(
        db.finish_message("flow", "old", &json!({"text":"late"}))
            .is_err()
    );
    db.begin_message("flow", "cancel", 2).unwrap();
    db.cancel_message("flow", "cancel").unwrap();
    assert!(!db.message_pending("flow", "cancel").unwrap());
    let edit = devflow_core::author::Edit::RestoreSnapshot {
        workflow: "flow".into(),
        snapshot: "s".into(),
    };
    db.edit(2, "restore", edit, false).unwrap();
    let db = Store::open(&path).unwrap();
    let state = db.read().unwrap();
    let flow = &state.project.flows[0];
    assert_eq!(flow.main_agent.as_ref().unwrap().session_id, "first");
    assert!(!flow.draft.extra.contains_key("mainAgent"));
    assert!(
        flow.snapshots
            .iter()
            .all(|s| !s.body.extra.contains_key("mainAgent"))
    );
    assert_eq!(db.latest_replies().unwrap()["flow"], reply);
}

#[test]
fn plan_figure_replacement_is_previewed_and_preserves_frozen_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devflow.db");
    let mut db = Store::open(&path).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let plan = db.read().unwrap().project.flows[0].draft.nodes[0].plans[2]
        .id
        .clone();
    let class = json!({"kind":"class","title":"笔记入口",
        "nodes":[{"id":"view","label":"NotesView","members":["+ save()"]},{"id":"service","label":"NotesService"}],
        "edges":[{"from":"view","to":"service","label":"调用"}]});
    let architecture = json!({"kind":"architecture","title":"模块边界",
        "nodes":[{"id":"api","label":"API"}],"edges":[]});
    let proposal = |revision, request, diagram: Value| {
        serde_json::from_value(json!({
            "workflow":"flow","revision":revision,"requestId":request,
            "operations":[{"UpdatePlan":{"node":"task","plan":plan,"fields":{"diagram":diagram}}}]
        }))
        .unwrap()
    };
    let mut broken = class.clone();
    broken["edges"][0]["to"] = json!("missing");
    assert!(db.proposal(proposal(1, "invalid", broken), None).is_err());
    let request = || proposal(1, "figures", class.clone());
    let preview = db.proposal(request(), None).unwrap();
    assert_eq!(preview["changes"][0]["after"]["diagram"], class);
    assert_eq!(db.revision().unwrap(), 1);
    db.proposal(request(), Some(preview["confirmation"].clone()))
        .unwrap();
    db.publish("flow", 2).unwrap();
    let update = || proposal(3, "update", architecture.clone());
    let preview = db.proposal(update(), None).unwrap();
    db.proposal(update(), Some(preview["confirmation"].clone()))
        .unwrap();
    drop(db);
    let db = Store::open(&path).unwrap();
    let state = db.read().unwrap();
    let draft = &state.project.flows[0].draft.nodes[0].plans[2];
    assert_eq!(json!(draft.diagram), architecture);
    assert_eq!(draft.screenshot, None);
    let original = &state.project.flows[0].snapshots[1].body.nodes[0].plans[2];
    assert_eq!(original.screenshot, Some(0));
    assert!(original.diagram.is_none());
    let release = &db.release("flow", None).unwrap()["workflow"]["nodes"][0]["plans"][1];
    assert_eq!(release["diagram"], class);
    assert!(release.get("screenshot").is_none());
}

#[test]
fn v16_sessions_preserve_receipts_and_separate_provider_and_scope() {
    use devflow_core::SessionIdentity;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let mut db = Store::open(&path).unwrap();
    db.import(&fixture().to_string()).unwrap();
    drop(db);
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch(r#"
        DROP TABLE session_requests;
        DROP TABLE session_registry;
        CREATE TABLE session_requests(id TEXT PRIMARY KEY, workflow TEXT, run TEXT, node TEXT,
            kind TEXT,thread TEXT,transport TEXT CHECK(transport IN ('queue','resume')),
            revision INTEGER,payload TEXT,status TEXT,delivery TEXT,turn TEXT,answer TEXT,result TEXT,
            created INTEGER,updated INTEGER,ended INTEGER,dismissed INTEGER);
        CREATE INDEX session_inbox ON session_requests(thread,created);
        INSERT INTO session_requests VALUES('before','flow',NULL,NULL,'compose','same','queue',1,
          '{"session":{"provider":"codex","sessionId":"same"}}','queued','{"queueMessageId":"q"}',
          NULL,NULL,NULL,unixepoch(),unixepoch(),NULL,0);
        INSERT INTO session_requests VALUES('done','flow',NULL,NULL,'compose','same','resume',1,
          '{}','completed','{}','old-turn',NULL,'{"operations":[1]}',1,2,3,0);
        PRAGMA user_version=16;"#).unwrap();
    let mut db = Store::open(&path).unwrap();
    let old = db.session_status("before").unwrap();
    assert_eq!(old["delivery"]["queueMessageId"], "q");
    assert_eq!(old["responseMode"], "skill");
    assert_eq!(old["provider"], "codex");
    let done = db.session_status("done").unwrap();
    assert_eq!(done["responseMode"], "process");
    assert_eq!(done["result"]["operations"], json!([1]));
    assert_eq!(done["turnId"], "old-turn");
    for (provider, scope) in [("claude", "local"), ("codex", "another")] {
        let other = SessionIdentity {
            provider: provider.into(),
            id: "same".into(),
            scope: scope.into(),
        };
        assert!(db.session_inbox_for(Some(&other)).unwrap().is_empty());
        assert!(db.session_claim("before", other, None).is_err());
    }
    assert_eq!(
        db.session_claim("before", "same", None).unwrap()["status"],
        "received"
    );
    assert_eq!(
        sql.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get::<_, usize>(0)
        })
        .unwrap(),
        0
    );
    assert_eq!(sql.query_row("SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name IN ('session_run_event','composer_superseded','session_binding_changed')",[],|r|r.get::<_,usize>(0)).unwrap(),3);
}

#[test]
fn session_tasks_wait_in_order_and_keep_ambiguous_delivery_reserved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.db");
    let mut db = Store::open(&path).unwrap();
    db.import(&fixture().to_string()).unwrap();
    let sql = rusqlite::Connection::open(&path).unwrap();
    for (id, provider, kind) in [
        ("first", "claude", "develop"),
        ("second", "claude", "verify"),
        ("other", "antigravity", "develop"),
    ] {
        sql.execute("INSERT INTO session_requests(id,workflow,kind,provider,thread,transport,revision,payload)
          VALUES(?1,'flow',?2,?3,'target','manual',1,'{}')", [id,kind,provider]).unwrap();
    }
    assert!(!db.start_delivery("second", &json!({})).unwrap());
    assert!(db.start_delivery("first", &json!({})).unwrap());
    assert!(db.start_delivery("other", &json!({})).unwrap());
    db.record_delivery("first", "reconcile", &json!({}))
        .unwrap();
    assert!(!db.start_delivery("second", &json!({})).unwrap());
    let actor = devflow_core::SessionIdentity {
        provider: "claude".into(),
        id: "target".into(),
        scope: "local".into(),
    };
    assert!(db.session_claim("second", actor, None).is_err());
    db.cancel_session("first").unwrap();
    assert!(db.start_delivery("second", &json!({})).unwrap());
    assert!(!db.start_delivery("second", &json!({})).unwrap());
}
