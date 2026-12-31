use super::*;
use crate::flows::{Flow, UNGROUPED};
use nsh_core::element::desktop::popup_menu_at;
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, PartialEq)]
struct Row {
    id: usize,
    depth: usize,
    branch: bool,
    name: String,
}

fn rows(flows: &[Flow], category: usize, expanded: &BTreeSet<usize>) -> Vec<Row> {
    let mut branches = HashMap::<usize, Vec<&Flow>>::new();
    let mut stack = Vec::new();
    for flow in flows.iter().rev().filter(|flow| !flow.archived) {
        if let Some(parent) = flow.parent {
            branches.entry(parent.workflow).or_default().push(flow);
        } else if flow.category == category {
            stack.push((flow, 0));
        }
    }
    let mut result = Vec::new();
    while let Some((flow, depth)) = stack.pop() {
        let id = flow.id;
        let children = branches.get(&id);
        result.push(Row {
            id,
            depth,
            branch: children.is_some(),
            name: flow.name.clone(),
        });
        if let Some(children) = children
            && expanded.contains(&id)
        {
            stack.extend(children.iter().map(|child| (*child, depth + 1)));
        }
    }
    result
}

fn toggle(set: Signal<BTreeSet<usize>>, id: usize) {
    set.update(|values| {
        if !values.remove(&id) {
            values.insert(id);
        }
    });
}

fn flow_row(board: Board, item: ReadSignal<Row>, current: Memo<usize>) -> impl IntoElement {
    let row = item.get_untracked();
    let id = row.id;
    let root = row.depth == 0;
    let selected = move || current.get() == id;
    let hover = signal(false);
    let expanded = move || board.expanded.with(|values| values.contains(&id));
    let ink = move || if selected() { ACCENT } else { SECONDARY };
    view()
        .ml(px((row.depth * 16).min(20 + row.depth * 5) as f32))
        .h(px(36.))
        .flex_row()
        .items_center()
        .pl(px(5.))
        .pr(px(4.))
        .rounded(px(7.))
        .on_mouse_enter(move |_: &MouseEvent| hover.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hover.set(false))
        .bg(move || {
            if selected() {
                TINT
            } else if hover.get() {
                FIELD
            } else {
                SIDE
            }
        })
        .on_context_menu(move |e: &ContextMenuEvent| {
            let items = [
                ("工作流设置", FlowAction::Settings),
                ("重命名", FlowAction::Rename),
                ("归档", FlowAction::Archive),
                ("删除", FlowAction::Delete),
            ]
            .into_iter()
            .filter(|(_, action)| root || *action != FlowAction::Archive)
            .map(|(label, action)| {
                MenuItem::new(label).on_select(move || board.show_dialog(Dialog::Flow(id, action)))
            })
            .collect();
            drop(popup_menu_at(items, e.page_position));
        })
        .child(when(
            move || item.get().branch,
            move || {
                view()
                    .test_id(&format!("toggle-flow-{id}"))
                    .size(px(29.))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(AccessibilityRole::Button)
                    .label("展开或收起子工作流")
                    .on_press(move || toggle(board.expanded, id))
                    .child(icon(Glyph::Workflow, 16., ink))
                    .child(
                        when(expanded, move || icon(Glyph::ChevronDown, 11., ink))
                            .otherwise(move || icon(Glyph::ChevronRight, 11., ink)),
                    )
            },
        ))
        .child(
            view()
                .test_id(&format!("flow-{id}"))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .flex_1()
                .flex_row()
                .items_center()
                .h(px(36.))
                .gap(px(10.))
                .px(px(6.))
                .on_press(move |press: &PressEvent| {
                    if press.clicks == 2 {
                        board.show_dialog(Dialog::Flow(id, FlowAction::Settings));
                    } else if board.active.get_untracked() != id {
                        board.switch(id);
                    }
                })
                .child(when(
                    move || !item.get().branch,
                    move || icon(Glyph::Workflow, 16., ink),
                ))
                .child(
                    text(move || item.get().name)
                        .flex_1()
                        .text_size(px(13.))
                        .number_of_lines(1)
                        .text_color(move || if selected() { ACCENT } else { INK }),
                ),
        )
        .child(when(
            move || root && hover.get(),
            move || {
                icon_button(
                    &format!("archive-{id}"),
                    "归档工作流",
                    Glyph::Archive,
                    || false,
                    move || board.show_dialog(Dialog::Flow(id, FlowAction::Archive)),
                )
                .size(px(26.))
            },
        ))
}

