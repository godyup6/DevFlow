use super::*;
use nsh_core::platform::Appearance;

fn entry(board: Board, index: usize, archived: bool) -> impl IntoElement {
    let selected = board.project.get_untracked() == Some(index);
    let (name, path) = board.projects.with_untracked(|items| {
        let p = &items[index];
        (
            p.name.clone(),
            if p.directory.is_empty() {
                "本地模拟".into()
            } else {
                p.directory.clone()
            },
        )
    });
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .p(px(5.))
        .rounded(px(9.))
        .bg(if selected { TINT } else { SURFACE })
        .hover(|s| s.bg(FIELD))
        .child(
            view()
                .test_id(&format!("project-{index}"))
                .flex_1()
                .flex_row()
                .gap(px(9.))
                .items_center()
                .py(px(5.))
                .px(px(4.))
                .cursor_pointer()
                .on_press(move || board.choose_project(Some(index)))
                .child(icon(Glyph::Box, 19., move || {
                    if selected { ACCENT } else { SECONDARY }
                }))
                .child(
                    view()
                        .flex_1()
                        .gap(px(3.))
                        .child(
                            text(name)
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(INK)
                                .number_of_lines(1),
                        )
                        .child(
                            text(path)
                                .text_size(px(12.))
                                .text_color(SECONDARY)
                                .number_of_lines(1),
                        ),
                ),
        );
    if archived {
        row = row.child(action(
            &format!("restore-project-{index}"),
            || "恢复".into(),
            false,
            move || board.choose_project(Some(index)),
        ));
    } else {
        row = row
            .child(icon_button(
                &format!("edit-project-{index}"),
                "项目组配置",
                Glyph::Settings2,
                || false,
                move || board.show_dialog(Dialog::Project(Some(index))),
            ))
            .child(icon_button(
                &format!("archive-project-{index}"),
                "归档项目组",
                Glyph::Archive,
                || false,
                move || board.show_dialog(Dialog::ArchiveProject(index)),
            ));
    }
    row
}

pub(super) fn list(board: Board, sidebar: bool, archived: bool) -> impl IntoElement {
    let query = signal(String::new());
    let matches = computed(move || {
        let key = query.get().trim().to_lowercase();
        board.projects.with(|items| {
            items
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    p.archived == archived
                        && (p.name.to_lowercase().contains(&key)
                            || p.directory.to_lowercase().contains(&key))
                })
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        })
    });
    view()
        .gap(px(10.))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .gap(px(7.))
                        .items_center()
                        .px(px(9.))
                        .h(px(34.))
                        .bg(PAPER)
                        .rounded(px(8.))
                        .child(icon(Glyph::Search, 15., || SECONDARY))
                        .child(
                            nsh_base::input()
                                .test_id("project-search")
                                .flex_1()
                                .h(px(30.))
                                .text_size(px(13.))
                                .text_color(INK)
                                .auto_focus(true)
                                .placeholder(if archived {
                                    "搜索已归档项目组"
                                } else {
                                    "搜索项目组或工作目录"
                                })
                                .value(move || query.get())
                                .on_change(move |s: &str| query.set(s.into()))
                                .on_submit(move |_: &str| {
                                    if !archived
                                        && let Some(id) =
                                            matches.with_untracked(|ids| ids.first().copied())
                                    {
                                        board.choose_project(Some(id));
                                    }
                                }),
                        ),
                )
                .child(action(
                    "new-project",
                    || "＋ 新建".into(),
                    false,
                    move || board.show_dialog(Dialog::Project(None)),
                )),
        )
        .child(
            scroll().max_h(|| px(window().height.0 * 0.46)).child(
                view()
                    .gap(px(3.))
                    .child(when(
                        move || matches.with(Vec::is_empty),
                        || caption("暂无匹配的项目组"),
                    ))
                    .child(each(
                        move || matches.get(),
                        |i| *i,
                        move |i, _| entry(board, i.get_untracked(), archived),
                    )),
            ),
        )
        .child(rule())
        .child(navigation::footer_link(
            "worktree-storage",
            "工作区空间",
            Glyph::Database,
            move || board.show_dialog(Dialog::Storage),
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .test_id("project-archives")
                        .cursor_pointer()
                        .p(px(5.))
                        .on_press(move || {
                            board.show_dialog(Dialog::Projects {
                                sidebar,
                                archived: !archived,
                            })
                        })
                        .child(caption(if archived {
                            "返回项目组"
                        } else {
                            "已归档项目组"
                        })),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.))
                        .child(caption("应用外观"))
                        .child(
                            view().flex_row().bg(FIELD).rounded(px(7.)).p(px(3.)).child(
                                [
                                    ("自动", Appearance::System),
                                    ("浅色", Appearance::Light),
                                    ("深色", Appearance::Dark),
                                ]
                                .map(move |(label, value)| {
                                    let selected = move || board.appearance.get() == value;
                                    view()
                                        .test_id(&format!("appearance-{label}"))
                                        .cursor_pointer()
                                        .rounded(px(5.))
                                        .px(px(7.))
                                        .py(px(5.))
                                        .bg(move || if selected() { SURFACE } else { FIELD })
                                        .on_press(move || {
                                            board.appearance.set(value);
                                            set_color_scheme(value);
                                        })
                                        .child(text(label).text_size(px(12.)).text_color(
                                            move || if selected() { ACCENT } else { SECONDARY },
                                        ))
                                }),
                            ),
                        ),
                ),
        )
}

