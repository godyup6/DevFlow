use super::*;
use crate::runs::{Decision, Need, Run, Space, State, size_label};
use policies::VerifierForm;

type Selected = Signal<BTreeSet<usize>>;

fn select(id: &str, title: String, selected: Selected, key: usize) -> nsh_core::element::View {
    check(
        id,
        title,
        move || {
            if selected.with(|items| items.contains(&key)) {
                Checked::True
            } else {
                Checked::False
            }
        },
        move || {
            selected.update(|items| {
                if !items.remove(&key) {
                    items.insert(key);
                }
            })
        },
    )
}

fn row_title(run: &Run) -> String {
    format!("{} · {}", run.title, run.platform)
}

fn body(content: impl Fn() -> String + 'static) -> impl IntoElement {
    text(content)
        .text_color(INK)
        .text_size(px(13.))
        .line_height(px(20.))
}

fn surface() -> nsh_core::element::View {
    view()
        .rounded(px(10.))
        .border_1()
        .border_color(BORDER)
        .p(px(13.))
        .gap(px(9.))
}

fn storage_row(board: Board, id: usize, selected: Selected) -> impl IntoElement {
    let run = board.run(id);
    let expanded = signal(false);
    let project = board
        .projects
        .with_untracked(|items| items[run.project].name.clone());
    let caption = format!(
        "{} · {} · 第 {} 次领取 · {}",
        project,
        run.state.label(),
        run.generation,
        run.space.label()
    );
    let available = run.space.eligible();
    let mut row = view().flex_row().items_center().gap(px(10.));
    if available {
        row = row
            .child(select(&format!("space-{id}"), run.title.clone(), selected, id).flex_1())
            .child(section_size(size_label(run.bytes)));
    } else {
        row = row.child(
            text(run.title.clone())
                .text_color(INK)
                .text_size(px(13.))
                .flex_1()
                .number_of_lines(1),
        );
    }
    view()
        .py(px(10.))
        .gap(px(5.))
        .border_b_1()
        .border_color(BORDER)
        .child(row)
        .child(
            view()
                .test_id(&format!("paths-{id}"))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .on_press(move || expanded.update(|v| *v = !*v))
                .child(
                    text(move || {
                        format!("{}   {}", caption, if expanded.get() { "⌄" } else { "›" })
                    })
                    .text_size(px(12.))
                    .text_color(SECONDARY),
                ),
        )
        .child(when(
            move || expanded.get(),
            move || {
                let run = board.run(id);
                let mut path = run.root;
                if run.space == Space::Cache {
                    path.push_str("\nbuild/  ·  .cache/");
                }
                view()
                    .bg(PAPER)
                    .rounded(px(7.))
                    .p(px(10.))
                    .gap(px(6.))
                    .child(
                        text(path)
                            .text_size(px(12.))
                            .text_color(SECONDARY)
                            .select_text(),
                    )
                    .child(action(
                        &format!("space-details-{id}"),
                        || "执行详情".into(),
                        false,
                        move || board.show_dialog(Dialog::Run(id)),
                    ))
            },
        ))
}

fn section_size(value: String) -> impl IntoElement {
    text(value)
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(INK)
}

