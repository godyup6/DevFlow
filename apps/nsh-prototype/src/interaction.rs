use crate::graph::*;
use crate::workspace::{
    Board, CanvasClick, Edit, Gesture, Graph, MAP_SIZE, PLAN_TOP, Selection, Task, Tool, Version,
    WireControl,
};
use nsh_core::{
    element::desktop::{MenuItem, popup_menu_at},
    prelude::*,
};

impl Graph {
    fn wire_at(self, at: Pos) -> Option<WireControl> {
        let camera = self.camera.get_untracked();
        let scale = camera.wire_button_scale();
        self.routes.with_untracked(|paths| {
            paths
                .iter()
                .filter_map(|path| {
                    let distance = path
                        .curves
                        .iter()
                        .map(|c| c.screen(camera).distance(at))
                        .fold(f32::INFINITY, f32::min);
                    (distance <= 9.0 * scale).then_some((distance, path))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, path)| {
                    let mid = camera.screen(path.midpoint());
                    let blocked = self.tasks.with_untracked(|tasks| {
                        tasks.iter().any(|t| {
                            camera
                                .project(t.snapshot_frame())
                                .padded(12.0 * scale)
                                .contains(mid)
                        })
                    });
                    WireControl {
                        edge: path.edge,
                        at: if blocked { at } else { mid },
                        anchor: at,
                    }
                })
        })
    }

    fn check(self, from: usize, to: usize) -> Result<(), &'static str> {
        self.tasks.with_untracked(|tasks| {
            self.links
                .with_untracked(|edges| check_edge(tasks.iter().map(|t| t.id), edges, from, to))
        })
    }
}

impl Board {
    pub fn hover_wire(self, at: Pos) {
        if self.gesture.get_untracked() != Gesture::Idle {
            return;
        }
        let graph = self.graph();
        let camera = graph.camera.get_untracked();
        let world = camera.world(at);
        let hot = graph
            .hit(world)
            .or_else(|| graph.append_at(world))
            .map(|t| t.id);
        self.hot.set(hot);
        if hot.is_none()
            && let Some(control) = self.hover.get_untracked()
            && at.segment_distance(control.anchor, control.at) <= 17.0 * camera.wire_button_scale()
        {
            return;
        }
        let mut hit = if hot.is_none() && self.tool.get_untracked() != Tool::Hand {
            graph.wire_at(at)
        } else {
            None
        };
        if let Some(control) = &mut hit {
            let bounds = self.bounds.get_untracked();
            if !(Frame {
                origin: Pos::default(),
                size: bounds,
            })
            .padded(-14.0)
            .contains(control.at)
            {
                control.at = at;
            }
        }
        self.hover.set(hit);
    }

