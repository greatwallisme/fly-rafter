spec: task
name: "M5 W2-c1 Web 描述符注册 + mux 下行推送 + session.follow（stream 首片）"
tags: [requirements, web, rpc, session, stream, w2c1]
satisfies: [REQ-FR-WEB-SESSION-STREAM]
---

## Intent

M5 Web 入口 W2-c 的第一片（附录 v3 §6.1/§8.1/§12 W2；dsh `api/session-controller/src/history.ts` 与 `api/gateway/src/stream-server.ts`）：让 RPC 面在真实装配下第一次真正可达，并交付第一条 stream 端点。三件事——(1) 补上 W2-a 已定却从未落地的**描述符注册**：`fr-web-api` 在 attach 时经 `typertGateway#register-endpoint` 逐条注册它导出的每个方法（此前真机 boot 后任何 `/api/session/*` 都答 `gateway/invocation-unavailable`，W2-b 在真实装配下不可达）；(2) 补上 mux 的**下行推送通道**：现有协议是严格请求-应答（载体收一帧 → `require mux-frame` → 写回 downlinks），跨 dylib 无法向已打开的 socket 推帧，故网关新增 `mux-poll`，载体在有 live 流时按短节拍拉取待发帧；(3) 交付 `session.follow`：适配器算首帧 snapshot（header/cursor/records/hasMore/projections/assistantStream?），网关接管 live 尾巴（它本就 listen `session/event` 与 `agent/assistant-stream`），按 seq 连续性投递 durable 帧与 assistant-stream 帧。`session.control` 与 `session.attachment` 归 W2-c2。

## Decisions

