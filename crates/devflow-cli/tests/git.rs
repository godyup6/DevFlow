mod common;

use common::Cli;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn git(path: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn setup() -> (Cli, PathBuf) {
    let cli = Cli::new();
    let root = cli.0.path().canonicalize().unwrap();
    let repo = root.join("client repo");
    fs::create_dir_all(repo.join("mobile")).unwrap();
    fs::create_dir_all(repo.join("reference")).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "DevFlow test"]);
    git(&repo, &["config", "user.email", "tests@example.invalid"]);
    fs::write(repo.join("mobile/笔记 列表.ets"), "start\nA\nend\n").unwrap();
    fs::write(repo.join("mobile/old.kt"), "old\n").unwrap();
    fs::write(repo.join("reference/Panel.swift"), "read only\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "baseline"]);
    let panel = json!({"id":"panel","name":"笔记列表","agent":"Test","checks":["回归"],"icon":"LayoutGrid",
    "states":["done","done","done"],"live":[0,0,0],"x":0,"y":0,"plans":[
        {"id":"a","title":"A","description":"列表","targets":[0,1,2]},
        {"id":"b","title":"B","description":"网格","targets":[2],"base":0,"draft":true}
    ]});
    let mut child = panel.clone();
    child["id"] = json!("test");
    cli.db()
        .import(
            &json!({"project":"mobile","flows":[{
                "id":"flow","name":"notes","type":0,"mode":0,"roles":["跳过","仅参考","开发"],
                "nodes":[panel,child],"edges":[["panel","test"]]
            }]})
            .to_string(),
        )
        .unwrap();
    let id = cli.db().read().unwrap().project.group_id;
    let config = cli.input(json!({"worktreeDir":root.join("任务 空间"),"bindings":[
        {"directory":repo.join("mobile"),"platform":"ohos"},
        {"directory":repo.join("reference"),"platform":"ios"}]}));
    cli.run(&[
        "project",
        "update",
        "--id",
        &id,
        "--input",
        &config,
        "--revision",
        "1",
        "--request-id",
        "group",
    ]);
    (cli, repo)
}

#[cfg(unix)]
#[test]
fn codex_development_writes_in_the_checkout_and_excludes_reference_directories() {
    use std::os::unix::fs::PermissionsExt;
    let (cli, repo) = setup();
    let mock = cli.0.path().join("mock codex");
    fs::write(&mock,r#"#!/bin/sh
set -eu
case "$*" in
    "exec --help") echo 'resume --json --sandbox --cd --add-dir'; exit 0;;
esac
cat > task-input
echo "$*" > args
echo '{"type":"thread.started","thread_id":"11f5401a-ea52-4252-b064-41dc82d35465"}'
echo '{"type":"item.completed","item":{"type":"agent_message","text":{"status":"failed","summary":"构建产物缺失","next":"重新构建"}}}'
echo '{"type":"turn.completed"}'
exit 2
"#).unwrap();
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o755)).unwrap();
    cli.run(&[
        "agent",
        "configure",
        "--provider",
        "codex",
        "--task-network-access",
        "true",
        "--path",
        mock.to_str().unwrap(),
        "--revision",
        "2",
        "--request-id",
        "network",
    ]);
    let task = cli.run(&[
        "run",
        "start",
        "--draft",
        "--workflow",
        "flow",
        "--node",
        "panel",
        "--platform",
        "ohos",
        "--plan",
        "b",
        "--rerun",
        "--revision",
        "3",
        "--request-id",
        "begin",
    ]);
    let run = task["run"].as_str().unwrap();
    cli.run(&[
        "agent",
        "execute",
        "--run",
        run,
        "--provider",
        "codex",
        "--mode",
        "cli",
        "--foreground",
    ]);
    let row = cli.db().run(run).unwrap();
    assert_eq!(row["status"], "failed");
    assert_eq!(row["result"]["summary"], "构建产物缺失");
    assert!(row["failureNotice"].is_null());
    let cwd = Path::new(
        row["workspace"]["bindings"][0]["directory"]
            .as_str()
            .unwrap(),
    );
    let args = fs::read_to_string(cwd.join("args")).unwrap();
    assert!(args.contains(&format!("--sandbox workspace-write --cd {}", cwd.display())));
    assert!(args.contains("sandbox_workspace_write.network_access=true"));
    assert!(!args.contains(repo.to_str().unwrap()));
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    let prompt = fs::read_to_string(cwd.join("task-input")).unwrap();
    assert!(prompt.contains("恢复锁定依赖"));
}

#[test]
fn resume_preserves_uncommitted_work_and_rejects_a_moved_git_base() {
    let (cli, repo) = setup();
    let (run, lease, path) = claim(&cli, "2");
    let owner: devflow_core::Ownership = serde_json::from_value(lease).unwrap();
    let mut db = cli.db();
    fs::write(path.join("unfinished.txt"), "keep me").unwrap();
    let report = json!({"status":"failed","summary":"需要依赖","failureKind":"environment","next":"恢复依赖"});
    db.task(
        "failure",
        &owner,
        devflow_core::Action::Submit(report.clone()),
    )
    .unwrap();
    let old = db.run(&run).unwrap();
    assert_eq!(old["failureKind"], "environment");
    assert_eq!(old["canResumeWorkspace"], true);
    let group = db.read().unwrap().project.group_id;
    let cfg = cli.input(json!({"bindings":[
        {"platform":"ohos","directory":repo.join("mobile"),"preparation":"恢复锁定依赖"},
        {"platform":"ios","directory":repo.join("reference")}]}));
    cli.run(&[
        "project",
        "update",
        "--id",
        &group,
        "--input",
        &cfg,
        "--revision",
        "2",
        "--request-id",
        "prepare",
    ]);
    let args = [
        "run",
        "retry",
        "--run",
        &run,
        "--reuse-workspace",
        "--request-id",
        "reuse",
    ];
    let next = cli.run(&args);
    assert_eq!(cli.run(&args), next);
    let next = next["run"].as_str().unwrap();
    let (lease, actual) = acquire(&cli, next);
    assert_eq!(actual, path);
    assert_eq!(lease["environment"][0]["preparation"], "恢复锁定依赖");
    assert_eq!(
        fs::read_to_string(path.join("unfinished.txt")).unwrap(),
        "keep me"
    );
    assert_ne!(lease["attempt"], owner.attempt);
    assert!(
        db.task("old", &owner, devflow_core::Action::Heartbeat)
            .is_err()
    );
    assert_eq!(db.run(&run).unwrap()["result"], old["result"]);
    let new_owner = serde_json::from_value(lease).unwrap();
    db.task("again", &new_owner, devflow_core::Action::Submit(report))
        .unwrap();
    git(&repo, &["commit", "--allow-empty", "-qm", "new baseline"]);
    assert!(
        db.retry_with_workspace("stale", next, None, "", true)
            .is_err()
    );
    let fresh = db.retry_run("new", next, None, "").unwrap();
    let (_, new_path) = acquire(&cli, fresh["run"].as_str().unwrap());
    assert_ne!(path, new_path);
    assert!(!new_path.join("unfinished.txt").exists());
}

