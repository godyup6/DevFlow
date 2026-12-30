# 一键配置工作流组别

适用于「用 DevFlow 一键配置组别」「devflow categories」「把技术需求改名」「设置任务划分规则」等外部 Agent 请求。组别属于项目组，同名组别在不同项目组中独立配置。

## 识别目标

沿用 [DevFlow Skill](../SKILL.md#定位命令) 确定的 CLI 和数据库。用 `project list --json` 匹配用户指定的项目和工作目录。首次配置且没有项目组时，按[项目组指南](projects.md)创建项目组。多个项目都匹配时先结合目录和当前工作流定位。读取 `project get --id "$group" --json` 的 `revision` 和 `group.config.workflowCategories`。

- 按用户给出的名称和规则配置。若只要求自动配置，根据工程模块和现有工作流归纳缺少的组别，为每组写清任务边界、依赖和可验收的交付结果。保留已有组别及用户自定规则。
- 按现有名称查 ID。重命名、改规则时沿用原 ID 和用户未要求修改的字段。新 ID 用小写字母开头，最多 64 位，只用小写字母、数字、短横线或下划线，例如 `bugfix`。名称 1 至 72 个字符，规则 1 至 4000 个字符。已有相同配置时直接报告。
- 仅在明确要求删除时填 `remove`。可用 `moveTo` 指向现有或本次新增的组别。缺省移至 `ungrouped`（未分组），它是保留项。移动包含子工作流和归档工作流。已有独立规则的工作流继续用自己的规则，其余工作流跟随新组别。

## 一次写入

根据实际意图生成一个 JSON 对象，保存到项目外的临时文件 `$patch`。下面的示例只新增或更新两组。

```json
{
  "upsert": [
    {"id":"bugfix","name":"缺陷修复","rule":"先复现并定位根因，再按受影响模块安排修复，最后用原复现步骤和回归测试验收。"},
    {"id":"release","name":"发版","rule":"按发布前检查、打包、灰度验证和回滚演练划分，每项提供验收证据。"}
  ]
}
```

合并旧组别时可在同一对象中加入 `"remove":["old-id"],"moveTo":"bugfix"`。每个 ID 只操作一次。把读到的修订号赋给 `revision`，生成一次 UUID 赋给 `request`。先执行预览。

```sh
"$df" project categories --id "$group" --input "$patch" --revision "$revision" --request-id "$request" --dry-run --json
```

核对 `group.config.workflowCategories`、`movedWorkflows` 和 `staleRuns`。用户仅要求预览时在此停止。要求一键配置且预览符合意图时直接提交并复读。

```sh
"$df" project categories --id "$group" --input "$patch" --revision "$revision" --request-id "$request" --json
"$df" project get --id "$group" --json
```

也可用 `--input -` 传入同一份标准输入。提交结果未知时重试原命令。遇到修订冲突，重新读取并合并最新配置，用新请求 ID 再预览。报告实际新增、更新、删除的组别及迁移数量。仅配置组别时到此结束。

## 工作流规则

新建或编辑单条工作流用 `workflow create` 或 `workflow update` 的 `--category <id>` 和可选 `--split-rule "规则"`。用 `--split-rule ""` 恢复继承。整图 JSON 使用 `categoryId` 和 `splitRule`。省略组别时，新根工作流选第一组，组别为空时选未分组。新子工作流默认继承创建时的父级组别和独立规则。

使用 `--project "$group" workflow get --id "$workflow" --json` 的 `planning.id`、`planning.name`、`planning.rule` 核对生效配置。任务拆分时按本次用户要求、工作流独立规则、组别规则的顺序确定边界。规则为空时根据实际需求拆分。规则仅指导任务编排。调整规则后，只有用户要求重新编排时才修改已有节点和依赖。
