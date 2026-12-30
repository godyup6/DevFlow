use crate::{
    canvas::{ACCENT, BORDER, INK, PAPER, SECONDARY, SURFACE, TINT, rect, tone},
    graph::*,
    workspace::{Board, Details, Graph, PLAN_TOP, Task, Version},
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

fn title(mut p: Painter, mut text: &str, width: f32, extra: f32) -> Painter {
    let lines = 1 + (extra / 21.0).floor() as usize;
    let font = "600 16px system-ui";
    for i in 0..lines {
        if text.is_empty() {
            break;
        }
        let y = 58.0 + i as f32 * 21.0;
        if i + 1 == lines {
            return p.fill_text(&label(text, width, font), 16.0, y);
        }
        let line = prefix(text, width, font);
        p = p.fill_text(line, 16.0, y);
        text = &text[line.len()..];
    }
    p
}

fn task_content(
    mut p: Painter,
    task: Task,
    details: &Details,
    size: Pos,
    angle: &AnimatedValue,
) -> Painter {
    let phase = task.phase.get();
    let tint = color(tone(phase));
    let muted = color(SECONDARY);
    let progress = task.progress.get().value;
    let w = size.x;
    let h = size.y;
    p = p
        .font("500 12px system-ui")
        .fill_color(muted)
        .fill_text(
            &format!("T-{:03}   /   {}", task.id + 1, task.area),
            16.0,
            26.0,
        )
        .begin_path()
        .round_rect(rect(w - 83.0, 12.0, 68.0, 21.0), px(7.0))
        .fill_color(tint.opacity(0.10))
        .fill()
        .fill_color(tint)
        .font("500 12px system-ui")
        .fill_text(phase.label(), w - 61.0, 27.0);
    if phase == Phase::Working && !reduce_motion() {
        p = p
            .save()
            .translate(w - 70.0, 22.5)
            .rotate(angle)
            .begin_path()
            .arc(0.0, 0.0, 4.3, 0.0, TAU * 0.73)
            .stroke_color(tint)
            .line_width(1.55)
            .stroke()
            .restore();
    } else {
        p = p
            .begin_path()
            .arc(w - 70.0, 22.5, 3.0, 0.0, TAU)
            .fill_color(tint)
            .fill();
    }
    p = title(
        p.fill_color(color(INK)).font("600 16px system-ui"),
        details.label(),
        w - 32.0,
        h - HEIGHT,
    );
    if phase == Phase::Draft {
        return p.font("500 12px system-ui").fill_color(muted).fill_text(
            "右键配置任务后参与模拟",
            16.0,
            h - 27.0,
        );
    }
    p = p
        .font("400 12px system-ui")
        .fill_color(muted)
        .fill_text(task.agent(), 16.0, h - 37.0)
        .font("500 12px system-ui")
        .fill_color(tint)
        .fill_text(&format!("{progress:>3}%"), w - 51.0, h - 37.0)
        .begin_path()
        .round_rect(rect(16.0, h - 24.0, w - 32.0, 5.0), px(2.5))
        .fill_color(color(BORDER))
        .fill();
    if progress > 0 {
        p = p
            .begin_path()
            .round_rect(
                rect(16.0, h - 24.0, (w - 32.0) * progress as f32 * 0.01, 5.0),
                px(2.5),
            )
            .fill_color(tint)
            .fill();
    }
    p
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

fn plans(mut p: Painter, task: Task, d: &Details, size: Pos) -> Painter {
    let w = size.x;
    let expanded = d.expanded;
    let row = d.row();
    p = p
        .fill_color(color(INK))
        .font("600 15px system-ui")
        .fill_text(
            &label(d.label(), w - 80.0, "600 15px system-ui"),
            15.0,
            28.0,
        )
        .font("500 12px system-ui")
        .fill_color(color(ACCENT))
        .fill_text(
            if expanded {
                "收起  ∧"
            } else {
                "展开  ∨"
            },
            w - 57.0,
            28.0,
        );
    for (i, plan) in d.plans.iter().enumerate() {
        let y = PLAN_TOP + i as f32 * row;
        let tint = color(match plan.version {
            Version::Live => tone(Phase::Done),
            Version::Candidate => ACCENT,
            Version::Retired => SECONDARY,
        });
        let retired = plan.version == Version::Retired;
        let ink = if retired {
            color(SECONDARY)
        } else {
            color(INK)
        };
        let name = if plan.name.is_empty() {
            "未命名方案"
        } else {
            &plan.name
        };
        let status = if plan.name.is_empty() {
            "待配置"
        } else {
            plan.version.label()
        };
        let space = if expanded && plan.diagram {
            w - 245.0
        } else {
            w - 98.0
        };
        let version = format!("{:02}", i + 1);
        p = p
            .begin_path()
            .round_rect(rect(10.0, y, w - 20.0, row - 6.0), px(8.0))
            .fill_color(if retired {
                color(PAPER)
            } else {
                color(SURFACE)
            })
            .fill()
            .stroke_color(tint.opacity(if retired { 0.20 } else { 0.46 }))
            .line_width(1.0)
            .stroke()
            .font("500 11px system-ui")
            .fill_color(tint)
            .fill_text(&version, 20.0, y + if expanded { 23.0 } else { 18.0 })
            .font("600 13px system-ui")
            .fill_color(ink)
            .fill_text(
                &label(name, space, "600 13px system-ui"),
                42.0,
                y + if expanded { 23.0 } else { 18.0 },
            )
            .font("500 12px system-ui")
            .fill_color(tint)
            .fill_text(
                status,
                w - if plan.name.is_empty() { 59.0 } else { 49.0 },
                y + if expanded { 23.0 } else { 18.0 },
            );
        if expanded {
            let action = if plan.name.is_empty() {
                "配置"
            } else {
                match plan.version {
                    Version::Live => "编辑",
                    Version::Candidate => "启用",
                    Version::Retired => "回退",
                }
            };
            let state = match plan.version {
                Version::Live => format!(
                    "{}  ·  {}%",
                    task.phase.get().label(),
                    task.progress.get().value
                ),
                Version::Retired => "已保留历史方案".into(),
                Version::Candidate if plan.name.is_empty() => "待填写方案名称".into(),
                Version::Candidate => "待选用".into(),
            };
            p = p
                .fill_color(color(SECONDARY))
                .font("400 12px system-ui")
                .fill_text(
                    &format!("{}   /   {}", task.area, task.agent()),
                    21.0,
                    y + 47.0,
                )
                .fill_text(&state, 21.0, y + 71.0)
                .begin_path()
                .round_rect(rect(w - 69.0, y + 50.0, 49.0, 25.0), px(6.0))
                .fill_color(color(TINT))
                .fill()
                .fill_color(color(ACCENT))
                .font("500 12px system-ui")
                .fill_text(action, w - 56.0, y + 67.0);
            if plan.diagram {
                p = diagram(p, w - 167.0, y + 18.0, i == 0);
            }
        }
    }
    if expanded {
        p = p
            .begin_path()
            .round_rect(rect(11.0, size.y - 39.0, w - 22.0, 28.0), px(7.0))
            .fill_color(color(TINT))
            .fill()
            .fill_color(color(ACCENT))
            .font("500 13px system-ui")
            .fill_text("＋ 添加方案", w * 0.5 - 36.0, size.y - 20.0);
    }
    p
}

fn card(task: Task, selected: bool, target: bool, zoom: f32, angle: &AnimatedValue) -> Painter {
    let d = task.details.get();
    let size = d.minimum() + task.extra.get();
    let grouped = !d.plans.is_empty();
    let accent = color(tone(task.phase.get()));
    let border = if target {
        color(tone(Phase::Done))
    } else if selected {
        color(ACCENT)
    } else if grouped {
        color(SECONDARY)
    } else {
        color(BORDER)
    };
    let mut p = Painter::new()
        .translate(9.0, 9.0)
        .scale(zoom, zoom)
        .begin_path()
        .round_rect(rect(0.0, 3.0, size.x, size.y), px(14.0))
        .fill_color(rgb(0x182351).opacity(0.055))
        .fill()
        .begin_path()
        .round_rect(rect(0.0, 0.0, size.x, size.y), px(14.0))
        .fill_color(color(SURFACE))
        .fill();
    if grouped {
        p = p.line_dash(&[px(6.0), px(4.0)]);
    }
    p = p
        .line_width(if target || selected {
            2.0 / zoom
        } else {
            1.1 / zoom
        })
        .stroke_color(border)
        .stroke()
        .line_dash(&[]);
    if zoom < 0.34 {
        return p
            .fill_color(accent)
            .fill_rect(15.0, 17.0, size.x - 30.0, 22.0)
            .fill_color(color(INK))
            .font("600 44px system-ui")
            .fill_text(&format!("#{:03}", task.id + 1), 15.0, 99.0);
    }
    p = if grouped {
        plans(p, task, &d, size)
    } else {
        task_content(p, task, &d, size, angle)
    };
    for x in [0.0, size.x] {
        p = p
            .begin_path()
            .arc(x, size.y * 0.5, 5.0, 0.0, TAU)
            .fill_color(if x == size.x {
                color(ACCENT)
            } else {
                color(SURFACE)
            })
            .fill()
            .stroke_color(if x == size.x {
                color(SURFACE)
            } else {
                color(ACCENT)
            })
            .line_width(1.65)
            .stroke();
    }
    for len in [7.0, 12.0] {
        p = p
            .begin_path()
            .move_to(size.x - 6.0 - len, size.y - 6.0)
            .line_to(size.x - 6.0, size.y - 6.0 - len)
            .stroke_color(color(SECONDARY).opacity(0.52))
            .line_width(1.2)
            .stroke();
    }
    p
}

pub fn node(board: Board, graph: Graph, id: usize, angle: AnimatedValue) -> impl IntoElement {
    board.stats.with(|m| m.mounts += 1);
    let task = graph.find(id).expect("visible task");
    let camera = graph.camera;
    let selected = computed(move || graph.selected.with(|s| s.nodes.contains(&id)));
    let target = computed(move || board.target.get() == Some(id));
    let scale = computed(move || camera.get().scale);
    let bounds = computed(move || camera.get().project(task.frame()));
    canvas(move || {
        board.stats.with(|m| m.cards += 1);
        card(task, selected.get(), target.get(), scale.get(), &angle)
    })
    .test_id(&format!("node-{id}"))
    .absolute()
    .left(move || px(bounds.get().origin.x - 9.0))
    .top(move || px(bounds.get().origin.y - 9.0))
    .w(move || px(bounds.get().size.x + 18.0))
    .h(move || px(bounds.get().size.y + 18.0))
    .pointer_events(PointerEvents::None)
}
