use crate::{Error, Graph, Node, PlanRef, Result, model::dependency_targets, runs::activity};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Eligible {
    workflows: HashMap<String, &'static str>,
    upstream: HashSet<String>,
}

impl Eligible {
    pub fn reason(&self, workflow: &str, run: &str) -> Option<&'static str> {
        self.workflows
            .get(workflow)
            .copied()
            .or_else(|| self.upstream.contains(run).then_some("downstream"))
    }
}

fn accepted<'a>(graph: &Graph, node: &'a Node, index: usize) -> Option<&'a str> {
    if node.unconfigured || node.states.get(index)? != "done" {
        return None;
    }
    node.extra.get("acceptedRuns")?[graph.platforms[index].name()].as_str()
}

// An edge can cross platforms. Use the same dependency mapping as task
// scheduling and require every consuming target to have accepted this run.
fn upstream(db: &Connection, graph: &Graph, ready: &mut HashSet<String>) -> Result<()> {
    let nodes: HashMap<_, _> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut consumers = HashMap::new();
    let mut consumed = db.prepare_cached(
        "SELECT 1 FROM runs r, json_each(r.input,'$.context.upstream') u
         WHERE r.id=?1 AND r.status='accepted' AND r.workflow=?2 AND u.value->>'$.acceptedRun'=?3
           AND NOT EXISTS(SELECT 1 FROM runs n WHERE n.workflow=r.workflow AND n.node=r.node
             AND n.platform=r.platform AND n.status IN ('queued','claimed','review'))",
    )?;
    for [from, to] in &graph.edges {
        let parent = *nodes.get(from.as_str()).ok_or(Error::Stale)?;
        let child = *nodes.get(to.as_str()).ok_or(Error::Stale)?;
        let roles = parent.roles(&graph.platforms, &graph.roles);
        for (i, role) in child
            .roles(&graph.platforms, &graph.roles)
            .iter()
            .enumerate()
        {
            if role != "开发" {
                continue;
            }
            for source in dependency_targets(&roles, i) {
                let Some(run) = accepted(graph, parent, source) else {
                    continue;
                };
                let passed = consumers.entry(run).or_insert(true);
                *passed &= match accepted(graph, child, i) {
                    Some(id) => consumed.exists([id, &graph.id, run])?,
                    None => false,
                };
            }
        }
    }
    ready.extend(
        consumers
            .into_iter()
            .filter(|(_, done)| *done)
            .map(|(id, _)| id.to_owned()),
    );
    Ok(())
}

pub(super) fn eligible(db: &Connection, scope: Option<&str>) -> Result<Eligible> {
    let mut ready = Eligible::default();
    let mut active = db.prepare_cached(
        "SELECT 1 FROM runs WHERE workflow=? AND status IN ('queued','claimed','review')",
    )?;
    let mut integration = db.prepare_cached(
        "SELECT 1 FROM runs WHERE id=?1 AND status='accepted'
         AND input->>'$.context.subflow.workflow'=?2 AND input->'$.context.subflow.tasks'=?3",
    )?;
    for project in activity::active_projects(db, scope)?.values() {
        for flow in &project.flows {
            let graph = &flow.draft;
            let owner = graph.parent.as_ref().map(|link| link.workflow.as_str());
            if scope.is_some_and(|id| graph.id != id && owner != Some(id)) {
                continue;
            }
            let participants = project.participants(graph)?;
            let complete = graph
                .subflow_result(&participants)
                .ok()
                .flatten()
                .filter(|_| !participants.is_empty());
            let idle = !active.exists([&graph.id])?;
            if let Some(link) = &graph.parent {
                // A child graph reaching its last node only makes the parent's
                // integration runnable. Wait for acceptance of that exact plan.
                let Some(result) = complete.filter(|_| idle) else {
                    continue;
                };
                let parent = project.ancestors(graph)?.first().ok_or(Error::Stale)?.1;
                let (node, _) = link.resolve(parent)?;
                let tasks = result["tasks"].to_string();
                let mut integrated = true;
                for i in participants {
                    let run = accepted(parent, node, i);
                    if !matches!(&node.live[i], Some(PlanRef::Id(id)) if id == &link.plan)
                        || !integration.exists([run, Some(&graph.id), Some(&tasks)])?
                    {
                        integrated = false;
                        break;
                    }
                }
                if integrated {
                    ready.workflows.insert(graph.id.clone(), "parent");
                }
            } else if complete.is_some() && idle {
                ready.workflows.insert(graph.id.clone(), "workflow");
            } else {
                upstream(db, graph, &mut ready.upstream)?;
            }
        }
    }
    Ok(ready)
}
