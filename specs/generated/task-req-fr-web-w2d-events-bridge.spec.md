spec: task
name: "M5 W2-d Web $events 事件桥 + answerer 转发（事件身份/策略接线片）"
tags: [requirements, web, events, waterfall, rpc, w2d]
satisfies: [REQ-FR-WEB-EVENTS]
---

## Intent

M5 Web 入口 W2 的最后一片：把 `$events` 转发事件桥从 W1-c 的存根接成真实链路。W1-c 已交付帧协议（ready/emit/waterfall/cancel）、`EventHub`、`interactions` 门与 `$events/result` 结果校验，但身份与策略两侧仍是占位——`open_events` 把所有 generation 的 peer 硬编码为 `"browser"` 且 `answers` 恒 true；`$events/result` 的 peer 恒为常量、owner/interactions 由客户端 payload 自报；`broadcast_event` 用恒拒的 `OwnerOnlyDecider` 且非 `global` 资源恒判 `Invalid`；`/api` 座位不认领 `$events/result`。这三处叠加等于一个 fail-open 安全洞：任何能开 `$events` 的 socket 都能收 waterfall、任何客户端都能自报 owner 回执、广播永远到不了场。本片按 dsh `api/gateway/src/index.ts` 的真实语义接线（附录 v3 §6.1/§6.4/§7），并在 `fr-web-api` 侧补齐真实调用方：注册事件源、按唯一白名单转发 live 条目、作为 approval/user-questions 的 answerer 把请求经 waterfall 下发并有界等待浏览器回执。前端 `web/` 工程与应用层组件是独立的下一片，不在本片范围。

## Decisions

