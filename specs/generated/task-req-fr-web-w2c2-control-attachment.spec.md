spec: task
name: "M5 W2-c2 Web session.control + session.attachment（stream/附件收口片）"
tags: [requirements, web, rpc, session, stream, multipart, w2c2]
satisfies: [REQ-FR-WEB-SESSION-CONTROL]
---

## Intent

M5 Web 入口 W2-c 的第二片、也是 session 命名空间的收口片（附录 v3 §8.1/§8.6/§11.3；dsh `api/session-controller/src/{control,commands,index,types}.ts`）。两件事：(1) `session.control`——一条全宿主 live 投影流：开流首帧是一条完整 baseline（每个可见会话 `sessionId → {asOfSeq, values}`），此后每个投影单元的值变化即推送一条 `{type:'projection', sessionId, key, value, seq}` 替换帧；当前 `session-projections` 服务**不发布任何变化通知**，故本片必须补上变化发射面，否则 control 只能给出 baseline 而永远等不到增量。(2) `session.attachment`——按 `(sessionId, attachmentId)` 读取**已入会话日志**的图片，先证明日志引用了该附件再读出字节，应答经 §8.6 multipart 二进制投影。W2-c1 已交付描述符注册、mux 下行推送与 `session.follow`，本片复用同一套下行机制（`mux-poll` + `StreamTable`），不新增传输。

## Decisions

