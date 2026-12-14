---
kind: requirement
id: REQ-FR-WEB-RPC
title: "Web RPC 派发桥（M5 W2-a 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, rpc]
---

## Problem

Web 端的 unary RPC 传输面（附录 v3 §8.6 与 §12 W2 的骨架部分）：浏览器对 `/api/<namespace>/<method>` 发 POST `{type:'client-request',rpcId,method,payload:{args}}`，Host 在 `/api` prefix 座位上完成信封校验、描述符解析、exact named args 校验、access 决策，再派发给聚合适配器 `fr-web-api` 得到结果，并按 dsh 的 `{type:'server-response',rpcId,result}` 封套（含 binary 的 multipart 投影）作答。这一层是 dsh `api/gateway` 的 `dispatchRpc`/`invokeRpc`/`prepareInvocation` 与 `client/connection` 的 `rpcFetchHandler`/`fullResponse` 的逐函数对位，且必须落在既有的「载体持 socket、网关持协议、适配器持业务」三面判例之内：载体 `fr-web`（W1-a）只把已准入的请求交出去，网关 `fr-web-gateway`（W1-c）已持描述符注册表与 access 决策点，`fr-web-api`（W1-d）已持 `/api` 的 exact 路由与领域读面。本需求只锁定**传输与校验骨架**：各 namespace 的业务方法（session 19 方法、commands/goals/userQuestions 等）、上传两路与事件桥属后续切片，使本合同恰好对应一个就绪工作单元，其合同为 `task-req-fr-web-w2a-rpc-bridge.spec.md`。

## Requirements

- [REQ-FR-WEB-RPC-1] `/api` RPC 座位 MUST（附录 §8.6；dsh `rpc-host.ts` `rpcFetchHandler` 逐字）：网关在 `webServer` 上注册 `prefix` 形状的 `/api` 路由，其 handler 端点接收载体交来的 `RouteRequest` 并作答 `RouteReply`；非 `POST` 或端点段不合法（空段、`.`、`..`、含 `[A-Za-z0-9_$.-]` 之外的字符）→ 404 `not found`；`content-type` 去除参数后不是 `application/json` → 415 `content type must be application/json`；体不是 JSON → 400 `body is not JSON`；信封必须是精确的 `{type:'client-request',rpcId:string,method:string,payload}`（多键/缺键/类型错 → 400，且可解出 `rpcId` 时以 `{type:'server-response',rpcId,result:{ok:false,error:{code:'gateway/bad-request',message:'invalid client-request message',details:{issues:[...]}}}}` 作答，否则 `rpcId` 用常量 `invalid-request`）；信封 `method` 与路径端点不一致 → 同封套 `gateway/bad-request`（message `method "<m>" does not match endpoint "<e>"`）；成功作答 `{type:'server-response',rpcId,result:{ok:true,value?}}`（业务结果为 void/缺席时不带 `value` 键），失败作答 `{type:'server-response',rpcId,result:{ok:false,error:{code,message,details}}}`；handler 自身抛错 → 500 `handler failure: <detail>`。
- [REQ-FR-WEB-RPC-2] 描述符注册与 schema gate MUST（附录 §6.2/§8.6）：适配器在 attach 后经 `typertGateway#register-endpoint` 逐条注册端点描述符（`{namespace,method,mode,parameters[{wire,required,schema}],resources?,cancellation?}`），注册时即把每个参数的 wire schema 转换为 `fr_schema::Schema` 并证明可转换（未知 kind 是注册期错误，不接受）；调用时先按键集精确校验（dsh `assertExactArguments`：未声明键与缺必填键均 `gateway/arguments-invalid`，**不**剔除，`details.field` 为首个违规键），再逐字段以 `fr-schema` 校验（PRD CONFIG-3 判例：不引入第二套校验逻辑）——`args` 不是对象 → `gateway/internal`（dsh `remoteRequest` 普通错误）；类型不符 → `gateway/input-invalid` 且 `details.field` 为该 wire 字段；未注册端点的描述符解析 → `gateway/invocation-unavailable`；unary 调用命中 `mode=stream` 描述符（或反之）→ `gateway/signature-invalid`。
- [REQ-FR-WEB-RPC-3] access 决策 MUST（附录 §6.3；dsh `prepareInvocation` 顺序）：顺序固定为「Peer 存活 → 描述符解析 → exact named args → 校验 → **access decide** → 派发」，任何被拒调用都不得触达适配器；`gateway/peer-disposed` 用于已释放的 Peer；owner principal 恒放行；非 owner 的 `remoteAccess` 服务失败 → `remote-access/denied`（`details.reason='policy-failed'`，fail-closed），策略拒绝 → `remote-access/denied` 且 `details={action, reason}`；资源无法解析 → 拒绝（`reason='resource-invalid'`）。owner 判定与交互能力来自 `connection` 服务在载体 admission 时给出的 Peer 快照，不得由请求体自报。
- [REQ-FR-WEB-RPC-4] 派发与结果投影 MUST（附录 §2/§8.6）：网关把 `{endpoint, args, principal, rpcId}` 交聚合适配器 `webApi#rpc-call`（一个 face 承载全部 namespace：附录 §9.1 行 4 明确 fr-web-api 是「RPC 适配器聚合」），适配器应答 `{ok:true,value?,attachments?}` 或 `{ok:false,error}`；`attachments` 按 dsh `fullResponse` 投影为 `multipart/form-data`——`metadata` 部件是信封 JSON，其中 `attachments` 表在**顶层**（`[{path, codec:'bytes', part:'bytes-<i>'}]`，dsh `fullResponse`），每个字节部件以 `bytes-<i>` 命名；无附件时作答纯 JSON（`content-type: application/json`）；适配器返回的失败封套原样透传（业务错误码不被网关改写）；适配器调用失败（服务不可达）→ `gateway/service-unavailable`；适配器内部 panic/不可解析应答 → `gateway/internal`。
- [REQ-FR-WEB-RPC-5] 装配与线程纪律 MUST：`fr-web-gateway` 以其静态 inject 的 `webServer` 注册 `/api` prefix 路由；`fr-web-api` 在 attach 事件（全部行 committed 之后）里先 `grant('typertGateway','webApi')` 再注册描述符，从而网关可单向 `require` 聚合适配器（dylib 实例调用不可重入，适配器绝不在同一请求内回调网关）；descriptor 静态 inject 集合不变（网关 `[webServer, connection, remoteAccess]`，适配器 `[connection, typertGateway, fs, attachments, session-persistence]`）；网关与适配器均无自有线程；未知方法 fail-loud（`STATUS_FAILED` + JSON error 体）；`fr-wire` 承载两端共享的错误码常量与该 face 的选择子。

