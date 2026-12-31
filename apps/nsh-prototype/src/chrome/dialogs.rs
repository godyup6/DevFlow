mod execution;
mod policies;
mod projects;
use super::*;
use crate::flows::{Flow, MODES, Parent, Role, SEEDS, Scope, TARGETS, UNGROUPED};
use nsh_core::element::modal;

use nsh_core::{AccessibilityState, Checked};
use std::collections::BTreeSet;

pub(super) fn dialogs(board: Board) -> impl IntoElement {
    each(
        move || board.dialog.get().into_iter().collect::<Vec<_>>(),
        |dialog| *dialog,
        move |dialog, _| {
            let dialog = dialog.get_untracked();
            let (title, width, body) = match dialog {
                Dialog::Projects { sidebar, archived } => (
                    "项目组",
                    390.,
                    projects::list(board, sidebar, archived).into_element(),
                ),
                Dialog::Project(id) => (
                    if id.is_some() {
                        "项目组配置"
                    } else {
                        "新建项目组"
                    },
                    490.,
                    projects::settings(board, id).into_element(),
                ),
                Dialog::ArchiveProject(id) => (
                    "归档项目组",
                    436.,
                    projects::archive(board, id).into_element(),
                ),
                Dialog::Memory => ("项目知识库", 490., projects::memory(board).into_element()),
                Dialog::Search => ("搜索与命令", 530., search::palette(board).into_element()),
                Dialog::Create(category) => (
                    "新建工作流",
                    490.,
                    settings(board, None, category).into_element(),
                ),
                Dialog::Category(id) => (
                    if id.is_some() {
                        "编辑组别"
                    } else {
                        "添加组别"
                    },
                    494.,
                    category_form(board, id).into_element(),
                ),
                Dialog::RemoveCategory(id) => {
                    ("删除组别", 458., delete_category(board, id).into_element())
                }
                Dialog::Child(parent) => (
                    "创建子工作流",
                    460.,
                    child_form(board, parent).into_element(),
                ),
                Dialog::History => ("运行记录", 540., history(board).into_element()),
                Dialog::Storage => ("工作区空间", 620., execution::storage(board).into_element()),
                Dialog::NodeSettings(id) => {
                    ("节点配置", 466., policies::node(board, id).into_element())
                }
                Dialog::Run(id) => (
                    "执行详情",
                    556.,
                    execution::details(board, id).into_element(),
                ),
                Dialog::Retry(id) => ("重试任务", 492., execution::retry(board, id).into_element()),
                Dialog::Approvals(workflow) => (
                    if workflow.is_some() {
                        "处理权限申请"
                    } else {
                        "项目组权限协助"
                    },
                    640.,
                    execution::approvals(board, workflow).into_element(),
                ),
                Dialog::Failures => (
                    "项目组失败任务",
                    530.,
                    execution::failures(board).into_element(),
                ),
                Dialog::Flow(id, FlowAction::Settings) => (
                    "工作流设置",
                    490.,
                    settings(board, Some(id), board.flow(id).unwrap().category).into_element(),
                ),
                Dialog::Archives => ("已归档工作流", 520., archives(board).into_element()),
                Dialog::Flow(id, action) => {
                    let title = match action {
                        FlowAction::Settings => unreachable!(),
                        FlowAction::Rename => "重命名工作流",
                        FlowAction::Archive => "归档工作流",
                        FlowAction::Delete => "删除工作流",
                        FlowAction::Restore => "重命名并恢复",
                    };
                    (title, 436., flow_form(board, id, action).into_element())
                }
            };
            let close = move || {
                if board.dialog.get_untracked() == Some(dialog) {
                    board.dialog.set(None);
                }
            };
            if let Dialog::Projects { sidebar, .. } = dialog {
                return modal()
                    .role(AccessibilityRole::Dialog)
                    .label(title)
                    .animation(ModalAnimation::None)
                    .on_cancel(close)
                    .child(
                        view()
                            .flex_1()
                            .items_start()
                            .pt(px(if sidebar { 112. } else { 52. }))
                            .pl(px(if sidebar { 12. } else { 168. }))
                            .child(view().absolute().inset_0().on_press(close))
                            .child(
                                view()
                                    .w(px(width))
                                    .bg(SURFACE)
                                    .rounded(px(13.))
                                    .shadow_lg()
                                    .border_1()
                                    .border_color(BORDER)
                                    .p(px(12.))
                                    .child(body),
                            ),
                    );
            }
            let mut backdrop = view().flex_1().bg(rgba(0x10142552)).items_center();
            backdrop = if dialog == Dialog::Search {
                backdrop.pt(|| px(window().height.0 * 0.12))
            } else {
                backdrop.justify_center()
            };
            modal()
                .role(AccessibilityRole::Dialog)
                .label(title)
                .animation(ModalAnimation::None)
                .on_cancel(close)
                .child(
                    backdrop
                        .child(view().absolute().inset_0().on_press(close))
                        .child(
                            view()
                                .w(px(width))
                                .bg(SURFACE)
                                .rounded(px(14.))
                                .shadow_lg()
                                .border_1()
                                .border_color(BORDER)
                                .p(px(20.))
                                .gap(px(16.))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            text(title)
                                                .text_size(px(17.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(INK),
                                        )
                                        .child(icon_button(
                                            "close-dialog",
                                            "关闭",
                                            Glyph::X,
                                            || false,
                                            close,
                                        )),
                                )
                                .child(body),
                        ),
                )
        },
    )
}

