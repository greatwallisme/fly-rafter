spec: task
name: "M5 W2-b Web session RPC 命名空间（16 unary 方法组合既有 domain 服务）"
tags: [requirements, web, rpc, session, w2b]
satisfies: [REQ-FR-WEB-SESSION]
---

## Intent

M5 Web 入口 W2 的 session 命名空间（附录 v3 §8.1/§12 W2；dsh `api/session-controller/src/index.ts` 与各子控制器）：在 W2-a 已交付的 `/api` unary 派发桥之上，把 16 个 session unary 方法经 `webApi#rpc-call` 聚合入口组合既有 fr domain 服务。读面 `list/search/page/projections/modelCatalog` 组合 `session-persistence`/`session-projections`/`session-projection-cache`/`llm`；写面 `create/rename/fork/prompt/cancel/selectModel/initializeDefaultModel` 组合 `agent`/`session-persistence`/`session-title`/`attachments`；队列面 `updateQueue` 经新 `agent#inbox-mutate` 面落到 loop 侧 durable splice；桌面探测面 `canOpenWorkspacePath/workspacePathApplications/openWorkspacePath` 如实答 fr 无 native 打开器。`follow/control`（stream）与 `attachment`（multipart）归 W2-c；上传两路、事件桥属后续切片。适配器对域失败答 dsh 错误码，对域服务不可达答 `gateway/internal`，绝不伪造业务值。

## Decisions

