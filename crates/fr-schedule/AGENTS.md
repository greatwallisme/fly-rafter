# fr-schedule（crates/fr-schedule/）

Host 级 schedule 服务（dsh 0.4 `@deepseek-ai/dsh-schedule`）：任务属于 Host、跨 Session 按 id 管理，目标可以是已有 Session、首次创建后复用的 `new_once` 或每次投递新建的 `new`。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`schedule`。
- inject：`storage-domain`, `agent`, `session-persistence`, `builtin-tools`（`builtin-tools` 仅作 D31 grant target，避免 headless/acp/sdk 因无 schedule 行启动 Pending）。
- listen：`agent/status`（idle 释放执行槽并触发 changed/drive）、`workspace/session-activity`/`workspace/session-stop`（schedule family archive admission：active 任务报告与按管理队列删除）。
- 配置：`delivery-history-days`（默认 30，1..3650）、`delivery-history-records`（默认 200，1..10000）、`new-session-interval-seconds`（默认 60，60..604800）；schema 行在 `fr-schema` 的 `fr-schedule`。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、两阶段 storage open（domain v3，compatibleVersions [1,2]）、`WireScheduleSeams`（storage/agent/session-persistence/workspace/agentPresets/agent-default-model/session-title 的 require）、9 个方法分派、`agent/status` 监听、teardown。
- `src/service.rs` — Host 管理 API（create/list/catalog/view/history/edit/deleteInactive/run/deliveryLimits）、target 校验、involved 记录、变更通知队列、执行槽与投递下限。
- `src/schedule_task.rs` — `ScheduleTask` 存储模型（v3 行形状，v1/v2 解码默认值：legacy `sessionId` 绑定、`inactive`→`ended`、缺失 history 暴露 legacy lastDelivery、默认 `new_once` 预留 `session-schedule-<sha256(id)>`）。
- `src/runtime.rs` — 到期 runtime 线程：同会话 recurring 合批、投递目标解析（`new` 先落 `pendingDelivery` 再建 Session、Workspace 归属/attach、命名）、floor、执行槽、`run_now`。
- `src/domain.rs` / `src/timing.rs` / `src/rrule.rs` / `src/rrule_eval.rs` — 记录词汇与校验、typed timing 创建/更新、RFC 5545 RRULE 解析与有界 occurrence 求值（dsh `util-time` 子集；含 `US/Eastern` 等 CLDR 别名表 `zone_aliases.rs`）。
- `src/occurrences.rs` / `src/record_decode.rs` / `src/delivery.rs` — daily/weekly/cron/every 解析、记录严格解码、投递回执/历史保留与分页、reminder framing。

## 数据流与状态机

- 激活：解析配置（越界拒绝激活）→ 打开 schedule 域（行解码失败或 key≠record.id → REFUSE）→ grant builtin-tools → spawn runtime 线程；teardown 停止信号、join、关闭域。
- 管理写面在同一 FIFO（`Schedules::chain`）内校验 target（session 存在、非 archived、非 subagent 子会话、workspace 存在、创建 provider 可用）→ 落行 → `schedule/changed` → requestDrive → 排入变更通知。
- 投递：`session`/`new_once`/`new` 目标解析 → `agent.followup` + `session-persistence` flush → 提交回执（`targetSessionId`）、历史与下一次 occurrence；到期 recurring 同一 Session 合并为 `[SCHEDULE REMINDER BATCH]`。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）；服务业务拒绝以 `{code,message}` 值返回（web 适配器映射 `schedule/input-invalid` 与 Remote 码）。
- target 校验 fail-closed：缺失 Session、archived、subagent 子会话、缺失 workspace、创建 provider 缺失均拒绝。
- 投递 floor：每任务最小 60 秒；`new` 目标按 `newSessionIntervalSeconds`（≥60）。
- 重启后 outstanding-delivery 恢复对齐 dsh `recoverOutstandingExecution`：激活目标 Session、在 inbox（next-turn/next-step）按 `messageId` 定位、持有同消息任务槽；目标 idle 时移除 inbox 项、以同一消息身份重新 followup 并 flush；失败释放槽并写诊断。
- `schedule_create` target 描述在激活授权后经 `builtin-tools#METHOD_SCHEDULE_LIMITS` 推送 `deliveryLimits().newSessionIntervalSeconds` 刷新。
- archive admission/stop 已挂接：`Schedules::archive_activity`/`stop_session_archive_tasks` 在同一管理队列内读取/删除 active 任务（`session` 与 `new_once`），失败也发 `schedule/changed` 并带 `schedule stop failed`；事件入口在 `src/plugin_shell/archive_events.rs`。`WireScheduleSeams::delete_tasks` 走 storage-domain `METHOD_DELETE_RECORDS`（12）单次批写并解析 `deleted` 计数（缺计数/畸形应答拒绝）。
- 已登记偏差（见 task_plan）：Source `submit` 无 fr 生产者未实现。

## 测试与合约

- `cargo test -p fr-schedule`（rrule 11 + domain/occurrences/service/runtime/壳）。
- 合约：REQ-FR-WEB-SCHEDULE（`specs/generated/task-req-fr-web-w4b-schedule.spec.md`，0.4 对齐后随切片更新）。
