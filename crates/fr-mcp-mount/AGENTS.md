# fr-mcp-mount（crates/fr-mcp-mount/）

MCP 运行时挂载管理器：单实例插件提供 `mcp` 面，ACP 入口在 `session/new`（及 resume）调用 mount，`session/close` 调用 unmount。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`mcp`。
- inject：`tools`, `system-prompt`, `mcp-resources`, `attachments`, `llm`。
- listen：`mcp-resources/request`, `mcp-tools/route`。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor、`mcp` 服务分派（mount/unmount）、两个路由监听器、teardown 处置每会话连接。
- `src/lib.rs` — 模块声明；会话→连接映射在 `src/plugin_shell.rs`（`ShellState.sessions`）。
- `src/wire.rs` — 插件身份、两个路由监听 id 与 `mcp` 服务面。

## 数据流与状态机

- `session/new` → mount：为会话创建（多个）服务器连接并登记到会话映射。
- unmount：ACP `session/close` 调用，处置该会话全部连接并从映射移除（幂等；未知会话 no-op）；插件 teardown 仍兜底处置全部会话。
- 资源/工具路由按 `(server, session)` 双键分派到所属连接。
- teardown：处置全部会话的连接，再释放状态。

## 失败路径与不变量

- 单实例拥有会话→连接映射；不得按 loader 行分裂多实例（与 fr-mcp 的静态形态共存且 descriptor 不冲突）。
- 每连接线程必须在处置前 join。
- unmount 幂等且未知会话为空操作；重复 mount 会追加连接（非幂等）。

## 测试与合约

- `cargo test -p fr-mcp-mount`。
- e2e：`cargo test -p fr --test acp_flow`（`acp_entry` 同链；`mcp_run` 不装载本 crate）。
- 主合约：`task-req-fr-mcp-mcp.spec.md` / `task-req-fr-acp-acp.spec.md`。
