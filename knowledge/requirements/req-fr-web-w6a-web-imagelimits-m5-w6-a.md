---
kind: requirement
id: REQ-FR-WEB-W6A
title: "Web 附件上传面：拖拽/粘贴/草稿轨道 + 两路上传 + imageLimits 投影（M5 W6-a 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, frontend, attachment, upload, projections]
---

## Problem

PRD 18.5 的「附件上传/拖拽/粘贴（图片草稿预览）」在后端已由 W2-f 落地（`fileUploads.upload` unary 经 `attachments#save-file`、`POST /api/session/uploadFileBinary` streaming、`session.prompt` 的 `{type:'file',receiptId}` 认领、`{type:'image',data,mediaType,name}` 经 `attachments#save-images` 提升），但前端没有任何入口：`web/src` 里没有上传 API 模块、没有附件轨道、没有拖拽遮罩、没有粘贴 intake、没有图片草稿预览。用户无法把任何文件或图片送进一次 prompt。

本片补齐这条链。同时必须补一处后端增量：dsh 的前端在提交前用 `imageLimits` 投影做本地准入校验（`api/session-controller/src/list.ts:93-104` 注册，view = `attachments.imageLimits`），而 fr 全仓没有这个投影的注册方——缺它则超限图片只能由后端在 prompt 时拒绝，前端无法给出「最多 {count} 张 / 每张 {size}」这类样本页文案（`doc/appendix-web-sample/app.js` 的 `dropDesc`）。

## Requirements

- [REQ-FR-WEB-W6A-1] 上传 API 模块 MUST（dsh `client/file-upload/src/client/runtime.ts` 的两条载体语义）：`web/src/api/upload.ts` 提供 `uploadFile(sessionId, data, name?, signal?, onProgress?)`——`Uint8Array` 走 unary `fileUploads.upload{agentId,request:{data:<canonical base64>,name?}}`（复用 `callApi` 的信封与失败三元组），`Blob`/`ReadableStream` 走 `POST /api/session/uploadFileBinary?sessionId=…&name=…`（`content-type: application/octet-stream`、`credentials:'include'`）；后者按 dsh `parseFileUploadResult` 逐条校验 `{ok:true,value:{receiptId,file:{attachmentId,name,bytes}}}` / `{ok:false,error:{code,message,details}}`，畸形信封抛 `TypeError` 而非静默返回 undefined；HTTP 状态非 200 抛 `file upload transport failed with HTTP <status>`（dsh 文案逐字）。两条路径都答同一个 `{receiptId,file}` 值形。

- [REQ-FR-WEB-W6A-2] 草稿登记与并发队列 MUST（dsh `ConversationController.createDrafts`/`beginFileUpload`/`pumpFileUploads`）：dsh 把附件分成两臂——`image/png|jpeg|webp|gif` 的 browser MIME 走 image draft（object URL 预览、字节随 prompt 以 base64 发、不经上传），其余一律走 file draft（立即后台上传、prompt 里带 `receiptId`）。fr 侧同形：`createDrafts(sessionId, files)` 返回有序草案描述符；file 草案立刻进入上传队列（并发帽默认 2、FIFO、可重试、可取消），每项状态为 `uploading{loaded,total?}` / `ready{receiptId,file}` / `error{message}`；image 草案只持 object URL 预览与尺寸探测。移除草案必须 abort 其上传并 revoke 其 object URL；服务释放时 abort 全部在途上传、清空队列、revoke 全部预览。

- [REQ-FR-WEB-W6A-3] 附件轨道与拖拽遮罩 MUST（样本真源）：`web/src/components/ComposerAttachments.tsx`（或 Composer 内的等价座位）渲染样本的 `attRail`/`attItem`/`attThumb`/`attRemove`/`fileCard`/`fileCardFailed`/`fileCardSpinner`/`fileCardProgress` 几何逐值；文件名、字节数、`上传中…`、`上传失败，点击重试` 文案取自 dsh `ui-conversation` zh 字典（`file.uploading`/`file.uploadFailed`/`file.retry`/`file.pending`/`file.label`）；拖拽遮罩按 dsh `installDocumentDropEvents` 语义（`dragDepth` 计数、`preventDefault` 仅在 `Files` 类型、`dropEffect = canAcceptDrop ? 'copy' : 'none'`、离开视口的 `dragleave` 复位、`dragend` 复位），遮罩文案 `attachment.dropTitle`/`attachment.dropDesc`（带 limits 的 `{count}`/`{size}` 插值）/`attachment.dropBlocked`。目录拖入按 dsh `droppedDirectories` 识别并拒（`attachment.directoryDesktopOnly`），不做静默展开。

