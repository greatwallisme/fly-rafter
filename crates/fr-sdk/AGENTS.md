# fr-sdk（crates/fr-sdk/）

SDK 服务器入口（M4）：ndjson JSON-RPC 2.0 over stdio，会话生命周期、通知与进程级关停。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`sdk-startup`（应答端点由独立激活 `fr-sdk-answerer` 提供）。
- inject：`agent`, `working-directory`, `attachments`, `llm`, `subagents`, `time-context`, `commands`, `session-persistence`, `mcpManager`, `goals`, `agentPresets`。
- optional（ABI v11 D38）：`permission-presets`；缺席时 `session/resume` 不带 `permissionMode` 正常恢复，带 `permissionMode` 答 `session/resume permissionMode requires the permission-presets service`。`approval`/`user-questions` 不在 `fr-sdk` 静态边（Phase 10.2 独立 `fr-sdk-answerer` 激活）。
- listen：`agent/status`, `agent/error`, `session/event`, `subagent/start`, `subagent/end`, `goal/activation-changed`, `goals/unavailable`。

## 关键文件

- `src/engine.rs` — 协议引擎：按 `\n` 切帧、UTF-8 跨读边界、每请求处理线程、出站通知面、入站应答帧路由。
- `src/outbound.rs` — 服务端→客户端请求的挂起表与 id 关联（`req_<32 hex>`、RPC 错误/传输失败/关停取消结算、迟到应答忽略）。
- `src/answerer.rs` — approval/user-question 应答桥：非阻塞 `begin_answer`/`poll_answer`/`cancel_answer`（`sdk-startup` 方法 4/5/6）、归属判定（会话记录 + 存活，或 `subagents#root-of`）、`approval/request` 与 `user-question/ask` 转发、宿主答复校验、`user-question.cancelled` 通知与错误映射；同步 `answer_approval`/`answer_question` 仅供测试驱动同一 begin/poll 对。
- `src/server.rs` — 八个请求方法（含 `session/query`）、会话表、route 状态、single-flight 关停、resume permissionMode（`preopened` setup 窗口）、active 出站请求表与关停取消；`src/server/liveness.rs` — startup 原生等待、descendant `session/wait`、`assertLiveAgent` 处置上下文。
- `src/query.rs` — `session/query` 内容校验、内置命令识别/中文别名、命令附件选择、QueryActivity 与 `session.query.completed`。
- `src/session.rs` — 每会话记录：事件镜像（状态字/seq 水位）、live 失败闩、并发创建槽。
- `src/notify.rs` — 通知桥：组合事件经单一 worker 严格有序转成 server→client 帧；`on_event` 只入队；`Barrier` 让命令处理器同步观察执行期事件。
- `src/content.rs` — prompt 内容准入（inline image 先入附件存储）。
- `src/link.rs` — 跨插件 seam：require 仅在插件自有线程执行。
- `src/config.rs` — `max-tokens-as-success`、`startup-wait-ms` 与 `agent-presets` 部署键。
- `src/presets.rs` — `sdk-preset` profile 的 preset 组合面：registry resolve/mount、resume 读取会话头与 `agent-preset/selected`、结构化错误文案解包。
- `fr-sdk` 行配置含 `profile`（默认 `sdk`；sdk-preset bundle 设 `sdk-preset`），`--help`/usage 以 `Usage: fr <profile> [--help]` 渲染（dsh `sdk-app-startup.profile`）。
- `fr_wire::sync`（`src/lib.rs` re-export）— 毒性容忍锁。
- `src/wire.rs` — 插件身份、`sdk-startup`、退出事件与 descriptor。

## 数据流与状态机

