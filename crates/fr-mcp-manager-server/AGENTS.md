# fr-mcp-manager-server（crates/fr-mcp-manager-server/）

`mcp-manager/server` 行插件（dsh `@deepseek-ai/dsh-mcp-manager/server`）：为单行声明向 `mcpManager` 注册一个托管 MCP 服务器，行卸载时由 `release-by-owner` 移除。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：无；inject：`mcpManager`。
- listen：无。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：`split_row_config` 拆出 `server-name` 与 entry 字段并拒绝 `enabled`（dsh `server-row.ts` 同文）；setup 安装 `watch(mcpManager#release-by-owner)` 后调用 `register {name, entry}`，失败拒绝激活并写 stderr；无自有状态。
- `src/export.rs` — 导出表隔离（`#[cfg(not(test))]` 门控）。

## 数据流与状态机

- 可选行（不随 shipped bundle 挂载；dsh 同形：需要时在 manager 行旁加 `- id: mcp-server-x; name: fr-mcp-manager-server`）。

## 失败路径与不变量

- `enabled` 出现在行配置即拒绝（`Not accepted on a server row...`）；名字冲突由 `mcpManager` 拒绝（`mcp-manager: server "<name>" is already configured or registered`），原服务器保持运行。
- 卸载清理完全由内核 `release-by-owner` 投递完成。

## 测试与合约

- `cargo test -p fr-mcp-manager-server`（3 项：描述符/拆分/拒绝）。
- 合约：`specs/generated/task-req-fr-mcp-mcp.spec.md`（REQ-FR-MCP）。
