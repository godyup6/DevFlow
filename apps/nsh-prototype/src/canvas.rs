use crate::{
    cards::node,
    graph::{Curve, *},
    workspace::{Board, Gesture, MAP_SIZE},
};
use nsh_core::prelude::*;
use std::f32::consts::TAU;

pub const INK: AdaptiveColor = AdaptiveColor::rgb(0x212534, 0xeff1ff);
pub const SECONDARY: AdaptiveColor = AdaptiveColor::rgb(0x71798a, 0xb0b7c9);
pub const QUIET: AdaptiveColor = AdaptiveColor::rgb(0x8790a3, 0x9099ae);
pub const SURFACE: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x22242e);
pub const PAPER: AdaptiveColor = AdaptiveColor::rgb(0xf8f9fc, 0x191b23);
pub const SIDE: AdaptiveColor = AdaptiveColor::rgb(0xf5f6f9, 0x1c1e27);
pub const FIELD: AdaptiveColor = AdaptiveColor::rgb(0xf1f3f7, 0x2b2e3b);
pub const EDGE: AdaptiveColor = AdaptiveColor::rgb(0xc0c6d4, 0x555e75);
pub const BORDER: AdaptiveColor = AdaptiveColor::rgb(0xe5e7ef, 0x353846);
pub const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x5854e7, 0xacaaff);
pub const LIFT: AdaptiveColor = AdaptiveColor::rgb(0x6d69f7, 0x817cff);
pub const TINT: AdaptiveColor = AdaptiveColor::rgb(0xebebff, 0x343258);
pub const GREEN: AdaptiveColor = AdaptiveColor::rgb(0x149969, 0x4dd3a3);
pub const MINT: AdaptiveColor = AdaptiveColor::rgb(0xe5f7ef, 0x203e3b);
pub const ORANGE: AdaptiveColor = AdaptiveColor::rgb(0xd68a19, 0xf8ba5e);
pub const DANGER: AdaptiveColor = AdaptiveColor::rgb(0xd74f55, 0xff9999);
pub const GOLD: AdaptiveColor = AdaptiveColor::rgb(0xfff2da, 0x463827);