- **聚合归属与隔离**：16 方法全部由 `fr-web-api::session::dispatch` 按 `<namespace>/<method>` 派发，经 `rpc_call` 的 `webApi#rpc-call` 入口经受；非 `session` 命名空间答 `None`（交后续适配器），未导出的 `session/*` 方法答 `gateway/invocation-unavailable`。`rpc_call` 在 W2-a 的 `gateway/invocation-unavailable` 兜底之上叠加该 namespace 分派，保留既有兜底语义。
- **域访问统一经一个 accessor**：`Services` trait 增加 `call(service, method, payload) -> Result<Value, String>`（outer `Err` 即传输失败），使一个组合命名空间不必为每个域选择子各加一个 trait 方法；既有 typed 读（`fs_*`/`session_export_text`/`read_*_attachment`）保持不变。
- **读面组合（逐字对齐 dsh）**：`list` 读 `session-persistence#persisted-list` 的 `sessions[].header`，排除 `origin=subagent` 子会话，按 `createdAt`（作 `updatedAt`）降序；每行 `{sessionId,updatedAt,agentAvailable:false,running:false,blank:false,parentSessionId?,origin?,cwd?}`。`search` 在 fr `session-query` 引擎的搜索禁用终态下答 dsh「provider absent」文本 `gateway/internal`（`session search is unavailable: ...`），空/超 500 UCS-2/含 NUL 的查询 → `gateway/bad-request`。`page` 取 `session-persistence#persisted-cold-read` 的 `log.events`，`throughSeq` 越游标 → `gateway/bad-request`，会话缺失 → `session/not-found`；分页仅计 `user/message`/`assistant/message` 且 `surfaceOp=append` 的事件，返回 `{records:[{type:'event',event}], hasMore}`（游标 0 起、`throughSeq=-1` 表示空前缀）。`projections` 先 `session-projections#checkpoint`+`#view`（活块，`kind:'sequenced'`），缺失走 `session-projection-cache#cached-snapshot`（`{header}`），会话不存在（持久列表无该 id）答 `null`，缓存缺失答 `session/projections-unavailable`。`modelCatalog` 合成 `{default:null,routableProviders,groups,failures}`，目录空 provider 跳过、失败 provider 落 `failures`。
- **写面组合**：`create` 拒绝 `workspaceId` 与 `cwd` 同时给（`gateway/bad-request`），`cwd` 缺省取进程 cwd，`sessionId` 缺省铸 `session-<uuid>`；经 `agent#create`（`meta.cwd` 合并、可选 `meta.agentPreset`）返回 `{sessionId,agentPreset?}`，失败 `gateway/internal`。`rename` 经 `session-title#rename`（`{id,title}` → `{snapshot}`），错误含“visible characters” → `session/title-invalid`，其余 `gateway/internal`。`fork` 经 `session-persistence#session-fork`（`{source,childId,boundary?}`），错误含“not found” → `session/not-found`、含“does not exist”/“boundary” → `session/fork-unavailable`，返回 `{sessionId}`。`prompt` 校验非空白内容（`gateway/bad-request`）、`clientTimeZone` 形（非法 → `session/invalid-time-zone`），把 `image` 部件经 `attachments#save-images` 提升为持久引用（失败 → `session/attachment-invalid` reason `ATTACHMENT_SAVE_FAILED`/传输错），组 `user` 消息（`source:{kind:'user',rpcId,clientTimeZone?}`）按 `mode` 走 `agent#steer`（`steer`）或 `agent#followup`，答 `{accepted:true}`，队列拒绝 → `session/agent-busy`。`cancel` 先 `agent#live`，非 live → `session/not-found`，否则 `agent#cancel{cause:{kind:'user'},keepInbox:true}`。`selectModel` 校验非空 provider/model 后 `agent#set-options`（`{sessionId,provider,model,reasoningEffort?}`）答 `{selected}`，失败 → `session/model-unavailable`。`initializeDefaultModel` 对齐 dsh 0.4：先经 `llm#listConfigurableProviders` + `settings#listNamespaces` + `credentials#describe` 检查已配置 API key 的 provider（跳过 deepseek-account；settings 不可用答 `models/provider-credentials-unavailable`），存在即返回 void；否则取 `deepseek-account` 组首模型，缺失 → `models/provider-models-unavailable`；已保存默认在该组列表内时返回 void；需改写默认时因无 `saveSelection` fail-closed 答 `gateway/internal`（Phase 10.1 更新）。
- **时区校验只做语法门**：dsh `canonicalClientTimeZone` 用宿主 tz 库解析别名；fr 侧不引入 tz 数据依赖，仅校验 IANA 形（`UTC` 或至少两段、每段 `[A-Za-z][A-Za-z0-9_+.-]*`），别名解析留给读方——拒绝空串、前后空白、单段、尾随/前导斜杠、空中间段。
- **队列变更经 loop 侧 durable splice**：`session::update_queue` 把 `edit`（纯文本、非空白）序列化成 `{kind:'edit',content}`、`remove` 成 `{kind:'remove'}`，`steer` 直接答 `session/steer-unavailable`；调用 `agent#inbox-mutate{ sessionId, itemId, action }`。`fr-agent-loop` 侧：shell 先经 `session-projections#state-of{ id, key:'inbox' }` 读折叠 inbox，判定该 `itemId` 是否仍 pending —— 不在则答 `{accepted:false,found:false}` 且不入队任何 splice；在则入队 `InboundCommand::Mutate{item_id,action}`，由 loop 线程 `LoopInbox::replace`/`remove` 提交 durable splice。`agent#inbox-mutate` 参与 `route_session_method` 的 realm 路由（与 send/steer/followup 同），其 method 选择子 `METHOD_INBOX_MUTATE=19`。
- **桌面探测如实不可用**：fr 无 native 打开器，`canOpenWorkspacePath` 答 `false`、`workspacePathApplications` 答空数组、`openWorkspacePath` 空路径 → `gateway/bad-request` 否则 `gateway/internal`（`path open failed: ... this Host exposes no native desktop opener`）——绝不伪造 `opened`。
- **纯组合无新业务**：本片不新建业务服务、不改任何领域 crate 的语义（唯一领域改动是 `fr-agent-loop` 新增 `agent#inbox-mutate` 面 + `InboundCommand::Mutate` 分支 + `fr-wire`/`fr-agent-loop::agent_service` 的选择子常量）；`follow/control` stream 与 `attachment` multipart 明确不在本片范围，未实现即 `gateway/invocation-unavailable`。
- **测试替身**：适配器侧用「真请求形状 + 脚本化 `Services` 假」（real-setup + fake-vtable 判例），逐方法钉请求转发与结果/错误映射；`fr-agent-loop` 侧用 quiet/recording vtable 钉 `inbox-mutate` 的 `found` 判定（投影缺 id 答 found:false 不入队）与 driver 的 edit/remove durable splice。

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr-agent-loop/**
- crates/fr-wire/**
- doc/requirements-intake.md
- knowledge/requirements/req-fr-web-session-web-session-rpc-m5-w2-b.md
- specs/generated/task-req-fr-web-w2b-session.spec.md
- .planning/**

### Forbidden
- 不得实现 `session.follow`/`session.control`（stream）或 `session.attachment`（multipart）
- 不得实现上传两路（`fileUploads.upload`、`/api/session/uploadFileBinary`）或任何事件桥
- 不得伪造 `openWorkspacePath` 的 `opened`，不得伪造 `search` 命中或 `projections` 缺失值
- 不得让适配器直接持有 `webServer` 静态边或改变 descriptor 静态 inject 集合
- 不得手写第二套时区别名解析或引入 tz 数据依赖
- 不得改 `REQ-FR-WEB-SESSION` 条款来让验证通过
- 不得放宽既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: session-reads — 读面组合

Scenario: 列表排除子会话并按活动排序
  Test:
    Package: fr-web-api
    Filter: list_answers_visible_ordinary_rows_sorted_by_activity
  层级: unit
  替身: 脚本化 Services 假
  假设 persisted-list 返回三行，其中一行为 `origin=subagent`
  当 `session/list`
  那么 返回两行普通会话按 `updatedAt` 降序，子会话被排除，行带 `agentAvailable=false`

Scenario: 检索不可用时如实答内部错误
  Test:
    Package: fr-web-api
    Filter: search_answers_the_provider_absent_internal_text
  层级: unit
  替身: 脚本化 Services 假
  假设 `session-query` 未挂载搜索后端
  当 `session/search`（合法查询与空查询）
  那么 合法查询答 `gateway/internal`，空查询答 `gateway/bad-request`

Scenario: 分页游标越过日志即拒绝
  Test:
    Package: fr-web-api
    Filter: page_rejects_a_cursor_past_the_log_and_paginates_the_prefix
  层级: unit
  替身: 脚本化 Services 假
  假设 已存日志最后 seq=2
  当 `session/page` 的 `throughSeq` 为 2、-1、99
  那么 2 返回记录页、-1 返回空页（空前缀切）、99 答 `gateway/bad-request`

Scenario: 分页会话缺失
  Test:
    Package: fr-web-api
    Filter: page_answers_not_found_for_an_absent_session
  层级: unit
  替身: 脚本化 Services 假
  假设 cold-read 回空
  当 `session/page`
  那么 `session/not-found`

Scenario: 投影读取活块
  Test:
    Package: fr-web-api
    Filter: projections_read_the_live_checkpoint_block
  层级: unit
  替身: 脚本化 Services 假
  假设 checkpoint 与 view 返回活块
  当 `session/projections`
  那么 `kind=sequenced` 且 `asOfSeq`/`values` 对齐

Scenario: 投影会话缺失答 null
  Test:
    Package: fr-web-api
    Filter: projections_answer_null_for_an_absent_session
  层级: unit
  替身: 脚本化 Services 假
  假设 checkpoint 失败且持久列表无该 id
  当 `session/projections`
  那么 `null`

Scenario: 模型目录合成与推理档
  Test:
    Package: fr-web-api
    Filter: model_catalog_composes_providers_models_and_reasoning
  层级: unit
  替身: 脚本化 Services 假
  假设 一个 provider 列模型成功并声明推理档
  当 `session/modelCatalog`
  那么 group 携带模型与 `reasoning`

Rule: session-writes — 写面组合

Scenario: create 互斥与转发
  Test:
    Package: fr-web-api
    Filter: create_rejects_workspace_and_cwd_together_and_forwards_a_create
  层级: unit
  替身: 脚本化 Services 假
  假设 同时给 `workspaceId` 与 `cwd`；另一次只给 `cwd`+`agentPreset`
  当 `session/create`
  那么 前者 `gateway/bad-request`；后者经 `agent#create` 转发并答 `{sessionId,agentPreset}`

Scenario: rename 映射标题非法
  Test:
    Package: fr-web-api
    Filter: rename_maps_the_title_snapshot_and_title_invalid
  层级: unit
  替身: 脚本化 Services 假
  假设 标题服务答空标题拒绝 / 成功快照
  当 `session/rename`
  那么 前者 `session/title-invalid`；后者答 `{title,seq}`

Scenario: fork 边界与不可用
  Test:
    Package: fr-web-api
    Filter: fork_builds_a_live_child_through_agent_create
  层级: unit
  替身: 脚本化 Services 假
  假设 `atSeq=3` 成功；`atSeq=9` 边界不存在
  当 `session/fork`
  那么 前者经 fork-seed 取边界 3 的前缀并经 agent#create 建出子会话；后者 session/fork-unavailable

Scenario: prompt 空白与非法时区拒绝
  Test:
    Package: fr-web-api
    Filter: prompt_rejects_blank_content_and_invalid_zone
  层级: unit
  替身: 脚本化 Services 假
  假设 内容纯空白 / 非法时区
  当 `session/prompt`
  那么 依次 `gateway/bad-request`、`session/invalid-time-zone`

Scenario: prompt 图片提升并转发
  Test:
    Package: fr-web-api
    Filter: prompt_promotes_images_and_forwards_a_followup
  层级: unit
  替身: 脚本化 Services 假
  假设 合法文本+图片
  当 `session/prompt`
  那么 图片经 `save-images` 提升为持久引用后转发 `followup`，消息携持久引用与 `rpcId`

Scenario: 冷会话写前先 resume
  Test:
    Package: fr-web-api
    Filter: a_cold_session_resumes_before_a_prompt_is_admitted
  层级: unit
  替身: 脚本化 Services 假
  假设 会话 live=false，持久请求头带 provider/model
  当 `session/prompt`
  那么 先 `agent#resume`（携带 provider/model）再 `agent#followup`，答 `{accepted:true}`

Scenario: resume 失败映射 not-found
  Test:
    Package: fr-web-api
    Filter: a_cold_session_resume_failure_maps_to_not_found
  层级: unit
  替身: 脚本化 Services 假
  假设 live=false 且 resume 报 not found
  当 `session/prompt`
  那么 `session/not-found`

Scenario: file 部件无 receipt 拒绝
  Test:
    Package: fr-web-api
    Filter: prompt_rejects_a_file_part_without_a_staged_receipt
  层级: unit
  替身: 脚本化 Services 假
  假设 内容含 `{type:'file',receiptId}`
  当 `session/prompt`
  那么 `session/attachment-invalid`（`FILE_NOT_STAGED`）

Scenario: cancel 未 live 拒绝
  Test:
    Package: fr-web-api
    Filter: cancel_answers_not_found_when_the_session_is_not_live
  层级: unit
  替身: 脚本化 Services 假
  假设 会话未 live
  当 `session/cancel`
  那么 `session/not-found`

Scenario: cancel live 转发 keepInbox
  Test:
    Package: fr-web-api
    Filter: cancel_forwards_keep_inbox_when_live
  层级: unit
  替身: 脚本化 Services 假
  假设 会话 live
  当 `session/cancel`
  那么 转发 `keepInbox:true`、`cause.kind='user'`

Scenario: selectModel 映射
  Test:
    Package: fr-web-api
    Filter: select_model_forwards_set_options_and_reports_unavailable
  层级: unit
  替身: 脚本化 Services 假
  假设 set-options 成功 / 失败
  当 `session/selectModel`
  那么 成功答 `{selected}`；失败 `session/model-unavailable`

Scenario: initializeDefaultModel 无 account 模型时拒绝
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_rejects_an_empty_account_catalog
  层级: unit
  替身: 脚本化 Services 假
  假设 无可配置 API key 且目录不含 deepseek-account 组
  当 `models/initializeDefaultModel`
  那么 失败码 `models/provider-models-unavailable`，消息为 `provider "deepseek-account" has no available models` 且 details 含 provider

Rule: session-queue — 队列变更

Scenario: 队列变更 found 判定与落盘
  Test:
    Package: fr-agent-loop
    Filter: inbox_mutate_edits_and_removes_a_pending_occurrence
  层级: unit
  替身: 真 driver + 假 outbound
  假设 一个 pending 的 next-turn 事件
  当 `InboundCommand::Mutate` 的 edit 与 remove
  那么 各提交一条 durable splice（`agent/inbox/spliced` 计数递增）

Scenario: 投影缺 id 答 found:false 不入队
  Test:
    Package: fr-agent-loop
    Filter: inbox_mutate_answers_found_false_without_enqueueing_when_the_id_is_gone
  层级: unit
  替身: quiet vtable（state-of 回空）
  假设 `inbox` 投影不含该 id
  当 `agent#inbox-mutate`
  那么 答 `{accepted:false,found:false}` 且 mailbox 无命令

Scenario: 队列变更参数拒绝
  Test:
    Package: fr-web-api
    Filter: update_queue_rejects_non_text_edits_and_steering
  层级: unit
  替身: 脚本化 Services 假
  假设 edit 带非文本块；action 为 steer
  当 `session/updateQueue`
  那么 依次 `session/attachment-invalid`、`session/steer-unavailable`

Scenario: 非 pending 映射 not-found
  Test:
    Package: fr-web-api
    Filter: update_queue_maps_found_and_not_found
  层级: unit
  替身: 脚本化 Services 假
  假设 `inbox-mutate` 答 found true / false
  当 `session/updateQueue`
  那么 命中答 `{accepted:true}`；false → `session/queue-item-not-found`

Rule: session-desktop — 桌面探测面

Scenario: 桌面面如实不可用
  Test:
    Package: fr-web-api
    Filter: can_open_and_workspace_applications_are_fr_true_unavailability
  层级: unit
  替身: 脚本化 Services 假
  假设 fr 无 native 打开器
  当 `canOpenWorkspacePath`/`workspacePathApplications`
  那么 依次答 `false`、`[]`

Scenario: 打开路径空与不可用
  Test:
    Package: fr-web-api
    Filter: open_workspace_path_requires_a_path_and_reports_no_native_opener
  层级: unit
  替身: 脚本化 Services 假
  假设 空路径 / 非空路径
  当 `session/openWorkspacePath`
  那么 空路径 `gateway/bad-request`；非空 `gateway/internal`

Rule: session-dispatch — 聚合归属与隔离

Scenario: 非 session 命名空间不认领
  Test:
    Package: fr-web-api
    Filter: a_non_session_namespace_is_left_to_the_next_adapter
  层级: unit
  替身: 纯派发
  假设 endpoint 为 `commands/list`
  当 聚合派发
  那么 答 `None`（交后续适配器）

Scenario: 非导出 session 方法不可用
  Test:
    Package: fr-web-api
    Filter: an_unknown_session_method_is_invocation_unavailable
  层级: unit
  替身: 纯派发
  假设 endpoint 为 `session/bogus`
  当 聚合派发
  那么 `gateway/invocation-unavailable`

Scenario: 时区语法门
  Test:
    Package: fr-web-api
    Filter: time_zone_gate_accepts_utc_and_area_location
  层级: unit
  替身: 纯函数
  假设 `UTC`/`America/New_York`/`Asia/Tokyo`/空串/` UTC`/`Mars`/`Mars/`/`1Mars/Base`
  当 时区校验
  那么 前三个接受、其余拒绝

Scenario: 非导出 session 端点端到端拒绝
  Test:
    Package: fr-web-api
    Filter: unimplemented_namespaces_answer_invocation_unavailable
  层级: unit
  替身: 空对象 require vtable
  假设 endpoint 为 `goals/get`
  当 `webApi#rpc-call`
  那么 `gateway/invocation-unavailable` 且无伪造 value
