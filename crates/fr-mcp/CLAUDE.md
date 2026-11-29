# fr-mcp（crates/fr-mcp/）

MCP 客户端插件：每个 loader 槽连接一个配置的 MCP server（stdio 或 Streamable HTTP），把工具桥接进 `tools` 注册表。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：无（多实例路由判例：同工件连接槽不能在同一 realm 各自提供 per-instance 服务）。
- inject：`tools`, `system-prompt`, `mcp-resources`, `attachments`, `llm`。
- listen：`mcp-resources/request`, `mcp-tools/route`。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor、config 驱动激活、两个 waterfall 路由监听器、teardown。
- `src/lib.rs` — 模块声明与 wire 再导出；连接/桥接/指令/资源应答由 `plugin_shell` + `fr-mcp-core` 承载。

（连接协议、传输、配置、准入、命名与监督线程在 `fr-mcp-core`；本 crate 只做单服务器插件壳。）

## 数据流与状态机

- 激活：解析 loader 行 config（ABI v7 config 通道）→ 启动受监督连接 → 以 dsh `connection.ready` 方式阻塞首次尝试 → 失败且 `fail-on-startup-error` 置位则激活失败。
- 工具：连接同步 `tools/list` → 以 `mcp__<server>__<raw>` 注册进 `tools` 面。
- 资源：`mcp-resources/request` waterfall 路由到本连接；`mcp-tools/route` 同理。
- 指令：`mcp:<server>` prompt section（order `MCP_SERVERS`=3100）。

## 失败路径与不变量

- 不可提供 per-instance 服务：所有权路由必须走 waterfall continuation。
- 激活失败语义由 `fail-on-startup-error` 决定；不得静默忽略首次连接失败。
- teardown 先 join supervisor 线程再移除 prompt section。
- 诊断只写 stderr（fr-mcp-core 判定）。

## 测试与合约

- `cargo test -p fr-mcp`。
- e2e：`cargo test -p fr --test mcp_run`（真实装配 + mock MCP server）。
- 主合约：`task-req-fr-mcp-mcp.spec.md`（REQ-FR-MCP）。