fn field(label: &'static str, child: impl IntoElement) -> impl IntoElement {
    view().gap(px(6.)).child(caption(label)).child(child)
}

fn check(
    id: &str,
    label: impl Into<String>,
    value: impl Fn() -> Checked + Copy + 'static,
    press: impl Fn() + 'static,
) -> nsh_core::element::View {
    let label = label.into();
    view()
        .test_id(id)
        .role(AccessibilityRole::Checkbox)
        .label(label.clone())
        .accessibility_state(move || AccessibilityState {
            checked: Some(value()),
            ..Default::default()
        })
        .disabled_style(|s| s.opacity(0.45))
        .cursor_pointer()
        .on_press(press)
        .flex_row()
        .items_center()
        .gap(px(7.))
        .py(px(3.))
        .child(
            view()
                .size(px(15.))
                .rounded(px(4.))
                .border_1()
                .border_color(move || {
                    if value() == Checked::False {
                        EDGE
                    } else {
                        ACCENT
                    }
                })
                .bg(move || {
                    if value() == Checked::False {
                        SURFACE
                    } else {
                        ACCENT
                    }
                })
                .items_center()
                .justify_center()
                .child(
                    text(move || match value() {
                        Checked::True => "✓",
                        Checked::Mixed => "−",
                        Checked::False => "",
                    })
                    .text_size(px(12.))
                    .text_color(SURFACE),
                ),
        )
        .child(
            text(label)
                .text_size(px(13.))
                .text_color(INK)
                .flex_shrink_1()
                .number_of_lines(2),
        )
}

fn toggle(id: &str, label: &str, value: Signal<bool>) -> nsh_core::element::View {
    check(
        id,
        label,
        move || {
            if value.get() {
                Checked::True
            } else {
                Checked::False
            }
        },
        move || value.update(|checked| *checked = !*checked),
    )
}

fn input_line(id: &str, value: Signal<String>, placeholder: &'static str) -> impl IntoElement {
    view()
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(BORDER)
        .child(
            nsh_base::input()
                .test_id(id)
                .text_size(px(13.))
                .text_color(INK)
                .value(move || value.get())
                .placeholder(placeholder)
                .placeholder_color(|| color(QUIET))
                .select_text_on_focus(true)
                .h(px(34.))
                .on_change(move |s: &str| value.set(s.into())),
        )
}

