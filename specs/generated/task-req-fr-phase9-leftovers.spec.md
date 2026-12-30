spec: task
name: "Phase 9 起步：Phase 8 遗留收尾（step 释放 / schema 清理 / 搜索 warmup / MCP 超时与关闭结果 / schedule 恢复与描述）"
tags: [requirements, tools, schema, session-search, mcp, schedule, phase9]
satisfies: [REQ-FR-TOOLS, REQ-FR-CONFIG, REQ-FR-MCP, REQ-FR-WEB]
---

## Intent

完成 Phase 8 核对后归为「现在做」的 7 项遗留：agent-loop pre-step 捕获释放、`fr-tools-builtin` schema 行旧 session-query 配置键清理、session-search 后台 warmup 线程、MCP `close-timeout-ms`/`startup-timeout-ms` 下传与 `closed.result`、schedule 重启后 outstanding-delivery 恢复、`schedule_create` target 描述按 Host 配置间隔生成。全部行为对齐 dsh 0.4.0-rc.1。

## Decisions

- step 释放 MUST：`pre_step` 在 `capture_step` 之后的每条错误路径（`poll()`、payload 编码、dispatch、decode、skills、instructions fold）都释放 `tool_step`；`Enter` 保留捕获，`Reject` 与错误统一释放。
- schema 清理 MUST：`fr-tools-builtin` 行只保留 `max-search-results`/`search-timeout-ms` 两个 tool-session-query 键；`journal-mode`/`default-limit`/`max-limit`/`snippet-chars`/`persisted-read-concurrency`/`prepared-session-cache-size` 不再出现在该行（搜索 provider 行自有其键，session-query 引擎用烘焙默认值）。
- warmup MUST：`fr-session-search-sqlite` 在 `warmup: true` 时于 `warmup-delay-ms` 后启动插件自有线程，每次 slice 调 `background_slice`（`update(false)`），按 `min(max-warmup-pause-ms, max(background-pause-ms, ceil(elapsed * warmup-cooldown-multiplier)))` 休眠；`idle` 或关闭即停；错误写 stderr 诊断；teardown 先停止并 join 再关闭 provider。
- MCP 超时 MUST：`ServerConfig` 接受 `startup-timeout-ms`/`close-timeout-ms`；`startup-timeout-ms` 约束一次 attempt 的 handshake 与 tools sync 剩余预算（超时文案 `mcp-client(<name>): startup timed out`）；`close-timeout-ms` 约束 dispose 的关闭屏障；manager 把默认/显式 startup 预算与显式 close 预算下传 client 配置。
- MCP 关闭结果 MUST：`dispose` 返回 `CloseResult { closeConfirmed, cleanupError? }` 并发布 `{state:"closed", result}`；屏障超时记 `closeConfirmed: false` 与 `MCP cleanup did not settle`；工具注销失败记 `cleanupError`；`probe` 返回真实关闭结果。
- schedule 恢复 MUST：`recover_outstanding_execution` 对齐 dsh——归档目标不恢复；激活目标 Session；在 inbox（next-turn 后 next-step）按 `messageId` 找到待处理消息；收集同 message/target 的非 `new` 任务持有执行槽；目标 idle 时移除该 inbox 项、以同一消息身份重新 followup 并 flush；失败释放槽并写诊断；消息不再 pending 时返回 false 且不重复投递。
- schedule 描述 MUST：`schedule_create` 的 `target` 描述按 `deliveryLimits().newSessionIntervalSeconds` 生成；schedule 激活授权后经 `builtin-tools#METHOD_SCHEDULE_LIMITS` 推送限额，tools-builtin 注销并按新间隔重新注册 `schedule_create`；默认 60 秒不含间隔附加文案。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`。

## Boundaries

### Allowed Changes
- crates/fr-agent-loop/**
- crates/fr-schema/**
- crates/fr-session-search-sqlite/**
- crates/fr-mcp-core/**
- crates/fr-mcp-manager/**
- crates/fr-tools-builtin/**
- crates/fr-schedule/**
- crates/fr-wire/**
- crates/fr-config/**
- doc/catalog/**
- doc/size-baseline.json
- doc/unwrap-baseline.json
- doc/dependency-baseline.json
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase9-leftovers.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目（agent-team/im/ralph/cua/telemetry/account/shared-texture/device-hub/remote-config/host-auth/plugin-market）
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得把 Phase 10 项（goal-round-driver/session-auto-resume/mcpManager.watch/侧栏 Agent 终端/schedule archive/旧 web 垫片）提前混入本切片

## Completion Criteria

Scenario: pre-step 错误路径释放 step 捕获
  Test:
    Package: fr-agent-loop
    Filter: skills_transform_failure_fails_the_step_boundary
  假设 模型步骤已捕获 tool_step 后 skills 变换失败
  当 pre-step 以错误结束
  那么 捕获的 step 被释放一次且 turn 以错误原因结束

Scenario: 正常步骤捕获与释放保持
  Test:
    Package: fr-agent-loop
    Filter: the_model_step_captures_and_releases_its_tool_declarations
  假设 一轮含两次模型步骤
  当 步骤正常完成
  那么 每步捕获一次并各释放一次

Scenario: schema 行移除旧 session-query 键
  Test:
    Package: fr-schema
    Filter: builtin_config_pins_session_query_defaults
  假设 查询 fr-tools-builtin 的 JSON Schema 投影
  当 检查旧 session-query 键
  那么 只保留 max-search-results/search-timeout-ms，旧 6 键不存在

Scenario: schema 拒绝旧 session-query 键
  Test:
    Package: fr-schema
    Filter: builtin_config_pins_session_query_boundaries
  假设 行配置携带 journal-mode/default-limit 等旧键
  当 校验该配置
  那么 以 unknown key 拒绝

Scenario: warmup 间隔按 slice 时长缩放并有上下界
  Test:
    Package: fr-session-search-sqlite
    Filter: warmup_pause_scales_with_the_slice_and_respects_the_bounds
  假设 slice 耗时与 cooldown 倍率不同
  当 计算 warmup 间隔
  那么 结果落在 background 下限与 max-warmup-pause-ms 上限之间

Scenario: warmup 在无查询时后台建索引
  Test:
    Package: fr-session-search-sqlite
    Filter: warmup_indexes_in_the_background_after_its_delay
  假设 warmup 启用且存在一个已存储会话
  当 延迟到期后运行 warmup worker
  那么 不发起任何查询也会写入索引并列出 store

Scenario: warmup 禁用与关闭立即中断
  Test:
    Package: fr-session-search-sqlite
    Filter: warmup_disabled_spawns_no_worker_and_shutdown_interrupts_the_delay
  假设 warmup 关闭或延迟很长
  当 调用 spawn 与 shutdown
  那么 关闭时不 spawn，启用时 shutdown 立即中断延迟且不执行 slice

Scenario: dispose 按配置的关闭预算记录未确认结果
  Test:
    Package: fr-mcp-core
    Filter: dispose_reports_the_configured_close_budget_result
  假设 close-timeout-ms 为 50ms 且监督线程停在慢请求中
  当 dispose 超时
  那么 返回 closeConfirmed=false 与 cleanupError，closed 状态携带该结果

Scenario: 默认关闭屏障内 dispose 确认关闭
  Test:
    Package: fr-mcp-core
    Filter: dispose_quiesces_and_unregisters
  假设 连接正常启动
  当 dispose 在默认屏障内完成
  那么 返回 closeConfirmed=true 且无 cleanupError，工具被注销

Scenario: 配置的启动预算使 attempt 超时
  Test:
    Package: fr-mcp-core
    Filter: a_configured_startup_budget_times_out_the_attempt
  假设 startup-timeout-ms 为 50ms 且握手请求不返回
  当 首次 attempt 运行
  那么 在预算内失败并报告 startup timed out

Scenario: manager 把超时配置下传 client
  Test:
    Package: fr-mcp-manager
    Filter: parses_stdio_and_http_entries_with_the_dsh_defaults
  假设 entry 省略或显式给出 startup/close 超时
  当 解析 entry
  那么 client 配置携带默认 30s startup 与显式 close 超时

Scenario: closed 状态序列化携带清理结果
  Test:
    Package: fr-mcp-manager
    Filter: status_shapes_match_the_dsh_connection_status_union
  假设 关闭结果为确认或未确认
  当 序列化 closed 状态
  那么 携带 result.closeConfirmed 与可选 cleanupError

Scenario: 重启后待处理投递被恢复并只重排一次
  Test:
    Package: fr-schedule
    Filter: a_pending_last_delivery_is_recovered_and_requeued_once
  假设 任务 lastDelivery 的消息仍在目标 idle 会话 inbox 中
  当 运行恢复
  那么 任务持有执行槽，inbox 项被移除后以同一 messageId 重新 followup 并 flush

Scenario: 已消费的投递不重复重排
  Test:
    Package: fr-schedule
    Filter: a_consumed_last_delivery_is_not_recovered
  假设 任务 lastDelivery 的消息不在目标 inbox 中
  当 运行恢复
  那么 不持有执行槽且不产生 followup

Scenario: schedule_create 描述按配置间隔生成
  Test:
    Package: fr-tools-builtin
    Filter: schedule_create_parameters_name_the_configured_spacing
  假设 new-session-interval-seconds 为 60、900 或 90
  当 构造 schedule_create 参数表
  那么 60 秒无附加文案，900 为 15 minutes，90 为 90 seconds

Scenario: schedule 服务推送限额刷新注册
  Test:
    Package: fr-tools-builtin
    Filter: refresh_schedule_create_replaces_the_registration_with_the_spacing
  假设 tools 服务可注销与注册
  当 以 900 秒调用 refresh_schedule_create
  那么 先注销 schedule_create，再以 15 minutes 文案重新注册

Scenario: schedule-limits 选择子与 wire 契约一致
  Test:
    Package: fr-tools-builtin
    Filter: schedule_limits_selector_matches_the_wire_contract
  假设 读取 owner 与 fr-wire 的选择子常量
  当 比较两者
  那么 数值相等
