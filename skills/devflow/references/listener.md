# Agent 常驻监听

例句「用 $devflow 在当前项目组部署一个名为 android-main 的 Codex 监听器，只接 Android 任务。在本会话持续执行，提交后等人工验收，直到我说停止。」

## 启动或复用

1. 用 `project list` 确定项目组 ID 并在每次调用中带上 `--project`。用户限定工作流时，用 `workflow list` 核实其 ID。指定数据库时每次都带同一个 `--db`。下文沿用 Skill 中的 `df`。
2. 用 `agent status` 查看同名监听器。仅查询时到此为止。部署时使用当前 Agent 与任务匹配的名称，如 `Codex`、`Claude Code`、`Gemini CLI`。监听器名在项目组内唯一，未指定时按 Agent 和范围取稳定名称。

```sh
"$df" --project "$group" agent status
"$df" --project "$group" agent start --name "$name" --agent "$agent" --workflow "$workflow" --platform android
"$df" --project "$group" agent status --name "$name"
```

按用户范围选参数。省略 `--workflow` 监听整个项目组，省略 `--platform` 包含全部开发端，多目标用逗号分隔，如 `web,api`，ID 从工作流 `platforms` 读取。仅授权接管过期任务时加 `--include-expired`。启动时也会领取队列中的匹配任务。同名同配置可重复启动，更改配置前先停止。每个监听器一次领取一项。

核对回执的 `projectId`、`config` 和 `pid`。向用户说明监听范围和名称。后台进程负责领取，实际开发依赖正在运行的 Agent 会话。仅部署或自动领取时用 `agent status` 报告状态及接收方式，留给执行会话调用 `agent next`。要求当前会话接手或持续执行时进入下面的循环。

## 在当前会话接单

为本次 Agent 会话生成一次 `uuidgen` 并保存为 `session`。每次独立命令复用同一值。持续等待时使用较短的超时，给用户留出中途停止的机会。

```sh
"$df" --project "$group" agent next --name "$name" --session "$session" --timeout 30 --json
```

1. `timedOut=true` 表示本轮等待结束。持续监听时继续调用，直到用户停止、达到用户指定的时限或完成条件。接手指定运行时额外传 `--run "$run" --timeout 0`，替换上例的超时选项。目标发生变化时重新查询该运行。
2. 收到 `run`、`attempt`、`generation`、`leaseUntil` 后跳过 `task claim`，用 `run get` 核对任务和租约，按主 Skill 读取工程、冻结输入、交接及事件。Git 任务从本次交付的 `workspace.bindings` 进入对应的隔离目录，先核对 `workspace.attempt` 和 `workspaceError`。每次首次交给会话时获得 15 分钟执行租约，长任务每 5 分钟用 `task heartbeat` 续租。相同会话重读在途任务会返回同一领取凭据。遇到 `busy` 时保留另一会话的所有权。
3. 按授权执行并使用原租约提交、阻塞或交接。使用 [逐项验收与返工](acceptance.md) 的节点在同一运行下切换阶段。每次读取 `phase`，独立验收使用新会话及新的 `--session`。普通开发任务按主 Skill 回写证据，提交到 `review` 后可以继续等待其他匹配任务。半自动、全自动工作流验收通过后的新任务由监听器领取。持续模式下回到第 1 步。

## 状态和停止

```sh
"$df" --project "$group" agent status --name "$name"
"$df" --project "$group" agent stop --name "$name"
```

- `listening` 等待中，`claimed` 已领取待接手，`working` 已交给会话。`lastSeen` 为监听进程的心跳时间。超过 30 秒未更新会显示 `offline`。异常退出后使用原配置重新启动，已交付的有效任务由原会话继续处理。
- 停止时尚未交付的任务自动退回队列。已交付的任务仍由原会话持有。用户要求停止当前工作时保留进度，按需交接。结束限时或限量监听时停止本次创建的监听器。
- 领取后 15 分钟无人接收会释放任务并停止该监听器。已交付任务租约过期时停止写入，检查 `reason` 和实际工作区，再按授权重启或接管。进程随当前 Mac 登录会话运行，重新登录后使用原命令启动。由外部工具管理进程时可在启动命令中使用 `--foreground`。
