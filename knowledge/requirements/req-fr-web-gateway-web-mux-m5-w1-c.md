---
kind: requirement
id: REQ-FR-WEB-GATEWAY
title: "Web 网关 mux 协议面（M5 W1-c 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, gateway]
---

## Problem

Web 网关的 mux 协议面（附录 v3 §6 与 §12 W1-c）：浏览器与 Host 之间唯一的流传输 `/api/remote.mux` 承载四型上行/三型下行 JSON 文本帧、每逻辑流独立可取消、每流 262144 字节 uplink 预算、`$events` 内部事件流（ready/emit/waterfall/cancel 与 `$events/result` 回执）、以及 `typert` 等价的 exact-named-args 校验层。socket 的物理面属载体 `fr-web`（W1-a/W1-b 已确立：载体持全部 socket，含 TLS 会话与升级后的 RFC6455 帧层），协议面属本 crate——两者以「载体每收一帧调一次网关端点、网关回下行帧与可选的关闭指令」往返，不引入第二条通道。RPC 方法注册表与业务派发桥属 W1-d；access 策略机制属 REQ-FR-WEB-REMOTE-ACCESS。本需求是 `REQ-FR-WEB` 的网关切片——拆出为独立需求，使 W1-c 合同恰好对应一个就绪工作单元（agent-spec 的 `requirement-multiple-specs` 规则），其合同为 `task-req-fr-web-w1c-gateway.spec.md`。

## Requirements

- [REQ-FR-WEB-GATEWAY-1] mux 帧协议 MUST（附录 §6.1，fr-web-gateway 承载；wire 逐字）：WS 路由 `/api/remote.mux`；浏览器上行四型 `{type:'open',streamId,endpoint,payload}` / `{type:'item',streamId,value?}` / `{type:'end',streamId}` / `{type:'cancel',streamId}`，Host 下行三型 `{type:'item',streamId,value?}` / `{type:'error',streamId,error:{code,message,details}}` / `{type:'end',streamId}`，全部 JSON 文本帧；字段集合**精确**（多一个键即非法帧）；binary 帧 `close(1003,'text messages required')`，非 JSON / 非法帧 / 对同 streamId 的重复 `open` → `close(1008,'invalid Remote stream request')`；每逻辑流独立可取消；downlink 结算后即归还 uplink（未读 item 丢弃）；**已离开表的流**（已结束/已取消）后续 `item`/`end`/`cancel` 静默丢弃（重复 `open` 是唯一关闭 socket 的协议违规）。
- [REQ-FR-WEB-GATEWAY-2] uplink 预算与失败帧 MUST（附录 §6.1）：每流 `stream-inbox-bytes`（默认 262144）按**整条 WS 文本帧 UTF-8 字节**计（含 frame overhead）；溢出以 `gateway/uplink-overflow` 失败、`end` 之后再来 item 以 `gateway/protocol` 失败，两者都以 `error` 帧下发且 **socket 不断**；行内细节带 `endpoint`。
- [REQ-FR-WEB-GATEWAY-3] `$events` 内部端点 MUST（附录 §6.1）：`open` 的 `payload` 必须恰为 `{args:{}}`（否则 `gateway/arguments-invalid`）；事件源缺席 → `gateway/service-unavailable`；开流即归还 uplink（item 丢弃）；首帧 `{type:'ready',clientId,host:{home}}` 先于一切事件；下行 `{type:'emit',event,args}` / `{type:'waterfall',event,eventId,agentId,request}` / `{type:'cancel',eventId}`；`$events` 与 `$events/result` 都要求 `peer.interactions==='answer'`（否则 `gateway/interactions-forbidden`）；`$events/result` 还要求 owner principal（否则 `gateway/invocation-unavailable`），且回执必须来自持有该事件流的**同一 Peer**（否则 `gateway/interactions-forbidden`）；waterfall 结算：`{kind:'next'}` 且仍有其它投递方时不下发结算、`{kind:'result',value?}` 结算、`{kind:'rejected',error:{name,message,code?,details?}}` 取消；校验函数逐字移植（`parseRemoteEventResult` 的 exact-keys 与 JSON 值判据）。
- [REQ-FR-WEB-GATEWAY-4] schema gate MUST（附录 §6.2）：每 RPC 端点以 **fr-schema 为唯一校验引擎**（PRD CONFIG-3 判例）声明描述符；`exact named args` = 收到对象按描述符白名单**剔除**未声明字段（dsh 的 express 语义）再逐字段校验；类型/必填失败 `gateway/input-invalid`（details 带 `field` 路径）；校验产物即派发入参；`lookup` 身份（`agentId`/`sessionId`）按 wire 值参与 access 资源解析但**不经** JSON 值校验；SRC dev-fallback 臂**不移植**（strict 全覆盖后不可达）；取消感知方法的 `signal` 由 mux 注入为最后参数，非 wire 字段。
- [REQ-FR-WEB-GATEWAY-5] 装配与线程纪律 MUST：description 静态 inject 恰 `[webServer, connection, remoteAccess]`；载体在 upgrade 前经 `connection#admit-socket` 取得 Peer（`401`/`403`/`409` 由载体写出 HTTP 拒绝应答）；网关**不持有 socket**，每帧一次 `require` 往返；插件自有线程全部在 `teardown` 返回前 join；未知方法 fail-loud（`STATUS_FAILED` + JSON error 体）。

## Scenarios

Rule: REQ-FR-WEB-GATEWAY-1 — 帧协议与流生命周期