#[test]
fn environment_probe_uses_the_checkout_and_partitions_caches_by_lock_and_toolchain() {
    let (cli, repo) = setup();
    let id = cli.db().read().unwrap().project.group_id;
    let cfg=cli.input(json!({"bindings":[
        {"platform":"ohos","directory":repo.join("mobile"),"preparation":"恢复锁定依赖",
        "requiredTools":["git"],"dependencyPaths":["deps"],"lockFile":"mobile/old.kt","toolchain":"test-1"},
        {"platform":"ios","directory":repo.join("reference"),"requiredTools":["no-such-reference-tool"]}]}));
    cli.run(&[
        "project",
        "update",
        "--id",
        &id,
        "--input",
        &cfg,
        "--revision",
        "2",
        "--request-id",
        "env",
    ]);
    let network = cli.input(json!({"taskNetwork":"deny"}));
    cli.run(&[
        "node",
        "update",
        "--workflow",
        "flow",
        "--node",
        "panel",
        "--revision",
        "3",
        "--request-id",
        "network",
        "--input",
        &network,
    ]);
    let (run, lease, dir) = claim(&cli, "4");
    let db = cli.db();
    assert_eq!(
        db.run_context(&run).unwrap()["taskDefinition"]["taskNetwork"],
        "deny"
    );
    let mut row = db.run(&run).unwrap();
    let first = &lease["environment"][0];
    assert_eq!(first["directory"], json!(dir));
    assert_eq!(first["missingDependencies"], json!(["deps"]));
    assert_eq!(first["preparation"], "恢复锁定依赖");
    assert_eq!(first["cacheKey"].as_str().unwrap().len(), 64);
    assert_eq!(
        db.check_environment(&row).unwrap()[0]["cacheKey"],
        first["cacheKey"]
    );
    fs::write(dir.join("old.kt"), "lock version 2").unwrap();
    assert_ne!(
        db.check_environment(&row).unwrap()[0]["cacheKey"],
        first["cacheKey"]
    );
    fs::write(dir.join("old.kt"), "old\n").unwrap();
    row["workspace"]["bindings"][0]["toolchain"] = json!("test-2");
    assert_ne!(
        db.check_environment(&row).unwrap()[0]["cacheKey"],
        first["cacheKey"]
    );
    row["workspace"]["bindings"][0]["requiredTools"] = json!(["devflow-no-such-tool"]);
    assert!(
        db.check_environment(&row)
            .unwrap_err()
            .to_string()
            .contains("devflow-no-such-tool")
    );
    row["workspace"]["bindings"][0]["minFreeMb"] = json!(u32::MAX);
    assert!(
        db.check_environment(&row)
            .unwrap_err()
            .to_string()
            .contains("磁盘空间不足")
    );
}

fn claim(cli: &Cli, revision: &str) -> (String, Value, PathBuf) {
    let start = cli.run(&[
        "run",
        "start",
        "--draft",
        "--workflow",
        "flow",
        "--node",
        "panel",
        "--platform",
        "ohos",
        "--plan",
        "b",
        "--rerun",
        "--revision",
        revision,
        "--request-id",
        &format!("start-{revision}"),
    ]);
    let run = start["run"].as_str().unwrap();
    let request = format!("claim-{run}");
    let args = [
        "task",
        "claim",
        "--run",
        run,
        "--agent",
        "Test",
        "--request-id",
        &request,
    ];
    let lease = cli.run(&args);
    assert_eq!(cli.run(&args), lease);
    let workspace = &lease["workspace"];
    assert_eq!(workspace["bindings"][1]["role"], "仅参考");
    let path = PathBuf::from(workspace["bindings"][0]["directory"].as_str().unwrap());
    assert!(path.starts_with(cli.0.path().canonicalize().unwrap().join("任务 空间")));
    (run.into(), lease, path)
}

fn submit(cli: &Cli, lease: &Value) {
    let input = cli.input(
        json!({"status":"completed","summary":"更新笔记列表","evidence":["回归通过"],
        "files":[{"path":"wrong.ets","lines":"999"}]}),
    );
    let id = format!("submit-{}", lease["attempt"]);
    let args = [
        "task",
        "submit",
        "--attempt",
        lease["attempt"].as_str().unwrap(),
        "--generation",
        "1",
        "--input",
        &input,
        "--request-id",
        &id,
    ];
    let result = cli.run(&args);
    assert_eq!(result["status"], "review");
    assert_eq!(cli.run(&args), result);
}

fn accept<'a>(run: &'a str, revision: &'a str, id: &'a str) -> Vec<&'a str> {
    vec![
        "task",
        "review",
        "--run",
        run,
        "--accept",
        "--revision",
        revision,
        "--request-id",
        id,
    ]
}

fn rollback<'a>(plan: &'a str, revision: &'a str, id: &'a str) -> Vec<&'a str> {
    vec![
        "plan",
        "rollback",
        "--workflow",
        "flow",
        "--node",
        "panel",
        "--platform",
        "ohos",
        "--plan",
        plan,
        "--revision",
        revision,
        "--request-id",
        id,
    ]
}