- **描述符注册由适配器在 attach 内完成**：`fr-web-api::attach` 在 `grant('typertGateway','webApi')` 成功之后、注册 exact 路由的同时，经 `typertGateway#register-endpoint`（选择子 2）逐条注册自己的方法描述符表。表覆盖 W2-b 的 16 个 unary 方法与本片的 `follow`（`mode=stream`），每条给出 `{namespace,method,mode,parameters:[{wire,required,schema}],resources?,cancellation?}`；参数与各方法实际读取的 wire args 一致（`list`/`modelCatalog`/`canOpenWorkspacePath`/`initializeDefaultModel` 无参数；`search` 必填 `query:string`；`page` 必填 `address:any`、可选 `throughSeq:integer`/`beforeSeq:integer`/`maxMessages:integer`/`turnWindow:any`；`follow` 必填 `address:any`、可选 `maxMessages:integer`/`turnWindow:any`/`assistantStream:boolean`）。任一注册被拒（未知 wire kind 或重复注册）即 attach 失败并写 stderr（dylib ABI 无拒绝文本通道），绝不半注册后继续。
- **注册表是网关的既有面，不新增注册机制**：`register-endpoint` 的 handler（W2-a 已交付）负责 wire schema 总体转换与重复注册拒绝；本片只补调用方与真装配探点。真装配探点硬条件：boot 完成后 `POST /api/session/list` 不答 `gateway/invocation-unavailable`，且网关描述符表含 `session/follow`（`mode=stream`）。
- **mux 下行用载体拉取（跨 FFI 不能推的决定性约束）**：网关新增选择子 `typertGateway#mux-poll`（`METHOD_MUX_POLL = 10`）。请求 `{streamIds: [string]}`——载体递交该 socket 打开过的全部 id；应答 `{downlinks: [string], closed: [string]}`——`downlinks` 是这些流自上次 poll 以来全部待发下行帧按入队序拼接，`closed` 是已被服务端终止（其 `end` 或 `error` 帧已交付）的 id，载体据此从自己的 live 集合移除、此后不再递交。网关为每个 live 逻辑流维护一条 `VecDeque<String>` 待发队列；未打开过的 id 静默跳过（不报错、不断 socket）。
- **为什么是拉取而不是写线程或反向推送**：载体持 socket（含 TLS `StreamOwned`），rustls 会话层不允许并发 `complete_io`，每连接写线程要么令读写序列化互相饿死、要么手拼 epoll；`webServer#stream-deliver` 反向推送则反转调用方向并要求网关反查连接归属。拉取在单一 socket 线程内完成读/写/心跳，顺序天然正确、无新线程、无锁竞争；`POLL_TICK_MS = 16` 只在存在 live 流时生效（每 tick 一次 `require`），无 live 流时退回既有心跳节拍，心跳语义不变。载体在**每次收到上行帧之后**与**每个超时 tick** 各 poll 一次，保证有上行帧时无额外延迟。
- **stream open 的网关路径**：`mux-frame` 收到 `open` 且端点描述符 `mode=stream` 时，网关走与 unary 相同的校验顺序（描述符解析 → exact named args → `fr-schema` 校验 → access decide），再经 `webApi#stream-open`（新选择子 `METHOD_STREAM_OPEN = 7`，载荷 `{endpoint,args,principal,rpcId}`）向适配器索取首帧与其 live 尾巴的订阅描述：应答 `{frames:[Value], follow:{sessionId,nextSeq,includeAssistant}|null}`。适配器对 `session/follow` 答 snapshot 一帧 + `follow` 描述；对未实现的 stream 端点答 `None`（网关映射 `gateway/invocation-unavailable`）。`follow` 为 `null` 表示该流只有首帧、没有 live 尾巴（网关随即入队 `end`）。首帧开始直接入队，不做额外包装。
- **live 尾巴归网关，因为它已经持有事件源**：网关 descriptor 的 `listen` 新增 `session/event`、`session/created`、`session/disposed`、`agent/assistant-stream`（listen 表不属于静态 inject 集合，adapter/网关的 inject 集合均不变）。`session/event` 载荷 `{sessionId,event}`：命中某 follower 的 `sessionId` 时，`event.seq` 必须等于该 follower 的 `nextSeq` → 入队 `{type:'event',event}` 并 `nextSeq += 1`；小于则静默丢弃（重复投递）；大于则入队该流的 `error` 帧（`gateway/internal`，message 含 `session event stream skipped seq <expected>`）并终止该流。`session/created` 载荷携带该 id 与后缀事件：对已打开且 `nextSeq` 落后于后缀的 follower，按 `nextSeq` 序补投（dsh `snapshotEvents(snapshotCursor+1)` 语义）。`session/disposed` 清除该会话的 assistant 折叠并终止其 followers（入队 `end`）。
- **assistant-stream 折叠在网关**（dsh `SessionAssistantStreamAccumulator`）：`agent/assistant-stream` 载荷是 batch `{sessionId,frames}`，网关按 session 折叠 `{revision, activeAttempt?}`——`start` 且 `revision==1` 且当前 `revision!=0` 先重置；`revision != current+1` 记为断代（清 `activeAttempt`、采纳新 `revision`、置 dirty）；连续帧维护 attempt 的 `attemptId`/`startedAfterSeq`（该帧观测时已提交 seq，取 follower 无关的全局最近值）/`turn`/`step`/`nextIndex`/`stream`（`chunk` 的 `index != nextIndex` 即放弃 attempt、`nextIndex` 不推进）；`end` 结束 attempt。折叠维护一个单调递增的 `ordinal`（每接受一帧 +1），`follow.includeAssistant` 时记录开流切点 ordinal，此后只把 `ordinal > cut` 的 chunk/start/end 帧以 `{type:'assistant-stream',frame}` 入队——基线里已表达的帧不重复下发。
- **`session.follow` 首帧逐字对齐 dsh**：`address.kind == 'session'` 按 `sessionId`；`kind == 'subagent'` 按 `childSessionId` 且要求日志头 `parentSession` 等于 `address.parentSessionId`，否则 `subagent/unauthorized`（details 带 `childSessionId`）；缺失会话 → `session/not-found`（`subagent` 为 `subagent/not-found`，details 带 `parentSessionId`/`childSessionId`）。首帧 `{type:'snapshot', header, cursor, records, hasMore, projections, assistantStream?}`：`cursor` 为日志最大 seq（空日志 `-1`）；`records`/`hasMore` 由与 `session.page` **同一个分页函数**以 `throughSeq=cursor` 与请求的 `maxMessages`/`turnWindow` 计算；`projections` 为 `{asOfSeq:cursor, values:{}}`（本片不接实时投影，如实空值而非伪造）；`assistantStream` 仅在 `assistantStream:true` 时出现，内容为折叠快照 `{revision, activeAttempt?}`（无活动 attempt 时只有 `revision`）。
- **请求校验复用既有拒绝族**：`maxMessages` 非正/非安全整数 → `gateway/bad-request`；`turnWindow.minMessages` 非正或超 `maxMessages`、`minTurns` 非正 → `gateway/bad-request`；`address` 既无 `sessionId` 也无 `childSessionId` → `gateway/bad-request`。这些文本与 `page` 的既有校验共用同一批消息（同一 helper），不写第二套。
- **测试替身与探点**：网关侧用「真 `ShellState` + 脚本化假 vtable」钉 `mux-poll`、`stream-open` 派发、durable 事件投递、seq 跳号、assistant 折叠与切点过滤；适配器侧用「脚本化 `Services` 假」钉 `follow` 首帧形状、子代理归属拒绝、`assistant-stream` 键的 opt-in；真装配探点在 `crates/fr/tests/web_entry.rs` 增一条：boot 后读网关描述符表或对 `session/list` 走线上 RPC，断言不再 `gateway/invocation-unavailable`。
<!-- lint-ack: output-mode-coverage — 本片产出是 RPC 沿线协议与诊断文本，无 CLI 输出模式；stderr 仅为 attach 拒绝的 dylib 诊断（由「注册失败即 attach 失败」场景断言 attach 返回失败） -->
<!-- lint-ack: flag-combination-coverage — 描述符条目里的字段名（wire/required）不是 CLI 开关；本片无命令行旗标 -->

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr-web-gateway/**
- crates/fr-web/**
- crates/fr-wire/**
- crates/fr/**
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-session-stream-web-session-stream-m5-w2-c1.md
- specs/generated/task-req-fr-web-w2c1-stream.spec.md
- .planning/**

### Forbidden
- 不得实现 `session.control`（baseline + projection 替换帧）或 `session.attachment`（multipart）
- 不得在 `session.follow` 的 snapshot 里伪造 `projections.values`（本片如实 `{}`）
- 不得为 reducer 推送引入每连接写线程、反向 `stream-deliver` 或第二套 socket 归属
- 不得改变 `fr-web-api` 或 `fr-web-gateway` 的 descriptor 静态 inject 集合
- 不得手写第二套参数校验或第二套 wire schema 转换
- 不得让 assistant-stream 基线帧与其后的重复帧同时下发（同一 attempt 不得双投）
- 不得放宽既有断言或 lint 配置

## Completion Criteria

Rule: descriptor-registration — 描述符注册与可达性

Scenario: 真装后 session 方法可达
  Test:
    Package: fr
    Filter: web_assembly_registers_session_descriptors
  层级: e2e
  替身: 真装 web profile + 真实 cdylib 工件
  假设 web profile 真装启动完成（listener 绑 OS 分配端口）
  当 对网关 `/api` 座位发 `POST /api/session/list`（合法信封）
  那么 答复不是 `gateway/invocation-unavailable`（描述符已注册，派发抵达适配器）

Scenario: 注册失败即 attach 失败
  Test:
    Package: fr-web-api
    Filter: a_refused_descriptor_registration_fails_the_attach
  层级: unit
  替身: 真实 ShellState + 假 grant/require（require 对 register-endpoint 答失败）
  假设 attach 事件处理且 `register-endpoint` 首次调用被拒
  当 attach
  那么 attach 返回失败（错误文本含端点名），不继续注册后续描述符

Scenario: 注册载荷与导出方法一致
  Test:
    Package: fr-web-api
    Filter: the_descriptor_table_covers_every_exported_method
  层级: unit
  替身: 纯表检查
  假设 适配器的描述符表
  当 逐条比较 `session` 命名空间的方法集合
  那么 覆盖 W2-b 的 16 个 unary 方法与 `follow`，且只有 `follow` 的 `mode` 为 stream

Scenario: stream 端点不接受 unary 调用
  Test:
    Package: fr-web-gateway
    Filter: a_stream_endpoint_refuses_unary_dispatch
  层级: unit
  替身: 真实注册表 + 脚本化适配器
  假设 `session/follow` 以 `mode=stream` 注册
  当 经 `/api` unary 座位调用
  那么 `gateway/signature-invalid`，适配器未被调用

Rule: mux-poll — 下行推送传输

Scenario: 队列空时 poll 无输出
  Test:
    Package: fr-web-gateway
    Filter: mux_poll_is_empty_for_a_quiet_stream
  层级: unit
  替身: 真实 ShellState
  假设 一条已 open 的流且队列空
  当 `mux-poll` 该 streamId
  那么 `downlinks` 与 `closed` 均为空

Scenario: 入队帧按序取出且只取一次
  Test:
    Package: fr-web-gateway
    Filter: mux_poll_drains_the_queue_in_order_once
  层级: unit
  替身: 真实 ShellState
  假设 一条流入队两帧
  当 连续两次 `mux-poll`
  那么 第一次按入队序返回两帧，第二次为空

Scenario: 结束帧之后该流进入 closed
  Test:
    Package: fr-web-gateway
    Filter: mux_poll_reports_terminated_streams
  层级: unit
  替身: 真实 ShellState
  假设 一条流的 `end` 帧已入队
  当 `mux-poll`
  那么 返回该 `end` 帧且该 id 出现在 `closed`；再次 poll 不再返回帧

Scenario: cancel 与 mux-close 丢弃队列
  Test:
    Package: fr-web-gateway
    Filter: cancel_and_mux_close_discard_queued_frames
  层级: unit
  替身: 真实 ShellState
  假设 两条流各自入队若干帧，其一收到 `cancel`、另一条随 `mux-close` 关闭
  当 `mux-poll` 两条
  那么 两条都不再返回任何帧

Scenario: 载体在无上行帧时也能下行
  Test:
    Package: fr-web
    Filter: the_carrier_polls_and_writes_without_an_uplink_frame
  层级: integration
  替身: 真实监听器 + 脚本化网关端点
  假设 一条已 open 的 live 流，脚本化网关在 `mux-poll` 时返回一帧
  当 socket 静置（无上行帧）超过一个 poll 节拍
  那么 该帧被写到 socket 上（客户端收到）

Scenario: 载体把超时节拍与心跳区分开
  Test:
    Package: fr-web
    Filter: the_poll_tick_is_armed_only_while_a_stream_is_live
  层级: unit
  替身: 纯状态机
  假设 无 live 流 / 有一条 live 流
  当 读取该 socket 的读超时
  那么 前者为心跳间隔、后者为 poll 节拍（16ms）

Scenario: mux-poll 选择子与 fr-wire 等值
  Test:
    Package: fr-web-gateway
    Filter: the_mux_poll_selector_matches_the_wire_constant
  层级: unit
  替身: 常量等值
  假设 fr-wire 的 `METHOD_MUX_POLL` 与网关本地常量
  当 比较
  那么 两者相等（同为 10）

Rule: follow-open — session.follow 首帧

Scenario: snapshot 首帧形状
  Test:
    Package: fr-web-api
    Filter: follow_answers_a_snapshot_matching_the_page_shape
  层级: unit
  替身: 脚本化 Services
  假设 冷读日志有 3 条事件（最大 seq=2），请求缺省 maxMessages
  当 `session/follow`（经 stream-open）
  那么 首帧 `type=snapshot`、`cursor=2`、`records`/`hasMore` 与同参 `page` 一致、`projections={asOfSeq:2,values:{}}`，且 `follow.nextSeq=3`

Scenario: 会话缺失
  Test:
    Package: fr-web-api
    Filter: follow_rejects_a_missing_session
  层级: unit
  替身: 脚本化 Services
  假设 冷读答无 log
  当 `session/follow`
  那么 `session/not-found`，details 带 `sessionId`

Scenario: 子代理归属校验
  Test:
    Package: fr-web-api
    Filter: follow_rejects_a_foreign_subagent_parent
  层级: unit
  替身: 脚本化 Services
  假设 `address.kind=subagent`，日志头 `parentSession` 与 `parentSessionId` 不符
  当 `session/follow`
  那么 `subagent/unauthorized`，details 带 `childSessionId`

Scenario: assistant-stream 仅按需出现
  Test:
    Package: fr-web-api
    Filter: follow_omits_the_assistant_stream_baseline_unless_requested
  层级: unit
  替身: 脚本化 Services
  假设 请求分别缺省与带 `assistantStream:true`
  当 `session/follow`
  那么 前者 snapshot 无 `assistantStream` 键，后者带该键

Scenario: 请求窗口非法即拒绝
  Test:
    Package: fr-web-api
    Filter: follow_rejects_an_invalid_history_window
  层级: unit
  替身: 脚本化 Services
  假设 `maxMessages:0`；另一情形 `turnWindow.minMessages` 超 `maxMessages`
  当 `session/follow`
  那么 两者都 `gateway/bad-request`，且不读日志

Rule: follow-tail — durable 事件投递

Scenario: 顺序事件按序投递
  Test:
    Package: fr-web-gateway
    Filter: durable_events_reach_the_follower_in_order
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 一条 follower 打开于 `nextSeq=3`
  当 收到 seq=3 与 seq=4 的 `session/event`
  那么 队列依次得到两帧 `{type:'event'}`，且该流未被终止

Scenario: seq 跳号终止该流
  Test:
    Package: fr-web-gateway
    Filter: a_sequence_gap_terminates_the_stream
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 follower 期望 seq=3
  当 收到 seq=5 的 `session/event`
  那么 队列得到该流的 `error` 帧且 code 为 `gateway/internal`（message 含 `skipped seq 3`）

Scenario: 重复事件被静默丢弃
  Test:
    Package: fr-web-gateway
    Filter: a_replayed_event_below_the_cursor_is_dropped
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 follower 期望 seq=4
  当 收到 seq=3 的 `session/event`
  那么 队列为空（不投递、不报错）

Scenario: 别的会话的事件不串流
  Test:
    Package: fr-web-gateway
    Filter: events_for_another_session_do_not_reach_the_follower
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 一条 follower 关注 session A
  当 收到 session B 的 `session/event`
  那么 队列为空

Scenario: session/created 补投后缀
  Test:
    Package: fr-web-gateway
    Filter: session_created_replays_the_missing_suffix
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 follower 的 `nextSeq=3`，`session/created` 携带 seq=3、4 的后缀
  当 网关处理
  那么 队列依次得到 seq=3、4 两帧

Scenario: 会话释放终止 follower
  Test:
    Package: fr-web-gateway
    Filter: session_disposed_ends_the_followers
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 一条 follower 打开
  当 收到该 id 的 `session/disposed`
  那么 队列得到 `end` 帧且该流进入 closed

Rule: assistant-fold — assistant-stream 折叠

Scenario: 断代重置活动 attempt
  Test:
    Package: fr-web-gateway
    Filter: a_revision_reset_clears_the_active_attempt
  层级: unit
  替身: 纯折叠
  假设 折叠在 revision=5 有活动 attempt
  当 接受 `start` 且 revision=1
  那么 活动 attempt 清空、revision=1、ordinal 继续递增

Scenario: chunk 索引不连续放弃 attempt
  Test:
    Package: fr-web-gateway
    Filter: a_non_contiguous_chunk_abandons_the_attempt
  层级: unit
  替身: 纯折叠
  假设 活动 attempt 的 `nextIndex=2`
  当 接受 `chunk.index=4`
  那么 活动 attempt 清空（`activeAttempt` 消失），revision 照常推进

Scenario: 基线之后只下发新帧
  Test:
    Package: fr-web-gateway
    Filter: only_frames_after_the_opening_cut_are_forwarded
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 follower 的 assistant 切点为 2，折叠已接受 ordinal 1..2
  当 接受 ordinal 3 的 chunk
  那么 队列得到一帧 `{type:'assistant-stream'}`；ordinal <= 2 的帧不再出现

Scenario: 未 opt-in 时不投递 assistant 帧
  Test:
    Package: fr-web-gateway
    Filter: a_follower_without_assistant_opt_in_receives_no_assistant_frames
  层级: unit
  替身: 真实 ShellState + 脚本化 stream-open
  假设 follower 的 `includeAssistant=false`
  当 接受任何 assistant 帧
  那么 队列为空

Scenario: 折叠快照形状
  Test:
    Package: fr-web-gateway
    Filter: the_fold_snapshot_carries_the_revision_and_active_attempt
  层级: unit
  替身: 纯折叠
  假设 接受 `start`(revision=1,turn=1,step=1) 与一个 chunk
  当 读快照
  那么 `revision=1` 且 `activeAttempt` 带 `attemptId`/`startedAfterSeq`/`nextIndex=1`

Scenario: 会话释放清除折叠
  Test:
    Package: fr-web-gateway
    Filter: session_disposed_clears_the_fold
  层级: unit
  替身: 纯折叠 + 真实 ShellState
  假设 某 session 已有折叠
  当 收到该 id 的 `session/disposed`
  那么 该 session 的折叠被移除
