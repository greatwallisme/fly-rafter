---
kind: requirement
id: REQ-FR-WEB-SESSION-STREAM
title: "Web session stream 面（M5 W2-c1 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, session, stream]
---

## Problem

Web 端的 session **stream** 面（附录 v3 §8.1 的 `follow`、§6.1 的 mux 逻辑流；dsh `api/session-controller/src/history.ts` 的 `SessionHistoryController.page/follow` 与 `api/agent` 的 `assistant-stream.ts`）。W2-b 已交付 16 个 unary 方法，W2-c 交付其余三条：`session.follow`（stream）、`session.control`（stream）、`session.attachment`（multipart）。本需求锁定 **W2-c1**：让 RPC 面在真实装配下第一次真正可达（描述符注册从未发生的功能洞）、为 mux 引入下行推送通道（现有协议是严格请求-应答，stream 帧无路可走）、并交付 `session.follow` 的 snapshot + durable 事件 + assistant-stream 三形帧。`session.control` 与 `session.attachment` 归 W2-c2。

## Requirements

- [REQ-FR-WEB-SESSION-STREAM-1] 描述符注册 MUST（附录 §6.2/§9.1 行 4；W2-a 条款 2 的实现缺口）：`fr-web-api` 在 attach 事件里、`grant('typertGateway','webApi')` 成功之后，经 `typertGateway#register-endpoint` 逐条注册它导出的每一个方法描述符（W2-b 的 16 个 unary + 本片的 `follow` stream），注册载荷的 `mode`/`parameters`（`wire`/`required`/`schema`）/`resources` 与各方法实际读取的 wire args 一致；任一注册失败即 attach 失败并写 stderr 诊断（dylib ABI 无拒绝文本通道）。注册必须真实发生：boot 之后网关描述符表非空，`POST /api/session/list` 抵达 `webApi#rpc-call` 而不是 `gateway/invocation-unavailable`。
- [REQ-FR-WEB-SESSION-STREAM-2] mux 下行推送 MUST（附录 §6.1 的缺口补全；载体持 socket 判例）：网关新增选择子 `typertGateway#mux-poll`——请求 `{streamIds:[string]}` 只含该 socket 打开过的 id，应答 `{downlinks:[frame], closed:[string]}`；`downlinks` 是这些流自上次 poll 以来所有待发下行帧按入队序拼接，`closed` 是已经服务端终止（`end`/`error` 已入队）的 id。网关为每个 live 逻辑流维护一条待发队列，`open` 一个 stream 端点时由该端点的首帧 pump 入队，`cancel`/settle 即丢弃队列，`mux-close` 即清空该 socket 全部流。载体 `fr-web` 在 mux 循环里：只要有 live 流就每 `POLL_TICK_MS`（16ms）poll 一次，每次收到上行帧之后也 poll 一次；无 live 流时退回心跳节拍（不改心跳语义）。写帧顺序与入队序一致；poll 应答不可解析即结束该 socket（诊断文本）。
- [REQ-FR-WEB-SESSION-STREAM-3] `session.follow` 帧流 MUST（附录 §8.1；dsh `history.ts` `follow` 逐函数）：`follow` 是 `mode=stream` 端点，wire args 为 `{address, maxMessages?, turnWindow?, assistantStream?}`；`address` 的 `kind` 为 `session` 时按 `sessionId`、`subagent` 时按 `childSessionId`（且 `parentSessionId` 必须与日志头 `parentSession` 一致，否则 `subagent/unauthorized`），会话缺失 → `session/not-found`（`subagent` 为 `subagent/not-found`）。首帧 `{type:'snapshot', header, cursor, records, hasMore, projections, assistantStream?}`：`cursor` 为日志最大 seq（空日志 `-1`），`records`/`hasMore` 与 `page` 同一分页函数同参计算，`projections` 为 `{asOfSeq, values}`（无投影时 `{asOfSeq:cursor, values:{}}`），`assistantStream` 仅在请求 `assistantStream:true` 时出现（`{revision, activeAttempt?}` 的折叠快照）。后续 durable 帧逐条 `{type:'event', event}`，seq 必须从 `cursor+1` 起连续，跳号即 `gateway/internal`（`session event stream skipped seq N`）；`assistantStream:true` 时额外下发 `{type:'assistant-stream', frame}` 无游标帧（`start.startedAfterSeq` = 该帧观测时的已提交 seq）。
- [REQ-FR-WEB-SESSION-STREAM-4] assistant-stream 折叠 MUST（dsh `assistant-stream.ts`）：网关 listen `agent/assistant-stream`（batch 载荷 `{sessionId, frames}`），按 dsh `SessionAssistantStreamAccumulator` 语义折叠为 per-session `{revision, activeAttempt?}`——`start` 且 `revision==1` 且当前 `revision!=0` 时先重置；`revision != current+1` 记为断代（清 `activeAttempt`、置 `dirty`、采纳新 `revision`）；连续 `start`/`chunk`/`end` 维护 attempt 的 `attemptId`/`startedAfterSeq`/`turn`/`step`/`nextIndex`/`stream`（`chunk.index != nextIndex` 即放弃 attempt）。`follow` 开流时以该折叠的快照作答 `snapshot.assistantStream`，此后只下发 `ordinal` 大于开流切点的帧（同一 attempt 既在基线里又重复下发属错误）。`agent/disposed` 等价事件（`session/disposed`）清除该 session 的折叠。
- [REQ-FR-WEB-SESSION-STREAM-5] 装配与线程纪律 MUST：`follow` 的 durable 事件源是网关 listen 的 `session/event`（载荷含 `sessionId` 与完整 `event`），网关按 map 投递给已打开的 followers；`session/created` 时若该 id 有 follower 且持久化已前进，按快照游标补投后缀事件（dsh `snapshotEvents(snapshotCursor+1)`）。网关与适配器仍无自有线程；载体只新增 poll 节拍，不新增线程。`fr-web-api` 的 descriptor 静态 inject 集合不变；新增的 `mux-poll` 选择子在 `fr-wire` 与网关本地常量之间有等值钉测。

