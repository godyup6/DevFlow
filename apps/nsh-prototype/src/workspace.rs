use crate::graph::*;
use nsh_core::prelude::*;
use std::collections::{BTreeSet, HashMap, VecDeque};

pub const PLAN_TOP: f32 = 48.0;
pub const PLAN_ROW: f32 = 97.0;
pub const COMPACT_ROW: f32 = 33.0;
pub const MAP_SIZE: Pos = Pos { x: 166.0, y: 116.0 };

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
    pub name: String,
    pub version: Version,
    pub diagram: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub title: String,
    pub plans: Vec<Plan>,
    pub expanded: bool,
}

impl Details {
    pub fn row(&self) -> f32 {
        if self.expanded { PLAN_ROW } else { COMPACT_ROW }
    }

    pub fn minimum(&self) -> Pos {
        if self.plans.is_empty() {
            return pos(WIDTH, HEIGHT);
        }
        let width = if self.expanded { 386.0 } else { 258.0 };
        let footer = if self.expanded { 45.0 } else { 13.0 };
        pos(
            width,
            PLAN_TOP + self.plans.len() as f32 * self.row() + footer,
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
pub struct Task {
    pub id: usize,
    pub area: &'static str,
    pub origin: Signal<Pos>,
    pub shift: Signal<Pos>,
    pub extra: Signal<Pos>,
    pub details: Signal<Details>,
    pub progress: Signal<Progress>,
    pub phase: Signal<Phase>,
}

impl Task {
    fn new(id: usize, seed: Seed, demo: bool) -> Self {
        let progress = Progress {
            sequence: 0,
            value: seed.value,
        };
        let phase = if seed.title.is_empty() {
            Phase::Draft
        } else {
            progress.phase()
        };
        let plans = if demo {
            vec![
                Plan {
                    name: "按最近编辑排序".into(),
                    version: Version::Live,
                    diagram: true,
                },
                Plan {
                    name: "按笔记标题排序".into(),
                    version: Version::Retired,
                    diagram: false,
                },
                Plan {
                    name: "双列笔记网格".into(),
                    version: Version::Candidate,
                    diagram: true,
                },
            ]
        } else {
            vec![]
        };
        Self {
            id,
            area: seed.area,
            origin: signal(seed.origin),
            shift: signal(Pos::default()),
            extra: signal(Pos::default()),
            details: signal(Details {
                title: seed.title,
                plans,
                expanded: false,
            }),
            progress: signal(progress),
            phase: signal(phase),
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
        ["Codex", "Claude Code", "Antigravity"][self.id % 3]
    }
    pub fn refresh_phase(self) {
        self.phase
            .set(if self.details.with_untracked(|d| d.title.is_empty()) {
                Phase::Draft
            } else {
                self.progress.get_untracked().phase()
            });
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
    history: Stored<History>,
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
        let (tasks, links) = sample(index);
        let next_id = stored(tasks.len());
        let tasks = signal(
            tasks
                .into_iter()
                .enumerate()
                .map(|(id, seed)| Task::new(id, seed, index == 1 && id == 3))
                .collect::<Vec<_>>(),
        );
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
            history: stored(History::default()),
            available: signal((false, false)),
            tasks,
            links,
            routes: paths,
            selected: signal(Selection::single(if index == 2 { 0 } else { 3 })),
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

    pub fn tick(self) {
        let seq = self.count.get_untracked() + 1;
        let task = self.tasks.with_untracked(|tasks| {
            let len = tasks.len();
            if len == 0 {
                return None;
            }
            let stride = if len.is_multiple_of(73) { 1 } else { 73 };
            let start = (seq as usize).wrapping_mul(stride) % len;
            (0..len)
                .map(|i| tasks[(start + i) % len])
                .find(|t| t.phase.get_untracked() != Phase::Draft)
        });
        if let Some(task) = task {
            let progress = task.progress.get_untracked().advance(seq);
            task.progress.set(progress);
            task.phase.set(progress.phase());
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
    fn step(self, redo: bool) -> bool {
        let state = self.history.with(|history| {
            let state = if redo {
                history.redo.pop()
            } else {
                history.undo.pop_back()
            }?;
            if redo {
                history.undo.push_back(self.snapshot())
            } else {
                history.redo.push(self.snapshot())
            }
            self.available
                .set((!history.undo.is_empty(), !history.redo.is_empty()));
            Some(state)
        });
        let Some(state) = state else { return false };
        self.restore(state);
        true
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
        frames.sort_by(|a, b| a.1.origin.y.total_cmp(&b.1.origin.y));
        for i in 0..frames.len() {
            let (earlier, remaining) = frames.split_at_mut(i);
            let (_, frame, origin) = &mut remaining[0];
            for (_, above, previous) in earlier {
                if (frame.origin.x - above.origin.x).abs() < WIDTH
                    && origin.y - previous.y >= HEIGHT
                {
                    frame.origin.y = frame.origin.y.max(above.end().y + 28.0);
                }
            }
        }
        frames.sort_by(|a, b| a.1.origin.x.total_cmp(&b.1.origin.x));
        for i in 0..frames.len() {
            let (earlier, remaining) = frames.split_at_mut(i);
            let (task, frame, origin) = &mut remaining[0];
            for (_, left, previous) in earlier {
                if origin.x - previous.x >= WIDTH
                    && left.end().y + 10.0 > frame.origin.y
                    && left.origin.y < frame.end().y + 10.0
                {
                    frame.origin.x = frame.origin.x.max(left.end().x + 50.0);
                }
            }
            task.shift.set(frame.origin - *origin);
        }
    }

    pub fn fitted_camera(self, size: Pos) -> Camera {
        self.tasks
            .with_untracked(|tasks| Camera::fit(tasks.iter().map(|t| t.snapshot_frame()), size))
    }

    pub fn hit(self, world: Pos) -> Option<Task> {
        let margin = 10.0 / self.camera.get_untracked().scale.max(0.45);
        self.tasks.with_untracked(|tasks| {
            tasks
                .iter()
                .rev()
                .find(|t| {
                    let f = t.snapshot_frame();
                    f.contains(world)
                        || f.input().distance(world) <= margin
                        || f.output().distance(world) <= margin
                })
                .copied()
        })
    }

    pub fn map_camera(self, viewport: Pos) -> Camera {
        let region = self.camera.get().viewport(viewport);
        let frame = self
            .tasks
            .with(|tasks| tasks.iter().fold(region, |area, t| area.union(t.frame())));
        Camera::framing(frame, MAP_SIZE, 9.0, 1.0)
    }

    pub fn reveal(self, task: Task, size: Pos, center: bool) {
        let frame = task.snapshot_frame();
        self.camera.update(|camera| {
            if center && camera.scale < 0.5 {
                camera.scale = 1.0;
            }
            let fit = Camera::framing(frame, size, 24.0, camera.scale);
            if center || fit.scale < camera.scale {
                *camera = fit;
                return;
            }
            let rect = camera.project(frame).padded(20.0);
            camera.offset = camera.offset
                + pos(
                    (-rect.origin.x).max(0.0) - (rect.end().x - size.x).max(0.0),
                    (-rect.origin.y).max(0.0) - (rect.end().y - size.y).max(0.0),
                );
        });
    }

    fn create(self, title: String, mut origin: Pos) -> Task {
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
        let task = self.owner.run(|| {
            Task::new(
                id,
                Seed {
                    title,
                    area: "本地",
                    origin,
                    value: 0,
                },
                false,
            )
        });
        self.tasks.update(|tasks| tasks.push(task));
        self.selected.set(Selection::single(id));
        task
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
        start: Pos,
        end: Pos,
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

#[derive(Clone, Copy)]
pub struct Board {
    pub graphs: [Graph; 3],
    pub active: Signal<usize>,
    pub bounds: Signal<Pos>,
    pub gesture: Signal<Gesture>,
    pub drag_start: Stored<Option<Snapshot>>,
    pub prior_selection: Stored<Selection>,
    pub box_mode: Signal<bool>,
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
            graphs: std::array::from_fn(Graph::new),
            active: signal(if stress { 2 } else { 0 }),
            bounds: signal(Pos::default()),
            gesture: signal(Gesture::Idle),
            drag_start: stored(None),
            prior_selection: stored(Selection::default()),
            box_mode: signal(false),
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
        self.graphs[self.active.get()]
    }

    pub fn switch(self, index: usize) {
        self.cancel();
        self.editor.set(None);
        self.active.set(index);
        self.rate.set(if index == 2 { 50 } else { 2 });
        if self.graph().camera.get_untracked() == Camera::default() {
            self.initial_camera();
        }
    }
    pub fn initial_camera(self) {
        if self.active.get_untracked() == 2 {
            self.graph().camera.set(Camera {
                offset: pos(34.0, 36.0),
                scale: 0.9,
            });
        } else {
            self.fit();
        }
    }
    pub fn fit(self) {
        self.hover.set(None);
        let graph = self.graph();
        let size = self.bounds.get_untracked();
        graph.camera.set(graph.fitted_camera(size));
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
        if graph.step(redo) {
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
        let task = graph.create(title.into(), origin);
        graph.reveal(task, size, true);
        graph.draft.set(String::new());
        self.hint.set("已添加本地任务".into());
    }

    pub fn blank(self, origin: Pos, from: Option<usize>) {
        let graph = self.graph();
        graph.checkpoint(graph.snapshot());
        let task = graph.create(String::new(), origin);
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
        let gap = if b.x > a.x && b.x - a.x < WIDTH + 48.0 {
            COL
        } else {
            0.0
        };
        let origin = (a + b + pos(gap, 0.0) - pos(WIDTH, HEIGHT)) * 0.5;
        let before = graph.snapshot();
        if gap > 0.0 {
            graph.tasks.with_untracked(|tasks| {
                for t in tasks {
                    if t.snapshot_frame().origin.x >= b.x {
                        t.origin.update(|p| p.x += gap);
                    }
                }
            });
        }
        let task = graph.create(String::new(), origin);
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
        let was_fit = graph.camera.get_untracked() == graph.fitted_camera(size);
        task.details.update(|d| d.expanded = !d.expanded);
        graph.reflow();
        if was_fit {
            let fitted = graph.fitted_camera(size);
            if fitted.scale >= 0.72 {
                graph.camera.set(fitted);
                return;
            }
        }
        graph
            .camera
            .update(|c| c.offset = c.offset + (center - task.snapshot_frame().center()) * c.scale);
        graph.reveal(task, self.bounds.get_untracked(), false);
    }

    pub fn new_plan(self, task: Task) {
        if task.phase.get_untracked() == Phase::Draft {
            self.edit(Edit::Title(task.id));
            return;
        }
        let graph = self.graph();
        graph.checkpoint(graph.snapshot());
        task.details.update(|d| {
            if d.plans.is_empty() {
                d.plans.push(Plan {
                    name: d.title.clone(),
                    version: Version::Live,
                    diagram: false,
                });
            }
            d.plans.push(Plan {
                name: String::new(),
                version: Version::Candidate,
                diagram: false,
            });
            d.expanded = true;
        });
        graph.reflow();
        graph.reveal(task, self.bounds.get_untracked(), false);
        self.edit(Edit::Plan(
            task.id,
            task.details.with_untracked(|d| d.plans.len() - 1),
        ));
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
        details.plans[index].version = Version::Live;
        self.hint
            .set(format!("现行方案 · {}", details.plans[index].name));
        task.details.set(details);
    }
}
