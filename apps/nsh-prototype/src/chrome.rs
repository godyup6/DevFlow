mod dialogs;
mod navigation;
mod overview;
mod search;

use crate::{
    canvas::*,
    cards::badge,
    flows::{Dialog, FlowAction},
    graph::Phase,
    icons::{Glyph, icon},
    workspace::{AGENTS, Board, Edit, Mode, Selection, Tool, Version, letter},
};
use nsh_core::{
    element::desktop::{MenuItem, popup_menu},
    prelude::*,
};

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
) -> nsh_core::element::View {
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
            AdaptiveColor::rgb(0x5854e7, 0x6962e9)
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

fn diagnostics(board: Board) -> impl IntoElement {
    let counters = signal((0, 0, 0));
    set_interval(std::time::Duration::from_millis(500), move || {
        let stats = board.stats.with(|s| (s.mounts, s.cards, s.wires));
        counters.set(stats);
    });
    view()
        .gap(px(10.0))
        .child(
            text("模拟 Agent")
                .text_color(INK)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.0)),
        )
        .child(action(
            "simulate-runs",
            || "模拟权限与失败".into(),
            false,
            move || board.simulate_runs(),
        ))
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
            text(move || format!("已接收 {} 次更新", board.graph().count.get()))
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
        ))
}

