---
kind: requirement
id: REQ-FR-WEB-TRANSPORT
title: "Web 传输客户端（M5 W1-e-2 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, frontend, transport, ws, rpc]
---

## Problem

浏览器侧需要与 fr 后端五缝（`/api` unary、`/api/remote.mux` mux、`/connect` token exchange）逐字对齐 dsh 的传输客户端（附录 v3 §10；dsh 真源四件：`packages/client/connection/src/client/rpc.ts` 的 fetch RPC 信封与响应校验、`client/connection.ts` 的 Connection generation 恢复梯、`api/gateway/src/client/stream-client.ts` 的 mux 逻辑流复用、`client/remote-events.ts` 的 `$events` generation source）。恢复梯数值是需求面的硬约束：500ms→1s→2s→4s→8s→10s 封顶持续、50–100% jitter、ready warn 3s 不取消、timeout 15s abort、`$events` 是唯一 generation 源、ended/错误/非 ready 开场/畸形帧任一 → generation 失效重连。fr 侧 web/ 是单工程不移植 cordis Context/typert，行为逐值对齐、结构按单工程重造。

## Requirements

- [REQ-FR-WEB-TRANSPORT-1] fetch RPC MUST（dsh rpc.ts 逐行为）：`POST api/<namespace>/<method>`（信封 `{type:'client-request',rpcId:<uuid>,method,payload:{args}}`，content-type application/json，`signal` 直传 fetch）；非 2xx → `transport failure for <channel>/<endpoint>: HTTP <status>`（carrier error）；multipart/form-data 应答按 dsh `parseBinaryResponse` 解析（顶层 `metadata` 信封 + `attachments[]` 按 `path` 逐段回填 bytes，未知字段/非 Blob part/placeholder 非 null → TypeError）；JSON 应答校验 `{type:'server-response',rpcId,result:{ok,value}|{ok:false,error:{code,message,details}}}`（type/rpcId/result 形不合法 → TypeError；rpcId 不匹配 → `rpcId mismatch for <endpoint>`）；endpoint 段校验（空/`.`/`..`/非法字符 → `invalid RPC target`）。
- [REQ-FR-WEB-TRANSPORT-2] mux 逻辑流 MUST（dsh stream-client.ts 逐行为）：单一物理 WebSocket（`/api/remote.mux`，https→wss），多逻辑流复用（`open{streamId,endpoint,payload}` / `item{streamId,value?}` / `end{streamId}` / `cancel{streamId}`）；服务端帧经流 inbox 分发（unknown streamId 静默丢弃、terminal 帧即停 uplink pump）；畸形下行帧（非文本/非 JSON/键集不符）→ 物理载体失败：fail 全部活跃流 + 关 socket 4002 `invalid Remote stream frame` → generation 失效重连；流终止未 terminal 时发 `cancel`；消费方 abort → inbox.fail 并停 pump。
- [REQ-FR-WEB-TRANSPORT-3] 恢复梯 MUST（dsh connection.ts 逐值）：`backoffCap(attempt)=min(10000, 500*2^max(0,attempt-1))`、`delay=cap/2+random()*cap/2`（50–100%）；ready warn 3s（只 console.warn 不取消）；ready timeout 15s（generation 取消重连）；generation 源 settle（ended）即进入下一 attempt；attempt 在 ready 后归零；手动 reconnect/reset 置 attempt=0 立即重试；sink 异常隔离（回调抛错只记日志不杀循环）。
- [REQ-FR-WEB-TRANSPORT-4] `$events` 唯一 generation 源 MUST（dsh remote-events.ts 逐行为）：`open('$events',{args:{}},signal)` 为唯一注册的 generation source；首帧必须 ready（`{type:'ready',clientId,host:{home}}` 键集精确，否则 generation 失败重连）；emit 帧 → 分发订阅回调（含 listener 异常隔离）；waterfall 帧 → 交付 UI 审批/提问组件并经 `connection.rpc.call('/api','$events/result',{args:{clientId,eventId,outcome}})` 应答（outcome `{kind:'next'}|{kind:'result',value?}|{kind:'rejected',error}`）；cancel 帧 → abort 对应 eventId 的在途交付；generation 信号 abort → 全部在途交付 abort、任务排空后 settle（进入重连）。
- [REQ-FR-WEB-TRANSPORT-5] 协议事实锚共享 MUST（2026-11-24 用户裁决：前端合约验证面=spec 绑 Rust 面）：`web/test-fixtures/` 落帧样本与恢复梯数值表（JSON），`web/src/transport/` vitest 与 Rust 侧钉测（`crates/fr/tests/web_frontend_contract.rs` 或就近 crate）共读同一文件——恢复梯 6 档 cap 值、mux 四上行/三下行帧样本、$events 三类帧样本、unary 信封样本在两侧断言同值；TS 行为测试（vitest，fake WebSocket/fake fetch）由 scripts/check-web.sh 承担，不进 agent-spec lifecycle。

