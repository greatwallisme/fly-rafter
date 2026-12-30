# fr-tool-session-control（crates/fr-tool-session-control/）

`session_send_message` 工具插件（dsh `packages/session/tool-session-control` 1:1）：模型向普通 Session 发消息，发送者归属由运行时记录。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`session-control-tool`（execute/render/presentCall 端点 0-2）。
- inject：`tools`, `agent`, `session-persistence`, `workspace`。
- listen：无。

## 关键文件

- `src/execute.rs` — 工具体：调用者/空白消息/自发/归档（解析前后各一次）/子代理归属拒绝、目标 Agent 解析（live 直通；冷 Session 经存储路由 `agent#resume`）、`agent-message` relay 源（`senderSessionId` = 调用者）的 next-step steer、`tools#abort-state` 中止探针；`ControlBackend` trait 供单测注入。
- `src/schema.rs` — 描述/参数/输出 schema（catalog 逐字）。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup 注册工具行 + grant tools、teardown 注销；`WireBackend` 组合四服务；presentCall 为 `{card:"generic", kind:"other", title:"Send message", rawInput: session_id, content: [{type:"text", text: message}]}`。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- `agent#live` → 冷 Session 查 `session-persistence#persisted-list` header 的 `origin`（`subagent` → `SESSION_MESSAGE_SUBAGENT_OWNED`）→ `session-persistence#persisted-request-header` 取路由 → `agent#resume` → 再次校验归档 → `agent#steer`（`{role:"user", id, content:[前缀块, 消息块], source:{kind:"agent-message", form:"relay", senderSessionId}}`）→ `{message_id}`。
- `workspace#baseline` 提供 `archivedSessionIds`。

## 失败路径与不变量

- 错误形状：`ToolContextUnavailableError`/`TOOL_CONTEXT_UNAVAILABLE`（无调用 Agent）、`ToolArgsError`/`INVALID_ARGS`（空白消息）、`SessionMessageError`/`SESSION_MESSAGE_SELF|ARCHIVED|SUBAGENT_OWNED`、`RemoteError`/`session/not-found|gateway/internal`、`AbortError`/`ABORTED`。
- 空白消息校验先于目标激活；自发与归档校验先于 `resolve`；`resolve` 之后重查归档。
- 取消在 steer 前探测到则不投递；steer 之后的中止由 tools 管线替换为 `ABORTED`（消息已入 inbox，dsh 同形）。
- web bundle 以 `disabled: true` 行挂载（dsh web-app 同形），启用需部署 patch 覆盖。

## 测试与合约

- `cargo test -p fr-tool-session-control`（10 项：投递形状/空白/自发/归档/子代理/中止/写入失败/描述符/schema）。
- 合约：`specs/generated/task-req-fr-tools-requirement.spec.md`（REQ-FR-TOOLS；dsh 0.4 工具目录对齐）。
