# fr-mcp-core（crates/fr-mcp-core/）

MCP 连接核心：协议、传输、配置与连接监督线程；由 `fr-mcp`（loader 行连接）与 `fr-mcp-mount`（运行时挂载）共享。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件），无内核类型；两个插件壳共用 core 的 `WireSeams` 生产实现（各自复制宿主 vtable）。
- 协议：JSON-RPC 2.0 over stdio 与 Streamable HTTP（dsh `@modelcontextprotocol/client` 2.2.0 行为孪生）。

## 关键文件

- `src/protocol.rs` — initialize 版本协商、分页 `tools/list`、调用/取消。
- `src/connection.rs` — 连接监督线程：connect → handshake → sync → 监督关闭信号 → 有界指数退避重连。
- `src/connection/startup.rs` — 三个构造面（`start`/`start_scoped`/`start_deferred`）、有界等待 `startup_within(grace)`、启动结算 `settle_startup`（在唤醒锁下写谓词，不丢唤醒）、延迟激活的指令段发布（世代首次 live 时 `publish_instructions`，每连接一次；注册被拒绝不消耗这次发布，下一 live 世代重试）。
- `src/connection/lifecycle.rs` — 世代落地 `land_generation`（在唤醒锁下读 `stopping` 并提交）；dispose 之后到达的世代被丢弃：关传输、撤回已注册工具与 hub 公告、出 `connection attempt landed after disposal` 诊断。
- `src/connection/status.rs` — `ConnectionStatus` 运行状态（`connecting{attempt}`/`connected{toolCount,connectedAt}`/`reconnecting{attempt,maxAttempts,nextRetryAtMs,lastError}`/`failed{reason,lastError}`/`closed{result: {closeConfirmed, cleanupError?}}`）与状态监听（`Connection::status()`/`set_status_listener()`；由 `fr-mcp-manager` 汇总并转发 `mcp-manager/status`）。
- `src/connection/dispose.rs` — `dispose` 的关闭屏障（按 `close-timeout-ms`，默认 5s）、`CloseResult` 计算与 `closed` 状态发布、`unregister_generation_tools`（返回首个注销失败文本）。
- `src/connection/tests_lifecycle.rs` — 世代落地/延迟发布生命周期钉测（复用 `tests.rs` 的 `pub(super)` 夹具）。
- `src/config.rs` — 每服务器连接配置（kebab-case 键，含 `tool-loading: eager|on-demand`、可选 `startup-timeout-ms`/`close-timeout-ms`）与重连策略校验；on-demand 时工具注册携带 `deferLoading: true`。
- `src/naming.rs` — 模型可见工具名 `mcp__<server>__<raw>` → 64 字符 `[A-Za-z0-9_-]`。
- `src/admission.rs` — 图片准入：解码预检、路由门、`SAVE_IMAGE` 保存循环、有序内容投影。
- `src/bridge_text.rs` — MCP 内容数组到模型可见文本的投影（不可用块逐字 notice）。
- `src/wire_seams.rs` — 生产用 `ConnSeams`（一次可增长 `require`）。
- `src/diagnostics.rs` — 诊断行落 stderr（ABI 无日志导出面）。

## 数据流与状态机

- 每服务器一个插件自有线程：连接 → initialize 握手 → `tools/list` 分页同步 → 注册工具 →（延迟激活：世代首次 live 发布 `mcp:<server>` 段）→ 阻塞监督关闭 → 退避重连 → 重新同步。`publish_on_live=false` 的调用方（`fail-on-startup-error` 行、运行时挂载）自行在 `startup()` 后发布段，监督线程不代发。
- 工具调用：模型 → 工具注册面 → connection → MCP 请求 → 内容投影 → 回包。
- 图片内容走 admission 管道；文本走 bridge_text。

## 失败路径与不变量

- 重连采用有界指数退避；关闭信号与重连在同一监督线程内串行，避免两套生命周期竞争。
- 工具名归一化可能丢失字符（lossy）：归一化必须确定，且冲突按 dsh 规则处理。
- 诊断只能写 stderr（插件无 ABI 日志面），一行一条，不得与 TUI 渲染交错（由 TUI 诊断重定向兜底）。
- 连接线程在 teardown 前必须 join。
- 关闭确认上限（5 s）过期后被分离的监督线程若随后完成握手，其世代不落地（工具/hub 公告/指令段全部撤回）：已处置的组合里不得留下迟到注册，替代实例不得被陈旧公告拒住。

## 测试与合约

- `cargo test -p fr-mcp-core`。
- 主合约：`task-req-fr-mcp-mcp.spec.md`（REQ-FR-MCP）；ACP 挂载面另见 `task-req-fr-acp-acp.spec.md`。
