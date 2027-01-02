# fr-mcp-manager（crates/fr-mcp-manager/）

`mcpManager` 服务插件（dsh `@deepseek-ai/dsh-mcp-manager` 核心 1:1）：管理 `servers` 配置与插件注册的 MCP 服务器舰队（状态聚合、restart、probe、whenSettled）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`mcpManager`（方法 0 describe / 1 list / 2 status / 3 restart / 4 probe / 5 register / 6 unregister / 7 when-settled({timeoutMs?} 原生等待) / 8 release-by-owner / 9 watch-open / 10 watch-poll）。
- inject：`tools`, `system-prompt`, `mcp-resources`, `attachments`, `llm`（与 `fr-mcp` 相同的连接接缝）。
- listen：`mcp-tools/route`（id 1）、`mcp-resources/request`（id 2）、`settings/applied`（id 3，`name=fr-mcp-manager` 时把新 `servers` 配置投递到自有 reconcile 工作线程）。

## 关键文件

- `src/config.rs` — `servers` 映射解析：每条 entry 解析为 `fr-mcp-core` 的 `ServerConfig`（`server-name` = 映射键；`enabled` 默认 true；`startup-timeout-ms` 默认 30000 上限 2^31-1 并下传 client；`tool-loading` eager/on-demand；`close-timeout-ms` 校验并下传 client 关闭屏障）；未知字段（含 `oauth` 与 entry 内 `server-name`）拒绝。
- `src/plugin_shell.rs` — dylib 壳：`ShellState{link, host, inner, lifecycle, reconcile}`；`ReconcileLane` 工作线程（脱离事件处理器，按最新配置合并投递，dsh `entriesChanged`/`reconcileOnce`）对配置舰队做热 reconcile：未变条目保留连接、变更/移除条目 dispose（清理失败保留并阻塞替换直到 Host 重启）、新增/变更条目 mount、插件注册条目不受影响（配置名与注册名冲突记 stderr）；teardown 先停并 join 线程再清理舰队。`mount` 用 `Connection::start_deferred` 挂载并安装状态监听（更新 statuses 并发 `mcp-manager/status` 事件）；`list`/`status`/`restart`/`probe`（临时连接 + 抑制注册的 `ProbeSeams`，`startup_within(startup_timeout_ms)` 有界）/`register`（owner = `caller_activation()`）/`unregister`/`when-settled`（`{timeoutMs?}`：在 `Inner.cv` 上原生等待，状态/条目变更 `touch()` 唤醒，预算耗尽或 activation 失活返回当前 pending 列表）/`release-by-owner`/`watch-open`/`watch-poll`（版本游标合并未读列表变更）；路由监听按 `server` 分派到对应连接的 `route_tool_frame`/`route_resources_frame`（带 session 的帧透传）。
- `src/export.rs` — 导出表隔离（`#[cfg(not(test))]` 门控避免测试二进制链接 fr-mcp-core→fr-shell 的导出符号冲突）。

## 数据流与状态机

- 状态形状对齐 dsh `McpConnectionStatus`：`connecting{attempt}` / `connected{toolCount, connectedAt}` / `reconnecting{attempt, maxAttempts, nextRetryAtMs, lastError}` / `failed{reason: "gave-up"|"reconnect-disabled", lastError}` / `closed{result: {closeConfirmed, cleanupError?}}`；manager 自有 `disabled` 与 `{state:'failed', reason:'cleanup', result}`；`when-settled` 报告 `connecting{attempt:0}` 的名称；`probe` 返回真实关闭结果。
- 清理失败记录（dsh `ManagedRecord.failure`）：`Inner.failures` 保留合并结果（首个 cleanupError、closeConfirmed 逐次 AND），已移除但清理失败的条目以 `configured:false` 继续列出；失败存在时 `restart`/`probe`/`register` 以 `mcp-manager: cleanup for "<name>" is incomplete; restart the Host` 拒绝。`watch-open` 返回完整列表帧与版本游标，`watch-poll` 仅在版本变化时发完整列表帧（合并未读变更）。
- 配置条目随 bundle 挂载（web/sdk bundle `mcp-manager` 行）；插件行经 `fr-mcp-manager-server` 注册并在卸载时由 `release-by-owner` 清理。

## 失败路径与不变量

- 配置非法（字段类型/transport/name 模式/未知字段）拒绝激活（stderr 诊断）。
- 未知 server 错误文本逐字：`mcp-manager: unknown server "<name>" — it is neither configured nor registered`。
- 已配置 server 不可 `unregister`（错误 `mcp-manager: server "<name>" is configured and cannot be unregistered`）。
- 不在持 `inner` 锁时调用 `Connection::dispose`（join 监督线程）以避免状态监听回调死锁。
- 偏差（记入 task_plan Phase 8/10）：无 OAuth/凭据模板（`oauth` 字段拒绝）；`close-timeout-ms` 忽略；`startup-timeout-ms` 仅作 probe 等待界（连接尝试由 fr-mcp-core 自身握手/连接超时约束）；`mcp-manager/status` 不加入浏览器转发白名单（dsh 0.4 `API_REMOTE_FORWARDED_EVENTS` 无此事件；管理面走 `watch`）; 设置页 `servers` 编辑经 `settings/applied` 实时 reconcile（未变连接保留，清理失败语义如上）；实验性 Connectors 自定义服务器/OAuth 面未移植（account 排除）。

## 测试与合约

- `cargo test -p fr-mcp-manager`（9 项：配置/状态形状/list/status/when-settled/路由透传/描述符/清理失败保留/watch 游标）。
- 合约：`specs/generated/task-req-fr-mcp-mcp.spec.md`（REQ-FR-MCP）与 `task-req-fr-phase10-mcp-manager.spec.md`。
