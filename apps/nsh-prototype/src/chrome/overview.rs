use super::*;
use crate::flows::{MODES, Parent};

fn tag(value: impl Fn() -> String + 'static, active: bool) -> impl IntoElement {
    view()
        .px(px(7.))
        .py(px(4.))
        .rounded(px(6.))
        .flex_shrink_1()
        .bg(if active { TINT } else { FIELD })
        .child(
            text(value)
                .number_of_lines(1)
                .text_color(if active { ACCENT } else { SECONDARY })
                .text_size(px(12.)),
        )
}

pub(super) fn summary(board: Board) -> impl IntoElement {
    let flow = move || board.flow(board.active.get());
    let rule = move || {
        flow().map_or_else(String::new, |f| {
            if f.rule.is_empty() {
                board.category(f.category).rule
            } else {
                f.rule
            }
        })
    };
    view()
        .gap(px(14.))
        .child(
            view()
                .flex_row()
                .gap(px(6.))
                .items_center()
                .child(tag(
                    move || flow().map_or_else(String::new, |f| board.category(f.category).name),
                    true,
                ))
                .child(tag(
                    move || flow().map_or_else(String::new, |f| MODES[f.mode].into()),
                    false,
                ))
                .child(when(
                    move || flow().is_some_and(|f| f.swarm),
                    || tag(|| "Swarm".into(), true),
                )),
        )
        .child(when(
            move || {
                !board
                    .pending_runs(Some(board.active.get()), false)
                    .is_empty()
            },
            move || {
                action(
                    "flow-approvals",
                    || "处理权限申请".into(),
                    false,
                    move || {
                        board.show_dialog(Dialog::Approvals(Some(board.active.get_untracked())))
                    },
                )
            },
        ))
        .child(when(
            move || !rule().is_empty(),
            move || {
                view().gap(px(7.)).child(section("任务划分规则")).child(
                    text(rule)
                        .test_id("effective-rule")
                        .text_size(px(13.))
                        .text_color(SECONDARY)
                        .line_height(px(21.)),
                )
            },
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(move || format!("{} 个节点", board.graph().tasks.with(Vec::len)))
                        .text_color(INK)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.)),
                )
                .child(tag(
                    move || format!("{} 条连线", board.graph().links.with(Vec::len)),
                    false,
                )),
        )
        .child(each(
            move || vec![board.active.get()],
            |id| *id,
            move |id, _| task_rows(board, id.get_untracked()),
        ))
}

// Keep the overview small even when the user clears a selection on the stress graph.
fn task_rows(board: Board, workflow: usize) -> impl IntoElement {
    let graph = board.graphs.with(|graphs| graphs[workflow]);
    let limit = signal(32_usize);
    view()
        .gap(px(6.))
        .child(each(
            move || {
                graph
                    .tasks
                    .with(|tasks| tasks.iter().take(limit.get()).copied().collect::<Vec<_>>())
            },
            |task| task.id,
            move |row, _| {
                let task = row.get_untracked();
                let (glyph, tint) = badge(task);
                view()
                    .test_id(&format!("overview-task-{}", task.id))
                    .h(px(36.))
                    .gap(px(8.))
                    .px(px(8.))
                    .flex_row()
                    .items_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .bg(PAPER)
                    .hover(|s| s.bg(TINT))
                    .on_press(move || search::locate(board, task.id, None))
                    .child(icon(glyph, 15., move || tint))
                    .child(
                        text(move || task.details.with(|d| d.label().to_owned()))
                            .flex_1()
                            .number_of_lines(1)
                            .text_size(px(13.))
                            .text_color(INK),
                    )
                    .child(
                        text(move || task.phase.get().label())
                            .text_color(move || tone(task.phase.get()))
                            .text_size(px(12.)),
                    )
            },
        ))
        .child(when(
            move || graph.tasks.with(Vec::len) > limit.get(),
            move || {
                action(
                    "more-tasks",
                    || "显示更多节点".into(),
                    false,
                    move || limit.update(|n| *n += 32),
                )
            },
        ))
}