fn input(board: Board) -> impl IntoElement {
    nsh_base::input()
        .test_id("draft")
        .element_ref(&board.input)
        .flex_1()
        .h(px(28.0))
        .px(px(2.0))
        .placeholder(move || {
            match board.editor.get() {
                Some(Edit::Title(_)) => "输入任务名称",
                Some(Edit::Plan(..)) => "输入方案名称",
                None if board.graph().current().is_none() => "输入任务名称…",
                None => match board.mode.get() {
                    Mode::Next => "描述后续任务…",
                    Mode::Plan => "输入新方案名称…",
                    Mode::Rename => "输入新的任务名称…",
                },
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
            board.hint.set(String::new());
            if board.editor.get_untracked().is_some() {
                board.edit_text.set(s.to_owned())
            } else {
                board.graph().draft.set(s.to_owned())
            }
        })
        .on_submit(move |_: &str| board.submit())
}
fn icon_button(
    id: &str,
    label: &'static str,
    glyph: Glyph,
    active: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> nsh_core::element::View {
    view()
        .test_id(id)
        .role(AccessibilityRole::Button)
        .label(label)
        .tooltip(
            view()
                .rounded(px(6.))
                .px(px(9.))
                .py(px(5.))
                .bg(INK)
                .child(text(label).text_size(px(12.)).text_color(SURFACE)),
        )
        .window_drag(false)
        .cursor_pointer()
        .size(px(30.))
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .hover(|s| s.bg(FIELD))
        .active(|s| s.bg(TINT))
        .on_press(run)
        .child(icon(
            glyph,
            17.,
            move || if active() { ACCENT } else { INK },
        ))
}

fn divider() -> impl IntoElement {
    view().w(px(1.)).h(px(18.)).mx(px(4.)).bg(BORDER)
}

fn select_menu<T: Copy + PartialEq + 'static>(
    selected: Signal<T>,
    values: impl IntoIterator<Item = T>,
    label: impl Fn(T) -> &'static str,
) {
    let items = values
        .into_iter()
        .map(|item| {
            MenuItem::new(label(item))
                .checked(selected.get_untracked() == item)
                .on_select(move || selected.set(item))
        })
        .collect();
    drop(popup_menu(items));
}

fn run_alert(board: Board, failures: bool) -> impl IntoElement {
    let count = computed(move || board.pending_runs(None, failures).len());
    when(
        move || count.get() > 0,
        move || {
            let ink = move || if failures { DANGER } else { ORANGE };
            view()
                .window_drag(false)
                .cursor_pointer()
                .h(px(30.))
                .px(px(6.))
                .rounded(px(7.))
                .role(AccessibilityRole::Button)
                .test_id(if failures { "failures" } else { "assistance" })
                .hover(|s| s.bg(FIELD))
                .gap(px(4.))
                .flex_row()
                .items_center()
                .on_press(move || {
                    board.show_dialog(if failures {
                        Dialog::Failures
                    } else {
                        Dialog::Approvals(None)
                    })
                })
                .child(icon(
                    if failures {
                        Glyph::CircleAlert
                    } else {
                        Glyph::Clock
                    },
                    15.,
                    ink,
                ))
                .child(
                    text(move || {
                        format!(
                            "{} 项{}",
                            count.get(),
                            if failures { "失败" } else { "权限协助" }
                        )
                    })
                    .text_size(px(13.))
                    .text_color(ink),
                )
        },
    )
}

fn header(board: Board) -> impl IntoElement {
    view()
        .test_id("header")
        .h(px(54.))
        .bg(SURFACE)
        .window_drag(true)
        .pl(|| px(nsh_core::element::desktop::title_bar().left.0.max(76.) + 10.))
        .pr(px(15.))
        .border_b_1()
        .border_color(BORDER)
        .flex_row()
        .gap(px(8.))
        .items_center()
        .child(icon_button(
            "sidebar-toggle",
            "工作流侧栏",
            Glyph::PanelLeft,
            || false,
            move || board.sidebar.update(|v| *v = !*v),
        ))
        .child(icon_button(
            "locate",
            "搜索与命令 ⌘K",
            Glyph::Search,
            || false,
            move || board.show_dialog(Dialog::Search),
        ))
        .child(divider())
        .child(
            view()
                .test_id("project-crumb")
                .flex_row()
                .gap(px(5.))
                .px(px(6.))
                .h(px(30.))
                .items_center()
                .rounded(px(7.))
                .window_drag(false)
                .cursor_pointer()
                .hover(|s| s.bg(FIELD))
                .on_press(move || {
                    board.show_dialog(Dialog::Projects {
                        sidebar: false,
                        archived: false,
                    })
                })
                .child(
                    text(move || board.project_name())
                        .max_w(px(132.))
                        .number_of_lines(1)
                        .text_size(px(13.))
                        .text_color(SECONDARY),
                )
                .child(icon(Glyph::ChevronDown, 14., || SECONDARY)),
        )
        .child(icon(Glyph::ChevronRight, 14., || QUIET))
        .child(navigation::trail(board))
        .child(
            view()
                .flex_row()
                .window_drag(false)
                .flex_shrink_1()
                .cursor_pointer()
                .items_center()
                .gap(px(4.))
                .on_press(move || flow_menu(board))
                .child(
                    text(move || board.flow_name())
                        .flex_shrink_1()
                        .text_color(INK)
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .number_of_lines(1),
                )
                .child(icon(Glyph::ChevronDown, 15., || SECONDARY)),
        )
        .child(view().flex_1())
        .child(run_alert(board, false))
        .child(run_alert(board, true))
        .child(caption("本地模拟"))
        .child(
            view()
                .test_id("snapshot")
                .window_drag(false)
                .flex_row()
                .gap(px(6.))
                .items_center()
                .rounded(px(8.))
                .border_1()
                .border_color(BORDER)
                .h(px(34.))
                .px(px(10.))
                .cursor_pointer()
                .hover(|s| s.bg(FIELD))
                .on_press(move || {
                    let mut items =
                        vec![MenuItem::new("保存快照").on_select(move || board.save_snapshot())];
                    if board.graph().saved.with(|s| s.is_some()) {
                        items.push(
                            MenuItem::new("恢复快照").on_select(move || board.load_snapshot()),
                        );
                    }
                    drop(popup_menu(items));
                })
                .child(icon(Glyph::Camera, 16., || INK))
                .child(text("快照").text_size(px(13.)).text_color(INK)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .bg(AdaptiveColor::rgb(0x5854e7, 0x6d69f7))
                .rounded(px(8.))
                .window_drag(false)
                .cursor_pointer()
                .child(
                    view()
                        .test_id("run")
                        .h(px(34.))
                        .px(px(12.))
                        .flex_row()
                        .gap(px(6.))
                        .items_center()
                        .on_press(move || board.running.update(|v| *v = !*v))
                        .child(when(
                            move || !board.running.get(),
                            || icon(Glyph::Play, 14., || AdaptiveColor::rgb(0xffffff, 0xffffff)),
                        ))
                        .child(
                            text(move || {
                                if board.running.get() {
                                    "暂停工作流"
                                } else {
                                    "运行工作流"
                                }
                            })
                            .text_color(rgb(0xffffff))
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM),
                        ),
                )
                .child(view().w(px(1.)).h(px(34.)).bg(rgb(0xffffff).opacity(0.32)))
                .child(
                    view()
                        .w(px(30.))
                        .h(px(34.))
                        .items_center()
                        .justify_center()
                        .test_id("run-settings")
                        .on_press(move || {
                            board.show_dialog(Dialog::Flow(
                                board.active.get_untracked(),
                                FlowAction::Settings,
                            ))
                        })
                        .child(icon(Glyph::ChevronDown, 15., || {
                            AdaptiveColor::rgb(0xffffff, 0xffffff)
                        })),
                ),
        )
        .child(divider())
        .child(icon_button(
            "info-toggle",
            "详情面板",
            Glyph::PanelRight,
            || false,
            move || board.info.update(|v| *v = !*v),
        ))
}

fn flow_menu(board: Board) {
    let items = board.flows.with_untracked(|flows| {
        flows
            .iter()
            .filter(|flow| !flow.archived)
            .map(|flow| {
                let i = flow.id;
                MenuItem::new(flow.name.clone())
                    .checked(board.active.get_untracked() == i)
                    .on_select(move || board.switch(i))
            })
            .chain([
                MenuItem::separator(),
                MenuItem::new("工作流设置").on_select(move || {
                    board.show_dialog(Dialog::Flow(
                        board.active.get_untracked(),
                        FlowAction::Settings,
                    ))
                }),
                MenuItem::new("已归档").on_select(move || board.show_dialog(Dialog::Archives)),
            ])
            .collect()
    });
    drop(popup_menu(items));
}

fn sidebar_width() -> f32 {
    match window().width.0 {
        w if w <= 1120. => 183.,
        w if w <= 1320. => 196.,
        _ => 218.,
    }
}
fn inspector_width() -> f32 {
    match window().width.0 {
        w if w <= 1120. => 269.,
        w if w <= 1320. => 288.,
        _ => 310.,
    }
}

fn sidebar(board: Board) -> impl IntoElement {
    view()
        .test_id("sidebar")
        .w(|| px(sidebar_width()))
        .flex_1()
        .bg(SIDE)
        .border_r_1()
        .border_color(BORDER)
        .px(px(11.))
        .py(px(13.))
        .gap(px(10.))
        .child(
            view()
                .test_id("project-menu")
                .h(px(40.))
                .cursor_pointer()
                .rounded(px(7.))
                .hover(|s| s.bg(FIELD))
                .on_press(move || {
                    board.show_dialog(Dialog::Projects {
                        sidebar: true,
                        archived: false,
                    })
                })
                .px(px(8.))
                .flex_row()
                .items_center()
                .gap(px(9.))
                .child(
                    view()
                        .size(px(26.))
                        .rounded(px(7.))
                        .bg(rgb(0x252732))
                        .items_center()
                        .justify_center()
                        .child(icon(Glyph::Box, 17., || {
                            AdaptiveColor::rgb(0xffffff, 0xffffff)
                        })),
                )
                .child(
                    text(move || board.project_name())
                        .flex_1()
                        .number_of_lines(1)
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(INK),
                )
                .child(icon(Glyph::ChevronDown, 14., || SECONDARY)),
        )
        .child(
            view()
                .test_id("new-flow")
                .h(px(35.))
                .mx(px(4.))
                .px(px(11.))
                .rounded(px(8.))
                .border_1()
                .border_color(BORDER)
                .flex_row()
                .items_center()
                .gap(px(8.))
                .bg(SURFACE)
                .cursor_pointer()
                .hover(|s| s.bg(FIELD))
                .on_press(move || board.new_flow())
                .child(icon(Glyph::Plus, 16., || INK))
                .child(text("新建工作流").text_size(px(13.)).text_color(INK))
                .child(view().flex_1())
                .child(caption("⌘ N")),
        )
        .child(
            scroll()
                .test_id("workflow-list")
                .flex_1()
                .child(navigation::list(board)),
        )
        .child(rule())
        .child(
            view()
                .gap(px(4.))
                .child(
                    view()
                        .test_id("archives")
                        .h(px(33.))
                        .cursor_pointer()
                        .flex_row()
                        .items_center()
                        .px(px(10.))
                        .gap(px(9.))
                        .rounded(px(7.))
                        .hover(|s| s.bg(FIELD))
                        .on_press(move || board.show_dialog(Dialog::Archives))
                        .child(icon(Glyph::Archive, 17., || SECONDARY))
                        .child(text("已归档").text_size(px(13.)).text_color(INK))
                        .child(view().flex_1())
                        .child(
                            text(move || {
                                let count = board.flows.with(|flows| {
                                    flows
                                        .iter()
                                        .filter(|f| f.archived && f.parent.is_none())
                                        .count()
                                });
                                if count > 0 {
                                    count.to_string()
                                } else {
                                    String::new()
                                }
                            })
                            .text_size(px(12.))
                            .text_color(SECONDARY),
                        ),
                )
                .child(navigation::footer_link(
                    "memory",
                    "项目知识库",
                    Glyph::BookOpen,
                    move || board.show_dialog(Dialog::Memory),
                ))
                .child(navigation::footer_link(
                    "project-settings",
                    "项目组配置",
                    Glyph::Layers,
                    move || board.show_dialog(Dialog::Project(board.project.get_untracked())),
                ))
                .child(when(
                    move || board.has_active_flow(),
                    move || {
                        view()
                            .gap(px(4.))
                            .child(navigation::footer_link(
                                "history",
                                "运行记录",
                                Glyph::History,
                                move || board.show_dialog(Dialog::History),
                            ))
                            .child(navigation::footer_link(
                                "flow-settings",
                                "工作流设置",
                                Glyph::Settings2,
                                move || {
                                    board.show_dialog(Dialog::Flow(
                                        board.active.get_untracked(),
                                        FlowAction::Settings,
                                    ))
                                },
                            ))
                            .child(
                                view()
                                    .test_id("debug")
                                    .h(px(33.))
                                    .cursor_pointer()
                                    .flex_row()
                                    .items_center()
                                    .px(px(10.))
                                    .gap(px(9.))
                                    .rounded(px(7.))
                                    .bg(move || if board.debug.get() { TINT } else { SIDE })
                                    .on_press(move || board.debug.update(|v| *v = !*v))
                                    .child(icon(Glyph::Settings2, 17., || SECONDARY))
                                    .child(text("模拟与调试").text_size(px(13.)).text_color(INK))
                                    .child(view().flex_1())
                                    .child(icon(Glyph::ChevronDown, 14., || SECONDARY)),
                            )
                    },
                )),
        )
        .child(when(
            move || board.has_active_flow() && board.debug.get(),
            move || {
                scroll()
                    .test_id("diagnostics")
                    .max_h(|| px((window().height.0 - 530.).max(120.)))
                    .child(view().px(px(9.)).child(diagnostics(board)))
            },
        ))
}

fn dock(board: Board) -> impl IntoElement {
    view()
        .test_id("dock")
        .flex_row()
        .items_center()
        .bg(SURFACE)
        .border_1()
        .border_color(BORDER)
        .gap(px(1.))
        .p(px(4.))
        .rounded(px(10.))
        .shadow_sm()
        .child(
            [
                ("select", "选择与拖拽", Glyph::MousePointer2, Tool::Select),
                ("box", "框选", Glyph::BoxSelect, Tool::Box),
                ("hand", "平移画布", Glyph::Hand, Tool::Hand),
            ]
            .map(move |(id, label, glyph, tool)| {
                icon_button(
                    id,
                    label,
                    glyph,
                    move || board.tool.get() == tool,
                    move || {
                        board.cancel();
                        board.tool.set(tool)
                    },
                )
            }),
        )
        .child(divider())
        .child(icon_button(
            "zoom-out",
            "缩小",
            Glyph::Minus,
            || false,
            move || board.zoom(board.bounds.get() * 0.5, 1. / 1.18),
        ))
        .child(
            view()
                .w(px(48.))
                .h(px(30.))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded(px(7.))
                .hover(|s| s.bg(FIELD))
                .on_press(move || {
                    board.zoom(
                        board.bounds.get() * 0.5,
                        board.graph().camera.get_untracked().scale.recip(),
                    )
                })
                .child(
                    text(move || format!("{:.0}%", board.graph().camera.get().scale * 100.))
                        .test_id("zoom")
                        .text_color(INK)
                        .text_size(px(12.)),
                ),
        )
        .child(icon_button(
            "zoom-in",
            "放大",
            Glyph::Plus,
            || false,
            move || board.zoom(board.bounds.get() * 0.5, 1.18),
        ))
        .child(icon_button(
            "fit",
            "适应画布",
            Glyph::Scan,
            || false,
            move || board.fit(),
        ))
        .child(divider())
        .child(icon_button(
            "layout",
            "自动布局",
            Glyph::Network,
            || false,
            move || board.arrange(),
        ))
        .child(icon_button(
            "map",
            "切换小地图",
            Glyph::Map,
            move || board.map.get(),
            move || board.toggle_map(),
        ))
}

fn toolbar(board: Board) -> impl IntoElement {
    let wide = move || board.bounds.get().x >= 856.;
    let narrow = move || board.bounds.get().x < 630.;
    let segmented = move || wide() && board.platforms().len() <= 4;
    view()
        .absolute()
        .top(px(17.))
        .left(move || px(if wide() { 19. } else { 10. }))
        .right(move || px(if wide() { 19. } else { 10. }))
        .pointer_events(PointerEvents::BoxNone)
        .gap(px(6.))
        .items_center()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .pointer_events(PointerEvents::BoxNone)
                .child(
                    view()
                        .test_id("platforms")
                        .flex_row()
                        .items_center()
                        .gap(px(1.))
                        .bg(SURFACE)
                        .rounded(px(10.))
                        .p(px(4.))
                        .border_1()
                        .border_color(BORDER)
                        .shadow_sm()
                        .child(when(segmented, move || {
                            each(
                                move || board.platforms(),
                                |name| *name,
                                move |name, _| {
                                    let name = name.get_untracked();
                                    let selected = move || board.filter.get() == name;
                                    view()
                                        .test_id(&format!("platform-{name}"))
                                        .px(px(10.))
                                        .h(px(30.))
                                        .rounded(px(7.))
                                        .justify_center()
                                        .cursor_pointer()
                                        .bg(move || if selected() { TINT } else { SURFACE })
                                        .hover(|s| s.bg(FIELD))
                                        .on_press(move || board.filter.set(name))
                                        .child(text(name).text_size(px(12.5)).text_color(
                                            move || if selected() { ACCENT } else { INK },
                                        ))
                                },
                            )
                        }))
                        .child(when(
                            move || !segmented(),
                            move || {
                                view()
                                    .test_id("platform-picker")
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.))
                                    .px(px(9.))
                                    .h(px(30.))
                                    .cursor_pointer()
                                    .on_press(move || {
                                        select_menu(board.filter, board.platforms(), |name| name)
                                    })
                                    .child(
                                        text(move || board.filter.get())
                                            .text_color(INK)
                                            .text_size(px(12.5)),
                                    )
                                    .child(icon(Glyph::ChevronDown, 14., || SECONDARY))
                            },
                        )),
                )
                .child(when(move || !narrow(), move || dock(board)))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(1.))
                        .p(px(4.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(BORDER)
                        .bg(SURFACE)
                        .shadow_sm()
                        .child([false, true].map(move |redo| {
                            let available = move || {
                                let (a, b) = board.graph().available.get();
                                if redo { b } else { a }
                            };
                            let (id, name, glyph) = if redo {
                                ("redo", "重做", Glyph::Redo2)
                            } else {
                                ("undo", "撤销", Glyph::Undo2)
                            };
                            view()
                                .opacity(move || if available() { 1.0 } else { 0.38_f32 })
                                .child(icon_button(
                                    id,
                                    name,
                                    glyph,
                                    || false,
                                    move || {
                                        if available() {
                                            board.undo(redo)
                                        }
                                    },
                                ))
                        }))
                        .child(divider())
                        .child(
                            view()
                                .test_id("blank")
                                .role(AccessibilityRole::Button)
                                .label("添加节点")
                                .flex_row()
                                .items_center()
                                .h(px(30.))
                                .px(px(7.))
                                .gap(px(6.))
                                .rounded(px(7.))
                                .cursor_pointer()
                                .hover(|s| s.bg(FIELD))
                                .on_press(move || board.add_blank())
                                .child(icon(Glyph::Plus, 16., || INK))
                                .child(when(wide, || {
                                    text("添加节点").text_size(px(13.)).text_color(INK)
                                })),
                        ),
                ),
        )
        .child(when(narrow, move || dock(board)))
}
fn section(name: &'static str) -> impl IntoElement {
    text(name)
        .text_color(INK)
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
}

