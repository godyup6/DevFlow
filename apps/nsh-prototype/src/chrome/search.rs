use super::*;
use crate::workspace::PLAN_TOP;

const PAGE: usize = 8;

#[derive(Clone, Copy)]
enum Target {
    Command(fn(Board)),
    Node(usize, Option<usize>),
}

type Command = (&'static str, Glyph, &'static str, fn(Board));

struct Entry {
    glyph: Glyph,
    title: String,
    detail: String,
    keywords: String,
    target: Target,
}

// Keep the order and status labels stable while progress events arrive.
fn choices(board: Board) -> Vec<Entry> {
    let mut commands: Vec<Command> = vec![
        ("添加空白节点", Glyph::Plus, "双击画布", Board::add_blank),
        ("聚焦编排输入框", Glyph::Bot, "", |b| b.input.focus()),
        ("框选节点", Glyph::BoxSelect, "Shift 拖动", |b| {
            b.tool.set(Tool::Box)
        }),
        (
            if board.map.get_untracked() {
                "隐藏小地图"
            } else {
                "显示小地图"
            },
            Glyph::Map,
            "",
            Board::toggle_map,
        ),
        ("适应画布", Glyph::Scan, "", Board::fit),
        ("自动布局", Glyph::Network, "", Board::arrange),
        ("保存工作流快照", Glyph::Camera, "⌘S", Board::save_snapshot),
        ("工作流设置", Glyph::Settings2, "", |b| {
            b.show_dialog(Dialog::Flow(b.active.get_untracked(), FlowAction::Settings))
        }),
        ("添加组别", Glyph::Plus, "", |b| {
            b.show_dialog(Dialog::Category(None))
        }),
        ("切换或新建项目组", Glyph::Box, "", |b| {
            b.show_dialog(Dialog::Projects {
                sidebar: false,
                archived: false,
            })
        }),
        ("项目组配置与开发平台", Glyph::Layers, "", |b| {
            b.show_dialog(Dialog::Project(b.project.get_untracked()))
        }),
        ("工作区空间", Glyph::Database, "", |b| {
            b.show_dialog(Dialog::Storage)
        }),
        ("项目知识库", Glyph::BookOpen, "", |b| {
            b.show_dialog(Dialog::Memory)
        }),
        ("新建工作流", Glyph::Workflow, "⌘N", Board::new_flow),
        ("查看已归档工作流", Glyph::Archive, "", |b| {
            b.show_dialog(Dialog::Archives)
        }),
        ("运行记录", Glyph::History, "", |b| {
            b.show_dialog(Dialog::History)
        }),
    ];
    if board.graph().current().is_some() {
        commands.push((
            "节点配置",
            Glyph::Settings2,
            "Git 工作树策略",
            |b| {
                if let Some(task) = b.graph().current() {
                    b.show_dialog(Dialog::NodeSettings(task.id))
                }
            },
        ));
        commands.push(("重命名节点", Glyph::Settings2, "F2", |b| {
            if let Some(t) = b.graph().current() {
                b.edit(Edit::Title(t.id));
            }
        }));
    }
    let mut entries: Vec<_> = commands
        .into_iter()
        .map(|(title, glyph, detail, run)| Entry {
            glyph,
            title: title.into(),
            detail: detail.into(),
            keywords: format!("命令 {title} {detail}"),
            target: Target::Command(run),
        })
        .collect();
    board.graph().tasks.with_untracked(|tasks| {
        for task in tasks {
            let details = task.details.get_untracked();
            let title = details.label();
            let state = task.phase.get_untracked().label();
            let area = task
                .status()
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join(" ");
            let code = format!("T-{:03}", task.id + 1);
            let node = format!("{code} {title} {} {area} {}", task.area, task.agent());
            entries.push(Entry {
                glyph: badge(*task).0,
                title: title.to_owned(),
                detail: format!("{code}  ·  {area}  ·  {state}"),
                keywords: format!("节点 {node} {state} {}", task.description).to_lowercase(),
                target: Target::Node(task.id, None),
            });
            if details.plans.is_empty() && !details.title.is_empty() {
                entries.push(Entry {
                    glyph: Glyph::GitBranchPlus,
                    title: format!("{title} · {}", task.solution),
                    detail: "方案 A  ·  现行".into(),
                    keywords: format!("方案 A 现行 {node} {}", task.solution).to_lowercase(),
                    target: Target::Node(task.id, None),
                });
            }
            for i in details.order() {
                let plan = &details.plans[i];
                let version = if plan.name.is_empty() {
                    "待配置"
                } else {
                    plan.version.label()
                };
                let name = if plan.name.is_empty() {
                    "未命名方案"
                } else {
                    &plan.name
                };
                let detail = format!("方案 {}  ·  {version}", letter(i));
                entries.push(Entry {
                    glyph: Glyph::GitBranchPlus,
                    title: format!("{title} · {name}"),
                    keywords: format!("{detail} {node} {name} {}", plan.description).to_lowercase(),
                    detail,
                    target: Target::Node(task.id, Some(i)),
                });
            }
        }
    });
    entries
}

fn execute(board: Board, target: Target) {
    board.dialog.set(None);
    match target {
        Target::Command(run) => run(board),
        Target::Node(id, plan) => locate(board, id, plan),
    }
}

