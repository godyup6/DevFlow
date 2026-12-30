use crate::canvas::{ACCENT, BORDER, INK, PAPER, SECONDARY, SURFACE, TINT, minimap, stage, tone};
use crate::graph::{Phase, SAMPLES};
use crate::workspace::{Board, Edit};
use nsh_core::prelude::*;

fn caption(label: &'static str) -> impl IntoElement {
    text(label)
        .text_color(SECONDARY)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.0))
}

fn rule() -> impl IntoElement {
    view().h(px(1.0)).bg(BORDER)
}

fn action(
    id: &str,
    label: impl Fn() -> String + 'static,
    primary: bool,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .test_id(id)
        .role(AccessibilityRole::Button)
        .cursor_pointer()
        .h(px(32.0))
        .px(px(11.0))
        .rounded(px(8.0))
        .items_center()
        .justify_center()
        .bg(if primary {
            AdaptiveColor::rgb(0x5752da, 0x6962e9)
        } else {
            PAPER
        })
        .hover(|s| {
            s.bg(if primary {
                AdaptiveColor::rgb(0x4942ce, 0x8078f9)
            } else {
                TINT
            })
        })
        .active(|s| s.opacity(0.78))
        .on_press(run)
        .child(
            text(label)
                .font_weight(FontWeight::MEDIUM)
                .number_of_lines(1)
                .text_color(if primary {
                    AdaptiveColor::rgb(0xffffff, 0xffffff)
                } else {
                    INK
                })
                .text_size(px(13.0)),
        )
}

fn branding() -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .h(px(46.0))
        .child(
            canvas(|| {
                let mut p = Painter::new()
                    .fill_color(rgb(0x5b56e4))
                    .begin_path()
                    .round_rect(
                        Bounds::new(point(px(0.0), px(0.0)), size(px(30.0), px(30.0))),
                        px(9.0),
                    )
                    .fill()
                    .stroke_color(rgb(0xffffff))
                    .line_width(2.0)
                    .begin_path()
                    .move_to(8.0, 9.0)
                    .line_to(15.0, 15.0)
                    .line_to(22.0, 9.0)
                    .move_to(15.0, 15.0)
                    .line_to(15.0, 22.0)
                    .stroke();
                for (x, y) in [(8.0, 9.0), (22.0, 9.0), (15.0, 22.0)] {
                    p = p
                        .begin_path()
                        .arc(x, y, 2.7, 0.0, std::f32::consts::TAU)
                        .fill_color(rgb(0xffffff))
                        .fill();
                }
                p
            })
            .size(px(30.0)),
        )
        .child(
            text("DevFlow")
                .text_size(px(19.0))
                .font_weight(FontWeight::BOLD)
                .text_color(INK),
        )
}

fn sidebar(board: Board) -> impl IntoElement {
    view()
        .test_id("sidebar")
        .w(px(196.0))
        .px(px(14.0))
        .py(px(16.0))
        .gap(px(8.0))
        .bg(SURFACE)
        .border_r_1()
        .border_color(BORDER)
        .child(branding())
        .child(view().h(px(10.0)))
        .child(caption("本地工作流"))
        .child(SAMPLES.into_iter().enumerate().map(move |(index, title)| {
            let selected = move || board.active.get() == index;
            view()
                .test_id(&format!("flow-{index}"))
                .role(AccessibilityRole::Button)
                .h(px(40.0))
                .flex_row()
                .items_center()
                .px(px(10.0))
                .gap(px(9.0))
                .cursor_pointer()
                .rounded(px(9.0))
                .bg(move || if selected() { TINT } else { SURFACE })
                .hover(|s| s.bg(TINT))
                .on_press(move || board.switch(index))
                .child(
                    view()
                        .size(px(8.0))
                        .rounded(px(3.0))
                        .bg(move || if selected() { ACCENT } else { SECONDARY }),
                )
                .child(
                    text(title)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(14.0))
                        .text_color(move || if selected() { ACCENT } else { INK }),
                )
        }))
        .child(view().flex_1())
        .child(rule())
        .child(view().h(px(4.0)))
        .child(caption("画布导航"))
        .child(minimap(board))
        .child(view().h(px(4.0)))
        .child(caption("任务状态"))
        .child(
            [Phase::Ready, Phase::Working, Phase::Review, Phase::Done].map(|phase| {
                view()
                    .flex_row()
                    .gap(px(10.0))
                    .items_center()
                    .h(px(22.0))
                    .child(view().size(px(8.0)).rounded_full().bg(tone(phase)))
                    .child(
                        text(phase.label())
                            .text_size(px(13.0))
                            .text_color(SECONDARY),
                    )
            }),
        )
        .child(view().h(px(8.0)))
        .child(caption("NSH  ·  隔离样例"))
}