    pub fn context(self, e: &ContextMenuEvent) {
        self.cancel();
        self.editor.set(None);
        self.input.blur();
        let graph = self.graph();
        let screen = pos(e.position.x.0, e.position.y.0);
        let world = graph.camera.get_untracked().world(screen);
        let items = if let Some(task) = graph.hit(world) {
            if !graph
                .selected
                .with_untracked(|s| s.nodes.contains(&task.id))
            {
                graph.selected.set(Selection::single(task.id));
            }
            let count = graph.selected.with_untracked(|s| s.nodes.len());
            let mut items = Vec::new();
            if count == 1 {
                let draft = task.phase.get_untracked() == Phase::Draft;
                items.push(
                    MenuItem::new(if draft {
                        "配置任务"
                    } else {
                        "重命名任务"
                    })
                    .on_select(move || self.edit(Edit::Title(task.id))),
                );
                items.push(MenuItem::new("节点配置").on_select(move || {
                    self.show_dialog(crate::flows::Dialog::NodeSettings(task.id))
                }));
                if !draft {
                    items.push(MenuItem::new("添加方案").on_select(move || self.new_plan(task)));
                    if task.details.with_untracked(|d| !d.plans.is_empty()) {
                        items.push(
                            MenuItem::new(if task.details.with_untracked(|d| d.expanded) {
                                "收起方案"
                            } else {
                                "展开方案"
                            })
                            .on_select(move || self.toggle_plans(task)),
                        );
                    }
                }
                items.push(MenuItem::new("添加后续任务").on_select(move || {
                    let f = task.snapshot_frame();
                    self.blank(f.successor(), Some(task.id));
                }));
                items.push(MenuItem::new("恢复卡片大小").on_select(move || {
                    graph.checkpoint(graph.snapshot());
                    task.extra.set(Pos::default());
                    graph.reflow();
                }));
                items.push(MenuItem::separator());
            }
            items.push(
                MenuItem::new(format!("删除选中任务（{count}）")).on_select(move || self.remove()),
            );
            items
        } else if let Some(control) = graph.wire_at(screen) {
            graph.selected.set(Selection::link(control.edge));
            vec![
                MenuItem::new("插入任务").on_select(move || self.insert(control.edge)),
                MenuItem::new("删除依赖").on_select(move || self.remove()),
            ]
        } else {
            vec![
                MenuItem::new("添加空白任务").on_select(move || self.blank(world, None)),
                MenuItem::new("全选任务").on_select(move || self.select_all()),
                MenuItem::new("适应画布").on_select(move || self.fit()),
            ]
        };
        drop(popup_menu_at(items, e.page_position));
    }

    pub fn select_all(self) {
        let graph = self.graph();
        graph.selected.set(Selection {
            nodes: graph
                .tasks
                .with_untracked(|tasks| tasks.iter().map(|t| t.id).collect()),
            edge: None,
        });
    }

    fn plan_action(self, task: Task, at: Pos) -> bool {
        let details = task.details.get_untracked();
        if details.plans.is_empty() {
            return false;
        }
        let size = task.snapshot_frame().size;
        if at.y < PLAN_TOP {
            if at.x >= size.x - 65. {
                self.toggle_plans(task);
            } else if at.x >= size.x - 95. {
                self.new_plan(task);
            } else {
                return false;
            }
            return true;
        }
        let mut y = PLAN_TOP;
        for index in details.order() {
            let h = details.row_height(index);
            if at.y < y + h {
                if !details.expanded {
                    if details.plans[index].version == Version::Retired && at.x > size.x - 42. {
                        self.activate(task, index);
                    } else {
                        self.toggle_plans(task);
                    }
                } else if (at.x - details.action_x(index, size.x)).abs() <= 26.
                    && (at.y - y - 109.).abs() <= 17.
                {
                    self.activate(task, index);
                } else {
                    self.edit(Edit::Plan(task.id, index));
                }
                return true;
            }
            y += h;
        }
        if details.expanded && at.y >= size.y - 52. && at.x < size.x - 20. {
            self.new_plan(task);
            return true;
        }
        false
    }

