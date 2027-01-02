spec: task
name: "Phase 10.7：goal-round-driver 与 session-auto-resume 深度对齐（定向事件面 + writer-held + inbox prepend）"
tags: [requirements, agent-loop, goal, session, web, phase10]
satisfies: [REQ-FR-AGENT-LOOP, REQ-FR-SESSION, REQ-FR-WEB-API]
---

## Intent

闭合 Phase 10.7 可消除的 goal-round-driver / session-auto-resume 偏差：
1. pump 的定向事件面必须携带消费者实际读取的字段：`session/event-projection` 的 `turn/end` 保留 `reason`（否则 goal 驱动在真实运行路径漏判 max-tokens/aborted/disposed）；新增 `session/event-auto-resume` 定向面承载 `turn/start`、`turn/end`、`session/title`，auto-resume 不再订阅全量 `session/event`。
2. 物理层已有的跨进程写租约必须产出 dsh 的稳定错误码 `session/writer-held`：`session-persistence#session-resume` 对 `AlreadyOwned` 携带该 code token；Web `ensure_live` 映射为 `session/writer-held`（details `{sessionId}`）；auto-resume 归类为 coded failure 并保留 marker。
3. agent wire 新增 `inbox-prepend`（dsh `agent.inbox.prepend('next-step', …)`）；goal 驱动恢复 rejected 批次的其余 claimed 消息改为逆序 prepend，保持原顺序置前。

其余确属 fr 架构限制的偏差（无 `agent/created` 监听、pre-step 本地 goal 缓存、`waitForTreeWork` 轮询探针、`goal/changed` 扩展字段、session-auto-resume 本地日志折叠、启动同步写/watch-poll 合并）在本切片保持记录。

## Decisions

- `fr-wire` MUST：`services::events::EVENT_SESSION_AUTO_RESUME = "session/event-auto-resume"`；`services::agent::METHOD_INBOX_PREPEND = 28`；`outbound::coded_error_detail(detail, code)` 从一层或多层 `{"error":"…"}` 传输信封中提取 `"<code>: <detail>"` 的 detail，且 code 必须位于解包后消息头（避免不透明 session id/其他消息内嵌 token 伪造 coded failure），否则返回 `None`。
- `fr` pump MUST：`turn/end` 的 `session/event-projection` data 保留 `reason`（`turn` 仍保留，workspace-changes 的 `session/event-turn` 仍为最小 `{turn}`）；`turn/start`、`turn/end` 追加完整事件行的 `session/event-auto-resume` 路由；`session/title` 只路由到 count 与 `session/event-auto-resume`；无消费面的事件只发 count；缺 `event` 对象的畸形记录退化为 count 路由且不 panic；关停的 `final_drain` 对 `session/event` 记录同样投递定向面（不得只发全量镜像）。
- `fr-agent-loop` MUST：`agent` 服务新增方法 28 `inbox-prepend`（`{sessionId, message, wakeup?}` → `{queued:true}`），入队 `InboundCommand::PrependInput { target: NextStep, message, wakeup }`；`wakeup:true` 在空闲时启动 turn（fr 异步恢复等价于 dsh 同步 prepend 在 turn-end 前的可见性），默认 false；loop 线程将其落为 durable `agent/inbox/spliced` head 插入，已在任一队列 pending 的重复 id 跳过（dsh `restoreOtherClaimed` 守卫）；畸形载荷拒绝且不产生命令；realm child 的 `session_method_entry` 路由表必须覆盖该方法（否则回落 parent 报 `not registered`）。本地选择子表与 fr-wire 等值钉测同步。
- `fr-goal-round-driver` MUST：`DriverSeams::prepend` 调 `agent#inbox-prepend` 并传 `wakeup:true`；rejected 批次恢复按 dsh `restoreOtherClaimed` 逆序遍历其余 claimed 消息逐个 prepend（最终顺序保持原批次顺序），不再用 `agent#steer` 追加；prepend 首次失败时保留该条及其之前未发送的消息回到 deferred 队列供下次 drive 重试并告警（含 message id），不得静默丢弃已 claimed 输入；`prompt-rejected` block 仍由 worker 异步执行。
- `fr-session-store` MUST：`session-resume` 的 `open_write` 失败若为任一写占用文本（`is already owned by another writer` / `is already owned by an active write handle` / `write lock could not be verified against its lock file`），错误文本以 `session/writer-held: ` 开头；其他失败文本原样。
- `fr-web-api` MUST：`ensure_live` 的冷会话 resume 失败按序映射：`not found` → `session/not-found`；`session/writer-held` → `session/writer-held`（message 为 detail、details `{sessionId}`）；其他 → `gateway/internal`。
- `fr-session-auto-resume` MUST：descriptor 只监听 `session/event-auto-resume`（id 1）；`resolve_agent` 先归类 `session/writer-held` code token（不得被消息中的 not found 子串遮蔽），再映射 not-found/uncoded；writer-held 保留 marker 并落 coded 失败报告；恢复线程仍本地折叠 turn 状态（不调用 `session-projections#state-of`，避免回折自身 fold 端点的 reentrancy）。

