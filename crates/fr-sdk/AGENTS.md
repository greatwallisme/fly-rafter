# fr-sdk（crates/fr-sdk/）

SDK 服务器入口（M4）：ndjson JSON-RPC 2.0 over stdio，会话生命周期、通知与进程级关停。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`sdk-startup`。
- inject：`agent`, `working-directory`, `attachments`, `llm`, `subagents`。
- listen：`agent/status`, `agent/error`, `session/event`, `subagent/start`, `subagent/end`。

## 关键文件

- `src/engine.rs` — 协议引擎：按 `\n` 切帧、UTF-8 跨读边界、每请求处理线程、出站通知面。
- `src/server.rs` — 七个请求方法、会话表、route 状态、single-flight 关停。
- `src/session.rs` — 每会话记录：事件镜像（状态字/seq 水位）、live 失败闩、并发创建槽。
- `src/notify.rs` — 通知桥：组合事件经单一 worker 严格有序转成 server→client 帧；`on_event` 只入队。
- `src/content.rs` — prompt 内容准入（inline image 先入附件存储）。
- `src/link.rs` — 跨插件 seam：require 仅在插件自有线程执行。
- `src/config.rs` — `max-tokens-as-success` 部署键与环境映射。
- `fr_wire::sync`（`src/lib.rs` re-export）— 毒性容忍锁。
- `src/wire.rs` — 插件身份、`sdk-startup`、退出事件与 descriptor。

## 数据流与状态机

- stdio 行 → engine（坏行忽略，handler 失败 `-32603`）→ server 方法 → 会话表。
- `initialize` 校验 route；会话惰性创建并做并发创建去重；重叠 prompt 排队；等待覆盖子孙会话。
- 组合事件 → notify worker（按内核派发顺序严格串行；`session.event` 帧先写出再推进 seq 水位）→ 客户端通知；agent/status 翻转与 subagent started/finished 按 dsh 映射。
- 关停：single-flight，停止 reader → 停止通知桥 → join 全部插件自有线程。

## 失败路径与不变量

- SDK 协议面没有 cancel，也没有审批应答面（dsh 口径，PRD 18.4）。
- 坏行不得杀死连接；处理器失败统一 `-32603`。
- 通知顺序是契约：on_event 外来回调只入队，绝不直接 require/emit。
- 启动就绪边界：宿主在树 join 收敛后才中继 facts，因此接到 `initialize` 时组合已稳定。
- 锁中毒必须恢复，避免单会话 panic 拖死整个 server。

## 测试与合约

- `cargo test -p fr-sdk`。
- e2e：`cargo test -p fr --test sdk_flow`（真实装配 + stdio 会话）。
- 主合约：`task-req-fr-sdk-sdk-json-rpc.spec.md`（REQ-FR-SDK）。
