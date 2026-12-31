# fr-sdk（crates/fr-sdk/）

SDK 服务器入口（M4）：ndjson JSON-RPC 2.0 over stdio，会话生命周期、通知与进程级关停。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`sdk-startup`。
- inject：`agent`, `working-directory`, `attachments`, `llm`, `subagents`, `time-context`, `commands`, `permission-presets`, `session-persistence`, `mcpManager`。
- listen：`agent/status`, `agent/error`, `session/event`, `subagent/start`, `subagent/end`, `session/disposed`。

## 关键文件

- `src/engine.rs` — 协议引擎：按 `\n` 切帧、UTF-8 跨读边界、每请求处理线程、出站通知面。
- `src/server.rs` — 八个请求方法（含 `session/query`）、会话表、route 状态、single-flight 关停、startup 等待与 resume permissionMode。
- `src/query.rs` — `session/query` 内容校验、内置命令识别/中文别名、命令附件选择、QueryActivity 与 `session.query.completed`。
- `src/session.rs` — 每会话记录：事件镜像（状态字/seq 水位）、live 失败闩、并发创建槽。
- `src/notify.rs` — 通知桥：组合事件经单一 worker 严格有序转成 server→client 帧；`on_event` 只入队；`Barrier` 让命令处理器同步观察执行期事件。
- `src/content.rs` — prompt 内容准入（inline image 先入附件存储）。
- `src/link.rs` — 跨插件 seam：require 仅在插件自有线程执行。
- `src/config.rs` — `max-tokens-as-success` 与 `startup-wait-ms` 部署键。
- `fr_wire::sync`（`src/lib.rs` re-export）— 毒性容忍锁。
- `src/wire.rs` — 插件身份、`sdk-startup`、退出事件与 descriptor。

## 数据流与状态机

- stdio 行 → engine（坏行忽略，handler 失败 `-32603`）→ server 方法 → 会话表。
- `initialize` 校验 route 与 `approvalRequests`/`capabilities.userQuestions`（client capabilities 经 `Server::client_capabilities` 读取），按 `startup-wait-ms` 轮询 `mcpManager#when-settled` 等待首次连接 settle；会话惰性创建并做并发创建去重；重叠 prompt 排队；等待覆盖子孙会话。
- `session/prompt`/`session/query` 的显式 `timeZone` 经 `time-context#canonicalize-zone` 校验并规范化，省略时经 `time-context#process-zone` 采样进程区（不可用则省略）；user source 携带 `clientTimeZone`；命令分支不记录时区。
- `session/query` 识别四个内置能力（`fr-command-compact`/`-permission`/`-plan`/`-goal`，含中文别名与分隔符规范化），命令执行前登记 QueryActivity，经 notify worker 的 `Barrier` 同步观察执行期事件，输入完成后发送 `session.query.completed`，错误结果立即结算。
- `session/resume` 拒绝未知参数与非法 `permissionMode`，存在预置时先 `permission-presets#resolve`、恢复后 `#set`；`subagent` 源会话拒绝直接恢复。
- 组合事件 → notify worker（按内核派发顺序严格串行；`session.event` 帧先写出再推进 seq 水位）→ 客户端通知；agent/status 翻转与 subagent started/finished 按 dsh 映射；`session/disposed` 结束该会话的活动观察者。
- 关停：single-flight，停止 reader → 停止通知桥 → join 全部插件自有线程。

## 失败路径与不变量

- SDK 协议面没有 cancel；审批/用户问题应答桥（`approval/request`、`user-question/ask`）尚未接入（后续切片）。
- 坏行不得杀死连接；处理器失败统一 `-32603`。
- 通知顺序是契约：on_event 外来回调只入队，绝不直接 require/emit。
- 启动就绪边界：宿主在树 join 收敛后才中继 facts，因此接到 `initialize` 时组合已稳定。
- 锁中毒必须恢复，避免单会话 panic 拖死整个 server。

## 测试与合约

- `cargo test -p fr-sdk`。
- e2e：`cargo test -p fr --test sdk_flow`（真实装配 + stdio 会话）。
- 主合约：`task-req-fr-sdk-sdk-json-rpc.spec.md`（REQ-FR-SDK）；Phase 10 切片合约 `task-req-fr-phase10-sdk-parity.spec.md`。
