spec: task
name: "M5 W2-f Web 附件上传链（fileUploads.upload + uploadFileBinary + prompt receipt 认领）"
tags: [requirements, web, entry, rpc, upload, attachment, w2f]
satisfies: [REQ-FR-WEB-UPLOAD]
depends: [task-req-fr-web-w2b-session, task-req-fr-web-w1d-api, task-req-fr-web-w2e-interaction]
---

## Intent

附件上传链收口（附录 v3 §8.2/§8.5/§12 W2 余量；dsh `client/file-upload` 全语义）：`fileUploads.upload`（unary，canonical base64）+ `POST /api/session/uploadFileBinary`（exact route，streaming body）+ `session.prompt` 的 `file` 内容部件真 receipt 认领（替换 W2-b 的 FILE_NOT_STAGED 占位拒绝）。fr 侧 receipt 表落 fr-web-api 进程内（per-session 隔离、teardown 清空 fail-closed）；存储经既有 `attachments#save-file`；W1-d 已交付的 `body-frame` 流式机制在本片接上唯一消费者。

## Decisions

- **receipt 表形状**：`fr-web-api` 内 `Receipts`（`Mutex<HashMap<(session_id, receipt_id), FileAttachmentRef>>`）；receipt id=`receipt-<uuid v4>`（既有 mint_message_id 同族铸法）；键按 session 隔离——跨会话引用=未命中（dsh `resolve(agent, receiptId)` 的 agent 作用域对位）；`session/disposed` 既有监听扩展清该会话行；teardown 清全表（fail-closed——进程重启后旧 receipt 不可引用，dsh stagedFiles 同为进程内 Map）。
- **fileUploads.upload**：descriptor `fileUploads/upload`（unary，参数 `agentId` string required + `request` any required，session_scoped true）；校验 `request.data` 为非空 canonical base64（`fr_wire::base64` 解码失败 → `gateway/bad-request`）→ `attachments#save-file{data,name?}` → `{ref}`（FileAttachmentRef wire 形）→ 铸 receipt 入表 → 答 `{receiptId,file}`；域错误 reply 投影 `session/attachment-invalid`（reason=域 code）；传输失败 → `gateway/internal`。`agentId` 空 → `gateway/bad-request`（live 验证不强制——dsh upload 经 lookup 解析 agent，冷会话由 lookup 失败拒；fr 对位：persisted-list 无行 → `session/not-found`，有行即接受——receipt 绑定的是 id 字符串，不要求 live）。
- **uploadFileBinary exact route**：path 常量进 `fr_wire::web_api`（`PATH_SESSION_UPLOAD_BINARY=/api/session/uploadFileBinary`）；ROUTES 表增行（exact，`["POST"]`，bodyMode streaming——fr-web 载体对 streaming 路由逐块 `webApi#body-frame`）。handler（dsh `handleFileUploadHttp` 逐字）：非 POST → 405 + `allow: POST`；content-type 取分号前小写 ≠ `application/octet-stream` → 415 文本逐字；`sessionId` query 缺/空 → 400 `sessionId is required`；`name` query 可选；会话校验=persisted-list 无行 → 200 信封 `{ok:false,error:{code:'session/not-found',message,details:{sessionId}}}`；体累积完 → `attachments#save-file` → 200 `{ok:true,value:{receiptId,file}}`；域失败 → 200 `{ok:false,error:{code,message,details}}`。成功与错误**HTTP 状态恒 200**（dsh 语义逐字）；头 `content-type: application/json; charset=utf-8` + `cache-control: no-store`。body-frame 会话状态（seq 连续性/end 标记）由 W1-d 既有机制承载，适配器只在 end 帧提交。
- **prompt receipt 认领**：`session::prompt` 的 file 分支替换——`{type:'file',receiptId}` 查表：命中 → content 部件替换为 `{type:'file',attachment:<ref>}`（FileAttachmentRef wire 形，dsh `resolvePromptFileReceipts` 的 admitted content 形）；未命中（含跨会话）→ 维持 `session/attachment-invalid` `File was not uploaded for this session.`（reason `FILE_NOT_STAGED` 逐字）；认领不清表（dsh `resolve` 可重复读；bindPrompt 的 requestId 退休面依赖 queue/history 观察钩子，fr 无该钩子，receipt 生命周期=session disposed/进程退出，此为 1:1 内裁剪、Decisions 点名）。非 `file` 部件路径不变。
- **聚合归属**：`fileUploads` namespace 由 `interaction::dispatch` 邻接的 `upload::dispatch` 应答（一法；未导出的 `fileUploads/*` 答 `gateway/invocation-unavailable`）；ROUTES 注册随既有 `register_on_carrier`（计数增 1）；静态 inject 集合不变。
- **测试替身**：适配器/路由侧「真请求形状 + 脚本化 Services 假」（W2-b 判例）；receipt 表用真表 + 脚本化 save-file 假钉 mint/隔离/清理；prompt 认领钉替换与 FILE_NOT_STAGED 两臂；HTTP 语义钉测用 RouteRequest 直驱（W1-d exact-routes 判例）。

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr-wire/**
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-upload-web-m5-w2-f.md
- specs/generated/task-req-fr-web-upload-web-m5-w2-f.spec.md
- .planning/**

### Forbidden
- 不得在 fr-web（载体）或 fr-web-connection 增逻辑（streaming body 机制与 300 MiB 帽既有）
- 不得伪造会话存在性（uploadFileBinary 对未知会话答 not-found 信封，不铸 receipt）
- 不得让 receipt 跨会话可引用、不得在 teardown 后保留 receipt
- 不得改 `REQ-FR-WEB-UPLOAD` 条款来让验证通过
- 不得放宽既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: unary-upload — fileUploads.upload

Scenario: 编码上传持久化并铸 receipt
  Test:
    Package: fr-web-api
    Filter: upload_unary_persists_and_mints_receipt
  层级: unit
  替身: 脚本化 Services 假
  假设 request.data 为合法 base64 字节
  当 fileUploads.upload
  那么 attachments#save-file 收到 {data,name?}；应答 {receiptId:receipt-*,file:{...ref}}；receipt 在表内可查

Scenario: 非法 base64 与域失败
  Test:
    Package: fr-web-api
    Filter: upload_unary_rejects_bad_base64_and_maps_domain_failure
  层级: unit
  替身: 脚本化 Services 假
  假设 data 含非法 base64 字符；另一次 store 拒绝
  当 fileUploads.upload
  那么 前者 gateway/bad-request；后者 session/attachment-invalid（reason=域 code）

Scenario: 冷会话拒绝
  Test:
    Package: fr-web-api
    Filter: upload_unary_maps_cold_session_to_not_found
  层级: unit
  替身: 脚本化 Services 假
  假设 agentId 无持久行
  当 fileUploads.upload
  那么 session/not-found 且不入表

Rule: binary-route — uploadFileBinary

Scenario: 逐字拒绝链
  Test:
    Package: fr-web-api
    Filter: upload_binary_route_literal_refusal_chain
  层级: unit
  替身: RouteRequest 直驱
  假设 依次发 GET / 无 content-type / sessionId 缺失
  当 路由分发
  那么 405（allow: POST）、415 文本逐字、400 sessionId is required

Scenario: 成功上传 200 信封
  Test:
    Package: fr-web-api
    Filter: upload_binary_route_success_envelope_200
  层级: unit
  替身: 脚本化 Services 假 + body-frame 序列
  假设 POST octet-stream 带合法 sessionId 与体
  当 流式读完提交
  那么 HTTP 200 + {ok:true,value:{receiptId,file}} + charset 头 + no-store 头

Scenario: 错误也 200
  Test:
    Package: fr-web-api
    Filter: upload_binary_route_error_still_answers_200
  层级: unit
  替身: 脚本化 Services 假
  假设 sessionId 无持久会话行
  当 上传完成提交前校验
  那么 HTTP 200 + {ok:false,error:{code:'session/not-found',...}}

Rule: prompt-claim — prompt receipt 认领

Scenario: 命中认领替换
  Test:
    Package: fr-web-api
    Filter: upload_prompt_claim_resolves_staged_receipt_into_attachment
  层级: unit
  替身: 真表 + 脚本化 Services 假
  假设 会话 s1 已 staged receipt r1（file ref f1）
  当 session.prompt content 携带 {type:'file',receiptId:'r1'}
  那么 content 部件替换为 {type:'file',attachment:f1} 后按既有 prompt 链转发

Scenario: 未命中与跨会话
  Test:
    Package: fr-web-api
    Filter: upload_prompt_claim_unknown_and_cross_session_receipts_fail
  层级: unit
  替身: 真表 + 脚本化 Services 假
  假设 receiptId 未知；另一次用 s2 的请求引 s1 的 receipt
  当 session.prompt
  那么 都答 session/attachment-invalid FILE_NOT_STAGED（逐字文本）

Scenario: 会话清理与 teardown 清空
  Test:
    Package: fr-web-api
    Filter: upload_receipts_cleared_on_dispose_and_teardown
  层级: unit
  替身: 真表
  假设 s1 有两个 receipt
  当 session/disposed 到达；另一实例 teardown
  那么 前者清 s1 全部行；后者全表清空（后续引用 FILE_NOT_STAGED）

Rule: aggregation — 聚合归属

Scenario: fileUploads 命名空间与路由注册
  Test:
    Package: fr-web-api
    Filter: upload_namespace_claims_one_method_and_route_registered
  层级: unit
  替身: 纯函数探针 + 脚本化 Services 假
  假设 endpoint fileUploads/upload；ROUTES 表
  当 派发与注册
  那么 fileUploads/upload 由本模块应答（未知 fileUploads/* invocation-unavailable）；uploadFileBinary 在 ROUTES 表（exact POST streaming）