fn toolbar(board: Board) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .h(px(68.0))
        .gap(px(8.0))
        .px(px(19.0))
        .border_b_1()
        .border_color(BORDER)
        .bg(SURFACE)
        .child(
            view()
                .flex_1()
                .gap(px(3.0))
                .child(
                    text(move || SAMPLES[board.active.get()])
                        .number_of_lines(1)
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(INK),
                )
                .child(
                    text(move || {
                        let graph = board.graph();
                        format!(
                            "{} 个任务   ·   {} 条依赖",
                            graph.tasks.with(Vec::len),
                            graph.links.with(Vec::len)
                        )
                    })
                    .test_id("totals")
                    .text_size(px(12.0))
                    .text_color(SECONDARY),
                ),
        )
        .child([false, true].map(move |redo| {
            let available = move || {
                let pair = board.graph().available.get();
                if redo { pair.1 } else { pair.0 }
            };
            view()
                .opacity(move || if available() { 1.0 } else { 0.40_f32 })
                .child(action(
                    if redo { "redo" } else { "undo" },
                    move || {
                        if redo {
                            "重做".into()
                        } else {
                            "撤销".into()
                        }
                    },
                    false,
                    move || {
                        if available() {
                            board.undo(redo)
                        }
                    },
                ))
        }))
        .child(view().w(px(1.0)).h(px(18.0)).bg(BORDER))
        .child(
            view()
                .test_id("box")
                .role(AccessibilityRole::Button)
                .cursor_pointer()
                .h(px(32.0))
                .px(px(11.0))
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .bg(move || if board.box_mode.get() { TINT } else { PAPER })
                .on_press(move || board.box_mode.update(|active| *active = !*active))
                .child(
                    text("框选")
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || if board.box_mode.get() { ACCENT } else { INK }),
                ),
        )
        .child(action(
            "zoom-out",
            || "−".into(),
            false,
            move || board.zoom(board.bounds.get() * 0.5, 1.0 / 1.18),
        ))
        .child(
            view().w(px(46.0)).items_center().child(
                text(move || format!("{:.0}%", board.graph().camera.get().scale * 100.0))
                    .test_id("zoom")
                    .text_color(INK)
                    .text_size(px(13.0)),
            ),
        )
        .child(action(
            "zoom-in",
            || "＋".into(),
            false,
            move || board.zoom(board.bounds.get() * 0.5, 1.18),
        ))
        .child(action(
            "fit",
            || "适应画布".into(),
            false,
            move || board.fit(),
        ))
}

