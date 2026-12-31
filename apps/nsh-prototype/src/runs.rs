//! Local run records for the native interaction prototype. Paths are display strings.
use crate::{
    flows::{Dialog, Flow, Role},
    graph::{Phase, sample},
    workspace::{Board, Task},
};
use nsh_core::prelude::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Worktree {
    Isolated,
    Shared,
}

impl Worktree {
    pub fn label(self) -> &'static str {
        match self {
            Self::Isolated => "按任务独立",
            Self::Shared => "同仓串行共享",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Reviewer {
    #[default]
    Main,
    User,
    Off,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Scope {
    Background,
    Action,
    #[default]
    Stage,
    Task,
}

#[derive(Clone, PartialEq)]
pub struct Verifier {
    pub provider: &'static str,
    pub session: String,
    pub cwd: String,
}

#[derive(Clone, PartialEq)]
pub struct Policy {
    pub reviewer: Reviewer,
    pub scope: Scope,
    pub auto_resume: bool,
    pub remember: bool,
    pub background: [bool; 3],
    pub foreground: [bool; 3],
    pub device_tests: bool,
    pub verifier: Option<Verifier>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            reviewer: Reviewer::Main,
            scope: Scope::Stage,
            auto_resume: true,
            remember: false,
            background: [false; 3],
            foreground: [false; 3],
            device_tests: false,
            verifier: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Snapshot,
    Cache,
    Clean,
    Protected(&'static str),
    Removed,
    CacheCleared,
    Restored,
}

impl Space {
    pub fn label(self) -> &'static str {
        match self {
            Self::Snapshot => "已核对验收快照",
            Self::Cache => "仅构建缓存",
            Self::Clean => "干净工作树",
            Self::Protected(reason) => reason,
            Self::Removed => "已回收工作树",
            Self::CacheCleared => "已清理构建缓存",
            Self::Restored => "已重建验收工作区",
        }
    }

    pub fn eligible(self) -> bool {
        matches!(self, Self::Snapshot | Self::Cache | Self::Clean)
    }
}

pub fn size_label(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if size < 1024. || unit == "TiB" {
            let rounded = format!("{size:.2}");
            return format!(
                "{} {unit}",
                rounded.trim_end_matches('0').trim_end_matches('.')
            );
        }
        size /= 1024.;
    }
    unreachable!()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Need {
    Cache,
    Dependencies,
    Verify,
}

impl Need {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Cache => "构建缓存目录只读，需要临时可写缓存",
            Self::Dependencies => "依赖尚未安装，需要访问软件包仓库",
            Self::Verify => "需要独立验收会话启动本机预览并补测",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum State {
    Accepted,
    Queued,
    Failed,
    Request(Need),
    Assisting,
    Resume,
    Diagnosing,
    Coordinating,
    Recovering,
    Retesting,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Accepted => "已验收",
            Self::Queued => "排队中",
            Self::Failed => "执行失败",
            Self::Request(_) => "等待你的审批",
            Self::Assisting => "前台执行中",
            Self::Resume => "等待恢复后台",
            Self::Diagnosing => "正在诊断",
            Self::Coordinating => "等待总 Agent 恢复建议",
            Self::Recovering => "正在恢复",
            Self::Retesting => "正在补测",
        }
    }

    pub fn assistance(self) -> bool {
        matches!(self, Self::Request(_) | Self::Resume | Self::Assisting)
    }

    pub fn phase(self) -> Phase {
        match self {
            Self::Request(_) | Self::Resume => Phase::Permission,
            Self::Assisting => Phase::Assisting,
            Self::Failed => Phase::Failed,
            Self::Accepted => Phase::Done,
            Self::Queued => Phase::Ready,
            _ => Phase::Working,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    Retry,
    Network,
    Approve,
    Reject,
    Resume,
}

impl Decision {
    pub fn label(self) -> &'static str {
        match self {
            Self::Retry => "原权限重试",
            Self::Network => "允许单次联网",
            Self::Approve => "批准前台协助",
            Self::Reject => "拒绝",
            Self::Resume => "恢复后台",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::Retry => "沿用当前权限。构建缓存受阻时，为下一次构建分配临时可写缓存。",
            Self::Network => "联网范围覆盖下一次后台进程的所有操作。",
            Self::Approve => "由前台会话在指定工作区执行，宿主可能另外要求批准。",
            Self::Reject => "停止本次执行，保留工作区和检查点。",
            Self::Resume => "将前台证据交回后台执行器继续开发。",
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Run {
    pub id: usize,
    pub project: usize,
    pub workflow: usize,
    pub node: usize,
    pub title: String,
    pub platform: &'static str,
    pub generation: usize,
    pub mode: Worktree,
    pub root: String,
    pub space: Space,
    pub bytes: u64,
    pub state: State,
    pub queued: Option<State>,
    pub policy: Policy,
    pub network_denied: bool,
    pub reason: &'static str,
    pub events: Vec<String>,
}

impl Run {
    fn enqueue(&mut self, previous: &[Run]) {
        if self.mode == Worktree::Shared {
            self.space = Space::Protected("多个运行共用");
            if previous.iter().any(|other| {
                other.root == self.root && !matches!(other.state, State::Accepted | State::Failed)
            }) {
                self.queued = Some(self.state);
                self.state = State::Queued;
                self.events.push("同仓串行共享 · 等待上一个任务完成".into());
            }
        }
    }

    pub fn choices(&self) -> Vec<Decision> {
        use Decision::*;
        match self.state {
            State::Resume => vec![Resume],
            State::Request(need) => {
                let mut actions = vec![Retry];
                let network = need != Need::Cache;
                if network && !self.network_denied && need != Need::Verify {
                    actions.push(Network);
                }
                if self.policy.scope != Scope::Background && !(network && self.network_denied) {
                    actions.push(Approve);
                }
                actions.push(Reject);
                actions
            }
            _ => vec![],
        }
    }

    pub fn batch_eligible(&self) -> bool {
        matches!(
            self.state,
            State::Request(Need::Cache | Need::Dependencies) | State::Resume
        ) && self.policy.scope != Scope::Task
    }

    pub fn compatible(&self, other: &Run) -> bool {
        self.batch_eligible()
            && other.batch_eligible()
            && self.workflow == other.workflow
            && (self.state == State::Resume) == (other.state == State::Resume)
    }

    pub fn can_retry_in_place(&self) -> bool {
        self.state == State::Failed && self.space != Space::Removed
    }
}

const MIB: u64 = 1024 * 1024;
const ACTIVE: Space = Space::Protected("仍在使用或待验收");

// Past executions live independently of the animated progress fixture.
pub fn history_samples() -> Vec<Run> {
    let (tasks, _) = sample(0);
    [
        (Space::Snapshot, 1536),
        (Space::Cache, 384),
        (Space::Clean, 128),
        (Space::Protected("关键代码仍在引用"), 0),
        (Space::Protected("保留源码和本地文件"), 0),
    ]
    .into_iter()
    .enumerate()
    .map(|(id, (space, mib))| Run {
        id,
        project: 0,
        workflow: 0,
        node: id,
        title: tasks[id].title.clone(),
        platform: "Web",
        generation: 1,
        mode: Worktree::Isolated,
        root: format!("Worktrees/Web/history-{}", id + 1),
        space,
        bytes: mib * MIB,
        state: if space == Space::Clean {
            State::Failed
        } else {
            State::Accepted
        },
        queued: None,
        policy: Policy::default(),
        network_denied: false,
        reason: if space == Space::Clean {
            "历史构建失败，后续运行已接手"
        } else {
            ""
        },
        events: vec![
            "写入时复制 · 96 MiB".into(),
            if space == Space::Clean {
                "历史构建失败，后续运行已接手".into()
            } else {
                "已验收 · 已保存方案快照".into()
            },
        ],
    })
    .collect()
}

impl Board {
    fn run_root(
        self,
        project: usize,
        flow: usize,
        platform: &str,
        mode: Worktree,
        id: usize,
    ) -> String {
        let directory = self
            .projects
            .with_untracked(|p| p[project].storage.root.clone());
        let directory = if directory.is_empty() {
            "Worktrees"
        } else {
            directory.trim_end_matches('/')
        };
        match mode {
            Worktree::Isolated => format!("{directory}/{platform}/run-{id}"),
            Worktree::Shared => format!("{directory}/{platform}/flow-{flow}-shared"),
        }
    }

    pub fn policy(self, flow: &Flow) -> Policy {
        let mut current = flow.clone();
        while current.assistance.is_none()
            && let Some(parent) = current.parent.and_then(|p| self.flow(p.workflow))
        {
            current = parent;
        }
        current.assistance.unwrap_or_default()
    }

    pub fn run(self, id: usize) -> Run {
        self.runs.with(|runs| runs[id].clone())
    }

    pub fn run_task(self, run: &Run) -> Option<Task> {
        if self.project.get() != Some(run.project)
            || self.flow(run.workflow).is_none_or(|f| f.archived)
        {
            return None;
        }
        let graph = self.graphs.with(|graphs| graphs[run.workflow]);
        if graph.scope.get().role(run.platform) != Role::Develop {
            return None;
        }
        graph.tasks.with(|tasks| {
            tasks.iter().copied().find(|task| {
                task.id == run.node
                    && task
                        .execution
                        .get()
                        .is_some_and(|current| current.id == run.id)
                    && !matches!(
                        task.phase.get(),
                        Phase::Skipped | Phase::Reference | Phase::Draft
                    )
            })
        })
    }

    pub fn pending_runs(self, workflow: Option<usize>, failures: bool) -> Vec<usize> {
        self.runs.with(|runs| {
            runs.iter()
                .filter(|run| {
                    if failures {
                        run.state == State::Failed
                    } else {
                        run.state.assistance()
                    }
                })
                .filter(|run| {
                    workflow.is_none_or(|id| run.workflow == id && run.state != State::Assisting)
                })
                .filter(|run| self.run_task(run).is_some())
                .map(|run| run.id)
                .collect()
        })
    }

    pub fn clean_spaces(self, selected: &BTreeSet<usize>) -> (usize, u64) {
        let mut removed = 0;
        let mut total = 0;
        self.runs.update(|runs| {
            for id in selected {
                let Some(run) = runs.get_mut(*id).filter(|r| r.space.eligible()) else {
                    continue;
                };
                removed += 1;
                total += run.bytes;
                run.space = if run.space == Space::Cache {
                    Space::CacheCleared
                } else {
                    Space::Removed
                };
                run.events.push(format!(
                    "{} · 手动清理 · {}",
                    run.space.label(),
                    size_label(run.bytes)
                ));
            }
        });
        (removed, total)
    }

    pub fn restore_space(self, id: usize) {
        self.runs.update(|runs| {
            let run = &mut runs[id];
            if run.state == State::Accepted && run.space == Space::Removed {
                run.space = Space::Restored;
                run.root = format!("{}-accepted", run.root);
                run.events.push(format!("已重建验收工作区 · {}", run.root));
            }
        });
    }

    pub fn simulate_runs(self) {
        let graph = self.graph();
        let flow = self.flow(self.active.get_untracked()).unwrap();
        let project = self.project.get_untracked().unwrap();
        let policy = self.policy(&flow);
        let tasks = graph.tasks.get_untracked();
        let available = tasks.iter().filter(|t| {
            t.execution
                .get_untracked()
                .is_none_or(|run| run.phase == Phase::Done)
                && !matches!(
                    t.phase.get_untracked(),
                    Phase::Draft | Phase::Skipped | Phase::Reference
                )
        });
        let mut added = 0;
        batch(|| {
            self.runs.update(|runs| {
                for task in available.take(4) {
                    let details = task.details.get_untracked();
                    let mode = details.worktree.unwrap_or(flow.worktree);
                    let platform = task
                        .status()
                        .into_iter()
                        .find(|(_, phase)| *phase != Phase::Reference)
                        .unwrap()
                        .0;
                    let id = runs.len();
                    let need = [Need::Cache, Need::Dependencies, Need::Verify]
                        .get(added)
                        .copied();
                    let state = match need {
                        Some(need) if policy.reviewer != Reviewer::Off => State::Request(need),
                        _ => State::Failed,
                    };
                    let root = self.run_root(project, flow.id, platform, mode, id);
                    let mut run = Run {
                        project,
                        id,
                        workflow: flow.id,
                        node: task.id,
                        title: details.title,
                        platform,
                        mode,
                        root,
                        queued: None,
                        generation: 1,
                        policy: policy.clone(),
                        network_denied: details.network == Some(false),
                        reason: need.map_or("浏览器启动失败，已保留工作区和检查点", Need::reason),
                        state,
                        space: ACTIVE,
                        bytes: 256 * MIB,
                        events: vec![format!(
                            "{} · {}",
                            mode.label(),
                            if mode == Worktree::Shared {
                                "沿用已有工作树"
                            } else {
                                "写入时复制 · 96 MiB"
                            }
                        )],
                    };
                    run.events.push(run.reason.into());
                    if state == State::Failed {
                        run.space = Space::Clean;
                    }
                    run.enqueue(runs);
                    task.record_execution(id, run.platform, run.state.phase());
                    runs.push(run);
                    added += 1;
                }
            });
        });
        if added == 0 {
            self.hint.set("当前没有可加入模拟的任务".into());
        } else if policy.reviewer == Reviewer::Off {
            self.show_dialog(Dialog::Failures);
        } else {
            self.show_dialog(Dialog::Approvals(Some(flow.id)));
        }
    }

    pub fn may_decide(self, ids: &[usize], action: Decision) -> bool {
        if !self.running.get() || ids.is_empty() {
            return false;
        }
        self.runs.with(|runs| {
            let Some(first) = runs.get(ids[0]) else {
                return false;
            };
            ids.iter().all(|&id| {
                runs.get(id).is_some_and(|run| {
                    (ids.len() == 1 || run.compatible(first))
                        && self.run_task(run).is_some()
                        && run.choices().contains(&action)
                })
            })
        })
    }

    pub fn decide(
        self,
        ids: &[usize],
        action: Decision,
        note: &str,
        verifier: Option<Verifier>,
    ) -> Result<(), &'static str> {
        if !self.may_decide(ids, action) {
            return Err("申请已结束或状态已变化");
        }
        let first = self.run(ids[0]);
        if action == Decision::Approve
            && first.state == State::Request(Need::Verify)
            && first.policy.verifier.is_none()
            && verifier.is_none()
        {
            return Err("请填写独立验收会话 ID 和工作目录");
        }
        batch(|| {
            for &id in ids {
                let task = self.run_task(&self.run(id)).unwrap();
                self.runs.update(|runs| {
                    let run = &mut runs[id];
                    if let Some(session) = &verifier {
                        run.policy.verifier = Some(session.clone());
                    }
                    run.events
                        .push(format!("{} · {}", action.label(), note.trim()));
                    let next = match action {
                        Decision::Reject => State::Failed,
                        Decision::Approve => State::Assisting,
                        Decision::Resume => State::Recovering,
                        Decision::Network | Decision::Retry => State::Diagnosing,
                    };
                    set_state(run, task, next);
                });
            }
        });
        Ok(())
    }

    pub fn retry_run(self, id: usize, reuse: bool, note: &str) -> Result<(), &'static str> {
        if note.chars().count() > 1000 {
            return Err("补充执行指令最多 1000 个字符");
        }
        let previous = self.run(id);
        let task = self.run_task(&previous).ok_or("运行已更新，请刷新记录")?;
        if previous.state != State::Failed
            || !self.running.get_untracked()
            || (reuse && !previous.can_retry_in_place())
        {
            return Err("运行已更新，请刷新记录");
        }
        let flow = self.flow(previous.workflow).unwrap();
        let mode = task
            .details
            .with_untracked(|d| d.worktree.unwrap_or(flow.worktree));
        let policy = self.policy(&flow);
        let mut next_id = 0;
        batch(|| {
            self.runs.update(|runs| {
                next_id = runs.len();
                let mut next = previous.clone();
                next.id = next_id;
                next.generation += 1;
                next.policy = policy;
                next.network_denied = task.details.with_untracked(|d| d.network == Some(false));
                next.space = ACTIVE;
                if reuse {
                    runs[id].space = Space::Protected("多个运行共用");
                    next.events.push("沿用已有工作树".into());
                } else {
                    if runs[id].space.eligible() {
                        runs[id].space = Space::Removed;
                        runs[id].events.push("已回收工作树 · 全新重试".into());
                    }
                    next.mode = mode;
                    next.root =
                        self.run_root(next.project, next.workflow, next.platform, mode, next_id);
                    next.events.push("全新工作区".into());
                }
                if !note.trim().is_empty() {
                    next.events.push(note.trim().into());
                }
                set_state(&mut next, task, State::Diagnosing);
                next.enqueue(runs);
                if next.state == State::Queued {
                    task.record_execution(next.id, next.platform, Phase::Ready);
                }
                runs.push(next);
            });
        });
        self.show_dialog(Dialog::Run(next_id));
        Ok(())
    }

    pub fn advance_runs(self) {
        if !self.running.get_untracked() {
            return;
        }
        let active = self.runs.with_untracked(|runs| {
            runs.iter()
                .filter_map(|run| {
                    let next = match run.state {
                        State::Queued => {
                            if runs[..run.id].iter().any(|other| {
                                other.root == run.root
                                    && !matches!(other.state, State::Accepted | State::Failed)
                                    && self.run_task(other).is_some()
                            }) {
                                return None;
                            }
                            run.queued?
                        }
                        State::Assisting if !run.policy.auto_resume => State::Resume,
                        State::Assisting | State::Coordinating => State::Recovering,
                        State::Diagnosing => State::Coordinating,
                        State::Recovering => State::Retesting,
                        State::Retesting => State::Accepted,
                        _ => return None,
                    };
                    self.run_task(run).map(|task| (run.id, task, next))
                })
                .collect::<Vec<_>>()
        });
        if active.is_empty() {
            return;
        }
        batch(|| {
            self.runs.update(|runs| {
                for (id, task, next) in active {
                    set_state(&mut runs[id], task, next);
                }
            });
        });
    }
}

fn set_state(run: &mut Run, task: Task, state: State) {
    run.state = state;
    run.queued = None;
    run.events.push(state.label().into());
    match state {
        State::Accepted => {
            if run.mode == Worktree::Isolated {
                run.space = Space::Snapshot;
            }
            run.events
                .push(format!("已测场景 · {}", task.checks().join("、")));
        }
        State::Failed if run.mode == Worktree::Isolated => run.space = Space::Clean,
        State::Retesting => run.events.push("已测场景 · 编译检查、单元测试".into()),
        _ => {}
    }
    task.record_execution(run.id, run.platform, state.phase());
}