fn form_scroll(body: impl IntoElement) -> impl IntoElement {
    scroll()
        .max_h(|| px((window().height.0 * 0.88 - 148.).max(350.)))
        .child(view().pr(px(8.)).child(body))
}

fn hint(content: impl Fn() -> String + 'static) -> impl IntoElement {
    text(content)
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(SECONDARY)
}

fn picker<T: Copy + PartialEq + 'static>(
    id: &str,
    value: Signal<T>,
    choices: Vec<(T, String)>,
) -> impl IntoElement {
    let labels = choices.clone();
    view()
        .test_id(id)
        .h(px(34.))
        .px(px(10.))
        .gap(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(BORDER)
        .flex_row()
        .items_center()
        .cursor_pointer()
        .hover(|s| s.bg(FIELD))
        .role(AccessibilityRole::Button)
        .on_press(move || {
            let items = choices
                .iter()
                .map(|(key, label)| {
                    let key = *key;
                    MenuItem::new(label.clone())
                        .checked(value.get_untracked() == key)
                        .on_select(move || value.set(key))
                })
                .collect();
            drop(popup_menu(items));
        })
        .child(
            text(move || {
                labels
                    .iter()
                    .find(|(key, _)| *key == value.get())
                    .map_or_else(String::new, |(_, name)| name.clone())
            })
            .flex_1()
            .number_of_lines(1)
            .text_size(px(13.))
            .text_color(INK),
        )
        .child(icon(Glyph::ChevronDown, 14., || SECONDARY))
}

fn categories(board: Board, exclude: Option<usize>) -> Vec<(usize, String)> {
    board
        .categories
        .get_untracked()
        .into_iter()
        .chain([board.category(UNGROUPED)])
        .filter(|c| Some(c.id) != exclude)
        .map(|c| (c.id, c.name))
        .collect()
}

fn name_input(
    id: &str,
    name: Signal<String>,
    placeholder: &'static str,
    confirm: impl Fn() + 'static,
) -> impl IntoElement {
    let focused = signal(false);
    view()
        .rounded(px(8.))
        .border_1()
        .border_color(move || if focused.get() { LIFT } else { BORDER })
        .px(px(10.))
        .child(
            nsh_base::input()
                .test_id(id)
                .value(move || name.get())
                .placeholder(placeholder)
                .placeholder_color(|| color(QUIET))
                .auto_focus(true)
                .select_text_on_focus(true)
                .text_color(INK)
                .text_size(px(14.))
                .h(px(36.))
                .on_focus(move || focused.set(true))
                .on_blur(move || focused.set(false))
                .on_change(move |text: &str| name.set(text.into()))
                .on_submit(move |_: &str| confirm()),
        )
}

fn rule_input(
    id: &str,
    rule: Signal<String>,
    placeholder: impl Fn() -> String + 'static,
    height: f32,
) -> impl IntoElement {
    let focused = signal(false);
    view()
        .rounded(px(8.))
        .border_1()
        .border_color(move || if focused.get() { LIFT } else { BORDER })
        .px(px(8.))
        .py(px(5.))
        .child(
            nsh_base::input()
                .test_id(id)
                .multiline(true)
                .value(move || rule.get())
                .placeholder(placeholder)
                .placeholder_color(|| color(QUIET))
                .text_color(INK)
                .text_size(px(13.))
                .h(px(height))
                .on_focus(move || focused.set(true))
                .on_blur(move || focused.set(false))
                .on_change(move |text: &str| rule.set(text.into())),
        )
}

fn footer(
    board: Board,
    label: &'static str,
    error: Signal<&'static str>,
    confirm: impl Fn() + 'static,
) -> impl IntoElement {
    let mut primary = action("confirm-flow", move || label.into(), true, confirm);
    if matches!(label, "永久删除" | "删除组别") {
        primary = primary.bg(rgb(0xc73542)).hover(|s| s.bg(rgb(0xb32d3a)));
    }
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .pt(px(4.))
        .child(
            text(move || error.get())
                .flex_1()
                .text_color(DANGER)
                .text_size(px(12.))
                .line_height(px(17.)),
        )
        .child(action(
            "cancel-flow",
            || "取消".into(),
            false,
            move || board.dialog.set(None),
        ))
        .child(primary)
}

fn category_form(board: Board, id: Option<usize>) -> impl IntoElement {
    let current = id.map(|id| board.category(id));
    let name = signal(
        current
            .as_ref()
            .map_or_else(String::new, |c| c.name.clone()),
    );
    let rule = signal(current.map_or_else(String::new, |c| c.rule));
    let error = signal("");
    let confirm = move || {
        if let Err(msg) = board.save_category(id, &name.get_untracked(), &rule.get_untracked()) {
            error.set(msg);
        }
    };
    let mut form = view()
        .gap(px(13.))
        .child(field(
            "组别名称",
            name_input("category-name", name, "例如，缺陷修复", confirm),
        ))
        .child(field(
            "任务划分规则",
            rule_input(
                "category-rule",
                rule,
                || "例如，按复现、根因定位、修复和回归验证划分任务。".into(),
                108.,
            ),
        ))
        .child(hint(|| "工作流可以单独设置任务划分规则。".into()));
    if let Some(id) = id {
        form = form.child(
            view().flex_row().child(
                view()
                    .test_id("remove-category")
                    .cursor_pointer()
                    .py(px(6.))
                    .on_press(move || board.show_dialog(Dialog::RemoveCategory(id)))
                    .child(text("删除组别").text_size(px(13.)).text_color(DANGER)),
            ),
        );
    }
    form.child(footer(
        board,
        if id.is_some() {
            "保存设置"
        } else {
            "添加组别"
        },
        error,
        confirm,
    ))
}

fn delete_category(board: Board, id: usize) -> impl IntoElement {
    let count = board
        .flows
        .with_untracked(|items| items.iter().filter(|f| f.category == id).count());
    let destination = signal(UNGROUPED);
    let mut form = view().gap(px(12.)).child(
        text(format!("确定删除组别「{}」？", board.category(id).name))
            .text_size(px(14.))
            .text_color(INK),
    );
    if count > 0 {
        form = form
            .child(hint(move || {
                format!(
                    "共 {count} 条工作流，包含子工作流和已归档工作流。独立设置的划分规则会保留。"
                )
            }))
            .child(field(
                "工作流移至",
                picker("move-category", destination, categories(board, Some(id))),
            ));
    }
    form.child(footer(board, "删除组别", signal(""), move || {
        board.remove_category(id, destination.get_untracked())
    }))
}

fn settings(board: Board, id: Option<usize>, initial: usize) -> impl IntoElement {
    let flow = id
        .and_then(|i| board.flow(i))
        .unwrap_or_else(|| Flow::new(0, String::new(), initial));
    let name = signal(flow.name.clone());
    let category = signal(initial);
    let rule = signal(flow.rule.clone());
    let mode = signal(flow.mode);
    let swarm = signal(flow.swarm);
    let worktree = signal(flow.worktree);
    let policy = board.policy(&flow);
    let inherited = flow.parent.is_some() && flow.assistance.is_none();
    let assistance = policies::AssistanceForm::new(&policy);
    let appearance = signal(board.appearance.get_untracked());
    let depth = signal(flow.depth_limit);
    let seed = signal(0_usize);
    let default_scope = board
        .projects
        .with_untracked(|items| items[board.project.get_untracked().unwrap()].defaults);
    let scope = id.map_or(default_scope, |i| {
        board.graphs.with(|graphs| graphs[i].scope.get_untracked())
    });
    let limit = flow.parent.map(|parent| board.child_scope(parent));
    let roles = scope.0.map(signal);
    let error = signal("");
    let original = stored(flow);
    let confirm = move || {
        let mut flow = original.with(|value| value.clone());
        flow.name = name.get_untracked();
        flow.category = category.get_untracked();
        flow.mode = mode.get_untracked();
        flow.swarm = swarm.get_untracked();
        flow.worktree = worktree.get_untracked();
        let saved = board.policy(&flow);
        match assistance.read(saved.clone()) {
            Ok(policy) if policy != saved => flow.assistance = Some(policy),
            Ok(_) => {}
            Err(reason) => {
                error.set(reason);
                return;
            }
        }
        flow.rule = rule.get_untracked();
        flow.depth_limit = depth.get_untracked();
        let scope = Scope(roles.map(|role| role.get_untracked()));
        let theme = appearance.get_untracked();
        if let Err(message) =
            board.save_flow(flow, scope, id.is_none().then(|| seed.get_untracked()))
        {
            error.set(message);
        } else if board.appearance.get_untracked() != theme {
            board.appearance.set(theme);
            set_color_scheme(theme);
        }
    };
    let mut inputs = view()
        .gap(px(13.))
        .child(field(
            "工作流名称",
            name_input("flow-name", name, "例如，通知中心改版", confirm),
        ))
        .child(
            view()
                .flex_row()
                .gap(px(12.))
                .child(view().flex_1().child(field(
                    "工作流组别",
                    picker("flow-category", category, categories(board, None)),
                )))
                .child(
                    view().flex_1().child(field(
                        "执行模式",
                        picker(
                            "flow-mode",
                            mode,
                            MODES
                                .into_iter()
                                .enumerate()
                                .map(|(i, s)| (i, s.into()))
                                .collect(),
                        ),
                    )),
                ),
        )
        .child(field(
            "任务划分规则",
            rule_input(
                "flow-rule",
                rule,
                move || {
                    let inherited = board.category(category.get()).rule;
                    if inherited.is_empty() {
                        "输入 Agent 划分任务时应遵循的规则".into()
                    } else {
                        inherited
                    }
                },
                64.,
            ),
        ))
        .child(hint(|| {
            "留空沿用组别规则，填写后仅对当前工作流生效。".into()
        }))
        .child(view().flex_row().gap(px(12.))
        .child(view().flex_1().child(field(
            "增强模式", picker(
                "enhancement",
                swarm,
                vec![(false, "普通".into()), (true, "Swarm 并行执行".into())],
            ),
        )))
        .child(view().flex_1().child(field("Git 工作树策略", picker(
            "flow-worktree", worktree, policies::modes()
        )))))
        .child(hint(|| "开发、验收和返工复用同一工作树。共享时，同一工作流、平台和仓库的任务依次执行。新设置对后续入队的任务生效。".into()));
    if id.is_none() {
        let available = computed(move || board.can_template(category.get(), &rule.get()));
        effect(move || {
            if !available.get() && seed.get_untracked() == 2 {
                seed.set(0);
            }
        });
        inputs = inputs.child(field(
            "初始画布",
            each(
                move || vec![available.get()],
                |v| *v,
                move |value, _| {
                    let count = if value.get_untracked() { 3 } else { 2 };
                    picker(
                        "flow-seed",
                        seed,
                        SEEDS
                            .into_iter()
                            .enumerate()
                            .take(count)
                            .map(|(i, s)| (i, s.into()))
                            .collect(),
                    )
                },
            ),
        ));
    } else if limit.is_none() {
        inputs = inputs.child(field(
            "子工作流最大深度",
            picker(
                "depth",
                depth,
                (1..=10).map(|i| (i, i.to_string())).collect(),
            ),
        ));
    }
    inputs = inputs.child(caption("平台参与方式"));
    for (index, target) in TARGETS.into_iter().enumerate() {
        if scope.0[index] == Role::Absent {
            continue;
        }
        let allowed = limit.map_or(Role::Develop, |s| s.0[index]);
        let choices = [Role::Develop, Role::Reference, Role::Skip]
            .into_iter()
            .filter(|r| *r >= allowed)
            .map(|r| (r, r.label().into()))
            .collect();
        inputs = inputs.child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(text(target).text_color(INK).text_size(px(13.)))
                .child(view().w(px(162.)).child(picker(
                    &format!("role-{target}"),
                    roles[index],
                    choices,
                ))),
        );
    }
    if id.is_some() {
        use nsh_core::platform::Appearance;
        inputs = inputs.child(
            view()
                .flex_row()
                .gap(px(12.))
                .child(view().flex_1().child(field(
                    "应用外观",
                    picker(
                        "flow-appearance",
                        appearance,
                        vec![
                            (Appearance::System, "自动".into()),
                            (Appearance::Light, "浅色".into()),
                            (Appearance::Dark, "深色".into()),
                        ],
                    ),
                )))
                .child(
                    view().flex_1().child(field(
                        "所属项目组",
                        text(move || board.project_name())
                            .number_of_lines(1)
                            .text_size(px(13.))
                            .text_color(INK),
                    )),
                ),
        );
    }
    inputs = inputs
        .child(assistance.fields(inherited))
        .child(hint(|| "工作树和权限操作仅在本地样例中模拟。".into()));
    view()
        .gap(px(14.))
        .child(
            scroll()
                .max_h(|| px((window().height.0 * 0.88 - 140.).max(360.)))
                .child(inputs.pr(px(8.))),
        )
        .child(footer(
            board,
            if id.is_none() {
                "创建工作流"
            } else {
                "保存设置"
            },
            error,
            confirm,
        ))
}