pub(super) fn locate(board: Board, id: usize, plan: Option<usize>) {
    let graph = board.graph();
    let Some(task) = graph.find(id) else { return };
    board.editor.set(None);
    board.info.set(true);
    board.tab.set(0);
    if !task.matches(board.filter.get_untracked()) {
        board.filter.set("全部平台");
    }
    graph.selected.set(Selection::single(id));
    let size = board.bounds.get_untracked();
    if let Some(i) = plan {
        let details = task.details.get_untracked();
        let Some(selected) = details.plans.get(i) else {
            return;
        };
        if selected.name.is_empty() {
            board.edit(Edit::Plan(id, i));
        } else {
            board.hint.set(format!(
                "方案 {} · {} · {}",
                letter(i),
                selected.version.label(),
                selected.name
            ));
        }
        if !details.expanded {
            board.toggle_plans(task);
        }
        let details = task.details.get_untracked();
        let mut row = task.snapshot_frame();
        row.origin.y += PLAN_TOP
            + details
                .order()
                .into_iter()
                .take_while(|&j| j != i)
                .map(|j| details.row_height(j))
                .sum::<f32>();
        row.size.y = details.row_height(i);
        graph.reveal_frame(row, size, true);
    } else {
        graph.reveal(task, size, true);
    }
}

pub(super) fn palette(board: Board) -> impl IntoElement {
    let entries = stored(choices(board));
    let query = signal(String::new());
    let cursor = signal(0_usize);
    let matches = computed(move || {
        let query = query.get().to_lowercase();
        let terms = query.split_whitespace().collect::<Vec<_>>();
        entries.with(|entries| {
            entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| terms.iter().all(|word| entry.keywords.contains(word)))
                .map(|(index, _)| index)
                .collect::<Vec<_>>()
        })
    });
    let count = move || matches.with(Vec::len);
    let focused = signal(false);
    // The native text field owns arrow events. Bind only while it has focus.
    effect(move || {
        if !focused.get() {
            return;
        }
        for key in ["up", "down"] {
            on_key_with(
                key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    repeat: true,
                    for_focus: true,
                    ..Default::default()
                },
                move |_| {
                    let n = count();
                    if n > 0 {
                        let step = if key == "down" { 1 } else { n - 1 };
                        cursor.update(|i| *i = (*i + step) % n);
                    }
                },
            );
        }
    });
    let open = move |index: usize| {
        let target = entries.with(|items| items[index].target);
        execute(board, target);
    };
    view()
        .gap(px(12.))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(LIFT)
                .child(icon(Glyph::Search, 16., || SECONDARY))
                .child(
                    nsh_base::input()
                        .test_id("search-input")
                        .auto_focus(true)
                        .flex_1()
                        .h(px(36.))
                        .text_color(INK)
                        .text_size(px(14.))
                        .placeholder("搜索节点、方案或命令")
                        .value(move || query.get())
                        .on_change(move |value: &str| {
                            cursor.set(0);
                            query.set(value.to_owned());
                        })
                        .on_focus(move || focused.set(true))
                        .on_blur(move || focused.set(false))
                        .on_submit(move |_: &str| {
                            if let Some(i) = matches
                                .with_untracked(|ids| ids.get(cursor.get_untracked()).copied())
                            {
                                open(i);
                            }
                        }),
                ),
        )
        .child(
            view()
                .gap(px(3.))
                .child(when(
                    move || count() == 0,
                    || caption("没有匹配的节点、方案或命令"),
                ))
                .child(each(
                    move || {
                        let first = cursor.get() / PAGE * PAGE;
                        matches.with(|ids| {
                            ids.iter()
                                .enumerate()
                                .skip(first)
                                .take(PAGE)
                                .map(|(pos, &id)| (pos, id))
                                .collect::<Vec<_>>()
                        })
                    },
                    |(_, id)| *id,
                    move |item, _| {
                        let (_, id) = item.get_untracked();
                        let (title, detail, glyph) = entries.with(|items| {
                            (
                                items[id].title.clone(),
                                items[id].detail.clone(),
                                items[id].glyph,
                            )
                        });
                        let active = move || item.get().0 == cursor.get();
                        view()
                            .test_id(&format!("match-{id}"))
                            .flex_row()
                            .items_center()
                            .gap(px(12.))
                            .h(px(37.))
                            .px(px(10.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .role(AccessibilityRole::Button)
                            .bg(move || if active() { TINT } else { SURFACE })
                            .hover(|s| s.bg(FIELD))
                            .on_press(move || open(id))
                            .child(icon(
                                glyph,
                                16.,
                                move || if active() { ACCENT } else { SECONDARY },
                            ))
                            .child(
                                text(title)
                                    .flex_1()
                                    .number_of_lines(1)
                                    .text_size(px(13.))
                                    .text_color(move || if active() { ACCENT } else { INK }),
                            )
                            .child(text(detail).text_color(SECONDARY).text_size(px(12.)))
                    },
                )),
        )
        .child(rule())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(caption("↑ ↓ 选择    ↵ 打开    Esc 关闭"))
                .child(view().flex_1())
                .child(
                    text(move || {
                        let n = count();
                        if n == 0 {
                            return String::new();
                        }
                        format!("{} / {n}", cursor.get() + 1)
                    })
                    .text_color(SECONDARY)
                    .text_size(px(12.)),
                )
                .child(when(
                    move || cursor.get() >= PAGE,
                    move || {
                        action(
                            "previous-page",
                            || "上一页".into(),
                            false,
                            move || cursor.update(|i| *i = (*i / PAGE).saturating_sub(1) * PAGE),
                        )
                    },
                ))
                .child(when(
                    move || (cursor.get() / PAGE + 1) * PAGE < count(),
                    move || {
                        action(
                            "next-page",
                            || "下一页".into(),
                            false,
                            move || cursor.update(|i| *i = (*i / PAGE + 1) * PAGE),
                        )
                    },
                )),
        )
}
