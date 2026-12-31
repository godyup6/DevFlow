# DevFlow 编排命令

`df` 是 SKILL.md 中的 CLI 路径。指定项目组时，在下文所有命令的 `"$df"` 后加 `--project "$group"`。用 `"$df" workflow list --json` 读取工程 `revision`。数据库为空时为 0，首次创建时自动初始化「我的项目」。各次写操作都要带 `--revision "$revision" --request-id "$id"`。预览和提交使用相同参数、文件内容及请求 ID，提交时去掉 `--dry-run`。下一次修改使用上次写入返回的 `revision` 和新的请求 ID。

## 子工作流

新建多层任务时，可在 `workflow generate`、`workflow validate --input`、`subflow create --input`、`swarm it --input` 或 `swarm split --input` 的任意已配置节点填写 `subflow`。它和所属工作流采用相同的 `nodes`、`edges` 格式，挂在该节点的初始方案上。子图可继续嵌套。省略名称时由父节点和方案生成。每张图的节点 key 独立解析。跨图的先后关系通过父节点表达。根图的 `maxSubflowDepth` 默认允许向下 3 层，最多 10 层。

预览时检查 `subflows[]` 中的 `parent`、`workflow`、`nodeIds`、节点、依赖和 `validation`。`validation.incompleteSubflows` 可定位配置缺失的子图。相同请求 ID 下预览和提交生成相同的工作流、节点和初始方案 ID。自动启动时，`wouldQueue` 和 `runs` 的 `children` 递归列出本批派发的任务。多个平台等待同一张子图时只列一次。示例见 [Swarm 任务图](swarm.md#2-由你生成可交付的任务图)。

`workflow list` 列出使用中的根工作流，`--all` 包含已归档和子工作流。子工作流的 `parent` 由三个稳定 ID 组成，分别为 `workflow`、`node`、`plan`。先读取父工作流的 `nodes[].plans[].id` 和 `live`，确认当前开发端使用的方案。

```sh
"$df" workflow tree --id "$workflow" --json
"$df" subflow list --workflow "$workflow" --node "$node" --plan "$plan" --json
"$df" subflow create --workflow "$workflow" --node "$node" --plan "$plan" --input "$file" --revision "$revision" --request-id "$id" --dry-run
```

每个方案可绑定一张子画布。省略 `--input` 创建空白子工作流，名称可用 `--name` 指定。输入文件沿用下方一次生成的格式，支持直接传入 `nodes` 和 `edges`。默认继承父任务的类型、执行模式、角色、目录范围和 Skill。子任务可以缩小开发范围。根工作流支持 `workflow update --id "$workflow" --max-subflow-depth 3`，按常规写入要求提供修订号和请求 ID。

正式创建后回执的 `workflow` 即子工作流 ID，可用于独立编排、绑定总 Agent、运行和查询。运行前核对父任务上游与 `workflow status`。普通模式下从子图启动需要的任务，Git 子任务验收通过时应用到本地目标分支。父级集成验收前核对 `run context` 的 `subflow.tasks` 中的运行 ID、摘要、文件和改动行。子任务上下文的 `ancestors` 按从近到远排列。父级快照会包含子工作流，恢复时新增加的分支单独归档。整树归档和恢复从根工作流操作。

### 工作树策略

父 Agent 或子工作流负责人在创建图、生成 `subflow`、`swarm it` 或 `swarm split` 时，核对仓库、基线、文件范围、工具链和并行需要，给每一层图选择 `worktreeMode`。同仓测试矩阵、逐页验证、共用构建依赖的小修复采用 `shared`。要求同时开发、互相独立的环境或职责各自使用 `isolated`。省略图级字段默认 `isolated`。节点默认沿用本图，允许单独覆盖，`UpdateNode` 传 `"worktreeMode":"inherit"` 可恢复继承。

```json
{"worktreeMode":"shared","nodes":[
  {"key":"list","name":"列表场景","solution":"复验列表","checks":["列表回归通过"]},
  {"key":"detail","name":"详情场景","solution":"复验详情","checks":["详情回归通过"]},
  {"key":"fixture","name":"独立数据准备","solution":"生成测试数据","worktreeMode":"isolated","checks":["数据校验通过"]},
  {"key":"finish","name":"汇总验收","solution":"汇总实际证据并复核","dependsOn":["list","detail","fixture"],"checks":["全部场景通过"]}
]}
```

已有图先用 `workflow status` 对比图级策略、节点覆盖和已入队任务。预览修改，核对 `changes`、`staleRuns` 与 `affectedResults` 后去掉 `--dry-run` 同参数提交。父任务持协调凭据时也可用 `swarm amend` 的 `UpdateNode` 修改直属子任务。新策略从后续入队起生效。

```sh
"$df" --project "$group" workflow update --id "$child" --worktree-mode shared --revision "$revision" --request-id "$id" --dry-run --json
```

### 子工作流收尾规范

建议每层子图有一个负责汇总验收与交付的末项。以用户要求和当前划分规则为准，局部编辑只处理指定范围。

1. 保留并行关系。找出各分支没有下游的任务，优先把已有最终联调或验收任务用作收尾，单任务子图可由该任务兼任。新增时把各末项的同图 key 填入 `dependsOn`。复用时仅补齐缺少的依赖，避免自连、重复连线和环路。
2. 预览时确认每个分支都能沿依赖到达收尾任务。多端任务按实际开发目标检查覆盖情况。Swarm 自主拆分时收尾任务计入每图 10 项上限。
3. 各任务按原流程提交证据，阻塞、冲突和决策立即上报。收尾任务执行具体联调检查，汇总各分支的产物、证据、风险和遗留事项。缺少必要证据时注明缺口，按实际结果提交。子图全部通过后，由 DevFlow 将结果交给父任务做集成验收，避免逐项发送整图完成消息。

例如，同一子图中的 `encode` 和 `download` 两个独立分支可以这样汇合。

```json
{"key":"finish","name":"汇总验收与交付","dependsOn":["encode","download"],"solution":"下载 CSV 并回读，比对输入，汇总两个分支的测试证据与剩余风险","checks":["带逗号和引号的字段回读一致","交付报告列出两个分支的验收证据"]}
```

## 总 Agent 会话

创建工作流时，如果环境中能唯一识别 `CODEX_THREAD_ID` 或 `CLAUDE_CODE_SESSION_ID`，CLI 会自动登记创建会话。若需明确来源，创建命令和 `workflow agent bind` 均支持 `--provider`、`--session-id`、`--cwd`、`--session-source cli|desktop`。也可用 `--log-path` 读取本机原生日志中的会话 ID。创建时加 `--no-bind` 可跳过绑定。预览、提交、重试需保持相同的会话和目录参数。

```sh
"$df" workflow agent get --id "$workflow"
"$df" workflow agent bind --id "$workflow" --provider "$provider" --session-id "$sessionId" --session-source "$source" --cwd "$directory" --revision "$revision" --request-id "$id" --dry-run
"$df" workflow agent unbind --id "$workflow" --revision "$revision" --request-id "$id" --dry-run
```

总 Agent 用于续接编排会话。工作流的任务执行者仍由节点、方案及项目组配置指定。更换和解绑是独立写操作，分别使用最新修订号和各自的请求 ID。

## 一次生成

以下示例为虚构应用「纸月笔记」设计列表和网格两种布局，可保存为 UTF-8 JSON。按实际工程替换内容，`file` 指向此文件。

```json
{
  "name": "纸月笔记改版",
  "categoryId": "business",
  "mode": "manual",
  "platforms": ["android", "ios", "ohos"],
  "roles": ["仅参考", "仅参考", "开发"],
  "nodes": [
    {
      "key": "fields",
      "name": "定义笔记字段",
      "icon": "FileSearch",
      "solution": "统一标题、摘要和修改时间的格式，记录空摘要的处理规则。",
      "checks": ["字段说明覆盖空摘要和同名笔记"]
    },
    {
      "key": "notes",
      "name": "笔记列表",
      "goal": "用户可以按最近编辑时间查看笔记，打开并编辑内容。",
      "requirements": "列表和网格使用相同的排序规则，置顶笔记排在前面。",
      "materials": ["上游任务产出的笔记字段说明"],
      "icon": "LayoutGrid",
      "agent": "Codex",
      "solution": "按最近编辑时间排列笔记，每项显示标题和摘要。",
      "dependsOn": ["fields"],
      "checks": ["编译检查", "核对置顶顺序", "取消编辑后保留原文"],
      "plans": [
        {"title": "双列网格", "description": "每行两张笔记卡片，窄窗口切换为单列。", "targets": ["ohos"]}
      ]
    },
    {
      "key": "verify",
      "name": "联调验收",
      "icon": "FlaskConical",
      "solution": "保存一条笔记，取消另一条的编辑，然后重启应用。",
      "dependsOn": ["notes"],
      "checks": ["重启后核对笔记内容及排序并记录截图"]
    }
  ]
}
```

```sh
"$df" workflow validate --input "$file"
"$df" workflow generate --input "$file" --revision "$revision" --request-id "$id" --dry-run
"$df" workflow generate --input "$file" --revision "$revision" --request-id "$id"
```

- `categoryId` 使用 `project get` 的 `group.config.workflowCategories` 中的 ID 或 `ungrouped`。示例中的 `business` 仅在该组别仍存在时适用。新根工作流默认首组，空列表时为未分组。子工作流默认沿用父级的组别与独立规则。兼容旧参数 `type`，与 `categoryId` 二选一。
- `splitRule` 可单独设置任务划分规则，留空恢复沿用组别。CLI 对应 `--category` 和 `--split-rule`。已有工作流以 `workflow get` 的 `planning.id`、`planning.name`、`planning.rule` 为准。配置组别见[一键配置组别](categories.md)。
- `mode` 取 `manual`、`semi` 或 `auto`。`roles` 按 `platforms` 的目标 ID 顺序取「开发」「仅参考」「跳过」，至少一个开发端。缺省为手动模式，目标和角色沿用 `project get` 返回的 `group.config.platforms` 和 `group.roles`。若新建时显式指定了与项目组不同的目标列表，省略角色时全部参与开发。`workflow get` 中模式以从 0 开始的序号存储。
- 每个节点的 `key` 在所属工作流内唯一。`dependsOn` 填同图上游 key，也可在同图用 `"edges":[["fields","notes"]]` 指定依赖。每条边只声明一次。可以先引用后定义，循环、悬空和重复依赖会使整次操作失败。
- `{"key":"pending"}` 创建空白任务。具有名称、实现方案和至少一项验收规则时自动初始化方案 A。节点创建时继承 `group.config.defaultAgent` 和 `checks`。显式指定 `agent` 可覆盖工程设置及默认值。`checks` 支持自定义文本。`icon` 可用 FileSearch、Image、Share2、MessageSquareText、FlaskConical、Layers、Box、Database、Code2、Heart、LayoutGrid、Workflow。
- `goal` 说明要达成的结果，留空时使用节点名称。`requirements` 保存需求说明和边界，`materials` 是参考资料文本数组，可填文档、路径、链接或说明。所有方案共用这三项、开发范围和验收规则。初始 `solution` 与后续方案 `description` 记录各自的实现。资料仅引用已有内容。
- 节点默认继承工作流角色。用 `"targetRoles":{"web":"开发","android":"仅参考","shared":"跳过"}` 自定义当前节点。普通目标须在工作流的 `platforms` 中，至少一个为「开发」。自定义时省略的目标按「跳过」处理，追加平台也遵循此规则。`shared` 可随开发对象参与写入、仅参考或跳过。更新时省略字段保留原值，传 `{"targetRoles":{}}` 恢复继承并清除目录限制。
- 同一目标绑定多个工程时，可在节点中增加 `"targetDirectories":{"web":["/work/web-app"]}`，取值为当前项目组对应目标下已绑定的完整 `directory`。有目录限制时仅选择列出的目录，缺失绑定会阻止运行。传 `{"targetDirectories":{}}` 恢复使用各参与目标的全部绑定。
- `plans` 中的每项是平行候选方案。`targets` 填写该节点角色为「开发」的目标 ID，缺省为该节点的全部开发端。候选方案按节点验收策略分平台生效。
- 使用提交回执的 `workflow` 和 `nodeIds` 获取真实 ID。`workflow validate --input` 返回的 ID 仅供本次诊断。`workflow get --id "$workflow"` 可查 `workflow.nodes[].plans[].id` 及各端 `live`。

## 局部修改

以下命令独立使用。`file` 指向该命令所需的 JSON，`node`、`plan`、`from`、`to` 使用实际 ID。每次写入先加 `--dry-run` 核对变化。

```sh
"$df" workflow create --name "网络层改造" --category technical --platforms web,api --roles "开发,仅参考" --revision "$revision" --request-id "$id"
"$df" workflow update --id "$workflow" --name "网络层升级" --mode semi --revision "$revision" --request-id "$id"
"$df" workflow archive --id "$workflow" --revision "$revision" --request-id "$id"
"$df" workflow restore --id "$workflow" --name "恢复后的名称" --revision "$revision" --request-id "$id"
"$df" workflow snapshot --id "$workflow" --name "调整前" --revision "$revision" --request-id "$id"
"$df" workflow restore-snapshot --id "$workflow" --snapshot "$snapshot" --revision "$revision" --request-id "$id"
"$df" node create --workflow "$workflow" --revision "$revision" --request-id "$id"
"$df" node create --workflow "$workflow" --input "$file" --revision "$revision" --request-id "$id"
"$df" node update --workflow "$workflow" --node "$node" --input "$file" --revision "$revision" --request-id "$id"
"$df" node delete --workflow "$workflow" --node "$node" --revision "$revision" --request-id "$id"
"$df" edge connect --workflow "$workflow" --from "$from" --to "$to" --revision "$revision" --request-id "$id"
"$df" edge disconnect --workflow "$workflow" --from "$from" --to "$to" --revision "$revision" --request-id "$id"
"$df" plan create --workflow "$workflow" --node "$node" --input "$file" --revision "$revision" --request-id "$id"
"$df" plan update --workflow "$workflow" --node "$node" --plan "$plan" --input "$file" --revision "$revision" --request-id "$id"
```

- 在已有任务的工作流里追加目标时，`workflow update --platforms web,api,worker` 需包含所有原 ID 并保留原顺序。新目标沿用首个开发目标的生效方案，已配置节点从待执行开始。停用目标可将其角色设为「跳过」。变更后检查回执中的 `staleRuns`。
- 用 `workflow list --all` 查归档 ID。恢复时可省略 `--name` 沿用原名，重名时指定新名称。
- 快照 ID 来自保存回执的 `snapshot` 或 `workflow get` 中的 `workflow.snapshots[].id`。恢复会先备份当前草稿，保留当前发布编号。若快照中的名称已被占用，沿用当前名称。涉及已生效 Git 版本变化时，使用方案回退操作。
- 桌面选中、编组、布局、面板和主题的改变独立保存。业务写入继续使用 `workflow list` 返回的 `revision`。收到 `conflict` 时先重读草稿并核对差异。
- `node create` 省略输入创建空白节点。传文件时沿用上面的节点对象，去掉 `key`，`dependsOn` 使用真实上游 ID。
- `node update` 仅填要改的 `name`、`goal`、`requirements`、`materials`、`icon`、`agent`、`checks`。也可指定 `targetRoles`、`targetDirectories`、`skills` 与 `acceptance`，详见 [逐项验收与返工](acceptance.md)。`checks`、`materials` 整组替换。传空字符串清除目标或说明，传 `[]` 清除资料。待配置节点可以用 `{"name":"协议层","solution":"统一错误码映射"}` 补全。删除节点同时移除相连的边，历史执行继续可查。
- `plan create` 输入如 `{"title":"双列网格","description":"每行两张笔记卡片","targets":["ohos"],"note":"保留置顶顺序"}`。可指定 `agent` 和来源方案 ID `base`。多个目标端的生效方案不同需要明确 `base`。
- `plan update` 示例为 `{"description":"按可用宽度显示一到两列","note":"窄窗口显示单列"}`。可改标题、描述、备注、Agent，修改生效方案会影响共享它的平台。仅未生效候选方案可改目标端。需要保留当前实现并试验新方案时使用 `plan create`。

## 方案图示

读取 `workflow get`，按 `live` 确认用户所指平台的方案 ID。将图示写入 `plan update --input` 的 JSON 文件。创建节点时在 `solution` 同级提供 `diagram` 即可为初始方案绘图，`plan create` 也支持该字段。先用 `--dry-run` 核对方案与 `staleRuns`，提交后重新读取工作流。

```json
{
  "diagram": {
    "kind": "class",
    "title": "订单提交",
    "nodes": [
      {"id":"api","label":"OrderService","members":["+ submit(order)","- repo: OrderRepository"]},
      {"id":"repo","label":"OrderRepository","members":["+ save(order)"]}
    ],
    "edges": [{"from":"api","to":"repo","label":"写入"}]
  }
}
```

- `kind` 选 `class` 类图、`architecture` 架构图、`flow` 流程图或 `other` 关系图。架构图按模块列出职责，类图用 `members` 列出关键字段和方法。`edges` 按调用或依赖方向引用本图节点，`label` 标注关系。
- 每个方案展示一张图示，提交 `diagram` 会替换原图片或图示。标题最多 100 字。
- 每图 1 至 40 个节点，最多 80 条边。节点 ID 由英文字母、数字、下划线、短横线组成，图内唯一，最长 64 字符。节点名称最多 100 字，成员最多 24 项，每项 160 字以内，关系名最多 64 字。
- 桌面端直接绘制图示，可在预览窗口导出 SVG。执行任务时从 `input.context.plan.diagram` 读取本次冻结的方案图示。

## 检查结果

```sh
"$df" workflow validate --id "$workflow"
"$df" workflow diff --request-id "$id"
"$df" workflow diff --id "$workflow"
"$df" workflow diff --id "$workflow" --version "$version"
```

`validation.complete` 表示配置完整，`publishable` 表示至少有一个可发布节点。`unconfigured`、`blocked` 和 `unconfiguredPlans` 分别列出待配置节点、被其阻塞的下游和未完成配置的方案。核对 `issues` 和 `includedNodes` 后再按用户要求发布。结构错误返回非零退出码，允许暂存的未完成项通过报告反馈。

`changes` 按工作流配置、节点、连线和方案列出变化。写入前用 `--dry-run` 核对 `staleRuns` 中将失效的在途运行，以及 `affectedResults` 中需要复验的任务、平台和原运行 ID。`removed: true` 表示已移出开发范围。`--request-id` 查询已提交操作的原始回执。`--id` 将草稿与最新实际发布版比较，可加 `--version` 指定发布编号。首次发布前以空白为基准。