fn swarm_child(cli: &Cli, nodes: Value) -> String {
    let mut db = cli.db();
    let edit = devflow_core::author::Edit::Subflow {
        parent: devflow_core::ParentPlan {
            workflow: "flow".into(),
            node: "panel".into(),
            plan: "b".into(),
        },
        definition: serde_json::from_value(json!({
            "enhancement":"swarm", "mode":"semi", "nodes":nodes
        }))
        .unwrap(),
    };
    let created = db
        .edit(db.revision().unwrap(), "attach", edit, false)
        .unwrap();
    created["workflow"].as_str().unwrap().into()
}

fn begin(cli: &Cli, child: &str) -> Vec<String> {
    let mut db = cli.db();
    let batch = db
        .run_workflow("begin", child, db.revision().unwrap(), true, &[], "")
        .unwrap();
    batch["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["run"].as_str().unwrap().into())
        .collect()
}

fn acquire(cli: &Cli, run: &str) -> (Value, PathBuf) {
    let lease = cli
        .db()
        .claim(&format!("claim-{run}"), run, "Test")
        .unwrap();
    assert!(lease["workspaceError"].is_null(), "{lease}");
    let work = PathBuf::from(
        lease["workspace"]["bindings"][0]["directory"]
            .as_str()
            .unwrap(),
    );
    (lease, work)
}

fn approve(cli: &Cli, run: &str) -> Value {
    let revision = cli.db().revision().unwrap().to_string();
    cli.run(&accept(run, &revision, &format!("approve-{run}")))
}

#[test]
fn dynamic_split_freezes_parent_work_before_child_integration() {
    let (cli, repo) = setup();
    let mut db = cli.db();
    let graph = devflow_core::author::Edit::Generate(
        serde_json::from_value(json!({
            "name":"自动分层","mode":"semi","enhancement":"swarm","roles":["跳过","仅参考","开发"],
            "nodes":[{"key":"module","name":"模块","solution":"实现"}]
        }))
        .unwrap(),
    );
    let flow = db.edit(2, "generate", graph, false).unwrap();
    let parent = begin(&cli, flow["workflow"].as_str().unwrap()).remove(0);
    let (owner, work) = acquire(&cli, &parent);
    fs::write(work.join("parent.kt"), "before").unwrap();
    let spec = devflow_core::SwarmEdit::Split(
        serde_json::from_value(json!({
            "nodes":[{"key":"view","name":"布局","solution":"开发"}]
        }))
        .unwrap(),
    );
    let split = db
        .plan_swarm(
            "split",
            &serde_json::from_value(owner).unwrap(),
            3,
            spec,
            false,
        )
        .unwrap();
    fs::write(work.join("parent.kt"), "late").unwrap();
    let child = split["runs"][0]["run"].as_str().unwrap();
    let (lease, child_work) = acquire(&cli, child);
    fs::write(child_work.join("child.kt"), "child").unwrap();
    submit(&cli, &lease);
    let receipt = approve(&cli, child);
    assert_eq!(receipt["next"]["run"], parent, "{receipt}");
    let integration = db.claim("parent-again", &parent, "Test").unwrap();
    let path = PathBuf::from(
        integration["workspace"]["bindings"][0]["directory"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(
        fs::read_to_string(path.join("parent.kt")).unwrap(),
        "before"
    );
    assert_eq!(fs::read_to_string(path.join("child.kt")).unwrap(), "child");
    assert!(!repo.join("mobile/child.kt").exists());
    db.task(
        "integrate",
        &serde_json::from_value(integration).unwrap(),
        devflow_core::Action::Submit(json!({"status":"completed","summary":"集成"})),
    )
    .unwrap();
    approve(&cli, &parent);
    assert_eq!(
        fs::read_to_string(repo.join("mobile/parent.kt")).unwrap(),
        "before"
    );
    assert_eq!(
        fs::read_to_string(repo.join("mobile/child.kt")).unwrap(),
        "child"
    );
}

#[test]
fn swarm_siblings_and_join_reach_the_target_only_after_parent_acceptance() {
    let (cli, repo) = setup();
    let child = swarm_child(
        &cli,
        json!([
            {"key":"left","name":"布局","solution":"实现布局"},
            {"key":"right","name":"图标","solution":"添加图标"},
            {"key":"join","name":"合并","solution":"联合验收","dependsOn":["left","right"]}
        ]),
    );
    let initial = git(&repo, &["rev-parse", "HEAD"]);
    let runs = begin(&cli, &child);
    assert_eq!(runs.len(), 2);
    let (left, a) = acquire(&cli, &runs[0]);
    fs::write(a.join("one.kt"), "left").unwrap();
    let (right, b) = acquire(&cli, &runs[1]);
    assert_ne!(a, b);
    assert!(!b.join("one.kt").exists());
    assert_eq!(git(&a, &["rev-parse", "HEAD"]), initial);
    assert_eq!(git(&b, &["rev-parse", "HEAD"]), initial);
    fs::write(b.join("two.kt"), "right").unwrap();
    submit(&cli, &left);
    submit(&cli, &right);
    let first = approve(&cli, &runs[0]);
    let stage = first["git"][0]["stage"]["reference"].as_str().unwrap();
    let tip = git(&repo, &["rev-parse", stage]);
    assert_eq!(first["git"][0]["new"], tip);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), initial);
    let row = cli.db().run(&runs[0]).unwrap();
    assert_eq!(row["codeLinks"][0]["source"], json!(a.join("one.kt")));

    let revision = cli.db().revision().unwrap().to_string();
    let request = accept(&runs[1], &revision, "second");
    cli.call(&request, Some("invalid_input"));
    let preview = cli.run(&[request.as_slice(), &["--dry-run"]].concat());
    assert_eq!(preview["git"][0]["recheck"], true);
    assert_eq!(git(&repo, &["rev-parse", stage]), tip);
    let result = cli.run(&[request.as_slice(), &["--verified-head", &tip]].concat());
    let join = result["next"]["run"].as_str().unwrap();
    let (lease, work) = acquire(&cli, join);
    assert!(work.join("one.kt").exists() && work.join("two.kt").exists());
    submit(&cli, &lease);
    let mailbox = ["agent", "inbox", "--workflow", "flow"];
    assert_eq!(cli.run(&mailbox)["messages"], json!([]));
    approve(&cli, join);
    let messages = cli.run(&mailbox)["messages"].take();
    assert_eq!(messages.as_array().unwrap().len(), 1);
    assert_eq!(messages[0]["kind"], "subflow_complete");
    assert_eq!(messages[0]["sourceWorkflow"], child);
    assert_eq!(messages[0]["tasks"], 3);
    cli.run(&[
        "agent",
        "ack",
        "--workflow",
        "flow",
        "--message",
        messages[0]["id"].as_str().unwrap(),
        "--reply",
        "开始集成",
        "--request-id",
        "integration",
    ]);
    let child_mail = cli.run(&["agent", "inbox", "--workflow", &child]);
    assert!(
        child_mail["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["kind"] == "reply"
                && m["summary"] == "开始集成"
                && m["recipientRun"].is_null())
    );
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), initial);
    let (parent, lease, work) = claim(&cli, &cli.db().revision().unwrap().to_string());
    assert!(work.join("one.kt").exists() && work.join("two.kt").exists());
    assert_eq!(
        lease["workspace"]["repositories"][0]["incoming"]["reference"],
        stage
    );
    submit(&cli, &lease);
    assert!(!repo.join("mobile/one.kt").exists());
    approve(&cli, &parent);
    assert!(repo.join("mobile/one.kt").exists() && repo.join("mobile/two.kt").exists());
    cli.run(&rollback(
        "a",
        &cli.db().revision().unwrap().to_string(),
        "undo",
    ));
    assert!(!repo.join("mobile/one.kt").exists() && !repo.join("mobile/two.kt").exists());
    assert_eq!(git(&repo, &["rev-parse", stage]), result["git"][0]["new"]);
}