fn inspector(board: Board) -> impl IntoElement {
    let graph = move || board.graph();
    let status = move || graph().current().map(|t| t.progress.get());
    let phase = move || graph().current().map(|t| t.phase.get());
    let counters = signal((0, 0, 0));
    set_interval(std::time::Duration::from_millis(500), move || {
        let stats = board.stats.with(|s| (s.mounts, s.cards, s.wires));
        counters.set(stats);
    });
    let details = view()
        .gap(px(15.0))
        .child(
            text(move || {
                if graph().selected.with(|s| s.edge.is_some()) {
                    "依赖详情"
                } else {
                    "任务详情"
                }
            })
            .text_color(INK)
            .text_size(px(16.0))
            .font_weight(FontWeight::SEMIBOLD),
        )
        .child(rule())
        .child(
            text(move || {
                let selection = graph().selected.get();
                if let Some((a, b)) = selection.edge {
                    format!("T-{:03}   →   T-{:03}", a + 1, b + 1)
                } else if let Some(task) = graph().current() {
                    format!("T-{:03}   /   {}", task.id + 1, task.area)
                } else if selection.nodes.is_empty() {
                    "选择卡片查看详情".into()
                } else {
                    "批量编辑".into()
                }
            })
            .test_id("task-id")
            .text_color(SECONDARY)
            .text_size(px(12.0)),
        )
        .child(
            text(move || {
                let selection = graph().selected.get();
                if selection.edge.is_some() {
                    "已选中依赖".into()
                } else if selection.nodes.len() > 1 {
                    format!("已选中 {} 个任务", selection.nodes.len())
                } else {
                    graph().current().map_or("未选中任务".into(), |t| {
                        t.details.with(|d| d.label().to_owned())
                    })
                }
            })
            .test_id("selection")
            .number_of_lines(3)
            .text_size(px(18.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(INK),
        )
        .child(
            text(move || match phase() {
                Some(Phase::Draft) => "待配置 · 暂停执行".into(),
                Some(state) => format!("{}    {}%", state.label(), status().unwrap().value),
                None if graph().selected.with(|s| s.edge.is_some()) => "可插入中间任务".into(),
                None if graph().selected.with(|s| !s.nodes.is_empty()) => {
                    "拖动任意选中卡片可整体移动".into()
                }
                None => "右键空白处可创建任务".into(),
            })
            .test_id("progress")
            .text_color(move || phase().map_or(SECONDARY, tone))
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(14.0)),
        )
        .child(
            view()
                .h(px(6.0))
                .bg(BORDER)
                .rounded_full()
                .overflow_hidden()
                .child(
                    view()
                        .h(px(6.0))
                        .rounded_full()
                        .w(move || relative(status().map_or(0.0, |p| p.value as f32 * 0.01)))
                        .bg(move || phase().map_or(SECONDARY, tone)),
                ),
        )
        .child(
            text(move || {
                let Some(id) = graph().selected.with(|s| s.only()) else {
                    return String::new();
                };
                graph().links.with(|edges| {
                    format!(
                        "上游 {} 个     下游 {} 个",
                        edges.iter().filter(|e| e.1 == id).count(),
                        edges.iter().filter(|e| e.0 == id).count()
                    )
                })
            })
            .text_size(px(13.0))
            .text_color(SECONDARY),
        )
        .child(when(
            move || graph().current().is_some(),
            move || {
                view()
                    .flex_row()
                    .gap(px(8.0))
                    .child(action(
                        "rename",
                        move || {
                            if phase() == Some(Phase::Draft) {
                                "配置任务".into()
                            } else {
                                "重命名".into()
                            }
                        },
                        false,
                        move || {
                            if let Some(task) = graph().current() {
                                board.edit(Edit::Title(task.id))
                            }
                        },
                    ))
                    .child(when(
                        move || phase() != Some(Phase::Draft),
                        move || {
                            action(
                                "new-plan",
                                || "＋ 添加方案".into(),
                                false,
                                move || {
                                    if let Some(task) = graph().current() {
                                        board.new_plan(task)
                                    }
                                },
                            )
                        },
                    ))
            },
        ))
        .child(when(
            move || {
                graph()
                    .current()
                    .is_some_and(|t| t.details.with(|d| !d.plans.is_empty()))
            },
            move || {
                view()
                    .gap(px(8.0))
                    .child(
                        text(move || {
                            graph().current().map_or(String::new(), |t| {
                                t.details.with(|d| {
                                    let name = d
                                        .plans
                                        .iter()
                                        .find(|p| p.version == crate::workspace::Version::Live)
                                        .map_or("", |p| p.name.as_str());
                                    format!("现行方案 · {name}")
                                })
                            })
                        })
                        .text_size(px(13.0))
                        .text_color(SECONDARY)
                        .number_of_lines(2),
                    )
                    .child(action(
                        "plans",
                        move || {
                            graph().current().map_or(String::new(), |t| {
                                t.details.with(|d| {
                                    if d.expanded {
                                        "收起方案".into()
                                    } else {
                                        format!("展开 {} 个方案", d.plans.len())
                                    }
                                })
                            })
                        },
                        false,
                        move || {
                            if let Some(task) = graph().current() {
                                board.toggle_plans(task)
                            }
                        },
                    ))
            },
        ))
        .child(when(
            move || graph().selected.with(|s| s.edge.is_some()),
            move || {
                action(
                    "insert",
                    || "＋ 插入任务".into(),
                    true,
                    move || {
                        if let Some(edge) = graph().selected.get().edge {
                            board.insert(edge)
                        }
                    },
                )
            },
        ))
        .child(when(
            move || {
                graph()
                    .selected
                    .with(|s| s.edge.is_some() || !s.nodes.is_empty())
            },
            move || {
                action(
                    "remove",
                    move || {
                        if graph().selected.with(|s| s.edge.is_some()) {
                            "删除依赖".into()
                        } else {
                            "删除选中任务".into()
                        }
                    },
                    false,
                    move || board.remove(),
                )
            },
        ));
    let controls = view()
        .gap(px(15.0))
        .child(
            text("模拟 Agent")
                .text_color(INK)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.0)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child([2, 10, 50].map(move |rate| {
                    let selected = move || board.rate.get() == rate;
                    view()
                        .test_id(&format!("rate-{rate}"))
                        .flex_1()
                        .h(px(32.0))
                        .rounded(px(8.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .role(AccessibilityRole::Button)
                        .bg(move || if selected() { TINT } else { PAPER })
                        .on_press(move || board.rate.set(rate))
                        .child(
                            text(format!("{rate}/秒"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || if selected() { ACCENT } else { SECONDARY }),
                        )
                })),
        )
        .child(action(
            "toggle",
            move || {
                if board.running.get() {
                    "暂停模拟".into()
                } else {
                    "继续模拟".into()
                }
            },
            true,
            move || board.running.update(|value| *value = !*value),
        ))
        .child(
            text(move || format!("已接收 {} 次更新", graph().count.get()))
                .test_id("updates")
                .text_color(INK)
                .text_size(px(13.0)),
        )
        .child(rule())
        .child(caption("窗口累计渲染"))
        .child(
            text(move || {
                let (mounts, cards, links) = counters.get();
                format!("卡片挂载      {mounts}\n卡片绘制      {cards}\n连线层绘制   {links}")
            })
            .test_id("renders")
            .line_height(px(23.0))
            .text_color(SECONDARY)
            .text_size(px(13.0)),
        )
        .child(action(
            "fps",
            || "切换 FPS 面板".into(),
            false,
            move || set_fps_enabled(!fps_enabled()),
        ));
    let panel = view()
        .p(px(19.0))
        .gap(px(15.0))
        .child(details)
        .child(rule())
        .child(controls);
    view()
        .w(px(248.0))
        .border_l_1()
        .border_color(BORDER)
        .bg(SURFACE)
        .child(scroll().flex_1().child(panel))
}

fn composer(board: Board) -> impl IntoElement {
    view()
        .px(px(18.0))
        .py(px(14.0))
        .gap(px(10.0))
        .bg(SURFACE)
        .border_t_1()
        .border_color(BORDER)
        .child(
            text(move || {
                let hint = board.hint.get();
                if !hint.is_empty() {
                    return hint;
                }
                match board.editor.get() {
                    Some(Edit::Title(id)) => {
                        format!("编辑 T-{:03} 的任务名称  ·  回车保存，Esc 取消", id + 1)
                    }
                    Some(Edit::Plan(id, index)) => format!(
                        "编辑 T-{:03} 的方案 {:02}  ·  回车保存，Esc 取消",
                        id + 1,
                        index + 1
                    ),
                    None if board.box_mode.get() => {
                        "拖动空白处框选  ·  ⇧ 点选增减任务  ·  Esc 退出框选".into()
                    }
                    None if board.hover.get().is_some() => {
                        "点 ＋ 插入任务  ·  右键连线可删除依赖".into()
                    }
                    None => {
                        "空白处拖动平移  ·  ⇧ 拖动框选  ·  右键添加任务  ·  拖动右侧圆点连线".into()
                    }
                }
            })
            .number_of_lines(1)
            .text_size(px(12.0))
            .text_color(SECONDARY),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(move || if board.focused.get() { ACCENT } else { BORDER })
                        .bg(PAPER)
                        .child(
                            nsh_base::input()
                                .test_id("draft")
                                .element_ref(&board.input)
                                .h(px(42.0))
                                .px(px(13.0))
                                .placeholder(move || {
                                    match board.editor.get() {
                                        Some(Edit::Title(_)) => "输入任务名称",
                                        Some(Edit::Plan(..)) => "输入方案名称",
                                        None => "输入任务名称，按回车添加到画布",
                                    }
                                    .to_owned()
                                })
                                .text_color(INK)
                                .text_size(px(14.0))
                                .placeholder_color(|| color(SECONDARY))
                                .caret_color(|| color(ACCENT))
                                .value(move || {
                                    if board.editor.get().is_some() {
                                        board.edit_text.get()
                                    } else {
                                        board.graph().draft.get()
                                    }
                                })
                                .on_focus(move || board.focused.set(true))
                                .on_blur(move || board.focused.set(false))
                                .on_change(move |s: &str| {
                                    if board.editor.get_untracked().is_some() {
                                        board.edit_text.set(s.to_owned())
                                    } else {
                                        board.graph().draft.set(s.to_owned())
                                    }
                                })
                                .on_submit(move |_: &str| {
                                    if board.editor.get_untracked().is_some() {
                                        board.save_edit()
                                    } else {
                                        board.add()
                                    }
                                }),
                        ),
                )
                .child(when(
                    move || board.editor.get().is_some(),
                    move || {
                        action(
                            "cancel-edit",
                            || "取消".into(),
                            false,
                            move || {
                                board.editor.set(None);
                                board.hint.set(String::new());
                            },
                        )
                    },
                ))
                .child(action(
                    "add",
                    move || {
                        if board.editor.get().is_some() {
                            "保存".into()
                        } else {
                            "＋ 添加任务".into()
                        }
                    },
                    true,
                    move || {
                        if board.editor.get_untracked().is_some() {
                            board.save_edit()
                        } else {
                            board.add()
                        }
                    },
                )),
        )
}

pub fn shell(board: Board) -> impl IntoElement {
    view()
        .flex_1()
        .flex_row()
        .bg(SURFACE)
        .child(sidebar(board))
        .child(
            view()
                .flex_1()
                .child(toolbar(board))
                .child(stage(board))
                .child(composer(board)),
        )
        .child(inspector(board))
}