pub(super) fn storage(board: Board) -> impl IntoElement {
    let result = signal(None::<(usize, u64, usize)>);
    when(
        move || result.get().is_none(),
        move || {
            let selected = signal(BTreeSet::<usize>::new());
            let mut available = vec![];
            let mut kept = vec![];
            let mut accepted = vec![];
            let mut bytes = 0;
            board.runs.with_untracked(|runs| {
                for run in runs {
                    if run.space.eligible() {
                        available.push(run.id);
                        bytes += run.bytes;
                        if run.state == State::Accepted {
                            accepted.push(run.id);
                        }
                    } else if !matches!(run.space, Space::Removed | Space::CacheCleared) {
                        kept.push(run.id);
                    }
                }
                available.sort_by_key(|&id| std::cmp::Reverse(runs[id].bytes));
            });
            let approved = stored(accepted);
            let all = move || {
                approved.with(|ids| {
                    let n = selected.with(|set| ids.iter().filter(|id| set.contains(id)).count());
                    if n == 0 {
                        Checked::False
                    } else if n == ids.len() {
                        Checked::True
                    } else {
                        Checked::Mixed
                    }
                })
            };
            let mut rows = view().gap(px(9.)).child(
                view()
                    .bg(PAPER)
                    .rounded(px(10.))
                    .p(px(15.))
                    .gap(px(9.))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(section("所有项目组 · 预计可回收"))
                            .child(
                                text(size_label(bytes))
                                    .text_size(px(20.))
                                    .text_color(ACCENT)
                                    .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                    .child(hint(|| {
                        "展开可核对模拟路径。清理仅更新本次运行的样例，构建缓存需重新生成。".into()
                    })),
            );
            let empty = available.is_empty();
            if empty {
                rows = rows.child(caption("当前没有可清理的工作区。"));
            } else {
                rows = rows.child(
                    view()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .child(
                            check("select-accepted", "选择已验收项", all, move || {
                                let clear = all() == Checked::True;
                                approved.with(|ids| {
                                    selected.update(|set| {
                                        for id in ids {
                                            if clear {
                                                set.remove(id);
                                            } else {
                                                set.insert(*id);
                                            }
                                        }
                                    })
                                });
                            })
                            .disabled(approved.with(|ids| ids.is_empty())),
                        )
                        .child(hint(move || {
                            selected.with(|set| {
                                let bytes = board
                                    .runs
                                    .with(|runs| set.iter().map(|&id| runs[id].bytes).sum());
                                format!("已选 {} 项 · {}", set.len(), size_label(bytes))
                            })
                        })),
                );
                for id in available {
                    rows = rows.child(storage_row(board, id, selected));
                }
            }
            if !kept.is_empty() {
                let open = signal(false);
                let count = kept.len();
                rows = rows
                    .child(action(
                        "protected",
                        move || {
                            format!(
                                "受保护或已跳过 · {count} 项  {}",
                                if open.get() { "⌄" } else { "›" }
                            )
                        },
                        false,
                        move || open.update(|v| *v = !*v),
                    ))
                    .child(when(
                        move || open.get(),
                        move || {
                            view().child(
                                kept.iter()
                                    .copied()
                                    .map(|id| storage_row(board, id, selected))
                                    .collect::<Vec<_>>(),
                            )
                        },
                    ));
            }
            let mut panel = view().gap(px(13.)).child(form_scroll(rows));
            if !empty {
                panel = panel.child(
                    view()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.))
                        .child(action(
                            "cancel-storage",
                            || "取消".into(),
                            false,
                            move || board.dialog.set(None),
                        ))
                        .child(
                            action(
                                "clean-storage",
                                || "清理所选项".into(),
                                true,
                                move || {
                                    let ids = selected.get_untracked();
                                    if !ids.is_empty() {
                                        let (count, total) = board.clean_spaces(&ids);
                                        result.set(Some((count, total, ids.len() - count)));
                                    }
                                },
                            )
                            .disabled(move || selected.with(BTreeSet::is_empty))
                            .disabled_style(|s| s.opacity(0.45)),
                        ),
                );
            }
            panel
        },
    )
    .otherwise(move || {
        let (count, bytes, skipped) = result.get_untracked().unwrap_or_default();
        view()
            .gap(px(14.))
            .child(section_size(format!(
                "已清理 {count} 项 · {}",
                size_label(bytes)
            )))
            .child(when(
                move || skipped > 0,
                || caption("部分工作区已变化或无法清理，请重新扫描。"),
            ))
            .child(action(
                "rescan",
                || "重新扫描".into(),
                false,
                move || result.set(None),
            ))
    })
}

fn status(run: &Run) -> String {
    match run.state {
        State::Diagnosing | State::Coordinating | State::Recovering | State::Retesting => {
            format!("{} · 1/3", run.state.label())
        }
        State::Request(Need::Verify) if run.policy.verifier.is_none() => {
            "请选择独立验收会话".into()
        }
        state => state.label().to_owned(),
    }
}