pub fn tone(phase: Phase) -> AdaptiveColor {
    match phase {
        Phase::Done => GREEN,
        Phase::Working | Phase::Assisting => ACCENT,
        Phase::Review | Phase::Permission => ORANGE,
        Phase::Failed => DANGER,
        Phase::Draft => EDGE,
        Phase::Ready | Phase::Reference | Phase::Skipped => QUIET,
    }
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

fn wire_path(p: Painter, curve: Curve) -> Painter {
    let Curve(a, c1, c2, b) = curve;
    p.move_to(a.x, a.y).bezier_curve_to(
        point(px(c1.x), px(c1.y)),
        point(px(c2.x), px(c2.y)),
        point(px(b.x), px(b.y)),
    )
}

fn wire(p: Painter, curve: Curve, tint: Hsla, width: f32) -> Painter {
    wire_path(p.begin_path(), curve)
        .stroke_color(tint)
        .line_width(width)
        .stroke()
}

fn grid(board: Board) -> Painter {
    let dimensions = board.bounds.get();
    let camera = board.graph().camera.get();
    let step = 18.;
    let mut p = Painter::new().fill_color(color(AdaptiveColor::rgb(0xdce0e9, 0x303440)));
    let mut y = camera.offset.y.rem_euclid(step);
    while y < dimensions.y {
        let mut x = camera.offset.x.rem_euclid(step);
        while x < dimensions.x {
            p = p.fill_rect(x, y, 1.7, 1.7);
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
    let hovered = board.hover.get().map(|c| c.edge);
    let filter = board.filter.get();
    let mut p = Painter::new();
    graph.routes.with(|routes| {
        for route in routes {
            let (from, to) = route.edge;
            let active = selected.nodes.contains(&from)
                || selected.nodes.contains(&to)
                || selected.edge == Some(route.edge);
            let highlight = hovered == Some(route.edge);
            let muted = !active
                && !highlight
                && filter != "全部平台"
                && [from, to]
                    .iter()
                    .all(|&id| graph.find(id).is_some_and(|t| !t.matches(filter)));
            let tint = if highlight {
                color(ACCENT)
            } else if active {
                color(LIFT)
            } else if muted {
                color(EDGE).opacity(0.38)
            } else {
                color(EDGE)
            };
            let width = if highlight {
                2.8
            } else if active {
                2.2
            } else {
                1.8
            };
            let width = (width * camera.scale).max(0.65);
            let draft = [from, to].iter().any(|&id| {
                graph
                    .find(id)
                    .is_some_and(|task| task.details.with(|d| d.title.is_empty()))
            });
            if draft {
                p = p.line_dash(&[px(6.), px(5.)]);
            }
            for part in &route.curves {
                let curve = part.screen(camera);
                if curve.bounds().overlaps(bounds) {
                    p = wire(p, curve, tint, width);
                }
            }
            if draft {
                p = p.line_dash(&[]);
            }
        }
        p
    })
}

fn overlay(board: Board) -> Painter {
    let mut p = Painter::new();
    let graph = board.graph();
    let camera = graph.camera.get();
    let viewport = board.bounds.get();
    let sources: std::collections::HashSet<_> = graph
        .links
        .with(|links| links.iter().map(|e| e.0).collect());
    let filter = board.filter.get();
    p = graph.tasks.with(|tasks| {
        for task in tasks {
            if sources.contains(&task.id) {
                continue;
            }
            let frame = task.frame();
            if !camera.visible(frame, viewport) {
                continue;
            }
            let at = camera.screen(frame.append_button());
            let hot = board.hot.get() == Some(task.id);
            let ink = if hot { color(ACCENT) } else { color(EDGE) };
            p = p
                .save()
                .translate(at.x, at.y)
                .scale(camera.scale, camera.scale)
                .global_alpha(if task.matches(filter) { 1. } else { 0.4 })
                .begin_path()
                .move_to(0., -30.)
                .line_to(0., -13.)
                .line_width(1.)
                .stroke_color(ink)
                .stroke()
                .begin_path()
                .arc(0., 0., 13., 0., TAU)
                .fill_color(color(SURFACE))
                .fill()
                .stroke();
            p = crate::icons::Glyph::Plus
                .paint(
                    p,
                    -8.,
                    -8.,
                    16.,
                    if hot { color(ACCENT) } else { color(SECONDARY) },
                )
                .restore();
        }
        p
    });
    match board.gesture.get() {
        Gesture::Wire { from, end } => {
            if let Some(task) = graph.find(from) {
                let start = camera.screen(task.frame().output());
                let tint = if board.target.get().is_some() {
                    color(tone(Phase::Done))
                } else {
                    color(ACCENT)
                };
                let end = board
                    .target
                    .get()
                    .and_then(|id| graph.find(id))
                    .map_or(end, |to| camera.screen(to.frame().input()));
                p = wire(
                    p.line_dash(&[px(6.), px(5.)]),
                    Curve::new(start, end, camera.scale),
                    tint,
                    2.5,
                )
                .line_dash(&[])
                .begin_path()
                .arc(end.x, end.y, 4.5, 0.0, TAU)
                .fill_color(tint)
                .fill();
            }
        }
        Gesture::Box { anchor, end, .. } => {
            let Frame { origin, size } = Frame::between(camera.screen(anchor), end);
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
                let scale = camera.wire_button_scale();
                p = p
                    .save()
                    .translate(control.at.x, control.at.y)
                    .scale(scale, scale)
                    .begin_path()
                    .arc(0., 0., 12.0, 0.0, TAU)
                    .fill_color(color(ACCENT))
                    .fill()
                    .stroke_color(color(SURFACE))
                    .line_width(1.8)
                    .stroke()
                    .begin_path()
                    .move_to(-5.0, 0.)
                    .line_to(5.0, 0.)
                    .move_to(0., -5.0)
                    .line_to(0., 5.0)
                    .stroke()
                    .restore();
            }
        }
        _ => {}
    }
    p
}

fn map_edges(board: Board, camera: Camera) -> Painter {
    // Include offscreen edges and every segment of a detour in one stroke.
    board.graph().routes.with(|routes| {
        let mut p = Painter::new().begin_path();
        for route in routes {
            for curve in &route.curves {
                p = wire_path(p, curve.screen(camera));
            }
        }
        p.stroke_color(color(EDGE)).line_width(1.).stroke()
    })
}

fn map_nodes(board: Board, camera: Camera, viewport: Frame) -> Painter {
    let graph = board.graph();
    let selection = graph.selected.get();
    graph.tasks.with(|tasks| {
        let mut p = Painter::new();
        for task in tasks {
            let f = camera.project(task.frame());
            let Pos { x, y } = f.origin;
            let Pos { x: w, y: h } = f.size;
            if selection.nodes.contains(&task.id) {
                p = p
                    .fill_color(color(LIFT))
                    .fill_rect(x - 2., y - 2., w + 4., h + 4.)
                    .fill_color(color(SURFACE))
                    .fill_rect(x - 1., y - 1., w + 2., h + 2.);
            }
            p = p
                .fill_color(color(tone(task.phase.get())))
                .fill_rect(x, y, w, h);
        }
        p.stroke_color(color(ACCENT))
            .line_width(1.)
            .stroke_rect(rect(
                viewport.origin.x,
                viewport.origin.y,
                viewport.size.x,
                viewport.size.y,
            ))
    })
}

pub fn minimap(board: Board) -> impl IntoElement {
    let pointer = signal(None::<Pos>);
    let projection = computed(move || match board.gesture.get() {
        Gesture::Navigate { projection, .. } => projection,
        _ => board.graph().map_camera(board.bounds.get()),
    });
    let viewport = computed(move || {
        let region = board.graph().camera.get().viewport(board.bounds.get());
        projection.get().project(region)
    });
    view()
        .test_id("minimap")
        .label("画布小地图")
        .absolute()
        .right(px(18.))
        .bottom(px(12.))
        .rounded(px(10.0))
        .bg(SURFACE)
        .shadow_sm()
        .border_1()
        .border_color(BORDER)
        .overflow_hidden()
        .w(px(MAP_SIZE.x))
        .h(px(MAP_SIZE.y))
        .cursor(move || match board.gesture.get() {
            Gesture::Navigate { .. } => Cursor::Grabbing,
            _ => Cursor::Crosshair,
        })
        .on_mouse_move(move |event: &MouseEvent| {
            pointer.set(Some(pos(event.position.x.0, event.position.y.0)));
        })
        .on_mouse_leave(move |_: &MouseEvent| pointer.set(None))
        .tooltip(
            view()
                .rounded(px(6.))
                .px(px(9.))
                .py(px(5.))
                .bg(INK)
                .max_w(px(300.))
                .child(
                    text(move || {
                        if let Some(at) = pointer.get() {
                            let world = projection.get().world(at);
                            let task = board.graph().tasks.with(|tasks| {
                                tasks
                                    .iter()
                                    .rev()
                                    .find(|t| t.frame().contains(world))
                                    .copied()
                            });
                            if let Some(task) = task {
                                return task.details.with(|details| {
                                    format!("{} · {}", details.label(), task.phase.get().label())
                                });
                            }
                        }
                        "点击或拖动小地图定位".to_owned()
                    })
                    .text_size(px(12.))
                    .text_color(SURFACE)
                    .number_of_lines(2),
                ),
        )
        .child(
            canvas(move || {
                let Frame { origin, size } = viewport.get();
                Painter::new()
                    .fill_color(rgba(0x6863f30e))
                    .fill_rect(origin.x, origin.y, size.x, size.y)
            })
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None),
        )
        .child(
            canvas(move || map_edges(board, projection.get()))
                .test_id("minimap-edges")
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None),
        )
        .child(
            canvas(move || map_nodes(board, projection.get(), viewport.get()))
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
        Timing::new(1000.0, Easing::Linear).frame_rate(30.0),
    )
    .looped(None);
    let animate = computed(move || board.running.get() && !reduce_motion());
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
                let camera = board.graph().camera;
                if camera.get_untracked() == board.fitted_camera(old) {
                    board.fit();
                } else {
                    camera.update(|c| c.offset = c.offset + (size - old) * 0.5);
                }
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
                node(board, board.graphs.with(|graphs| graphs[index]), id, angle)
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
        .on_mouse_leave(move |_: &MouseEvent| {
            board.hover.set(None);
            board.hot.set(None);
        })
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
