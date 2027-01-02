# fr-goal-round-driver（crates/fr-goal-round-driver/）

goal 自动续轮驱动插件（dsh `@deepseek-ai/dsh-goal-round-driver` 1:1）：armed 且 active 的 goal 在 agent 空闲时自动入队 `<goal_round>` 续轮，直到完成、阻塞、取消或达到轮数上限。

## 形态与契约

- 形态：cdylib 插件（ABI v11）；不 provide 服务（与 dsh 包一致的纯驱动插件）。
- inject（静态边）：`agent`, `goals`, `session-persistence`, `session-projections`, `subagents`。
- listen：`agent/status`, `agent/error`, `session/disposed`, `agent/inbox/inserted`, `agent/inbox/claimed`, `agent/inbox/discarded`, `goal/changed`, `session/event-projection`（waterfall 另加 `agent/pre-step`）。`session/event-projection` 的 `turn/end` 行携带 `reason`（Phase 10.7 pump 修复；此前仅 `turn`，真实路径漏判 max-tokens/aborted/disposed）。**不监听 `agent/created`**：dougong 0.12.1 serial 分发把上一监听者返回值作为下一监听者载荷且非空即 bail；本插件若先于 hooks SessionStart 桥注册会吞掉其载荷或提前 bail（与 fr-tools-builtin 移除该监听的先例一致）。会话状态按需惰性建立，`status` 未知时回退一次 `agent#status` 查询，`session/disposed` 删除状态。`agent/inbox/inserted`/`discarded` 负载携带 `sessionId` 与 `target`（fr 扩展，dsh 经 agent subject 读取）。

## 关键文件

- `src/prompt.rs` — `<goal_round>` 指令文本（dsh `prompt.ts` 1:1，objective JSON 引用）。
- `src/driver.rs` — 调度状态机与 seam trait：每会话 `attempt`（queued/claimed/admitted、cancelled/stale）、`competingQueued`、`needsCheckpoint`、deferred flags、本地 goal 缓存（`goal/changed` + 每次 worker `goals.get` + 轮次接纳推进 `roundsStarted`）；`drive` 单趟逻辑（就绪→checkpoint flush→已接纳 attempt 推进→drivable 读取→子代理树等待→round-limit block→followup）；`pre_step`/`pre_step_next` 门（前校验有效 → 延迟到下游链 → 后校验并置 `startsRequestSeries`；非法/下游 reject 走 reject + 恢复其余 claimed 消息 + 请求驱动）；`begin_shutdown`。
- `src/outbound.rs` — `DriverSeams` 的 wire 实现（agent/goals/session-persistence/session-projections/subagents 调用与错误解包）。
- `src/plugin_shell.rs` — C-ABI 壳：descriptor、`setup`（挂载时 disarm 全部现存 live agent，启动唯一 worker 线程）、序列事件监听快路径（只改内存状态 + 唤醒 worker）、`agent/pre-step` waterfall（`on_event`/`on_next`）、`teardown`（停准入、disarm 全部 live agent、活跃 attempt 以 `parent` cause 取消、join worker）。
- `src/lib.rs` / `src/export.rs` — 模块装配与 DSO 导出表。

## 数据流与状态机

