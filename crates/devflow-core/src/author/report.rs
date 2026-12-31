use std::collections::BTreeMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Error, Graph, Project, Result};

type CompletedTargets = BTreeMap<(String, String, usize), Value>;

pub(super) fn completed_targets(project: &Project) -> CompletedTargets {
    let mut targets = CompletedTargets::new();
    for flow in &project.flows {
        let graph = &flow.draft;
        for node in &graph.nodes {
            let roles = node.roles(&graph.platforms, &graph.roles);
            for (i, state) in node.states.iter().enumerate() {
                if state == "done" && roles[i] == "开发" {
                    let platform = graph.platforms[i].name();
                    targets.insert(
                        (graph.id.clone(), node.id.clone(), i),
                        json!({
                            "workflow":graph.id,"node":node.id,"name":node.name,"platform":platform,
                            "run":node.extra.get("acceptedRuns").and_then(|runs|runs.get(platform))
                        }),
                    );
                }
            }
        }
    }
    targets
}

pub(super) fn affected_results(project: &Project, mut completed: CompletedTargets) -> Value {
    let mut affected = Vec::new();
    for flow in &project.flows {
        let graph = &flow.draft;
        for node in &graph.nodes {
            let roles = node.roles(&graph.platforms, &graph.roles);
            for (i, state) in node.states.iter().enumerate() {
                if roles[i] != "开发" {
                    continue;
                }
                // Entries left in the map after this pass have left the development scope.
                let previous = completed.remove(&(graph.id.clone(), node.id.clone(), i));
                if let Some(item) = previous
                    && state == "verify"
                {
                    affected.push(item);
                }
            }
        }
    }
    for mut removed in completed.into_values() {
        removed["removed"] = json!(true);
        affected.push(removed);
    }
    Value::Array(affected)
}

pub(super) fn confirm_impact(
    result: &mut Value,
    request_id: &str,
    revision: u64,
    confirmation: Option<Value>,
) -> Result<()> {
    let mut impact = json!({"workflow":result["workflow"],"requestId":request_id,"revision":revision,
        "changes":result["changes"],"staleRuns":result["staleRuns"],"affectedResults":result["affectedResults"]});
    if let Some(children) = result.get("subflows") {
        // Keep the full trees on the Rust side of the comparison. WebKit
        // round-trips coordinates such as 0.0 as integers, changing JSON equality.
        let digest = Sha256::digest(serde_json::to_vec(children)?);
        impact["subflowsDigest"] = json!(digest.as_slice());
    }
    if let Some(expected) = confirmation {
        if impact != expected {
            return Err(Error::invalid("变更内容或受影响的运行已变化，请重新预览"));
        }
    } else {
        result["confirmation"] = impact;
    }
    Ok(())
}

pub(crate) fn validate(graph: &Graph) -> Result<Value> {
    let excluded = graph.blocked()?;
    let mut unconfigured = Vec::new();
    let mut blocked = Vec::new();
    let mut incomplete_plans = Vec::new();
    let mut issues = Vec::new();
    for node in &graph.nodes {
        let roles = node.roles(&graph.platforms, &graph.roles);
        if node.unconfigured {
            let mut missing = Vec::new();
            if !roles.iter().any(|r| r == "开发") {
                missing.push("targetRoles");
            }
            if node.target_directories.values().any(Vec::is_empty) {
                missing.push("targetDirectories");
            }
            if node.name.trim().is_empty() {
                missing.push("name");
            }
            if node
                .extra
                .get("solution")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty())
            {
                missing.push("solution");
            }
            if node.checks.is_empty() {
                missing.push("checks");
            }
            unconfigured.push(json!({"id":node.id, "name":node.name, "missing":missing}));
        } else if excluded.contains(node.id.as_str()) {
            blocked.push(&node.id);
        }
        if node.agent.trim().is_empty() || node.checks.iter().any(|s| s.trim().is_empty()) {
            issues.push(json!({"node":node.id,"reason":"缺少执行 Agent 或存在空验收项"}));
        }
        for plan in &node.plans {
            if plan.unconfigured {
                incomplete_plans.push(json!({"node":node.id, "plan":plan.id}));
            } else if plan.draft && !plan.targets.iter().any(|&i| roles[i] == "开发") {
                issues.push(
                    json!({"node":node.id,"plan":plan.id,"reason":"候选方案缺少可执行的开发平台"}),
                );
            }
        }
    }
    let count = graph.nodes.len();
    let publishable = graph.archived_at.is_none() && count > excluded.len();
    Ok(json!({
        "nodes":count, "edges":graph.edges.len(), "archived":graph.archived_at.is_some(),
        "publishable":publishable, "includedNodes":if publishable {count-excluded.len()} else {0},
        "complete":publishable && excluded.is_empty() && incomplete_plans.is_empty() && issues.is_empty(),
        "unconfigured":unconfigured, "blocked":blocked, "unconfiguredPlans":incomplete_plans,
        "issues":issues
    }))
}

