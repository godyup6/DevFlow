use crate::{
    cards::node,
    graph::{Curve, *},
    workspace::{Board, Gesture, MAP_SIZE},
};
use nsh_core::prelude::*;
use std::f32::consts::TAU;

pub const INK: AdaptiveColor = AdaptiveColor::rgb(0x202537, 0xeff1ff);
pub const SECONDARY: AdaptiveColor = AdaptiveColor::rgb(0x67718a, 0xacb3ca);
pub const SURFACE: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x222530);
pub const PAPER: AdaptiveColor = AdaptiveColor::rgb(0xf6f7fb, 0x191b24);
pub const BORDER: AdaptiveColor = AdaptiveColor::rgb(0xe1e5ee, 0x373c4e);
pub const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x5752da, 0xaaa7ff);
pub const TINT: AdaptiveColor = AdaptiveColor::rgb(0xeae9ff, 0x383456);

pub fn tone(phase: Phase) -> AdaptiveColor {
    match phase {
        Phase::Done => AdaptiveColor::rgb(0x07876c, 0x52d8b9),
        Phase::Working => ACCENT,
        Phase::Review => AdaptiveColor::rgb(0xb46707, 0xf6bf66),
        Phase::Draft => AdaptiveColor::rgb(0x93604b, 0xdfb794),
        Phase::Ready => SECONDARY,
    }
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

fn wire(p: Painter, curve: Curve, tint: Hsla, width: f32) -> Painter {
    let Curve(a, c1, c2, b) = curve;
    p.begin_path()
        .stroke_color(tint)
        .line_width(width)
        .move_to(a.x, a.y)
        .bezier_curve_to(
            point(px(c1.x), px(c1.y)),
            point(px(c2.x), px(c2.y)),
            point(px(b.x), px(b.y)),
        )
        .stroke()
}

fn grid(board: Board) -> Painter {
    let dimensions = board.bounds.get();
    let camera = board.graph().camera.get();
    let mut step = 24.0 * camera.scale;
    while step < 15.0 {
        step *= 2.0;
    }
    let mut p = Painter::new().fill_color(color(AdaptiveColor::rgb(0xd7dce9, 0x303748)));
    let mut y = camera.offset.y.rem_euclid(step);
    while y < dimensions.y {
        let mut x = camera.offset.x.rem_euclid(step);
        while x < dimensions.x {
            p = p.fill_rect(x, y, 1.5, 1.5);
            x += step;
        }
        y += step;
    }
    p
}

fn connections(board: Board) -> Painter {
    board.stats.with(|m| m.wires += 1);
    let graph = board.graph();
    let camera = graph.camera.get();
    let bounds = Frame {
        origin: Pos::default(),
        size: board.bounds.get(),
    }
    .padded(10.0);
    let selected = graph.selected.get();
    let normal = color(AdaptiveColor::rgb(0xb5bed2, 0x505970));
    let mut p = Painter::new();
    graph.routes.with(|routes| {
        for route in routes {
            let (from, to) = route.edge;
            let active = selected.nodes.contains(&from)
                || selected.nodes.contains(&to)
                || selected.edge == Some(route.edge);
            let tint = if active { color(ACCENT) } else { normal };
            let width = if active { 2.0 } else { 1.35 };
            for part in &route.curves {
                let curve = part.screen(camera);
                if curve.bounds().overlaps(bounds) {
                    p = wire(p, curve, tint, width);
                }
            }
        }
        p
    })
}

fn overlay(board: Board) -> Painter {
    let mut p = Painter::new();
    let graph = board.graph();
    let camera = graph.camera.get();
    match board.gesture.get() {
        Gesture::Wire { from, end } => {
            if let Some(task) = graph.find(from) {
                let start = camera.screen(task.frame().output());
                let tint = if board.target.get().is_some() {
                    color(tone(Phase::Done))
                } else {
                    color(ACCENT)
                };
                p = wire(p, Curve::new(start, end, camera.scale), tint, 2.5)
                    .begin_path()
                    .arc(end.x, end.y, 4.5, 0.0, TAU)
                    .fill_color(tint)
                    .fill();
            }
        }
        Gesture::Box { start, end } => {
            let Frame { origin, size } = Frame::between(start, end);
            p = p
                .fill_color(color(ACCENT).opacity(0.10))
                .fill_rect(origin.x, origin.y, size.x, size.y)
                .stroke_color(color(ACCENT))
                .line_width(1.0)
                .line_dash(&[px(4.0), px(3.0)])
                .stroke_rect(rect(origin.x, origin.y, size.x, size.y));
        }
        Gesture::Idle => {
            if let Some(control) = board.hover.get() {
                let Pos { x, y } = control.at;
                p = p
                    .begin_path()
                    .arc(x, y, 12.0, 0.0, TAU)
                    .fill_color(color(ACCENT))
                    .fill()
                    .stroke_color(color(SURFACE))
                    .line_width(1.8)
                    .stroke()
                    .begin_path()
                    .move_to(x - 5.0, y)
                    .line_to(x + 5.0, y)
                    .move_to(x, y - 5.0)
                    .line_to(x, y + 5.0)
                    .stroke();
            }
        }
        _ => {}
    }
    p
}

fn map_paint(board: Board) -> Painter {
    let graph = board.graph();
    let size = board.bounds.get();
    let camera = match board.gesture.get() {
        Gesture::Navigate { projection, .. } => projection,
        _ => graph.map_camera(size),
    };
    let viewport = camera.project(graph.camera.get().viewport(size));
    let area = rect(
        viewport.origin.x,
        viewport.origin.y,
        viewport.size.x,
        viewport.size.y,
    );
    let selection = graph.selected.get();
    let mut p = Painter::new()
        .fill_color(color(ACCENT).opacity(0.08))
        .fill_rect(
            viewport.origin.x,
            viewport.origin.y,
            viewport.size.x,
            viewport.size.y,
        );
    graph.tasks.with(|tasks| {
        for task in tasks {
            let f = camera.project(task.frame());
            let Pos { x, y } = f.origin;
            let w = f.size.x.max(2.0);
            let h = f.size.y.max(1.5);
            if selection.nodes.contains(&task.id) {
                p = p.stroke_color(color(INK)).line_width(1.0).stroke_rect(rect(
                    x - 1.5,
                    y - 1.5,
                    w + 3.0,
                    h + 3.0,
                ));
            }
            p = p
                .fill_color(color(tone(task.phase.get())))
                .fill_rect(x, y, w, h);
        }
        p.stroke_color(color(ACCENT))
            .line_width(1.5)
            .stroke_rect(area)
    })
}

pub fn minimap(board: Board) -> impl IntoElement {
    view()
        .test_id("minimap")
        .rounded(px(10.0))
        .bg(PAPER)
        .overflow_hidden()
        .w(px(MAP_SIZE.x))
        .h(px(MAP_SIZE.y))
        .cursor_pointer()
        .child(
            canvas(move || map_paint(board))
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None),
        )
        .claim_touches(TouchClaim::on_start())
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| board.navigate(mouse(e)))
        .on_responder_move(move |e: &ResponderEvent| board.motion(mouse(e)))
        .on_responder_release(move |e: &ResponderEvent| board.release(mouse(e)))
        .on_responder_terminate(move |_: &ResponderEvent| board.cancel())
}