fn plan_pane(board: Board) -> impl IntoElement {
    let graph = move || board.graph();
    let task = move || graph().current();
    let versions = move || {
        task()
            .map(|t| t.details.with(|d| d.order()))
            .unwrap_or_default()
    };
    view()
        .gap(px(13.))
        .child(section("任务定义"))
        .child(
            text(move || task().map_or("", |t| t.description))
                .text_color(SECONDARY)
                .text_size(px(13.))
                .line_height(px(21.)),
        )
        .child(
            text(move || {
                task().map_or(String::new(), |t| {
                    format!(
                        "开发范围    {}",
                        if matches!(t.phase.get(), Phase::Reference | Phase::Skipped) {
                            t.phase.get().label().to_owned()
                        } else {
                            t.development()
                        }
                    )
                })
            })
            .text_color(INK)
            .text_size(px(13.)),
        )
        .child(
            text(move || task().map_or(String::new(), |t| format!("执行者        {}", t.agent())))
                .text_color(INK)
                .text_size(px(13.)),
        )
        .child(
            text(move || {
                task().map_or(String::new(), |t| {
                    graph().links.with(|edges| {
                        format!(
                            "上游 {} 个      下游 {} 个",
                            edges.iter().filter(|e| e.1 == t.id).count(),
                            edges.iter().filter(|e| e.0 == t.id).count()
                        )
                    })
                })
            })
            .text_size(px(12.))
            .text_color(SECONDARY),
        )
        .child(rule())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section("方案版本"))
                .child(when(
                    move || !versions().is_empty(),
                    move || {
                        action(
                            "plans",
                            move || {
                                task().map_or(String::new(), |t| {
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
                                if let Some(t) = task() {
                                    board.toggle_plans(t)
                                }
                            },
                        )
                    },
                )),
        )
        .child(when(
            move || versions().is_empty(),
            move || {
                view()
                    .border_1()
                    .border_color(TINT)
                    .rounded(px(10.))
                    .p(px(12.))
                    .gap(px(9.))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(9.))
                            .child(
                                text("A")
                                    .text_color(ACCENT)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(13.)),
                            )
                            .child(
                                text(move || task().map_or("", |t| t.solution))
                                    .flex_1()
                                    .text_color(INK)
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(text("现行").text_size(px(12.)).text_color(GREEN)),
                    )
                    .child(
                        text(move || {
                            task().map_or(String::new(), |t| {
                                t.status()
                                    .iter()
                                    .map(|(area, p)| format!("{area} · {}", p.label()))
                                    .collect::<Vec<_>>()
                                    .join("    ")
                            })
                        })
                        .text_size(px(12.))
                        .text_color(SECONDARY)
                        .line_height(px(19.)),
                    )
                    .child(overview::subflow(board, 0))
            },
        ))
        .child(each(
            move || {
                let Some(t) = task() else { return Vec::new() };
                let details = t.details.get();
                details
                    .order()
                    .into_iter()
                    .map(|i| (board.active.get(), t.id, i, details.plans[i].clone()))
                    .collect::<Vec<_>>()
            },
            |entry| (entry.0, entry.1, entry.2),
            move |item, _| {
                let (_, id, i, _) = item.get_untracked();
                let plan = move || item.get().3;
                let live = move || plan().version == Version::Live;
                let tone = move || match plan().version {
                    Version::Live => GREEN,
                    Version::Candidate => ORANGE,
                    Version::Retired => SECONDARY,
                };
                view()
                    .gap(px(8.))
                    .border_1()
                    .border_color(move || if live() { LIFT } else { BORDER })
                    .rounded(px(10.))
                    .p(px(11.))
                    .child(
                        view()
                            .flex_row()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                text(letter(i))
                                    .text_color(SECONDARY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(13.)),
                            )
                            .child(
                                text(move || {
                                    if plan().name.is_empty() {
                                        "未命名方案".into()
                                    } else {
                                        plan().name
                                    }
                                })
                                .flex_1()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(INK),
                            )
                            .child(
                                text(move || {
                                    if plan().name.is_empty() {
                                        "待配置"
                                    } else {
                                        plan().version.label()
                                    }
                                })
                                .text_color(tone)
                                .text_size(px(12.)),
                            ),
                    )
                    .child(
                        text(move || plan().description)
                            .text_color(SECONDARY)
                            .text_size(px(12.))
                            .line_height(px(19.)),
                    )
                    .child(
                        view()
                            .flex_row()
                            .gap(px(8.))
                            .child(action(
                                &format!("plan-edit-{i}"),
                                || "编辑".into(),
                                false,
                                move || board.edit(Edit::Plan(id, i)),
                            ))
                            .child(when(
                                move || !live() && !plan().name.is_empty(),
                                move || {
                                    action(
                                        &format!("activate-{i}"),
                                        move || {
                                            if plan().version == Version::Retired {
                                                "回退".into()
                                            } else {
                                                "启用".into()
                                            }
                                        },
                                        false,
                                        move || {
                                            if let Some(t) = task() {
                                                board.activate(t, i)
                                            }
                                        },
                                    )
                                },
                            )),
                    )
                    .child(overview::subflow(board, i))
            },
        ))
        .child(action(
            "new-plan",
            || "＋ 新建平行方案".into(),
            false,
            move || {
                if let Some(t) = task() {
                    board.new_plan(t)
                }
            },
        ))
        .child(rule())
        .child(section("验收条件"))
        .child(
            text(move || {
                task().map_or(String::new(), |t| {
                    if t.checks().is_empty() {
                        "待补充".into()
                    } else {
                        t.checks().join("  ·  ")
                    }
                })
            })
            .text_size(px(13.))
            .text_color(SECONDARY)
            .line_height(px(20.)),
        )
}

