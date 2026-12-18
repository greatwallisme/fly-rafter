# fr-workflow（crates/fr-workflow/）

workflow 服务缝词汇 rlib（dsh `packages/workflow/workflow` 1:1；PRD 19.2 条 134/140）。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件），供 `fr-workflow-ptc` 与测试复用。
- 内容：`WorkflowError` 十一码与 `{name,code,message,fatal}` 载体、`validate_meta`、meta 语句探测、provider / maxTotalAgents 解析、guest 结果形状校验、结果渲染信封（UTF-16 截断）、`workflow/*` 事件与 `tool-workflow/*` 记录数据结构。
- wire 字段名逐字 camelCase（协议面），Rust 标识符 snake_case。

## 关键文件

- `src/lib.rs` — 全部公开类型、校验函数与单元测试；`fr-wire` 持有服务/事件常量（`fr_wire::services::workflow`）。

## 数据流与不变量

- `validate_meta` 收集全部违规一次返回 `META_INVALID`；provider/cap 解析失败返回 dsh 逐字消息与错误码。
- 结果渲染 `workflow "<name>" completed (<n> agents).\nReturn value:\n<pretty JSON>`，截断按 UTF-16 单元计数并加 `\n… [truncated: <n> more characters]`。
- `WorkflowResult` 的 value 为 JSON（可能含 f64），PartialEq 无 Eq 是已知 lint 例外。

## 测试与合约

- `cargo test -p fr-workflow`（6 单测：meta 校验/语句探测/provider-cap/结果解析/渲染）。
- 主合约：`specs/generated/task-req-fr-workflow-workflow.spec.md`（REQ-FR-WORKFLOW）。