fn child_form(board: Board, parent: Parent) -> impl IntoElement {
    let task = board.graph().find(parent.task).unwrap();
    let title = task.details.with_untracked(|d| d.title.clone());
    let target = task.development();
    let label = letter(parent.plan);
    let name = signal(
        format!("{title} · 方案 {label}")
            .chars()
            .take(72)
            .collect::<String>(),
    );
    let error = signal("");
    let confirm = move || {
        if let Err(message) = board.create_child(parent, &name.get_untracked()) {
            error.set(message);
        }
    };
    view()
        .gap(px(13.))
        .child(field(
            "工作流名称",
            name_input("flow-name", name, "子工作流名称", confirm),
        ))
        .child(hint(move || {
            format!("关联「{title}」的方案 {label}，继承 {target} 的开发范围。")
        }))
        .child(footer(board, "创建并进入", error, confirm))
}

fn flow_form(board: Board, id: usize, operation: FlowAction) -> impl IntoElement {
    let flow = board.flow(id).unwrap();
    let name = signal(if operation == FlowAction::Restore {
        board.restore_name(&flow.name)
    } else {
        flow.name.clone()
    });
    let count = board
        .graphs
        .with(|graphs| graphs[id].tasks.with_untracked(Vec::len));
    let scope = board.graphs.with(|graphs| graphs[id].scope.get_untracked());
    let error = signal("");
    let confirm = move || match operation {
        FlowAction::Archive | FlowAction::Delete => board.close_flow(id, operation),
        _ => {
            if let Some(mut flow) = board.flow(id) {
                flow.name = name.get_untracked();
                if let Err(message) = board.save_flow(flow, scope, None) {
                    error.set(message);
                }
            }
        }
    };
    let (button, message) = match operation {
        FlowAction::Archive => (
            "归档",
            format!(
                "将「{}」移到已归档？子工作流、{count} 个节点、方案和快照会一同保留。",
                flow.name
            ),
        ),
        FlowAction::Delete => (
            "永久删除",
            format!(
                "永久删除「{}」及其子工作流、{count} 个节点、方案和快照？此操作无法撤销。",
                flow.name
            ),
        ),
        FlowAction::Restore => (
            "恢复工作流",
            format!("「{}」已被其他工作流使用，请确认恢复后的名称。", flow.name),
        ),
        _ => ("保存", String::new()),
    };
    let mut form = view().gap(px(12.));
    if !message.is_empty() {
        form = form.child(
            text(message)
                .text_size(px(14.))
                .text_color(INK)
                .line_height(px(22.)),
        );
    }
    if !matches!(operation, FlowAction::Archive | FlowAction::Delete) {
        form = form.child(field(
            "工作流名称",
            name_input("flow-name", name, "工作流名称", confirm),
        ));
    }
    form.child(footer(board, button, error, confirm))
}

