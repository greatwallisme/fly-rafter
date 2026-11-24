---
kind: requirement
id: REQ-FR-WEB-EVENTS
title: "Web $events 转发事件桥与 answerer 转发（M5 W2-d 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, events, waterfall, rpc]
---

## Problem

Web 端的跨宿主通知面：`$events` 逻辑流把宿主通知（`emit`）与作用域请求（`waterfall`）下发给浏览器，浏览器用 `$events/result` 回执。W1-c 已交付网关的 `$events` 帧协议、`EventHub`、`interactions` 门与结果校验，但**下发与回执两侧仍是存根**：`open_events` 把每个 generation 的 peer 硬编码为常量、把 `answers` 恒置 true（非 owner 也能收 waterfall）；`$events/result` 的 peer 恒为常量、owner/interactions 由客户端 payload 自报；`broadcast_event` 用恒拒的占位决策器且任何非 `global` 资源即判无效；`/api` 座位也还没有认领 `$events/result`（dsh `claimsEndpoint` 对它特判）。同时 `fr-web-api` 侧没有任何事件源：没有 register-events、没有白名单 listen、也没有 `api-session/*` 发射。本需求收口 W2-d，把两端接成真实链路：网关按真实 Peer 身份开门与回执、按真实策略过滤广播；`fr-web-api` 注册事件源、按 dsh 唯一白名单转发 28 条、并作为 approval/user-questions 的 answerer 把请求经 waterfall 下发、有界等待浏览器回执。

## Requirements

- [REQ-FR-WEB-EVENTS-1] `$events` 开流身份 MUST（附录 §6.1；dsh `openRemoteEvents`）：`$events` 的 open 必须读**载体外层帧**注入的 admitted Peer（`FramePayload.peer`），绝不读浏览器内层 payload（客户端可伪造内层 `peer`）；缺失外层 peer → 拒绝（`gateway/peer-disposed`，与 unary 座位、stream open 同一 fail-closed 规则），绝不当 owner；`interactions != answer` → `gateway/interactions-forbidden`；payload 必须恰为 `{args:{}}`，否则 `gateway/arguments-invalid`；事件源未注册 → `gateway/service-unavailable`。开流首帧恒为 `{type:'ready',clientId,host:{home}}` 先于任何事件；`clientId` 非空且唯一。

- [REQ-FR-WEB-EVENTS-2] waterfall 只发给 owner generation MUST（dsh `answers = peer.principal.kind === 'owner'`）：一条 generation 的 `answers` 由**开流 peer 的 principal** 决定，owner 为 true、非 owner 为 false；`start-waterfall` 只把 waterfall 帧投给 `answers=true` 的 generation，非 owner generation 永远收不到 waterfall（它只能收受 access 过滤的 emit）；`hasLiveClient` 只计 `answers=true` 的 generation（非 owner 广播流、裸 WS、已取消的流都不计）。

- [REQ-FR-WEB-EVENTS-3] `$events/result` 回执身份 MUST（附录 §6.1；dsh `dispatchRpc` 的 `$events/result` 特判）：`$events/result` 是 `/api` 座位认领的一个端点（它无描述符，须由座位特判，不等同普通 RPC）；回执的 Peer 取自**该 `/api` 请求携带的 admitted Peer**，绝不取 payload 自报字段；校验顺序逐条对齐 dsh：Peer 存在（缺失 → `gateway/peer-disposed`）→ `interactions==answer`（否则 `gateway/interactions-forbidden`）→ principal 必须为 owner（否则 `gateway/invocation-unavailable`，"only owner Peers answer forwarded Remote events"）→ 结果文档 `{clientId,eventId,outcome}` 逐字校验（`outcome` 为 `next` / `result`{可带 value} / `rejected`{error:{name,message,code?,details?}}，非法 → 输入无效）→ `clientId` 必须对应一条活动 generation（否则无此目标）→ 该 generation 的 peer 必须就是回执 Peer（否则 `gateway/interactions-forbidden`，"Remote event result belongs to another Peer"）；通过后按 `EventResult` 结算：`result`/`rejected` 立即结算，`next` 仅委派该 generation（无其它持有者时结算），向仍在持有该事件的其它 generation 广播 `cancel`。

- [REQ-FR-WEB-EVENTS-4] 广播按真实 access 过滤 MUST（附录 §6.4/§7；dsh `broadcastRemoteEvent`）：`broadcast-event` 接到适配器的 `{event,args,resources?}`；owner generation 全收；对非 owner generation，事件的资源由**该事件白名单条目声明的 resources reader** 解析（`session` 读会话 identity、无声明为 `global`），经真实 `remoteAccess#decide` 以动作名 `event:<name>` 整帧决策——允许则收整帧、拒绝或资源无效则对该 generation 丢弃（payload 永不修剪、绝不发占位帧）；解析或决策失败 MUST fail-closed 丢弃（不发、不广播全场）。无任何 answering generation 时广播为无操作且不报错。