fn mouse(e: &ResponderEvent) -> Pos {
    pos(e.location.x.0, e.location.y.0)
}

pub fn stage(board: Board) -> impl IntoElement {
    board.shortcuts();
    let angle = animated_value(0.0);
    let spin = Animation::timing(
        &angle,
        TAU,
        Timing::new(1100.0, Easing::Linear).frame_rate(30.0),
    )
    .looped(None);
    let animate = computed(move || {
        board.running.get() && !reduce_motion() && board.graph().camera.get().scale >= 0.34
    });
    effect(move || {
        if animate.get() {
            drop(spin.start());
        } else {
            spin.stop();
        }
    });
    let visible = move || {
        let graph = board.graph();
        let size = board.bounds.get();
        let camera = graph.camera.get();
        let index = board.active.get();
        graph.tasks.with(|tasks| {
            tasks
                .iter()
                .filter_map(|t| camera.visible(t.frame(), size).then_some((index, t.id)))
                .collect::<Vec<_>>()
        })
    };
    view()
        .flex_1()
        .overflow_hidden()
        .bg(PAPER)
        .test_id("stage")
        .on_layout(move |b: &Bounds<Points>| {
            let size = pos(b.size.width.0, b.size.height.0);
            if size.x <= 0.0 || size.y <= 0.0 {
                return;
            }
            let old = board.bounds.get_untracked();
            board.bounds.set(size);
            if old == Pos::default() {
                board.initial_camera()
            } else if old != size {
                board
                    .graph()
                    .camera
                    .update(|c| c.offset = c.offset + (size - old) * 0.5);
            }
        })
        .child(
            canvas(move || grid(board))
                .test_id("grid")
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None),
        )
        .child(
            canvas(move || connections(board))
                .test_id("edges")
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None),
        )
        .child(each(
            visible,
            |key| *key,
            move |item, _| {
                let (index, id) = item.get_untracked();
                node(board, board.graphs[index], id, angle)
            },
        ))
        .child(
            canvas(move || overlay(board))
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None),
        )
        .claim_touches(TouchClaim::on_start())
        .keep_touches(true)
        .on_context_menu(move |e: &ContextMenuEvent| board.context(e))
        .on_mouse_move(move |e: &MouseEvent| board.hover_wire(pos(e.position.x.0, e.position.y.0)))
        .on_mouse_leave(move |_: &MouseEvent| board.hover.set(None))
        .on_responder_grant(move |e: &ResponderEvent| {
            board.start(mouse(e), e.modifiers.shift || e.modifiers.cmd)
        })
        .on_responder_move(move |e: &ResponderEvent| board.motion(mouse(e)))
        .on_responder_release(move |e: &ResponderEvent| board.release(mouse(e)))
        .on_responder_terminate(move |_: &ResponderEvent| board.cancel())
        .on_wheel(move |e: &WheelEvent| {
            board.hover.set(None);
            let delta = e.delta.points(px(34.0));
            if e.modifiers.ctrl || e.modifiers.cmd {
                board.zoom(
                    pos(e.position.x.0, e.position.y.0),
                    (delta.y.0 * 0.006).exp(),
                );
            } else if board.gesture.get_untracked() == Gesture::Idle {
                board
                    .graph()
                    .camera
                    .update(|c| c.offset = c.offset + pos(delta.x.0, delta.y.0));
            }
        })
        .on_pinch(move |e: &PinchEvent| {
            board.zoom(pos(e.position.x.0, e.position.y.0), 1.0 + e.delta.0)
        })
}
