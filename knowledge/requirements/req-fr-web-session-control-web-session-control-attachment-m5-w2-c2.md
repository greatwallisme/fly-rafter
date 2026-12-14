---
kind: requirement
id: REQ-FR-WEB-SESSION-CONTROL
title: "Web session control/attachment 面（M5 W2-c2 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, rpc, session, stream, multipart]
---

## Problem

Web 端 session 面的最后两个端点：`session.control`（stream：全宿主 live 投影基线 + 逐条替换帧）与 `session.attachment`（unary + multipart 二进制投影：读**已入会话日志**的图片）。W2-c1 已交付描述符注册、mux 下行推送与 `session.follow`；本需求收口 W2-c2，把 `control` 接到现无变化通知的投影服务上，把 `attachment` 接到现无读面的日志引用校验上。两者都不是新业务：`control` 组合既有 `session-projections` 与 `session-persistence`，`attachment` 组合既有 `session-persistence` 日志读与 `attachments#read-image`；fr 侧不重建会话或附件语义。

## Requirements

- [REQ-FR-WEB-SESSION-CONTROL-1] `control` baseline 帧 MUST（附录 §8.1；dsh `SessionControlController.baseline` + `projectionBaseline` 逐函数）：`control` 注册为 `mode=stream`，wire args 为空；开流首帧恒为且仅为一条 `{type:'baseline', value:{projections}}`，其中 `projections` 是每个**当前可见会话** `sessionId → {asOfSeq, values}` 的块，`asOfSeq` 为该会话投影快照的水位、`values` 为投影键值；非 owner 按 `remoteAccess.allows({kind:'session', id})` 逐会话过滤（owner 全量）；无任何可见会话时 `projections` 为 `{}`（不省 baseline 帧）。
- [REQ-FR-WEB-SESSION-CONTROL-2] `control` projection 替换帧 MUST（dsh `sessionProjections.onChanged` 广播 + `SessionProjectionUpdate`）：投影服务每次发布一个投影键的新值即向所有打开中的 control 流广播一条 `{type:'projection', sessionId, key, value, seq}`（`seq` 为发布水位）；帧是**替换**语义而非增量（消费方按 `(sessionId,key)` 覆盖）；非 owner 逐帧按 `allows({kind:'session', id})` 过滤，被拒帧静默不下发（不可下发占位帧）；多个 control 流各自收到同一批帧；流结束（客户端取消、mux-close、服务卸载）即停止入队且丢弃未发队列。
- [REQ-FR-WEB-SESSION-CONTROL-3] 投影变化 emit 载体 MUST：`session-projections` 当前不发布任何变化通知（`METHOD_UPDATE` 只回执）；必须新增一条变化发射面（事件名与载荷形 `{sessionId, key, value, seq}`，绑定 `fr-wire` 常量并以等值钉测对齐网关本地常量），在每次成功发布投影值之后 emit；发射失败 MUST NOT 回滚已发布的投影值（投影是权威态，事件是通知）；无监听者时 emit 为无操作且不报错。
- [REQ-FR-WEB-SESSION-CONTROL-4] `session.attachment` 引用校验 MUST（dsh `commands.attachment` + `referencedImage` + `imageInEvent`）：wire args 为 `{sessionId, attachmentId}`；先读该会话日志（缺失 → `session/not-found` 携带 `sessionId`；读失败 → `gateway/internal` 且 message 形 `attachment authorization unavailable for session "<id>": <cause>`）；再在**已入日志的**事件中查找引用该 `attachmentId` 的图片块；未找到 → `session/attachment-invalid`（message `Image is not referenced by this session.`、details `{reason:'ATTACHMENT_NOT_REFERENCED'}`）。上传端点返回的 staged receipt MUST NOT 充当本端点的授权凭据（本端点只认日志引用）。
- [REQ-FR-WEB-SESSION-CONTROL-5] `session.attachment` 读取与投影 MUST：引用成立后经 `attachments#read-image` 读取并校验存储完整性，应答 `{attachment:<ref>, data:<canonical base64>}`；读取失败为 AttachmentError 时 → `session/attachment-invalid`（details `{reason:<该错误码>}`），其余 → `gateway/internal`（message `Unable to read image attachment.`）；结果按 §8.6 multipart 二进制投影对客户端可见（`data` 为 base64 文本，`attachment` 保留 ref 元数据）；本端点不写日志、不改投影、不落盘。

## Scenarios

Rule: REQ-FR-WEB-SESSION-CONTROL-1 — control baseline