## Scenarios

Rule: REQ-FR-WEB-RPC-1 — /api RPC 座位与信封

场景: 非 POST 与非法端点的 404
  假设 请求分别为 `GET /api/session/list`、`POST /api/session//list`、`POST /api/session/../list`、`POST /api/session li st`
  当 网关的 /api 座位收到
  那么 全部 404 `not found`，且不进入信封解析

场景: content-type 与体解析的 415/400
  假设 请求分别为 `content-type: text/plain`、`content-type: application/json; charset=utf-8` 但体为 `not json`
  当 网关收到
  那么 前者 415 `content type must be application/json`；后者 400 `body is not JSON`

场景: 信封精确键集与 bad-request 封套
  假设 体分别为缺 `rpcId`、多带一个键、`type` 为 `server-response`、`rpcId` 非字符串
  当 网关校验
  那么 全部以 `gateway/bad-request`（message `invalid client-request message`、`details.issues` 非空）作答；可解出 `rpcId` 时回显之，否则为 `invalid-request`

场景: method 与端点不一致
  假设 信封 `method` 为 `session/list` 而路径端点为 `session/page`
  当 网关校验
  那么 作答 `gateway/bad-request`，message 为 `method "session/list" does not match endpoint "session/page"`

场景: 成功与失败封套形状
  假设 适配器分别答复 `{ok:true,value:{items:[]}}`、`{ok:true}`（void）、`{ok:false,error:{code:'session/x',message:'m',details:{}}}`
  当 网关作答
  那么 依次为带 `value` 的成功封套、不带 `value` 键的成功封套、原样透传的失败封套（`code` 不被改写）

Rule: REQ-FR-WEB-RPC-2 — 描述符注册与 schema gate

场景: 注册期拒绝未知 wire kind
  假设 描述符参数 schema 为 `{"kind":"bogus"}`
  当 注册端点
  那么 注册失败（错误文本含构造失败原因），该端点保持未注册

