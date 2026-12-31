spec: task
name: "Phase 10：archive admission provider（turn/job/subagent/schedule）与 schedule 归档停止"
tags: [requirements, web, workspace, archive, schedule, subagent, jobs, phase10]
satisfies: [REQ-FR-WEB-WORKSPACE, REQ-FR-WEB]
---

## Intent

补齐 dsh 0.4 的 `workspace/session-activity`（waterfall）与 `workspace/session-stop`（parallel）提供方：Agent 主循环报告运行中的 turn 并以 user cause 取消；fr-shell 作业注册表报告当前会话 owned 的 running/stopping 作业并按名停止；fr-subagent 报告运行中的子代理后代、停止时取消非托管后代并处置托管 activation、在 `agent/pre-step` 拒绝位于已归档祖先之下的步骤；fr-schedule 报告已绑定到会话的 active 任务并在停止时删除这些任务。四个插件的 descriptor listen 表必须声明相应事件，归档/停止失败沿 parallel 派发传播。

## Decisions

- 所有 provider MUST 实现 dsh 0.4 语义：activity 仅报告自身仍活跃的工作（`turn`/`job`/`subagent`/`schedule`），并把自身条目放在 `next()` 返回条目前面（`[own, ...rest]`）；当自身无活动时原样返回 `next()` 结果；没有后续 listener 且自身无活动时保持原始 payload（identity continuation）。
- Agent turn provider MUST 仅在会话的 Agent 状态为 running 时报告 `{kind:'turn'}`（与 `agent#status` 的 running 判定一致，包含未消费入站命令）；`workspace/session-stop` 只对 running 会话排入 `Cancel { cause: user, keep_inbox: false }` 并置 cancel-pending，idle/未知会话不取消。
- Job provider MUST 从本地作业注册表按精确 owner 过滤，只报告 `owner == sessionId` 且状态为 `running` 或 `stopping` 的作业（`{kind:'job', items:[{id,label}]}`）；unowned、foreign、completed/killed/failed 作业不得出现。停止时对每个被停止会话的每个 live owned 作业以 `kill(job.id, Some(sessionId), Some("session stopped"))` 请求取消；单个 producer 取消失败只记录警告并继续处理其余作业；unowned/foreign 作业不得被杀死。
- Subagent provider MUST 以 resident activation 的 ancestry，或（非托管 Agent）从会话 header 沿 `origin == "subagent"` 的 `parentSession` 链（带 visited 环路保护，父会话不 live 时停在已加入的父 id）计算祖先；`workspace/session-activity` 只报告状态 running 且 ancestry 包含目标会话的 live Agent（`{kind:'subagent', items:[{id, label?}]}`），fork（无 `origin=subagent`）不得计入；label 仅在 `subagent` projection 的 latest identity 带字符串 label 且其 `seq >=` 该会话的 `inheritedEventCount`（属于自身日志）时附带，损坏/未知版本/继承的 descriptor 只报 id。
- Subagent stop MUST 先对非 resident 的 running 后代以 `{kind:'parent'}` 取消（keepInbox=false；单个取消失败记录警告并继续），再处置被停止会话自身及其祖先被停止集合覆盖的 resident 托管 activation（按 ancestry 深度 child-first，调用既有 dispose 流程；任一处置失败聚合为 `DRAIN_FAILED` 并拒绝 stop）。
- Subagent pre-step MUST 在 `agent/pre-step` 对正在进入步骤的会话计算祖先，若任一祖先在 workspace 归档集合中则短路返回 `{kind:'reject'}`；否则继续 waterfall（有 continuation 时 defer，无 continuation 时保持原始 payload identity）；workspace 服务缺席（未声明/未激活）视为归档集合为空，不影响步骤进入。
- Schedule provider MUST 只报告 `status == "active"` 且 target 带 `sessionId == 目标` 的存储任务（`session` 与 `new_once` 目标；`new` 目标无 sessionId 不计入），`items` 为 `{id: record.id, label: record.title}`；`workspace/session-stop` MUST 在同一管理队列锁内枚举并删除所有被停止会话的 active 任务，删除成功后发 `schedule/changed` 并请求 runtime 重新计算，删除失败时仍发 `schedule/changed` 并把带 `schedule stop failed` 的错误传播为 listener 失败；空任务集是 no-op。
- 四个插件的 descriptor MUST 声明监听：`fr-agent-loop` 增加 `workspace/session-activity` 与 `workspace/session-stop`；`fr-shell` 增加同名两项（保留 `session/disposed`）；`fr-subagent` 增加 `agent/pre-step` 与两项 archive 事件（保留既有四项）；`fr-schedule` 增加两项 archive 事件（保留 `agent/status`）。listen id 互不冲突。
- Subagent 读取归档集合经 `workspace#baseline` 的 lazy require：`fr-subagent` 在 headless/sdk/acp 无 workspace 行的组合中保持静态 inject 不变，`fr-workspace` 激活时（目标未提交时延后到首个 `session/created` 事件）以 `grant("subagents", "workspace")` 授予该能力；`undeclared_dependency`/`inactive_dependency` 或缺失组合视为归档集合为空。
- 不引入新服务、新 crate 或跨 crate 直接依赖；archive 逻辑放入各 crate 新模块，既有超过大小基线的文件不得增长（`fr-subagent/src/plugin_shell.rs` 以移出内联测试模块的方式缩小并同步降低基线）。

