# DevFlow 项目组与开发平台

`df` 是 [Skill 入口](../SKILL.md) 中的 CLI 路径。用户指定数据库时，所有命令在 `"$df"` 后加 `--db "$db"`。`project scan` 直接扫描本地目录，可独立使用。

## 自动识别与绑定

1. 在用户的开发工作目录运行 `project scan`。当前目录是源码子目录时，读取返回的 `repositories[].root`，在用户指定的项目范围内补扫所属 Git 根目录。多仓工程可以重复传 `--root`，目录含空格时加引号。核对仓库的实际入口、工程标识、分支和相对路径。对跨仓工作区，仅使用与本次需求有关的仓库。
2. 用 `project list` 查活动项目组、`currentId` 及全库 `revision`。用 `project get --id` 查具体配置。用户指定的项目组优先，其次用已有绑定中的规范化目录和仓库匹配。用户明确要配置当前组时用 `currentId`。首次配置且没有项目组时，按用户给出的名称或当前工程名创建。多个组均可能匹配时先列出名称和目录，避免把工程写入错误的组。
3. 用户要求配置时，对目标组执行 `project configure --dry-run`。检查 `discovery`、`group.roles`、`group.config.bindings` 和 `staleRuns`。仅作识别或预览时在此停止。确认范围后使用相同参数和请求 ID 提交，再查 `project get` 核对结果。扫描与提交之间目录可能发生变化，提交回执反映实际扫描结果。
4. 汇报目标组名称、ID、平台、仓库根和子目录、扫描时的分支、新增和保留的设置、待选路径、受影响的在途任务。若后续需要创建工作流，使用返回的最新修订号和 `--project "$group"`。

```sh
"$df" project scan
"$df" project scan --root "$mobile" --root "$harmony"
"$df" project list
"$df" project get --id "$group"
"$df" project configure --id "$group" --root "$mobile" --root "$harmony" --revision "$revision" --request-id "$id" --dry-run
"$df" project configure --id "$group" --root "$mobile" --root "$harmony" --revision "$revision" --request-id "$id"
"$df" --project "$group" workflow list
```

- `candidates[]` 包含 `evidence` 和 `binding`。Android 通过 Gradle、插件和 Manifest 识别，iOS 检查 Xcode 工程与工作区，鸿蒙检查构建配置和 Hvigor 等标识，Flutter 通过 `pubspec.yaml` 识别并绑定为 `shared`。`Cargo.toml`、`go.mod`、`pyproject.toml` 或 `requirements.txt` 分别提供 Rust、Go、Python 工程线索。`package.json` 中含常见前端依赖时识别为 `web`，其余有效包清单识别为 `node`。同仓多端共用 Git 根目录，分别记录工程子目录。无 Git 的本地工程仍可使用，`repository` 为 null。分离 HEAD 时分支可能为空。
- `added` 是自动补齐的平台。`retained` 是本次扫描命中且已有绑定的平台。`ambiguous` 表示同平台存在多个候选，核对应用与示例工程后可用更精确的 `--root` 重扫。确需绑定多个工程时，使用 `project update` 提交完整绑定列表。
- 扫描跳过隐藏目录、符号链接、构建产物和常见依赖目录，最多遍历 12 层和 30000 个目录。查看 `warnings`，遇到深度限制时可指定更深目录。`incomplete` 列出因目录读取不完整或数量超限而暂缓自动绑定的平台，缩小扫描范围后重试。扫描只读取标识与 Git 信息。
- `platforms` 是有序的目标 ID 列表，每个 ID 以小写英文字母开头，可含小写字母、数字、短横线和下划线，长度 1 至 64。手动绑定时用已配置 ID 或公共工程 `shared`。自动补齐新工程会追加对应 ID。旧项目默认顺序为 `android,ios,ohos`。
- 自动模式下，已绑定工程的目标参与开发，其余跳过。仅绑定公共工程或没有绑定时全部目标参与开发。手动模式用 `roles` 逐项指定「开发」「仅参考」「跳过」。例如 `{"platforms":["web","api"],"roles":["开发","仅参考"]}`。更改项目组默认值后，已有工作流仍按自身配置执行。