## Scenarios

Rule: REQ-FR-WEB-TRANSPORT-1 — fetch RPC

场景: 信封与 rpcId 校验
  假设 fake fetch 返回 `{type:'server-response',rpcId:<其他 id>,result:{ok:true,value:1}}` 与合法回显两种
  当 `call('/api','session/list',{args:{}})`
  那么 rpcId 不匹配抛 `rpcId mismatch for session/list`；合法回显返回 `{ok:true,value}`；请求体信封四键精确且 method 等于 endpoint

场景: 非法目标与传输失败
  假设 endpoint 含 `..` 段；fake fetch 返回 HTTP 503 与 content-type multipart 两种
  当 call 时
  那么 `..` 抛 `invalid RPC target`；503 抛 `transport failure for /api/...: HTTP 503`；multipart 按 attachments path 回填（placeholder 非 null → TypeError）

Rule: REQ-FR-WEB-TRANSPORT-2 — mux 逻辑流

场景: 多流复用与 cancel
  假设 fake WebSocket；两个 open 后一个收到 end
  当 消费两个流
  那么 同一物理 socket 两流各自收帧；end 后该流泵停且 wire 上出现 cancel（若未自然终止）；消费方 abort 立即 inbox.fail

场景: 畸形帧物理失败
  假设 服务端推送非 JSON 文本
  当 帧到达
  那么 全部活跃流 fail、socket 以 4002 关闭、generation 失效（重连由恢复梯接管）；unknown streamId 的合法帧静默丢弃

Rule: REQ-FR-WEB-TRANSPORT-3 — 恢复梯

场景: 退避表与 jitter 边界
  假设 attempt=1..7
  当 计算 backoff
  那么 cap 依次 500/1000/2000/4000/8000/10000/10000（ms），delay 落 [cap/2, cap)；fixture 数值表与 Rust 侧同值

场景: warn 不取消、timeout 取消
  假设 ready 3.1s 到与 15s 不到两种
  当 等待 ready
  那么 3.1s 场景 warn 后正常 ready（generation 存活）；15s 场景 generation 被 abort 进入重连；ready 后 attempt 归零

Rule: REQ-FR-WEB-TRANSPORT-4 — $events generation

场景: ready 门与三类帧
  假设 下行序列分别为 emit/waterfall/cancel 与非 ready 开场（emit 先到）
  当 处理
  那么 非 ready 开场 → generation 失败重连；emit 分发订阅、waterfall 交 UI 并回 `$events/result`（outcome 三形逐字）、cancel abort 对应 eventId；畸形帧 → generation 失败

场景: generation 结束语义
  假设 `$events` 流自然 end
  当 source settle
  那么 全部在途 waterfall 交付 abort、任务排空、generation 失效重连（`$events` 是唯一 generation 源——session.follow 等业务流不注册 generation）

## Dependencies

- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-RPC
- REQ-FR-WEB-EVENTS
- REQ-FR-WEB-FRONTEND

## Source Trace

- doc/appendix-web-v3.md#10: 传输客户端数值面（恢复梯全数值）
- dsh 检出 687f282e: packages/client/connection/src/client/rpc.ts、client/connection.ts（backoffCap/backoffDelay/waitForReady）、api/gateway/src/client/stream-client.ts、client/remote-events.ts（parseRemoteEventReady/parseRemoteEventFrame）
- 2026-11-24 用户裁决: 协议事实锚=共享 fixture（web/test-fixtures/，Rust 与 vitest 共读）；TS 行为测试归 check-web.sh
- confidence: high（四真源逐行为转写；数值表为需求面硬约束）

## Open Questions

None.