## Boundaries

### Allowed Changes
- crates/fr-agent-loop/src/plugin_shell.rs
- crates/fr-agent-loop/src/plugin_shell/activation.rs
- crates/fr-agent-loop/src/plugin_shell/archive_admission.rs
- crates/fr-agent-loop/src/plugin_shell/archive_tests.rs
- crates/fr-agent-loop/src/plugin_shell/state.rs
- crates/fr-agent-loop/src/plugin_shell/tests.rs
- crates/fr-shell/src/plugin_shell.rs
- crates/fr-shell/src/service.rs
- crates/fr-shell/src/service/service_jobs.rs
- crates/fr-shell/src/jobs_archive.rs
- crates/fr-shell/src/jobs_archive_tests.rs
- crates/fr-shell/src/lib.rs
- crates/fr-subagent/src/plugin_shell.rs
- crates/fr-subagent/src/plugin_shell/archive_events.rs
- crates/fr-subagent/src/plugin_shell/events.rs
- crates/fr-subagent/src/plugin_shell/tests.rs
- crates/fr-subagent/src/plugin_shell/tools_face.rs
- crates/fr-subagent/src/plugin_shell/view_tests.rs
- crates/fr-subagent/src/manager.rs
- crates/fr-subagent/src/manager/archive.rs
- crates/fr-subagent/src/manager/types.rs
- crates/fr-subagent/src/outbound.rs
- crates/fr-subagent/src/manager_tests.rs
- crates/fr-subagent/src/archive_tests.rs
- crates/fr-subagent/src/lib.rs
- crates/fr-schedule/src/plugin_shell.rs
- crates/fr-schedule/src/plugin_shell/archive_events.rs
- crates/fr-schedule/src/service.rs
- crates/fr-schedule/src/tests.rs
- crates/fr-agent-loop/AGENTS.md
- crates/fr-shell/AGENTS.md
- crates/fr-subagent/AGENTS.md
- crates/fr-schedule/AGENTS.md
- crates/fr-workspace/AGENTS.md
- crates/fr-workspace/src/plugin_shell.rs
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-archive-providers.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得实现 archive-worktrees/write 清理、goal-round-driver、session-auto-resume 或旧 web 客户端兼容垫片删除
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得改变 workspace registry、job registry、subagent manager、schedule service 的既有公开行为

## Completion Criteria

Scenario: Agent turn 活动只报告运行中的会话并委托后续 provider
  Test:
    Package: fr-agent-loop
    Filter: archive_activity_reports_turn_only_while_running_and_delegates
  假设 一个 running 会话、一个 idle 会话和一个未知会话
  当 分别构造 activity 结果并前置到链上已有活动之前
  那么 只有 running 会话产生 `{kind:'turn'}` 且排在链结果之前，idle/未知会话返回链结果

