---
kind: requirement
id: REQ-FR-WEB-UPLOAD
title: "Web 附件上传链（M5 W2-f 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, upload, attachment]
---

## Problem

附件上传两路与 receipt 认领：`fileUploads.upload`（unary，base64 编码）+ `POST /api/session/uploadFileBinary`（exact route，raw streaming）+ `session.prompt` 的 `file` 内容部件从 FILE_NOT_STAGED 占位拒绝换成真 receipt 认领。dsh 真源：`client/file-upload/src/index.ts`（upload :104 / uploadStream :128 / resolve :155 / bindPrompt :168）、`http-route.ts`（handleFileUploadHttp 全语义 :28-88）、`protocol.ts`（FILE_UPLOAD_PATH）；`api/session-controller/src/commands.ts`（resolvePromptFileReceipts :565 / prompt 认领 :338-349）；`attachment/attachment/src/index.ts`（admitEncodedFile）。W1-d 已交付 streaming body-mode 机制（`webApi#body-frame` 无消费者）；本片接线。

## Requirements

- [REQ-FR-WEB-UPLOAD-1] fileUploads.upload MUST（dsh `upload` :104 → `admitEncodedFile`）：`fileUploads.upload{agentId,request:{data,name?}}`；data 为 canonical base64（解码失败 → `gateway/bad-request`）；经 `attachments#save-file(7)` 持久提交 → mint receipt（fr-web-api 进程内 per-session 表，`receipt-<uuid>`）→ 答 `{receiptId,file:<FileAttachmentRef wire 形>}`；域失败 → `session/attachment-invalid`（reason=AttachmentError code）。
- [REQ-FR-WEB-UPLOAD-2] uploadFileBinary exact route MUST（dsh `handleFileUploadHttp` 逐字）：route=`/api/session/uploadFileBinary`（exact，bodyMode streaming，挂既有 `METHOD_DISPATCH` 座位）；非 POST → 405（`allow: POST` 头）；content-type 分号前小写 ≠ `application/octet-stream` → 415 文本 `content type must be application/octet-stream`；`sessionId` query 缺/空 → 400 `sessionId is required`；`name` query 可选；body 经 `body-frame` 逐块累积（300 MiB bridge 帽既有）后经 `attachments#save-file` 提交 → **HTTP 200** + JSON 信封 `{ok:true,value:{receiptId,file}}` 或 `{ok:false,error:{code,message,details}}`（错误也 200——dsh 语义逐字），头 `content-type: application/json; charset=utf-8` + `cache-control: no-store`；会话不存在按 dsh `resolveAgent` 失败映射 `{ok:false,error:{code:'session/not-found',...}}`（仍 200）。
- [REQ-FR-WEB-UPLOAD-3] prompt receipt 认领 MUST（dsh `resolvePromptFileReceipts` :565 + `prompt` :338-349）：`session.prompt` 的 content 中 `{type:'file',receiptId}` 部件：查 per-session receipt 表 → 命中则 content 部件替换为 `{type:'file',attachment:<ref>}` 并收集 receiptIds；未命中 → `session/attachment-invalid` `File was not uploaded for this session.`（reason `FILE_NOT_STAGED`——dsh 逐字保留）；认领后 receipt 保留可重复引用（dsh `resolve` 语义），会话 disposed 时清表（既有 session/disposed 监听扩展）；跨会话 receipt 引用按未命中拒绝（表按 session 键隔离——dsh resolve(agent,...) 的 agent 作用域对位）。
- [REQ-FR-WEB-UPLOAD-4] 聚合归属 MUST：`fileUploads/upload` 由 interaction 派发表外的本模块命名空间答领（`fileUploads` namespace 一法）；uploadFileBinary 进 fr-web-api ROUTES 表（exact + streaming bodyMode）；静态 inject 集合不变；receipt 表随 fr-web-api 实例生命周期（teardown 清空——fail-closed）。

## Scenarios

Rule: REQ-FR-WEB-UPLOAD-1 — fileUploads.upload

场景: 编码上传持久化并铸 receipt
  假设 request.data 为合法 base64 字节
  当 fileUploads.upload
  那么 attachments#save-file 收到 {data,name?}；应答 {receiptId:receipt-*,file:{...ref}}；receipt 在表内可查

场景: 非法 base64 与域失败
  假设 data 含非 base64 字符; 另一次 store 拒绝
  当 fileUploads.upload
  那么 前者 gateway/bad-request；后者 session/attachment-invalid（reason=域 code）

Rule: REQ-FR-WEB-UPLOAD-2 — uploadFileBinary

场景: 逐字拒绝链
  假设 依次发 GET / 无 content-type / sessionId 缺失
  当 路由分发
  那么 405（allow: POST）、415 文本逐字、400 sessionId is required

场景: 成功上传 200 信封
  假设 POST octet-stream 带合法 sessionId 与 2KiB 体
  当 流式读完提交
  那么 HTTP 200 + {ok:true,value:{receiptId,file}} + content-type charset=utf-8 + cache-control no-store

场景: 错误也 200
  假设 sessionId 无持久会话行
  当 上传完成提交前校验
  那么 HTTP 200 + {ok:false,error:{code:'session/not-found',...}}（HTTP 状态恒 200 的 dsh 语义）

Rule: REQ-FR-WEB-UPLOAD-3 — prompt 认领

场景: 命中认领替换
  假设 会话 s1 已 staged receipt r1（file ref f1）
  当 session.prompt content 携带 {type:'file',receiptId:'r1'}
  那么 content 部件替换为 {type:'file',attachment:f1} 后按既有 prompt 链转发

场景: 未命中与跨会话
  假设 receiptId 未知; 另一次用 s2 的请求引 s1 的 receipt
  当 session.prompt
  那么 都答 session/attachment-invalid FILE_NOT_STAGED（跨会话按表隔离同形）

Rule: REQ-FR-WEB-UPLOAD-4 — 聚合归属

场景: fileUploads 命名空间与路由注册
  假设 endpoint fileUploads/upload; 路由表注册后 boot
  当 派发与 attach
  那么 fileUploads/upload 由本模块应答（未知 fileUploads/* 方法 invocation-unavailable）；uploadFileBinary 在 ROUTES 表（exact streaming）

## Dependencies

- REQ-FR-WEB-SESSION
- REQ-FR-WEB-API
- REQ-FR-WEB-INTERACTION

## Source Trace

- doc/appendix-web-v3.md §8.2/§8.5/§11.3/§12 W2（上传链；200 MiB 图片聚合帽/300 MiB body 帽既有）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/client/file-upload/src/{index,http-route,protocol,types}.ts、packages/api/session-controller/src/commands.ts（resolvePromptFileReceipts :565）、packages/attachment/attachment/src/index.ts（admitEncodedFile）
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型）；W1-d 交付的 streaming body-mode 机制在本片接线（fr-web-api plugin_shell body_frame 的「no upload route」注释随之收口）
- confidence: high（dsh 源码逐函数锚定；fr attachments#save-file 与 body-frame 机制现状核对）