- [REQ-FR-WEB-W6A-4] 粘贴 intake MUST（dsh `keymap.ts` PASTE_COMMAND 臂）：粘贴事件的 `clipboardData.items` 里 `kind === 'file'` 的项逐个 `getAsFile()` 进 intake；同时取 `text/plain`——有文本则走文本粘贴，无文本但有文件则消费事件（`preventDefault`），两者皆无则不拦。图片文件按 MIME 分派到 image draft（见 2）。

- [REQ-FR-WEB-W6A-5] 提交编排 MUST（dsh `sendSession` 序列）：一次提交把有序草案序列化为 prompt content parts——image → `{type:'image', data:<base64>, mediaType, name?}`，file → `{type:'file', receiptId}`（未 `ready` 的 file 草案必须在提交前拒绝并给出 `file.stillUploading` 直译文案，不得发出会被后端 `FILE_NOT_STAGED` 打回的请求）；序列化后拼上 `{type:'text',text}`（空文本不带），经既有 `session.prompt` 提交。提交成功才释放草案；提交失败保留草案供用户修正（dsh「error outcome keeps the draft and attachments」语义）。

- [REQ-FR-WEB-W6A-6] 准入上限读取 MUST（本片唯一后端增量；dsh `list.ts:93-104` 的数据对位）：新 unary 面 `fileUploads.limits{}` 答 `attachments#image-limits` 的六键文档逐字（`{maxImageBytes,maxImagesPerMessage,maxMessageImageBytes,maxImagePixels,maxImageDimension,mediaTypes}`）；`attachments` 不可达答 `gateway/internal`，绝不伪造上限。前端读该面做提交前准入校验：图片张数超 `maxImagesPerMessage` → `image.tooMany`、单张超 `maxImageBytes` → `image.fileTooLarge`、聚和超 `maxMessageImageBytes` → `image.totalTooLarge`、侧长超 `maxImageDimension` → `image.dimensionTooLarge`、MIME 不在 `mediaTypes` → `image.unsupportedType`；该面缺席或失败时不做本地拦截（后端仍 fail-closed 拒绝）。**形态差异（PRD 19.2 登记）**：dsh 把同一文档建模为 `imageLimits` 会话投影，其 wire view 在 registrant 内执行；fr 的投影 relay 持有自身实例锁调用 view 端点，`webApi` 自持 view 会闭合 `webApi → relay → webApi` 成 dougong `reentrancy_cycle`（实测），故改由 unary 面暴露同一文档。

- [REQ-FR-WEB-W6A-7] 失败文案与如实呈现 MUST：后端返回的 `session/attachment-invalid` 且 `details.reason` 为已知码（`FILE_NOT_STAGED`/`TOO_MANY_IMAGES`/`IMAGES_TOO_LARGE`/`INVALID_IMAGE`/`INVALID_IMAGE_BASE64`/`IMAGE_TYPE_MISMATCH`/`IMAGE_TOO_LARGE`/`IMAGE_TOO_MANY_PIXELS`/`IMAGE_DIMENSION_TOO_LARGE`/`MODEL_DOES_NOT_SUPPORT_IMAGES`）按 dsh `attachmentErrorText` 的 switch 映射到 zh 文案；未知码回落到 `image.sendFailed`（带 `{reason}` 原样）。任何情况下不得把失败显示为成功，不得隐藏失败。

## Scenarios

Rule: REQ-FR-WEB-W6A-1 — 两路载体

场景: 字节走 unary 编码上传
  假设 草案持 `Uint8Array` 字节与可选 name
  当 调用 uploadFile
  那么 经 `fileUploads/upload` 发 `{agentId,request:{data:<base64>,name?}}`，返回 `{receiptId,file}`

场景: Blob 走二进制路由
  假设 草案持浏览器 File/Blob
  当 调用 uploadFile
  那么 经 `POST /api/session/uploadFileBinary?sessionId=…` 发 octet-stream，`credentials:'include'`

场景: 畸形信封与传输失败如实抛错
  假设 二进制路由答 200 但 body 缺 `receiptId`；另一次答 502
  当 解析
  那么 前者抛 TypeError，后者抛 `file upload transport failed with HTTP 502`

Rule: REQ-FR-WEB-W6A-2 — 草稿与队列

场景: 图片走草案、其他文件走上传
  假设 一次 intake 含 `image/png` 与 `application/pdf`
  当 createDrafts
  那么 前者得 object URL 预览且不发上传请求，后者立即进队列

场景: 并发帽与状态流转
  假设 同时 intake 5 个文件且并发帽为 2
  当 队列泵送
  那么 任一时刻在途上传不超过 2；每项最终为 ready 或 error

场景: 移除与释放的清理
  假设 一个上传在途、一个已 ready
  当 移除在途项 / 释放全部
  那么 在途项 abort 且其 object URL 被 revoke；释放后队列为空且无残留在途请求