场景: 四上行与三下行逐字校验
  假设 上行文本分别为 `{"type":"open","streamId":"s1","endpoint":"session.follow","payload":{}}`、`{"type":"item","streamId":"s1","value":1}`、`{"type":"end","streamId":"s1"}`、`{"type":"cancel","streamId":"s1"}`、缺 `streamId` 的 open、多带一个键的 item
  当 网关解析每条文本
  那么 前四条逐个归属四种上行型；缺 `streamId` 与多键者都判非法帧（`close(1008,'invalid Remote stream request')` 的判据）

场景: binary 帧与非 JSON 帧的关闭码
  假设 载体递入 binary 帧、递入 `not json`、递入 `{"type":"bogus","streamId":"s1"}`
  当 网关应答
  那么 binary 判 `1003 'text messages required'`；非 JSON 与未知 type 判 `1008 'invalid Remote stream request'`

场景: 已结束流的后续帧静默丢弃
  假设 流 `s1` 已 `end` 并离开交互表，随后又收到 `item`/`end`/`cancel` 帧；另一 `open` 用已离表的 `s1`
  当 网关处理
  那么 三条后续帧静默丢弃（不产生下行、不关闭）；重复 open 只在流仍在表时判 1008

场景: 重复 open 关闭 socket
  假设 流 `s1` 仍活跃时再发 `{"type":"open","streamId":"s1",...}`
  当 网关处理
  那么 应答 `close(1008,'invalid Remote stream request')`

Rule: REQ-FR-WEB-GATEWAY-2 — uplink 预算

场景: 溢出与 end 后 item 都以 error 帧收场且不断 socket
  假设 预算 262144；一条 item 帧整帧 262145 字节；另一条在 `end` 之后到达的 item
  当 网关计费
  那么 前者得 `gateway/uplink-overflow` error 帧、后者得 `gateway/protocol` error 帧；两者都不产生 close（socket 继续服务其它流）

场景: 预算边界与按整帧计费
  假设 预算 64 字节；一条整帧 64 字节的 item、一条整帧 65 字节的 item
  当 网关计费
  那么 64 字节收下、65 字节溢出（判据是整条文本帧字节而非 payload 字节）

Rule: REQ-FR-WEB-GATEWAY-3 — $events

场景: ready 帧先于一切事件
  假设 有事件源注册，客户端 open `$events` payload `{args:{}}`
  当 网关开流
  那么 首个下行帧即 `{type:'ready',clientId,host:{home}}`，且 `clientId` 非空

场景: payload 与事件源缺席的失败
  假设 open `$events` 的 payload 分别为 `{args:{}}`、`{args:{x:1}}`、`{}`；另在无事件源注册时 open
  当 网关开流
  那么 后三者都失败：payload 非空 args 与缺 args 都是 `gateway/arguments-invalid`，无事件源是 `gateway/service-unavailable`

场景: interactions 与 principal 双门
  假设 interactions=`none` 的 Peer open `$events`；interactions=`answer` 但 principal 非 owner 的 Peer 调 `$events/result`
  当 网关判定
  那么 前者 `gateway/interactions-forbidden`、后者 `gateway/invocation-unavailable`

场景: waterfall 回执必须来自同一 Peer
  假设 事件流 A 与 B 同属两个 Peer；waterfall 投给 A 的 Peer，回执由 B 的 Peer 提交
  当 网关结算
  那么 跨 Peer 回执被拒（`gateway/interactions-forbidden`），该事件保持未结算

场景: outcome 三形与非法 outcome
  假设 `$events/result` 载荷分别为 `{kind:'next'}`、`{kind:'result'}`、`{kind:'result',value:1}`、`{kind:'rejected',error:{name:'E',message:'m'}}`、`{kind:'rejected',error:{name:''}}`、`{kind:'bogus'}`
  当 网关校验
  那么 前四个合法；`name` 为空串与未知 `kind` 都判非法（`gateway/input-invalid`）

Rule: REQ-FR-WEB-GATEWAY-4 — schema gate

场景: exact named args 剔除未声明字段
  假设 描述符声明 `{streamId: string(required)}`；收到的 args 为 `{streamId:"s1", extra:1}`
  当 网关校验
  那么 未声明的 `extra` 被剔除、派发入参只含 `streamId`

场景: 缺必填与类型错带 field 路径
  假设 同描述符；args 分别为 `{}`、`{streamId:1}`
  当 网关校验
  那么 两者都失败 `gateway/input-invalid`，details 的 `field` 为 `streamId`

场景: 描述符 schema 形态全覆盖与未知形态即构造错误
  假设 描述符使用 string/integer/number/boolean/object/array/dict/union/any 八种形态；另一描述符写 `{"kind":"date"}`
  当 构建描述符
  那么 前者八种都能转成校验器；未知 kind 报构造错误（fail-loud，不接受静默放过）

Rule: REQ-FR-WEB-GATEWAY-5 — 装配面

场景: descriptor 静态边与未知方法
  假设 读取 descriptor；调用未定义方法 999
  当 检查
  那么 inject 恰为 `["webServer","connection","remoteAccess"]`、provide 恰为 `["typertGateway"]`；未知方法 `STATUS_FAILED` + JSON error 体

## Dependencies

- REQ-FR-WEB
- REQ-FR-WEB-CONNECTION
- REQ-FR-WEB-REMOTE-ACCESS

## Source Trace

- doc/appendix-web-v3.md §6（gateway：mux 逻辑流、schema gate、access 决策点、remote-events 白名单）、§9.1（fr-web-gateway 装配行）、§12 W1-c
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/gateway/src/{stream-protocol,stream-server,index,access,types,remote-error-codes}.ts
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）
- confidence: high（附录 v3 定稿；dsh gateway 2682 行 host 半逐函数锚定）

## Open Questions

None.
