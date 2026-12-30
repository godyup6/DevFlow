mod common;
use common::Cli;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn repository(path: &Path) {
    fs::create_dir_all(path).unwrap();
    let status = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

fn change(cli: &Cli, args: &[&str], revision: &str, request: &str) -> Value {
    cli.run(
        &[
            &["project"],
            args,
            &["--revision", revision, "--request-id", request],
        ]
        .concat(),
    )
}

#[test]
fn category_batch_moves_archived_trees_and_preserves_workflow_overrides() {
    let cli = Cli::new();
    let file = cli.input(json!({"name":"历史图","type":"technical","nodes":[
        {"key":"parent","name":"功能","solution":"交付","subflow":{"nodes":[
            {"key":"child","name":"实现","solution":"代码"}]}}
    ]}));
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
    let flow = root["workflow"].as_str().unwrap();
    let child = root["subflows"][0]["workflow"].as_str().unwrap();
    let group = cli.run(&["project", "get"]);
    let id = group["group"]["id"].as_str().unwrap();
    let get = |workflow: &str| cli.run(&["workflow", "get", "--id", workflow]);
    assert_eq!(
        group["group"]["config"]["workflowCategories"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(get(child)["planning"]["id"], "technical");
    cli.run(&[
        "workflow",
        "update",
        "--id",
        child,
        "--split-rule",
        "按交付物",
        "--revision",
        "1",
        "--request-id",
        "override",
    ]);
    let snapshot = cli.run(&[
        "workflow",
        "snapshot",
        "--id",
        flow,
        "--name",
        "技术",
        "--revision",
        "2",
        "--request-id",
        "snapshot",
    ]);
    cli.run(&[
        "workflow",
        "archive",
        "--id",
        flow,
        "--revision",
        "3",
        "--request-id",
        "archive",
    ]);
    let category = json!({"id":"bugs","name":"修复","rule":"复现、修复、回归"});
    let patch = cli.input(json!({"upsert":[category],"remove":["technical"],"moveTo":"bugs"}));
    let args = ["categories", "--id", id, "--input", &patch];
    let preview = change(&cli, &[&args[..], &["--dry-run"]].concat(), "4", "batch");
    assert_eq!(preview["movedWorkflows"].as_array().unwrap().len(), 2);
    assert_eq!(get(flow)["planning"]["id"], "technical");
    let result = change(&cli, &args, "4", "batch");
    assert_eq!(change(&cli, &args, "4", "batch"), result);
    assert_eq!(get(flow)["planning"], category);
    assert_eq!(get(child)["planning"]["rule"], "按交付物");
    assert!(get(child)["workflow"]["archivedAt"].is_number());
    cli.run(&[
        "workflow",
        "restore",
        "--id",
        flow,
        "--revision",
        "5",
        "--request-id",
        "restore",
    ]);
    cli.run(&[
        "workflow",
        "restore-snapshot",
        "--id",
        flow,
        "--snapshot",
        snapshot["snapshot"].as_str().unwrap(),
        "--revision",
        "6",
        "--request-id",
        "snapshot-back",
    ]);
    assert_eq!(get(child)["planning"]["id"], "bugs");
    cli.run(&[
        "workflow",
        "update",
        "--id",
        child,
        "--split-rule",
        "",
        "--revision",
        "7",
        "--request-id",
        "inherit",
    ]);
    assert_eq!(get(child)["planning"], category);
    let backup = serde_json::to_string(&cli.db().read().unwrap()).unwrap();
    let copy = Cli::new();
    copy.db().import(&backup).unwrap();
    assert_eq!(
        copy.run(&["workflow", "get", "--id", flow])["planning"],
        category
    );
    cli.input(json!({"remove":["bugs","business"]}));
    change(&cli, &args, "8", "empty");
    assert_eq!(get(child)["planning"]["id"], "ungrouped");
    assert_eq!(get(flow)["workflow"]["nodes"].as_array().unwrap().len(), 1);
    let blank = cli.run(&[
        "workflow",
        "create",
        "--name",
        "空白",
        "--revision",
        "9",
        "--request-id",
        "empty-draft",
    ]);
    assert_eq!(
        get(blank["workflow"].as_str().unwrap())["planning"]["id"],
        "ungrouped"
    );
}

#[test]
fn category_configuration_is_scoped_validated_and_idempotent() {
    let cli = Cli::new();
    let first = change(&cli, &["create", "--name", "First"], "0", "first");
    let id = first["currentId"].as_str().unwrap();
    let other = change(&cli, &["create", "--name", "Other"], "1", "other");
    let file = cli.input(json!({"upsert":[
        {"id":"business","name":"产品改进","rule":"按用户旅程"},
        {"id":"release","name":"发布","rule":"按版本"}]}));
    let args = ["categories", "--id", id, "--input", &file];
    let applied = change(&cli, &args, "2", "configure");
    assert_eq!(change(&cli, &args, "3", "repeat")["changed"], false);
    assert_eq!(
        applied["group"]["config"]["workflowCategories"][0]["name"],
        "产品改进"
    );
    let check = cli.run(&[
        "project",
        "get",
        "--id",
        other["group"]["id"].as_str().unwrap(),
    ]);
    assert_eq!(check["group"]["config"], first["group"]["config"]);
    let invalid = [
        &["project"][..],
        &args,
        &["--request-id", "invalid", "--revision", "3"],
    ]
    .concat();
    for value in [
        json!({"remove":["release"],"moveTo":"release"}),
        json!({"upsert":[{"id":"duplicate","name":" 发布 ","rule":"拆分"}],"remove":["business"]}),
        json!({"upsert":[{"id":"ungrouped","name":"其他","rule":"拆分"}]}),
        json!({"upsert":[{"id":"custom","name":"空规则","rule":" "}]}),
    ] {
        cli.input(value);
        cli.call(&invalid, Some("invalid_input"));
    }
    assert_eq!(cli.run(&["project", "get"])["group"], applied["group"]);
    let flow = cli.run(&[
        "workflow",
        "create",
        "--name",
        "发版",
        "--category",
        "release",
        "--revision",
        "3",
        "--request-id",
        "draft",
    ]);
    let workflow = flow["workflow"].as_str().unwrap();
    assert_eq!(
        cli.run(&["workflow", "get", "--id", workflow])["planning"]["rule"],
        "按版本"
    );
    cli.run(&[
        "workflow",
        "update",
        "--id",
        workflow,
        "--category",
        "business",
        "--revision",
        "4",
        "--request-id",
        "move",
    ]);
    assert_eq!(
        cli.run(&["workflow", "get", "--id", workflow])["planning"]["rule"],
        "按用户旅程"
    );
}

#[test]
fn discovery_uses_workspace_markers_and_preserves_manual_bindings() {
    let cli = Cli::new();
    let root = cli.0.path().canonicalize().unwrap();
    let mono = root.join("client");
    let separate = root.join("harmony");
    repository(&mono);
    repository(&separate);
    for (path, marker) in [
        ("android/settings.gradle.kts", "include(\":app\")"),
        (
            "android/app/build.gradle.kts",
            "plugins { id(\"com.android.application\") }",
        ),
        ("ios/App.xcodeproj/project.pbxproj", "SDKROOT = iphoneos;"),
        ("ios/App.xcworkspace/contents.xcworkspacedata", ""),
        (
            "flutter/pubspec.yaml",
            "dependencies:\n  flutter:\n    sdk: flutter",
        ),
        ("flutter/packages/ui/pubspec.yaml", "flutter:\n"),
        ("macos/App.xcodeproj/project.pbxproj", "SDKROOT = macosx;"),
        ("node_modules/demo/pubspec.yaml", "flutter:\n"),
        ("jvm/build.gradle", "plugins { id 'java' }"),
    ] {
        let file = mono.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, marker).unwrap();
    }
    fs::write(separate.join("build-profile.json5"), "{}").unwrap();
    fs::write(separate.join("hvigorfile.ts"), "").unwrap();
    let scan = cli.run(&[
        "project",
        "scan",
        "--root",
        mono.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
    ]);
    assert!(!root.join("test.db").exists());
    assert_eq!(scan["repositories"].as_array().unwrap().len(), 2);
    let candidates = scan["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 4, "{scan}");
    let android = &candidates
        .iter()
        .find(|c| c["binding"]["platform"] == "android")
        .unwrap()["binding"];
    assert_eq!(android["repository"], json!(mono));
    assert_eq!(android["subdirectory"], "android");
    assert_eq!(android["branch"], "main");

    let config = cli.input(
        json!({"bindings":[{"platform":"ios","directory":mono.join("ios"),
        "agent":"iOS Agent","targetBranch":"release","testCommand":"custom-test"}]}),
    );
    let initial = change(
        &cli,
        &["create", "--name", "Mobile", "--input", &config],
        "0",
        "new",
    );
    let id = initial["currentId"].as_str().unwrap();
    fs::create_dir_all(mono.join("other")).unwrap();
    fs::write(mono.join("other/build.gradle"), "android {}").unwrap();
    let args = ["configure", "--id", id, "--root", root.to_str().unwrap()];
    let preview = change(&cli, &[&args[..], &["--dry-run"]].concat(), "1", "discover");
    assert_eq!(preview["discovery"]["ambiguous"], json!(["android"]));
    assert_eq!(preview["discovery"]["added"], json!(["ohos", "shared"]));
    assert_eq!(preview["discovery"]["retained"], json!(["ios"]));
    assert_eq!(cli.db().revision().unwrap(), 1);
    let commit = change(&cli, &args, "1", "discover");
    assert_eq!(commit["group"], preview["group"]);
    assert_eq!(commit["group"]["roles"], json!(["跳过", "开发", "开发"]));
    assert_eq!(
        commit["group"]["config"]["bindings"][0]["targetBranch"],
        "release"
    );
    assert_eq!(change(&cli, &args, "2", "again")["changed"], false);
    let path = mono.join("android");
    let narrowed = ["configure", "--id", id, "--root", path.to_str().unwrap()];
    let configured = change(&cli, &narrowed, "2", "narrow");
    assert_eq!(configured["discovery"]["added"], json!(["android"]));
    fs::rename(&path, mono.join("moved")).unwrap();
    assert_eq!(change(&cli, &narrowed, "2", "narrow"), configured);
    let updated = change(
        &cli,
        &["update", "--id", id, "--name", "Renamed"],
        "3",
        "rename",
    );
    assert_eq!(updated["group"]["config"], configured["group"]["config"]);
}

#[test]
fn scoped_workflow_and_run_receive_the_correct_project_configuration() {
    let cli = Cli::new();
    let root = cli.0.path();
    repository(root);
    let initial = change(&cli, &["create", "--name", "First"], "0", "first");
    let first = initial["currentId"].as_str().unwrap();
    let config = cli.input(json!({"defaultAgent":"Default","checks":["回归"],
        "roles":["仅参考","跳过","开发"],"skills":["ui"],"conventions":"校验主题",
        "bindings":[{"platform":"ohos","directory":root,"agent":"Mobile","buildCommand":"build-app"},
                    {"platform":"android","directory":root},{"platform":"shared","directory":root}]}));
    let second = change(
        &cli,
        &["create", "--name", "Second", "--input", &config],
        "1",
        "second",
    );
    let id = second["group"]["id"].as_str().unwrap();
    assert_eq!(second["currentId"], first);
    let input = cli.input(
        json!({"name":"UI","nodes":[{"key":"main","name":"入口","solution":"使用原生导航"}]}),
    );
    let result = cli.run(&[
        "--project",
        id,
        "workflow",
        "generate",
        "--input",
        &input,
        "--revision",
        "2",
        "--request-id",
        "generate",
    ]);
    let flow = result["workflow"].as_str().unwrap();
    assert_eq!(cli.run(&["workflow", "list"])["workflows"], json!([]));
    cli.call(&["workflow", "get", "--id", flow], Some("not_found"));
    cli.call(
        &["workflow", "diff", "--request-id", "generate"],
        Some("not_found"),
    );
    let graph = &cli.run(&["--project", id, "workflow", "get", "--id", flow])["workflow"];
    let node = &graph["nodes"][0];
    assert_eq!(graph["roles"], second["group"]["roles"]);
    assert_eq!(node["checks"], json!(["回归"]));
    assert_eq!(node["agent"], "Default");
    let run = cli.run(&[
        "--project",
        id,
        "run",
        "start",
        "--workflow",
        flow,
        "--draft",
        "--revision",
        "3",
        "--node",
        node["id"].as_str().unwrap(),
        "--plan",
        node["live"][2].as_str().unwrap(),
        "--platform",
        "ohos",
        "--request-id",
        "run",
    ]);
    let job = run["run"].as_str().unwrap();
    assert_eq!(cli.run(&["run", "list"]), json!([]));
    cli.call(
        &["--project", first, "run", "get", "--run", job],
        Some("not_found"),
    );
    let record = cli.run(&["run", "get", "--run", job]);
    assert_eq!(record["input"]["groupId"], id);
    assert_eq!(record["preferredAgent"], "Mobile");
    let dev = &record["input"]["context"]["development"];
    assert_eq!(dev["bindings"][0]["buildCommand"], "build-app");
    assert_eq!(dev["bindings"][1]["role"], "仅参考");
    assert_eq!(dev["bindings"][2]["role"], "公共");
    assert_eq!(dev["skills"], json!(["ui"]));
    cli.run(&[
        "--project",
        id,
        "task",
        "claim",
        "--run",
        job,
        "--agent",
        "Mobile",
        "--request-id",
        "claim",
    ]);
    let patch = cli.input(json!({"remove":["business"],"moveTo":"technical"}));
    let changed = change(
        &cli,
        &["categories", "--id", id, "--input", &patch],
        "3",
        "move",
    );
    assert_eq!(changed["staleRuns"], json!([]));
    assert_eq!(
        cli.db().run_context(job).unwrap()["planning"]["id"],
        "technical"
    );
    assert_eq!(cli.db().run(job).unwrap()["input"], record["input"]);
    let patch = cli.input(json!({"conventions":"新规范"}));
    let update = ["update", "--id", id, "--input", &patch];
    let preview = change(&cli, &[&update[..], &["--dry-run"]].concat(), "4", "change");
    assert_eq!(preview["staleRuns"], json!([job]));
    assert_eq!(cli.db().run(job).unwrap()["status"], "claimed");
    change(&cli, &update, "4", "change");
    assert_eq!(cli.db().run(job).unwrap()["status"], "stale");
    assert_eq!(cli.db().run(job).unwrap()["input"], record["input"]);
    assert_eq!(cli.db().read().unwrap().project.group_id, first);
}

#[test]
fn restore_handles_empty_workspace_and_reused_names_without_merging() {
    let cli = Cli::new();
    let group = change(&cli, &["create", "--name", "Café"], "0", "first");
    let id = group["currentId"].as_str().unwrap();
    cli.run(&[
        "workflow",
        "create",
        "--name",
        "UI",
        "--revision",
        "1",
        "--request-id",
        "flow",
    ]);
    change(&cli, &["archive", "--id", id], "2", "archive");
    assert_eq!(
        cli.run(&["workflow", "list"]),
        json!({"revision":3,"workflows":[]})
    );
    let second = change(&cli, &["create", "--name", "Cafe\u{301}"], "3", "second");
    cli.call(
        &[
            "project",
            "restore",
            "--id",
            id,
            "--revision",
            "4",
            "--request-id",
            "duplicate",
        ],
        Some("invalid_input"),
    );
    let restored = change(
        &cli,
        &["restore", "--id", id, "--name", "Original"],
        "4",
        "renamed",
    );
    assert_eq!(restored["currentId"], second["currentId"]);
    assert_eq!(cli.db().read().unwrap().project.flows.len(), 0);
    change(&cli, &["switch", "--id", id], "5", "switch");
    let project = cli.db().read().unwrap().project;
    assert_eq!(project.flows.len(), 1);
    assert_eq!(project.project, "Original");
    assert_eq!(project.preferences["current"], project.flows[0].draft.id);
}

#[test]
fn non_mobile_project_inherits_targets_and_appends_without_reindexing() {
    let cli = Cli::new();
    let root = cli.0.path().canonicalize().unwrap();
    fs::write(root.join("package.json"), r#"{"dependencies":{"vue":"3"}}"#).unwrap();
    fs::write(root.join("go.mod"), "module backend").unwrap();
    let config = cli.input(json!({"platforms":["web"]}));
    let group = change(
        &cli,
        &["create", "--name", "Web", "--input", &config],
        "0",
        "new",
    );
    let id = group["currentId"].as_str().unwrap();
    let spec = cli.input(
        json!({"name":"网页","nodes":[{"key":"a","name":"导航","solution":"菜单"},{"key":"b"}]}),
    );
    let first = cli.run(&[
        "workflow",
        "generate",
        "--input",
        &spec,
        "--revision",
        "1",
        "--request-id",
        "gen",
    ]);
    let flow = first["workflow"].as_str().unwrap();
    let configured = change(
        &cli,
        &["configure", "--id", id, "--root", root.to_str().unwrap()],
        "2",
        "scan",
    );
    assert_eq!(
        configured["group"]["config"]["platforms"],
        json!(["web", "go"])
    );
    let original = cli.db().read().unwrap().project.flows.remove(0).draft;
    assert_eq!(original.roles, ["开发"]);
    assert_eq!(original.nodes[0].plans[0].targets, vec![0]);
    for invalid in ["go,web", "web,web", "web,go,go"] {
        cli.call(
            &[
                "workflow",
                "update",
                "--id",
                flow,
                "--platforms",
                invalid,
                "--revision",
                "3",
                "--request-id",
                "append",
            ],
            Some("invalid_input"),
        );
    }
    cli.run(&[
        "workflow",
        "update",
        "--id",
        flow,
        "--platforms",
        "web,go",
        "--revision",
        "3",
        "--request-id",
        "append",
    ]);
    let graph = cli.db().read().unwrap().project.flows.remove(0).draft;
    assert_eq!(graph.nodes[0].live[0], original.nodes[0].live[0]);
    assert_eq!(graph.nodes[0].live[1], original.nodes[0].live[0]);
    assert_eq!(graph.nodes[0].plans[0].targets, vec![0, 1]);
    assert_eq!(graph.nodes[1].live, vec![None, None]);
    assert_eq!(graph.nodes[1].states, ["unconfigured", "unconfigured"]);
    let ready = cli.run(&["node", "ready", "--workflow", flow, "--platform", "go"]);
    assert_eq!(ready["ready"].as_array().unwrap().len(), 1);
}

#[test]
fn scan_rules_are_scoped_and_do_not_write_to_the_target() {
    let cli = Cli::new();
    let folder = cli.0.path().join("game");
    for path in ["Assets", "ProjectSettings", "Packages"] {
        fs::create_dir_all(folder.join(path)).unwrap();
    }
    let root = folder.to_str().unwrap();
    let rules = json!([{"id":"unity","name":"Unity","detect":{
        "directories":["Assets","ProjectSettings"],"files":["Packages/manifest.json"]}}]);
    let file = cli.input(rules.clone());
    let scan = ["project", "scan", "--root", root, "--rules", &file];
    assert_eq!(cli.run(&scan)["candidates"], json!([]));
    fs::write(folder.join("Packages/manifest.json"), "{}").unwrap();
    assert_eq!(
        cli.run(&scan)["candidates"][0]["binding"]["platform"],
        "unity"
    );
    assert!(!cli.0.path().join("test.db").exists());
    let config = cli.input(json!({"scanRules":rules, "platforms":["editor"]}));
    let group = change(
        &cli,
        &["create", "--name", "Game", "--input", &config],
        "0",
        "make",
    );
    let id = group["currentId"].as_str().unwrap();
    assert_eq!(
        cli.run(&["project", "scan", "--root", root])["candidates"],
        json!([])
    );
    let matches = cli.run(&["--project", id, "project", "scan", "--root", root]);
    assert!(
        matches["candidates"][0]["evidence"]
            .as_str()
            .unwrap()
            .contains("Unity")
    );
    let updated = change(
        &cli,
        &["configure", "--id", id, "--root", root],
        "1",
        "bind",
    );
    assert_eq!(updated["discovery"]["added"], json!(["unity"]));
    assert_eq!(updated["group"]["roles"], json!(["跳过", "开发"]));
    assert!(updated["group"]["config"]["bindings"][0]["repository"].is_null());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
    for path in ["../input.json", "/absolute", "a//b", "a\\b", ""] {
        cli.input(json!([{"id":"unity","detect":{"files":[path]}}]));
        cli.call(&scan, Some("invalid_input"));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(folder.join("Packages"), folder.join("linked")).unwrap();
        cli.input(json!([{"id":"unity","detect":{"files":["linked/manifest.json"]}}]));
        assert_eq!(cli.run(&scan)["candidates"], json!([]));
    }
}
