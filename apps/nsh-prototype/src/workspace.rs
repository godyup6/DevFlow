use crate::{
    flows::{
        BUSINESS, Category, Dialog, Flow, Parent, Role, Scope, TARGETS, TECHNICAL, UNGROUPED,
        categories,
    },
    graph::*,
};
use nsh_core::prelude::*;
use std::collections::{BTreeSet, HashMap, VecDeque};

pub const MOBILE: [&str; 3] = ["Android", "iOS", "鸿蒙"];
pub const AGENTS: [&str; 3] = ["Codex", "Claude Code", "Antigravity"];
pub const PLAN_TOP: f32 = 52.0;
pub const PLAN_ROW: f32 = 184.0;
pub const COMPACT_ROW: f32 = 85.0;
pub const MAP_SIZE: Pos = Pos { x: 169.0, y: 109.0 };

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Version {
    Live,
    Candidate,
    Retired,
}

impl Version {
    pub fn label(self) -> &'static str {
        match self {
            Self::Live => "现行",
            Self::Candidate => "候选",
            Self::Retired => "废案",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub id: usize,
    pub description: &'static str,
    pub name: String,
    pub version: Version,
    pub diagram: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub title: String,
    pub worktree: Option<crate::runs::Worktree>,
    pub network: Option<bool>,
    pub plans: Vec<Plan>,
    pub expanded: bool,
}

pub fn letter(index: usize) -> String {
    let ch = (b'A' + (index % 26) as u8) as char;
    if index < 26 {
        ch.to_string()
    } else {
        format!("{ch}{}", index / 26)
    }
}

impl Details {
    // Paint and hit testing share display order. Editing always uses the stable index.
    pub fn order(&self) -> Vec<usize> {
        let mut indices: Vec<_> = (0..self.plans.len()).rev().collect();
        indices.sort_by_key(|&i| match self.plans[i].version {
            Version::Live => 0,
            Version::Candidate => 1,
            Version::Retired => 2,
        });
        indices
    }

    pub fn row_height(&self, index: usize) -> f32 {
        if !self.expanded && self.plans[index].version == Version::Retired {
            52.
        } else {
            self.row()
        }
    }
    pub fn action_x(&self, index: usize, width: f32) -> f32 {
        width - if self.plans[index].diagram { 198. } else { 49. }
    }

    pub fn row(&self) -> f32 {
        if self.expanded { PLAN_ROW } else { COMPACT_ROW }
    }