fn inspector(board: Board) -> impl IntoElement {
    let graph = move || board.graph();
    let task = move || graph().current();
    let phase = move || task().map(|t| t.phase.get());
    let selected = move || graph().selected.get();
    let heading = move || {
        let selection = selected();
        if selection.edge.is_some() {
            "已选中依赖".into()
        } else if selection.nodes.len() > 1 {
            format!("已选中 {} 个任务", selection.nodes.len())
        } else {
            task().map_or_else(
                || board.flow_name(),
                |t| t.details.with(|d| d.label().to_owned()),
            )
        }
    };
    let detail = move || task().is_some() && phase() != Some(Phase::Draft);
    view()
        .w(|| px(inspector_width()))
        .flex_1()
        .bg(SURFACE)
        .border_l_1()
        .border_color(BORDER)
        .child(
            view()
                .px(px(18.))
                .pt(px(12.))
                .pb(px(6.))
                .gap(px(10.))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(move || {
                                if selected().edge.is_some() {
                                    "依赖详情"
                                } else if selected().nodes.is_empty() {
                                    "当前工作流"
                                } else {
                                    "节点详情"
                                }
                            })
                            .text_color(SECONDARY)
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM),
                        )
                        .child(icon_button(
                            "close-panel",
                            "关闭详情",
                            Glyph::X,
                            || false,
                            move || board.info.set(false),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .child(when(
                            move || task().is_some(),
                            move || {
                                canvas(move || {
                                    let Some(t) = task() else {
                                        return Painter::new();
                                    };
                                    let (glyph, hue) = badge(t);
                                    let p = Painter::new()
                                        .begin_path()
                                        .round_rect(rect(0., 0., 34., 34.), px(9.))
                                        .fill_color(color(hue).opacity(0.12))
                                        .fill();
                                    glyph.paint(p, 7., 7., 20., color(hue))
                                })
                                .size(px(34.))
                            },
                        ))
                        .child(
                            text(heading)
                                .test_id("selection")
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(INK)
                                .number_of_lines(2)
                                .flex_1(),
                        )
                        .child(when(
                            move || task().is_some(),
                            move || {
                                view()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .rounded(px(7.))
                                    .bg(move || match phase() {
                                        Some(Phase::Done) => MINT,
                                        Some(Phase::Working) => TINT,
                                        Some(Phase::Review | Phase::Permission) => GOLD,
                                        _ => FIELD,
                                    })
                                    .child(
                                        text(move || phase().map_or("", Phase::label))
                                            .text_size(px(12.))
                                            .text_color(move || phase().map_or(SECONDARY, tone)),
                                    )
                            },
                        )),
                ),
        )
        .child(when(detail, move || {
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(18.))
                .border_b_1()
                .border_color(BORDER)
                .child(
                    ["方案", "关键代码", "执行记录"]
                        .into_iter()
                        .enumerate()
                        .map(move |(i, label)| {
                            let selected = move || board.tab.get() == i;
                            view()
                                .test_id(&format!("tab-{i}"))
                                .h(px(42.))
                                .px(px(8.))
                                .justify_center()
                                .cursor_pointer()
                                .border_b_1()
                                .border_color(move || if selected() { ACCENT } else { SURFACE })
                                .on_press(move || board.tab.set(i))
                                .child(text(label).text_size(px(13.)).text_color(move || {
                                    if selected() { ACCENT } else { SECONDARY }
                                }))
                        }),
                )
        }))
        .child(
            scroll().flex_1().child(
                view()
                    .p(px(18.))
                    .gap(px(14.))
                    .child(when(
                        move || detail() && board.tab.get() == 0,
                        move || plan_pane(board),
                    ))
                    .child(when(
                        move || detail() && board.tab.get() == 1,
                        || {
                            view()
                                .gap(px(9.))
                                .child(section("关键代码"))
                                .child(caption("本地样例暂无关联的代码文件"))
                        },
                    ))
                    .child(when(
                        move || detail() && board.tab.get() == 2,
                        move || {
                            view()
                                .gap(px(10.))
                                .child(section("最近一次模拟更新"))
                                .child(
                                    text(move || {
                                        task().map_or(String::new(), |t| {
                                            format!(
                                                "{}    T-{:03}    事件 #{}",
                                                t.agent(),
                                                t.id + 1,
                                                t.progress.get().sequence
                                            )
                                        })
                                    })
                                    .text_size(px(13.))
                                    .text_color(SECONDARY),
                                )
                                .child(each(
                                    move || {
                                        let Some(t) = task() else { return vec![] };
                                        board.runs.with(|runs| {
                                            runs.iter()
                                                .rev()
                                                .filter(|r| {
                                                    r.workflow == board.active.get()
                                                        && r.node == t.id
                                                })
                                                .map(|r| r.id)
                                                .collect::<Vec<_>>()
                                        })
                                    },
                                    |id| *id,
                                    move |id, _| {
                                        let id = id.get_untracked();
                                        action(
                                            &format!("run-details-{id}"),
                                            move || {
                                                let run = board.run(id);
                                                format!(
                                                    "{} · {}  ›",
                                                    run.state.label(),
                                                    run.space.label()
                                                )
                                            },
                                            false,
                                            move || board.show_dialog(Dialog::Run(id)),
                                        )
                                    },
                                ))
                        },
                    ))
                    .child(when(
                        move || phase() == Some(Phase::Draft),
                        || caption("待配置 · 暂停执行"),
                    ))
                    .child(when(detail, move || {
                        text(move || {
                            task().map_or(String::new(), |t| {
                                format!("{}    {}%", t.phase.get().label(), t.progress.get().value)
                            })
                        })
                        .test_id("progress")
                        .text_size(px(13.))
                        .text_color(move || phase().map_or(SECONDARY, tone))
                    }))
                    .child(when(
                        move || task().is_some(),
                        move || {
                            view()
                                .gap(px(10.))
                                .child(action(
                                    "task-settings",
                                    move || {
                                        task().map_or(String::new(), |t| {
                                            let mode = t
                                                .details
                                                .with(|d| d.worktree)
                                                .or_else(|| {
                                                    board
                                                        .flow(board.active.get())
                                                        .map(|f| f.worktree)
                                                })
                                                .unwrap_or(crate::runs::Worktree::Isolated);
                                            format!("节点配置 · {}", mode.label())
                                        })
                                    },
                                    false,
                                    move || {
                                        if let Some(t) = task() {
                                            board.show_dialog(Dialog::NodeSettings(t.id))
                                        }
                                    },
                                ))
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
                                        if let Some(t) = task() {
                                            board.edit(Edit::Title(t.id))
                                        }
                                    },
                                ))
                        },
                    ))
                    .child(when(
                        move || selected().edge.is_some(),
                        move || {
                            action(
                                "insert",
                                || "＋ 插入任务".into(),
                                true,
                                move || {
                                    if let Some(edge) = selected().edge {
                                        board.insert(edge)
                                    }
                                },
                            )
                        },
                    ))
                    .child(when(
                        move || !selected().nodes.is_empty() || selected().edge.is_some(),
                        move || {
                            action(
                                "remove",
                                move || {
                                    if selected().edge.is_some() {
                                        "删除依赖".into()
                                    } else {
                                        "删除选中任务".into()
                                    }
                                },
                                false,
                                move || board.remove(),
                            )
                        },
                    ))
                    .child(when(
                        move || selected().nodes.is_empty() && selected().edge.is_none(),
                        move || overview::summary(board),
                    )),
            ),
        )
        .child(rule())
        .child(
            view().px(px(18.)).py(px(12.)).child(
                text(move || {
                    format!(
                        "{} 个任务   ·   {} 条依赖",
                        graph().tasks.with(Vec::len),
                        graph().links.with(Vec::len)
                    )
                })
                .test_id("totals")
                .text_color(SECONDARY)
                .text_size(px(12.)),
            ),
        )
}
fn composer(board: Board) -> impl IntoElement {
    let editing = move || board.editor.get().is_some();
    let scoped = move || board.graph().selected.with(|s| !s.nodes.is_empty());
    let scope = move || {
        let graph = board.graph();
        let count = graph.selected.with(|s| s.nodes.len());
        if let Some(node) = graph.current() {
            node.details.with(|d| d.label().to_owned())
        } else if count > 1 {
            format!("已选 {count} 个节点")
        } else {
            board.flow_name()
        }
    };
    let hint = move || {
        let hint = board.hint.get();
        if !hint.is_empty() {
            return hint;
        }
        match board.editor.get() {
            Some(Edit::Title(_)) => "编辑任务名称".into(),
            Some(Edit::Plan(_, i)) => format!("编辑方案 {}", letter(i)),
            None if board.tool.get() == Tool::Box => "拖动空白处框选，Esc 退出".into(),
            None if board.hover.get().is_some() => "点 ＋ 插入任务".into(),
            _ => String::new(),
        }
    };
    view()
        .self_center()
        .w_full()
        .max_w(px(816.))
        .px(move || {
            px(if board.bounds.get().x < 630. {
                10.
            } else {
                18.
            })
        })
        .pb(px(17.))
        .child(
            view()
                .test_id("composer")
                .bg(SURFACE)
                .border_1()
                .border_color(move || if board.focused.get() { LIFT } else { EDGE })
                .shadow_sm()
                .rounded(px(16.))
                .px(px(14.))
                .py(px(11.))
                .gap(px(9.))
                .child(
                    view()
                        .h(px(25.))
                        .flex_row()
                        .items_center()
                        .gap(px(7.))
                        .child(when(
                            move || !hint().is_empty(),
                            move || {
                                text(hint)
                                    .text_color(SECONDARY)
                                    .text_size(px(12.))
                                    .number_of_lines(1)
                            },
                        ))
                        .child(when(
                            move || hint().is_empty() && board.graph().current().is_some(),
                            move || {
                                view().flex_row().gap(px(7.)).child(
                                    [Mode::Next, Mode::Plan, Mode::Rename].map(move |mode| {
                                        view()
                                            .px(px(9.))
                                            .h(px(25.))
                                            .rounded(px(7.))
                                            .justify_center()
                                            .cursor_pointer()
                                            .border_1()
                                            .border_color(BORDER)
                                            .hover(|s| s.bg(TINT))
                                            .on_press(move || {
                                                board.mode.set(mode);
                                                board.input.focus();
                                            })
                                            .child(
                                                text(mode.label()).text_size(px(12.)).text_color(
                                                    move || {
                                                        if board.mode.get() == mode {
                                                            ACCENT
                                                        } else {
                                                            SECONDARY
                                                        }
                                                    },
                                                ),
                                            )
                                    }),
                                )
                            },
                        ))
                        .child(when(
                            move || hint().is_empty() && board.graph().current().is_none(),
                            || caption("在画布空白处右键可添加待配置节点"),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(5.))
                                .max_w(relative(0.35))
                                .items_center()
                                .bg(TINT)
                                .rounded(px(6.))
                                .px(px(8.))
                                .h(px(25.))
                                .child(icon(Glyph::Workflow, 14., || ACCENT))
                                .child(
                                    text(scope)
                                        .text_color(ACCENT)
                                        .font_weight(FontWeight::MEDIUM)
                                        .number_of_lines(1)
                                        .flex_shrink_1()
                                        .text_size(px(12.)),
                                )
                                .child(when(scoped, move || {
                                    view()
                                        .test_id("clear-selection")
                                        .cursor_pointer()
                                        .on_press(move || {
                                            board.cancel();
                                            board.editor.set(None);
                                            board.mode.set(Mode::Next);
                                            board.graph().selected.set(Selection::default());
                                            board.input.focus();
                                        })
                                        .child(icon(Glyph::X, 14., || ACCENT))
                                })),
                        )
                        .child(input(board)),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.))
                        .items_center()
                        .child(when(
                            move || !editing(),
                            move || {
                                view()
                                    .flex_row()
                                    .gap(px(5.))
                                    .items_center()
                                    .child(
                                        view()
                                            .test_id("agent-choice")
                                            .flex_row()
                                            .gap(px(5.))
                                            .items_center()
                                            .cursor_pointer()
                                            .on_press(move || {
                                                select_menu(board.agent, AGENTS, |a| a)
                                            })
                                            .child(icon(Glyph::Bot, 15., || SECONDARY))
                                            .child(
                                                text(move || board.agent.get())
                                                    .text_size(px(12.5))
                                                    .text_color(SECONDARY),
                                            )
                                            .child(icon(Glyph::ChevronDown, 13., || SECONDARY)),
                                    )
                                    .child(divider())
                                    .child(when(
                                        move || board.graph().current().is_some(),
                                        move || {
                                            view()
                                                .test_id("mode-choice")
                                                .flex_row()
                                                .gap(px(5.))
                                                .items_center()
                                                .cursor_pointer()
                                                .on_press(move || {
                                                    select_menu(
                                                        board.mode,
                                                        [Mode::Next, Mode::Plan, Mode::Rename],
                                                        Mode::label,
                                                    )
                                                })
                                                .child(
                                                    text(move || board.mode.get().label())
                                                        .text_color(SECONDARY)
                                                        .text_size(px(12.5)),
                                                )
                                                .child(icon(Glyph::ChevronDown, 13., || SECONDARY))
                                        },
                                    ))
                                    .child(when(
                                        move || board.graph().current().is_none(),
                                        || caption("独立任务"),
                                    ))
                            },
                        ))
                        .child(view().flex_1())
                        .child(when(editing, move || {
                            action(
                                "cancel-edit",
                                || "取消".into(),
                                false,
                                move || {
                                    board.editor.set(None);
                                    board.hint.set(String::new());
                                },
                            )
                        }))
                        .child(when(
                            move || {
                                !editing() && board.graph().selected.with(|s| s.nodes.is_empty())
                            },
                            move || {
                                action(
                                    "quick-add",
                                    || "快速添加".into(),
                                    false,
                                    move || board.quick_add(),
                                )
                            },
                        ))
                        .child(action(
                            "add",
                            move || {
                                if editing() {
                                    "保存".into()
                                } else {
                                    "发送  ↵".into()
                                }
                            },
                            true,
                            move || board.submit(),
                        )),
                ),
        )
}