#[test]
fn swarm_late_claim_keeps_the_batch_base_and_retry_takes_the_integrated_tip() {
    let (cli, repo) = setup();
    let child = swarm_child(
        &cli,
        json!([
            {"key":"a","name":"方案一","solution":"实现布局"},
            {"key":"b","name":"方案二","solution":"更新布局"}
        ]),
    );
    let runs = begin(&cli, &child);
    let (first, a) = acquire(&cli, &runs[0]);
    fs::write(a.join("old.kt"), "first\n").unwrap();
    submit(&cli, &first);
    let accepted = approve(&cli, &runs[0]);
    let (late, b) = acquire(&cli, &runs[1]);
    assert_eq!(fs::read_to_string(b.join("old.kt")).unwrap(), "old\n");
    fs::write(b.join("old.kt"), "other\n").unwrap();
    submit(&cli, &late);
    let mut db = cli.db();
    let mut decision = devflow_core::Decision {
        run: runs[1].clone(),
        revision: db.revision().unwrap(),
        accept: true,
        note: String::new(),
    };
    let conflict = db
        .review_run_as("preview", &decision, None, true)
        .unwrap_err();
    assert!(conflict.to_string().contains("old.kt"), "{conflict}");
    decision.accept = false;
    decision.note = conflict.to_string();
    db.review_run("reject", &decision).unwrap();
    let retry = db.retry_run("retry", &runs[1], None, "").unwrap();
    let run = retry["run"].as_str().unwrap();
    let (lease, work) = acquire(&cli, run);
    assert_eq!(
        lease["workspace"]["repositories"][0]["base"],
        accepted["git"][0]["new"]
    );
    assert_eq!(fs::read_to_string(work.join("old.kt")).unwrap(), "first\n");
    fs::write(work.join("old.kt"), "first and other\n").unwrap();
    submit(&cli, &lease);
    approve(&cli, run);
    assert_eq!(
        fs::read_to_string(repo.join("mobile/old.kt")).unwrap(),
        "old\n"
    );
}

#[test]
fn swarm_partial_multi_repo_acceptance_resumes_once_after_restart() {
    let (cli, repo) = setup();
    let second = repo.parent().unwrap().join("second repo");
    git(
        &repo,
        &["clone", "-q", "--local", ".", second.to_str().unwrap()],
    );
    let mut db = cli.db();
    let state = db.read().unwrap();
    let change = devflow_core::GroupChange::Update {
        id: state.project.group_id,
        name: None,
        config: Some(json!({"bindings":[
            {"platform":"ohos","directory":repo.join("mobile")},
            {"platform":"ohos","directory":second.join("mobile")},
            {"platform":"ios","directory":repo.join("reference")}
        ]})),
    };
    db.change_group("second", state.revision, change, false)
        .unwrap();
    let child = swarm_child(
        &cli,
        json!([{"key":"left","name":"跨仓","solution":"同时更新"}]),
    );
    let runs = begin(&cli, &child);
    let run = &runs[0];
    let (lease, _) = acquire(&cli, run);
    for binding in lease["workspace"]["bindings"].as_array().unwrap() {
        if binding["role"] == "开发" {
            let root = Path::new(binding["directory"].as_str().unwrap());
            fs::write(root.join("both.kt"), "done").unwrap();
        }
    }
    submit(&cli, &lease);
    let revision = db.revision().unwrap().to_string();
    let request = accept(run, &revision, "partial");
    let preview = cli.run(&[request.as_slice(), &["--dry-run"]].concat());
    assert_eq!(preview["git"].as_array().unwrap().len(), 2);
    let reference = preview["git"][1]["stage"]["reference"].as_str().unwrap();
    let lock = second.join(".git").join(format!("{reference}.lock"));
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "locked").unwrap();
    cli.call(&request, Some("invalid_input"));
    drop(db);
    let pending = cli.run(&["git", "status"]);
    assert_eq!(pending[0]["phase"], "pending", "{pending}");
    assert_eq!(pending[0]["progress"], 1);
    assert_eq!(
        pending[0]["updates"][0]["current"],
        preview["git"][0]["new"]
    );
    assert_eq!(
        pending[0]["updates"][1]["current"],
        preview["git"][1]["old"]
    );
    fs::remove_file(lock).unwrap();
    let result = cli.run(&["git", "resume", "--request-id", "partial"]);
    assert_eq!(result["status"], "accepted");
    assert_eq!(result, cli.run(&request));
    assert_eq!(cli.db().git_status().unwrap().as_array().unwrap().len(), 1);
    for path in [&repo, &second] {
        assert_eq!(
            git(path, &["show", &format!("{reference}:mobile/both.kt")]),
            "done"
        );
        assert!(!path.join("mobile/both.kt").exists());
    }
}

