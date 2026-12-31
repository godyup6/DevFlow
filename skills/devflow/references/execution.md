# DevFlow 任务调度与运行记录

以下命令使用 Skill 中的 `df` 路径。指定项目组或数据库时，为每条命令补上相同的 `--project "$group"` 和 `--db "$db"`。每次独立的写操作都生成新的 `uuidgen` 请求 ID，重试时保留原参数和原 ID。

## 查询与诊断

```sh
"$df" workflow doctor --id "$workflow"
"$df" workflow status --id "$workflow"
"$df" node ready --workflow "$workflow" --platform android,ohos
```

- `doctor` 校验工作流配置、依赖、开发端绑定、目录及 Git 仓库，读取 `validation`、`issues`、`warnings` 和 `bindings`。构建与测试命令的配置情况见 `buildConfigured`、`testConfigured`。实际执行和验收时单独运行相应命令。
- `status` 用 `platformIds` 给出与 `roles` 对应的目标顺序，按当前草稿在 `platforms` 中汇总各开发目标的计数，列出 `nodes`、`ready`、`paused`、`pauseReason` 和 `complete`。`claimed` 表示执行中，`expired` 表示租约过期，`review` 表示待验收。`blocked` 可能来自外部依赖、暂停、节点配置或上游任务，用 `blockReason` 定位原因。
- 每个节点的实际开发对象由 `targetRoles` 或工作流默认角色决定。上游有同一开发端时，等待该端验收。其余情况等待上游所有开发端验收通过。交接材料用 `run context` 的 `upstream[].platform` 区分来源。跨端输入在 `input.context.upstream` 中按 `节点ID@目标ID` 索引。
- `node ready` 返回按依赖顺序排列的 `ready`，每项含节点、方案、开发端和建议 Agent。`status`、`ready`、`workflow run` 可用 `--platform` 限定平台，按目标 ID 指定，如 `--platform web,api`，默认全部开发端。`published` 为发布编号，`revision` 为工程修订号。

## 启动和调度

向指定桌面会话投递单项任务时，provider 取 codex、claude 或 antigravity，使用 `--mode session --provider "$provider" --session-policy fixed --session-id "$thread"`。目标线程按 [原会话领取与回执](session.md) 接收。已有运行通过 `agent execute --run "$run"` 指定上述参数。验收线程须独立于开发线程。执行前可用 `agent detect --provider codex` 查看普通 CLI 和 Queue 各自的路径、版本与能力。

用户要求部署后台监听、持续自动领取或接手 `pendingListener` 对应的运行时，按 [Agent 常驻监听](listener.md) 操作。`run watch` 用于跟踪某个运行的进度。

```sh
"$df" workflow run --id "$workflow" --revision "$version" --request-id "$startId"
"$df" workflow run --id "$workflow" --draft --revision "$revision" --platform android --request-id "$draftId"
"$df" run start --workflow "$workflow" --node "$node" --plan "$plan" --platform android,ios,ohos --revision "$version" --scope single --request-id "$batchId"
```

按用户指定范围选择一条启动命令。默认用最新发布编号，指定草稿时加 `--draft` 和当前工程修订。发生 `stale_input` 时重新检查配置与发布版。

- 普通模式下，`workflow run` 为每个可执行开发端选择一个就绪节点。`runs` 列出新运行，`skipped` 说明跳过的平台。手动模式每端执行一项。半自动和全自动模式在验收通过后按端创建后续任务，若该端已有活动任务，先处理当前任务。
- `run start` 适合指定节点与方案。一次传入多个平台时同批写入，任一目标出错则整批回滚。单平台返回对象，多平台返回数组。多端采用不同方案时按端单独启动。
- 已有合适运行时先读取并接手。用户要求连续执行时，按运行 ID 领取、续租、实现、提交。在用户委托验收的范围内逐项核验。沿 `next.run` 和 `additionalNext[].run` 领取并行下游，验收预览对应 `wouldQueue` 和 `wouldQueueAdditional`。工作流运行时 `--platform` 也限制后续自动调度。每轮核对 `workflow status`。遇到待人工验收或外部依赖时说明当前状态。

## Swarm 并行执行

```sh
"$df" workflow update --id "$workflow" --enhancement swarm --max-concurrency 4 --max-per-provider 2 --revision "$revision" --request-id "$configId" --dry-run
"$df" workflow instances --id "$workflow"
"$df" workflow instances --id "$workflow" --instance "$instanceId"
```