    pub fn start(self, screen: Pos, shift: bool) {
        if self.gesture.get_untracked() != Gesture::Idle {
            return;
        }
        self.hint.set(String::new());
        let graph = self.graph();
        let camera = graph.camera.get_untracked();
        let world = camera.world(screen);
        let prior = graph.selected.get_untracked();
        self.prior_selection.replace(prior.clone());
        let hovered = self.hover.get_untracked();
        self.hover.set(None);
        self.editor.set(None);
        self.input.blur();
        if self.tool.get_untracked() == Tool::Hand {
            self.gesture.set(Gesture::Pan {
                start: screen,
                camera,
            });
            return;
        }
        if let Some(task) = graph.hit(world) {
            let id = task.id;
            if shift {
                graph.selected.update(|s| {
                    s.edge = None;
                    if !s.nodes.insert(id) {
                        s.nodes.remove(&id);
                    }
                });
                return;
            }
            let frame = task.snapshot_frame();
            if !prior.nodes.contains(&id) {
                graph.selected.set(Selection::single(id));
            }
            if frame.output().distance(world) <= PORT_RADIUS {
                graph.selected.set(Selection::single(id));
                self.gesture.set(Gesture::Wire {
                    from: id,
                    end: screen,
                });
            } else if frame.end().distance(world) < (18. / camera.scale).clamp(18., 42.) {
                graph.selected.set(Selection::single(id));
                self.gesture.set(Gesture::Resize {
                    start: screen,
                    task,
                    extra: task.extra.get_untracked(),
                });
            } else {
                self.gesture.set(Gesture::Move { id, start: screen });
            }
        } else if let Some(task) = graph.append_at(world) {
            self.blank(task.snapshot_frame().successor(), Some(task.id));
        } else if let Some(control) = hovered
            && screen.distance(control.at) <= 15.0 * camera.wire_button_scale()
        {
            self.insert(control.edge);
        } else if shift || self.tool.get_untracked() == Tool::Box {
            self.gesture.set(Gesture::Box {
                anchor: world,
                end: screen,
                original: camera,
                region: None,
            });
        } else if let Some(control) = graph.wire_at(screen) {
            graph.selected.set(Selection::link(control.edge));
            self.hover.set(Some(control));
            self.hint.set("点击 ＋ 插入任务，按删除键移除依赖".into());
        } else {
            self.gesture.set(Gesture::Pan {
                start: screen,
                camera,
            });
        }
    }

    // The pointer stays in the viewport while the anchor stays on the graph.
    pub fn pan_marquee(self, seconds: f32) {
        let Gesture::Box {
            end,
            region: Some(region),
            ..
        } = self.gesture.get_untracked()
        else {
            return;
        };
        let size = self.bounds.get_untracked();
        let graph = self.graph();
        let camera = graph.camera.get_untracked();
        let bounds = camera.project(region);
        let axis = |position: f32, length: f32, start: f32, last: f32, inset: f32| {
            let edge = 48_f32.min(length / 3.);
            let distance = position.min(length - position);
            if distance >= edge {
                return 0.;
            }
            let step = 900. * seconds * (1. - distance / edge).powi(2);
            if position < edge {
                step.min((inset - start).max(0.))
            } else {
                -step.min((last + 64. - length).max(0.))
            }
        };
        let delta = pos(
            axis(end.x, size.x, bounds.origin.x, bounds.end().x, 64.),
            axis(
                end.y,
                size.y,
                bounds.origin.y,
                bounds.end().y,
                toolbar_inset(size.x).max(64.),
            ),
        );
        if delta != Pos::default() {
            batch(|| {
                graph.camera.update(|c| c.offset = c.offset + delta);
                self.motion(end);
            });
        }
    }