#[test]
fn swarm_parent_resolves_a_child_conflict_in_the_isolated_index() {
    let (cli, repo) = setup();
    let child = swarm_child(
        &cli,
        json!([{"key":"left","name":"布局","solution":"更新布局"}]),
    );
    let runs = begin(&cli, &child);
    let (lease, work) = acquire(&cli, &runs[0]);
    fs::write(work.join("old.kt"), "child\n").unwrap();
    submit(&cli, &lease);
    approve(&cli, &runs[0]);
    fs::write(repo.join("mobile/old.kt"), "local\n").unwrap();
    git(&repo, &["commit", "-qam", "local change"]);
    let (parent, lease, work) = claim(&cli, &cli.db().revision().unwrap().to_string());
    assert_eq!(
        lease["workspace"]["repositories"][0]["conflicts"],
        json!(["mobile/old.kt"])
    );
    let input = cli.input(json!({"status":"completed","summary":"合并","evidence":["验证"]}));
    cli.call(
        &[
            "task",
            "submit",
            "--attempt",
            lease["attempt"].as_str().unwrap(),
            "--generation",
            "1",
            "--input",
            &input,
            "--request-id",
            "unmerged",
        ],
        Some("invalid_input"),
    );
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    fs::write(work.join("old.kt"), "resolved\n").unwrap();
    git(&work, &["add", "old.kt"]);
    submit(&cli, &lease);
    approve(&cli, &parent);
    assert_eq!(
        fs::read_to_string(repo.join("mobile/old.kt")).unwrap(),
        "resolved\n"
    );
}

fn run_plan(cli: &Cli, workflow: &str, plan_index: usize) -> String {
    let mut db = cli.db();
    let state = db.read().unwrap();
    let flow = state
        .project
        .flows
        .iter()
        .find(|f| f.draft.id == workflow)
        .unwrap();
    let node = &flow.draft.nodes[0];
    let start = serde_json::from_value(json!({
        "workflow":workflow,"revision":state.revision,"scope":"single","draft":true,"rerun":true,
        "targets":[{"node":node.id,"platform":"ohos","plan":node.plans[plan_index].id}]
    }))
    .unwrap();
    db.start_runs(&format!("start-{}-{workflow}", state.revision), &start)
        .unwrap()[0]["run"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn nested_stages_promote_one_level_and_rollback_only_the_consumed_delta() {
    let (cli, repo) = setup();
    let child = swarm_child(
        &cli,
        json!([{"key":"a","name":"布局","solution":"更新布局"}]),
    );
    let mut db = cli.db();
    let state = db.read().unwrap();
    let node = &state
        .project
        .flows
        .iter()
        .find(|f| f.draft.id == child)
        .unwrap()
        .draft
        .nodes[0];
    let edit = devflow_core::author::Edit::Subflow {
        parent:devflow_core::ParentPlan{
            workflow:child.clone(),node:node.id.clone(),plan:node.plans[0].id.clone()
        },
        definition:serde_json::from_value(json!({"nodes":[
            {"key":"b","name":"卡片","solution":"绘制卡片","plans":[{"title":"大图","description":"图片"}]}
        ]})).unwrap(),
    };
    let created = db.edit(state.revision, "leaf", edit, false).unwrap();
    let leaf = created["workflow"].as_str().unwrap();
    let run = run_plan(&cli, leaf, 0);
    let (lease, work) = acquire(&cli, &run);
    fs::write(work.join("card.kt"), "v1").unwrap();
    submit(&cli, &lease);
    let first = approve(&cli, &run);
    let second = run_plan(&cli, leaf, 1);
    let (lease, work) = acquire(&cli, &second);
    fs::write(work.join("card.kt"), "v2").unwrap();
    submit(&cli, &lease);
    let version = approve(&cli, &second);
    let reference = version["git"][0]["stage"]["reference"].as_str().unwrap();

    let promote = |flow: &str, index, expected: &str| {
        let run = run_plan(&cli, flow, index);
        let (lease, work) = acquire(&cli, &run);
        assert_eq!(fs::read_to_string(work.join("card.kt")).unwrap(), expected);
        submit(&cli, &lease);
        approve(&cli, &run)
    };
    let mid = promote(&child, 0, "v2");
    assert_ne!(mid["git"][0]["stage"]["reference"], reference);
    assert!(!repo.join("mobile/card.kt").exists());
    promote("flow", 1, "v2");
    fs::write(repo.join("mobile/later.kt"), "local").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "unrelated"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let rollback = serde_json::from_value(json!({
        "workflow":leaf,"node":first["node"],"plan":first["plan"],"platform":"ohos",
        "revision":db.revision().unwrap(),"expectedHeads":[version["git"][0]["new"]]
    }))
    .unwrap();
    db.rollback_plan("undo-leaf", &rollback, false).unwrap();
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git(&repo, &["show", &format!("{reference}:mobile/card.kt")]),
        "v1"
    );
    promote(&child, 0, "v1");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    promote("flow", 1, "v1");
    assert_eq!(
        fs::read_to_string(repo.join("mobile/card.kt")).unwrap(),
        "v1"
    );
    assert_eq!(
        fs::read_to_string(repo.join("mobile/later.kt")).unwrap(),
        "local"
    );
}

#[test]
fn delivery_uses_reviewed_message_and_configured_identity_without_publishing_the_snapshot() {
    let (cli, repo) = setup();
    let (run, lease, work) = claim(&cli, "2");
    assert!(
        lease["reportProtocol"]["instructions"]
            .as_str()
            .unwrap()
            .contains("commitMessage")
    );
    fs::write(work.join("old.kt"), "updated\n").unwrap();
    git(&repo, &["config", "user.email", ""]);
    let submit = |message: Value, error: Option<&str>| {
        let report = cli.input(json!({"status":"completed","summary":"更新笔记","evidence":["已测试"],"commitMessage":message}));
        cli.call(
            &[
                "task",
                "submit",
                "--attempt",
                lease["attempt"].as_str().unwrap(),
                "--generation",
                "1",
                "--input",
                &report,
                "--request-id",
                "deliver",
            ],
            error,
        )
    };
    for value in [
        json!(false),
        json!("  "),
        json!("bad\0title"),
        json!(format!("DevFlow {run} · 方案快照")),
    ] {
        submit(value, Some("invalid_input"));
    }
    let suggestion = "feat(notes): 展示笔记网格";
    assert_eq!(submit(json!(suggestion), None)["status"], "review");
    let request = accept(&run, "2", "apply");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let error = cli.call(&request, Some("invalid_input"));
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("git config user.email")
    );
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    let row = cli.db().run(&run).unwrap();
    assert_eq!(row["status"], "review");
    let archive = &row["result"]["git"][0];
    let snapshot = archive["commit"].as_str().unwrap();
    assert_eq!(
        git(
            &repo,
            &["rev-parse", archive["reference"].as_str().unwrap()]
        ),
        snapshot
    );
    git(&repo, &["config", "user.email", "author@example.invalid"]);
    git(&repo, &["config", "committer.name", "Integrator"]);
    git(&repo, &["config", "committer.email", "ci@example.invalid"]);
    let preview = cli.run(&[request.as_slice(), &["--dry-run"]].concat());
    assert_eq!(preview["git"][0]["commitMessage"], suggestion);
    assert_eq!(preview["git"][0]["snapshot"], snapshot);
    assert_ne!(preview["git"][0]["new"], snapshot);
    let message = "feat(notes): 调整笔记网格\n\n保留列表模式";
    let edited = [request.as_slice(), &["--commit-message", message]].concat();
    let preview = cli.run(&[edited.as_slice(), &["--dry-run"]].concat());
    assert_eq!(preview["git"][0]["commitMessage"], message);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    let result = cli.run(&edited);
    assert_eq!(result, cli.run(&edited));
    cli.call(&request, Some("request_mismatch"));
    let delivery = &result["git"][0];
    assert_eq!(delivery["snapshot"], snapshot);
    assert_eq!(delivery["author"], "DevFlow test <author@example.invalid>");
    assert_eq!(delivery["committer"], "Integrator <ci@example.invalid>");
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%an <%ae>"]),
        delivery["author"]
    );
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%cn <%ce>"]),
        delivery["committer"]
    );
    assert_eq!(git(&repo, &["log", "-1", "--format=%B"]), message);
    assert_eq!(git(&repo, &["rev-parse", "HEAD^"]), head);
    assert_eq!(
        git(&repo, &["rev-parse", "HEAD^{tree}"]),
        git(&repo, &["rev-parse", &format!("{snapshot}^{{tree}}")])
    );
    let applied = git(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(applied, delivery["new"]);
    assert_eq!(
        cli.db().git_commit("flow", &applied).unwrap()["commitMessage"],
        message
    );
    let row = cli.db().run(&run).unwrap();
    assert_eq!(row["review"]["git"][0], *delivery);
    assert_eq!(row["result"]["git"][0], *archive);
    assert_eq!(row["result"]["commitMessage"], suggestion);
}

