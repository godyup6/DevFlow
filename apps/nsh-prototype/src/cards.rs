use crate::{
    canvas::*,
    graph::*,
    icons::Glyph,
    workspace::{Board, Details, Graph, PLAN_TOP, Task, Version, letter},
};
use nsh_core::prelude::*;
use std::f32::consts::TAU;

fn prefix<'a>(text: &'a str, width: f32, font: &str) -> &'a str {
    if measure_text(font, text).0 <= width {
        return text;
    }
    let mut end = 0;
    for (i, ch) in text.char_indices() {
        let next = i + ch.len_utf8();
        if measure_text(font, &text[..next]).0 > width {
            break;
        }
        end = next;
    }
    &text[..end]
}

fn label(name: &str, width: f32, font: &str) -> String {
    if measure_text(font, name).0 <= width {
        return name.to_owned();
    }
    let short = prefix(name, width - measure_text(font, "…").0, font);
    format!("{short}…")
}

pub fn badge(task: Task) -> (Glyph, AdaptiveColor) {
    if let Some(step) = task.step {
        let shapes = if step.technical {
            [Glyph::Code2, Glyph::Database, Glyph::Layers, Glyph::Box]
        } else {
            [
                Glyph::FileSearch,
                Glyph::LayoutGrid,
                Glyph::MessageSquareText,
                Glyph::FlaskConical,
            ]
        };
        return (
            shapes[step.index % shapes.len()],
            if step.technical {
                AdaptiveColor::rgb(0x278bb3, 0x63c7ff)
            } else {
                ACCENT
            },
        );
    }
    match (task.id, task.area) {
        (0, _) | (1, "Web") => (Glyph::FileSearch, AdaptiveColor::rgb(0x397bf3, 0x83b3ff)),
        (5 | 6, _) => (Glyph::FlaskConical, AdaptiveColor::rgb(0x0caa87, 0x4dd3a3)),
        (1, _) | (4, "Web") => (Glyph::Layers, AdaptiveColor::rgb(0x337de9, 0x83b3ff)),
        (2..=4, "Android" | "iOS" | "鸿蒙") => {
            (Glyph::LayoutGrid, AdaptiveColor::rgb(0x625aea, 0xacaaff))
        }
        (3, _) => (Glyph::Code2, AdaptiveColor::rgb(0x278bb3, 0x63c7ff)),
        _ => (Glyph::Box, ACCENT),
    }
}

fn task_icon(p: Painter, task: Task, group: bool) -> Painter {
    let (symbol, hue) = badge(task);
    let (x, y, side) = if group {
        (14., 12., 28.)
    } else {
        (16., 16., 32.)
    };
    let p = p
        .begin_path()
        .round_rect(rect(x, y, side, side), px(9.))
        .fill_color(if group {
            color(SURFACE)
        } else {
            color(hue).opacity(0.12)
        })
        .fill();
    let inset = (side - 18.) * 0.5;
    symbol.paint(p, x + inset, y + inset, 18., color(hue))
}

fn lines(mut p: Painter, mut text: &str, at: Pos, width: f32, font: &str, count: usize) -> Painter {
    p = p.font(font);
    for i in 0..count {
        let y = at.y + 20. * i as f32;
        if i + 1 == count {
            return p.fill_text(&label(text, width, font), at.x, y);
        }
        let line = prefix(text, width, font);
        p = p.fill_text(line, at.x, y);
        text = &text[line.len()..];
        if text.is_empty() {
            break;
        }
    }
    p
}