## Boundaries

### Allowed Changes
- crates/fr-wire/src/outbound.rs
- crates/fr-wire/src/services/agent.rs
- crates/fr-wire/src/services/misc.rs
- crates/fr-wire/AGENTS.md
- crates/fr/src/pump.rs
- crates/fr/AGENTS.md
- crates/fr-agent-loop/src/agent_service.rs
- crates/fr-agent-loop/src/plugin_shell.rs
- crates/fr-agent-loop/src/plugin_shell/dispatch.rs
- crates/fr-agent-loop/src/plugin_shell/lifecycle.rs
- crates/fr-agent-loop/src/plugin_shell/mailbox.rs
- crates/fr-agent-loop/src/plugin_shell/state.rs
- crates/fr-agent-loop/src/plugin_shell/tests.rs
- crates/fr-agent-loop/src/driver.rs
- crates/fr-agent-loop/src/driver/tests_loop.rs
- crates/fr-agent-loop/src/loop_inbox.rs
- crates/fr-agent-loop/AGENTS.md
- crates/fr-goal-round-driver/src/driver.rs
- crates/fr-goal-round-driver/src/driver_tests.rs
- crates/fr-goal-round-driver/src/outbound.rs
- crates/fr-goal-round-driver/AGENTS.md
- crates/fr-session-auto-resume/src/outbound.rs
- crates/fr-session-auto-resume/src/plugin_shell.rs
- crates/fr-session-auto-resume/src/plugin_shell/tests.rs
- crates/fr-session-auto-resume/src/driver_tests.rs
- crates/fr-session-auto-resume/AGENTS.md
- crates/fr-session-store/src/service/lifecycle.rs
- crates/fr-session-store/src/service/tests.rs
- crates/fr-session-store/src/service/tests_deletion.rs
- crates/fr-session-store/AGENTS.md
- crates/fr-web-api/src/session.rs
- crates/fr-web-api/src/session/create.rs
- crates/fr-web-api/src/session/tests_semantics.rs
- crates/fr-web-api/AGENTS.md
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-7-goal-auto-resume-alignment.spec.md
- specs/generated/task-req-fr-phase10-goal-round-driver.spec.md
- specs/generated/task-req-fr-phase10-session-auto-resume.spec.md
- .planning/**

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 goal-round-driver 的 pre-step 门改为跨插件 require
- 不得让 session-auto-resume 恢复线程改走 `session-projections#state-of`
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得把其他 Phase 10/11/12 条目的改动混入本切片

## Completion Criteria

Scenario: turn/end 投影路由必须保留 reason（缺失会使 max-tokens/disposed 漏判）
  Test:
    Package: fr
    Filter: session_event_routes_keep_turn_end_reason_for_projection
  假设 pump 收到带 `{"turn": 3, "reason": {"kind": "max-tokens"}}` 的 turn/end 事件
  当 构建定向路由
  那么 `session/event-projection` 的 data 同时携带 turn 与 reason

Scenario: session/title 只路由到 auto-resume 定向面而不广播到其他面
  Test:
    Package: fr
    Filter: session_event_routes_route_session_title_only_to_auto_resume
  假设 pump 收到 session/title 事件
  当 构建定向路由
  那么 路由为 count 与 `session/event-auto-resume` 两行且后者原样携带事件行

Scenario: 无消费面事件不得扇出到任何观察面
  Test:
    Package: fr
    Filter: session_event_routes_keep_unobserved_events_count_only
  假设 pump 收到 step/end 事件
  当 构建定向路由
  那么 只产生 `session/event-count`

Scenario: 畸形会话事件记录退化为 count 面而不 panic
  Test:
    Package: fr
    Filter: session_event_routes_tolerate_a_record_without_event_object
  假设 pump 收到的记录 `event` 字段不是对象
  当 构建定向路由
  那么 只产生 `session/event-count`

Scenario: auto-resume 描述符 listen 表只含定向面
  Test:
    Package: fr-session-auto-resume
    Filter: descriptor_listens_only_to_the_auto_resume_face
  假设 读取 auto-resume 插件描述符
  当 检查 listen 表
  那么 listen 仅含 `session/event-auto-resume: 1`（不含全量 `session/event`）

Scenario: auto-resume setup 注册 host-only 投影并启动核心
  Test:
    Package: fr-session-auto-resume
    Filter: plugin_shell_opens_the_domain_registers_the_projection_and_grants_web_api
  假设 auto-resume 插件 setup
  当 执行 setup
  那么 投影注册 `sessionAutoResumeTurn` stateVersion 1 fold，授权与域打开完成

Scenario: 嵌套传输信封中的 coded detail 被正确解出
  Test:
    Package: fr-wire
    Filter: coded_error_detail_unwraps_nested_transport_envelopes
  假设 错误字符串嵌套一层或两层 `{"error":"…"}` 且内含 `session/writer-held: <detail>`
  当 调用 coded_error_detail
  那么 返回去掉 code 前缀的 detail 文本

Scenario: 无 code、他码或内嵌 token 不得被误判为 coded failure
  Test:
    Package: fr-wire
    Filter: coded_error_detail_returns_none_for_uncoded_messages
  假设 错误文本为 plain text、`session/not-found: …`，或错误消息中的不透明会话 id 内嵌了 `session/writer-held:`
  当 查询 `session/writer-held` 的 detail
  那么 返回 None

Scenario: resume 写占用拒绝携带 session/writer-held 前缀
  Test:
    Package: fr-session-store
    Filter: dispose_releases_the_lease_so_resume_reopens_in_process
  假设 会话仍持有写租约
  当 调用 session-resume
  那么 错误以 `session/writer-held: ` 开头且仍包含 `already owned`

Scenario: Web 冷会话恢复将 writer-held 映射为 session/writer-held
  Test:
    Package: fr-web-api
    Filter: a_cold_session_resume_failure_maps_writer_held
  假设 agent#resume 返回带 `session/writer-held` token 的写占用错误
  当 session/prompt 需要先恢复冷会话
  那么 答复 `session/writer-held`，message 为 detail 且 details.sessionId 为会话 id

Scenario: Web 冷会话恢复对未知错误保持 gateway/internal
  Test:
    Package: fr-web-api
    Filter: a_cold_session_resume_failure_remains_internal_for_unknown_errors
  假设 agent#resume 返回无 code 的 "boom"
  当 session/prompt 需要先恢复冷会话
  那么 答复 `gateway/internal` 而非伪造业务码

Scenario: Web 冷会话缺失仍映射为 session/not-found
  Test:
    Package: fr-web-api
    Filter: a_cold_session_resume_failure_maps_to_not_found
  假设 agent#resume 返回 not found
  当 session/prompt 需要先恢复冷会话
  那么 答复 `session/not-found`

Scenario: auto-resume 将 writer-held 归类为 coded failure
  Test:
    Package: fr-session-auto-resume
    Filter: resume_refusal_classification_keeps_the_writer_held_code
  假设 agent#resume 失败文本嵌套携带 `session/writer-held: session "s1" is already owned by another writer`
  当 分类该恢复失败
  那么 得到 Coded code=`session/writer-held` 与剥离前缀后的 message

Scenario: auto-resume 对 not-found 与 uncoded 失败保持原分类
  Test:
    Package: fr-session-auto-resume
    Filter: resume_refusal_classification_preserves_not_found_and_uncoded
  假设 失败文本分别为 not found 与普通 "boom"
  当 分类该恢复失败
  那么 分别得到 NotFound 与 Uncoded（不附带 code）

Scenario: writer-held 恢复失败保留 marker 并落 coded 失败报告
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_forgets_missing_sessions_and_reports_coded_failures
  假设 四个标记会话分别以 not-found/agent-busy/uncoded/writer-held 失败
  当 启动恢复执行
  那么 writer-held 的 marker 保留，其他失败 marker 删除，writer-held 报告项带 errorCode=`session/writer-held`

Scenario: agent inbox-prepend 入队非唤醒 next-step 输入
  Test:
    Package: fr-agent-loop
    Filter: inbox_prepend_queues_a_non_waking_next_step_input
  假设 会话 s1 存在
  当 调用 agent#inbox-prepend
  那么 答复 `{queued:true}` 并入队一条 target=next-step 的 PrependInput 命令

Scenario: 畸形 inbox-prepend 载荷被拒绝且不产生命令
  Test:
    Package: fr-agent-loop
    Filter: inbox_prepend_rejects_a_malformed_payload
  假设 inbox-prepend 载荷不是 JSON
  当 分发该调用
  那么 返回含 `inbox-prepend` 的错误且 mailbox 无命令

Scenario: driver 应用 prepend 将消息置于队首且不唤醒 turn
  Test:
    Package: fr-agent-loop
    Filter: a_prepended_inbox_input_lands_at_the_head_without_waking
  假设 next-step 已有 m2，随后入队 PrependInput(m1)
  当 loop 线程应用命令
  那么 折叠 inbox 顺序为 [m1, m2] 且日志没有 turn/start

Scenario: stale 预约被拒后逆序 prepend 恢复其余 claimed 消息
  Test:
    Package: fr-goal-round-driver
    Filter: a_stale_reservation_rejects_and_restores_other_claimed_messages
  假设 claimed 批次含 goal 轮消息与 human-2、human-3，且预约已 stale
  当 pre-step 校验拒绝并由 worker 恢复
  那么 依次调用 prepend(human-3)、prepend(human-2)（队首恢复原顺序），goal 轮消息被丢弃

Scenario: 下游 reject 仍以 prompt-rejected 阻塞同修订 goal
  Test:
    Package: fr-goal-round-driver
    Filter: a_downstream_reject_blocks_the_armed_revision_with_prompt_rejected
  假设 有效预约延迟后下游链返回 reject
  当 on_next 结算
  那么 原样返回 reject 并由 worker 调用 goals.block code=prompt-rejected

Scenario: agent 本地方法表与 fr-wire 协议表逐项一致
  Test:
    Package: fr-agent-loop
    Filter: face_matches_the_shared_protocol_table
  假设 fr-agent-loop 本地 agent 方法选择子表已加入 METHOD_INBOX_PREPEND
  当 运行方法表钉测
  那么 每个本地选择子与 fr-wire 共享常量等值（含 28）

Scenario: realm child 会话方法路由表不得遗漏 inbox-prepend
  Test:
    Package: fr-agent-loop
    Filter: the_session_method_entry_table_covers_inbox_prepend
  假设 子 realm 激活收到 agent#inbox-prepend
  当 查询 session_method_entry 路由名
  那么 返回 "inbox-prepend"（缺失会误路由到 parent 并答 not registered）

Scenario: 关停 final_drain 也必须投递定向事件面
  Test:
    Package: fr
    Filter: final_drain_dispatches_the_last_records_to_completion
  假设 关停前 mirror lane 里还有 turn/end(max-tokens) 记录
  当 执行 final_drain
  那么 session/event、session/event-auto-resume 与 session/event-projection 都在关停返回前收到该记录且 projection 保留 reason

Scenario: inbox-prepend wakeup 扩展被解析并透传
  Test:
    Package: fr-agent-loop
    Filter: inbox_prepend_accepts_the_wakeup_extension
  假设 inbox-prepend 载荷带 `wakeup:true`
  当 分发调用
  那么 入队 PrependInput wakeup=true 的 next-step 命令

Scenario: wakeup 的 prepend 在空闲时启动 turn 处理恢复输入
  Test:
    Package: fr-agent-loop
    Filter: a_waking_prepend_starts_a_turn_for_the_restored_input
  假设 loop 空闲且 PrependInput(wakeup=true) 携带恢复上下文
  当 应用该命令
  那么 启动 turn 并写入 user/message 与 turn/end

Scenario: 重复 id 的 prepend 被跳过而不是报错
  Test:
    Package: fr-agent-loop
    Filter: a_prepended_duplicate_id_is_skipped
  假设同一 id 连续 prepend 两次，随后插入另一条 next-step 消息
  当 loop 应用命令
  那么 只产生两次 splice，折叠 inbox 为 [m1, m2]

Scenario: prepend 失败时保留剩余 claimed 消息供下次 drive 重试
  Test:
    Package: fr-goal-round-driver
    Filter: a_failed_prepend_retains_the_remaining_claimed_messages
  假设恢复批次逆序 prepend 的首个调用失败
  当 worker 处理拒绝批次
  那么 告警点名 message id 且保留该消息与更早消息；下一次 idle drive 逆序补发成功

Scenario: resume 打开错误分类覆盖全部 AlreadyOwned 文本
  Test:
    Package: fr-session-store
    Filter: resume_open_error_marks_every_already_owned_phrase
  假设 失败消息分别为 another writer、active write handle 与 lease inode 校验失败文本
  当 映射 resume 打开错误
  那么 三者都以 `session/writer-held: ` 开头，not found 文本原样