// Compare authoring fields with stable identities. A release may contain
// embedded images, while a draft refers to a local image table.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Item {
    Workflow,
    Node(String),
    Plan(String, String),
    Edge(String, String),
}

fn fields(source: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|&k| source.get(k).map(|v| (k.into(), v.clone())))
            .collect(),
    )
}

fn items(graph: &Value) -> BTreeMap<Item, Value> {
    let mut items = BTreeMap::new();
    if graph.is_null() {
        return items;
    }
    items.insert(
        Item::Workflow,
        fields(
            graph,
            &[
                "name",
                "type",
                "categoryId",
                "splitRule",
                "mode",
                "platforms",
                "roles",
                "archivedAt",
                "parent",
                "maxSubflowDepth",
                "enhancement",
                "maxConcurrency",
                "maxPerProvider",
                "sourcePolicy",
                "worktreeMode",
                "assistance",
            ],
        ),
    );
    for node in graph["nodes"].as_array().into_iter().flatten() {
        let id = node["id"].as_str().unwrap_or_default().to_owned();
        items.insert(
            Item::Node(id.clone()),
            fields(
                node,
                &[
                    "name",
                    "goal",
                    "requirements",
                    "materials",
                    "inheritAgent",
                    "targetRoles",
                    "targetDirectories",
                    "taskNetwork",
                    "worktreeMode",
                    "icon",
                    "agent",
                    "checks",
                    "skills",
                    "acceptance",
                    "solution",
                    "unconfigured",
                    "live",
                ],
            ),
        );
        for plan in node["plans"].as_array().into_iter().flatten() {
            let plan_id = plan["id"].as_str().unwrap_or_default().to_owned();
            items.insert(
                Item::Plan(id.clone(), plan_id),
                fields(
                    plan,
                    &[
                        "title",
                        "description",
                        "diagram",
                        "note",
                        "agent",
                        "base",
                        "targets",
                        "version",
                        "unconfigured",
                        "draft",
                        "pendingTargets",
                        "abandoned",
                    ],
                ),
            );
        }
    }
    for edge in graph["edges"].as_array().into_iter().flatten() {
        let from = edge[0].as_str().unwrap_or_default();
        let to = edge[1].as_str().unwrap_or_default();
        items.insert(Item::Edge(from.into(), to.into()), edge.clone());
    }
    items
}

fn change(item: &Item, before: Option<&Value>, after: Option<&Value>) -> Value {
    let mut entry = match item {
        Item::Workflow => json!({"entity":"workflow"}),
        Item::Node(node) => json!({"entity":"node","node":node}),
        Item::Plan(node, plan) => json!({"entity":"plan","node":node,"plan":plan}),
        Item::Edge(from, to) => json!({"entity":"edge","from":from,"to":to}),
    };
    entry["action"] = json!(if before.is_none() {
        "add"
    } else if after.is_none() {
        "remove"
    } else {
        "update"
    });
    if let Some(value) = before {
        entry["before"] = value.clone();
    }
    if let Some(value) = after {
        entry["after"] = value.clone();
    }
    entry
}

// Planning preferences can change without invalidating a published child task.
pub(crate) fn matches_release(before: &Value, after: &Graph) -> Result<bool> {
    let definition = |graph: &Value| {
        let mut entries = items(graph);
        if let Some(Value::Object(flow)) = entries.get_mut(&Item::Workflow) {
            flow.remove("categoryId");
            flow.remove("splitRule");
        }
        entries
    };
    Ok(definition(before) == definition(&serde_json::to_value(after)?))
}

pub(crate) fn diff(before: &Value, after: &Graph) -> Result<Vec<Value>> {
    let mut old = items(before);
    let mut changes = Vec::new();
    for (item, value) in items(&serde_json::to_value(after)?) {
        let previous = old.remove(&item);
        if previous.as_ref() != Some(&value) {
            changes.push(change(&item, previous.as_ref(), Some(&value)));
        }
    }
    for (item, value) in old {
        changes.push(change(&item, Some(&value), None));
    }
    Ok(changes)
}