Scenario: Agent stop 以 user cause 取消运行会话且丢弃排队输入
  Test:
    Package: fr-agent-loop
    Filter: archive_stop_cancels_running_turns_with_user_cause_and_discards_inbox
  假设 两个 running 会话与一个 idle 会话
  当 对它们执行 stop 列表
  那么 每个 running 会话各排入一个 `Cancel { cause: User, keep_inbox: false }` 并置 cancel-pending，idle 会话不排入命令

Scenario: Job 活动只列出 owned 的 live 作业
  Test:
    Package: fr-shell
    Filter: jobs_archive_activity_lists_only_owned_live_jobs
  假设 同一会话拥有 running 与 stopping 作业，另有 completed 作业、其他会话 owned 作业与 unowned 作业
  当 计算该会话的 activity
  那么 返回 `{kind:'job'}` 且只含 owned running/stopping 作业的 id/label，其他作业与未知会话都不出现

Scenario: Job stop 杀死每个 owned live 作业并跨过 producer 拒绝继续
  Test:
    Package: fr-shell
    Filter: jobs_archive_stop_kills_owned_live_jobs_and_continues_past_refusal
  假设 会话拥有两个 live 作业，其中一个 cancel 回调返回错误，另有其他会话 owned 作业
  当 执行 stop
  那么 成功的作业以 `session stopped` 原因被杀、拒绝的作业产生警告、其他作业继续被杀，foreign 作业不受影响

Scenario: Subagent 活动按后代谱系报告 running 后代与自身标签
  Test:
    Package: fr-subagent
    Filter: archive_activity_reports_running_descendants_with_own_labels
  假设 托管子代理与 header 谱系子代理处于 running、一个 fork 处于 running、一个损坏/继承 descriptor 的子代理
  当 计算父会话 activity
  那么 只列出谱系命中且 running 的后代，自身 descriptor 标签出现，继承或损坏 descriptor 仅报 id，fork 不计入

Scenario: Subagent stop 取消非托管后代并处置托管子代理
  Test:
    Package: fr-subagent
    Filter: archive_stop_cancels_unmanaged_descendants_and_disposes_resident_children
  假设 一个已停止父会话下有非托管 running 后代与 resident 托管子代理
  当 执行 stop
  那么 非托管后代收到 `{kind:'parent'}` 取消且 keepInbox=false，resident 托管子代理被取消并 dispose，idle 子代理不受影响

Scenario: Subagent pre-step 在已归档祖先下拒绝步骤
  Test:
    Package: fr-subagent
    Filter: archive_pre_step_rejects_steps_beneath_archived_ancestors
  假设 workspace 归档集合包含父会话 id，子代理为 subagent 谱系，fork 为独立会话，另有环路 header
  当 分别计算 pre-step 是否拒绝
  那么 归档父之下的子代理被拒绝，fork 与无归档祖先的会话不被拒绝，环路谱系终止；归档集合清空后不再拒绝

Scenario: Subagent shell 入口按 waterfall 与 parallel 语义分派 archive 事件
  Test:
    Package: fr-subagent
    Filter: archive_listeners_dispatch_through_the_shell_entry
  假设 一个具有 running 后代与已归档祖先的会话
  当 用真实 `on_event`/`on_next` 入口传入 `workspace/session-activity` 与 `workspace/session-stop` payload
  那么 waterfall 入口先返回 deferred 并在 continuation 返回 `[own, ...rest]`，stop 入口调用 provider 后返回成功，失败时返回 STATUS_FAILED

Scenario: Schedule 活动报告目标会话的 active 任务且 stop 删除它们
  Test:
    Package: fr-schedule
    Filter: archive_activity_lists_active_session_tasks_and_stop_deletes_them
  假设 存储中存在目标为 session 与 new_once 的 active 任务、paused/ended 任务与 new 目标任务
  当 分别计算 activity 与执行 stop
  那么 activity 只列出带 sessionId 的 active 任务 id/label，stop 删除这些任务、保留其他任务并发出一次 schedule/changed

Scenario: Schedule stop 失败时发出变更通知并传播错误
  Test:
    Package: fr-schedule
    Filter: archive_stop_failure_announces_change_and_reports_error
  假设 存储删除返回注入错误
  当 执行 stop
  那么 返回包含 `schedule stop failed` 的错误且已发出一次 schedule/changed，任务仍保留
