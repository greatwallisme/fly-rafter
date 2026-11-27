---
kind: requirement
id: REQ-FR-WEB-SESSION
title: "Web session RPC 命名空间（M5 W2-b 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, session]
---

## Problem

`/api` unary RPC 传输骨架（REQ-FR-WEB-RPC，W2-a）之上，`session` 命名空间是 Web 端会话面的业务主体：浏览器通过 `session.list/search/page/projections/modelCatalog` 读会话面、通过 `create/rename/fork/prompt/cancel/updateQueue/selectModel/initializeDefaultModel` 写会话面，以及 `canOpenWorkspacePath/workspacePathApplications/openWorkspacePath` 的桌面探测面（附录 v3 §8.1、§11.3；dsh `api/session-controller/src/index.ts` 与各子控制器）。fr 侧不重建会话业务，而是把既有 domain 服务（`agent`/`session-persistence`/`session-query`/`session-projections`/`session-projection-cache`/`session-title`/`llm`/`attachments`）经 `webApi#rpc-call` 聚合派发组合起来。本需求锁定 W2-b 的 16 个 unary 方法面（`follow/control` stream 与 `attachment` multipart 归 W2-c），其合同为 `task-req-fr-web-w2b-session.spec.md`。

## Requirements

- [REQ-FR-WEB-SESSION-1] 读面组合 MUST（附录 §8.1；dsh `ApiSessionList`/`SessionHistoryController`/`SessionController.projections`/`buildModelCatalog`）：`list` 返回可见普通会话行（排除 `origin=subagent` 子会话）按 `updatedAt` 降序、每行带 `sessionId/updatedAt/agentAvailable/running/blank/parentSessionId?/origin?/cwd?`；`search` 在当前 `session-query` 引擎处于搜索禁用终态（`SESSION_QUERY_SEARCH_DISABLED`）时答 dsh「provider absent」文本 `gateway/internal`，且空查询/超 500 UTF-16/含 NUL → `gateway/bad-request`；`page` 按 `throughSeq/beforeSeq/maxMessages/turnWindow` 做消息对齐后向分页（`user/message`/`assistant/message` 且 `surfaceOp=append`），`throughSeq` 越过游标 → `gateway/bad-request`、会话缺失 → `session/not-found`；`projections` 先取活的 `session-projections#checkpoint`+`#view` 块（`kind:'sequenced'`），缺失则取 `session-projection-cache#cached-snapshot`，会话不存在答 `null`，缓存缺失答 `session/projections-unavailable`；`modelCatalog` 由 `llm#list-providers`+`#list-models`+`#resolve-model-info` 合成 `{default,routableProviders,groups,failures}`，某 provider 目录失败落 `failures` 不致命。
- [REQ-FR-WEB-SESSION-2] 写面组合 MUST（附录 §8.1；dsh `SessionCommandController`）：`create` 拒绝 `workspaceId` 与 `cwd` 同时给（`gateway/bad-request`），否则经 `agent#create`（`meta.cwd` 合并、可选 `agentPreset`）返回 `{sessionId, agentPreset?}`；`rename` 经 `session-title#rename`，空/纯空白标题 → `session/title-invalid`；`fork` 经 `session-persistence#session-fork-seed` 取前缀与边界（`atSeq` 越界/不存在 → `session/fork-unavailable`，源缺失 → `session/not-found`），再经 `agent#create` 建出可续聊子会话并挂靠源所在 workspace（W6-c 修订：原「直接转发 `session-persistence#session-fork`」形态已由 dsh api 层编排取代）；`prompt` 校验非空白内容（否则 `gateway/bad-request`）、`clientTimeZone` 形（非法 → `session/invalid-time-zone`）、`file` 部件在无 staged receipt 认领面（W2 upload）时按 dsh `FILE_NOT_STAGED` 拒（`session/attachment-invalid`）、对冷会话先经 `agent#resume`（携带持久请求头 provider/model，缺则省略）再采纳（resume 报 not found → `session/not-found`），把每个 `image` 内容部件经 `attachments#save-images` 提升为持久引用（失败 → `session/attachment-invalid`），按 `mode` 走 `agent#steer` 或 `agent#followup` 并答 `{accepted:true}`；`cancel` 会话未 live → `session/not-found`，否则 `agent#cancel{keepInbox:true}`；`selectModel` 校验非空 provider/model 后经 `agent#set-options` 返回 `{selected}`，失败 → `session/model-unavailable`；`initializeDefaultModel` 取目录首个可路由模型，无 → `session/provider-models-unavailable`。
- [REQ-FR-WEB-SESSION-3] 队列变更 MUST（附录 §8.1；dsh `SessionCommandController.updateQueue` + `agent.inbox.replace/remove`）：`updateQueue` 的 `edit` 只接受纯文本内容（否则 `session/attachment-invalid` reason `QUEUE_EDIT_NON_TEXT`）、非空白（否则 `gateway/bad-request`），`remove` 直接移除，`steer` 在当前实现答 `session/steer-unavailable`；变更经新 `agent#inbox-mutate` 面落到 loop 侧 durable splice——shell 先读折叠的 `inbox` 投影判定 `found`，非 pending 的 id 答 `{accepted:false,found:false}`（适配器映射 `session/queue-item-not-found`）且不入队任何 splice，pending 命中才入队 `InboundCommand::Mutate` 由 loop 线程 `replace`/`remove`；`agent#inbox-mutate` 参与 realm 路由（与 send/steer/followup 同）。
- [REQ-FR-WEB-SESSION-4] 桌面探测面 MUST（附录 §8.1/§8.2）：fr 无 native 打开器，`canOpenWorkspacePath` 答 `false`、`workspacePathApplications` 答空列表、`openWorkspacePath` 对空路径答 `gateway/bad-request` 否则如实答 `gateway/internal`（`path open failed: ...`）——不伪造 `opened`；`workspaceDesktop`（`/api/present.host`）归 W1-d 已有 exact 路由。
- [REQ-FR-WEB-SESSION-5] 聚合归属与隔离 MUST：16 方法全部由 `fr-web-api::session` 经 `webApi#rpc-call` 的聚合入口按 `<namespace>/<method>` 派发，非 `session` 命名空间交后续适配器（`dispatch` 答 `None`），未导出的 `session/*` 方法答 `gateway/invocation-unavailable`；`follow/control`（stream）与 `attachment`（multipart）本片不实现，`itemId` 语义遵循 `agent#inbox-mutate` 的 `found` 判定；descriptor 静态 inject 集合不变。

