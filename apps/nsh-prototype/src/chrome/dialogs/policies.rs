use super::*;
use crate::runs::{Policy, Reviewer, Scope as AssistanceScope, Verifier, Worktree};

pub(super) fn modes() -> Vec<(Worktree, String)> {
    [Worktree::Isolated, Worktree::Shared]
        .map(|mode| (mode, mode.label().to_owned()))
        .to_vec()
}

pub(super) fn node(board: Board, id: usize) -> impl IntoElement {
    let graph = board.graph();
    let task = graph.find(id).unwrap();
    let details = task.details.get_untracked();
    let mode = signal(details.worktree);
    let network = signal(details.network);
    let mut options = vec![(None, "继承工作流".into())];
    options.extend(modes().into_iter().map(|(mode, label)| (Some(mode), label)));
    let inherited = board.flow(board.active.get_untracked()).unwrap().worktree;
    view()
        .gap(px(14.))
        .child(
            text(details.label().to_owned())
                .number_of_lines(2)
                .text_size(px(14.))
                .text_color(INK),
        )
        .child(field(
            "Git 工作树策略",
            picker("task-worktree", mode, options),
        ))
        .child(hint(move || {
            format!("下次入队 · {}", mode.get().unwrap_or(inherited).label())
        }))
        .child(field(
            "Codex CLI · 隔离任务联网",
            picker(
                "task-network",
                network,
                vec![
                    (None, "继承项目组".into()),
                    (Some(true), "允许联网".into()),
                    (Some(false), "限制联网".into()),
                ],
            ),
        ))
        .child(footer(board, "保存设置", signal(""), move || {
            let mut updated = task.details.get_untracked();
            updated.worktree = mode.get_untracked();
            updated.network = network.get_untracked();
            if updated != task.details.get_untracked() {
                graph.checkpoint(graph.snapshot());
                task.details.set(updated);
            }
            board.dialog.set(None);
        }))
}

#[derive(Clone, Copy)]
pub(super) struct VerifierForm {
    provider: Signal<&'static str>,
    session: Signal<String>,
    cwd: Signal<String>,
}

impl VerifierForm {
    pub fn new(existing: Option<&Verifier>) -> Self {
        Self {
            provider: signal(existing.map_or(AGENTS[0], |v| v.provider)),
            session: signal(existing.map(|v| v.session.clone()).unwrap_or_default()),
            cwd: signal(existing.map(|v| v.cwd.clone()).unwrap_or_default()),
        }
    }

    pub fn read(self) -> Result<Verifier, &'static str> {
        let session = self.session.get_untracked().trim().to_owned();
        let cwd = self.cwd.get_untracked().trim().to_owned();
        if session.is_empty() || !cwd.starts_with('/') {
            return Err("请填写独立验收会话 ID 和工作目录绝对路径");
        }
        Ok(Verifier {
            provider: self.provider.get_untracked(),
            session,
            cwd,
        })
    }

    pub fn fields(self) -> impl IntoElement {
        view()
            .gap(px(10.))
            .child(
                view()
                    .flex_row()
                    .gap(px(10.))
                    .child(view().flex_1().child(field(
                        "验收 Agent",
                        picker(
                            "verifier-agent",
                            self.provider,
                            AGENTS.into_iter().map(|a| (a, a.into())).collect(),
                        ),
                    )))
                    .child(view().flex_1().child(field(
                        "独立会话 ID",
                        input_line("verifier-id", self.session, "模拟会话 ID"),
                    ))),
            )
            .child(field(
                "会话工作目录",
                input_line("verifier-cwd", self.cwd, "模拟目录的绝对路径"),
            ))
    }
}

#[derive(Clone, Copy)]
pub(super) struct AssistanceForm {
    reviewer: Signal<Reviewer>,
    scope: Signal<AssistanceScope>,
    auto_resume: Signal<bool>,
    remember: Signal<bool>,
    background: [Signal<bool>; 3],
    foreground: [Signal<bool>; 3],
    device_tests: Signal<bool>,
    independent: Signal<bool>,
    verifier: VerifierForm,
}

impl AssistanceForm {
    pub fn new(policy: &Policy) -> Self {
        Self {
            reviewer: signal(policy.reviewer),
            scope: signal(policy.scope),
            auto_resume: signal(policy.auto_resume),
            remember: signal(policy.remember),
            background: policy.background.map(signal),
            foreground: policy.foreground.map(signal),
            device_tests: signal(policy.device_tests),
            independent: signal(policy.verifier.is_some()),
            verifier: VerifierForm::new(policy.verifier.as_ref()),
        }
    }