场景: exact named args 剔除未声明字段
  假设 描述符声明 wire 字段 `sessionId`（必填 string），调用 args 额外带 `extra:1` 与合法 `sessionId`
  当 校验
  那么 校验产物只保留 `sessionId`（未声明字段被剔除），调用继续

场景: 缺必填与类型不符的 input-invalid
  假设 调用缺 `sessionId`；另一调用 `sessionId` 为数字
  当 校验
  那么 均为 `gateway/input-invalid` 且 `details.field = "sessionId"`

场景: 非对象 args
  假设 调用 `args` 为数组或字符串
  当 校验
  那么 `gateway/arguments-invalid`

场景: 未注册端点与 mode 不符
  假设 调用未注册的 `session/bogus`；对 `mode=stream` 端点走 unary 派发
  当 网关解析描述符
  那么 前者 `gateway/invocation-unavailable`；后者 `gateway/signature-invalid`

Rule: REQ-FR-WEB-RPC-3 — access 决策

场景: owner 恒放行且不触达策略
  假设 admission 给出 owner principal
  当 调用任一已注册端点
  那么 直接派发，`remoteAccess` 不被询问

场景: 策略服务失败 fail-closed
  假设 非 owner 调用且 `remoteAccess` 不可达或抛错
  当 决策
  那么 `remote-access/denied`，`details.reason='policy-failed'`，适配器未被调用

场景: 策略拒绝带动作与原因
  假设 非 owner 调用且策略返回拒绝（reason `no-grant`）
  当 决策
  那么 `remote-access/denied`，`details={action:'<ns>/<method>', reason:'no-grant'}`

场景: 决策在参数校验之后
  假设 非 owner 调用，args 违反描述符
  当 处理
  那么 先得 `gateway/input-invalid`，策略未被询问

场景: 已释放 Peer
  假设 Peer 已 release 后再发请求
  当 网关处理
  那么 `gateway/peer-disposed`

Rule: REQ-FR-WEB-RPC-4 — 派发与结果投影

场景: 聚合派发携带端点与已校验参数
  假设 一次合法调用
  当 网关派发
  那么 适配器收到 `{endpoint:'<ns>/<method>', args:<已剔除校验后的对象>, principal, rpcId}`，且 `args` 中不含未声明字段

场景: binary 结果按 multipart 投影
  假设 适配器答复带一个 `attachments` 条目（path `["data"]`、字节 `<bytes>`）
  当 网关作答
  那么 响应 `content-type` 为 `multipart/form-data`，含 `metadata` 部件（信封 JSON，`result.attachments[0]` 为 `{path:["data"],codec:'bytes',part:'bytes-0'}`）与 `bytes-0` 字节部件

场景: 无附件时纯 JSON
  假设 适配器答复不带 `attachments`
  当 网关作答
  那么 `content-type` 为 `application/json`

场景: 适配器不可达与内部失败
  假设 适配器服务不可达；另一情形适配器答复不可解析
  当 网关派发
  那么 前者 `gateway/service-unavailable`；后者 `gateway/internal`

Rule: REQ-FR-WEB-RPC-5 — 装配与线程纪律

场景: 网关注册 /api 前缀路由
  假设 网关激活并收到 attach 之后的适配器注册
  当 载体派发 `/api/session.list`
  那么 由网关的 `/api` prefix 路由承接（不是任何 exact 路由），exact 路由（如 `/api/file`）仍优先命中

场景: 惰性授权与描述符注册次序
  假设 适配器在 attach 里先 `grant('typertGateway','webApi')` 再注册描述符
  当 网关派发
  那么 网关可单向 `require` 适配器；若授权缺席则派发失败为 `gateway/service-unavailable`（不静默放行）

## Dependencies

- REQ-FR-WEB
- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-API

## Source Trace

- doc/appendix-web-v3.md §8.6（RPC 契约纪律）、§6.2–§6.3（schema gate、access 顺序）、§9.1（装配行表）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/client/connection/src/{rpc-host.ts,rpc-schema.ts,rpc.ts}、packages/api/gateway/src/index.ts（dispatchRpc/invokeRpc/prepareInvocation/encodeRpcResult/rpcFailure）
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；各 namespace 业务方法与事件桥归后续切片
- confidence: high（dsh 源码逐函数锚定；fr-schema 单一校验引擎为 PRD CONFIG-3 既有判例）
