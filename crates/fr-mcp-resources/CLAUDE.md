# fr-mcp-resources（crates/fr-mcp-resources/）

MCP 资源中枢插件：作用域 provider 注册表、三个共享资源工具与 `mcp-resource-servers` prompt section。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`mcp-resources`。
- inject：`tools`, `system-prompt`。
- listen：无。
- 中枢发布路由事件，连接插件监听（不是中枢监听连接）。

## 关键文件

- `src/core.rs` — 资源域：active-server 注册表、三个共享工具的生命周期、prompt section 文本、资源请求 waterfall 路由。
- `src/core/tests.rs` — core 单测（无域子模块）。
- `src/outbound.rs` — 复制的 HostExports require+dispatch seam 与两个消费服务客户端。
- `src/wire.rs` — 载荷/回包/工具注册文档；服务面常量单点在 `fr_wire::services`。
- `src/plugin_shell.rs` — dylib 壳：激活期注册 prompt section、服务分派、teardown。

## 数据流与状态机

- 连接插件宣告 server → hub 注册 active 名字（重复 live namespace 拒绝）→ 首个宣告时挂三个共享工具，最后一个撤出时摘除（dsh first/last provider 语义）。
- 资源请求 → hub → `mcp-resources/request` waterfall → 拥有者连接应答。
- 工具：`list_mcp_resources` / `read_mcp_resource` / `list_mcp_resource_templates`。
- 只读状态面：`METHOD_LIST_SERVERS`(6) `{sessionId?}` → `{servers:[...]}`，返回 global + 该会话 scoped 的 active server 名（字典序，去重）；TUI `/mcp` 消费。

## 失败路径与不变量

- 注册表按 realm 键控；同名 live namespace 拒绝，不得覆盖。
- 共享工具必须惰性 attach/detach，不得常驻空表。
- teardown：停止路由 worker（join）→ 注销 prompt section（无 `detach_tools` 调用）。
- 中枢不提供 per-instance 回调服务；路由只走 waterfall。

## 测试与合约

- `cargo test -p fr-mcp-resources`。
- e2e：`cargo test -p fr --test mcp_run`。
- 主合约：`task-req-fr-mcp-mcp.spec.md`（REQ-FR-MCP）。