- [REQ-FR-WEB-EVENTS-5] 事件源注册与白名单转发 MUST（dsh `apply` + `API_REMOTE_FORWARDED_EVENTS`）：`fr-web-api` 在装配期向网关注册事件源（`register-events`，携带宿主 home）、监听 dsh 唯一白名单（`packages/api/remotes/src/remote-events.ts`，28 条 = 2 waterfall + 26 emit）中的 **live 条目**，并把每次宿主 emit 转发为 `broadcast-event`；白名单条目分三类——live（转发，`commands/change`/`credentials/record-updated`/`credentials/reference-updated`/`goal/activation-changed` 等既有发射面）、fr 新发射（`api-session/added|removed|status|error|activity` 五条由本片在 `fr-web-api` 新发射、`settings/document-updated`/`schedule/changed`/`llm/adapters-updated` 等归后续切片）、死源/排除（`cordis/*`、`plugin-manager/*`、`plugin-market/changed`、`deepseek-account/*`、`agent-preset/selected`、`permission-presets/catalog-changed` 等）不监听、不转发、不写入客户端类型；白名单条目集合与资源声明 MUST 以 `fr-wire` 常量表承载，并以等值钉测对齐 dsh 真源。

- [REQ-FR-WEB-EVENTS-6] `api-session/*` 五条发射 MUST（dsh `session-controller/src/index.ts`）：`fr-web-api` 必须新发射五条带 `session` 资源的事件，载荷逐字对齐 dsh（`api-session/added` = 会话 summary；`api-session/removed` = `sessionId`；`api-session/status` = `(sessionId, running: bool)`；`api-session/error` = `(sessionId, message)`；`api-session/activity` = `(sessionId, updatedAt)`），触发面挂既有内核事件（`session/created`→added、`session/disposed`→removed、`agent/status`→status、`agent/error`→error、`session/event` 的 user 消息→activity），不得自造第二套会话状态源；发射失败 MUST NOT 影响内核事件的生产方（通知而非权威）。

- [REQ-FR-WEB-EVENTS-7] approval / user-questions answerer 转发 MUST（附录 §11.8；dsh `forwardWaterfall`）：`fr-web-api` 注册为 `approval` 与 `user-questions` 的 answerer（D31 grant 后经 `METHOD_REGISTER_ANSWERER` 注册端点）；收到 answerer 请求即向网关发起一条 `approval/request` / `user-questions/request` 的 `waterfall`（携带 agentId 与 wire-safe request），**有界等待**浏览器经 `$events/result` 回执：存活闸（teardown 立即 fail-closed）→ 短切片轮询 → 总预算兜底，全部非应答出口（stop/预算/断连）回 fail-closed delegate（审批 `{"answer":"delegate"}`、提问 `{"delegate":true}`）并写一行 stderr 说明出口；预算可注入（默认生产上限，钉测注入短预算）；等待期间 MUST NOT 持有网关锁或任何 dougong per-instance 锁（避免 `reentrancy_cycle`）；回执 `result` 解出答案词、`next`/`rejected`/断连按 fail-closed delegate；迟到回执（等待方已离开）不得静默丢弃。`userQuestions.answer`（unary）与 `attachWait`（stream）continued 路径归余量切片。

## Scenarios

Rule: REQ-FR-WEB-EVENTS-1 — $events 开流身份

场景: 开流使用载体 peer 而非内层声明
  假设 载体在外层帧注入 peer={principal:'owner'}，浏览器内层 payload 伪造 peer={principal:'other'}
  当 打开 $events
  那么 generation 的 peer 取外层 owner，ready 帧正常返回

场景: 缺失 peer 的开流 fail-closed
  假设 载体未在帧中注入 peer
  当 打开 $events
  那么 拒绝为 `gateway/peer-disposed`，绝不当作 owner

场景: interactions 非 answer 被拒
  假设 外层 peer 的 interactions 为 none
  当 打开 $events
  那么 `gateway/interactions-forbidden`

场景: 非空 payload 被拒
  假设 开流 payload 为 `{args:{x:1}}`
  当 打开 $events
  那么 `gateway/arguments-invalid`

Rule: REQ-FR-WEB-EVENTS-2 — waterfall 只发给 owner

场景: 非 owner generation 不收 waterfall
  假设 一个非 owner generation 与一个 owner generation 同时打开
  当 宿主发起一条 approval/request waterfall
  那么 只有 owner generation 收到 waterfall 帧