    pub fn read(self, mut policy: Policy) -> Result<Policy, &'static str> {
        policy.reviewer = self.reviewer.get_untracked();
        if policy.reviewer == Reviewer::Off {
            return Ok(policy);
        }
        policy.scope = self.scope.get_untracked();
        if policy.reviewer == Reviewer::Main {
            policy.background = self.background.map(|p| p.get_untracked());
        }
        if policy.scope != AssistanceScope::Background {
            policy.auto_resume = self.auto_resume.get_untracked();
            policy.remember =
                policy.scope != AssistanceScope::Task && self.remember.get_untracked();
            if policy.reviewer == Reviewer::Main {
                policy.foreground = self.foreground.map(|p| p.get_untracked());
                policy.device_tests = self.device_tests.get_untracked();
            }
            policy.verifier = self
                .independent
                .get_untracked()
                .then(|| self.verifier.read())
                .transpose()?;
        }
        Ok(policy)
    }

    pub fn fields(self, inherited: bool) -> impl IntoElement {
        use AssistanceScope::*;
        let foreground_disabled = move || self.scope.get() == Background;
        let mut block = view()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(BORDER)
            .child(section("权限受阻时"));
        if inherited {
            block = block.child(hint(|| "当前继承上级策略，修改后仅对本工作流生效。".into()));
        }
        let enabled = move || self.reviewer.get() != Reviewer::Off;
        let reviewer = picker(
            "assist-reviewer",
            self.reviewer,
            vec![
                (Reviewer::Main, "总 Agent".into()),
                (Reviewer::User, "我来审批".into()),
                (Reviewer::Off, "关闭协助".into()),
            ],
        );
        let scope = when(enabled, move || {
            field(
                "协助范围",
                picker(
                    "assist-scope",
                    self.scope,
                    vec![
                        (Background, "仅后台重试".into()),
                        (Action, "单项操作".into()),
                        (Stage, "当前阶段".into()),
                        (Task, "允许接管开发任务".into()),
                    ],
                ),
            )
        });
        block
            .child(
                view()
                    .flex_row()
                    .gap(px(10.))
                    .child(view().flex_1().child(field("审批人", reviewer)))
                    .child(view().flex_1().child(scope)),
            )
            .child(when(enabled, move || {
                view()
                    .gap(px(9.))
                    .child(
                        toggle(
                            "assist-resume",
                            "前台完成或遇到可恢复的失败后自动续作",
                            self.auto_resume,
                        )
                        .disabled(foreground_disabled),
                    )
                    .child(
                        toggle(
                            "assist-remember",
                            "本次领取期间记住相同命令、目录和能力的前台批准",
                            self.remember,
                        )
                        .disabled(move || !matches!(self.scope.get(), Action | Stage)),
                    )
                    .child(when(
                        move || self.reviewer.get() == Reviewer::Main,
                        move || self.network_fields(),
                    ))
                    .child(
                        toggle("assist-verifier", "指定独立验收协助会话", self.independent)
                            .disabled(foreground_disabled),
                    )
                    .child(when(
                        move || self.independent.get() && !foreground_disabled(),
                        move || self.verifier.fields(),
                    ))
            }))
    }

    fn network_fields(self) -> impl IntoElement {
        let disabled = move || self.scope.get() == AssistanceScope::Background;
        let expanded = signal(true);
        view()
            .gap(px(8.))
            .child(action(
                "network-options",
                move || {
                    if expanded.get() {
                        "联网审批  ⌄".into()
                    } else {
                        "联网审批  ›".into()
                    }
                },
                false,
                move || expanded.update(|v| *v = !*v),
            ))
            .child(when(
                move || expanded.get(),
                move || {
                    view()
                        .gap(px(8.))
                        .child(section("优先交回后台"))
                        .child(hint(|| {
                            "总 Agent 可按用途批准下一次隔离 Codex 进程完整联网，授权覆盖整个进程。"
                                .into()
                        }))
                        .child(purposes("background", self.background, || false))
                        .child(hint(|| {
                            "允许总 Agent 审批以下前台用途。上传发布需逐次确认。".into()
                        }))
                        .child(purposes("foreground", self.foreground, disabled))
                        .child(
                            toggle(
                                "assist-device",
                                "允许总 Agent 审批设备测试所需的本机通信",
                                self.device_tests,
                            )
                            .disabled(disabled),
                        )
                },
            ))
    }
}

fn purposes(
    prefix: &'static str,
    values: [Signal<bool>; 3],
    disabled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let external = if prefix == "background" {
        "外网访问及未分类申请"
    } else {
        "外网访问"
    };
    view().flex_row().gap(px(12.)).flex_wrap().child(
        ["本机通信", "依赖下载", external]
            .into_iter()
            .enumerate()
            .map(move |(i, label)| {
                toggle(&format!("{prefix}-{i}"), label, values[i]).disabled(disabled)
            }),
    )
}