- `workflow create` 和 `workflow update` 支持 `--enhancement normal|swarm`。生成工作流时使用 `enhancement`、`maxConcurrency` 和 `maxPerProvider`。项目组默认额度为 4 和 2，可通过 `project update` 设为 1 至 255。工作流更新时各项设为 0 可恢复继承。创建子工作流时沿用父级设置。
- Swarm 下启动整图会为所选开发端的所有就绪节点创建运行。手动模式仅执行当前批次。半自动和自动模式在验收后调度新解锁的直接下游。汇合节点等所有相关上游通过才入队。指定单项用 `run start --scope single`。并行分支使用独立会话，自动调度可选 `--session-policy smart` 或 `new`。
- 核对启动回执的 `instanceId`，用 `workflow instances` 查看每次执行的来源、版本、额度和任务状态。按 `runs[].run` 逐项查询上下文。重试沿用当前调度实例。半自动和自动 Swarm 整图运行会递归启动已配置的同类子图。父任务状态为 `waiting` 时查 `waitingForSubflow` 和回执中的 `children`。子图全部验收通过后，系统将原父任务重新入队。普通或手动子图按其工作流 ID 单独启动。运行中拆分和调整见 [执行中自主编排](swarm.md#执行中自主编排)。
- 同一工作流的并发计数覆盖所有执行实例。已领取且租约有效的运行占用名额，提交到待验收时释放。CLI 队列的 `waitingFor` 为 `capacity` 或 `workspace` 时等待自动补位。手动领取返回 `capacity` 时等待空位后重试原运行。进程异常退出后通过 `agent recover` 恢复待分配任务。
- Swarm 同批同仓任务入队时记录 `gitBases`。共享任务首次领取时刷新集成基线，核对 `workspace.repositories[].base`，只在当前 `workspace.bindings` 返回的工作区内开发。子任务验收结果按父方案、平台和仓库累积。各层的任务仍需分别启动并验收。

## 代理来源策略

工作流创建、更新和 `swarm it` 可传 `--source-policy`。项目组配置、生成工作流的 JSON 字段均为 `sourcePolicy`。项目组默认 `smart`，省略工作流设置时继承项目组，工作流可用 `inherit` 清除覆盖。每个 Swarm 实例保存启动时的策略，重试和自动拆分沿用该实例的选择。

| 开发和返工来源 | 使用 `--mode smart` 时的顺序 |
| --- | --- |
| `smart` | 空闲监听器、匹配的在线原生宿主、CLI |
| `prefer-native` | 匹配的在线原生宿主、空闲监听器、CLI |
| `prefer-independent` | 空闲监听器、CLI、匹配的在线原生宿主 |
| `native-only` | 等待原生子代理委派。仅可选智能或手动方式，禁止固定会话和独立 Agent 接手 |
| `independent-only` | 空闲监听器、CLI，或独立 Agent 手动领取 |

独立渠道不可自动执行且没有匹配宿主时，允许独立 Agent 的策略会进入手动队列。额度或工作区占用时等待补位。显式选择 CLI、监听器、手动接手或固定会话时优先遵守该选择，并检查来源限制。`workflow run` 和 `run start` 省略所有调度参数时沿用普通领取队列。需要自动选择时传 `--mode smart`。`verify` 一律由指定验收者使用独立新会话，返工优先回到原开发委派。

`swarm status` 的 `workflows[].nodes[]` 给出实例的 `sourcePolicy`、当前 `execution.source` 和 `execution.fallback`。`waitingFor=nativeDelegation` 时由宿主创建子代理，按下节委派。`nativeHost` 时检查提供商、绑定与在线期限。自动选择的原生任务尚未委派且宿主已离线时，桌面恢复调度或 `agent recover` 可按策略补位。已委派任务通过 `--replace` 转派。实际领取来源可从 `claimed` 事件的 `detail.source` 核对。

## Swarm 委派与收件箱

总 Agent 用稳定地址 `main`。同一工作流下给每个执行者选择可区分的 ID。需要逐项指派时，先在 Swarm 工作流上按手动接手方式入队，读取返回的 `runs[].run` 和 `instanceId`。草稿加 `--draft`，已发布版使用发布编号。已有任务直接查运行。

```sh
"$df" workflow run --id "$workflow" --draft --revision "$revision" --mode manual --request-id "$startId" --json
"$df" run context --run "$run" --json
"$df" agent delegate --run "$run" --source native --to "$worker" --provider codex --capability build,test --request-id "$delegateId" --json
"$df" task claim --run "$run" --agent "$worker" --request-id "$claimId" --json
```

- 上例由宿主创建原生子代理，再将运行 ID、工作流 ID、数据库、项目组和执行者 ID 交给它。最后一条由能访问 CLI 的子代理执行。按实际提供商填写 `--provider`，以便共用提供商额度。能力列表记录实际能力。领取后核对 `run get` 及本次工作区。
- 需要上级代领时，在委派命令加 `--via-parent`，由上级执行下列两条命令。代报者保管租约，向子代理提供任务范围、隔离目录、验收项和相关消息，按实际反馈续租、汇报、核验证据及提交。上级自己也在执行任务时，给新的委派加上自己的 `--parent-attempt` 和 `--parent-generation`，并将下例的 `main` 换成上级执行者 ID。直属下级限同一实例中的其他运行，最多三层，含总 Agent。

```sh
"$df" agent delegate --run "$run" --source native --to "$worker" --via-parent --request-id "$delegateId" --json
"$df" task claim --run "$run" --agent main --on-behalf-of "$worker" --request-id "$claimId" --json
```

对独立 Agent 使用 `--source independent`。手动接手用 `--mode manual`。指定监听器用 `--mode listener`，`--to` 使用监听配置中的 Agent 名称，并按 [常驻监听](listener.md) 执行 `agent next`。要启动已配置的 CLI 用下例，Runner 管理租约和提交。委派回执记录入队时的状态，执行进度与启动错误查 `run get`。

```sh
"$df" agent delegate --run "$run" --source independent --to "$worker" --mode cli --provider claude --request-id "$delegateId" --json
"$df" run get --run "$run" --json
```

进度、阻塞、交接、完成、返工和验收结果会自动投递给直属上级。子工作流整体验收通过后，父工作流的总 Agent 收到 `subflow_complete`。执行者需要决策或遇到冲突时分别用 `decision` 或 `conflict`。同级之间可用 `interface` 或 `message` 和 `--to-run`。通知使用当前有效租约，等待期间按需续租，长期等待可用 `task block` 释放名额。

```sh
"$df" task notify --attempt "$attempt" --generation "$generation" --kind decision --note "$question" --request-id "$questionId"
"$df" task notify --attempt "$attempt" --generation "$generation" --kind interface --to-run "$peerRun" --note "$change" --request-id "$changeId"
"$df" agent inbox --workflow "$workflow" --agent main --timeout 30 --json
"$df" agent ack --workflow "$workflow" --agent main --message "$messageId" --reply "$answer" --request-id "$answerId" --json
"$df" agent inbox --workflow "$workflow" --agent "$worker" --run "$run" --json
```

- 收件箱默认返回未确认消息。按 `messages[].id` 去重，处理完再确认，单纯确认省略 `--reply`。确认和回复一次提交，重试沿用原请求 ID。需要跟踪新消息时，循环读取并将返回的 `after` 传给下一次 `--after`，`hasMore` 为真时立即翻页。`--timeout` 按秒等待，最长 3600 秒。离线恢复先从未读开始，历史记录用 `--all`。每次核对 `expired`。任务上下文只附带最多 20 条未读消息。
- 收件箱跟随工作流，重新绑定会话后用原工作流 ID 读取。上级任务失效后新汇报发给总 Agent。代报上级失效时由总 Agent 重新委派。转派时核对最新 `delegation.id`，在委派命令加 `--replace "$delegationId"`，可同时加 `--summary "$summary" --next "$next"`。执行中的手动或监听任务先由当前持有人用 `task handoff` 交接。阻塞任务先处理阻塞并解除。旧租约失效后停止提交。独立验收按节点验收策略执行，返工回到开发委派。

后台按工作流和收件人合并消息，每批最多 32 条。决策、冲突、[恢复和补测](session.md#恢复和补测)、阻塞、连续验收失败、技术中断、需要接手的子图和整树完成会触发协调。已自动接续父级集成时，子图完成通知留在收件箱。协调回执与人工确认分别记录，完整记录可查触发运行的 `coordinated` 事件。在线登记、重试和接管操作见[在线协调与离线恢复](swarm.md#在线协调与离线恢复)。

自定义协调 CLI 需要配置 `resumeArgs`，环境变量 `DEVFLOW_PHASE=coordinate`。JSON 输入包含 `protocol`、`context`、`sessionId` 和 `takeover`。输出报告需带 `sessionId`、`summary` 及可选的 `replies`。使用 JSONL 时在 `type=result` 事件携带 `sessionId` 和 `report`。仅当原会话确实失效时返回 `{"type":"error","code":"session_not_found"}`。随后收到 `takeover=true` 时创建会话并返回新的可续接 ID。认证、网络及超时问题应按实际原因报错。

## 主动执行与转派

```sh
"$df" agent list
"$df" agent detect --provider claude
"$df" agent doctor
"$df" agent configure --provider claude --path "$claudePath" --timeout-seconds 3600 --enabled true --revision "$revision" --request-id "$configId" --dry-run
"$df" agent execute --run "$run" --provider claude --mode cli --session-policy smart
"$df" run logs --run "$run" --after 0
"$df" run sessions --run "$run"
"$df" run transfer --run "$run" --provider codex --mode listener
```

- 按目标选用命令。配置使用绝对可执行路径，内置 Agent 留空时自动查找。先核对预览再去掉 `--dry-run`。沿用调用进程的环境和本机登录。检测检查应用与 CLI 参数，账号、代理、可写范围和模型权限在执行时确认。
- Codex CLI 的开发、返工和隔离验收使用 `workspace-write`。按本次目录内的项目规范和锁文件恢复依赖，在隔离目录生成验收所需产物。项目组的「允许本项目组的隔离任务联网」默认关闭，用户授权后可通过 `agent configure --provider codex --task-network-access true --revision "$revision" --request-id "$configId"` 设置。验收提交时源码必须与快照一致。失败用 `summary` 描述阻塞环节和原因、`evidence` 记录执行依据、`next` 提供恢复条件。普通任务在 `run get` 的 `failureNotice` 查看失败通知，`taskNotice` 查看待验收等通知，`received` 表示绑定桌面总会话已签收。见[总会话通知](session.md#总会话通知)。
- `workflow run` 和 `run start` 可直接附带调度参数。省略全部参数时沿用普通队列。已排队的任务使用 `agent execute`，默认启动独立后台进程，`--foreground` 等待 CLI 结束。查询 `run get` 中的 `execution` 和 `status`。调度与转派按当前运行状态执行，遇到中断先核对结果。
- `--mode smart` 在普通模式优先匹配空闲监听器，其次调用可用 CLI，最后转为手动接手并记录原因。Swarm 按[代理来源策略](#代理来源策略)选择。`cli` 需要该开发平台恰好绑定一个工程。`listener` 等待匹配的常驻监听器。`manual` 通过 `task claim` 接手。执行 Agent 可选 `codex`、`claude`、`antigravity` 或 `custom`，省略时按节点与平台设置。
- `--session-policy smart` 优先续接返工会话或同端、同 Agent、同目录的连续上游。`upstream` 尝试续接唯一上游。`new` 建立独立会话，转派时保留本次交接摘要和下一步。`context` 用任务摘要交接。`fixed` 限单平台，需提供 `--session-id`。Codex、Claude Code、Antigravity 及配置了 `resumeArgs` 的自定义 CLI 可续接原生会话。使用固定会话接手时，`task claim` 或 `agent next` 需传入匹配的原生标识。手动和监听模式由接收者核对会话建议。
- 转派适用于排队中、已过期或监听器尚未交付的运行。正在执行的手动或监听任务须由持有者附带 `--attempt`、`--generation`、`--summary` 和 `--next` 原子交接。CLI 执行中可用 `run cancel` 停止进程，检查已有改动后再重试。
- 自定义适配器默认从标准输入接收 UTF-8 任务说明，在标准输出写一行 JSON，如 `{"reportVersion":1,"status":"completed","summary":"完成分页","files":[{"path":"List.kt","lines":"12-18"}],"evidence":["分页单测通过"]}`。普通任务在提交有效报告后进入待验收。启用节点验收策略时按 [逐项验收与返工](acceptance.md) 处理阶段、证据与后续调度。

## 自定义 Agent 协议

在「项目组配置 → Agent 管理 → 自定义 Agent」填写可执行文件绝对路径和超时秒数。将下列对象放入「输入输出与会话配置」，或用 CLI 的 `--adapter` 读取同一份 JSON 文件。项目组配置中的位置是 `agents.custom.adapter`。省略该字段沿用旧协议，传入内容为 `null` 的文件可以重置。

```json
{
  "args": ["run"],
  "envFrom": {"API_KEY": "MY_AGENT_KEY"},
  "input": "json",
  "output": "jsonl",
  "resumeArgs": ["--resume", "{sessionId}"],
  "successCodes": [0]
}
```

```sh
"$df" agent configure --provider custom --path "$executable" --adapter "$adapterFile" --timeout-seconds 1800 --revision "$revision" --request-id "$configId" --dry-run
"$df" agent detect --provider custom
```

预览通过后去掉 `--dry-run` 提交，再检测能力。参数按数组元素逐项传给进程。用 `envFrom` 将宿主环境变量映射到子进程，示例从 `MY_AGENT_KEY` 读取值作为 `API_KEY`。密钥保存在宿主环境，参数及设置中只填写公开信息。子进程的工作目录由任务绑定或隔离工作区决定。

- `input` 默认为 `prompt`。选择 `json` 时标准输入为一个 UTF-8 JSON 对象，包含 `run`、`phase`、`sessionId`、`assignment`、`protocol`、`input` 和 `context`。开发目录取自 `input.context.development.bindings`。报告使用 `context.reportProtocol` 的当前版本、提交规则与示例，新会话也能读取。
- `output` 默认为 `report`，返回一行完整报告，可在顶层附加 `sessionId`。选择 `jsonl` 时每行一个 JSON 事件，诊断信息写入标准错误。可选事件为 `session` 和 `progress`，最后必须有且仅有一个带 `report` 对象的 `result`。`error`、缺少报告、重复结束事件、超时和异常退出都会使执行失败。
- 续接时在常规参数后追加 `resumeArgs`，将 `{sessionId}` 换成会话 ID，适配器须返回同一 ID。智能续接还会校验可执行文件路径、适配器设置与工程目录。ID 以字母或数字开头，最长 128 个 ASCII 字符，可含短横线及下划线。
- `successCodes` 默认为 `[0]`，每个退出码取 0 至 255。进程退出码和任务报告必须同时通过校验。普通交付按原验收规则进入待验收，结构化验收遵循节点的 `checks` 约定。

```jsonl
{"type":"session","sessionId":"work-1"}
{"type":"progress","summary":"执行单测"}
{"type":"result","report":{"reportVersion":1,"status":"completed","summary":"修改构建目标","files":[{"path":"Makefile","lines":"2"}],"evidence":["构建目标检查通过",{"command":"make test","exitCode":0,"log":"build.log"}]}}
```

## 环境检查和原工作区恢复

- 同一节点在同平台每个 Git 仓库最多使用一棵执行工作树。交接、独立验收、试集成复验和返工沿用目录，各自重新领取。进入下一阶段前关停旧进程，等待新租约并重新读取 `workspace.bindings`。验收使用独立会话和本次快照。
- `worktreeMode=shared` 时，同一工作流、平台、仓库的共享节点依次领取。沿用最新集成基线和构建缓存，每项只报告自己新增的差异与证据。旧任务路径可能已交给下一项，按 `run context` 和归档查看。遇到 `workspaceError` 时核对快照、未跟踪文件、暂存区与额外提交，保护未归档修改，处理后用原请求 ID 重试领取。

- 创建 Git 工作树前按检出大小检查磁盘，`minFreeMb` 为检出后预留的空间，隔离工作树默认 2048 MiB。空间不足时用 `"$df" --project "$project" git worktrees` 只读预览。省略 `--project` 可查看全部项目组。
- 核对 `items[].status`、`action`、`paths`、`bytes` 与 `reason`。用户授权手动清理后，用 `git worktrees --apply "$token"` 提交所选项的预览 token，可重复指定。目录变化后重新预览。失败任务的手动清理仅处理已识别的构建缓存。
- 项目组 `autoCleanWorktrees` 默认开启。直接下游全部验收、工作流完成或父任务集成通过后会触发后台清理。桌面端启动时和每 6 小时也会检查验收满 24 小时的工作区。根据 `workspace_removed`、`workspace_retained` 的 `reason` 和 `protection` 核对处理结果。
- 查看已回收的历史源码时，使用 `"$df" git restore-workspace --run "$run"`，按返回的 `roots` 读取独立副本。重复调用复用现有副本，自动清理开启时重建满 24 小时后可回收。实际开发和验收仍使用当前租约返回的工作目录。
- 项目组 `failedWorktreeRetentionDays` 为 0 到 365 的整数，默认 7 天，从最后一次失败起算，0 关闭到期回收。
- 失败任务全新重试成功入队后立即尝试回收旧工作区，保留天数为 0 时也生效。先清理可重建缓存，再移除干净的工作树。运行记录中的 `workspace_removed`、`workspace_retained` 分别记录已回收的目录和保留原因。对仍在使用、关联关键代码、含本地修改或 Git 校验失败的工作区遵循保护规则。恢复开发时以当前领取回执的路径为准。

- 用 `project get` 核对完整绑定。通过 `project update --input` 更新 `bindings` 时提交完整数组。每个工程可配置 `preparation` 准备说明、`requiredTools` 可执行文件名数组、`minFreeMb` 最低剩余 MiB、`dependencyPaths` 工程相对路径数组。Agent 核对实际命令和权限，按工程规范恢复依赖、构建及验收。
- 在 Git 工程配置仓库相对路径 `lockFile` 和 `toolchain` 版本标识。隔离 CLI 收到 `environment[].cacheDir` 时用项目包管理器的缓存选项复用该目录。工具路径、文件信息、工具链版本和锁文件内容参与隔离。遇到 `cacheWarning` 时用本次临时缓存。每个工作区独立安装依赖。
- `node update` 的 `taskNetwork` 支持 `inherit`、`allow`、`deny`。只适用于 Codex CLI 隔离任务。原会话遵循宿主权限。仅在用户授权后调整联网设置。
- `failureKind=environment` 表示环境阻塞，运行已结束。先看 `next`，修正环境。用户要求续作且 `canResumeWorkspace=true` 时用 `run retry --run "$run" --reuse-workspace --request-id "$retryId"`，核对新运行和租约、隔离目录、已有改动及依赖。普通 `run retry` 按新基线启动，优先使用可安全切换的现有目录。旧进程占用、基线变化及方案变化时先核对原因再决定下一步。

## 执行中断与日志

- 明确选择 `--mode cli` 时检查每条运行的 `status` 和 `dispatchError`。启动失败时查看 `run logs --run "$run" --after 0`，按事件序号继续读取。执行详情保存最近 128 批经过过滤的诊断输出。检查日志后再向他人转述。
- 同一数据库内，两个 Swarm 任务的全部可写目录都使用独立 Git Worktree 时可以同仓并行。其他任务遇到开发、公共工程目录重叠或共用 Git 工作区时，CLI 等待释放，监听器跳过占用项，手动领取返回 `busy`。同一原生会话仍按顺序执行。
- 恢复工作流时会重新调度中断的 `pending` 任务。桌面启动也会检查，运行中每 30 秒检查一次。用户要求恢复项目调度时可用 `"$df" --project "$group" agent recover`。该命令可能唤起 CLI，仅查询状态用 `run get`。已中断的执行先核对工程残留改动，再按用户授权重试。

## 会话与任务交接

`run context` 返回任务摘要、`upstream` 已验收结果、`handoff`、`sessions` 历史与当前状态对应的 `prompt`。交接前持有者先执行 `task handoff`，接收方读取最新状态并领取。已有人持有有效租约时，新会话仅查看。历史会话的 ID 与当前领取凭据独立。

```sh
"$df" run context --run "$run" --json
"$df" run open --run "$run" --target resume --sequence "$sequence" --dry-run
"$df" run open --run "$run" --target codex --dry-run
"$df" run open --run "$run" --target antigravity --dry-run
"$df" run open --run "$run" --target claude --dry-run
```

用户要求打开对应应用时，按需选择一条命令去掉 `--dry-run`。默认 `resume` 用最近一条记录打开本地 Codex 或 Claude Code 原会话。可用 `sessions[].sequence` 指定历史记录。Claude 需本机安装 Claude Desktop、CLI 支持 `--desktop --resume` 且当前账号有权限。新开 Claude 时复制并粘贴 `run context` 中的指令。Codex 和 Antigravity 可预填新对话。CLI 续接使用对应记录的 `cwd` 和 `resumeCommand`。Antigravity 桌面会话可在其 CLI 中用 `/resume` 选择并导入副本。

手动领取和监听器首次交付支持 `--provider codex|claude|antigravity`、`--session-id`、`--session-source cli|desktop`、`--cwd`、`--summary` 和 `--log-path`。已领取时用当前租约补录。仅登记来自实际会话的标识。未提供会话 ID 时，日志读取前 1 MiB，识别 Codex JSONL 的 `thread.started` 事件中的 `thread_id`、Claude Code 的 `session_id`，或 Antigravity JSON 和流式输出中的 `conversation_id`、`result.conversation_id`。数据库记录日志路径与会话元数据。源日志由调用者保管。

```sh
"$df" task session --attempt "$attempt" --generation "$generation" --provider codex --log-path "$log" --cwd "$repo" --summary "$summary" --request-id "$sessionRequest"
```

## 进度、阻塞和恢复

```sh
"$df" task progress --attempt "$attempt" --generation "$generation" --note "$summary" --percent 60 --request-id "$progressId"
"$df" task block --attempt "$attempt" --generation "$generation" --reason "$reason" --request-id "$blockId"
"$df" run list --status blocked
"$df" task unblock --run "$run" --note "$resolution" --request-id "$unblockId"
"$df" workflow pause --id "$workflow" --reason "$reason" --request-id "$pauseId"
"$df" workflow resume --id "$workflow" --request-id "$resumeId"
```

`progress` 可选填 0 至 100 的整数百分比，续租使用独立的 `task heartbeat`。`block` 释放租约并保留运行，立即停止该次执行。`unblock` 用于已解决外部依赖的阻塞运行，解除后重新领取并读取最新进度及事件。

`pause` 暂停新建、领取和后续调度。已有有效租约可继续续租、提交，待验收任务可继续验收。`resume` 恢复领取，对暂停期间通过验收的工作流任务重新核验下游配置。检查 `resumed` 中的 `next` 或 `pausedReason`。工作流暂停与单项阻塞独立。

## 返工、监听与报告

```sh
"$df" run retry --run "$run" --revision "$projectRevision" --instruction "$instruction" --request-id "$retryId"
"$df" run watch --run "$run" --after "$sequence" --timeout 30
"$df" run watch --run "$run" --until review --timeout 60
"$df" run report --run "$run"
"$df" run report --run "$run" --output "$reportFile"
```

- `retry` 支持退回、失败或取消的运行，继承平台、方案、输入来源、执行范围和退回或失败说明。可选填当前工程修订号和补充指令。新运行含 `retryOf`，原结果可追溯。目标已更新时先查最新运行或重新启动。
- `watch` 默认等待下一次事件，`--after` 从指定序号后读取，`--until` 可指定目标状态。读取 `status`、`matched`、`terminal`、`timedOut` 和 `events`，后续用返回的 `sequence` 续读。超时单位为秒，默认 60，0 表示立即查询。
- `report` 默认向终端输出 Markdown，`--json` 返回包含 `markdown` 的 JSON。`--output` 写入新文件。报告包含执行者、验收规则、改动、证据、关联文件、结论与事件。

## 关联已验收的源文件

```sh
"$df" task link-code --run "$run" --root "$root" --revision "$projectRevision" --request-id "$linkId" --dry-run
"$df" task link-code --run "$run" --root "$root" --revision "$projectRevision" --request-id "$linkId"
```

先用 `run get` 读取当前 `projectRevision`。仅关联当前生效方案在该平台最近通过验收的运行。优先使用实际代码根目录，可重复传入 `--root`。省略时从冻结的开发端和公共工程目录定位，未绑定时使用当前目录。

普通文件按内容识别，支持最大 8 MiB 的 UTF-8 文本，含 UTF-8 BOM、无后缀文件、隐藏文件与自定义后缀。二进制和异常控制字符会跳过。Git 应用时自动保存快照与改动行，删除文件保存删除前的快照，查看 `review.git[].files[].linkSkipped` 可了解文本跳过原因。普通目录使用上面的命令和 Agent 报告中的行号。桌面端对未知类型、可执行文件及带脚本解释器声明的文本使用内置预览。

按 `result.files` 核对 `linked`、`skipped`、源文件与新旧行号，确认文件内容匹配验收结果后提交。已删除、路径越界、类型不支持或匹配多个工程的文件列入 `skipped`。提交后可通过 `run get` 的 `codeLinks`、桌面端关键代码或报告查看当前文件软链接、只读快照与关键行。

## Git 应用与回退

人工领取和监听接手使用 `workspace.bindings`，Runner 自动切换到相应目录。同一平台多个 Git 仓库按仓库分别保存，工作区内仅修改开发、公共角色的目录。验收前核对 `run get` 返回的 `result.git` 和 `result.files`。`task review --accept --dry-run` 给出试集成结果，差异预览最多 128 KB。需要时在仓库内运行 `git diff "$old" "$new"` 查看完整差异。

开发与返工的交付报告可包含 `"commitMessage":"feat(notes): 支持按标签筛选笔记"`，以实际项目约定为准。按验收时的 `--commit-message`、开发报告的 `commitMessage`、平台和任务名依次取值。同一任务的各目标仓库共用说明，各自使用仓库配置的作者和提交者。身份缺失时核对该仓库的 `git config user.name` 和 `git config user.email`，使用用户确认的身份补齐后重新验收。

验收后按仓库核对 `review.git[].snapshot` 与 `result.git[].commit`。正式提交号以验收回执中的 `new` 为准，`old` 与 `new` 相同表示没有新增提交。历史记录缺少 `snapshot` 时，通过同一运行的 `result.git` 查阅原始快照。

- `git[].stage.reference` 是 DevFlow 管理的父级临时引用。由验收命令推进，`branch` 表示最终目标。根任务通过时应用到本地目标分支，需检出该分支并保持工作区干净。子方案回退也按预览中的集成目标执行，随后逐级复验父任务。
- 父任务领取时，`workspace.repositories[].incoming` 记录本次导入子图的 `base`、`tip` 和 `reference`。在隔离工作区检查 `git status`，核对 `conflicts` 列出的路径，逐文件解决并用 `git add -- <路径>` 或 `git rm -- <路径>` 标记，验证结果后再提交任务。
- 并行分支先后通过会改变集成基线。自动验收的 Swarm 任务按[集成复验](acceptance.md#集成复验)再次派发独立验收。手动验收预览出现 `recheck=true` 时检出预览中的 `new` 到独立临时目录复验，通过后给验收命令追加 `--verified-head` 和该仓 `old`。试集成出现冲突时记录具体文件，按验收授权退回并用 `run retry` 从新基线重新适配。旧实现可通过原运行的 `result.git[].patch` 和 `commit` 核对。

用户要求回退时，先读取 `workflow get`，核对开发端、当前方案、历史方案 ID 及项目修订号。每次只处理一个节点的一个平台，填写实际决策原因。

```sh
"$df" plan rollback --workflow "$workflow" --node "$node" --platform ohos --plan "$plan" --revision "$revision" --note "$note" --request-id "$id" --dry-run
"$df" git status --json
```

核对 `git` 各仓库的目标分支、原提交、恢复提交、文件差异以及 `verifyNodes`、`staleRuns`。按验收项检查恢复结果。仅预览时到此为止。用户授权实际回退后，去掉 `--dry-run`，按预览顺序为每仓附加 `--expected-head` 与 `old` 完整提交号。回退会新增本地恢复提交，保留其他任务的独立变更。缺少历史、历史不连续或出现冲突时停止并报告原因。

`git status` 返回最近的本地应用与回退记录。若 `phase=pending`，核对每仓 `old`、`new`、`current` 和 `issue`。全部已应用时重开数据库会自动补记，全部仍在原提交时用原命令重试。部分应用时按原授权范围调用 `"$df" git resume --request-id "$id"`。遇到其他提交或本地修改时先核对用户工作区。

## 权限协助申请

在工作流设置中绑定桌面总 Agent。子工作流可沿用上级绑定。默认由总 Agent 审批当前阶段协助，成功回传证据后自动续作。审批人可改为用户或关闭协助。用户明确授权后可用 `workflow update --id "$workflow" --revision "$revision" --request-id "$id" --assistance '{"reviewer":"main","scope":"stage","autoResume":true,"remember":false,"allowNetwork":false,"allowDeviceTests":false,"backgroundNetwork":[],"foregroundNetwork":[]}'` 设置完整策略。可用范围为 `background`、`action`、`stage`、`task`，审批人为 `main`、`user`、`off`。`remember` 限同一租约。用户在审批时可额外选择工作流记忆，成功提交后匹配原会话、宿主、策略、平台、开发阶段、原目录、操作、参数、能力、联网用途和预期产物。独立验收和上传发布逐次处理。节点禁网优先。单次后台联网授权覆盖下一个完整隔离 Codex 进程，包含外网访问。仅用户明确授权后才可在策略中设置 `"backgroundNetwork":["local","dependencies"]`，按需保留实际授权的用途。`allowNetwork` 用于外网和未分类申请。前台用途单独配置。用户明确授权后可单独开启 `allowDeviceTests`，允许总 Agent 审批设备测试所需的前台本机通信。`canConfirmNetwork` 仅表示用户可直接裁定当次完整联网，`mainCanNetwork` 表示策略允许总 Agent 核准。

在策略中可加 `"verificationSession":{"provider":"codex","source":"desktop","sessionId":"原会话 ID","cwd":"/原会话工作目录"}` 指定独立验收协助会话。核对其未参与开发且与总会话和后台执行者不同。受管 CLI 的验收协助遇到会话冲突时，桌面用户可为本次申请另选独立会话。

托管的 CLI Agent 遇到真实权限阻塞后先停止临时进程，保留工作区，按 Runner 提示返回以下结构。根据实际情况填写，省略目录时选取第一个开发或公共目录。申请只列当前受阻的能力。先单独处理缓存、构建或依赖下载，再按实际需要申请设备或图形界面访问。申请不包含凭据、私钥、登录配置或完整环境变量。

```json
{
  "status": "permission_request",
  "permission": {
    "operation": "browser_test",
    "reason": "Chromium 启动时出现 MachPortRendezvousServer Permission denied",
    "checkpoint": "已构建，剩余首屏浏览器验证和证据归档",
    "workingDirectory": "/本次隔离工作区/web",
    "command": ["node", "scripts/test.mjs"],
    "capabilities": ["browser_launch"],
    "expectedArtifacts": ["测试报告"]
  }
}
```

- 设备测试用 `operation=device_test` 和 `device_access`，需要本机通信时附上 `network` 和 `networkScope=local`。将依赖下载、编译等可独立完成的步骤另行申请。
- 联网时填写 `"capabilities":["network"]` 和 `networkScope`。本机端口或回环通信用 `local`，恢复依赖用 `dependencies` 和 `operation=dependency_install`，访问外网用 `external`，上传发布用 `upload`。仅前三项可由用户配置到 `foregroundNetwork`。下载受阻时提供实际可用于下载的参数数组，核对离线选项。保留真实的错误证据、目录和检查点。
- 申请和回执可引用本次任务已登记的依赖缓存目录。遇到 `assistanceCorrection` 时只补正申请，禁止重复执行命令，无法补正则报告原因。支持原生续接且身份已核实的会话最多补正两次。
- 托管任务由 Runner 保存检查点、保持租约和工作区、通知绑定会话。初始等待 30 分钟，前台领取后可用心跳续期。收到 `assistanceResults` 后核对实际修改、证据及剩余步骤，最后按原任务协议提交。单个任务进程组最多协助八轮。缺少绑定、被拒绝、超时或前台失败时核对 `run context` 的 `checkpoint` 和运行记录。
- 等待协助期间后台进程中断，可通过桌面恢复调度或 `agent recover` 核对。仅在租约、申请时限、执行代次、目录与缓存仍有效时接续原等待。若续作已开始，先核对实际产物和运行记录。普通工作流开发失败后，用户明确指定总会话接手可用 `run retry --run "$run" --main-session "$thread" --revision "$projectRevision" --request-id "$retryId"`，核对绑定与原工作区后按需添加 `--reuse-workspace`。
- 原生会话、监听器或手动执行者使用 `task assist --run "$run" --attempt "$attempt" --generation "$generation" --request-id "$id" --input "$permissionFile"`。文件中只写上例的 `permission` 对象。申请后暂停写入并继续续租。用 `permission inspect --request-id "$id"` 核对，状态为 `superseded` 时改查 `result.requestId`。协助完成并确认租约有效后再继续。拒绝或过期时按环境受阻报告收尾。每次新请求使用新 ID。
- 总会话按[权限审批与前台协助](session.md#权限审批与前台协助)操作。前台参与开发时另选会话独立验收。整项接管后原执行者立即停止，接管者获得新租约并沿用当前工作区。