    pub fn minimum(&self) -> Pos {
        if self.plans.is_empty() {
            return pos(WIDTH, HEIGHT);
        }
        let width = if self.expanded { 520.0 } else { 262.0 };
        let footer = if self.expanded { 52.0 } else { 5.0 };
        pos(
            width,
            PLAN_TOP
                + (0..self.plans.len())
                    .map(|i| self.row_height(i))
                    .sum::<f32>()
                + footer,
        )
    }
    pub fn label(&self) -> &str {
        if self.title.is_empty() {
            "未命名任务"
        } else {
            &self.title
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainStep {
    pub technical: bool,
    pub index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Execution {
    pub id: usize,
    pub platform: &'static str,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Task {
    pub step: Option<ChainStep>,
    pub id: usize,
    pub area: &'static str,
    scope: Signal<Scope>,
    pub solution: &'static str,
    pub description: &'static str,
    pub executor: &'static str,
    pub platforms: Option<[Signal<Progress>; 3]>,
    pub origin: Signal<Pos>,
    pub shift: Signal<Pos>,
    pub extra: Signal<Pos>,
    pub details: Signal<Details>,
    pub progress: Signal<Progress>,
    pub phase: Signal<Phase>,
    pub execution: Signal<Option<Execution>>,
}

impl Task {
    fn new(
        id: usize,
        seed: Seed,
        sample: usize,
        executor: &'static str,
        scope: Signal<Scope>,
    ) -> Self {
        let progress = Progress {
            sequence: 0,
            value: seed.value,
        };
        let phase = if seed.title.is_empty() {
            Phase::Draft
        } else {
            progress.phase()
        };
        let (solution, description) = match (sample, id) {
            (0, 0) => (
                "采集核心性能指标",
                "记录首屏加载、资源体积和主线程耗时，建立优化前的对照基线。",
            ),
            (0, 1) => ("分析首屏瀑布图", "标记阻塞渲染的资源请求和接口依赖。"),
            (0, 2) => ("按路由懒加载", "拆分非首屏模块，检查入口包和异步资源体积。"),
            (0, 3) => (
                "并行请求与结果合并",
                "将首屏独立接口改为并发请求，合并返回结果并处理单接口超时。",
            ),
            (0, 4) => (
                "分级缓存与失效策略",
                "对静态资源设置版本标识，校验缓存命中和更新行为。",
            ),
            (0, 5) => ("模拟限速与丢包", "对比弱网条件下的首屏时长和失败恢复行为。"),
            (0, 6) => ("回归与基线对比", "复测关键链路，核对构建产物和性能基线。"),
            (1, 0) => ("整理笔记分类", "确定笔记分类、筛选和排序规则。"),
            (1, 1) => ("统一数据结构", "统一标题、摘要和修改时间的格式。"),
            (1, 2) => ("分组列表", "按日期分组，点击标题打开笔记。"),
            (1, 3) => (
                "按最近编辑排序",
                "在 iOS 笔记列表中按修改时间排序，置顶笔记排在前面。",
            ),
            (1, 4) => ("笔记分类筛选", "切换分类时刷新笔记列表并保留选择。"),
            (1, 5) => ("对照交互与图示", "核对三个平台的分类、排序和编辑行为。"),
            (1, 6) => ("核对保存结果", "重新打开笔记，核对内容和修改时间。"),
            (2, _) => ("并行执行验证", "模拟接收 Agent 的阶段更新。"),
            _ => ("默认实现方案", "待填写实现方案"),
        };
        let plans = if sample == 1 && id == 3 {
            vec![
                Plan {
                    id: 0,
                    name: "按最近编辑排序".into(),
                    description: "按最近编辑时间排列笔记，置顶笔记始终显示在前面。",
                    version: Version::Live,
                    diagram: true,
                },
                Plan {
                    id: 1,
                    name: "按笔记标题排序".into(),
                    description: "按笔记标题排序，仅展示标题和日期。",
                    version: Version::Retired,
                    diagram: false,
                },
                Plan {
                    id: 2,
                    name: "双列笔记网格".into(),
                    description: "用两列卡片展示笔记标题和摘要，窄窗口自动切换为单列。",
                    version: Version::Candidate,
                    diagram: true,
                },
            ]
        } else {
            vec![]
        };
        Self {
            id,
            step: None,
            area: seed.area,
            scope,
            executor,
            solution,
            description,
            platforms: (seed.area == "三端").then(|| {
                std::array::from_fn(|i| {
                    signal(Progress {
                        sequence: 0,
                        value: if seed.value == 0 || seed.value == 100 {
                            seed.value
                        } else {
                            seed.value.saturating_sub(i as u8 * 6)
                        },
                    })
                })
            }),
            origin: signal(seed.origin),
            shift: signal(Pos::default()),
            extra: signal(Pos::default()),
            details: signal(Details {
                title: seed.title,
                worktree: None,
                network: None,
                plans,
                expanded: false,
            }),
            progress: signal(progress),
            phase: signal(phase),
            execution: signal(None),
        }
    }

    pub fn frame(self) -> Frame {
        Frame {
            origin: self.origin.get() + self.shift.get(),
            size: self.details.with(Details::minimum) + self.extra.get(),
        }
    }

    pub fn snapshot_frame(self) -> Frame {
        untracked(|| self.frame())
    }
    pub fn agent(self) -> &'static str {
        self.executor
    }
    pub fn matches(self, platform: &str) -> bool {
        platform == "全部平台"
            || (self.scope.get().role(platform) <= Role::Reference
                && (self.area == platform || self.area == "三端" && MOBILE.contains(&platform)))
    }

    pub fn status(self) -> Vec<(&'static str, Phase)> {
        let scope = self.scope.get();
        let Some(items) = self.platforms else {
            return vec![(self.area, self.phase.get())];
        };
        let mut visible: Vec<_> = MOBILE
            .into_iter()
            .zip(items)
            .filter_map(|(name, p)| match scope.role(name) {
                Role::Develop => Some((name, p.get().phase())),
                Role::Reference => Some((name, Phase::Reference)),
                _ => None,
            })
            .collect();
        if let Some(run) = self.execution.get()
            && let Some((_, status)) = visible.iter_mut().find(|(name, _)| *name == run.platform)
            && *status != Phase::Reference
        {
            *status = run.phase;
        }
        if visible.is_empty() {
            vec![(self.area, Phase::Skipped)]
        } else {
            visible
        }
    }

    pub fn development(self) -> String {
        let scope = self.scope.get().for_area(self.area);
        TARGETS
            .into_iter()
            .zip(scope.0)
            .filter_map(|(name, role)| (role == Role::Develop).then_some(name))
            .collect::<Vec<_>>()
            .join("、")
    }

    pub fn checks(self) -> &'static [&'static str] {
        if self.area == "Web" {
            &["编译检查", "单元测试", "性能基线对比"]
        } else if self.area == "本地" {
            &[]
        } else {
            &["编译检查", "单元测试", "交互验收"]
        }
    }
    fn advance(self, seq: u64) {
        if let Some(platforms) = self.platforms {
            let scope = self.scope.get_untracked();
            let slot = platforms
                .into_iter()
                .zip(MOBILE)
                .filter(|(_, name)| scope.role(name) == Role::Develop)
                .min_by_key(|(p, _)| p.get_untracked().sequence);
            if let Some((slot, _)) = slot {
                slot.update(|p| *p = p.advance(seq));
            }
        } else {
            self.progress.update(|p| *p = p.advance(seq));
        }
        self.refresh_phase();
    }

    pub fn record_execution(self, id: usize, platform: &'static str, phase: Phase) {
        // Keep the result pinned so the background animation cannot reset it on the next tick.
        self.execution.set(Some(Execution {
            id,
            platform,
            phase,
        }));
        if phase == Phase::Done {
            if let Some(items) = self.platforms {
                if let Some(index) = MOBILE.iter().position(|&name| name == platform) {
                    items[index].update(|p| p.value = 100);
                }
            } else {
                self.progress.update(|p| p.value = 100);
            }
        }
        self.refresh_phase();
    }

    pub fn refresh_phase(self) {
        if self.details.with_untracked(|d| d.title.is_empty()) {
            self.phase.set(Phase::Draft);
            return;
        }
        let scope = self.scope.get_untracked().for_area(self.area);
        if !scope.0.contains(&Role::Develop) {
            self.phase.set(if scope.0.contains(&Role::Reference) {
                Phase::Reference
            } else {
                Phase::Skipped
            });
            return;
        }
        if let Some(items) = self.platforms {
            let mut total = 0_u16;
            let mut count = 0;
            let mut sequence = 0;
            for (slot, role) in items.into_iter().zip(scope.0) {
                if role == Role::Develop {
                    let progress = slot.get_untracked();
                    total += u16::from(progress.value);
                    sequence = sequence.max(progress.sequence);
                    count += 1;
                }
            }
            self.progress.set(Progress {
                sequence,
                value: (total / count) as u8,
            });
        }
        self.phase.set(
            self.execution
                .get_untracked()
                .filter(|run| run.phase != Phase::Done && scope.role(run.platform) == Role::Develop)
                .map_or_else(|| self.progress.get_untracked().phase(), |run| run.phase),
        );
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Selection {
    pub nodes: BTreeSet<usize>,
    pub edge: Option<Edge>,
}

impl Selection {
    pub fn single(id: usize) -> Self {
        Self {
            nodes: BTreeSet::from([id]),
            edge: None,
        }
    }
    pub fn link(edge: Edge) -> Self {
        Self {
            nodes: BTreeSet::new(),
            edge: Some(edge),
        }
    }
    pub fn only(&self) -> Option<usize> {
        if self.nodes.len() == 1 {
            self.nodes.first().copied()
        } else {
            None
        }
    }
}

// Capture layout values, but share the live progress handles with all revisions.
#[derive(PartialEq)]
struct SavedTask {
    task: Task,
    origin: Pos,
    shift: Pos,
    extra: Pos,
    details: Details,
}

#[derive(PartialEq)]
pub struct Snapshot {
    tasks: Vec<SavedTask>,
    links: Vec<Edge>,
    selection: Selection,
}

impl Snapshot {
    fn includes_children(&self, parents: &[Parent]) -> bool {
        parents.iter().all(|p| {
            self.tasks.iter().any(|t| {
                t.task.id == p.task
                    && !t.details.title.is_empty()
                    && (p.plan == 0
                        || t.details
                            .plans
                            .get(p.plan)
                            .is_some_and(|plan| plan.id == p.plan_id && !plan.name.is_empty()))
            })
        })
    }

    pub fn move_by(&self, delta: Pos) {
        for saved in &self.tasks {
            if self.selection.nodes.contains(&saved.task.id) {
                saved.task.origin.set(saved.origin + delta);
            }
        }
    }
}

#[derive(Default)]
struct History {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
}

#[derive(Clone, Copy)]
pub struct Graph {
    owner: Owner,
    next_id: Stored<usize>,
    next_plan: Stored<usize>,
    history: Stored<History>,
    pub scope: Signal<Scope>,
    pub saved: Stored<Option<Snapshot>>,
    pub available: Signal<(bool, bool)>,
    pub tasks: Signal<Vec<Task>>,
    pub links: Signal<Vec<Edge>>,
    pub routes: Memo<Vec<Route>>,
    pub selected: Signal<Selection>,
    pub camera: Signal<Camera>,
    pub count: Signal<u64>,
    pub draft: Signal<String>,
}

impl Graph {
    fn new(index: usize) -> Self {
        let scope = signal(match index {
            0 => Scope::WEB,
            2 => Scope::ALL,
            _ => Scope::MOBILE,
        });
        let (tasks, links) = if index < SAMPLES.len() {
            sample(index)
        } else {
            (vec![], vec![])
        };
        let next_id = stored(tasks.len());
        let tasks = signal(
            tasks
                .into_iter()
                .enumerate()
                .map(|(id, seed)| Task::new(id, seed, index, AGENTS[id % 3], scope))
                .collect::<Vec<_>>(),
        );
        // A plan letter can be reused on another undo branch. Keep the ID counter outside snapshots.
        let next_plan = stored(tasks.with_untracked(|items| {
            items
                .iter()
                .map(|t| t.details.with_untracked(|d| d.plans.len()))
                .max()
                .unwrap_or(0)
                .max(1)
        }));
        let links = signal(links);
        let paths = computed(move || {
            let frames = tasks.with(|nodes| {
                nodes
                    .iter()
                    .map(|task| (task.id, task.frame()))
                    .collect::<HashMap<_, _>>()
            });
            links.with(|edges| routes(&frames, edges))
        });
        let graph = Self {
            owner: Owner::current(),
            next_id,
            next_plan,
            scope,
            history: stored(History::default()),
            saved: stored(None),
            available: signal((false, false)),
            tasks,
            links,
            routes: paths,
            selected: signal(if index >= SAMPLES.len() {
                Selection::default()
            } else {
                Selection::single(if index == 2 { 0 } else { 3 })
            }),
            camera: signal(Camera::default()),
            count: signal(0),
            draft: signal(String::new()),
        };
        graph.reflow();
        graph
    }

    pub fn find(self, id: usize) -> Option<Task> {
        self.tasks.with_untracked(|tasks| {
            tasks
                .binary_search_by_key(&id, |t| t.id)
                .ok()
                .map(|i| tasks[i])
        })
    }

    pub fn current(self) -> Option<Task> {
        self.selected
            .with(Selection::only)
            .and_then(|id| self.find(id))
    }

    pub fn set_scope(self, scope: Scope) {
        self.scope.set(scope);
        self.tasks.with_untracked(|items| {
            for task in items {
                task.refresh_phase();
            }
        });
    }

    pub fn tick(self) {
        let seq = self.count.get_untracked() + 1;
        let task = self.tasks.with_untracked(|tasks| {
            let len = tasks.len();
            if len == 0 {
                return None;
            }
            let stride = if len.is_multiple_of(73) { 1 } else { 73 };
            let start = (seq as usize).wrapping_mul(stride) % len;
            (0..len).map(|i| tasks[(start + i) % len]).find(|t| {
                t.execution.get_untracked().is_none()
                    && !matches!(
                        t.phase.get_untracked(),
                        Phase::Draft | Phase::Skipped | Phase::Reference
                    )
            })
        });
        if let Some(task) = task {
            task.advance(seq);
            self.count.set(seq);
        }
    }

    pub fn snapshot(self) -> Snapshot {
        Snapshot {
            tasks: self.tasks.with_untracked(|tasks| {
                tasks
                    .iter()
                    .map(|&task| SavedTask {
                        task,
                        origin: task.origin.get_untracked(),
                        shift: task.shift.get_untracked(),
                        extra: task.extra.get_untracked(),
                        details: task.details.get_untracked(),
                    })
                    .collect()
            }),
            links: self.links.get_untracked(),
            selection: self.selected.get_untracked(),
        }
    }
    pub fn checkpoint(self, before: Snapshot) {
        self.history.with(|history| {
            if history.undo.len() == 40 {
                history.undo.pop_front();
            }
            history.undo.push_back(before);
            history.redo.clear();
        });
        self.available.set((true, false));
    }
    pub fn restore(self, state: Snapshot) {
        batch(|| {
            let mut tasks = Vec::with_capacity(state.tasks.len());
            for saved in state.tasks {
                let task = saved.task;
                task.origin.set(saved.origin);
                task.shift.set(saved.shift);
                task.extra.set(saved.extra);
                task.details.set(saved.details);
                task.refresh_phase();
                tasks.push(task);
            }
            self.tasks.set(tasks);
            self.links.set(state.links);
            self.selected.set(state.selection);
        });
    }
    fn step(self, redo: bool, parents: &[Parent]) -> Result<bool, &'static str> {
        let state = self.history.with(|history| {
            let pending = if redo {
                history.redo.last()
            } else {
                history.undo.back()
            };
            if pending.is_some_and(|state| !state.includes_children(parents)) {
                return Err("此操作会移除已关联子工作流的任务或方案，请先删除对应子工作流");
            }
            let Some(state) = (if redo {
                history.redo.pop()
            } else {
                history.undo.pop_back()
            }) else {
                return Ok(None);
            };
            if redo {
                history.undo.push_back(self.snapshot())
            } else {
                history.redo.push(self.snapshot())
            }
            self.available
                .set((!history.undo.is_empty(), !history.redo.is_empty()));
            Ok(Some(state))
        })?;
        let Some(state) = state else { return Ok(false) };
        self.restore(state);
        Ok(true)
    }

    // Keep authored coordinates separate from space reserved for larger cards.
    // Solve only when the dimensions/topology change, never on a progress tick.
    pub fn reflow(self) {
        let mut frames = self.tasks.with_untracked(|tasks| {
            tasks
                .iter()
                .map(|&t| {
                    let mut frame = t.snapshot_frame();
                    frame.origin = t.origin.get_untracked();
                    (t, frame, frame.origin)
                })
                .collect::<Vec<_>>()
        });
        if frames.iter().all(|(_, f, _)| f.size == pos(WIDTH, HEIGHT)) {
            for (task, _, _) in frames {
                task.shift.set(Pos::default());
            }
            return;
        }
        // Enlarge about each row's centre, sharing the additional width on
        // both sides. All offsets are recomputed from the authored positions.
        frames.sort_by(|a, b| a.2.y.total_cmp(&b.2.y).then(a.2.x.total_cmp(&b.2.x)));
        let mut shift_y = 0.;
        let mut previous_bottom = f32::NEG_INFINITY;
        let mut rows = frames.as_mut_slice();
        while let Some(first) = rows.first() {
            let top = first.2.y;
            let count = rows.partition_point(|entry| entry.2.y - top < HEIGHT * 0.5);
            let (row, rest) = rows.split_at_mut(count);
            let extra = row.iter().map(|(_, f, _)| f.size.x - WIDTH).sum::<f32>();
            let tallest = row.iter().map(|(_, f, _)| f.size.y).fold(HEIGHT, f32::max);
            let mut dx = -extra * 0.5;
            let above = (tallest - HEIGHT) * 0.5;
            let y = (top + shift_y - above).max(previous_bottom + 60.);
            shift_y = y + above - top;
            previous_bottom = y + tallest;
            for (task, frame, origin) in row {
                let dy = shift_y - (frame.size.y - HEIGHT) * 0.5;
                previous_bottom = previous_bottom.max(origin.y + dy + frame.size.y);
                task.shift.set(pos(dx, dy));
                dx += frame.size.x - WIDTH;
            }
            rows = rest;
        }
    }

    pub fn terminal(self, id: usize) -> bool {
        self.links
            .with(|links| !links.iter().any(|&(from, _)| from == id))
    }

    pub fn append_at(self, world: Pos) -> Option<Task> {
        self.tasks.with_untracked(|tasks| {
            tasks.iter().rev().copied().find(|t| {
                t.snapshot_frame().append_button().distance(world) <= 15.
                    && untracked(|| self.terminal(t.id))
            })
        })
    }

    pub fn hit(self, world: Pos) -> Option<Task> {
        self.tasks.with_untracked(|tasks| {
            tasks
                .iter()
                .rev()
                .find(|t| {
                    let f = t.snapshot_frame();
                    f.contains(world)
                        || f.input().distance(world) <= PORT_RADIUS
                        || f.output().distance(world) <= PORT_RADIUS
                })
                .copied()
        })
    }

    pub fn map_camera(self, viewport: Pos) -> Camera {
        let region = self.camera.get().viewport(viewport);
        let frame = self
            .tasks
            .with(|tasks| tasks.iter().fold(region, |area, t| area.union(t.frame())));
        Camera::framing(frame, MAP_SIZE, 6.5, 1.0)
    }

    pub fn reveal(self, task: Task, size: Pos, center: bool) {
        self.reveal_frame(task.snapshot_frame(), size, center);
    }

    pub fn reveal_frame(self, frame: Frame, size: Pos, center: bool) {
        let inset = toolbar_inset(size.x) - 24.;
        let size = size - pos(0., inset);
        self.camera.update(|camera| {
            if center && camera.scale < 0.5 {
                camera.scale = 1.0;
            }
            let mut fit = Camera::framing(frame, size, 24.0, camera.scale);
            fit.offset.y += inset;
            if center || fit.scale < camera.scale {
                *camera = fit;
                return;
            }
            let rect = camera.project(frame).padded(20.0);
            camera.offset = camera.offset
                + pos(
                    (-rect.origin.x).max(0.0) - (rect.end().x - size.x).max(0.0),
                    (inset - rect.origin.y).max(0.0) - (rect.end().y - size.y - inset).max(0.0),
                );
        });
    }

    fn create(
        self,
        title: String,
        mut origin: Pos,
        executor: &'static str,
        area: &'static str,
        step: Option<ChainStep>,
    ) -> Task {
        self.tasks.with_untracked(|tasks| {
            while let Some(collision) =
                tasks
                    .iter()
                    .map(|task| task.snapshot_frame())
                    .find(|other| {
                        other.padded(16.0).overlaps(Frame {
                            origin,
                            size: pos(WIDTH, HEIGHT),
                        })
                    })
            {
                origin.y = collision.end().y + 30.0;
            }
        });
        let id = self.next_id.with(|next| {
            let id = *next;
            *next += 1;
            id
        });
        let mut task = self.owner.run(|| {
            Task::new(
                id,
                Seed {
                    title,
                    area,
                    origin,
                    value: 0,
                },
                SAMPLES.len(),
                executor,
                self.scope,
            )
        });
        if let Some(step) = step {
            task.step = Some(step);
            task.solution = if step.technical {
                "模块实现"
            } else {
                "默认方案"
            };
        }
        task.refresh_phase();
        self.tasks.update(|tasks| tasks.push(task));
        self.selected.set(Selection::single(id));
        task
    }

    fn add_chain(
        self,
        titles: &[&str],
        start: Pos,
        executor: &'static str,
        category: usize,
    ) -> Option<Task> {
        let area = self.scope.get_untracked().default_area();
        let tasks = titles
            .iter()
            .enumerate()
            .map(|(index, title)| {
                let step = (!title.is_empty()).then_some(ChainStep {
                    technical: category == TECHNICAL,
                    index,
                });
                self.create(
                    title.to_string(),
                    start + pos(0., index as f32 * ROW),
                    executor,
                    area,
                    step,
                )
            })
            .collect::<Vec<_>>();
        self.links
            .update(|links| links.extend(tasks.windows(2).map(|pair| (pair[0].id, pair[1].id))));
        self.selected.set(Selection::default());
        tasks.first().copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    Title(usize),
    Plan(usize, usize),
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum Gesture {
    #[default]
    Idle,
    Pan {
        start: Pos,
        camera: Camera,
    },
    Move {
        start: Pos,
        id: usize,
    },
    Resize {
        start: Pos,
        task: Task,
        extra: Pos,
    },
    Box {
        anchor: Pos,
        end: Pos,
        original: Camera,
        region: Option<Frame>,
    },
    Wire {
        from: usize,
        end: Pos,
    },
    Navigate {
        projection: Camera,
        original: Camera,
    },
}

pub struct CanvasClick {
    pub at: Pos,
    pub time: std::time::Instant,
    pub task: Option<usize>,
    pub prior: Selection,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireControl {
    pub edge: Edge,
    pub at: Pos,
    pub anchor: Pos,
}

#[derive(Default)]
pub struct PaintStats {
    pub cards: u64,
    pub wires: u64,
    pub mounts: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Box,
    Hand,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Next,
    Plan,
    Rename,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Next => "添加后续任务",
            Self::Plan => "新建平行方案",
            Self::Rename => "修改所选任务",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Board {
    owner: Owner,
    pub project: Signal<Option<usize>>,
    pub projects: Signal<Vec<crate::projects::Project>>,
    pub runs: Signal<Vec<crate::runs::Run>>,
    pub appearance: Signal<nsh_core::platform::Appearance>,
    pub graphs: Stored<Vec<Graph>>,
    pub flows: Signal<Vec<Flow>>,
    pub categories: Signal<Vec<Category>>,
    pub next_category: Stored<usize>,
    pub collapsed: Signal<BTreeSet<usize>>,
    pub expanded: Signal<BTreeSet<usize>>,
    pub dialog: Signal<Option<Dialog>>,
    pub filter: Signal<&'static str>,
    pub tool: Signal<Tool>,
    pub map: Signal<bool>,
    pub debug: Signal<bool>,
    pub sidebar: Signal<bool>,
    pub info: Signal<bool>,
    pub tab: Signal<usize>,
    pub hot: Signal<Option<usize>>,
    pub agent: Signal<&'static str>,
    pub mode: Signal<Mode>,
    pub active: Signal<usize>,
    pub bounds: Signal<Pos>,
    pub gesture: Signal<Gesture>,
    pub drag_start: Stored<Option<Snapshot>>,
    pub prior_selection: Stored<Selection>,
    pub last_click: Stored<Option<CanvasClick>>,

    pub target: Signal<Option<usize>>,
    pub hover: Signal<Option<WireControl>>,
    pub hint: Signal<String>,
    pub running: Signal<bool>,
    pub rate: Signal<u64>,
    pub focused: Signal<bool>,
    pub input: ElementRef,
    pub editor: Signal<Option<Edit>>,
    pub edit_text: Signal<String>,
    pub stats: Stored<PaintStats>,
}

impl Board {
    pub fn new(stress: bool) -> Self {
        Self {
            owner: Owner::current(),
            graphs: stored((0..SAMPLES.len()).map(Graph::new).collect()),
            project: signal(Some(0)),
            projects: signal(vec![crate::projects::Project::sample()]),
            runs: signal(crate::runs::history_samples()),
            appearance: signal(nsh_core::platform::Appearance::System),
            flows: signal(
                SAMPLES
                    .iter()
                    .enumerate()
                    .map(|(id, name)| {
                        Flow::new(
                            id,
                            name.to_string(),
                            if id == 1 { BUSINESS } else { TECHNICAL },
                        )
                    })
                    .collect(),
            ),
            categories: signal(categories()),
            next_category: stored(UNGROUPED),
            collapsed: signal(BTreeSet::new()),
            expanded: signal(BTreeSet::new()),
            dialog: signal(None),
            filter: signal("全部平台"),
            tool: signal(Tool::Select),
            map: signal(true),
            debug: signal(false),
            sidebar: signal(true),
            info: signal(true),
            tab: signal(0),
            hot: signal(None),
            agent: signal(AGENTS[0]),
            mode: signal(Mode::Next),
            active: signal(if stress { 2 } else { 0 }),
            bounds: signal(Pos::default()),
            gesture: signal(Gesture::Idle),
            drag_start: stored(None),
            prior_selection: stored(Selection::default()),
            last_click: stored(None),

            target: signal(None),
            hover: signal(None),
            hint: signal(String::new()),
            running: signal(true),
            rate: signal(if stress { 50 } else { 2 }),
            focused: signal(false),
            input: element_ref(),
            editor: signal(None),
            edit_text: signal(String::new()),
            stats: stored(PaintStats::default()),
        }
    }
    pub fn graph(self) -> Graph {
        let i = self.active.get();
        self.graphs.with(|graphs| graphs[i])
    }
    pub fn create_graph(self, mut flow: Flow, scope: Scope, seed: usize) {
        // Graph indices are stable across archiving, deletion and reordering.
        let index = self.graphs.with(|graphs| graphs.len());
        flow.id = index;
        let graph = self.owner.run(|| Graph::new(index));
        graph.scope.set(scope);
        let titles: &[&str] = match seed {
            1 => &[""],
            2 if flow.category == TECHNICAL => {
                &["接口与协议", "数据访问层", "业务服务层", "页面接入"]
            }
            2 => &["入口设计", "页面布局", "交互与反馈", "结果验收"],
            _ => &[],
        };
        graph.add_chain(
            titles,
            Pos::default(),
            self.agent.get_untracked(),
            flow.category,
        );
        self.graphs.with(|graphs| graphs.push(graph));
        batch(|| {
            self.flows.update(|flows| flows.push(flow));
            self.switch(index);
            self.dialog.set(None);
        });
        if titles.is_empty() {
            self.input.focus();
        }
    }

    pub fn platforms(self) -> Vec<&'static str> {
        let scope = self.graph().scope.get();
        let mut result = vec!["全部平台"];
        result.extend(
            TARGETS
                .into_iter()
                .filter(|&name| scope.role(name) != Role::Absent),
        );
        result
    }
    fn create_task(self, title: String, origin: Pos) -> Task {
        let scope = self.graph().scope.get_untracked();
        let filter = self.filter.get_untracked();
        let area = if filter != "全部平台" && scope.role(filter) == Role::Develop {
            filter
        } else {
            scope.default_area()
        };
        self.graph()
            .create(title, origin, self.agent.get_untracked(), area, None)
    }

    pub fn switch(self, index: usize) {
        if self.flow(index).is_none_or(|flow| flow.archived) {
            return;
        }
        self.reveal_flow(index);
        self.cancel();
        self.editor.set(None);
        self.filter.set("全部平台");
        self.mode.set(Mode::Next);
        self.tab.set(0);
        self.active.set(index);
        self.rate.set(if index == 2 { 50 } else { 2 });
        if self.graph().camera.get_untracked() == Camera::default() {
            self.initial_camera();
        }
    }

    pub fn discard_graph(self, index: usize) {
        let graph = self.graphs.with(|graphs| graphs[index]);
        graph.saved.replace(None);
        graph.history.replace(History::default());
        graph.draft.set(String::new());
        graph.selected.set(Selection::default());
        graph.links.set(Vec::new());
        graph.tasks.set(Vec::new());
    }
    pub fn initial_camera(self) {
        if self.active.get_untracked() == 2 {
            self.graph().camera.set(Camera {
                offset: pos(34.0, toolbar_inset(self.bounds.get_untracked().x) + 10.),
                scale: 0.9,
            });
        } else {
            self.fit();
        }
    }
    pub fn fitted_camera(self, size: Pos) -> Camera {
        let frames = self
            .graph()
            .tasks
            .with_untracked(|ts| ts.iter().map(|t| t.snapshot_frame()).collect::<Vec<_>>());
        Camera::fit(&frames, size, self.map.get_untracked().then_some(MAP_SIZE))
    }
    pub fn toggle_map(self) {
        let size = self.bounds.get_untracked();
        let fitted = self.graph().camera.get_untracked() == self.fitted_camera(size);
        self.map.update(|v| *v = !*v);
        if fitted {
            self.fit();
        }
    }
    pub fn fit(self) {
        self.hover.set(None);
        let graph = self.graph();
        let size = self.bounds.get_untracked();
        graph.camera.set(self.fitted_camera(size));
    }
    pub fn zoom(self, pivot: Pos, factor: f32) {
        if self.gesture.get_untracked() == Gesture::Idle {
            self.hover.set(None);
            self.graph().camera.update(|c| c.zoom(pivot, factor));
        }
    }

    pub fn undo(self, redo: bool) {
        self.cancel();
        self.editor.set(None);
        let graph = self.graph();
        let changed = match graph.step(redo, &self.parents()) {
            Ok(changed) => changed,
            Err(message) => {
                self.hint.set(message.into());
                return;
            }
        };
        if changed {
            if let Some(task) = graph.current() {
                graph.reveal(task, self.bounds.get_untracked(), false);
            }
            self.hint.set(if redo { "已重做" } else { "已撤销" }.into());
        }
    }

    pub fn remove(self) {
        self.cancel();
        let graph = self.graph();
        let selected = graph.selected.get_untracked();
        if selected.nodes.is_empty() && selected.edge.is_none() {
            return;
        }
        if self
            .parents()
            .iter()
            .any(|p| selected.nodes.contains(&p.task))
        {
            self.hint.set("请先删除选中任务关联的子工作流".into());
            return;
        }
        self.editor.set(None);
        graph.checkpoint(graph.snapshot());
        batch(|| {
            graph.selected.set(Selection::default());
            graph.links.update(|links| {
                links.retain(|&(a, b)| {
                    !selected.nodes.contains(&a)
                        && !selected.nodes.contains(&b)
                        && selected.edge != Some((a, b))
                })
            });
            if !selected.nodes.is_empty() {
                graph
                    .tasks
                    .update(|tasks| tasks.retain(|t| !selected.nodes.contains(&t.id)));
                graph.reflow();
            }
        });
        self.hint.set(
            if selected.edge.is_some() {
                "已删除依赖"
            } else {
                "已删除任务及相关依赖"
            }
            .into(),
        );
    }

    pub fn save_snapshot(self) {
        let graph = self.graph();
        graph.saved.replace(Some(graph.snapshot()));
        self.hint.set("已保存当前工作流的本地快照".into());
    }
    pub fn load_snapshot(self) {
        self.cancel();
        self.editor.set(None);
        let graph = self.graph();
        if let Some(saved) = graph.saved.replace(None) {
            if !saved.includes_children(&self.parents()) {
                graph.saved.replace(Some(saved));
                self.hint.set("此快照缺少已关联子工作流的任务或方案".into());
                return;
            }
            graph.checkpoint(graph.snapshot());
            graph.restore(saved);
            graph.saved.replace(Some(graph.snapshot()));
            self.fit();
            self.hint.set("已恢复工作流快照".into());
        }
    }
    pub fn arrange(self) {
        self.cancel();
        let graph = self.graph();
        let before = graph.snapshot();
        let ids = before.tasks.iter().map(|s| s.task.id).collect::<Vec<_>>();
        let positions = arrangement(&ids, &before.links);
        batch(|| {
            for (saved, at) in before.tasks.iter().zip(positions) {
                saved.task.origin.set(at);
            }
            graph.reflow();
            self.fit();
        });
        if before != graph.snapshot() {
            graph.checkpoint(before);
        }
    }
    pub fn add_blank(self) {
        let center = self
            .graph()
            .camera
            .get_untracked()
            .world(self.bounds.get_untracked() * 0.5);
        self.blank(center - pos(WIDTH, HEIGHT) * 0.5, None);
    }
    pub fn submit(self) {
        if self.editor.get_untracked().is_some() {
            self.save_edit();
            return;
        }
        let graph = self.graph();
        let draft = graph.draft.get_untracked();
        let title = draft.trim();
        if title.is_empty() {
            self.hint.set("请先输入任务名称".into());
            return;
        }
        let Some(task) = graph.current() else {
            self.add();
            return;
        };
        match self.mode.get_untracked() {
            Mode::Next => {
                graph.checkpoint(graph.snapshot());
                let child = self.create_task(title.into(), task.snapshot_frame().successor());
                graph.links.update(|links| links.push((task.id, child.id)));
                graph.reveal(child, self.bounds.get_untracked(), false);
                self.hint.set("已添加后续任务".into());
            }
            Mode::Plan => {
                if task.phase.get_untracked() == Phase::Draft {
                    self.hint.set("请先配置当前任务".into());
                    return;
                }
                self.append_plan(task, title.to_owned());
                self.hint.set("已添加候选方案".into());
            }
            Mode::Rename => {
                graph.checkpoint(graph.snapshot());
                task.details.update(|d| d.title = title.into());
                task.refresh_phase();
                self.hint.set("已更新任务名称".into());
            }
        }
        graph.draft.set(String::new());
        self.mode.set(Mode::Next);
    }
    pub fn add(self) {
        let graph = self.graph();
        let draft = graph.draft.get_untracked();
        let title = draft.trim();
        if title.is_empty() {
            self.hint.set("请先输入任务名称".into());
            return;
        }
        let size = self.bounds.get_untracked();
        let origin = graph.camera.get_untracked().world(size * 0.5) - pos(WIDTH, HEIGHT) * 0.5;
        graph.checkpoint(graph.snapshot());
        let task = self.create_task(title.into(), origin);
        graph.reveal(task, size, true);
        graph.draft.set(String::new());
        self.hint.set("已添加本地任务".into());
    }

    pub fn quick_add(self) {
        let graph = self.graph();
        if !graph.selected.with_untracked(|s| s.nodes.is_empty()) {
            return;
        }
        let draft = graph.draft.get_untracked();
        let titles: Vec<_> = draft
            .split([',', '，', ';', '；', '。', '→', '、', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if titles.is_empty() {
            self.hint.set("请填写任务名称".into());
            return;
        }
        if titles.len() > 12 || titles.iter().any(|s| s.chars().count() > 72) {
            self.hint
                .set("快速添加支持 12 个任务，每个名称最多 72 字".into());
            return;
        }
        let start = graph.tasks.with_untracked(|tasks| {
            tasks
                .iter()
                .map(|t| t.snapshot_frame())
                .reduce(Frame::union)
                .map_or(Pos::default(), |area| {
                    pos(area.end().x + COL - WIDTH, area.origin.y)
                })
        });
        graph.checkpoint(graph.snapshot());
        batch(|| {
            let Some(flow) = self.flow(self.active.get_untracked()) else {
                return;
            };
            let first = graph.add_chain(&titles, start, self.agent.get_untracked(), flow.category);
            self.filter.set("全部平台");
            graph.draft.set(String::new());
            self.fit();
            if let Some(first) = first {
                graph.reveal(first, self.bounds.get_untracked(), false);
            }
            self.hint.set(format!("已添加 {} 个任务", titles.len()));
            self.input.focus();
        });
    }

    pub fn blank(self, origin: Pos, from: Option<usize>) {
        let graph = self.graph();
        graph.checkpoint(graph.snapshot());
        let task = self.create_task(String::new(), origin);
        if let Some(from) = from {
            graph.links.update(|links| links.push((from, task.id)));
        }
        graph.reveal(task, self.bounds.get_untracked(), false);
        self.edit(Edit::Title(task.id));
    }

    pub fn insert(self, edge: Edge) {
        let graph = self.graph();
        let Some(from) = graph.find(edge.0) else {
            return;
        };
        let Some(to) = graph.find(edge.1) else { return };
        if !graph.links.with_untracked(|links| links.contains(&edge)) {
            return;
        }
        self.hover.set(None);
        let a = from.snapshot_frame().output();
        let b = to.snapshot_frame().input();
        let gap = if b.y > a.y && b.y - a.y < HEIGHT + 48.0 {
            ROW
        } else {
            0.0
        };
        let origin = (a + b + pos(0., gap) - pos(WIDTH, HEIGHT)) * 0.5;
        let before = graph.snapshot();
        if gap > 0.0 {
            graph.tasks.with_untracked(|tasks| {
                for t in tasks {
                    if t.snapshot_frame().origin.y >= b.y {
                        t.origin.update(|p| p.y += gap);
                    }
                }
            });
        }
        let task = self.create_task(String::new(), origin);
        graph.links.update(|links| {
            links.retain(|e| *e != edge);
            links.extend([(edge.0, task.id), (task.id, edge.1)]);
        });
        graph.checkpoint(before);
        graph.reveal(task, self.bounds.get_untracked(), false);
        self.edit(Edit::Title(task.id));
    }

    pub fn edit(self, edit: Edit) {
        let graph = self.graph();
        let id = match edit {
            Edit::Title(id) | Edit::Plan(id, _) => id,
        };
        let Some(task) = graph.find(id) else { return };
        let details = task.details.get_untracked();
        let name = match edit {
            Edit::Title(_) => details.title,
            Edit::Plan(_, index) => details.plans[index].name.clone(),
        };
        graph.selected.set(Selection::single(id));
        self.edit_text.set(name);
        self.editor.set(Some(edit));
        self.input.focus();
        self.input.select_all();
        self.hint.set(String::new());
    }
    pub fn save_edit(self) {
        let Some(edit) = self.editor.get_untracked() else {
            return;
        };
        let name = self.edit_text.get_untracked().trim().to_owned();
        if name.is_empty() {
            self.hint.set("名称不能为空".into());
            return;
        }
        let graph = self.graph();
        let id = match edit {
            Edit::Title(id) | Edit::Plan(id, _) => id,
        };
        let Some(task) = graph.find(id) else { return };
        let mut details = task.details.get_untracked();
        match edit {
            Edit::Title(_) => details.title = name,
            Edit::Plan(_, i) => details.plans[i].name = name,
        }
        if details != task.details.get_untracked() {
            graph.checkpoint(graph.snapshot());
            task.details.set(details);
            task.refresh_phase();
        }
        self.editor.set(None);
        self.input.blur();
        self.hint.set("已保存".into());
    }

    pub fn toggle_plans(self, task: Task) {
        let graph = self.graph();
        graph.checkpoint(graph.snapshot());
        let center = task.snapshot_frame().center();
        let size = self.bounds.get_untracked();
        let was_fit = graph.camera.get_untracked() == self.fitted_camera(size);
        task.details.update(|d| d.expanded = !d.expanded);
        graph.reflow();
        if was_fit {
            graph.camera.set(self.fitted_camera(size));
            return;
        }
        graph
            .camera
            .update(|c| c.offset = c.offset + (center - task.snapshot_frame().center()) * c.scale);
        graph.reveal(task, self.bounds.get_untracked(), false);
    }

    pub fn new_plan(self, task: Task) {
        self.append_plan(task, String::new());
    }
    fn append_plan(self, task: Task, name: String) {
        if task.phase.get_untracked() == Phase::Draft {
            self.edit(Edit::Title(task.id));
            return;
        }
        let graph = self.graph();
        graph.checkpoint(graph.snapshot());
        task.details.update(|d| {
            if d.plans.is_empty() {
                d.plans.push(Plan {
                    id: 0,
                    name: task.solution.into(),
                    description: task.description,
                    version: Version::Live,
                    diagram: false,
                });
            }
            d.plans.push(Plan {
                id: graph.next_plan.with(|next| {
                    let id = *next;
                    *next += 1;
                    id
                }),
                name: name.clone(),
                description: "待填写实现方案",
                version: Version::Candidate,
                diagram: false,
            });
            d.expanded = true;
        });
        graph.reflow();
        graph.reveal(task, self.bounds.get_untracked(), false);
        if name.is_empty() {
            self.edit(Edit::Plan(
                task.id,
                task.details.with_untracked(|d| d.plans.len() - 1),
            ));
        }
    }

    pub fn activate(self, task: Task, index: usize) {
        let graph = self.graph();
        let mut details = task.details.get_untracked();
        let plan = &details.plans[index];
        if plan.name.is_empty() || plan.version == Version::Live {
            self.edit(Edit::Plan(task.id, index));
            return;
        }
        graph.checkpoint(graph.snapshot());
        for plan in &mut details.plans {
            if plan.version == Version::Live {
                plan.version = Version::Retired
            }
        }
        let change = if details.plans[index].version == Version::Retired {
            "回退"
        } else {
            "启用"
        };
        self.remember(
            format!("{} · {change}方案 {}", details.label(), letter(index)),
            details.plans[index].name.clone(),
        );
        details.plans[index].version = Version::Live;
        self.hint
            .set(format!("现行方案 · {}", details.plans[index].name));
        task.details.set(details);
    }
}
