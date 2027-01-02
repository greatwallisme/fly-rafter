spec: task
name: "Phase 10：goal-round-driver（armed goal 自动续轮）"
tags: [requirements, agent-loop, goal, headless, phase10]
satisfies: [REQ-FR-AGENT-LOOP, REQ-FR-HEADLESS]
---

## Intent

实现 dsh 0.4 `goal-round-driver` 的对齐切片：新增 `fr-goal-round-driver` 插件（五 shipped bundle 挂载 `goal-round-driver` 行），对 armed 且 active 的 goal 在 agent 空闲时自动入队 `<goal_round>` 续轮消息（`goal` source，携带 `{goalId, revision, round}`），在 pre-step waterfall 做预约校验与 `startsRequestSeries` 标记，处理竞争输入、host/model pause、用户取消、max-tokens/disposed 终止、round-limit/queue-failed/prompt-rejected 阻塞；`fr-tools-builtin` goal 服务发出 `goal/changed` 事件、提供 `disarm`/`block` wire 方法与 model/host 来源标记、并容忍无关事件交错；`fr-agent-loop` inbox 事件携带 `sessionId`/`target`；headless 收尾等待 armed goal 的自动续轮（goal-aware settle）。

## Decisions

- `fr-goal-round-driver` MUST：descriptor `provide: []`、inject `agent/goals/session-persistence/session-projections/subagents`、listen 九事件（status/error/session-disposed/inbox-inserted/claimed/discarded/goal-changed/session-event-projection，waterfall 另加 agent-pre-step；不监听 agent/created）；`setup` 挂载时 disarm 全部现存 live agent 并启动唯一 worker 线程；teardown 关闭准入、disarm、活跃 attempt 以 `{"kind":"parent"}` 取消并 join worker。
- 调度 MUST：worker 独占跨插件调用；就绪（cached status idle、无 competing、live）→ checkpoint flush（`goal/changed`/已接纳轮次置 needs_checkpoint）→ 已接纳 attempt 清空并进入下一轮 → `goals.get` 必须 active+armed → 等待子代理树（`subagents#wait-for-children` 非阻塞探针轮询）→ `roundsStarted >= maxGoalRounds` 时 `goals.block code=round-limit` 文案 `Goal reached its configured limit of {N} rounds.` → 否则生成 `{role:"user", id, content:[<goal_round>], source:{kind:"goal",goalId,revision,round}}` 并以 `agent#followup` 入队；入队失败时若同修订仍 armed 则 block `queue-failed`（文案 `Could not queue goal round {round}: {e}`）。
- 护栏 MUST：next-turn 新插入置 `competingQueued`（queued attempt 同时 stale），下次 idle 清除；`turn/end` max-tokens 或 aborted/disposed 触发 disarm；用户取消（claimed/admitted attempt 的 aborted）在下次 idle 结算 `goals.pause`；queued reservation 在 idle 时撤回 inbox 并 pause；host 发起 pause（`initiatedBy=="host"`）且 running 时 `agent.cancel {"kind":"user"} keepInbox:true`，model 发起 pause 不取消。
- pre-step 门 MUST：仅在本地状态与 goal 缓存上校验预约（`attempt.phase==claimed`、`!stale`、content/source 完全匹配、goal 缓存同 id/revision active+armed 且 `round == roundsStarted+1`；不得在 waterfall 监听器内做跨插件 require）；有效时延迟下游链并在 `on_next` 置 `startsRequestSeries:true`（identity 载荷或下游 enter 决策均保留其 messages）；stale/无效 reservation reject 并把其余 claimed 消息恢复（排除本轮 goal message 与 round-0 goal 消息；Phase 10.7 经 `agent#inbox-prepend` 逆序 prepend 到 next-step 队首保持原顺序）；下游 reject 时若缓存同修订仍 armed 则 block `prompt-rejected`（文案 `Goal round was rejected before entering its step.`，worker 异步执行）。
- 事件/缓存 MUST：`goal/changed` 负载 `{sessionId, change:{operation, ref, goal?}, initiatedBy:"host"|"model"}` 刷新缓存（clear 清空）；`user/message` 接纳本轮 message id 时 attempt 变 admitted 并推进缓存 `roundsStarted`；`session/disposed` 删除状态；不监听 `agent/created`（dougong serial 分发把上一监听者返回值作为下一载荷且非空 bail；保留 hooks SessionStart 桥载荷），会话状态惰性建立、status 未知时回退一次查询；inbox inserted/discarded 负载携带 `sessionId` 与 `target`，driver 只把 next-turn 新插入计为竞争。
- `fr-tools-builtin` goals MUST：`GoalSeams::emit_changed` 发 `goal/changed`；commit 的 activation pending-edge 交错时读回 `[offset, landed)`，仅有另一条 `goal/change`（或读失败）才 disarm，无关事件交错保留请求 activation；新增 `goals.disarm`（不落持久变更）与 wire `METHOD_DISARM=1608`/`METHOD_BLOCK=1609`；`update_goal` pause 走 `pause_from_model`（model 来源）。
- headless MUST：`fr-headless` 注入 `goals`；settle 探针全绿且 seq 未变后若 `goals.get` 报 active+armed goal，则按 `SETTLE_BACKOFF` 等待事件并重探（总预算 2s，防无 driver 组合挂死），不得在该 goal 尚未续轮或阻塞时提前结束运行。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`：无 `currentInitiator` → `goal/changed.initiatedBy`；无 `agent/disposed` → `session/disposed`；不监听 `agent/created`（serial 链 bail）；`waitForTreeWork` 用 100ms `signal.wait_timeout` + 状态事件唤醒后重探非阻塞探针近似；pre-step 后校验用本地缓存；初始 status 未知时回退一次查询；`prompt-rejected` block 由 worker 异步执行。`session/event-projection` 的 `turn/end` 自 Phase 10.7 起携带 `reason`（pump 修复）。

## Boundaries

### Allowed Changes
- crates/fr-goal-round-driver/**
- crates/fr-tools-builtin/src/goal_service.rs
- crates/fr-tools-builtin/src/goal_tools.rs
- crates/fr-tools-builtin/src/plugin_shell/goal_and_plan.rs
- crates/fr-tools-builtin/src/plugin_shell/activation.rs
- crates/fr-agent-loop/src/agent_events.rs
- crates/fr-agent-loop/src/loop_inbox.rs
- crates/fr-agent-loop/src/driver/turn_boundary.rs
- crates/fr-headless/src/**
- crates/fr-wire/src/services/**
- crates/fr-config/src/bundles/**
- crates/fr/tests/goal_round_e2e.rs
- Cargo.toml
- crates/*/AGENTS.md
- doc/catalog/config-catalog.md
- specs/generated/task-req-fr-phase10-goal-round-driver.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得在 waterfall 监听器中做跨插件 `require`
- 不得把 session-auto-resume 或其他 Phase 10/11/12 切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得改 `goal` 工具的既有 schema/文案或 `/goal` 命令协议

## Completion Criteria

Scenario: 渲染 goal_round 提示并引用目标
  Test:
    Package: fr-goal-round-driver
    Filter: prompt_quotes_objective_and_names_round_budget
  假设 goal objective 含换行与 `</goal_round>` 文本，轮次 3/9
  当 渲染 `<goal_round>` 提示
  那么 Objective 为 JSON 引用值、Round 为 3/9、含工作区/验证/完成协议文本且仅一个结尾标签

Scenario: armed active goal 在空闲时为下一轮入队 goal source 消息
  Test:
    Package: fr-goal-round-driver
    Filter: an_armed_idle_goal_queues_one_round_with_a_goal_source
  假设 agent 状态 idle 且 goal active+armed（roundsStarted=0，cap=3）
  当 驱动收到 idle 并执行一轮
  那么 产生一次 followup：消息 role=user、source.kind=goal、goalId/revision/round(1) 正确且内容含 Round: 1/3

Scenario: 已接纳轮次先 checkpoint 再安排下一轮
  Test:
    Package: fr-goal-round-driver
    Filter: an_admitted_round_checkpoints_and_schedules_the_next_round
  假设 第 1 轮消息已 claimed 且以 user/message 接纳，goal roundsStarted 推进为 1
  当 agent 再次 idle 并驱动
  那么 调用一次 session flush 并发起第 2 轮 followup（Round: 2/3）

Scenario: 达到轮数上限时记录 round-limit block
  Test:
    Package: fr-goal-round-driver
    Filter: round_limit_records_the_round_limit_blocker
  假设 goal roundsStarted=3 且 maxGoalRounds=3
  当 idle 驱动
  那么 不入队新轮次，调用 goals.block code=round-limit 且文案为 `Goal reached its configured limit of 3 rounds.`

Scenario: host pause 取消运行中回合而 model pause 不取消
  Test:
    Package: fr-goal-round-driver
    Filter: a_host_pause_cancels_the_running_turn_while_a_model_pause_does_not
  假设 agent 状态 running 且 goal active+armed
  当 依次收到 model 发起 pause 与 host 发起 pause
  那么 model pause 不产生 cancel；host pause 产生一次 `{"kind":"user"}` keepInbox=true 的 cancel

Scenario: 用户取消的轮次在下次 idle 结算 pause
  Test:
    Package: fr-goal-round-driver
    Filter: a_user_cancelled_round_pauses_the_goal_at_the_next_idle_point
  假设 第 1 轮已 claimed 且 turn/end 为 aborted/user
  当 agent idle 并结算
  那么 调用 goals.pause 且不再入队新轮次

Scenario: max-tokens 与 disposed 中止触发 disarm
  Test:
    Package: fr-goal-round-driver
    Filter: max_tokens_and_disposal_aborts_disarm_continuation
  假设 goal armed active
  当 turn/end reason 为 max-tokens 或 aborted/disposed
  那么 调用 goals.disarm

Scenario: next-turn 竞争输入使自动续轮让位而 next-step 插入不影响
  Test:
    Package: fr-goal-round-driver
    Filter: competing_next_turn_input_yields_until_the_next_idle_edge
  假设 插入 next-turn 用户消息与 next-step 上下文消息
  当 idle 驱动
  那么 条目按 idle 边清空竞争标记继续，next-step 插入不起竞争作用

Scenario: followup 失败以 queue-failed block 收口
  Test:
    Package: fr-goal-round-driver
    Filter: a_followup_failure_blocks_the_goal_with_queue_failed
  假设 followup seam 返回错误 "boom"
  当 idle 驱动
  那么 调用 goals.block code=queue-failed 文案 `Could not queue goal round 1: boom`

Scenario: pre-step 校验有效预约并标记 startsRequestSeries
  Test:
    Package: fr-goal-round-driver
    Filter: pre_step_validates_and_marks_the_round_as_a_new_request_series
  假设 第 1 轮消息已 claimed 且 goal 缓存为同修订 armed、roundsStarted=0
  当 pre-step 收到该批次并延迟，随后收到 identity 链值
  那么 返回 enter 决策保留 messages 并带 startsRequestSeries=true

Scenario: stale 预约被 pre-step 拒绝并恢复其余 claimed 消息
  Test:
    Package: fr-goal-round-driver
    Filter: a_stale_reservation_rejects_and_restores_other_claimed_messages
  假设 reservation 排队期间插入 next-turn 用户消息（置 stale），claimed 批次含 goal 轮与用户消息
  当 pre-step 校验
  那么 立即 reject；worker 经 `agent#inbox-prepend` 逆序 prepend 恢复用户消息到 next-step 队首且丢弃本轮 goal 消息