## Scenarios

Rule: REQ-FR-WEB-SESSION-1 — 读面组合

场景: 列表排除子会话并按活动排序
  假设 persisted-list 返回三行，其中一行为 `origin=subagent`
  当 `session/list`
  那么 返回两行普通会话，按 `updatedAt` 降序，子会话被排除

场景: 检索不可用时如实答内部错误
  假设 `session-query` 未挂载搜索后端
  当 `session/search`（含合法查询与空查询）
  那么 合法查询答 `gateway/internal`，空查询答 `gateway/bad-request`

场景: 分页游标越过日志即拒绝
  假设 已存日志最后 seq=2
  当 `session/page` 的 `throughSeq` 为 2 与 99
  那么 2 返回记录页、99 答 `gateway/bad-request`；会话缺失答 `session/not-found`

场景: 投影取活块或缓存或不可用
  假设 活 checkpoint 块存在 / 仅缓存块存在 / 会话缺失
  当 `session/projections`
  那么 依次 `kind=sequenced`（活）、`kind=sequenced`（缓存）、`null`

场景: 模型目录合成与隔离失败
  假设 一个 provider 列模型成功并声明推理档、另一个目录失败
  当 `session/modelCatalog`
  那么 成功 provider 成一个 group（模型带 `reasoning`）、失败 provider 落 `failures`

Rule: REQ-FR-WEB-SESSION-2 — 写面组合

场景: create 互斥与转发
  假设 同时给 `workspaceId` 与 `cwd`；另一次只给 `cwd`+`agentPreset`
  当 `session/create`
  那么 前者 `gateway/bad-request`；后者经 `agent#create` 转发 `meta.cwd` 并答 `{sessionId,agentPreset}`

场景: rename 映射标题非法
  假设 标题服务答空标题拒绝 / 成功快照
  当 `session/rename`
  那么 前者 `session/title-invalid`；后者答 `{title,seq}`

场景: fork 边界与不可用
  假设 `atSeq=3` 成功；`atSeq=9` 边界不存在
  当 `session/fork`
  那么 前者经 fork-seed 取边界 3 的前缀并经 `agent#create` 建出子会话；后者 `session/fork-unavailable`

场景: prompt 校验与图片提升
  假设 内容纯空白 / 非法时区 / 合法文本+图片
  当 `session/prompt`
  那么 依次 `gateway/bad-request`、`session/invalid-time-zone`、图片经 `save-images` 提升后转发 `followup`（消息携带持久引用与 `rpcId`）

场景: cancel 与 selectModel 的域映射
  假设 会话未 live / 已 live；选项设置失败
  当 `session/cancel`、`session/selectModel`
  那么 未 live 答 `session/not-found`、已 live 转发 `keepInbox:true`；选项失败答 `session/model-unavailable`

场景: initializeDefaultModel 首个可路由模型
  假设 目录有一个 group 含一模型 / 无 provider
  当 `session/initializeDefaultModel`
  那么 前者答首个 `{provider,model}`；后者 `session/provider-models-unavailable`

Rule: REQ-FR-WEB-SESSION-3 — 队列变更

场景: 队列变更的 found 判定与落盘
  假设 `inbox` 投影不含该 id / 含该 id
  当 `agent#inbox-mutate`
  那么 不含答 `{accepted:false,found:false}` 且不入队；含则入队变更命令，loop 侧 edit/remove 提交 durable splice

场景: 队列变更的参数拒绝
  假设 edit 带非文本块 / 空白文本；action 为 steer
  当 `session/updateQueue`
  那么 依次 `session/attachment-invalid`（`QUEUE_EDIT_NON_TEXT`）、`gateway/bad-request`、`session/steer-unavailable`

场景: 非 pending 的 id 映射 not-found
  假设 `agent#inbox-mutate` 答 `found:false`
  当 `session/updateQueue`（remove）
  那么 `session/queue-item-not-found`

Rule: REQ-FR-WEB-SESSION-4 — 桌面探测面

场景: 桌面面如实不可用
  假设 fr 无 native 打开器
  当 `canOpenWorkspacePath`/`workspacePathApplications`/`openWorkspacePath`
  那么 依次答 `false`、`[]`、空路径 `gateway/bad-request` 否则 `gateway/internal`

Rule: REQ-FR-WEB-SESSION-5 — 聚合归属与隔离

场景: 非 session 命名空间与非导出方法
  假设 endpoint 为 `commands/list`；另一为 `session/bogus`
  当 聚合派发
  那么 前者交后续适配器（不认领）；后者 `gateway/invocation-unavailable`

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §8.1（session 19 方法）、§8.6（RPC 契约纪律）、§11.3（session 端点源码行号）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/{index,agent,list,history,commands,control,catalog,model-selection-projection}.ts、packages/api/gateway/src/index.ts
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；`follow/control` stream 与 `attachment` multipart 归 W2-c，上传两路与事件桥另属切片
- confidence: high（dsh 源码逐函数锚定；fr domain 服务经既有 service 面组合）