Rule: REQ-FR-WEB-W6A-3 — 轨道与遮罩

场景: 轨道三类卡片
  假设 轨道含一张上传中、一张失败、一张图片
  当 渲染
  那么 分别显示 `上传中…`、`上传失败，点击重试`（可点击重试）、缩略图与移除按钮

场景: 拖拽遮罩计数
  假设 连续 dragenter 两次后 dragleave 一次
  当 观察遮罩
  那么 遮罩仍显示；再 dragleave 一次后隐藏

场景: 非 Files 拖拽不拦
  假设 拖入 `text/plain` 而非文件
  当 dragover
  那么 不 preventDefault，不显示遮罩

Rule: REQ-FR-WEB-W6A-4 — 粘贴

场景: 粘贴图片进草案
  假设 剪贴板只有 `image/png` 文件项
  当 paste
  那么 该图片成为 image draft，事件被消费

场景: 纯文本粘贴不拦
  假设 剪贴板只有 text/plain
  当 paste
  那么 文本走常规粘贴，不 preventDefault

Rule: REQ-FR-WEB-W6A-5 — 提交编排

场景: 序列化顺序与形状
  假设 草案顺序为 [图片, 文件]
  当 提交
  那么 content 依序为 `{type:'image',data,mediaType}` 与 `{type:'file',receiptId}`，其后才是 text part

场景: 未就绪文件拒绝提交
  假设 存在 uploading 状态的 file 草案
  当 提交
  那么 不发出 prompt，提示 `文件还在上传，请等待上传完成后发送`

场景: 成功释放、失败保留
  假设 一次提交后端接受；另一次后端拒绝
  当 分别提交
  那么 前者清空草案，后者草案保留且失败文案呈现

Rule: REQ-FR-WEB-W6A-6 — imageLimits 投影

场景: 上限面从 attachments 取真值
  假设 attachments#image-limits 答 20MiB/20 张/8192 侧长/四型
  当 读 `fileUploads.limits`
  那么 wire 值为该六键逐字，`maxImagesPerMessage` 为 20

场景: 上限面缺席不伪造上限
  假设 attachments 服务不可达
  当 读 `fileUploads.limits`
  那么 答 `gateway/internal`，不返回一个假上限

场景: 本地准入按上限拒
  假设 limits 为 20 张、单张 20MiB
  当 intake 21 张 / 单张 21MiB
  那么 前者给 `一条消息最多添加 20 张图片`，后者给 `单张图片不能超过 …`

Rule: REQ-FR-WEB-W6A-7 — 失败文案

场景: 已知码映射
  假设 后端答 `session/attachment-invalid` 且 reason 为 `FILE_NOT_STAGED`
  当 渲染失败
  那么 文案为 `文件尚未上传成功，请重新添加后再试`

场景: 未知码回落
  假设 reason 为未收录的码
  当 渲染失败
  那么 文案为 `图片发送失败（<reason>），请重新添加图片后再试`

## Dependencies

- REQ-FR-WEB-UPLOAD
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#8.3（两条上传路径、上限、图片草稿 object URL）/§11.3（fileUploads.upload、uploadFileBinary 路由行）
- doc/appendix-web-sample/{index.html:495-533 附件轨道, app.js:816-851 拖拽遮罩, composer.css:303-500 轨道与卡片几何}: 组件真源（裁决③）
- dsh 检出 687f282e: packages/client/file-upload/src/{client/runtime.ts:186-338,http-route.ts,protocol.ts,types.ts}、packages/client/ui-conversation/src/client/{service.ts:140-620,apply.ts:66-71/295-307,image-labels.ts,locales.ts:32-69}、packages/client/ui-attachment/src/{AttachmentRail.tsx,FileCard.tsx,DropOverlay.tsx,client/ComposerAttachments.tsx,client/drop-events.ts}、packages/client/ui-conversation/src/client/input/editor/keymap.ts:158-186（PASTE_COMMAND）、packages/api/session-controller/src/list.ts:32-104（imageLimits 投影注册）
- fr 承载：crates/fr-web-api/src/{upload.rs（两路后端已落地）,plugin_shell.rs（ROUTES 表 streaming 行、attach 时序）,descriptors.rs}、crates/fr-attachment/src/{plugin_shell.rs（METHOD_IMAGE_LIMITS 应答）,limits.rs（ImageAttachmentLimits 六字段）}、crates/fr-session-projections/src/{projections.rs（register/update/view 三面）,plugin_shell.rs（WireViewCaller）}
- 2026-11-26 用户三裁：W6 切四片各自合约；设置页逐包移植 dsh 表单（W6-d）；补 export+model 两个 host 命令（W6-b）
- confidence: high（后端两路与 image-limits 应答均已存在；缺的是前端全链 + 一处投影注册）