fn history(board: Board) -> impl IntoElement {
    let mut tasks = board.graph().tasks.get_untracked();
    tasks.retain(|task| task.progress.get_untracked().sequence > 0);
    tasks.sort_by_key(|task| std::cmp::Reverse(task.progress.get_untracked().sequence));
    let mut rows = view().gap(px(8.)).child(hint(|| {
        "每个任务最近一次模拟更新，按打开时的事件顺序排列。".into()
    }));
    let records = board.runs.with_untracked(|runs| {
        runs.iter()
            .rev()
            .filter(|run| run.workflow == board.active.get_untracked())
            .cloned()
            .collect::<Vec<_>>()
    });
    if tasks.is_empty() && records.is_empty() {
        rows = rows.child(caption("暂时没有执行记录"));
    }
    for run in records {
        let id = run.id;
        rows = rows.child(action(
            &format!("record-{id}"),
            move || {
                let run = board.run(id);
                format!(
                    "{} · {} · {}    ›",
                    run.title,
                    run.state.label(),
                    run.space.label()
                )
            },
            false,
            move || board.show_dialog(Dialog::Run(id)),
        ));
    }
    for task in tasks {
        let event = task.progress.get_untracked();
        let title = task.details.get_untracked().title;
        let id = task.id;
        rows = rows.child(
            view()
                .test_id(&format!("history-{id}"))
                .p(px(10.))
                .gap(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .bg(PAPER)
                .hover(|s| s.bg(TINT))
                .on_press(move || {
                    board.dialog.set(None);
                    search::locate(board, id, None);
                    board.tab.set(2);
                })
                .child(
                    text(title)
                        .text_size(px(14.))
                        .number_of_lines(1)
                        .text_color(INK),
                )
                .child(
                    text(format!(
                        "#{}   ·   {}   ·   {}   {}%",
                        event.sequence,
                        task.agent(),
                        event.phase().label(),
                        event.value
                    ))
                    .text_size(px(12.))
                    .text_color(SECONDARY),
                ),
        );
    }
    scroll().max_h(px(408.)).child(rows)
}

fn archives(board: Board) -> impl IntoElement {
    let rows = board.flows.with_untracked(|flows| {
        flows
            .iter()
            .filter(|f| f.archived && f.parent.is_none())
            .cloned()
            .collect::<Vec<_>>()
    });
    let mut content = view().gap(px(10.));
    if rows.is_empty() {
        content = content.child(caption("暂无已归档的工作流"));
    }
    for flow in rows {
        let id = flow.id;
        let count = board
            .graphs
            .with(|graphs| graphs[id].tasks.with_untracked(Vec::len));
        let conflict = if board.name_taken(&flow.name, None) {
            "  ·  名称已占用"
        } else {
            ""
        };
        let subtitle = format!(
            "{}  ·  {count} 个节点{conflict}",
            board.category(flow.category).name
        );
        content = content.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .border_1()
                .border_color(BORDER)
                .rounded(px(9.))
                .p(px(12.))
                .child(
                    view()
                        .flex_1()
                        .gap(px(5.))
                        .child(
                            text(flow.name)
                                .number_of_lines(1)
                                .text_size(px(14.))
                                .text_color(INK)
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(text(subtitle).text_size(px(12.)).text_color(SECONDARY)),
                )
                .child(action(
                    &format!("restore-{id}"),
                    || "恢复".into(),
                    false,
                    move || board.restore_flow(id),
                )),
        );
    }
    scroll().max_h(px(360.)).child(content)
}