pub(super) fn details(board: Board, id: usize) -> impl IntoElement {
    let run = move || board.run(id);
    let restored = signal(false);
    let mut content = view()
        .gap(px(13.))
        .child(section_size(row_title(&run())))
        .child(
            surface()
                .bg(PAPER)
                .child(
                    text(move || status(&run()))
                        .text_color(move || tone(run().state.phase()))
                        .text_size(px(14.)),
                )
                .child(hint(move || {
                    let r = run();
                    format!(
                        "第 {} 次领取 · {} · {}",
                        r.generation,
                        r.mode.label(),
                        r.space.label()
                    )
                }))
                .child(
                    text(move || run().root)
                        .select_text()
                        .text_size(px(13.))
                        .text_color(INK),
                )
                .child(when(
                    move || {
                        matches!(
                            run().state,
                            State::Recovering
                                | State::Retesting
                                | State::Diagnosing
                                | State::Coordinating
                        )
                    },
                    move || {
                        let scenario = board
                            .run_task(&run())
                            .and_then(|task| task.checks().last().copied())
                            .unwrap_or("交互验收");
                        hint(move || format!("待补测场景　{scenario}"))
                    },
                )),
        )
        .child(when(
            move || {
                run().state == State::Accepted
                    && matches!(run().space, Space::Removed | Space::Restored)
            },
            move || {
                view()
                    .gap(px(8.))
                    .child(action(
                        "restore-worktree",
                        || "打开验收工作区".into(),
                        false,
                        move || {
                            board.restore_space(id);
                            restored.set(true);
                        },
                    ))
                    .child(hint(move || {
                        if restored.get() {
                            return format!("模拟打开 · {}", run().root);
                        }
                        if board.projects.with(|p| p[run().project].storage.auto_clean) {
                            "按需从方案快照重建，自动清理开启时保留 24 小时。".into()
                        } else {
                            "按需从方案快照重建，已有副本将复用。".into()
                        }
                    }))
            },
        ));
    if board.run_task(&run()).is_some() {
        content = content
            .child(when(
                move || run().state == State::Failed,
                move || {
                    action(
                        "retry",
                        || "重试任务".into(),
                        true,
                        move || board.show_dialog(Dialog::Retry(id)),
                    )
                    .disabled(move || !board.running.get())
                },
            ))
            .child(when(
                move || matches!(run().state, State::Request(_) | State::Resume),
                move || {
                    action(
                        "run-approval",
                        || "处理权限申请".into(),
                        true,
                        move || board.show_dialog(Dialog::Approvals(Some(run().workflow))),
                    )
                },
            ));
    }
    form_scroll(
        content
            .child(section("执行记录"))
            .child(body(move || run().events.join("\n"))),
    )
}

pub(super) fn failures(board: Board) -> impl IntoElement {
    let mut rows = view().gap(px(12.));
    for id in board.pending_runs(None, true) {
        let run = board.run(id);
        let flow = board.flow(run.workflow).unwrap();
        rows = rows.child(
            surface()
                .child(section_size(format!("{} · {}", flow.name, row_title(&run))))
                .child(hint(move || run.events.join("\n")))
                .child(
                    view()
                        .flex_row()
                        .gap(px(8.))
                        .child(action(
                            &format!("failure-{id}"),
                            || "查看详情".into(),
                            false,
                            move || board.show_dialog(Dialog::Run(id)),
                        ))
                        .child(
                            action(
                                &format!("retry-{id}"),
                                || "重试任务".into(),
                                true,
                                move || board.show_dialog(Dialog::Retry(id)),
                            )
                            .disabled(move || !board.running.get()),
                        ),
                ),
        );
    }
    form_scroll(rows)
}