#[test]
fn acceptance_without_changes_needs_no_identity_or_empty_commit() {
    let (cli, repo) = setup();
    let (run, lease, _) = claim(&cli, "2");
    git(&repo, &["config", "user.name", ""]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    submit(&cli, &lease);
    let result = cli.run(&accept(&run, "2", "accept"));
    assert_eq!(result["status"], "accepted");
    assert_eq!(result["git"][0]["old"], head);
    assert_eq!(result["git"][0]["new"], head);
    assert!(result["git"][0].get("commitMessage").is_none());
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
}

#[test]
fn git_approval_and_repeated_rollback_only_change_the_chosen_platform() {
    let (cli, repo) = setup();
    let file = repo.join("mobile/笔记 列表.ets");
    let (run, lease, work) = claim(&cli, "2");
    fs::write(work.join("笔记 列表.ets"), "start\nB\nextra\nend\n").unwrap();
    fs::rename(work.join("old.kt"), work.join("next.kt")).unwrap();
    fs::write(work.join("image.bin"), [0, 1, 0]).unwrap();
    fs::write(work.join("Jenkinsfile"), "pipeline {\n}\n").unwrap();
    fs::write(work.join("data.flowdsl"), "entry\n").unwrap();
    fs::write(work.join("invalid.txt"), [0xff, 0xfe]).unwrap();
    submit(&cli, &lease);
    let row = cli.db().run(&run).unwrap();
    let files = row["result"]["files"].as_array().unwrap();
    assert!(
        files
            .iter()
            .any(|f| f["kind"] == "renamed" && f["oldPath"] == "mobile/old.kt")
    );
    assert!(files.iter().any(|f| f["binary"] == true));
    assert!(
        files
            .iter()
            .any(|f| f["lines"] == "2-3" && f["oldLines"] == "2")
    );
    assert_eq!(row["result"]["reportedFiles"][0]["lines"], "999");
    let request = accept(&run, "2", "accept-b");
    let preview = cli.run(&[request.as_slice(), &["--dry-run"]].concat());
    assert!(
        preview["git"][0]["diff"]
            .as_str()
            .unwrap()
            .contains("+extra")
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "start\nA\nend\n");
    let approved = cli.run(&request);
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "[ohos] 笔记列表");
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%ae"]),
        "tests@example.invalid"
    );
    assert_eq!(approved["verifyNodes"], json!(["test"]));
    assert_eq!(cli.run(&request), approved);
    let details = cli.db().run(&run).unwrap();
    let reviewed = details["review"]["git"][0]["files"].as_array().unwrap();
    assert!(
        reviewed
            .iter()
            .any(|file| file["path"] == "mobile/invalid.txt" && file["linkSkipped"].is_string())
    );
    let linked = details["codeLinks"].as_array().unwrap();
    assert!(
        linked
            .iter()
            .any(|l| l["name"] == "Jenkinsfile" && l["lines"] == "1-2")
    );
    assert!(linked.iter().any(|l| l["name"] == "data.flowdsl"));
    assert!(
        !linked
            .iter()
            .any(|l| l["name"] == "image.bin" || l["name"] == "invalid.txt")
    );
    let link = details["codeLinks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == "笔记 列表.ets")
        .unwrap();
    let snapshot = Path::new(link["snapshot"].as_str().unwrap());
    assert_eq!(snapshot.is_symlink(), link["linkKind"] == "symlink");
    assert!(snapshot.metadata().unwrap().permissions().readonly());
    let (fix, lease, work) = claim(&cli, "3");
    fs::write(work.join("笔记 列表.ets"), "start\nfixed\nend\n").unwrap();
    submit(&cli, &lease);
    cli.run(&accept(&fix, "3", "fix"));
    fs::write(repo.join("other.txt"), "keep me").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "unrelated"]);
    let request = rollback("a", "4", "restore");
    let restored = cli.run(&request);
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%s"]),
        "revert(ohos): 笔记列表 → A"
    );
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%ce"]),
        "tests@example.invalid"
    );
    assert_eq!(cli.run(&request), restored);
    assert_eq!(fs::read_to_string(&file).unwrap(), "start\nA\nend\n");
    assert_eq!(
        fs::read_to_string(snapshot).unwrap(),
        "start\nB\nextra\nend\n"
    );
    assert!(repo.join("other.txt").is_file() && repo.join("mobile/old.kt").is_file());
    assert!(!repo.join("mobile/image.bin").exists());
    let graph = cli.run(&["workflow", "get", "--id", "flow"]);
    assert_eq!(
        graph["workflow"]["nodes"][0]["live"],
        json!(["a", "a", "a"])
    );
    cli.run(&rollback("b", "5", "redo"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "start\nfixed\nend\n");
    fs::write(&file, "start\nlater\nend\n").unwrap();
    git(&repo, &["commit", "-qam", "other task"]);
    let before = git(&repo, &["rev-parse", "HEAD"]);
    let error = cli.call(&rollback("a", "6", "overlap"), Some("invalid_input"));
    assert!(error["message"].as_str().unwrap().contains("冲突"));
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), before);
    assert_eq!(cli.db().revision().unwrap(), 6);
}