Scenario: 下游 reject 以 prompt-rejected 阻塞同修订 goal
  Test:
    Package: fr-goal-round-driver
    Filter: a_downstream_reject_blocks_the_armed_revision_with_prompt_rejected
  假设 有效预约延迟后下游链返回 `{"kind":"reject"}`
  当 on_next 结算
  那么 原样返回 reject，worker 调用 goals.block code=prompt-rejected 文案 `Goal round was rejected before entering its step.`

Scenario: teardown 取消活跃轮次并 disarm
  Test:
    Package: fr-goal-round-driver
    Filter: shutdown_disarms_and_cancels_active_rounds_with_the_parent_cause
  假设 存在活跃 attempt 且 agent running
  当 begin_shutdown
  那么 stopping=true、disarm 调用一次、cancel 原因为 `{"kind":"parent"}` 且 keepInbox=false

Scenario: session disposed 删除驱动状态
  Test:
    Package: fr-goal-round-driver
    Filter: a_disposed_session_drops_its_driver_state
  假设 agent 状态已建立
  当 收到 session/disposed
  那么 该会话不再调度新轮次

Scenario: goal 变更发出带来源的 goal/changed 通知
  Test:
    Package: fr-tools-builtin
    Filter: mutations_emit_the_goal_changed_notification_with_origin
  假设 goal 服务先 create 再 pause_from_model
  当 两次持久提交完成
  那么 goal/changed 负载分别携带 operation/ref/goal 视图与 initiatedBy=host/model