- **`control` 复用既有 stream 传输，不发明第二条下行通道**：`session/control` 描述符 `mode=stream`、`parameters` 为空数组（dsh `@Remote({mode:'stream'})` 无 wire args）；开流走 W2-c1 的 `webApi#stream-open` → 适配器 `dispatch_stream` 算首帧 + 订阅描述；后续帧经 `StreamTable` 待发队列 + `mux-poll` 下行。适配器对 `control` 答**一帧 baseline** 且 `follow` 描述形为「全宿主投影订阅」（dsh 侧 `controlState.control()` 无 sessionId：它是 Host 级而非会话级流）。
- **`control` 的订阅载体与 `follow` 不同形，必须区分**：`FollowSubscription` 携带 `sessionId`（durable 事件按会话投递）；control 无单一会话。故为 control 引入独立的订阅判别：`StreamTable` 的 per-stream 订阅改成枚举——`Follow {sessionId, nextSeq, includeAssistant}`（既有）与 `Control`（新增，无 sessionId、无 seq 连续性）。control 流不参与 `session/event` 的 seq 连续投递（它不是 durable 事件订阅），只参与投影变化广播；`deliver_event` 对 control 流为无操作（不因缺 seq 而误判跳号终止）。
- **baseline 逐会话过滤在**锁外**完成（重入死锁判例）**：dsh 在 `control` 的 baseline 分支对 `frame.value.projections` 逐 sessionId 调 `remoteAccess.allows({kind:'session', id})`，在 `projection` 分支对每帧逐 sessionId 过滤。`remoteAccess#decide`/`#allows` 是 outbound `require`；W2-c1 已因「持网关 Mutex 调 outbound require」修过重入死锁（dougong dylib 同实例重入 `reentrancy_cycle` 且阻塞所有连接 poll）。因此契约硬约束：**任何 access 判定都必须在网关锁之外进行**——baseline 组装时先取会话行快照与投影快照（无锁数据），释放锁后逐会话判 access，再组装 baseline 交回；广播帧的过滤同理，先在锁内收齐待投递帧与 principal 快照，释放锁后判 access，再回锁入队。不得在持有 `ShellState::gateway()` 的 guard 期间调用任何 `require`。
- **control 的 principal 归该流自身**：一条 control 流的 principal 来自它 open 时的载体外层 peer（与 follow 同源、同样 fail-closed：无 peer → `gateway/peer-disposed`，绝不回落 owner）。广播帧按**每条流自己的 principal**判 access，不用打开者之外的任何人身份；同一会话的帧对不同非 owner 流的可见性因此可以不同。
- **baseline 的数据来源是既有域服务，不是新读盘**：dsh `controlState.baseline()` 走 `ctx.sessions.list()` 再对每个会话 `ctx.sessionProjections.snapshot(session)`。fr 对位：会话枚举走 `session-persistence#persisted-list`（`{sessions:[{header,...}]}`，与 `stored_header`/`session.list` 同一个面），每会话的投影快照走 `session-projections#checkpoint`（`{id}` → `{rows}`）再经既有 `view_rows` 折成 `{values, asOfSeq}`。两个都是既有选择子的既有载荷，不新增 domain 方法、不新增读盘路径。某会话的 checkpoint 为空（无投影）时该会话块为 `{asOfSeq: 0, values: {}}`（如实空态，不省略该会话、不伪造值）。
- **投影变化 emit 是 fr 侧真实缺口，落在 `session-projections` 的 update 面**：dsh 在 `session-projections` 的 fold 路径上对每个「监听者存在且 `!Object.is(prev, next)`」的单元值变化回调 `listener(session, key, value, event.seq)`。fr 的 `fr-session-projections` 严守着 `listen:{}`（无监听者）且 `HostLink` 只复制了 `require`。本片给它接上 outbound `emit`：`ShellState` 持有 `HostLink`（当前已持），在 `serve_update` 成功落 cell 之后 emit 一条变化事件；事件名与载荷形 `{sessionId, key, value, seq}`（`seq` 取该 cell 落定后的 `observed_seq`），常量在 `fr-wire::services::session_projections` 与网关本地常量之间以等值钉测绑定。
- **emit 的失败语义是通知而非权威**：投影值是权威态（已落 cell），事件只是通知。emit 失败 MUST NOT 让 `serve_update` 返回失败、MUST NOT 回滚 cell；`serve_update` 的成功判据仍是 cell 落定。无监听者（无人 listen）时 emit 是内核层的无操作，本服务不探测监听者数量（dsh 的 `listeners.size > 0` 优化是同一进程内的性能优化，跨 FFI 无对位也不需要——emit 本身的成本即内核一次广播）。
- **以「值是否真变化」为判据，不是「update 是否被调用」**：dsh 用 `!Object.is(prev, next)` 过滤掉同值重写。fr 侧对位：`serve_update` 在落 cell 之前取该 `(id,key)` 的旧 `state`，仅当新 `state != 旧 state` 时 emit（`seq` 仍用落定后的 `observed_seq`）；同值重写不 emit（否则 control 消费方会被无意义替换帧刷屏，且违背 dsh 语义）。这是本片最易做错的一点，必须有钉测。
- **`session.attachment` 只认日志引用**：wire args `{sessionId, attachmentId}`。读日志（`session-persistence#persisted-cold-read`，与 `read_log` 同一 helper）；会话缺失 → `session/not-found`（details `{sessionId}`）、读失败 → `gateway/internal`（message 形 `attachment authorization unavailable for session "<id>": <cause>`）。在**已入日志**的事件序列里查找引用了该 `attachmentId` 的图片块（dsh `referencedImage`/`imageInEvent`：遍历事件，找 `image` 内容块其 `attachment.attachmentId` 等于入参）；未找到 → `session/attachment-invalid`（message `Image is not referenced by this session.`、details `{reason:'ATTACHMENT_NOT_REFERENCED'}`）。上传端点返回的 staged receipt 不是本端点的授权凭据（从未入日志即视为未引用）。
- **读取与错误映射逐字对齐 dsh**：引用成立后经 `attachments#read-image`（fr-wire `METHOD_READ_IMAGE`=6，载荷 `{ref}`）读取并完整性校验，应答 `{attachment:<ref>, data:<canonical base64>}`；读取抛 AttachmentError 时 → `session/attachment-invalid`（details `{reason:<该错误码>}`），其余失败 → `gateway/internal`（message `Unable to read image attachment.`，details 空、绝不回显宿主路径）。本端点只读：不写日志、不改投影、不落盘、不消费 staged receipt。
- **multipart 投影归既有 W2-a 投影层，本片不新增编码**：W2-a 的 `/api` unary 座位已实现 binary 结果按 §8.6 multipart 投影（`data` 为 base64 的二进制成员）。`session.attachment` 的 `data` 字段是 base64 **文本**（dsh `Buffer.toString('base64')`），与二进制 byte 字段不同——它作为普通 JSON 字符串出现在结果里，不经二进制成员通道。本片断言的是这条 JSON 形状与 `read-image` 的接线，不重做传输编码。
- **测试替身与探点**：`StreamTable`/网关侧用「真 `ShellState` + 脚本化假 vtable」钉 control 订阅不与 `deliver_event` 交互、baseline 锁外 decide、逐帧 principal 过滤、关闭即丢弃队列；`fr-session-projections` 侧用「假 `HostLink` 记录 emit」钉「值变化才 emit」「同值不 emit」「emit 失败不回滚」；`fr-web-api` 侧用「脚本化 `Services`」钉 attachment 的引用校验三分支、错误映射逐字、只读无副作用。
<!-- lint-ack: output-mode-coverage — 本片产出是 RPC 沿线协议与错误文本，无 CLI 输出模式 -->
<!-- lint-ack: flag-combination-coverage — 描述符字段不是 CLI 开关；本片无命令行旗标 -->

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr-web-gateway/**
- crates/fr-session-projections/**
- crates/fr-wire/**
- crates/fr/**
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-session-control-**
- specs/generated/task-req-fr-web-w2c2-control-attachment.spec.md
- .planning/**

### Forbidden
- 不得实现 `session.follow` 或描述符注册（W2-c1 已交付；本片只加 control/attachment）
- 不得在持有网关锁期间调用任何 outbound `require`（access 判定一律锁外）
- 不得让 control 流参与 `session/event` 的 seq 连续性投递
- 不得为 emit 新增每连接写线程、第二条下行通道或第二个 socket 归属
- 不得让 emit 失败回滚已落定的投影 cell 或使 `serve_update` 失败
- 不得在投影值未变化时 emit 变化事件
- 不得让 `session.attachment` 接受 staged receipt 作为授权凭据，或写日志/投影/落盘
- 不得手写第二套 JSON 读取器或第二套 access 判定
- 不得放宽既有断言或 lint 配置

## Completion Criteria

Rule: control-baseline — control baseline 帧

Scenario: baseline 是首帧且带每个可见会话的块
  Test:
    Package: fr-web-api
    Filter: control_opens_with_a_baseline_of_every_visible_session
  层级: unit
  替身: 脚本化 Services（两个会话各有投影快照）
  假设 两个会话有投影快照
  当 `session/control` stream open
  那么 首帧为 `{type:'baseline'}`，`value.projections` 含两个会话各自的 `{asOfSeq, values}`

Scenario: 无会话时 baseline 仍在但块为空
  Test:
    Package: fr-web-api
    Filter: control_baseline_is_present_even_with_no_sessions
  层级: unit
  替身: 脚本化 Services（空会话表）
  假设 宿主没有可见会话
  当 `session/control` stream open
  那么 首帧为 `{type:'baseline', value:{projections:{}}}`（帧不省略）

Scenario: 无投影的会话块为空值而非缺失
  Test:
    Package: fr-web-api
    Filter: a_session_without_projections_gets_an_empty_block
  层级: unit
  替身: 脚本化 Services（会话存在、checkpoint 为空）
  假设 会话存在但没有投影行
  当 组装 baseline
  那么 该会话块为 `{asOfSeq:0, values:{}}`（键存在）

Scenario: 非 owner 的 baseline 按会话过滤
  Test:
    Package: fr-web-gateway
    Filter: control_baseline_filters_sessions_for_a_non_owner
  层级: unit
  替身: 真 ShellState + 脚本化 allows（只放行会话 A）
  假设 非 owner 只被允许会话 A，baseline 含 A 与 B
  当 打开 control 流
  那么 首帧的 projections 只含会话 A，不含会话 B

Rule: control-projection — projection 替换帧

Scenario: 投影发布即广播替换帧
  Test:
    Package: fr-web-gateway
    Filter: control_broadcasts_a_replacement_frame_for_a_changed_projection
  层级: unit
  替身: 真 ShellState + 脚本化投影事件
  假设 control 流打开，会话 A 的 `plan` 值由旧变新、水位 7
  当 收到该变化事件
  那么 流收到 `{type:'projection', sessionId:A, key:'plan', value:<新值>, seq:7}`

Scenario: 被拒会话的帧不下发
  Test:
    Package: fr-web-gateway
    Filter: control_drops_frames_for_sessions_the_principal_cannot_see
  层级: unit
  替身: 真 ShellState + 脚本化 decider（B 拒绝）
  假设 非 owner 的 control 流，B 上投影变化
  当 广播
  那么 该流不收到 B 的帧，也不收到占位帧

Scenario: control 流不参与 durable seq 连续性
  Test:
    Package: fr-web-gateway
    Filter: a_control_stream_is_not_terminated_by_a_durable_seq_gap
  层级: unit
  替身: 真 ShellState
  假设 一条 control 流打开
  当 收到一个与该会话无关的 `session/event`
  那么 control 流不被终止、其队列不为空转（无 end/error 帧）

Scenario: 流取消后不再收帧
  Test:
    Package: fr-web-gateway
    Filter: a_cancelled_control_stream_receives_no_more_frames
  层级: unit
  替身: 真 ShellState
  假设 一条 control 流被 `cancel`
  当 之后投影继续变化
  那么 该流不再收到任何帧且无错误

Rule: projection-emit — 投影变化发射

Scenario: 值变化才发射
  Test:
    Package: fr-session-projections
    Filter: update_emits_only_when_the_value_changes
  层级: unit
  替身: 假 HostLink 记录 emit
  假设 会话 A 的键 `k` 已落 `v1`
  当 依次 push `v2`（变化）与 `v2`（同值）
  那么 仅在 push 新值时 emit 恰好一次，载荷 `{sessionId:A, key:'k', value:v2, seq:<watermark>}`

Scenario: emit 失败不回滚已落定值
  Test:
    Package: fr-session-projections
    Filter: a_failed_emit_does_not_roll_back_the_published_cell
  层级: unit
  替身: 假 HostLink（emit 返回失败）
  假设 emit 对一次变化返回失败
  当 该次 `serve_update`
  那么 `serve_update` 成功且随后 `state-of` 读到新值

Scenario: 无监听者时 emit 不报错
  Test:
    Package: fr-session-projections
    Filter: an_emit_without_an_attached_sink_is_a_no_op
  层级: unit
  替身: 假 HostLink（emit 返回成功、无监听者）
  假设 没有任何 control 流
  当 一次变化 `serve_update`
  那么 `serve_update` 成功且 emit 被调用一次（内核无监听者为无操作）

Scenario: 事件名常量等值
  Test:
    Package: fr-session-projections
    Filter: the_projection_changed_event_name_matches_the_wire_constant
  层级: unit
  替身: 纯常量检查
  假设 fr-wire 的投影变化事件名与本地常量
  当 比较
  那么 两者逐字相等

Rule: attachment-reference — attachment 引用校验

Scenario: 已引用图片可读
  Test:
    Package: fr-web-api
    Filter: attachment_reads_an_image_the_log_references
  层级: unit
  替身: 脚本化 Services（日志引用 X、read-image 成功）
  假设 日志某事件引用了图片 X 且存储完好
  当 `session/attachment {sessionId, attachmentId:X}`
  那么 应答含 `attachment` 与 X 的 base64 `data`

Scenario: 未引用附件被拒
  Test:
    Package: fr-web-api
    Filter: attachment_rejects_an_unreferenced_id
  层级: unit
  替身: 脚本化 Services（日志无该引用）
  假设 日志未引用 attachmentId=Y
  当 `session/attachment {sessionId, attachmentId:Y}`
  那么 `session/attachment-invalid`，details.reason 为 `ATTACHMENT_NOT_REFERENCED`

Scenario: 会话缺失
  Test:
    Package: fr-web-api
    Filter: attachment_reports_a_missing_session
  层级: unit
  替身: 脚本化 Services（cold-read 无日志）
  假设 请求的 sessionId 不存在
  当 `session/attachment`
  那么 `session/not-found`，details 含该 sessionId

Scenario: 日志读失败映射为内部错误
  Test:
    Package: fr-web-api
    Filter: attachment_maps_a_log_read_failure_to_internal
  层级: unit
  替身: 脚本化 Services（cold-read 返回传输失败）
  假设 日志读取报传输失败
  当 `session/attachment`
  那么 `gateway/internal`，message 含 `attachment authorization unavailable for session`

Rule: attachment-io — attachment 读取与只读

Scenario: AttachmentError 映射为附件无效
  Test:
    Package: fr-web-api
    Filter: attachment_maps_an_attachment_error_to_invalid
  层级: unit
  替身: 脚本化 Services（read-image 答 AttachmentError code）
  假设 引用成立但 read-image 报 AttachmentError（如校验和不符）
  当 `session/attachment`
  那么 `session/attachment-invalid`，details.reason 为该错误码

Scenario: 其它读取失败映射为内部错误且不回显路径
  Test:
    Package: fr-web-api
    Filter: attachment_maps_an_unknown_read_failure_to_internal_without_paths
  层级: unit
  替身: 脚本化 Services（read-image 抛出非附件错误）
  假设 引用成立但读取抛非 AttachmentError
  当 `session/attachment`
  那么 `gateway/internal`，message 为 `Unable to read image attachment.`，应答不含宿主路径

Scenario: 调用前后无写副作用
  Test:
    Package: fr-web-api
    Filter: attachment_has_no_write_side_effects
  层级: unit
  替身: 脚本化 Services（记录调用序列）
  假设 一次成功的 `session/attachment`
  当 检查调用的域面
  那么 只发生 cold-read 与 read-image，没有写日志、改投影或落盘的调用

Scenario: 广播按快照 principal 复核不串帧
  Test:
    Package: fr-web-gateway
    Filter: push_control_skips_a_stream_reused_under_another_principal
  层级: unit
  替身: 纯 StreamTable
  假设 快照授权的 (id, principal) 与该 id 当前流的 opener 不同
  当 入队一帧
  那么 该流不收到帧（复用 id 的另一 principal 不串收）

Scenario: 开流窗口内的变化不丢且基线在前
  Test:
    Package: fr-web-gateway
    Filter: a_reserved_control_stream_keeps_changes_then_prepends_the_baseline
  层级: unit
  替身: 纯 StreamTable
  假设 control 流先 reserve 后算基线，期间到达一次投影变化
  当 基线随后 prepend
  那么 出队序为基线在前、期间的变化仍保留

Scenario: 慢消费者的 control 队列有上界
  Test:
    Package: fr-web-gateway
    Filter: a_control_queue_over_its_cap_is_ended
  层级: unit
  替身: 纯 StreamTable
  假设 一帧超过队列字节帽
  当 入队
  那么 该流被一帧 `end` 终止，不无限缓冲