fn panel(open: Signal<bool>, width: fn() -> f32, contents: impl IntoElement) -> impl IntoElement {
    view()
        .overflow_hidden()
        .transition_all()
        .duration(|| if reduce_motion() { 0. } else { 220_f32 })
        .ease_bezier(0.22, 0.70, 0.24, 1.)
        .w(move || px(if open.get() { width() } else { 0. }))
        .opacity(move || if open.get() { 1.0_f32 } else { 0. })
        .child(contents)
}

pub fn shell(board: Board) -> impl IntoElement {
    on_key_with(
        "mod+n",
        KeyOptions {
            when: nsh_core::keymap::When::NotEditing,
            ..Default::default()
        },
        move |_| {
            if board.dialog.get_untracked().is_none() {
                board.new_flow();
            }
        },
    );
    view()
        .flex_1()
        .bg(SURFACE)
        .child(
            when(move || board.has_active_flow(), move || workspace(board)).otherwise(move || {
                when(
                    move || board.project.get().is_some(),
                    move || empty_project(board),
                )
                .otherwise(move || {
                    view()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(14.))
                        .bg(PAPER)
                        .child(icon(Glyph::Layers, 32., || SECONDARY))
                        .child(section("选择一个项目组开始"))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(8.))
                                .child(action(
                                    "browse-projects",
                                    || "已归档项目组".into(),
                                    false,
                                    move || {
                                        board.show_dialog(Dialog::Projects {
                                            sidebar: true,
                                            archived: true,
                                        })
                                    },
                                ))
                                .child(action(
                                    "add-project",
                                    || "新建项目组".into(),
                                    true,
                                    move || board.show_dialog(Dialog::Project(None)),
                                )),
                        )
                })
            }),
        )
        .child(dialogs::dialogs(board))
}

