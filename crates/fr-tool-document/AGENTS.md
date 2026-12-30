# fr-tool-document（crates/fr-tool-document/）

`document_render`/`document_convert`/`document_recalculate` 工具插件：由 office 技能激活的条件工具集（dsh `tool-document` 1:1，PRD 18.5）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`document-tools`。
- inject：`tools`、`fs`、`working-directory`、`agent`、`attachments`、`llm`、`subagents`、`officeKit`、`session-persistence`。
- listen：`tools/result`、`session/event`、`agent/created`。
- 工具源：`tool-document`（按源隔离的 Agent 工具集；经 `tools#set-agent-tools` 带 `source` 注册）。
- 配置行：`tool-document`。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、setup（注入依赖、加载技能目录、注册条件工具行）、dispatch、`on_event`（事件回显 + 技能加载/结果观测/agent 创建恢复）。
- `src/activation.rs` — 条件工具注册：技能加载事件与请求头工具声明（含旧 `office_*` 名称）恢复三个工具；按 Agent 源注册/移除；`TOOL_SOURCE`/`DOCUMENT_TOOL_NAMES`/`DECLARED_TOOL_NAMES`。
- `src/execute.rs` — 参数准备/授权/版本检查，render/convert/recalculate 执行，office 失败码与提示映射，present_call 卡片。
- `src/schema.rs` — 三个工具的描述/参数/输出 schema（dsh catalog 逐字，对象级 `required` 数组）。
- `src/formats.rs` — 格式族校验、工具名与参数约束。
- `src/content.rs` — 图片/文件结果内容构造与附件保存。
- `src/seams.rs` — `Backend` trait 与经 HostLink 的 `WireBackend`（fs/working-directory/attachments/llm/subagents/tools/session-persistence/officeKit）。
- `src/config.rs`/`src/error.rs`/`src/export.rs` — 配置解析、错误与 wire 映射、导出面。

## 数据流与状态机

- 技能加载（`session/event` 或 `tools/result` 中的技能加载结果）或请求头声明 → 激活三个 `document_*` 工具（对当前 Agent 以 `tool-document` 源注册）。
- 工具调用 → 校验参数与格式 → 经 fs 解析/stat/读取范围校验源 → 调用 `officeKit` → render 保存附件并返回图像内容，convert/recalculate 保存临时文件并返回路径/内容。
- `agent/created` 时按该 Agent 的请求头声明恢复工具；会话清理时撤销源工具集。

## 失败路径与不变量

- 参数/格式错误返回 `INVALID_ARGS` 与 dsh 文案；office 失败映射结构化错误码与提示。
- 源文件版本变化必须报 `source-changed`；不越权读取 Session 外文件（经 fs 服务授权）。
- 三个工具仅在技能激活后可见；旧 `office_*` 请求头名称仍可恢复，但暴露名固定为 `document_*`。
- `on_event` 必须回显输入负载；未知方法 fail-loud。

## 测试与合约

- `cargo test -p fr-tool-document`（格式校验、配置、render 附件/内容、失败码与提示、convert 保存、recalculate、present_call 卡片、技能/请求头激活、描述与 schema 对照）。
- 合约：`specs/generated/task-req-fr-phase9-tools-c.spec.md`（REQ-FR-TOOLS）。
