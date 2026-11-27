spec: task
name: "M5 W6-a 附件上传面：两路载体 + 草稿队列 + 轨道/遮罩/粘贴 + 准入上限读取"
satisfies: [REQ-FR-WEB-W6A]
tags: [web, entry, frontend, attachment, upload, projections, m5]
---
## 意图

PRD 18.5 的「附件上传/拖拽/粘贴（图片草稿预览）」在后端已由 W2-f 落地（`fileUploads.upload` unary 经 `attachments#save-file`、`POST /api/session/uploadFileBinary` streaming、`session.prompt` 的 `{type:'file',receiptId}` 认领、`{type:'image',data,mediaType,name}` 经 `attachments#save-images` 提升），但 `web/src` 里没有任何入口：没有上传 API 模块、没有附件轨道、没有拖拽遮罩、没有粘贴 intake、没有图片草稿预览。用户无法把任何文件或图片送进一次 prompt。

本片补齐这条链，并补一处后端增量：dsh 的前端在提交前用 `imageLimits` 做本地准入校验（`api/session-controller/src/list.ts:93-104` 注册，view = `attachments.imageLimits`），而 fr 全仓没有该值的任何暴露面。

## 决策

- **两路载体按 dsh 语义分派，不统一**：`client/file-upload/src/client/runtime.ts:186-215` 的 `upload` 把 `Uint8Array` 送 unary（base64），把 `Blob`/`ReadableStream` 送 `POST /api/session/uploadFileBinary`。前者走 `callApi` 信封，后者走原生 `fetch`（`credentials:'include'`）。这是 dsh 的既有分工，前端不得合并成一条。dsh 的二进制臂经 Web Worker + `XMLHttpRequest` 拿 `onprogress`（`workerTransport`，runtime.ts:225-290）；fr 的 `check-web.sh` 门是 node-only（无 Worker/DOM），本片把传输抽象成注入式 `post` 接缝（dsh 的 `FileUploadTransport` 同形），生产实现走主线程 `fetch`，`onProgress` 由调用方按已消费字节自报。**这是结构差异，登记 PRD 19.2**：无 Worker 分载，主线程承担上传。
- **图片不走上传路径**：dsh `ConversationController.createDrafts`（`service.ts:302-320`）把 `image/png|jpeg|webp|gif` 变成 image draft（object URL 预览、随 prompt 发 base64），其余文件立即后台上传、prompt 里带 `receiptId`。这正是 fr 后端 `admit_content`（`session.rs:990-1058`）的双臂，前端必须同形分派，否则图片会被当成 file 再被后端当图片二次处理。
- **并发帽取 dsh 默认 2**：`apply.ts:71` 的 `z.natural().min(1).default(2)`。沿用 dsh 的队列语义（`service.ts:387-415`）：FIFO、到帽即等、`settle` 后立即泵下一条。不引入优先级或重试退避（dsh 无）。
- **上限读取用 unary 面 `fileUploads/limits`，不用投影**：dsh 把准入上限建模为 `imageLimits` 会话投影，其 `wire.view` 在 registrant 内执行（`list.ts:93-104`）。fr 的投影 relay 在持有自身实例锁时调用 unit 的 view 端点，而 `fr-web-api` 自身要调用 relay（`session.projections`），`webApi` 自持 view 会闭合 `webApi → relay → webApi` 成 dougong 的 `reentrancy_cycle`（本片实测命中并记录）。把 view 挪到 `attachments` 又需要 `attachments` 授权 relay、引入新的耦合与装配面。最终取**同一文档的 unary 暴露**：`fileUploads.limits{}` → `attachments#image-limits` 逐字。可观察值完全一致（六键文档），链路单向。此形态差异登记 PRD 19.2。
- **上限面失败不伪造天花板**：`attachments` 不可达答 `gateway/internal`。前端把「读不到」与「没有上限」都映射为不本地拦截——后端仍 fail-closed，按猜的数字拒绝用户的文件比放行更糟。
- **不新增 fr-attachment 的静态 inject**：`fr-attachment` 的 descriptor 是 `inject:["llm"]`（为一处 D31 grant 的时序需要），且它是 manifest 恒挂行、在 headless/tui/acp/sdk 四个 bundle 都活跃——为了 web 的准入上限去改全局装配面不成立。由已 inject `attachments` 的 `fr-web-api` 转发。
- **轨道/遮罩/菜单几何取样本页**：`doc/appendix-web-sample/index.html:495-533`（`attRail`/`attItem`/`attThumb`/`attRemove`/`fileCard` 家族）与 `app.js:816-851`（`dropMask`）是组件真源（2026-11-22 裁决③）。本片用到的 15 个轨道类与 5 个遮罩类全部已存在于样本 `composer.css`（逐字节移植进 `web/src/styles/`），因此不需要补充样式表，17 份样本转写表不改一个字节。
- **文案取 dsh zh 字典逐字**：`ui-conversation/src/client/locales.ts:32-69` 的 `attachment.*`/`image.*`/`file.*` 键。样本页的 `dropDesc` 是同一句的示意，逐字以 dsh 字典为准。
- **准入校验在提交前、且只在上限面读到值时**：dsh `InputBar.tsx:220-228` 的 `imageLimits !== undefined` 守卫——上限缺席即不拦。这条必须保留：无上限时按阈值拦截等于用猜的数字拒绝用户的文件。
- **失败文案按 dsh `attachmentErrorText` 的 switch 逐条映射**：`image-labels.ts:33-58` 的九个已知码 + `image.sendFailed` 回落。fr 的 `fr-attachment` 错误码集合与 dsh 同名（`INVALID_IMAGE`/`IMAGE_TOO_LARGE`/`IMAGE_TOO_MANY_PIXELS`/`IMAGE_DIMENSION_TOO_LARGE`/`IMAGE_TYPE_MISMATCH`/`TOO_MANY_IMAGES`/`IMAGES_TOO_LARGE`），后端 `session/attachment-invalid` 的 `details.reason` 直接携带这些码。