场景: baseline 为开流第一帧且每条流各一份
  假设 两个会话有投影快照，打开两条 control 流
  当 两条流各自读取首帧
  那么 每条流的首帧都是 `{type:'baseline'}`，`projections` 含这两个会话的 `{asOfSeq,values}`

场景: 无可见会话时 baseline 仍在但块为空
  假设 宿主没有任何可见会话
  当 打开 control 流
  那么 首帧为 `{type:'baseline', value:{projections:{}}}`（帧不省略）

场景: 非 owner 的 baseline 按会话过滤
  假设 非 owner 只被允许会话 A，宿主有 A 与 B
  当 打开 control 流
  那么 baseline 的 `projections` 只含 A，不含 B

Rule: REQ-FR-WEB-SESSION-CONTROL-2 — projection 替换帧

场景: 投影发布即广播替换帧
  假设 control 流打开，会话 A 的 `plan` 投影由旧值更新为新值、水位 seq=7
  当 投影服务发布
  那么 流收到 `{type:'projection', sessionId:A, key:'plan', value:<新值>, seq:7}`

场景: 被拒会话的帧不下发
  假设 非 owner 的 control 流，投影在未授权会话 B 上变化
  当 广播
  那么 该流不收到 B 的帧（无占位帧）

场景: 流结束后不再入队
  假设 一条 control 流被客户端取消
  当 之后投影继续发布
  那么 该流不再收到任何帧且不报错

Rule: REQ-FR-WEB-SESSION-CONTROL-3 — 投影变化 emit 载体

场景: 成功发布后 emit 变化
  假设 投影服务在会话 A 上发布键 `k` 的值 v、水位 3
  当 发布成功
  那么 变化事件载荷为 `{sessionId:A, key:'k', value:v, seq:3}`

场景: emit 失败不回滚已发布值
  假设 变化事件的监听者处理失败
  当 发布投影
  那么 投影值仍为已发布的新值（查询得到 v），发布不因通知失败而失败

场景: 无监听者时 emit 无操作
  假设 没有任何 control 流或其它监听者
  当 发布投影
  那么 发布成功且无错误（emit 为无操作）

Rule: REQ-FR-WEB-SESSION-CONTROL-4 — attachment 引用校验

场景: 已入日志的图片可读
  假设 会话日志的某事件引用了图片 attachmentId=X 且存储完好
  当 `session/attachment {sessionId, attachmentId:X}`
  那么 应答含 `attachment` 与该图片的 base64 `data`

场景: 未引用的附件被拒
  假设 会话日志未引用 attachmentId=Y（或 Y 只存在于上传 staged receipt）
  当 `session/attachment {sessionId, attachmentId:Y}`
  那么 `session/attachment-invalid`，details.reason 为 `ATTACHMENT_NOT_REFERENCED`

场景: 会话缺失
  假设 请求的 sessionId 不存在
  当 `session/attachment`
  那么 `session/not-found`，details 含该 sessionId

Rule: REQ-FR-WEB-SESSION-CONTROL-5 — attachment 读取与投影

场景: 读取失败映射为附件无效
  假设 引用成立但存储读取报 AttachmentError（如校验和不符）
  当 `session/attachment`
  那么 `session/attachment-invalid`，details.reason 为该附件错误码

场景: 非附件错误映射为内部错误
  假设 引用成立但读取路径抛出非 AttachmentError
  当 `session/attachment`
  那么 `gateway/internal`，message 为 `Unable to read image attachment.`，不回显宿主路径

场景: 本端点无写副作用
  假设 会话日志与投影在调用前后的内容
  当 一次成功的 `session/attachment`
  那么 日志行数与投影值不变（只读）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-SESSION-PROJECTIONS

## Source Trace

- doc/appendix-web-v3.md §8.1（session 19 方法：`control` stream 与 `attachment` 读已入日志图片）、§8.6（multipart 二进制投影）、§11.3（端点表两行）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/{control,commands,index,types}.ts（`SessionControlController`、`baseline`/`projectionBaseline`/`broadcast`、`attachment`、`referencedImage`/`imageInEvent`、`SessionControlFrame`/`SessionProjectionUpdate`）
- 拆出于 REQ-FR-WEB-SESSION 条款 5 的后续切片（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；`follow` 归 W2-c1 已交付
- 投影变化 emit 为 fr 侧缺口（`session-projections` 现无任何 changed 通知）；`attachments#read-image` 已存在（fr-wire `METHOD_READ_IMAGE`=6）
- confidence: high（dsh 源码逐函数锚定；emit 面按 fr 插件事件模型落地，语义与 dsh `onChanged` 等价）
