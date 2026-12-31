# DevFlow

简体中文 · [English](README.en.md)

DevFlow 是一款面向多端代码开发的本地工作流桌面应用。你可以在画布上拆解需求、连接依赖，让开发者或 Agent 分别实现和验收任务，再从节点回到对应的代码、改动行和截图。桌面端与命令行共享同一份 SQLite 数据，切换工具后可以继续处理已有工作流。

## 能力概览

| 场景 | 操作 |
| --- | --- |
| 需求编排 | 可自定义工作流组别和任务划分规则，单条工作流可覆盖组别规则。支持拖拽、自然语言编排预览和子工作流。 |
| 多端开发 | 一个项目组可关联多个目录或 Git 仓库。可为每个目标选择「开发」「仅参考」或「跳过」，也可在任务节点上单独调整。 |
| 任务执行 | 支持手动、半自动和全自动模式，可单独运行就绪节点，也可启用 Swarm 并行执行。 |
| 方案追踪 | 按平台管理现行、候选和历史方案，查看内容修订、关键代码、文件快照与验收记录。 |
| 交付与恢复 | 通过 Git worktree 隔离开发，支持集成复验、冲突处理和中断恢复。工作流可以保存快照、发布、归档和恢复。 |
| macOS 状态面板 | 关闭主窗口后应用可驻留菜单栏。按 ⇧⌘J 查看进度和待处理事项，按 ⌘Q 退出。 |