pub(super) fn subflow(board: Board, index: usize) -> impl IntoElement {
    let owner = move || {
        let task = board.graph().current()?;
        let plan_id = task.details.with(|d| {
            if d.plans.is_empty() && index == 0 {
                Some(0)
            } else {
                d.plans.get(index).map(|p| p.id)
            }
        })?;
        Some(Parent {
            workflow: board.active.get(),
            task: task.id,
            plan: index,
            plan_id,
        })
    };
    let linked = move || owner().and_then(|parent| board.child(parent));
    let available = move || {
        board.graph().current().is_some_and(|task| {
            !matches!(
                task.phase.get(),
                Phase::Reference | Phase::Skipped | Phase::Draft
            ) && task.details.with(|d| {
                d.plans.is_empty() && index == 0
                    || d.plans
                        .get(index)
                        .is_some_and(|p| p.version != Version::Retired && !p.name.is_empty())
            })
        })
    };
    view()
        .child(when(
            move || linked().is_none() && available(),
            move || {
                view()
                    .test_id(&format!("new-child-{index}"))
                    .cursor_pointer()
                    .py(px(4.))
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .on_press(move || {
                        if let Some(parent) = owner() {
                            board.show_dialog(Dialog::Child(parent))
                        }
                    })
                    .child(icon(Glyph::Workflow, 14., || ACCENT))
                    .child(text("创建子工作流").text_size(px(12.)).text_color(ACCENT))
            },
        ))
        .child(each(
            move || linked().into_iter().collect::<Vec<_>>(),
            |id| *id,
            move |item, _| {
                let id = item.get_untracked();
                let graph = board.graphs.with(|graphs| graphs[id]);
                let expanded = signal(false);
                view()
                    .gap(px(6.))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .child(when(
                                move || !graph.tasks.with(Vec::is_empty),
                                move || {
                                    view()
                                        .test_id(&format!("show-children-{id}"))
                                        .size(px(20.))
                                        .justify_center()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_press(move || expanded.update(|v| *v = !*v))
                                        .child(
                                            when(
                                                move || expanded.get(),
                                                || icon(Glyph::ChevronDown, 14., || SECONDARY),
                                            )
                                            .otherwise(|| {
                                                icon(Glyph::ChevronRight, 14., || SECONDARY)
                                            }),
                                        )
                                },
                            ))
                            .child(
                                view()
                                    .test_id(&format!("child-{id}"))
                                    .flex_1()
                                    .flex_row()
                                    .gap(px(6.))
                                    .items_center()
                                    .cursor_pointer()
                                    .py(px(6.))
                                    .on_press(move || board.switch(id))
                                    .child(icon(Glyph::Workflow, 14., || ACCENT))
                                    .child(text("子工作流").text_size(px(12.)).text_color(ACCENT))
                                    .child(view().flex_1())
                                    .child(
                                        text(move || {
                                            graph.tasks.with(|tasks| {
                                                if tasks.is_empty() {
                                                    return "待添加任务".into();
                                                }
                                                let done = tasks
                                                    .iter()
                                                    .filter(|task| task.phase.get() == Phase::Done)
                                                    .count();
                                                format!("{done} / {}", tasks.len())
                                            })
                                        })
                                        .text_size(px(12.))
                                        .text_color(SECONDARY),
                                    )
                                    .child(icon(Glyph::ChevronRight, 14., || ACCENT)),
                            ),
                    )
                    .child(when(
                        move || expanded.get(),
                        move || {
                            each(
                                move || graph.tasks.get(),
                                |task| task.id,
                                move |item, _| {
                                    let task = item.get_untracked();
                                    view()
                                        .test_id(&format!("child-{id}-task-{}", task.id))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.))
                                        .cursor_pointer()
                                        .py(px(4.))
                                        .on_press(move || {
                                            board.switch(id);
                                            search::locate(board, task.id, None);
                                        })
                                        .child(
                                            text(move || {
                                                task.details.with(|d| d.label().to_owned())
                                            })
                                            .flex_1()
                                            .number_of_lines(1)
                                            .text_size(px(12.))
                                            .text_color(INK),
                                        )
                                        .child(
                                            text(move || task.phase.get().label())
                                                .text_size(px(12.))
                                                .text_color(move || tone(task.phase.get())),
                                        )
                                },
                            )
                        },
                    ))
            },
        ))
}