- **`$events` open 的 peer 唯一来源是载体外层帧**：`FramePayload` 已经带 `peer`（W2-c1 修 stream open fail-open 时加的）。open 必须读它，缺失即 `gateway/peer-disposed`，与 unary 座位、stream open 同一 fail-closed 规则，绝不当 owner、绝不问策略。`answers` 由 principal 决定（`principal.is_owner()`），非 owner 只能收受 access 过滤的 emit。
- **generation 记自己的 peer 与 principal**：`EventHub::Generation` 增 `principal` 字段（除既有 `peer_id`）。`open` 从调用方拿 peer_id + principal 两样；`start_waterfall` 只投给 `answers=true` 的 generation。这样 `$events/result` 能判「回执 peer 是否就是 generation 的 peer」，而广播能对每条流用**它自己的** principal 判 access。
- **`$events/result` 由 `/api` 座位特判认领，不经描述符**：dsh `claimsEndpoint` 对 `$events/result` 特判（它无描述符、无 mode、无参数 schema）。fr 对位：`rpc::serve` 在 `request_endpoint` 之后、媒体类型/body 解析之前认出 `$events/result`，走一条专门的 `serve_event_result` 路径——它仍要求 POST + JSON body + admitted Peer，但跳过描述符/命名参数/schema/access-decide/dispatch 全部步骤（这些对 `$events/result` 无意义），直接做身份门 + 结果解析 + `EventHub::receive_result`。`$events/result` 的成功应答是 `{ok:true}`（dsh `{ok:true, value:undefined}`），失败是普通 RPC 失败的 `{type:'server-response', rpcId, result:{ok:false,error}}` 投影。
- **`$events/result` 的 peer 取自请求，绝不取 payload**：座位拿到的是 carrier 已 admit 的 `request.peer`。身份门逐条对齐 dsh：peer 缺 → `gateway/peer-disposed`；`interactions != answer` → `gateway/interactions-forbidden`；principal 非 owner → `gateway/invocation-unavailable`（"only owner Peers answer forwarded Remote events"）；结果文档非法 → 输入无效；generation 不存在 → 无此目标；generation 的 peer != 回执 peer → `gateway/interactions-forbidden`（"Remote event result belongs to another Peer"）。结算复用既有 `EventHub::receive_result`（它已实现 result/rejected 立即结算、next 委派、向其它持有者广播 cancel 的语义）。
- **广播用真实 decider + 事件的资源 reader，逐 generation 决策**：`broadcast_event` 接到 `{event,args,resources?}`。owner generation 跳过策略全收。非 owner 的 generation：事件资源由白名单条目的 reader 解析（`session` → `Resource::scoped("session", id)`，无声明 → `global`），action 名 `event:<name>`（附录 §7 "动作名 `event:<name>`"），经 `WireDecider`（真 `remoteAccess#decide`）整帧决策。允许则收整帧、拒绝/资源无效/决策失败则对该 generation 丢弃，绝不发占位帧、绝不修剪 payload。解析与决策 MUST 在锁外（重入死判例：`remoteAccess#decide` 是 outbound require，持网关 Mutex 调用会 `reentrancy_cycle`）——先锁内快照 generation 的 (stream_id, principal) 列表，释放锁，逐条 resolve + decide，再回锁入队。
- **事件资源 reader 的解析归 `fr-wire::access` 既有机制，不新增读者服务**：白名单条目声明的是"从 args 的哪个位置取 session id"（dsh `resources: {session: (sessionId)=>sessionId}` / `{session: (summary)=>summary.sessionId}`）。fr 对位：在 `fr-wire` 把一个白名单条目形（`event` + `mode` + 可选 `session_arg` 取法标签）落成常量表，`broadcast_event` 按标签从 args 抽出 session id。这不是动态 reader 服务（那是 descriptor 的 `resources` reader 面），是事件条目的静态声明——简化正确且对齐 dsh 的 `resources` 回调。
- **白名单是 `fr-wire` 单一真源，28 条逐条分类**：`packages/api/remotes/src/remote-events.ts` 是唯一真源（28 条 = 2 waterfall + 26 emit；附录 §11.8 表逐条给了 fr 提供方状态）。在 `fr-wire` 落一张条目表，每条带 `mode`（emit/waterfall）、可选 `session_arg`、`status`（live/new-emit/dead/excluded）。钉测以等值断言把本表与 dsh 源的条目名集合逐条对齐（28 条不多不少、mode 一致）。`fr-web-api` 的事件源监听**live + new-emit** 集合（dead/excluded 不 listen、不转发），new-emit 的 5 条 `api-session/*` 由本片自己发射。
- **`api-session/*` 五条挂在既有内核事件上，不自造状态源**：`session/created`→`api-session/added`（载荷 = summary，由既有 `session-persistence#persisted-list` 行或 store 头构造）、`session/disposed`→`removed`（sessionId）、`agent/status`→`status`（sessionId, running=status=='running' 结构对位）、`agent/error`→`error`（sessionId, message=error 链文本）、`session/event` 中 `user/message` 且 source.kind=='user' →`activity`（sessionId, updatedAt=event.time）。载荷形状逐字对齐 dsh。发射失败是通知失败，绝不影响内核事件生产方（`emit` 的 `STATUS_FAILED` 被记录但吞掉，不改内核返回）。
- **answerer 转发沿用 PRD 19.2 条 58 既定形状，不重新设计**（2026-11-24 Phase 7 锁序修复：answerer 归属实例从 `fr-web-api` 迁至独立 cdylib 工件 `fr-web-answerer`，语义与本条款不变；广播 `broadcast-event` 同步迁为网关自监听，`fr-web-api` 只剩 bus-emit）：`fr-web-api` 在 attach 后（`web/api/attach` 已 commit `webServer`）注册为 approval 与 user-questions 的 answerer——先 D31 `grant` 给两个服务，再 `METHOD_REGISTER_ANSWERER` 注册本地端点。收到 answerer 请求：向网关注册的 `start-waterfall` 选择子发起 waterfall（携带 event 名 + agentId + wire-safe request），得到一个 event_id 与挂起登记，然后**有界等待**该 event_id 的 `$events/result` 回执。三件套照抄 `bounded-answerer-wait-pattern`：存活闸（`Arc<AtomicBool>`，teardown 置 false 并唤醒全部等待）→ `recv_timeout` 200ms 切片轮询 → 总预算兜底（默认 600s，可注入）；全部非应答出口（stop/预算/断连/disconnect）回 fail-closed delegate（审批 `delegate`、提问 `delegate:true`），并写一行 stderr 说明出口；迟到回执（等待方已走）经配对通道 send 失败时不得静默丢弃（stderr 一行）。等待期间 MUST NOT 持有网关锁或任何 dougong per-instance 锁：answerer 回调本身在 `require` 内（外层实例锁），所以 `start-waterfall` 必须是一次**非阻塞**的 outbound require（只登记待答并返回 event_id），真正的等待在适配器自己的内存通道上，绝不重入网关。
- **`start-waterfall` 是一个新选择子，语义非阻塞**：`EventHub::start_waterfall` 已生成 event_id + 帧 + holders 但无网关选择子暴露。新增 `METHOD_START_WATERFALL`（`fr-wire::services::typert_gateway`，取下一个空号），网关锁内调 `start_waterfall` 拿帧，锁外把帧按各 answering generation 入队（走 `streams` 的 events 队列或 mux downlink），答复 `{eventId, holders}`。它不等待、不阻塞；等待由调用方（`fr-web-api`）在内存上做。这样 gateway 侧永远没有跨实例的 park，规避 `reentrancy_cycle`。
- **回执回灌等待方只能走 pull，不能走回调（per-instance 锁死锁判例）**：`fr-web-api` 的 answerer 等待方正是发起 waterfall 的一方，它需要该 `event_id` 的结算 outcome。**不能**由网关回调本实例（emit 一个结算事件让本实例 listen）——dougong 的 per-instance 锁覆盖整个 foreign entry（含事件派发），答案方 `call` 阻塞期间本实例的 listen 永远进不来，即死锁。故采用与载体 `mux-poll` 同形的 pull：网关在结算（`receive_result`/`close`）时把 `{eventId, outcome}` 记入网关侧结算队列，新增 `METHOD_TAKE_SETTLED` 选择子排空该队列；`fr-web-api` 的 answerer 在**自己的 call 内**用嵌套 `require` 轮询 `take-settled`（短切片 + 总预算 + 存活闸），按 `event_id` 配对后唤醒等待。这条拉取不持任何实例锁做等待（等待在本实例 call 内，网关锁只在每次 require 的往返内短暂持有），不构成出站环、不重入死锁；`fr-web-api` 只用它取回挂起 waterfall 的结算，不据此维护任何会话/事件状态。