    pub fn motion(self, screen: Pos) {
        let graph = self.graph();
        let camera = graph.camera.get_untracked();
        let world = camera.world(screen);
        let gesture = self.gesture.get_untracked();
        match gesture {
            Gesture::Idle => {}
            Gesture::Pan { start, camera } => graph.camera.set(Camera {
                offset: camera.offset + screen - start,
                ..camera
            }),
            Gesture::Box {
                anchor,
                original,
                region,
                ..
            } => {
                if region.is_none() && screen.distance(original.screen(anchor)) < 3. {
                    return;
                }
                let size = self.bounds.get_untracked();
                let end = pos(screen.x.clamp(0., size.x), screen.y.clamp(0., size.y));
                let region = region.or_else(|| {
                    graph.tasks.with_untracked(|tasks| {
                        tasks
                            .iter()
                            .map(|t| t.snapshot_frame())
                            .reduce(Frame::union)
                    })
                });
                self.gesture.set(Gesture::Box {
                    anchor,
                    end,
                    original,
                    region,
                });
                let area = Frame::between(anchor, camera.world(end));
                let nodes = graph.tasks.with_untracked(|tasks| {
                    tasks
                        .iter()
                        .filter(|t| t.snapshot_frame().overlaps(area))
                        .map(|t| t.id)
                        .collect()
                });
                graph.selected.set(Selection { nodes, edge: None });
            }
            Gesture::Move { start, .. } | Gesture::Resize { start, .. } => {
                let delta = (screen - start) * camera.scale.recip();
                self.drag_start.with(|saved| {
                    if saved.is_none() && screen.distance(start) < 3.0 {
                        return;
                    }
                    let before = saved.get_or_insert_with(|| graph.snapshot());
                    if let Gesture::Resize { task, extra, .. } = gesture {
                        let size = extra + delta;
                        task.extra
                            .set(pos(size.x.clamp(0.0, 480.0), size.y.clamp(0.0, 360.0)));
                    } else {
                        batch(|| before.move_by(delta))
                    }
                });
            }
            Gesture::Wire { from, .. } => {
                self.gesture.set(Gesture::Wire { from, end: screen });
                let candidate = graph.hit(world).map(|t| t.id);
                if candidate.is_some() && candidate == self.target.get_untracked() {
                    return;
                }
                let result = candidate.map(|to| graph.check(from, to));
                self.target
                    .set(candidate.filter(|_| result == Some(Ok(()))));
                self.hint.set(
                    match result {
                        Some(Ok(())) => "松开以建立依赖",
                        Some(Err(reason)) => reason,
                        None => "松开以添加后续任务，Esc 取消",
                    }
                    .into(),
                );
            }
            Gesture::Navigate {
                projection,
                original,
            } => {
                let local = pos(
                    screen.x.clamp(0.0, MAP_SIZE.x),
                    screen.y.clamp(0.0, MAP_SIZE.y),
                );
                graph.camera.set(Camera {
                    offset: self.bounds.get_untracked() * 0.5
                        - projection.world(local) * original.scale,
                    ..original
                });
            }
        }
    }

    fn double_click(self, at: Pos, task: Option<usize>) -> bool {
        let now = nsh_core::time::now();
        if let Some(first) = self.last_click.replace(None)
            && first.task == task
            && first.at.distance(at) < 6.
            && now.saturating_duration_since(first.time).as_millis() < 500
        {
            if task.is_none() {
                self.graph().selected.set(first.prior);
            }
            return true;
        }
        self.last_click.replace(Some(CanvasClick {
            at,
            time: now,
            task,
            prior: self.prior_selection.with(|s| s.clone()),
        }));
        false
    }

    pub fn release(self, screen: Pos) {
        self.motion(screen);
        let graph = self.graph();
        let camera = graph.camera.get_untracked();
        let world = camera.world(screen);
        let gesture = self.gesture.get_untracked();
        self.gesture.set(Gesture::Idle);
        match gesture {
            Gesture::Pan { start, .. } if self.tool.get_untracked() != Tool::Hand => {
                if screen.distance(start) < 3. && self.double_click(screen, None) {
                    self.blank(world - pos(WIDTH, HEIGHT) * 0.5, None);
                } else {
                    graph.selected.set(Selection::default());
                }
            }
            Gesture::Move { .. } | Gesture::Resize { .. } => {
                if let Some(before) = self.drag_start.replace(None) {
                    if matches!(gesture, Gesture::Resize { .. }) {
                        graph.reflow();
                    }
                    if before != graph.snapshot() {
                        graph.checkpoint(before);
                    }
                } else if let Gesture::Move { id, .. } = gesture
                    && let Some(task) = graph.find(id)
                {
                    graph.selected.set(Selection::single(id));
                    let frame = task.snapshot_frame();
                    let at = world - frame.origin;
                    let group = task.details.with_untracked(|d| !d.plans.is_empty());
                    let title = at.x >= 46.
                        && at.y <= PLAN_TOP
                        && at.x < frame.size.x - if group { 95. } else { 42. };
                    let configure = task.phase.get_untracked() == Phase::Draft
                        && at.y >= frame.size.y - 42.
                        && at.x < 100.;
                    if configure || title && self.double_click(screen, Some(id)) {
                        self.edit(Edit::Title(id));
                    } else {
                        self.plan_action(task, at);
                    }
                } else if let Gesture::Resize { task, .. } = gesture {
                    let details = task.details.get_untracked();
                    let inset = if details.plans.is_empty() {
                        90.0
                    } else {
                        150.0
                    };
                    let required = measure_text("600 16px system-ui", &details.title).0 + inset;
                    let width = (required - details.minimum().x).clamp(0.0, 480.0);
                    graph.checkpoint(graph.snapshot());
                    task.extra.set(pos(width, 0.0));
                    graph.reflow();
                }
            }
            Gesture::Wire { from, .. } => {
                if let Some(to) = self.target.get_untracked() {
                    graph.checkpoint(graph.snapshot());
                    graph.links.update(|links| links.push((from, to)));
                    self.hint.set("已添加依赖".into());
                } else if graph.hit(world).is_none()
                    && (Frame {
                        origin: Pos::default(),
                        size: self.bounds.get_untracked(),
                    })
                    .contains(screen)
                {
                    self.blank(world - pos(WIDTH * 0.5, 0.), Some(from));
                } else if graph.hit(world).is_none() {
                    self.hint.set(String::new());
                }
            }
            _ => {}
        }
        self.target.set(None);
    }