fn state(mut p: Painter, phase: Phase, at: Pos, side: f32, angle: &AnimatedValue) -> Painter {
    let tint = color(tone(phase));
    p = p
        .save()
        .translate(at.x, at.y)
        .scale(side / 18., side / 18.)
        .stroke_color(tint)
        .line_width(1.8);
    p = match phase {
        Phase::Done => {
            if side > 15. {
                p = p
                    .begin_path()
                    .arc(0., 0., 8.5, 0., TAU)
                    .fill_color(tint)
                    .fill()
                    .stroke_color(color(SURFACE));
            }
            let r = if side > 15. { 4.5 } else { 6.5 };
            p.begin_path()
                .move_to(-r, 0.)
                .line_to(-r * 0.24, r * 0.7)
                .line_to(r, -r * 0.63)
                .line_width(2.3)
                .stroke()
        }
        Phase::Working | Phase::Assisting => {
            if side > 15. && !reduce_motion() {
                p = p.rotate(angle);
            }
            for i in 0..8 {
                let a = i as f32 * TAU / 8.;
                p = p
                    .begin_path()
                    .arc(0., 0., 7., a, a + 0.50)
                    .stroke_color(tint.opacity(if side > 15. {
                        0.2 + i as f32 * 0.11
                    } else {
                        1.
                    }))
                    .line_width(2.1)
                    .stroke();
            }
            p
        }
        Phase::Failed => p
            .begin_path()
            .arc(0., 0., 7.2, 0., TAU)
            .stroke()
            .begin_path()
            .move_to(0., -4.)
            .line_to(0., 1.)
            .stroke()
            .begin_path()
            .arc(0., 3.8, 1., 0., TAU)
            .fill_color(tint)
            .fill(),
        Phase::Review | Phase::Permission => p
            .begin_path()
            .arc(0., 0., 7.2, 0., TAU)
            .stroke()
            .begin_path()
            .move_to(0., -4.)
            .line_to(0., 0.)
            .line_to(3., 2.)
            .stroke(),
        _ => p.begin_path().arc(0., 0., 7.2, 0., TAU).stroke(),
    };
    p.restore()
}

fn platform_row(
    mut p: Painter,
    task: Task,
    at: Pos,
    width: f32,
    version: Version,
    angle: &AnimatedValue,
) -> Painter {
    let states = task.status();
    let single = states.len() == 1;
    let mut x = at.x;
    p = p
        .fill_color(color(BORDER))
        .fill_rect(x, at.y, width, 1.)
        .font("400 12px system-ui")
        .fill_color(color(SECONDARY));
    for (i, (name, phase)) in states.into_iter().enumerate() {
        let phase = if version == Version::Candidate
            && !matches!(phase, Phase::Reference | Phase::Skipped)
        {
            Phase::Ready
        } else {
            phase
        };
        if !single {
            x = at.x
                + match i {
                    0 => 0.,
                    1 => width * 0.5 - 8.,
                    _ => width - 43.,
                };
        }
        let y = at.y + if at.y == 0. { 16. } else { 21. };
        let label = if single {
            format!("{name} · {}", phase.label())
        } else {
            name.into()
        };
        p = state(p, phase, pos(x + 6., y), 13., angle).fill_text(&label, x + 18., y + 4.);
    }
    p
}

fn task_content(
    mut p: Painter,
    task: Task,
    details: &Details,
    size: Pos,
    zoom: f32,
    angle: &AnimatedValue,
) -> Painter {
    let phase = task.phase.get();
    let w = size.x;
    let h = size.y;
    let draft = phase == Phase::Draft;
    let width = w - if draft { 136. } else { 101. };
    let font = "600 15.5px system-ui";
    let wrap = measure_text(font, details.label()).0 > width;
    p = task_icon(p, task, false);
    p = lines(
        p.fill_color(if draft { color(SECONDARY) } else { color(INK) }),
        details.label(),
        pos(57., if wrap { 28. } else { 37. }),
        width,
        font,
        2 + ((h - HEIGHT) / 20.) as usize,
    );
    // Match the desktop canvas's compact mode without changing the card geometry.
    if zoom >= 0.62 {
        let font = "400 13px system-ui";
        let description = if draft {
            "待填写实现方案".to_owned()
        } else {
            label(&format!("方案 A · {}", task.solution), w - 32., font)
        };
        p = p
            .font(font)
            .fill_color(color(SECONDARY))
            .fill_text(&description, 16., h - 58.);
    }
    if draft {
        return p
            .font("500 12px system-ui")
            .fill_color(color(ORANGE))
            .fill_text("待配置", w - 57., 36.)
            .font("400 13px system-ui")
            .fill_color(color(BORDER))
            .fill_rect(16., h - 42., w - 32., 1.)
            .fill_color(color(ACCENT))
            .fill_text("配置节点", 16., h - 17.)
            .fill_color(color(SECONDARY))
            .fill_text("暂不执行", w - 72., h - 17.);
    }
    p = state(p, phase, pos(w - 25., 32.), 17., angle);
    platform_row(p, task, pos(16., h - 42.), w - 32., Version::Live, angle)
}