## 边界

### Allowed Changes
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/upload.rs
- crates/fr-web-api/src/services.rs
- crates/fr-wire/src/services.rs
- crates/fr-attachment/src/plugin_shell.rs
- crates/fr/tests/web_entry.rs
- crates/fr/tests/web_components_contract.rs
- web/src/**
- web/tests/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w6a-web-imagelimits-m5-w6-a.spec.md

### Forbidden
- 不引入 jsdom 或任何 DOM 测试依赖（W1-e-1 判据，web 门保持 node-only）
- 不修改 17 份样本转写样式表的字节（`web/tests/sample-source.test.ts` 钉死）
- 不给 `fr-attachment` 增静态 inject（`session-projections` 或任何服务）
- 不把两条上传载体合并成一条，不伪造 `onProgress` 的 `total`
- 不在 `imageLimits` 缺席时按硬编码阈值拦截
- 不把上传失败显示为成功，不静默丢弃打回的请求

## 排除范围

- Web Worker 分载（node-only 门无法覆盖；主线程 fetch 是行为等价实现，PRD 19.2 登记）
- 目录拖入的展开（dsh 桌面端专属，浏览器侧按 `attachment.directoryDesktopOnly` 拒）
- 历史消息里的图片展示（`MessageImages`/`ImageLightbox`，后续切片）
- 队列编辑（`updateQueue` 的 composer 面，W2-b 已交付后端，前端入口后续切片）
- Playwright e2e（W6）

## 完成条件

### Rule: upload-carriers — 两路载体

场景: 字节走 unary 编码上传（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_upload_api_surface_carries_both_dsh_carriers
  假设 草案持 `Uint8Array` 字节与可选 name
  当 调用 uploadFile
  那么 经 `fileUploads/upload` 发 `{agentId,request:{data:<base64>,name?}}`，返回 `{receiptId,file}`

场景: Blob 走二进制路由
  测试:
    Package: fr
    Filter: the_upload_api_surface_carries_both_dsh_carriers
  假设 草案持浏览器 File/Blob
  当 调用 uploadFile
  那么 经 `POST /api/session/uploadFileBinary?sessionId=…` 发 octet-stream 且 `credentials:'include'`

场景: 畸形信封与传输失败如实抛错
  测试:
    Package: fr
    Filter: the_upload_envelope_guards_reject_malformed_answers
  层级: unit
  替身: fake fetch 接缝（web /tests/transport/doubles.ts 同形的注入式 post）
  假设 二进制路由答 200 但 body 缺 `receiptId`；另一次答 502
  当 解析
  那么 前者抛 TypeError，后者抛 `file upload transport failed with HTTP 502`

场景: 二进制路由与后端注册表一致
  测试:
    Package: fr
    Filter: the_upload_route_matches_the_backend_table
  层级: integration
  命中: fr_wire::services::web_api::PATH_SESSION_UPLOAD_BINARY 与 web/src/api/upload.ts 的路由常量同值
  假设 fr-web-api 的 ROUTES 表注册了 uploadFileBinary
  当 前端拼路由
  那么 路径与 `PATH_SESSION_UPLOAD_BINARY` 逐字相同且方法为 POST

### Rule: draft-queue — 草稿与队列

场景: 图片走草案、其他文件走上传（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_draft_split_follows_the_backend_admission_arms
  假设 一次 intake 含 `image/png` 与 `application/pdf`
  当 createDrafts
  那么 前者得 object URL 预览且不发上传请求，后者立即进队列

场景: 并发帽与状态流转
  测试:
    Package: fr
    Filter: the_upload_queue_pumps_under_the_dsh_concurrency_cap
  假设 同时 intake 5 个文件且并发帽为 2
  当 队列泵送
  那么 任一时刻在途上传不超过 2；每项最终为 ready 或 error

场景: 并发帽取 dsh 默认 2
  测试:
    Package: fr
    Filter: the_upload_queue_pumps_under_the_dsh_concurrency_cap
  假设 一次 intake 3 个文件且调用方未指定并发帽
  当 队列泵送
  那么 同时最多 2 个上传在途，第三个等前两条之一 settle 后才开始

场景: 移除与释放的清理
  测试:
    Package: fr
    Filter: the_upload_queue_pumps_under_the_dsh_concurrency_cap
  假设 一个上传在途、一个已 ready
  当 移除在途项 / 释放全部
  那么 在途项 abort 且其 object URL 被 revoke；释放后队列为空

### Rule: rail-and-drop — 轨道与遮罩

<!-- lint-ack: output-mode-coverage — 本片是纯前端附件面，无 CLI 输出/file-output 模式；唯一的持久化副作用是后端 upload 路由与 attachments 存储，已在 REQ-FR-WEB-UPLOAD 的既有切片覆盖 -->
场景: 轨道三类卡片（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_attachment_rail_carries_the_sample_anchors
  假设 轨道含一张上传中、一张失败、一张图片
  当 渲染
  那么 分别显示 `上传中…`、`上传失败，点击重试`、缩略图与移除按钮
  <!-- lint-ack: bdd-implementation-detail-step — 重试是卡片上的可操作目标，其可达性即样本几何的一部分 -->

场景: 拖拽遮罩计数
  测试:
    Package: fr
    Filter: the_drop_events_count_nested_drags
  假设 连续 dragenter 两次后 dragleave 一次
  当 观察遮罩
  那么 遮罩仍显示；再 dragleave 一次后隐藏

场景: 非 Files 拖拽不拦
  测试:
    Package: fr
    Filter: the_drop_events_count_nested_drags
  假设 拖入 `text/plain` 而非文件
  当 dragover
  那么 不 preventDefault，不显示遮罩

### Rule: paste — 粘贴 intake

场景: 粘贴图片进草案
  测试:
    Package: fr
    Filter: the_paste_intake_prefers_files_then_text
  假设 剪贴板只有 `image/png` 文件项
  当 paste
  那么 该图片成为 image draft，事件被消费

场景: 纯文本粘贴不拦
  测试:
    Package: fr
    Filter: the_paste_intake_prefers_files_then_text
  假设 剪贴板只有 text/plain
  当 paste
  那么 文本走常规粘贴，不 preventDefault

### Rule: submit — 提交编排

场景: 序列化顺序与形状（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_prompt_serialization_orders_attachments_before_text
  假设 草案顺序为 [图片, 文件]
  当 提交
  那么 content 依序为 `{type:'image',data,mediaType}` 与 `{type:'file',receiptId}`，其后才是 text part

场景: 未就绪文件拒绝提交
  测试:
    Package: fr
    Filter: the_prompt_serialization_orders_attachments_before_text
  假设 存在 uploading 状态的 file 草案
  当 提交
  那么 不发出 prompt，提示 `file.stillUploading` 文案

场景: 成功释放、失败保留
  测试:
    Package: fr
    Filter: the_prompt_serialization_orders_attachments_before_text
  假设 一次提交后端接受；另一次后端拒绝
  当 分别提交
  那么 前者清空草案，后者草案保留且失败文案呈现

### Rule: image-limits — 准入上限

场景: 上限面从 attachments 取真值（critical）
  标签: critical
  测试:
    Package: fr
    Filter: web_assembly_serves_the_image_limits_read
  假设 attachments#image-limits 答 20MiB/20 张/8192 侧长/四型
  当 读 `fileUploads.limits`
  那么 wire 值为该六键逐字，`maxImagesPerMessage` 为 20

场景: 上限面缺席不伪造上限
  测试:
    Package: fr-web-api
    Filter: limits_read_refuses_before_attach
  假设 该 activation 尚无可用 vtable
  当 读 `fileUploads.limits`
  那么 答 `gateway/invocation-unavailable`，不返回一个假上限

场景: 本地准入按上限拒
  测试:
    Package: fr
    Filter: the_admission_gate_uses_the_limits_when_present
  假设 limits 为 20 张、单张 20MiB
  当 intake 21 张 / 单张 21MiB
  那么 前者给 `image.tooMany` 文案，后者给 `image.fileTooLarge` 文案

场景: 上限缺席时不拦截
  测试:
    Package: fr
    Filter: the_admission_gate_uses_the_limits_when_present
  假设 前端读到的 `imageLimits` 为 `undefined`
  当 intake 30 张
  那么 不本地拦截，交由后端 fail-closed

场景: 上限在场时逐条拒绝
  测试:
    Package: fr
    Filter: the_admission_gate_uses_the_limits_when_present
  假设 上限面给出 20 张 / 单张 20MiB / 侧长 8192
  当 依次 intake 21 张、单张 21MiB、侧长 9000、MIME 为 image/svg+xml
  那么 依次答 `image.tooMany`、`image.fileTooLarge`、`image.dimensionTooLarge`、`image.unsupportedType`

### Rule: failure-copy — 失败文案

场景: 已知码映射
  测试:
    Package: fr
    Filter: the_attachment_failure_copy_maps_the_dsh_codes
  假设 后端答 `session/attachment-invalid` 且 reason 为 `FILE_NOT_STAGED`
  当 渲染失败
  那么 文案为 `文件尚未上传成功，请重新添加后再试`

场景: 未知码回落
  测试:
    Package: fr
    Filter: the_attachment_failure_copy_maps_the_dsh_codes
  假设 reason 为未收录的码
  当 渲染失败
  那么 文案为 `图片发送失败（<reason>），请重新添加图片后再试`