pub(super) fn retry(board: Board, id: usize) -> impl IntoElement {
    let run = board.run(id);
    let reuse = signal(false);
    let note = signal(String::new());
    let error = signal("");
    let mut form = view()
        .gap(px(12.))
        .child(section_size(row_title(&run)))
        .child(body(move || run.reason.into()))
        .child(hint(|| {
            "沿用原方案和失败原因，隔离任务按节点设置和项目组默认值决定联网权限。".into()
        }));
    if run.can_retry_in_place() {
        form = form.child(field(
            "Git 工作区",
            picker(
                "retry-workspace",
                reuse,
                vec![
                    (false, "全新工作区，回收旧工作区".into()),
                    (true, "沿用原工作区，保留修改和依赖".into()),
                ],
            ),
        ));
    } else {
        form = form.child(caption("原工作区已回收，本次将使用全新工作区。"));
    }
    form.child(field(
        "补充执行指令",
        rule_input("retry-note", note, || "可选".into(), 64.),
    ))
    .child(footer(board, "重试任务", error, move || {
        if let Err(message) = board.retry_run(id, reuse.get_untracked(), &note.get_untracked()) {
            error.set(message);
        }
    }))
}

fn request_body(board: Board, id: usize) -> impl IntoElement {
    let run = board.run(id);
    let mut panel = view()
        .gap(px(7.))
        .child(text(status(&run)).text_color(ORANGE).text_size(px(13.)))
        .child(hint(move || format!("执行目录　{}", run.root)));
    if let State::Request(need) = run.state {
        let command = match need {
            Need::Cache => "npm run build",
            Need::Dependencies => "npm ci",
            Need::Verify => "npm run preview",
        };
        panel = panel.child(body(move || need.reason().into())).child(
            view().p(px(8.)).rounded(px(6.)).bg(PAPER).child(
                text(command)
                    .text_color(INK)
                    .text_size(px(12.))
                    .select_text(),
            ),
        );
        if run.network_denied {
            panel = panel.child(caption("本节点禁止联网"));
        } else if need == Need::Dependencies {
            panel = panel.child(caption(
                "联网用途　依赖下载 · 单次后台联网覆盖下一个进程的所有操作",
            ));
        }
    }
    panel
}

type Review = Signal<Option<(Decision, Vec<usize>)>>;

fn decisions(board: Board, ids: Vec<usize>, review: Review, prefix: &str) -> impl IntoElement {
    let mut bar = view().flex_row().flex_wrap().gap(px(7.));
    if let Some(&first) = ids.first() {
        for choice in board.run(first).choices() {
            if !board.may_decide(&ids, choice) {
                continue;
            }
            let targets = ids.clone();
            bar = bar.child(action(
                &format!("{prefix}-{choice:?}"),
                move || choice.label().into(),
                false,
                move || review.set(Some((choice, targets.clone()))),
            ));
        }
    }
    bar
}

fn request_row(board: Board, id: usize, selected: Selected, review: Review) -> impl IntoElement {
    let run = board.run(id);
    let title = format!(
        "{} · {}",
        board.flow(run.workflow).unwrap().name,
        row_title(&run)
    );
    let mut header = view().flex_row().items_center().gap(px(9.));
    if run.batch_eligible() && board.running.get_untracked() {
        header = header.child(
            select(&format!("approval-{id}"), title, selected, id)
                .flex_1()
                .disabled(move || {
                    selected.with(|items| {
                        items
                            .first()
                            .is_some_and(|&key| !board.run(id).compatible(&board.run(key)))
                    })
                }),
        );
    } else {
        header = header.child(
            text(title)
                .text_size(px(13.))
                .text_color(INK)
                .flex_1()
                .number_of_lines(1),
        );
    }
    surface()
        .child(header.child(action(
            &format!("approval-details-{id}"),
            || "执行详情".into(),
            false,
            move || board.show_dialog(Dialog::Run(id)),
        )))
        .child(request_body(board, id))
        .child(decisions(board, vec![id], review, &format!("single-{id}")))
}