fn empty_project(board: Board) -> impl IntoElement {
    let archived = move || board.flows.with(|flows| !flows.is_empty());
    view()
        .flex_1()
        .child(view().h(px(54.)).window_drag(true))
        .child(
            view().flex_1().flex_row().child(sidebar(board)).child(
                view()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(16.))
                    .bg(PAPER)
                    .child(icon(Glyph::Workflow, 32., || SECONDARY))
                    .child(
                        text(move || {
                            if archived() {
                                "所有工作流均已归档"
                            } else {
                                "新建第一条工作流"
                            }
                        })
                        .text_color(INK)
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        view()
                            .flex_row()
                            .gap(px(10.))
                            .child(when(archived, move || {
                                action(
                                    "browse-archives",
                                    || "查看归档".into(),
                                    false,
                                    move || board.show_dialog(Dialog::Archives),
                                )
                            }))
                            .child(action(
                                "first-flow",
                                || "新建工作流".into(),
                                true,
                                move || board.new_flow(),
                            )),
                    ),
            ),
        )
}

fn workspace(board: Board) -> impl IntoElement {
    view().flex_1().bg(SURFACE).child(header(board)).child(
        view()
            .flex_1()
            .flex_row()
            .child(panel(board.sidebar, sidebar_width, sidebar(board)))
            .child(
                view()
                    .flex_1()
                    .bg(PAPER)
                    .overflow_hidden()
                    .child(
                        view()
                            .flex_1()
                            .overflow_hidden()
                            .child(stage(board))
                            .child(when(
                                move || board.graph().tasks.with(Vec::is_empty),
                                || {
                                    view()
                                        .absolute()
                                        .inset_0()
                                        .items_center()
                                        .justify_center()
                                        .pointer_events(PointerEvents::None)
                                        .child(caption("在下方输入任务，或右键画布添加空白节点"))
                                },
                            ))
                            .child(when(
                                move || board.map.get() && !board.graph().tasks.with(Vec::is_empty),
                                move || minimap(board),
                            ))
                            .child(toolbar(board)),
                    )
                    .child(composer(board)),
            )
            .child(panel(board.info, inspector_width, inspector(board))),
    )
}