场景: hasLiveClient 只计 answering 的 owner 流
  假设 仅一个非 owner generation 打开
  当 查询 has-live-client
  那么 结果为 false；owner generation 打开后为 true

Rule: REQ-FR-WEB-EVENTS-3 — $events/result 回执身份

场景: 非 owner 回执被拒
  假设 一条非 owner generation 已打开
  当 该 Peer 发 $events/result
  那么 `gateway/invocation-unavailable`（only owner Peers answer）

场景: 异 Peer 回执被拒
  假设 generation 由 Peer A 打开，Peer B 发同一 clientId 的回执
  当 处理 $events/result
  那么 `gateway/interactions-forbidden`（belongs to another Peer）

场景: 同 Peer owner 回执结算
  假设 owner generation 收到一条 waterfall，同 Peer 回执 outcome=result
  当 处理 $events/result
  那么 事件结算、其它持有该事件的 generation 收到 cancel

场景: next 委派且无其它持有者时结算
  假设 只有一条 generation 持有该 waterfall
  当 它回执 outcome=next
  那么 该事件结算（cancel 回到该 generation）

Rule: REQ-FR-WEB-EVENTS-4 — 广播 access 过滤

场景: owner 全收
  假设 owner generation 打开
  当 广播一条带 session 资源的事件
  那么 owner generation 收到整帧

场景: 非 owner 被拒则丢弃
  假设 非 owner generation 未被允许某会话，广播该会话资源的事件
  当 广播
  那么 该 generation 不收该帧（无占位帧、payload 不修剪）

场景: 决策失败 fail-closed
  假设 remoteAccess 决策返回错误
  当 广播到非 owner generation
  那么 该 generation 不收该帧，owner 仍收

Rule: REQ-FR-WEB-EVENTS-5 — 白名单转发

场景: live 条目转发为 broadcast
  假设 宿主 emit `commands/change`
  当 事件源收到
  那么 fr-web-api 向网关发一条 `commands/change` 的 broadcast-event

场景: 死源条目不转发
  假设 宿主有 `cordis/request-run` 之类死源事件
  当 检查事件源监听集合
  那么 该类事件不被监听、不转发

Rule: REQ-FR-WEB-EVENTS-6 — api-session 五条发射

场景: 会话创建发射 added
  假设 内核发出 `session/created`
  当 fr-web-api 处理
  那么 发射 `api-session/added` 携带会话 summary

场景: 状态翻转发射 status
  假设 内核发出 `agent/status` status=running
  当 fr-web-api 处理
  那么 发射 `api-session/status` 载荷为 (sessionId, true)

Rule: REQ-FR-WEB-EVENTS-7 — answerer 转发

场景: 审批请求经 waterfall 下发并有界等待
  假设 一条 approval answerer 请求到达、浏览器 owner generation 打开
  当 转发
  那么 网关产出 approval/request waterfall，等待浏览器回执后以答案词应答

场景: 非应答出口 fail-closed delegate
  假设 预算耗尽或 teardown 发生时仍无回执
  当 转发等待结束
  那么 审批回 `delegate`（提问回 `delegate`），并写一行 stderr 说明出口

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-REMOTE-ACCESS
- REQ-FR-WEB-SESSION

## Source Trace

- doc/appendix-web-v3.md §6.1（$events 逻辑流、ready/emit/waterfall/cancel、$events/result 校验）、§6.4（remote-events 白名单 28 条）、§7（event:<name> 动作名、整帧决策、拒则丢弃）、§11.8（白名单逐条 fr 提供方审计）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/gateway/src/{index.ts,stream-protocol.ts,client/remote-events.ts}（openRemoteEvents、broadcastRemoteEvent、dispatchRpc 的 $events/result 特判、deliverRemoteEvent、receiveRemoteEventResult）、packages/api/remotes/src/{remote-events.ts,index.ts}（API_REMOTE_FORWARDED_EVENTS、remoteEventSource、forwardWaterfall）、packages/api/session-controller/src/index.ts（api-session/* 五条发射触发面）
- 拆出于 REQ-FR-WEB-GATEWAY 的 W1-c 存根后续（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；W1-c 已交付帧协议与 EventHub，网关身份/策略接线归本片
- fr 侧缺口：网关 open/result/broadcast 三处存根（硬编码 peer、恒拒决策器、资源恒无效）；fr-web-api 无 interaction 模块、无事件源、无 api-session 发射
- confidence: high（dsh 源码逐函数锚定；answerer 有界等待形状沿用 PRD 19.2 条 58 既定三件套）