## Scenarios

Rule: REQ-FR-WEB-SESSION-STREAM-1 — 描述符注册

场景: 真实 boot 后描述符表非空且 unary 可达
  假设 web profile 真装启动完成
  当 对 `POST /api/session/list` 走网关 `/api` 座位
  那么 不答 `gateway/invocation-unavailable`；适配器被调用（描述符已注册）

场景: 注册失败即 attach 失败
  假设 `register-endpoint` 拒绝第一个描述符（未知 wire kind）
  当 attach
  那么 attach 返回失败（stderr 有诊断），此后该端点调用答 `gateway/invocation-unavailable`

场景: follow 以 stream 模式注册
  假设 attach 完成
  当 用 unary 路径调用 `session/follow`
  那么 `gateway/signature-invalid`（描述符 mode=stream）

Rule: REQ-FR-WEB-SESSION-STREAM-2 — mux 下行推送

场景: 无待发帧时 poll 为空
  假设 一条已 open 的流且队列空
  当 `mux-poll`
  那么 `downlinks` 与 `closed` 均为空，socket 不断

场景: 首帧 pump 入队并在 poll 取回
  假设 open 一个 stream 端点，其首帧为 snapshot
  当 `mux-poll` 该 streamId
  那么 取回该 snapshot 帧一次；再次 poll 为空（不重复）

场景: 结束流进 closed 且不再取舍
  假设 一条流已入队 `end` 帧
  当 `mux-poll`
  那么 取回 `end` 帧且该 id 出现在 `closed`；此后该 id 的 poll 不再返回帧

场景: cancel 与 mux-close 丢弃队列
  假设 一条流入队了若干帧后分别收到 `cancel` 帧 / socket 的 `mux-close`
  当 poll
  那么 不再返回该流的帧

场景: 载体 poll 节拍与写序
  假设 载体 socket 打开一条 live 流，网关随后入队两帧
  当 载体读超时 tick
  那么 载体 poll 并按入队序写回两帧（无上行帧也能下行）