    pub fn cancel(self) {
        self.last_click.replace(None);
        let graph = self.graph();
        if let Some(state) = self.drag_start.replace(None) {
            graph.restore(state);
        }
        match self.gesture.get_untracked() {
            Gesture::Pan { camera, .. }
            | Gesture::Navigate {
                original: camera, ..
            } => graph.camera.set(camera),
            Gesture::Box { original, .. } => {
                graph.camera.set(original);
                graph
                    .selected
                    .set(self.prior_selection.with(|sel| sel.clone()));
            }
            Gesture::Move { .. } | Gesture::Resize { .. } | Gesture::Wire { .. } => {
                graph
                    .selected
                    .set(self.prior_selection.with(|sel| sel.clone()));
            }
            Gesture::Idle => {}
        }
        self.gesture.set(Gesture::Idle);
        self.hint.set(String::new());
        self.hover.set(None);
        self.hot.set(None);
        self.target.set(None);
    }

    pub fn navigate(self, at: Pos) {
        self.cancel();
        let graph = self.graph();
        self.gesture.set(Gesture::Navigate {
            projection: untracked(|| graph.map_camera(self.bounds.get_untracked())),
            original: graph.camera.get_untracked(),
        });
        self.motion(at);
    }

    pub fn shortcuts(self) {
        let options = KeyOptions {
            when: nsh_core::keymap::When::NotEditing,
            ..Default::default()
        };
        let bind = move |key: &str, action: fn(Board)| {
            on_key_with(key, options, move |_| {
                if self.dialog.get_untracked().is_none() {
                    action(self);
                }
            });
        };
        bind("mod+z", |b| b.undo(false));
        bind("mod+shift+z", |b| b.undo(true));
        bind("mod+a", Board::select_all);
        bind("mod+s", Board::save_snapshot);
        bind("f2", |board| {
            if let Some(task) = board.graph().current() {
                board.edit(Edit::Title(task.id));
            }
        });
        for key in ["backspace", "delete"] {
            bind(key, Board::remove);
        }
        on_key_with(
            "mod+k",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..options
            },
            move |_| {
                if self.dialog.get_untracked().is_none() {
                    self.show_dialog(crate::flows::Dialog::Search);
                }
            },
        );
        on_key_with(
            "escape",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..options
            },
            move |_| {
                if self.dialog.get_untracked().is_some() {
                    self.dialog.set(None);
                    return;
                }
                if self.gesture.get_untracked() == Gesture::Idle
                    && self.editor.get_untracked().is_none()
                {
                    self.graph().selected.set(Selection::default());
                    self.tool.set(Tool::Select);
                }
                self.editor.set(None);
                self.cancel();
            },
        );
    }
}