pub(super) fn settings(board: Board, id: Option<usize>) -> impl IntoElement {
    let (name, directory, defaults) = board.projects.with_untracked(|items| {
        id.map(|i| {
            (
                items[i].name.clone(),
                items[i].directory.clone(),
                items[i].defaults,
            )
        })
        .unwrap_or_else(|| (String::new(), String::new(), Scope::MOBILE))
    });
    let name = signal(name);
    let directory = signal(directory);
    let defaults = signal(defaults);
    let storage = board
        .projects
        .with_untracked(|items| id.map(|i| items[i].storage.clone()).unwrap_or_default());
    let root = signal(storage.root);
    let retention = signal(storage.retention_days.to_string());
    let auto_clean = signal(storage.auto_clean);
    let minimum = signal(
        storage
            .min_free_mib
            .map(|v| v.to_string())
            .unwrap_or_default(),
    );
    let error = signal("");
    let submit = move || {
        let Ok(days @ 0..=365) = retention.get_untracked().trim().parse::<u16>() else {
            error.set("失败工作区保留天数应为 0 到 365 的整数");
            return;
        };
        let min_free_mib = match minimum.get_untracked().trim() {
            "" => None,
            n => match n.parse::<u32>() {
                Ok(value @ 1..) => Some(value),
                _ => {
                    error.set("最低可用空间请填写正整数");
                    return;
                }
            },
        };
        if let Err(message) = board.save_project(
            id,
            &name.get_untracked(),
            &directory.get_untracked(),
            defaults.get_untracked(),
            crate::projects::StorageSettings {
                root: root.get_untracked().trim().to_owned(),
                retention_days: days,
                auto_clean: auto_clean.get_untracked(),
                min_free_mib,
            },
        ) {
            error.set(message);
        }
    };
    let settings = view()
        .gap(px(13.))
        .child(field(
            "项目组名称",
            name_input("project-name", name, "请输入项目组名称", submit),
        ))
        .child(field(
            "工作目录",
            view()
                .px(px(10.))
                .border_1()
                .border_color(BORDER)
                .rounded(px(8.))
                .child(
                    nsh_base::input()
                        .test_id("project-directory")
                        .text_color(INK)
                        .text_size(px(14.))
                        .h(px(36.))
                        .value(move || directory.get())
                        .on_change(move |s: &str| directory.set(s.into()))
                        .placeholder("可选，仅用于本地样例查找")
                        .on_submit(move |_: &str| submit()),
                ),
        ))
        .child(field(
            "新工作流默认平台",
            picker(
                "project-platforms",
                defaults,
                vec![
                    (Scope::MOBILE, "Android、iOS、鸿蒙".into()),
                    (Scope::WEB, "Web".into()),
                ],
            ),
        ))
        .child(rule())
        .child(section("开发平台"))
        .child(field(
            "Git Worktree 目录",
            input_line("worktree-root", root, "默认使用 DevFlow 数据目录下的 Worktrees"),
        ))
        .child(field(
            "失败工作区保留天数",
            input_line("retention-days", retention, "7"),
        ))
        .child(hint(|| {
            "从最后一次失败起算。填 0 关闭到期回收，全新重试入队后回收旧工作区。".into()
        }))
        .child(toggle("auto-clean", "自动清理已验收的工作区", auto_clean))
        .child(hint(|| {
            "验收后清理旧副本和子任务构建缓存。下游全部通过、工作流完成或父任务集成后回收对应工作树，保留本地改动。".into()
        }))
        .child(field(
            "最低可用空间（MiB）",
            input_line("min-free", minimum, "Git 隔离默认 2048，其他默认 1"),
        ))
        .child(hint(|| "本地模拟的项目配置保存在本次运行中。".into()));
    view()
        .gap(px(14.))
        .child(form_scroll(settings))
        .child(footer(
            board,
            if id.is_some() {
                "保存设置"
            } else {
                "创建项目组"
            },
            error,
            submit,
        ))
}

pub(super) fn archive(board: Board, id: usize) -> impl IntoElement {
    let name = board
        .projects
        .with_untracked(|items| items[id].name.clone());
    view()
        .gap(px(14.))
        .child(
            text(format!("将「{name}」和其中的工作流移到已归档项目组？"))
                .text_color(INK)
                .text_size(px(14.)),
        )
        .child(footer(board, "归档项目组", signal(""), move || {
            board.archive_project(id)
        }))
}

pub(super) fn memory(board: Board) -> impl IntoElement {
    let note = signal(String::new());
    let error = signal("");
    let notes = board
        .projects
        .with_untracked(|items| items[board.project.get_untracked().unwrap()].notes.clone());
    let mut entries = view().gap(px(10.));
    if notes.is_empty() {
        entries = entries.child(caption("暂无项目约定或方案决策"));
    }
    for (label, body) in notes {
        entries = entries.child(
            view()
                .bg(PAPER)
                .rounded(px(8.))
                .gap(px(6.))
                .p(px(10.))
                .child(
                    text(label)
                        .text_color(INK)
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    text(body)
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(SECONDARY),
                ),
        );
    }
    view()
        .gap(px(12.))
        .child(hint(move || {
            format!("{} · 项目约定与方案决策", board.project_name())
        }))
        .child(field(
            "补充项目约定",
            rule_input("memory-note", note, || "输入希望保留的项目经验".into(), 74.),
        ))
        .child(
            scroll()
                .max_h(|| px(window().height.0 * 0.32))
                .child(entries),
        )
        .child(footer(board, "保存约定", error, move || {
            let content = note.get_untracked().trim().to_owned();
            if content.is_empty() || content.chars().count() > 1000 {
                error.set("项目约定应为 1 至 1000 个字符");
                return;
            }
            board.remember("项目约定".into(), content);
            board.dialog.set(None);
        }))
}