fn category(board: Board, id: usize, current: Memo<usize>) -> impl IntoElement {
    let hover = signal(false);
    let open = move || !board.collapsed.with(|groups| groups.contains(&id));
    view()
        .gap(px(2.))
        .child(
            view()
                .flex_row()
                .items_center()
                .h(px(26.))
                .gap(px(1.))
                .pr(px(4.))
                .on_mouse_enter(move |_: &MouseEvent| hover.set(true))
                .on_mouse_leave(move |_: &MouseEvent| hover.set(false))
                .on_context_menu(move |e: &ContextMenuEvent| {
                    if id == UNGROUPED {
                        return;
                    }
                    drop(popup_menu_at(
                        vec![
                            MenuItem::new("编辑组别")
                                .on_select(move || board.show_dialog(Dialog::Category(Some(id)))),
                            MenuItem::new("删除组别")
                                .on_select(move || board.show_dialog(Dialog::RemoveCategory(id))),
                        ],
                        e.page_position,
                    ));
                })
                .child(
                    view()
                        .test_id(&format!("category-{id}"))
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(px(5.))
                        .px(px(7.))
                        .h(px(25.))
                        .cursor_pointer()
                        .rounded(px(7.))
                        .hover(|s| s.bg(FIELD))
                        .on_press(move || toggle(board.collapsed, id))
                        .child(
                            when(open, || icon(Glyph::ChevronDown, 13., || SECONDARY))
                                .otherwise(|| icon(Glyph::ChevronRight, 13., || SECONDARY)),
                        )
                        .child(
                            text(move || board.category(id).name)
                                .flex_1()
                                .number_of_lines(1)
                                .text_color(SECONDARY)
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM),
                        ),
                )
                .child(when(
                    move || id != UNGROUPED && hover.get(),
                    move || {
                        icon_button(
                            &format!("edit-category-{id}"),
                            "编辑组别",
                            Glyph::Settings2,
                            || false,
                            move || board.show_dialog(Dialog::Category(Some(id))),
                        )
                        .size(px(24.))
                    },
                ))
                .child(
                    icon_button(
                        &format!("new-flow-{id}"),
                        "新建工作流",
                        Glyph::Plus,
                        || false,
                        move || board.show_dialog(Dialog::Create(id)),
                    )
                    .size(px(24.)),
                ),
        )
        .child(each(
            move || {
                if !open() {
                    return Vec::new();
                }
                board
                    .flows
                    .with(|flows| board.expanded.with(|expanded| rows(flows, id, expanded)))
            },
            |row| row.id,
            move |row, _| flow_row(board, row, current),
        ))
}

pub(super) fn list(board: Board) -> impl IntoElement {
    let current = computed(move || {
        let active = board.active.get();
        let path = board.path(active);
        board.expanded.with(|open| {
            path.into_iter()
                .find(|id| !open.contains(id))
                .unwrap_or(active)
        })
    });
    view()
        .gap(px(10.))
        .pt(px(8.))
        .child(each(
            move || {
                let mut ids: Vec<_> = board
                    .categories
                    .with(|items| items.iter().map(|c| c.id).collect());
                if ids.is_empty()
                    || board.flows.with(|flows| {
                        flows
                            .iter()
                            .any(|f| !f.archived && f.parent.is_none() && f.category == UNGROUPED)
                    })
                {
                    ids.push(UNGROUPED);
                }
                ids
            },
            |id| *id,
            move |id, _| category(board, id.get_untracked(), current),
        ))
        .child(
            view().flex_row().child(
                view()
                    .test_id("new-category")
                    .flex_row()
                    .gap(px(6.))
                    .items_center()
                    .px(px(8.))
                    .py(px(7.))
                    .cursor_pointer()
                    .rounded(px(7.))
                    .hover(|s| s.bg(FIELD))
                    .on_press(move || board.show_dialog(Dialog::Category(None)))
                    .child(icon(Glyph::Plus, 14., || SECONDARY))
                    .child(caption("添加组别")),
            ),
        )
}

pub(super) fn trail(board: Board) -> impl IntoElement {
    each(
        move || {
            let mut path = board.path(board.active.get());
            path.pop();
            path
        },
        |id| *id,
        move |item, _| {
            let id = item.get_untracked();
            view()
                .flex_row()
                .flex_shrink_1()
                .items_center()
                .gap(px(4.))
                .window_drag(false)
                .child(
                    view()
                        .test_id(&format!("ancestor-{id}"))
                        .flex_shrink_1()
                        .max_w(px(136.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(FIELD))
                        .p(px(4.))
                        .on_press(move || board.ancestor(id))
                        .child(
                            text(move || board.flow(id).map_or_else(String::new, |f| f.name))
                                .number_of_lines(1)
                                .text_color(SECONDARY)
                                .text_size(px(13.)),
                        ),
                )
                .child(icon(Glyph::ChevronRight, 13., || QUIET))
        },
    )
}

pub(super) fn footer_link(
    id: &str,
    title: &'static str,
    glyph: Glyph,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .test_id(id)
        .h(px(33.))
        .cursor_pointer()
        .flex_row()
        .items_center()
        .px(px(10.))
        .gap(px(9.))
        .rounded(px(7.))
        .hover(|s| s.bg(FIELD))
        .on_press(run)
        .child(icon(glyph, 17., || SECONDARY))
        .child(text(title).text_size(px(13.)).text_color(INK))
}