Rule: REQ-FR-WEB-SESSION-STREAM-3 — session.follow

场景: snapshot 首帧
  假设 日志有 3 条事件，最大 seq=2，请求 `maxMessages:50`
  当 `session/follow` open
  那么 首帧 `snapshot` 的 `cursor=2`、`records`/`hasMore` 与 `page(throughSeq=2)` 一致、`projections.asOfSeq` 为整数

场景: 后续 durable 帧 seq 连续
  假设 follower 打开后日志追加 seq=3、4
  当 网关投递
  那么 依次收到 `{type:'event',event.seq:3}`、`{type:'event',event.seq:4}`

场景: seq 跳号即内部错误
  假设 follower 期望 seq=3 却收到 seq=5
  当 网关校验
  那么 对该流答 `gateway/internal`（message 含 `skipped seq 3`）并终止该流

场景: 会话缺失与子代理归属
  假设 未知 sessionId；另一情形 address.kind=subagent 但 parentSessionId 不匹配
  当 `session/follow`
  那么 前者 `session/not-found`；后者 `subagent/unauthorized`

场景: assistant-stream 基线仅在 opt-in 时出现
  假设 折叠有 revision=2 的活动 attempt
  当 分别以 `assistantStream:false`（缺省）与 `true` open
  那么 前者 snapshot 无 `assistantStream` 键；后者带 `{revision:2, activeAttempt:{...}}`

场景: assistant-stream 后续帧按切点过滤
  假设 开流时折叠 revision=2，此后收到 ordinal 大于切点的 chunk 帧
  当 网关投递
  那么 只下发改帧（`{type:'assistant-stream', frame}`），不小于等于切点的重复帧不下发

Rule: REQ-FR-WEB-SESSION-STREAM-4 — assistant-stream 折叠

场景: 断代重置活动 attempt
  假设 折叠在 revision=5 有活动 attempt
  当 收到 `start` 且 revision=1
  那么 活动 attempt 清空，revision 归 1，后续 chunk 另起 attempt

场景: chunk 索引不连续放弃 attempt
  假设 活动 attempt 的 `nextIndex=2`
  当 收到 `chunk.index=4`
  那么 活动 attempt 清空（该 attempt 作废），revision 照常推进

场景: session/disposed 清除折叠
  假设 某 session 有折叠快照
  当 收到 `session/disposed`
  那么 该 session 的折叠被移除（后续 follow 的 snapshot 无 assistantStream 活动 attempt）

Rule: REQ-FR-WEB-SESSION-STREAM-5 — 装配与线程纪律

场景: 网关投递 durable 事件给 follower
  假设 一条 follower 打开且网关 listen 到该 session 的 `session/event`
  当 事件到达
  那么 该事件入该 follower 的待发队列（别的 session 的 follower 不受影响）

场景: session/created 补投后缀
  假设 follower 的快照游标为 2，随后该 id 的 `session/created` 携带 seq=3 的后缀
  当 网关处理
  那么 补投 seq=3 的事件（不跳过）

场景: mux-poll 选择子等值
  假设 fr-wire 的常量与网关本地常量
  当 比较
  那么 两者相等且 `mux-poll` 不与其他选择子冲突

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-GATEWAY

## Source Trace

- doc/appendix-web-v3.md §6.1（逻辑流）、§8.1（session 19 方法，follow/control 的 stream 形态）、§12 W2、§13 验收 1（浏览器流式渲染）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/{history,assistant-stream,types}.ts、packages/api/gateway/src/stream-server.ts、packages/api/agent/src/assistant-stream.ts
- 拆出于 REQ-FR-WEB-SESSION 条款 5 的后续切片（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；`control`/`attachment` 归 W2-c2
- 描述符注册缺口：W2-a 条款 2 已定「适配器在 attach 后逐条注册」，但实现与测试均未落地——本片补实现、补真装配探点
- confidence: high（dsh 源码逐函数锚定；mux-poll 为跨 FFI 不可推送事实下的载体拉取设计，语义与 dsh async iterator 等价）