fn confirm_decision(board: Board, review: Review, selected: Selected) -> impl IntoElement {
    let (action_key, ids) = review.get_untracked().unwrap();
    let error = signal("");
    let note = signal(action_key.label().to_owned());
    let verifier = VerifierForm::new(None);
    let first = board.run(ids[0]);
    let verify = action_key == Decision::Approve
        && first.state == State::Request(Need::Verify)
        && first.policy.verifier.is_none();
    let mut form = view().gap(px(12.));
    for &id in &ids {
        form = form.child(
            surface()
                .child(section_size(row_title(&board.run(id))))
                .child(request_body(board, id)),
        );
    }
    form = form.child(hint(move || action_key.detail().to_owned()));
    if verify {
        form = form.child(verifier.fields());
    }
    if action_key != Decision::Resume {
        form = form.child(field(
            "审批意见",
            rule_input("decision-note", note, || "请输入审批意见".into(), 46.),
        ));
    }
    let label = format!("{} · 已选 {} 项", action_key.label(), ids.len());
    view()
        .gap(px(11.))
        .child(section_size(label))
        .child(form_scroll(form))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    text(move || error.get())
                        .text_size(px(12.))
                        .text_color(DANGER)
                        .flex_1(),
                )
                .child(action(
                    "back-approval",
                    || "返回".into(),
                    false,
                    move || review.set(None),
                ))
                .child(action(
                    "confirm-decision",
                    move || action_key.label().into(),
                    true,
                    move || {
                        let note = note.get_untracked();
                        if note.trim().is_empty() || note.chars().count() > 1000 {
                            error.set("审批意见应为 1 至 1000 个字符");
                            return;
                        }
                        let session = if verify {
                            match verifier.read() {
                                Ok(session) => Some(session),
                                Err(reason) => {
                                    error.set(reason);
                                    return;
                                }
                            }
                        } else {
                            None
                        };
                        match board.decide(&ids, action_key, &note, session) {
                            Ok(()) => {
                                selected.set(BTreeSet::new());
                                review.set(None);
                            }
                            Err(reason) => error.set(reason),
                        }
                    },
                )),
        )
}

pub(super) fn approvals(board: Board, workflow: Option<usize>) -> impl IntoElement {
    let selected = signal(BTreeSet::<usize>::new());
    let review: Review = signal(None);
    let pending = computed(move || board.pending_runs(workflow, false));
    effect(move || {
        let ids = pending.get();
        if selected.with_untracked(|set| set.iter().any(|id| !ids.contains(id))) {
            selected.update(|set| set.retain(|id| ids.contains(id)));
        }
    });
    when(
        move || review.with(Option::is_some),
        move || confirm_decision(board, review, selected),
    )
    .otherwise(move || {
        view()
            .gap(px(10.))
            .child(when(
                move || !board.running.get(),
                || caption("工作流已暂停，恢复后可处理申请。"),
            ))
            .child(when(
                move || pending.with(Vec::is_empty),
                || caption("当前没有待处理的权限申请。"),
            ))
            .child(each(
                move || {
                    let ids = selected.with(|set| set.iter().copied().collect::<Vec<_>>());
                    if ids.is_empty() { vec![] } else { vec![ids] }
                },
                |ids| ids.clone(),
                move |ids, _| {
                    let ids = ids.get_untracked();
                    let bar = view()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .bg(PAPER)
                        .rounded(px(9.))
                        .p(px(10.))
                        .child(section_size(format!("已选 {} 项", ids.len())));
                    if ids.len() == 1 {
                        bar.child(caption("可继续勾选同一工作流的同类申请"))
                    } else {
                        bar.child(decisions(board, ids, review, "batch"))
                    }
                },
            ))
            .child(scroll().max_h(|| px(window().height.0 * 0.64)).child(
                view().gap(px(10.)).pr(px(8.)).child(each(
                    move || {
                        pending
                            .get()
                            .into_iter()
                            .map(|id| (id, board.run(id).state))
                            .collect::<Vec<_>>()
                    },
                    |row| *row,
                    move |row, _| request_row(board, row.get_untracked().0, selected, review),
                )),
            ))
    })
}