// Single local diagram for a sample plan, drawn at the same scale as its card.
fn diagram(mut p: Painter, x: f32, y: f32, vertical: bool) -> Painter {
    p = p
        .save()
        .translate(x, y)
        .begin_path()
        .round_rect(rect(0.0, 0.0, 80.0, 54.0), px(7.0))
        .fill_color(color(TINT))
        .fill();
    let nodes = if vertical {
        [(40., 12.), (16., 40.), (40., 40.), (64., 40.)]
    } else {
        [(16., 27.), (60., 11.), (60., 27.), (60., 43.)]
    };
    for (x, y) in &nodes[1..] {
        p = p
            .begin_path()
            .move_to(nodes[0].0, nodes[0].1)
            .line_to(*x, *y)
            .stroke_color(color(ACCENT).opacity(0.6))
            .line_width(1.3)
            .stroke();
    }
    for (i, (x, y)) in nodes.into_iter().enumerate() {
        p = p
            .begin_path()
            .round_rect(rect(x - 9., y - 4., 18., 8.), px(2.5))
            .fill_color(if i == 0 {
                color(ACCENT)
            } else {
                color(SURFACE)
            })
            .fill()
            .stroke_color(color(ACCENT))
            .line_width(1.0)
            .stroke();
    }
    p.restore()
}