Scenario: disarm 清除 activation 而不写持久变更
  Test:
    Package: fr-tools-builtin
    Filter: disarm_clears_the_activation_without_a_durable_change
  假设 armed goal 已创建
  当 调用 goals.disarm
  那么 返回 disarmed 视图且日志长度不变，并发布 goal/activation-changed disarmed 边

Scenario: block 通知携带 blocked 视图
  Test:
    Package: fr-tools-builtin
    Filter: a_block_notification_carries_the_blocked_view
  假设 active goal 已创建
  当 以 round-limit 调用 goals.block
  那么 返回 blocked/disarmed 视图且 goal/changed 带 operation=block 与 blockedReason

Scenario: 无关事件交错仍保留 activation，竞争 goal/change 交错 fail-closed disarm
  Test:
    Package: fr-tools-builtin
    Filter: an_unrelated_interleaved_append_keeps_the_requested_activation
  假设 goal append 窗口内先落入一个 user/message 事件
  当 goal create 提交
  那么 返回视图 activation 为 armed

Scenario: 交错的 goal/change 使 activation 失效
  Test:
    Package: fr-tools-builtin
    Filter: a_competing_interleaved_goal_change_disarms_the_activation
  假设 goal append 窗口内先落入另一条 goal/change 事件
  当 goal create 提交
  那么 返回视图 activation 为 disarmed

Scenario: 真实 headless 运行自动续轮至轮上限阻塞
  Test:
    Package: fr
    Filter: an_armed_goal_continues_rounds_until_the_cap_blocks_it
  假设 真实 `fr headless` 子进程与脚本化 Messages SSE：首轮以 create_goal(max_goal_rounds=2) 工具调用创建 armed goal
  当 种子回合结束且 agent 空闲
  那么 依次经 `<goal_round>` 提示运行 Round 1/2 与 2/2 两轮（模型请求总数为种子 2 + 轮次 2），随后 round-limit 阻塞且不再发起第三轮