- stdio 行 → engine（坏行忽略，handler 失败 `-32603`）→ server 方法 → 会话表。
- `initialize` 校验 route 与 `approvalRequests`/`capabilities.userQuestions`（client capabilities 经 `Server::client_capabilities` 读取），把 `startup-wait-ms` 作为一次 `mcpManager#when-settled {timeoutMs}` 原生等待；会话惰性创建并做并发创建去重；重叠 prompt 排队；等待覆盖子孙会话。
- `session/prompt`/`session/query` 的显式 `timeZone` 经 `time-context#canonicalize-zone` 校验并规范化，省略时经 `time-context#process-zone` 采样进程区（不可用则省略）；user source 携带 `clientTimeZone`；命令分支不记录时区。
- `session/query` 识别四个内置能力（`fr-command-compact`/`-permission`/`-plan`/`-goal`，含中文别名与分隔符规范化），命令执行前登记 QueryActivity，经 notify worker 的 `Barrier` 同步观察执行期事件，输入完成后发送 `session.query.completed`，错误结果立即结算。
- `session/resume` 拒绝未知参数与非法 `permissionMode`：`subagent` 源会话经 `persisted-stat` 单条读取拒绝；存在 `permissionMode` 时先 `permission-presets#resolve`、经 `session-persistence#session-resume` 预开会话、写入 `#set`，再带 `preopened:true` 让 agent-loop 挂接 driver（setup 在发布前完成）。
- `agent-presets: true`（`sdk-preset` profile 层）时：create 先解析 registry 默认 preset 并写入 `meta.agentPreset`、成功后显式 mount；resume 在恢复后读取记录 preset（缺省回落默认）、校验并显式 mount，未知 preset/缺失默认 dispose 已恢复 Agent 并拒绝；失败不登记会话记录。
- 组合事件 → notify worker（按内核派发顺序严格串行；`session.event` 帧先写出再推进 seq 水位）→ 客户端通知；agent/status 翻转与 subagent started/finished 按 dsh 映射；`session/disposed` 结束该会话的活动观察者并取消该会话挂起的应答者请求。
- 应答桥：`initialize` 的 `approvalRequests === true` / `capabilities.userQuestions === true` 启用；独立 `fr-sdk-answerer` 激活调用 `sdk-startup` 的 begin/poll/cancel 握手，服务器保持实例锁空闲；审批只接受 `allowed-once`/`rejected`/`cancelled`（其余 fail-closed `unavailable`；会话处置/工具 abort → `cancelled`；关停取消 → `unavailable`）；用户问题按 dsh `parseHostAnswer` 校验并规范化 `answers`，`{cancelled:true}` → `ASK_CANCELLED`，非法 → `BAD_ANSWER`，RPC/传输失败 → `PROVIDER_ERROR`，取消（会话处置/关停/工具 abort）→ `user-question.cancelled` 通知 + `ASK_ABORTED`。`goals/unavailable` 事件使等待中的 goal query 以 `The goal service was unloaded before the goal finished.` 结束。
- 关停：single-flight，设置 shutting_down → 取消全部挂起出站请求（`Cancelled(Shutdown)`，由 answerer 轮询结算）→ 停止通知桥 → 结算会话/子代理 → 停止 reader/连接 → join 全部插件自有线程。

## 失败路径与不变量

- SDK 协议面没有 cancel；应答等待由独立 `fr-sdk-answerer` 激活承担，`fr-sdk` 实例锁在等待期间空闲；工具 abort 经 `sdk-startup#answer-cancel` 以 `tool` cause 取消并写 `user-question.cancelled`；会话处置/关停取消语义保持不变。
- 坏行不得杀死连接；处理器失败统一 `-32603`；用户问题取消/关停不悬挂，迟到应答被忽略。
- 通知顺序是契约：on_event 外来回调只入队，绝不直接 require/emit。
- 启动就绪边界：宿主在树 join 收敛后才中继 facts，因此接到 `initialize` 时组合已稳定。
- 锁中毒必须恢复，避免单会话 panic 拖死整个 server。

## 测试与合约

- `cargo test -p fr-sdk`。
- e2e：`cargo test -p fr --test sdk_flow`（真实装配 + stdio 会话）。
- 主合约：`task-req-fr-sdk-sdk-json-rpc.spec.md`（REQ-FR-SDK）；Phase 10 切片合约 `task-req-fr-phase10-sdk-parity.spec.md`。