fn plans(mut p: Painter, task: Task, d: &Details, size: Pos, angle: &AnimatedValue) -> Painter {
    let w = size.x;
    let expanded = d.expanded;
    p = task_icon(p, task, true)
        .fill_color(color(INK))
        .font("600 15.5px system-ui")
        .fill_text(
            &label(d.label(), w - 144., "600 15.5px system-ui"),
            50.,
            32.,
        );
    p = Glyph::GitBranchPlus.paint(p, w - 86., 18., 16., color(ACCENT));
    p = p.save().translate(w - 53., 26.);
    if expanded {
        p = p.rotate(TAU * 0.5);
    }
    p = Glyph::ChevronDown
        .paint(p, -7., -7., 14., color(ACCENT))
        .restore()
        .fill_color(color(ACCENT))
        .font("500 12px system-ui")
        .fill_text(if expanded { "收起" } else { "展开" }, w - 42., 31.);
    let mut y = PLAN_TOP;
    for index in d.order() {
        let plan = &d.plans[index];
        let height = d.row_height(index);
        let retired = plan.version == Version::Retired;
        let pending = plan.name.is_empty();
        let (tint, bg, edge) = match plan.version {
            Version::Live => (GREEN, MINT, color(LIFT).opacity(0.60)),
            Version::Retired => (SECONDARY, FIELD, color(EDGE)),
            Version::Candidate if pending => (QUIET, FIELD, color(QUIET)),
            Version::Candidate => (ORANGE, GOLD, color(ORANGE)),
        };
        let x = if expanded { 15. } else { 12. };
        let card_h = height - if expanded { 12. } else { 9. };
        p = p
            .begin_path()
            .round_rect(
                rect(x, y, w - 2. * x, card_h),
                px(if expanded { 12. } else { 10. }),
            )
            .fill_color(if retired { color(SIDE) } else { color(SURFACE) })
            .fill();
        if plan.version == Version::Candidate {
            p = p.line_dash(&[px(5.), px(4.)]);
        }
        p = p.line_width(1.2).stroke_color(edge).stroke().line_dash(&[]);
        let left = if expanded { 31. } else { 24. };
        let preview = expanded && plan.diagram;
        let right = w - left - if preview { 149. } else { 0. };
        let name = if pending {
            "未命名方案"
        } else {
            &plan.name
        };
        let status = if pending {
            "待配置"
        } else {
            plan.version.label()
        };
        let tag_width = if pending { 51. } else { 39. };
        let tag_x = right - tag_width - if retired && !expanded { 22. } else { 0. };
        let top = y + if expanded { 27. } else { 22. };
        let font = if expanded {
            "600 15px system-ui"
        } else {
            "600 14px system-ui"
        };
        let letter_ink = if plan.version == Version::Candidate {
            tint
        } else {
            SECONDARY
        };
        p = p
            .begin_path()
            .round_rect(rect(left, top - 11., 22., 22.), px(6.))
            .fill_color(color(if plan.version == Version::Candidate {
                bg
            } else {
                FIELD
            }))
            .fill()
            .font("600 12px system-ui")
            .fill_color(color(letter_ink))
            .fill_text(&letter(index), left + 6., top + 4.)
            .font(font)
            .fill_color(color(if retired || pending { SECONDARY } else { INK }))
            .fill_text(&label(name, tag_x - left - 35., font), left + 30., top + 5.)
            .begin_path()
            .round_rect(rect(tag_x, top - 10., tag_width, 20.), px(6.))
            .fill_color(color(bg))
            .fill()
            .fill_color(color(tint))
            .font("500 11px system-ui")
            .fill_text(status, tag_x + 8., top + 4.);
        if expanded {
            p = lines(
                p.fill_color(color(SECONDARY)),
                plan.description,
                pos(left, y + 61.),
                right - left,
                "400 13px system-ui",
                2,
            );
            p = Glyph::Bot
                .paint(p, left, y + 102., 14., color(SECONDARY))
                .font("400 12px system-ui")
                .fill_text(task.agent(), left + 19., y + 113.);
            p = Glyph::ListChecks
                .paint(p, left + 108., y + 102., 14., color(SECONDARY))
                .fill_text(
                    &format!("{} 项验收", task.checks().len()),
                    left + 127.,
                    y + 113.,
                );
            let action = match plan.version {
                Version::Live => "编辑",
                Version::Retired => "回退",
                Version::Candidate if pending => "配置",
                Version::Candidate => "启用",
            };
            p = p
                .fill_color(color(ACCENT))
                .font("500 12px system-ui")
                .fill_text(action, d.action_x(index, w) - 12., y + 113.);
            if preview {
                p = p
                    .begin_path()
                    .round_rect(rect(w - 163., y + 15., 132., 142.), px(9.))
                    .fill_color(color(PAPER))
                    .fill()
                    .stroke_color(color(BORDER))
                    .line_width(1.)
                    .stroke()
                    .font("400 11px system-ui")
                    .fill_color(color(SECONDARY))
                    .fill_text("架构图", w - 152., y + 34.)
                    .save()
                    .translate(w - 153., y + 55.)
                    .scale(1.4, 1.4);
                p = diagram(p, 0., 0., index == 0).restore();
            }
        } else if retired {
            p = Glyph::Undo2.paint(p, right - 15., top - 7., 14., color(SECONDARY));
        }
        if !retired || expanded {
            p = p
                .save()
                .translate(left, y + if expanded { 128. } else { 42. });
            p = if retired || pending {
                p.fill_color(color(BORDER))
                    .fill_rect(0., 0., right - left, 1.)
                    .fill_color(color(SECONDARY))
                    .font("400 12px system-ui")
                    .fill_text(
                        if pending {
                            "待选择平台"
                        } else {
                            task.area
                        },
                        0.,
                        20.,
                    )
            } else {
                platform_row(p, task, Pos::default(), right - left, plan.version, angle)
            };
            p = p.restore();
        }
        y += height;
    }
    if expanded {
        p = p
            .begin_path()
            .round_rect(rect(15., size.y - 51., w - 30., 36.), px(9.))
            .fill_color(color(SURFACE).opacity(0.6))
            .fill()
            .line_dash(&[px(5.), px(4.)])
            .stroke_color(color(ACCENT).opacity(0.48))
            .line_width(1.)
            .stroke()
            .line_dash(&[])
            .fill_color(color(ACCENT))
            .font("500 13px system-ui")
            .fill_text("＋ 添加方案", w * 0.5 - 36., size.y - 28.);
    }
    p
}

#[derive(Clone, Copy, PartialEq)]
struct Appearance {
    selected: bool,
    target: bool,
    hot: bool,
    dim: bool,
}

