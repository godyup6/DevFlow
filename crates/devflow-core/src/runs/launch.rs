use super::{AgentSession, Execution, workflow};
use crate::{
    Error, Result, Store,
    author::{Definition, Edit, apply_edit, describe_nodes},
    groups::swarm::{Workspace, unique_name},
    storage::read_project,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmLaunch {
    pub roots: Vec<PathBuf>,
    pub definition: Definition,
    pub instruction: String,
    pub coordinator: Option<AgentSession>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub native: bool,
    pub execution: Execution,
    pub reviewer: Option<String>,
    pub max_repairs: u8,
    pub revision: Option<u64>,
}

impl Store {
    pub fn swarm_discovery(&self, roots: &[PathBuf]) -> Result<Value> {
        let workspace = Workspace::discover(self, roots)?;
        Ok(json!({
            "stage":"planning","revision":workspace.revision,"projectId":workspace.project,
            "project":workspace.name,"directories":workspace.scope,"discovery":workspace.scan,
            "defaultAgent":workspace.config.default_agent,"checks":workspace.config.checks,
            "workflowCategories":workspace.config.workflow_categories,
            "sourcePolicy":workspace.config.source_policy,
            "platforms":workspace.config.platforms,"roles":workspace.config.roles(),
            "bindings":workspace.config.bindings.iter().filter(|b|workspace.scope.get(&b.platform)
                .is_some_and(|paths|paths.contains(&b.directory))).collect::<Vec<_>>(),
            "next":"根据当前需求和工程生成带 checks 的任务依赖图，用 swarm it --input 提交。单项任务可直接传入目标。"
        }))
    }

    pub fn launch_swarm(
        &mut self,
        request_id: &str,
        spec: SwarmLaunch,
        preview: bool,
    ) -> Result<Value> {
        self.launch_swarm_from_host(request_id, spec, preview, false)
    }

    pub fn launch_swarm_from_host(
        &mut self,
        request_id: &str,
        mut spec: SwarmLaunch,
        preview: bool,
        online: bool,
    ) -> Result<Value> {
        let request = json!({"swarmIt":spec});
        if let Some(result) =
            Self::request_receipt(&self.0, request_id, request.clone(), preview)?.1
        {
            return Ok(result);
        }
        spec.execution.validate()?;
        if spec.native && spec.coordinator.is_none() {
            return Err(Error::invalid(
                "登记原生子代理能力需要绑定当前总 Agent 会话",
            ));
        }
        let workspace = Workspace::discover(self, &spec.roots)?;
        if let Some(revision) = spec.revision {
            crate::storage::check_revision(&self.0, revision)?;
        }
        spec.definition
            .prepare_swarm(&workspace, spec.reviewer.as_deref(), spec.max_repairs)?;
        self.write_request(request_id, request, preview, |tx| {
            let group = workspace.apply(tx, request_id)?;
            let group_id = group["group"]["id"].as_str().ok_or(Error::Stale)?;
            // Work in the matched group without switching the desktop's current group.
            let pin = tx.execute("INSERT OR IGNORE INTO group_scope VALUES(1,?)", [group_id])?;
            let state = read_project(tx)?;
            let base = spec
                .definition
                .config
                .name
                .as_deref()
                .ok_or_else(|| Error::invalid("请提供工作流名称"))?;
            let existing = state
                .project
                .flows
                .iter()
                .filter(|flow| flow.draft.archived_at.is_none())
                .map(|flow| flow.draft.name.clone());
            let name = unique_name(base, existing);
            spec.definition.config.name = Some(name.clone());
            if (online || spec.native)
                && let Some(session) = &spec.coordinator
            {
                super::collaboration::register_host(tx, session, 90, spec.native)?;
            }
            let edit = match spec.coordinator {
                Some(session) => Edit::GenerateBound {
                    definition: spec.definition,
                    session,
                },
                None => Edit::Generate(spec.definition),
            };
            // The outer request rolls the whole transaction back for a preview.
            let creation = apply_edit(tx, state.revision, request_id, edit, false, false)?;
            if creation["validation"]["complete"] != true {
                return Err(Error::invalid(format!(
                    "请补齐任务配置后再启动 Swarm。{}",
                    creation["validation"]
                )));
            }
            if !creation["staleRuns"].as_array().is_some_and(Vec::is_empty) {
                return Err(Error::invalid(
                    "创建工作流将影响其他在途任务，请检查项目配置",
                ));
            }
            let id = creation["workflow"].as_str().ok_or(Error::Stale)?;
            let revision = creation["revision"].as_u64().ok_or(Error::Stale)?;
            let project = read_project(tx)?.project;
            let graph = &project
                .flows
                .iter()
                .find(|flow| flow.draft.id == id)
                .ok_or(Error::Stale)?
                .draft;
            let nodes = describe_nodes(graph);
            let mut result = json!({
                "requestId": request_id, "dryRun": preview, "projectId": group_id,
                "project": workspace.name, "projectCreated": workspace.project.is_none(),
                "configurationChanged": group["changed"], "directories": workspace.scope,
                "workflow": id, "name": name, "enhancement": "swarm", "mode": "auto",
                "planning":graph.planning(&workspace.config),
                "sourcePolicy":graph.source_policy.unwrap_or(workspace.config.source_policy),
                "nativeProvider":super::collaboration::native_provider(tx,id)?,
                "revision": if preview {workspace.revision} else {revision},
                "mainAgent": creation["mainAgent"], "nodeIds": creation["nodeIds"],
                "nodes": nodes, "edges": graph.edges, "platforms": graph.platforms,
                "roles": graph.roles, "limits": super::swarm::limits(graph, &workspace.config),
                "execution": spec.execution
            });
            if let Some(children) = creation.get("subflows") {
                result["subflows"] = children.clone();
            }
            let queued = workflow::schedule(
                tx,
                id,
                revision,
                true,
                &[],
                &spec.instruction,
                Some(spec.execution),
            )?;
            if preview {
                let runs = queued["runs"].as_array().ok_or(Error::Stale)?;
                result["wouldQueue"] = super::cascade::preview(runs);
            } else {
                result["instanceId"] = queued["instanceId"].clone();
                result["runs"] = queued["runs"].clone();
            }
            if pin > 0 {
                tx.execute("DELETE FROM group_scope", [])?;
            }
            Ok(result)
        })
    }
}