## Boundaries

<!-- lint-ack: output-mode-coverage — 本片产出是事件桥与 RPC 沿线协议/错误文本，唯一输出面是 stderr 诊断行（已由「预算耗尽写 stderr」「迟到回执写 stderr」两条场景覆盖），不涉 file-output -->

### Allowed Changes
- crates/fr-web-gateway/**
- crates/fr-web-api/**
- crates/fr-wire/**
- crates/fr/**
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-events-**
- specs/generated/task-req-fr-web-w2d-events-bridge.spec.md
- .planning/**

### Forbidden
- 不得实现前端 `web/` 工程或应用层组件（下一片）
- 不得实现 `settings/document-updated`/`schedule/changed`/`llm/adapters-updated` 等归属后续切片的新发射
- 不得接受浏览器内层 payload 自称的 peer/owner/interactions（唯一身份来源是 carrier 外层 peer）
- 不得在持有网关锁期间调用任何 outbound `require`（access 判定、decide、事件结算回调一律锁外）
- 不得让 `$events/result` 走描述符/命名参数/schema/access-decide/dispatch 链路（它是座位特判端点）
- 不得把 `$events/result` 自报的 `clientId` 当作身份来源，或以任何方式信任 payload 里的 peer 字段
- 不得让 answerer 等待在 `require` 内阻塞或重入网关（必须非阻塞 start-waterfall + 内存有界等待）
- 不得用无界等待或不可注入预算（钉测必须能在毫秒级验证预算兑现）
- 不得在广播时修剪 payload 或发占位帧给被拒的 generation
- 不得自造第二套会话状态源或第二套 access 判定
- 不得放宽既有断言或 lint 配置

## Completion Criteria

Rule: events-open — $events 开流身份

Scenario: 开流使用载体 peer 而非内层伪造
  Test:
    Package: fr-web-gateway
    Filter: a_stream_open_uses_the_carrier_peer_not_the_browser_claim
  层级: unit
  替身: 真 ShellState（外层 peer=owner，内层 payload 伪造 other）
  假设 外层帧注入 peer principal=owner，内层 payload 自称 principal=other
  当 打开 $events
  那么 generation 的 peer/principal 取外层 owner，ready 帧正常返回

Scenario: 缺失外层 peer 的开流 fail-closed
  Test:
    Package: fr-web-gateway
    Filter: an_events_open_without_a_carrier_peer_is_peer_disposed
  层级: unit
  替身: 真 ShellState（外层 peer 缺失）
  假设 载体未注入 peer
  当 打开 $events
  那么 应答 error 帧 code=`gateway/peer-disposed`，且未登记任何 generation

Scenario: interactions 非 answer 被拒
  Test:
    Package: fr-web-gateway
    Filter: an_events_open_without_answer_interactions_is_forbidden
  层级: unit
  替身: 真 ShellState（外层 peer interactions=none）
  假设 外层 peer interactions=none
  当 打开 $events
  那么 应答 error 帧 code=`gateway/interactions-forbidden`

Scenario: 非空 payload 被拒
  Test:
    Package: fr-web-gateway
    Filter: an_events_open_with_non_empty_args_is_arguments_invalid
  层级: unit
  替身: 真 ShellState（payload={args:{x:1}}）
  假设 payload 非 `{args:{}}`
  当 打开 $events
  那么 应答 error 帧 code=`gateway/arguments-invalid`

Rule: events-answers — waterfall 只发给 owner generation

Scenario: 非 owner generation 不收 waterfall
  Test:
    Package: fr-web-gateway
    Filter: only_owner_generations_receive_waterfall_frames
  层级: unit
  替身: 真 ShellState（一条 owner + 一条非 owner generation）
  假设 两条 generation 打开
  当 发起一条 approval/request waterfall
  那么 只有 owner generation 收到 waterfall 帧，非 owner 不收

Scenario: hasLiveClient 只计 answering 的 owner 流
  Test:
    Package: fr-web-gateway
    Filter: has_live_client_counts_only_answering_owner_generations
  层级: unit
  替身: 真 ShellState
  假设 仅一条非 owner generation 打开
  当 查询 live
  那么 为 false；owner generation 打开后为 true

Rule: events-result — $events/result 回执身份

Scenario: 非 owner 回执被拒
  Test:
    Package: fr-web-gateway
    Filter: a_non_owner_event_result_is_invocation_unavailable
  层级: unit
  替身: 真 ShellState（非 owner generation + 非 owner peer 回执）
  假设 非 owner generation 已打开
  当 该 Peer 发 `$events/result`
  那么 `gateway/invocation-unavailable`

Scenario: 异 Peer 回执被拒
  Test:
    Package: fr-web-gateway
    Filter: an_event_result_from_a_foreign_peer_is_forbidden
  层级: unit
  替身: 真 ShellState（generation 由 peer A 打开，peer B 回执）
  假设 generation 由 Peer A 打开，Peer B 发同一 clientId 回执
  当 处理 `$events/result`
  那么 `gateway/interactions-forbidden`

Scenario: 缺失 peer 的回执被拒
  Test:
    Package: fr-web-gateway
    Filter: an_event_result_without_a_carrier_peer_is_peer_disposed
  层级: unit
  替身: 真 ShellState（request.peer 缺失）
  假设 `/api/$events/result` 请求无外层 peer
  当 处理
  那么 `gateway/peer-disposed`，且事件不被结算

Scenario: 同 Peer owner 回执结算并向其它持有者 cancel
  Test:
    Package: fr-web-gateway
    Filter: an_owner_result_settles_the_waterfall_and_cancels_other_holders
  层级: unit
  替身: 真 ShellState（一个 waterfall 投给两条 owner generation）
  假设 两条 owner generation 都持有同一 waterfall，其一回执 result
  当 处理 `$events/result`
  那么 事件结算，另一条 generation 收到 cancel 帧

Scenario: next 委派且无其它持有者时结算
  Test:
    Package: fr-web-gateway
    Filter: a_next_result_delegates_and_settles_when_no_other_holder_remains
  层级: unit
  替身: 真 ShellState（单持有者）
  假设 只有一条 generation 持有该 waterfall
  当 它回执 next
  那么 事件结算

Scenario: 回执标识不存在的 generation 被拒
  Test:
    Package: fr-web-gateway
    Filter: an_event_result_for_an_unknown_generation_is_refused
  层级: unit
  替身: 真 ShellState（clientId 不存在）
  假设 clientId 不对应任何活动 generation
  当 处理 `$events/result`
  那么 被拒（无此目标），无帧结算

Rule: events-broadcast — 广播 access 过滤

Scenario: owner generation 全收
  Test:
    Package: fr-web-gateway
    Filter: an_owner_generation_receives_every_broadcast_frame
  层级: unit
  替身: 真 ShellState（owner generation）
  假设 owner generation 打开
  当 广播一条带 session 资源的事件
  那么 owner generation 收到整帧

Scenario: 非 owner 被拒则丢弃整帧
  Test:
    Package: fr-web-gateway
    Filter: a_denied_non_owner_generation_receives_no_broadcast_frame
  层级: unit
  替身: 真 ShellState + 脚本化 decider（拒绝）
  假设 非 owner generation 未被允许某会话
  当 广播该会话资源的事件
  那么 该 generation 不收该帧（无占位帧、payload 不修剪），owner 仍收

Scenario: 决策失败 fail-closed
  Test:
    Package: fr-web-gateway
    Filter: a_decider_failure_drops_the_frame_for_the_non_owner
  层级: unit
  替身: 真 ShellState + 脚本化 decider（返回错误）
  假设 remoteAccess 决策报错
  当 广播到非 owner generation
  那么 该 generation 不收该帧，owner 仍收

Scenario: 无 answering generation 时广播为无操作
  Test:
    Package: fr-web-gateway
    Filter: a_broadcast_with_no_answering_generation_is_a_no_op
  层级: unit
  替身: 真 ShellState（无 generation）
  假设 没有任何 generation 打开
  当 广播
  那么 无 downlink 帧且不报错

Rule: events-whitelist — 白名单转发

Scenario: 白名单常量表与 dsh 真源逐条对齐
  Test:
    Package: fr-wire
    Filter: the_forwarded_event_whitelist_matches_the_dsh_source
  层级: unit
  替身: 无（纯常量断言）
  假设 dsh 白名单 28 条（2 waterfall + 26 emit）
  当 读 fr-wire 条目表
  那么 事件名集合、mode、session 资源声明逐条一致，且不多不少

Scenario: live 条目转发为 broadcast
  Test:
    Package: fr-web-api
    Filter: a_live_host_event_is_forwarded_as_a_broadcast
  层级: unit
  替身: 脚本化网关（记录 broadcast 调用）
  假设 宿主 emit `commands/change`
  当 事件源收到
  那么 向网关发一条 `commands/change` 的 broadcast-event，args 原样

Scenario: 死源条目不监听不转发
  Test:
    Package: fr-web-api
    Filter: dead_source_events_are_never_listened_or_forwarded
  层级: unit
  替身: 无（检查 listen 集合）
  假设 白名单含 `cordis/request-run` 等死源
  当 构建事件源监听集合
  那么 死源/排除条目不在 listen 集合中

Rule: events-emit — api-session 五条发射

Scenario: 会话创建发射 added
  Test:
    Package: fr-web-api
    Filter: session_created_emits_api_session_added
  层级: unit
  替身: 脚本化 gateway emit 记录
  假设 内核发出 `session/created`
  当 fr-web-api 处理
  那么 发射 `api-session/added`，载荷为会话 summary

Scenario: 状态翻转发射 status
  Test:
    Package: fr-web-api
    Filter: agent_status_emits_api_session_status
  层级: unit
  替身: 脚本化 gateway emit 记录
  假设 内核发出 `agent/status`（running）
  当 fr-web-api 处理
  那么 发射 `api-session/status`，载荷 (sessionId, true)

Scenario: 会话事件中 user 消息发射 activity
  Test:
    Package: fr-web-api
    Filter: a_user_message_session_event_emits_api_session_activity
  层级: unit
  替身: 脚本化 gateway emit 记录
  假设 内核 `session/event` 为 user/message 且 source.kind='user'
  当 fr-web-api 处理
  那么 发射 `api-session/activity`，载荷 (sessionId, time)

Scenario: 发射失败不影响内核生产方
  Test:
    Package: fr-web-api
    Filter: a_failed_api_session_emit_does_not_fail_the_kernel_event
  层级: unit
  替身: 脚本化 gateway emit 报错
  假设 emit 返回失败
  当 处理 `session/created`
  那么 处理成功返回（不向上抛错）

Rule: events-answerer — answerer 转发

Scenario: 审批请求经 waterfall 下发并有界等待回执
  Test:
    Package: fr-web-answerer
    Filter: an_approval_ask_is_forwarded_as_a_waterfall_and_awaits_the_result
  层级: unit
  替身: 脚本化网关（start-waterfall 返回 eventId + take-settled 回灌 result）
  假设 一条 approval answerer 请求到达
  当 转发
  那么 网关收到一条 approval/request 的 start-waterfall，等待方从 take-settled 取回结算后以答案词应答

Scenario: 预算耗尽回 fail-closed delegate 并写 stderr
  Test:
    Package: fr-web-answerer
    Filter: an_expired_answerer_wait_delegates_and_reports_the_exit
  层级: unit
  替身: 脚本化网关（take-settled 永不回灌结算）；注入毫秒级预算
  假设 注入极短预算且无回执
  当 等待结束
  那么 审批回 `delegate`（提问回 `delegate:true`），且有 stderr 诊断

Scenario: teardown 立即 fail-closed delegate
  Test:
    Package: fr-web-answerer
    Filter: an_answerer_wait_ends_immediately_on_teardown
  层级: unit
  替身: 脚本化网关（永不回灌）+ 触发存活闸
  假设 等待中存活闸被置 false
  当 等待返回
  那么 回 fail-closed delegate，不睡满预算

Scenario: 迟到回执不静默丢弃
  Test:
    Package: fr-web-answerer
    Filter: a_late_event_result_is_not_silently_dropped
  层级: unit
  替身: 脚本化网关（take-settled 在等待方离开后才回灌结算）
  假设 等待方已超时离开，迟到的结算到达
  当 answerer 末次排空
  那么 有一行 stderr 诊断记录被丢弃的回执