fn card(task: Task, look: Appearance, zoom: f32, angle: &AnimatedValue) -> Painter {
    let d = task.details.get();
    let size = d.minimum() + task.extra.get();
    let grouped = !d.plans.is_empty();
    let draft = d.title.is_empty();
    let active = look.selected || look.hot;
    let border = if look.target {
        GREEN
    } else if look.selected || (grouped && look.hot) {
        LIFT
    } else if draft {
        QUIET
    } else if look.hot || grouped {
        EDGE
    } else {
        BORDER
    };
    let radius = if grouped { 16. } else { 14. };
    let mut p = Painter::new().translate(9., 9.).scale(zoom, zoom);
    if look.dim && !look.target {
        p = p.global_alpha(if active { 0.62 } else { 0.4 });
    }
    if (look.selected || look.target) && !grouped {
        p = p
            .begin_path()
            .round_rect(rect(-5., -5., size.x + 10., size.y + 10.), px(radius + 5.))
            .fill_color(color(border).opacity(0.095))
            .fill();
    }
    let bg = if grouped && active {
        TINT
    } else if grouped {
        FIELD
    } else {
        SURFACE
    };
    p = p.save();
    if !grouped && !draft {
        let shadow_scale = zoom.min(1.);
        p = p.shadow(
            rgb(0x151a37).opacity(if active { 0.10 } else { 0.065 }),
            px(5. * shadow_scale),
            point(px(0.), px(2. * shadow_scale)),
        );
    }
    p = p
        .begin_path()
        .round_rect(rect(0., 0., size.x, size.y), px(radius))
        .fill_color(color(bg))
        .fill()
        .restore()
        .begin_path()
        .round_rect(rect(0., 0., size.x, size.y), px(radius));
    if grouped || draft {
        p = p.line_dash(&[px(6.), px(4.)]);
    }
    let weight = if look.target || look.selected {
        2.
    } else if grouped || draft {
        1.5
    } else {
        1.
    };
    p = p
        .line_width(weight / zoom.max(0.65))
        .stroke_color(color(border))
        .stroke()
        .line_dash(&[]);
    p = if grouped {
        plans(p, task, &d, size, angle)
    } else {
        task_content(p, task, &d, size, zoom, angle)
    };
    for y in [0., size.y] {
        p = p
            .begin_path()
            .arc(
                size.x * 0.5,
                y,
                if look.target && y == 0. { 7. } else { 5. },
                0.,
                TAU,
            )
            .fill_color(color(SURFACE))
            .fill()
            .stroke_color(color(if look.target {
                GREEN
            } else if active {
                LIFT
            } else {
                EDGE
            }))
            .line_width(1.7)
            .stroke();
    }
    if active {
        for len in [6., 11.] {
            p = p
                .begin_path()
                .move_to(size.x - 6. - len, size.y - 6.)
                .line_to(size.x - 6., size.y - 6. - len)
                .stroke_color(color(SECONDARY).opacity(0.55))
                .line_width(1.2)
                .stroke();
        }
    }
    p
}

pub fn node(board: Board, graph: Graph, id: usize, angle: AnimatedValue) -> impl IntoElement {
    board.stats.with(|m| m.mounts += 1);
    let task = graph.find(id).expect("visible task");
    let camera = graph.camera;
    let appearance = computed(move || Appearance {
        selected: graph.selected.with(|s| s.nodes.contains(&id)),
        target: board.target.get() == Some(id),
        hot: board.hot.get() == Some(id),
        dim: !task.matches(board.filter.get()),
    });
    let scale = computed(move || camera.get().scale);
    let bounds = computed(move || camera.get().project(task.frame()));
    canvas(move || {
        board.stats.with(|m| m.cards += 1);
        card(task, appearance.get(), scale.get(), &angle)
    })
    .test_id(&format!("node-{id}"))
    .absolute()
    .left(move || px(bounds.get().origin.x - 9.0))
    .top(move || px(bounds.get().origin.y - 9.0))
    .w(move || px(bounds.get().size.x + 18.0))
    .h(move || px(bounds.get().size.y + 18.0))
    .pointer_events(PointerEvents::None)
}