查看[未来计划](ROADMAP.md#未来计划)。

## 语言设置

点击左上角项目组，在「应用外观」下方的「语言 / Language」选择跟随系统、简体中文或 English。语言偏好适用于所有项目组，主窗口、macOS 菜单、状态面板和新通知同步切换。跟随系统时，中文环境显示简体中文，其他语言环境显示英语。工作流名称、历史说明、用户内容和已提交的证据保留原文。

CLI 可用 `devflow --lang en-US workflow --help` 或 `devflow --lang zh-CN workflow --help` 单次指定语言，也可设置 `DEVFLOW_LANG`。未指定时按 `LC_ALL`、`LC_MESSAGES`、`LANG` 的顺序读取语言环境。`--roles` 接受 `develop,reference,skip`，JSON 继续使用 `开发`、`仅参考`、`跳过`。Agent 应使用原始验收项名称提交结果。英文操作说明见 [Agent 指南](skills/devflow/references/english.md)。

## 从源码启动

主客户端面向 macOS 13 及以上版本。构建需要 Git、带 Swift 编译器的 Xcode 开发工具、支持 Rust 2024 Edition 的 Rust 工具链、Node.js 和 npm。

```sh
git clone https://github.com/godyup6/DevFlow.git
cd DevFlow
npm ci
npm run dev
```

开发命令会先构建 CLI，再启动 Tauri 桌面端。使用 rustup 安装 Rust 后，如果终端找不到 `cargo`，可先执行 `source "$HOME/.cargo/env"`。

在仓库根目录执行以下命令，生成并打开本地签名的应用包。应用包内包含 CLI 和 DevFlow Skill。

```sh
npm run build
open "./DevFlow Desktop.app"
```

## 使用 CLI

只使用命令行时，可以单独编译 `devflow-cli`。以下命令在仓库根目录运行。

```sh
cargo build --locked -p devflow-cli
devflow="./target/debug/devflow"
"$devflow" project list --json
"$devflow" workflow list --all
```

如果已经打包，可将变量设为 `devflow="./DevFlow Desktop.app/Contents/Resources/devflow"`。从工作流列表复制 ID，即可查询草稿、子工作流和已发布版本。

```sh
workflow_id="替换为工作流 ID"
"$devflow" workflow get --id "$workflow_id"
"$devflow" workflow tree --id "$workflow_id"
"$devflow" workflow versions --id "$workflow_id"
"$devflow" workflow latest --id "$workflow_id"
```

`workflow get` 读取当前草稿，`workflow latest` 读取最近一次发布的快照。需要让多个 Agent 按同一版需求执行时，先发布工作流，再用 `workflow latest --id "$workflow_id" --version <编号>` 指定版本。

## 接入 Agent

在项目组的 Agent 配置中选择提供商，按界面提示配置 Skill 和本机会话集成。支持 Codex、Claude Code、Antigravity 和自定义 Agent。Claude Code 与 Antigravity 的原会话接入属于实验功能。手动接入时，可将 `DEVFLOW_CLI` 设为可执行文件的绝对路径，并让 Agent 加载仓库中的 [DevFlow Skill](skills/devflow/SKILL.md)。

在已加载 Skill 的会话中，可以这样描述需求。

> 用 $devflow 为虚构应用「纸月笔记」创建“笔记列表改版”业务工作流。沿用项目组的开发和参考范围。先确定笔记标题、摘要和修改时间字段，再并行实现笔记列表和分类筛选，最后验证保存和重启后的显示。保留列表方案，新增双列网格候选。先预览任务和依赖，等我确认后保存草稿。

外部 Agent 写入前先通过 `workflow list` 获取最新的 `revision`。编排可用 `--dry-run` 预览，同一次预览、提交和重试共用一个 `--request-id`。遇到修订冲突时，重新读取草稿并核对变更。

- [项目组和开发平台配置](skills/devflow/references/projects.md)
- [一键配置组别与任务划分规则](skills/devflow/references/categories.md)
- [编排命令与 JSON 示例](skills/devflow/references/authoring.md)
- [任务执行与交接](skills/devflow/references/execution.md)
- [Swarm 并行开发](skills/devflow/references/swarm.md)
- [验收与交付](skills/devflow/references/acceptance.md)

## 本地数据

同一任务在每个平台的每个 Git 仓库最多使用一棵执行工作树。开发、交接、独立验收、复验和返工复用目录，各阶段持有自己的租约。工作流设置和节点配置中的「Git 工作树策略」默认按任务独立。父 Agent 或子工作流负责人可将同仓多场景测试设为「同仓串行共享」，在同一工作流、同一平台内逐项验收并复用目录和构建缓存。需要并行的节点可单独设为独立。新设置对后续入队的任务生效。CLI 和 JSON 配置见[工作树策略](skills/devflow/references/authoring.md#工作树策略)。

从左上角项目组菜单打开「工作区空间」，按任务预览并勾选可清理的工作树或构建缓存。CLI 可用 `git worktrees` 预览。创建隔离工作树前会估算检出大小，默认额外预留 2048 MiB，可在工程的环境准备设置中调整。支持写入时复制的 macOS 卷会尝试共享内容一致的文件数据块。工作区显示的克隆量按文件大小统计。

「项目组配置 → 开发平台 → 自动清理已验收的工作区」默认开启。验收通过后检查历史多余副本和可重建的子任务构建缓存。共享任务仍在排队时保留其构建缓存。直接下游全部验收后，后台尝试回收对应上游工作区。工作流全部通过时清理剩余工作区，子工作流在父任务集成验收后清理。桌面端定期检查验收已满 24 小时的工作区。

失败工作区默认保留 7 天，可在同一页面按项目组设置 0 到 365 天，填 0 关闭到期回收。桌面端启动时和运行期间每 6 小时检查一次，从最后一次失败起算。全新重试成功入队后立即清理旧工作区。需要接着上次的代码开发时，选择「沿用原工作区」或在 CLI 重试时加 `--reuse-workspace`。

回收时先清理可重建的缓存，再核对 Git 快照、补丁、交付记录与工作区内容。验收后新增的改动、本地文件、额外提交、占用或无法迁移的关键代码关联都会阻止整棵工作树被移除。运行记录会显示处理结果。

回收后，在「执行详情 → 打开验收工作区」或使用 `git restore-workspace --run <运行 ID>` 从原方案快照重建独立副本。再次打开会复用现有副本。自动清理开启时，副本从重建起保留 24 小时，到期后按相同规则检查。

macOS 默认将工程数据写入 `~/Library/Application Support/DevFlow/devflow.sqlite3`，关键代码关联文件位于同级的 `CodeLinks/`。上传源码时，工作流存档和工作区数据保留在本机。切换电脑前可通过 `project backup` 备份数据库，并单独保存关联工程和所需文件。

调试时可以让桌面端和 CLI 使用同一份临时数据库。在同一个终端中保留以下变量，随后通过 `"$devflow" --db "$DEVFLOW_TEST_DB" workflow list` 查询该库。

```sh
export DEVFLOW_TEST_DB="$(mktemp -d)/devflow.sqlite3"
npm run dev
```

## 工程结构

| 目录 | 职责 |
| --- | --- |
| [apps/desktop](apps/desktop/) | Tauri 2 主客户端、原生 JavaScript 画布、Rust 桥接和 macOS 菜单栏 |
| [crates/devflow-core](crates/devflow-core/) | 工作流校验、SQLite 存储、任务调度、方案修订和 Git 集成 |
| [crates/devflow-cli](crates/devflow-cli/) | 面向终端和 Agent 的命令行接口 |
| [crates/devflow-runner](crates/devflow-runner/) | Agent 进程、会话投递、编排和任务执行 |
| [crates/devflow-host](crates/devflow-host/) | 系统目录、工具定位、进程管理和文件打开 |
| [locales/en-US](locales/en-US/) | 桌面、原生菜单、CLI、错误和 Agent 的英文资源 |
| [skills/devflow](skills/devflow/) | Agent 操作说明、命令示例和交付协议 |
| [apps/nsh-prototype](apps/nsh-prototype/README.md) | 使用模拟数据的独立 macOS 原型，单独构建 |

## 开发验证

在仓库根目录检查主工作区的代码格式、静态分析和测试。

```sh
npm run check:i18n
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```