## 自定义工程识别

项目组的「开发平台 → 自定义扫描规则」接收 JSON 数组。也可将数组保存为项目组配置的 `scanRules` 字段，使用 `project create` 或 `project update` 的 `--input` 提交。配置和工作流放在 DevFlow 的数据目录。开发工程只需要可访问的目录，允许手动绑定。

```json
[
  {
    "id": "unity",
    "name": "Unity",
    "detect": {
      "directories": ["Assets", "ProjectSettings"],
      "files": ["Packages/manifest.json"]
    }
  }
]
```

```sh
"$df" project scan --root "$root" --rules "$rulesFile"
"$df" --project "$group" project scan --root "$root"
"$df" project configure --id "$group" --root "$root" --revision "$revision" --request-id "$requestId" --dry-run
```

- `--rules` 读取独立的 JSON 数组，仅作用于该次扫描。指定 `--project` 时叠加组内规则。`project configure` 使用指定项目组保存的规则。查看 `candidates[].evidence` 核对识别依据。
- 内置规则和自定义规则共同生效。一个规则内需要满足全部条件。可用同一个 ID 配置多条备选规则，同一目录同一目标只返回一次。`name` 可省略。`shared` 代表公共工程。
- 最多 64 条规则，每条提供 1 至 32 个文件或目录标志。路径使用相对工程根目录的字面名称和斜杠。含通配符或越界路径的规则会被拒绝，软链接无法命中。扫描只读取目录及文件标志，构建、测试和设备操作由 Agent 执行。

## 创建、更新和归档

每次写入使用新的 UUID 和最新 `revision`。预览加 `--dry-run`，提交后使用返回的修订。遇到 `conflict` 重读当前配置并合并。重试同一提交保持请求 ID 和参数一致。新建组默认为空，首次创建自动选中。用户希望同步切换桌面时可在创建命令加 `--activate`。

```sh
"$df" project create --name "$name" --revision "$revision" --request-id "$id"
"$df" project update --id "$group" --name "$name" --input "$file" --revision "$revision" --request-id "$id"
"$df" project switch --id "$group" --revision "$revision" --request-id "$id"
"$df" project archive --id "$group" --revision "$revision" --request-id "$id"
"$df" project list --all
"$df" project restore --id "$group" --name "$restoredName" --revision "$revision" --request-id "$id"
```

`create`、`update` 的可选 `--input` 接收配置对象。`update` 合并顶层字段，数组整体替换。修改某一绑定前，先读取并保留其他绑定及原有命令。`directory` 用本机实际目录，仓库根、子目录与当前分支由核心识别。`baseBranch` 和 `targetBranch` 初始取扫描时的分支。根据用户要求和工程依据填写命令、目标分支、规范及路径。

```json
{
  "icon": "Layers",
  "description": "移动客户端",
  "platforms": ["android", "ios", "ohos"],
  "roles": ["仅参考", "跳过", "开发"],
  "defaultAgent": "Codex",
  "checks": ["编译检查", "单元测试"],
  "skills": ["devflow"],
  "conventions": "复用项目组件并检查深色主题",
  "bindings": [
    {"platform":"android","directory":"/work/client/Android"},
    {"platform":"ohos","directory":"/work/Harmony","baseBranch":"main","targetBranch":"feature/share","agent":"Codex"},
    {"platform":"shared","directory":"/work/client/Flutter"}
  ]
}
```

`roles: null` 恢复自动推断。`worktreeDir`、工程的 `buildCommand` 和 `testCommand` 作为运行上下文传给执行者。Git 隔离根目录可留空，默认位于数据库旁的 Worktrees。自定义时填写目标仓库之外的绝对路径。基准与目标分支均应已有本地提交，同仓各工程使用一致的分支配置。优先级依次为方案指定 Agent、节点指定 Agent、该平台唯一的优先 Agent、节点创建时继承的项目默认值。项目归档会使该组的在途任务失效，修改运行依赖的工程配置也会使相应任务失效。恢复时如遇同名，为归档组选择另一个名称。
