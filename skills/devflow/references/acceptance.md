# 逐项验收与返工

## 节点编排

`workflow generate` 的节点、`node create` 和 `node update` 接受以下字段。节点 `skills` 是本次开发和验收要使用的 Skill 名称或本机路径。省略时沿用项目组，更新时传空数组恢复继承。实际执行以冻结的 `input.context.development.skills` 为准。核对 Skill 的适用范围和可用性，在任务授权内执行其中的构建、测试或设备操作。

```json
{
  "checks": ["编译检查", "笔记网格截图", "深色模式"],
  "skills": [],
  "acceptance": {
    "mode": "agent",
    "reviewer": "Claude Code",
    "maxRepairs": 1,
    "rules": {
      "编译检查": {"required": true, "evidence": "log"},
      "笔记网格截图": {"required": true, "evidence": "screenshot"},
      "深色模式": {"required": false, "evidence": "text"}
    }
  }
}
```

- 省略 `acceptance` 时新节点使用原有人工确认。更新时省略字段保留原值，传 `acceptance: false` 恢复普通人工确认。更新规则时整体替换，改名同步更新 `checks` 和 `rules`。
- `manual` 由开发者逐项自检后交人工确认。`agent` 由指定 Agent 独立验收后交人工确认。`auto` 在全自动工作流中按独立验收结论自动应用到本地。手动、半自动工作流以及含「人工确认」的节点均等待最终确认。`swarm it` 和全自动 Swarm 新增节点默认独立验收、自动生效和最多两次返工。显式指定 `acceptance: false` 可使用基础人工验收。
- 独立验收填写 `reviewer`。本机 CLI 可选 Codex、Claude Code、Antigravity、Custom。监听和手动接手可使用对应 Agent 的名称。按本次执行渠道分派。CLI 使用新进程和独立会话。再次手动接手时按 `preferredAgent` 领取，原生会话提供真实 `--provider` 和 `--session-id`。监听器使用独立会话的新 `--session`。
- 规则默认必选，证据默认 `text`。至少保留一个必选项。可配置 `maxRepairs` 为 0 到 5，默认 0。每轮返工使用同一运行 ID 和新租约。

## 领取和回写

每次领取后用 `run get` 核对 `phase`、`generation`、`repairs`、`acceptance` 和 `artifactDir`。从领取回执或 `run context` 读取 `reportProtocol.example`，按本轮验收项和附件规则填写实际结果。有 Git 时用本次 `workspace.bindings` 中的路径。

1. `develop` 实现节点。`repair` 先读取 `result.verification.checks` 或 `result.checks` 的失败原因，基于开发快照修复。委托独立验收时开发者可提交 `evidence` 或完整 `checks`。逐项自检模式必须交齐 `checks`。
2. `verify` 核对开发交付、冻结规则和工程，实际执行检查，保持源码与快照一致。需要改代码时把问题定位和建议写入对应失败项。顶层 `files` 传空数组。
3. 逐项报告必须覆盖全部原始名称，每项一次。`summary` 记录实际结果或原因。`passed` 的 `exitCode` 如有填写必须为 0。`failed` 和 `skipped` 会阻止必选项通过。「人工确认」可填 `skipped` 等待审批。检查已执行且发现问题时用顶层 `completed` 和逐项 `failed`，整次执行异常用顶层 `failed`，依赖缺失可用 `task block`。
4. 把待归档附件写入当前领取的 `artifactDir` 根目录，`checks[].files` 仅填文件名。截图支持 PNG、JPEG、WebP，日志和报告使用非空 UTF-8 文本。证据类型为 `screenshot`、`log`、`report` 时通过项必须附对应文件。每次最多 32 个独立普通文件，单文件 12 MiB，合计 32 MiB。写入前去除敏感数据。

```json
{
  "reportVersion": 1,
  "status": "completed",
  "summary": "编译通过，笔记卡片底部间距偏小",
  "files": [],
  "checks": [
    {"name":"编译检查","status":"passed","summary":"调试包构建成功","exitCode":0,"files":["build.log"]},
    {"name":"笔记网格截图","status":"failed","summary":"底部间距比设计少 8 vp，建议检查底部内边距","files":["notes-grid.png"]},
    {"name":"深色模式","status":"skipped","summary":"本轮设备仅支持浅色"}
  ]
}
```

按主 Skill 的 `task submit` 提交。Runner 托管时直接输出 JSON。每次提交成功后结束本次租约，读取最新运行再决定如何接手。必选项失败时，剩余额度内自动排入返工，耗尽后进入 `failed`。检查通过后查看 `queued`、`review`、`accepted` 和 `next.run`。单节点任务在验收后结束。

## 集成复验

全自动 Swarm 使用 `acceptance.mode=auto` 且验收项中没有「人工确认」时，Git 目标与开发基线不同会触发试集成。能干净合并时，原运行再次排入 `phase=verify`。`run get` 返回 `integrationRound` 和 `result.integrationCheck`，领取回执也包含 `integrationCheck`。独立验收者用新租约和新会话处理。

1. 逐仓匹配 `integrationCheck.repositories` 与本次 `workspace.repositories`。在各隔离目录 `root` 检查 `git rev-parse HEAD` 等于对应的 `new`。`old` 是试集成时的目标提交。Runner 的 `context.result.integrationCheck` 直接提供隔离路径。
2. 对这组提交重新执行冻结的全部检查，报告实际结果和本轮附件。保持试集成代码干净。复验失败后开发者按 `verification.checks` 处理，本次返工目录已包含试合并结果。
3. 通过后 DevFlow 核对各仓目标并自动应用验过的提交。目标再前进会再次派发。同一开发快照最多复验 3 轮，复验次数独立于 `maxRepairs`。出现冲突、目录异常或持续变化时查看 `autoPaused`，按[验收与回退](execution.md#git-应用与回退)处理。

## 读取证据

`run get` 在 `result.checks` 或 `result.verification.checks` 中返回归档 ID、名称、媒体类型和大小。历史轮次读取 `run events` 中的 `checks_failed`、`implemented`、`review` 或 `failed` 事件。按 ID 导出到新文件。

```sh
"$df" run artifact --run "$run" --id "$artifactId" --output "$newFile"
```
