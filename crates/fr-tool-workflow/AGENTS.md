# fr-tool-workflow（crates/fr-tool-workflow/）

workflow 模型工具插件：注册 `workflow` 工具与 `tool:workflow` prompt section（fr 自有扩展，冻结 dsh 0.2.1 `tool-workflow` 文案；dsh 0.4 已移除该工具；PRD 19.2 条 134/140）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）；插件名 / schema 键 `fr-tool-workflow`；provide `workflow-tool`。
- inject：`tools`, `workflowEngine`, `system-prompt`；listen 空。
- 服务方法：execute=0 / render=1 / presentCall=2（`fr_wire::services::workflow_tool`）。
- 行 config kebab-case：`tool-name`(workflow) / `max-result-chars`(50000) / `enable-run-in-background`(true)。
- 注册面：工具参数 script/meta/args/run_in_background（关闭后台时隐藏）、output oneOf background/foreground（foreground `result` 无类型 required）、render/presentCall/execute 端点、order 2600 且 requiresTool=<tool-name> 的 `tool:<tool-name>` section（fr 自有 workflow 扩展的冻结文案，dsh 0.4 已移除该工具）；setup grant `workflow-tool` 给 tools。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：注册工具/section/grant 与失败回滚、execute（start→poll→dispose，abort 转发 cancel）、render（前台完成信封/后台提示）、presentCall、teardown 注销。
- `src/schema.rs` / `src/dialect.rs` / `src/config.rs` / `src/workflow_texts.rs` — 参数/输出 schema、authoring→标准 required 折叠、行配置、fr 自有 workflow 扩展的冻结文案（dsh 0.4 已移除该工具，不从 0.4 目录再生）。
- `src/lib.rs` / `src/export.rs` — 模块导出与 CGU 隔离。

## 数据流与不变量

- 前台调用 10ms poll `workflowEngine#poll`，结束时必 dispose；非 completed reason 映射为工具错误（逐字文案见 PRD 条目）。
- 后台调用把 toolCall（callId/rootCallId）与 maxResultChars 传引擎，立即返回 jobId/runId；render 固定后台提示。
- 失败路径（缺调用 agent、后台禁用、start/poll 错误、处置后）均以结构化工具错误返回，不 panic。

## 测试与合约

- `cargo test -p fr-tool-workflow`（config/schema/dialect/plugin_shell 单测）。
- e2e：`cargo test -p fr --test workflow_e2e`。
- 主合约：`specs/generated/task-req-fr-workflow-workflow.spec.md`（REQ-FR-WORKFLOW）。