#[test]
fn approval_rechecks_submitted_files_and_requires_verification_after_target_moves() {
    let (cli, repo) = setup();
    let (run, lease, work) = claim(&cli, "2");
    fs::remove_file(work.join("old.kt")).unwrap();
    submit(&cli, &lease);
    let request = accept(&run, "2", "approve");
    fs::write(work.join("late.kt"), "late").unwrap();
    cli.call(&request, Some("invalid_input"));
    fs::remove_file(work.join("late.kt")).unwrap();
    fs::write(repo.join("unrelated"), "new").unwrap();
    cli.call(&request, Some("invalid_input"));
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "new"]);
    cli.call(&request, Some("invalid_input"));
    let preview = cli.run(&[request.as_slice(), &["--dry-run"]].concat());
    assert_eq!(preview["git"][0]["recheck"], true);
    assert_eq!(preview["git"][0]["files"][0]["kind"], "deleted");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    cli.run(&[request.as_slice(), &["--verified-head", &head]].concat());
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "[ohos] 笔记列表");
    assert_eq!(git(&repo, &["rev-parse", "HEAD^"]), head);
    let trial = preview["git"][0]["new"].as_str().unwrap();
    assert_eq!(
        git(&repo, &["rev-parse", "HEAD^{tree}"]),
        git(&repo, &["rev-parse", &format!("{trial}^{{tree}}")])
    );
    assert!(repo.join("unrelated").is_file());
    let result = cli.db().run(&run).unwrap();
    let snapshot = result["codeLinks"][0]["snapshot"].as_str().unwrap();
    assert_eq!(fs::read_to_string(snapshot).unwrap(), "old\n");
    assert!(!repo.join("mobile/old.kt").exists());
}

#[test]
fn automatic_recheck_tracks_the_latest_target_and_replays_once() {
    let (cli, repo) = setup();
    let mut db = cli.db();
    let mut state = db.read().unwrap();
    let graph = &mut state.project.flows[0].draft;
    graph.enhancement = devflow_core::Enhancement::Swarm;
    graph.mode = 2;
    graph.nodes[0].extra.insert(
        "acceptance".into(),
        json!({"mode":"auto","reviewer":"QA","maxRepairs":1}),
    );
    let rev = db.save(state.revision, state.project).unwrap();
    let (run, first, root) = claim(&cli, &rev.to_string());
    let file = "笔记 列表.ets";
    fs::write(root.join(file), "B\n").unwrap();
    let take = |id: &str| {
        cli.run(&[
            "task",
            "claim",
            "--agent",
            "QA",
            "--run",
            &run,
            "--request-id",
            id,
        ])
    };
    let post = |lease: &Value, report: Value, id: &str, error: Option<&str>| {
        cli.call(
            &[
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
            ],
            error,
        )
    };
    let advance = |name: &str| {
        fs::write(repo.join(name), name).unwrap();
        git(&repo, &["add", name]);
        git(&repo, &["commit", "-qm", name]);
        git(&repo, &["rev-parse", "HEAD"])
    };
    let passed = json!({"status":"completed","summary":"通过","commitMessage":"QA","checks":[
        {"name":"回归","status":"passed","summary":"验收通过"}]});
    let developed = json!({"status":"completed","summary":"已开发","commitMessage":"feat(notes): 增加网格模式","integrationCheck":{"round":40}});
    post(&first, developed, "develop", None);
    let verify = take("verify");
    let tip = advance("one.txt");
    let queued = post(&verify, passed.clone(), "checked", None);
    assert_eq!(queued["status"], "queued", "{queued}");
    assert_eq!(queued["phase"], "verify");
    assert_eq!(queued["integrationCheck"]["repositories"][0]["old"], tip);
    assert_eq!(post(&verify, passed.clone(), "checked", None), queued);
    assert_eq!(db.run(&run).unwrap()["repairs"], 0);
    let first_trial = take("trial");
    let checkout = PathBuf::from(
        first_trial["workspace"]["repositories"][0]["root"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(
        git(&checkout, &["rev-parse", "HEAD"]),
        queued["integrationCheck"]["repositories"][0]["new"]
    );
    assert!(checkout.join("one.txt").is_file());
    assert_eq!(
        fs::read_to_string(checkout.join("mobile").join(file)).unwrap(),
        "B\n"
    );
    fs::write(checkout.join("one.txt"), "unexpected").unwrap();
    post(
        &first_trial,
        passed.clone(),
        "trial-report",
        Some("invalid_input"),
    );
    fs::write(checkout.join("one.txt"), "one.txt").unwrap();
    let next = advance("two.txt");
    cli.run(&["swarm", "pause", "--id", "flow"]);
    assert_eq!(
        post(&first_trial, passed.clone(), "trial-report", None)["autoPending"],
        true
    );
    assert!(db.recover_acceptance().unwrap().is_empty());
    cli.run(&["swarm", "resume", "--id", "flow"]);
    let last = take("last");
    assert_eq!(last["integrationCheck"]["round"], 2);
    let trial = &last["integrationCheck"]["repositories"][0];
    assert_eq!(trial["old"], next);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), next);
    let accepted = post(&last, passed.clone(), "confirmed", None);
    assert_eq!(accepted["status"], "accepted", "{accepted}");
    assert_eq!(post(&last, passed, "confirmed", None), accepted);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), trial["new"]);
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%s"]),
        "feat(notes): 增加网格模式"
    );
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%ce"]),
        "tests@example.invalid"
    );
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]), "4");
    assert_eq!(db.run(&run).unwrap()["generation"], 4);
}