- worker 线程独占跨插件调用：事件监听器只更新内存状态并唤醒 worker（`requested` 攒批，`drive_session` 循环到无请求）；`setup`/`teardown` 外的 `require` 均发生在 worker 线程，不持实例锁跨 require。
- **pre-step 门不得做跨插件调用**：waterfall 延迟续链期间宿主持有本插件实例锁，且外层其它 deferred 监听器锁也在 held 链中；`valid_reservation` 只读本地 goal 缓存 + attempt 状态。被拒绝批次的其余消息与 `prompt-rejected` block 推入 deferred 队列，由 worker 调 `agent#inbox-prepend`（逆序逐个 prepend，保持原批次顺序置前）/ `goals#block`。
- 轮次身份：`{goalId, revision, round}` + 生成 message id + content；pre-step 放行即把 attempt 置 admitted（fr 的 durable `user/message` 经 pump 滞后于 turn，idle 结算若见 still-claimed 会误 pause），`user/message` 接纳（id 匹配）幂等置 admitted 并同步缓存 `roundsStarted`；idle 结算（`settle_idle`）对 queued 撤回 inbox、对 queued/claimed/cancelled 同修订 armed goal 调 `goals.pause`。
- 竞争/取消护栏：next-turn 新插入置 `competingQueued`（queued attempt 同时 stale），下次 idle 清空；`turn/end` max-tokens 或 aborted/disposed 触发 disarm；用户取消仅标记 attempt cancelled 并在 idle 结算 pause；host 发起 pause（`initiatedBy == "host"`）在 running 时 `agent.cancel {kind:'user'}, keepInbox:true`，model 发起 pause 不取消。
- `begin_shutdown`：停止标志 → disarm|取消 → `signal.notify_all` 唤醒 worker 退出。

## 失败路径与不变量

- 不可在 listener 里 `require`（pre-step 除外且只读内存缓存）；worker 里每个 seam 失败按 dsh 语义 warn + disarm 或 block queue-failed。
- 序列事件负载缺 `sessionId`（上游监听者可能把载荷替换为 `null`）时按 no-op 回显，不能返回 listener 失败中止 dispatch。
- `goal/changed` 事件刷新缓存：`clear` 清空、其它带 `change.goal` 视图；`session/disposed` 删除会话状态；不监听 `agent/created`（serial 链语义见上），状态惰性建立。
- 轮数上限：`roundsStarted >= maxGoalRounds` 时 `goals.block` code `round-limit`（文案 `Goal reached its configured limit of {N} rounds.`）；followup 入队失败时在同修订仍 armed 时 block `queue-failed`。
- `agent/pre-step` 下游 reject：同修订仍 armed 时由 worker block `prompt-rejected`（文案 `Goal round was rejected before entering its step.`）。
- Phase 10.7 起恢复走 `agent#inbox-prepend`（方法 28，带 `wakeup:true`）逆序 prepend 到 next-step 队首；首个 prepend 失败时保留该条与更早未发消息在 deferred 队列供下次 drive 重试并告警（含 message id），不静默丢弃已 claimed 输入；`prompt-rejected` block 仍由 worker 异步执行（记录为偏差）。

## 测试与合约

- `cargo test -p fr-goal-round-driver`（17 项：prompt、调度、轮上限、host/model pause、取消结算、max-tokens/dispose、竞争输入、followup 失败、pre-step 有效/stale/下游 reject/恢复失败保留、shutdown、dispose）。
- e2e：`cargo test -p fr --test goal_round_e2e`（真实 headless boot：create_goal → `<goal_round>` 1/2、2/2 → round-limit 阻塞，不再发第三轮请求）。
- 合约：`task-req-fr-phase10-goal-round-driver.spec.md`。

## 0.4 对齐（Phase 10）
- 挂载于五个 shipped bundle（dsh base `goal-round-driver` 行 1:1），无配置行。
- 不监听 `agent/created`（fr-tools-builtin 同类先例：dougong serial 链非空 bail，会破坏 hooks SessionStart 桥载荷）；会话事件使用定向 `session/event-projection` 面而非全量 `session/event`（与 fr pump 定向路由一致，避免投影时序扰动）。
- fr 适配偏差：无 `agents.currentInitiator()` → `goal/changed` 负载携带 `initiatedBy: "host"|"model"`；无 `agent/disposed` → 使用 `session/disposed`；host pause 的取消在 worker 处理时检查当前状态；`subagents.waitForTreeWork` 以 100ms `signal.wait_timeout` + 状态事件唤醒后重探 `subagents#wait-for-children` 非阻塞探针近似（事件驱动唤醒 + 条件重探，非 dsh 可阻塞 wait）；pre-step 后校验用本地 goal 缓存（无法在 waterfall 中做跨插件读取）；`prompt-rejected` block 由 worker 异步执行；不监听 `agent/created`。