#[test]
fn independent_checks_repair_the_frozen_commit_and_apply_once() {
    let (cli, repo) = setup();
    let mut db = cli.db();
    let mut state = db.read().unwrap();
    let graph = &mut state.project.flows[0].draft;
    graph.mode = 2;
    let node = &mut graph.nodes[0];
    node.extra.insert(
        "acceptance".into(),
        json!({
            "mode":"auto","reviewer":"QA","maxRepairs":1,
            "rules":{"回归":{"evidence":"log"}}
        }),
    );
    let rev = db.save(state.revision, state.project).unwrap();
    let (run, first, root) = claim(&cli, &rev.to_string());
    let file = "笔记 列表.ets";
    let original = repo.join("mobile").join(file);
    fs::write(root.join(file), "B\n").unwrap();
    let acquire = |agent: &str, request: &str| {
        cli.run(&[
            "task",
            "claim",
            "--agent",
            agent,
            "--run",
            &run,
            "--request-id",
            request,
        ])
    };
    let submit = |lease: &Value, report: Value, id: &str, error: Option<&str>| {
        cli.call(
            &[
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
            ],
            error,
        )
    };
    let developed = json!({"summary":"实现网格","status":"completed","evidence":["完成自检"]});
    assert_eq!(
        submit(&first, developed.clone(), "built", None)["phase"],
        "verify"
    );
    cli.call(
        &[
            "task",
            "claim",
            "--agent",
            "Test",
            "--run",
            &run,
            "--request-id",
            "wrong-agent",
        ],
        Some("invalid_input"),
    );
    let verify = acquire("QA", "verify");
    let source = |lease: &Value| {
        PathBuf::from(
            lease["workspace"]["bindings"][0]["directory"]
                .as_str()
                .unwrap(),
        )
        .join(file)
    };
    assert_ne!(source(&verify), root.join(file));
    assert_eq!(fs::read_to_string(source(&verify)).unwrap(), "B\n");
    let failed = json!({"summary":"发现问题","status":"completed","checks":[
        {"name":"回归","status":"failed","summary":"缺少底部间距"}]});
    let repair = submit(&verify, failed.clone(), "feedback", None);
    assert_eq!(repair["phase"], "repair");
    assert_eq!(submit(&verify, failed, "feedback", None), repair);
    fs::write(source(&verify), "late edit\n").unwrap();
    let fix = acquire("Test", "fix");
    assert_eq!(fs::read_to_string(source(&fix)).unwrap(), "B\n");
    fs::write(source(&fix), "B fixed\n").unwrap();
    submit(&fix, developed, "fixed", None);
    let final_check = acquire("QA", "second");
    let path = PathBuf::from(final_check["artifactDir"].as_str().unwrap()).join("测试.log");
    fs::write(&path, "PASS").unwrap();
    let passed = json!({"status":"completed","summary":"已复验","checks":[
        {"name":"回归","status":"passed","summary":"间距正确","files":["测试.log"]}]});
    fs::write(source(&final_check), "unexpected").unwrap();
    submit(
        &final_check,
        passed.clone(),
        "approve",
        Some("invalid_input"),
    );
    assert_eq!(fs::read_to_string(&original).unwrap(), "start\nA\nend\n");
    fs::write(source(&final_check), "B fixed\n").unwrap();
    let accepted = submit(&final_check, passed.clone(), "approve", None);
    assert_eq!(accepted["status"], "accepted");
    assert!(accepted["next"].is_null());
    assert_eq!(fs::read_to_string(original).unwrap(), "B fixed\n");
    fs::write(path, "changed").unwrap();
    assert_eq!(submit(&final_check, passed, "approve", None), accepted);
    let detail = db.run(&run).unwrap();
    assert_eq!(detail["repairs"], 1);
    assert_eq!(detail["result"]["files"].as_array().unwrap().len(), 1);
    let attachment = &detail["result"]["verification"]["checks"][0]["files"][0];
    let export = cli.0.path().join("export.log");
    cli.run(&[
        "run",
        "artifact",
        "--run",
        &run,
        "--id",
        attachment["id"].as_str().unwrap(),
        "--output",
        export.to_str().unwrap(),
    ]);
    assert_eq!(fs::read_to_string(export).unwrap(), "PASS");
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]), "2");
}
