spec: task
name: "fr-schedule Host 级 0.4 对齐（RRULE/target/存储 v3）"
satisfies: [REQ-FR-WEB-SCHEDULE]
tags: [web, entry, rpc, schedule, dsh-0.4]
---
## 意图

按 dsh 0.4.0-rc.1 把 fr-schedule 升级为 Host 级任务服务：任务属于 Host、跨 Session 按 id 管理；`schedule_create/list/view/edit` 四个模型工具（`schedule_delete`/`schedule_update` 退役）；`rrule`（RFC 5545 子集）+ `target`（`this_session`/`new_once`/`new`）；存储 domain v3（compatibleVersions [1,2]，legacy `sessionId` 绑定、`inactive`→`ended`、缺失 history 默认）；`workspaceId`/`cwd`/`agentPreset` 创建目标；`newSessionIntervalSeconds` 配置；web 适配器对齐 9 个 `@Remote` 方法；Phase 10 移除旧 web 客户端兼容垫片后，catalog 为裸数组、list 为分页参数、history 为 id-only、删除经 edit action:'delete'。

## 决策

- 服务 API：`describe(0)/create(1)/list(2)/catalog(3)/view(4)/history(5)/edit(6)/deleteInactive(7)/run(8)/deliveryLimits(9)`（fr-wire `services::schedule`）；业务输入拒绝以 `{code,message}` 值返回，web 适配器映射 `schedule/input-invalid` 与 Remote 码（`schedule/target-archived`、`workspace/not-found`、`session/workspace-attach-failed`）。
- 存储：`ScheduleTask` v3 行形状（`record/target/involvedSessionIds/status/createdAt/updatedAt/lastDelivery/deliveryHistory/pendingDelivery`，不再写顶层 `sessionId`）；解码接受 v1/v2 并规范化；`fr-storage` 单 JSON unit 支持 `compatibleVersions` 读取、写回当前版本。
- RRULE：解析/校验/枚举在 `rrule.rs` + `rrule_eval.rs`（dsh util-time 子集、CLI 文案逐字、`COUNT`/`UNTIL`/`BYSETPOS`/`WKST`/DST 语义）；zone 别名走 CLDR 表（`US/Eastern`→`America/New_York`）。
- 工具面：四个注册行 `schedule_create/list/view/edit`（描述/参数/output schema 逐字 0.4；`tool:schedule` guidance order 2500 挂在 create/edit）；执行先委派深度守卫（`subagent_session`），再本地 edit 参数校验（`invalid_selector`），再转发；未声明错误码收敛 `internal_error`。
- 目标解析：`this_session`→已有 Session；`new_once`/`new`→捕获调用者 workspaceId 或 cwd + 当前 composed preset；服务端校验 session 存在/非 archived/非子代理、workspace 存在、创建 provider；`new` 先落 `pendingDelivery` 再创建，`new_once` 首次投递转 `session`；新建 Session 命名/归属与 legacy 目录目标归属。
- 运行时：同一 Session 的到期 recurring 合批 `[SCHEDULE REMINDER BATCH]`；每任务投递下限 60s，`new` 用 `newSessionIntervalSeconds`；执行槽由 `agent/status` idle 释放；变更通知经队列注入 involved Sessions（除 actor）。
- 偏差登记（task_plan）：archive admission/stop 挂接已由 Phase 10 交付；Source `submit` 无 fr 生产者未实现；重启 outstanding-delivery 恢复简化为 live running；`schedule_create` target 描述动态间隔文案按默认 60 秒；web 旧客户端兼容垫片（list/catalog/history/delete）已由 Phase 10 移除（0.4 wire：裸 catalog 数组、分页 list、id-only history、edit delete）。

## 边界

### Allowed Changes
- crates/fr-schedule/**
- crates/fr-storage/src/{format,unit}.rs
- crates/fr-wire/src/services/misc.rs
- crates/fr-tools-builtin/src/{schedule_*,schema.rs,verify.rs,plugin_shell*,service.rs,lib.rs}
- crates/fr-schema/src/registry*.rs
- crates/fr-agent-preset/src/executor.rs
- crates/fr-web-api/src/{descriptors.rs,aux_rpc.rs,roster/**}
- crates/fr-tui/src/plugin_shell/{panel_ops.rs,tests_panels.rs}
- crates/fr/tests/{web_entry.rs,quality_scope_gates.rs}
- doc/catalog/*.md / doc/*-baseline.json
- specs/generated/task-req-fr-web-w4b-schedule.spec.md

### Forbidden
- 不改 dsh 0.4 逐字文案（工具描述/参数描述/错误诊断/reminder framing）
- 不给 fr-tools-builtin 增加对 fr-schedule 的 rlib 依赖
- 不用 `--write-baseline` 掩盖增长；基线只允许下降
- 不得恢复已移除的旧 web 客户端 RPC 垫片（`schedule/list{sessionId}`、`schedule/delete`）

## 排除范围

- workspace archive admission 的 schedule 臂（session-activity/session-stop waterfall，Phase 10）
- Source 投递 `submit`（fr 无 automation source 生产者）
- Web 0.4 前端自动化任务页面（Phase 10）

## 完成条件

### Rule: host-service — Host 级服务与存储 v3

场景: v1 行解码并在编辑时写回 v3 形状
  测试:
    Package: fr-schedule
    Filter: v1_rows_decode_and_upgrade_on_edit
  假设 v1 行带 sessionId 绑定、inactive 状态与无 target 的 lastDelivery
  当 解码并 to_value
  那么 target=session(original)、status=ended、receipt 带 targetSessionId、无顶层 sessionId、缺失 history 标记 earlierRecordsUnavailable

场景: 无 target/sessionId 的行稳定预留 new_once
  测试:
    Package: fr-schedule
    Filter: a_row_without_target_reserves_a_stable_new_once_destination
  假设 行既无 target 也无 sessionId
  当 多次解码
  那么 target 恒为 new_once(session-schedule-<sha256(id)>, create=default)

场景: 管理 API 创建/列表/编辑/暂停/删除
  测试:
    Package: fr-schedule
    Filter: management_create_list_edit_delete
  假设 rrule 任务 target=session(s1)
  当 create → list → edit(title+active:false) → edit(过期 expectedUpdatedAt) → delete
  那么 entry 带 target/status/involvedSessionIds/scheduledAtLocal；conflict 返回 schedule_conflict；删除后 total=0

场景: target 校验拒绝
  测试:
    Package: fr-schedule
    Filter: target_validation_pins_the_refusals
  假设 缺失 session、archived session、delegationDepth=1 的 child
  当 create
  那么 分别返回 invalid_rule / archived / subagent_session 的稳定消息

场景: history 游标分页
  测试:
    Package: fr-schedule
    Filter: history_pages_newest_first_with_cursor
  假设 5 条 deliveryHistory 记录
  当 history limit=2 → before=m4 → before=ghost → limit=0
  那么 newest-first 分页与 nextBefore 正确；ghost 返回 delivery_cursor_not_found；limit=0 返回 invalid_rule

场景: deleteInactive 只删除 ended
  测试:
    Package: fr-schedule
    Filter: delete_inactive_removes_only_ended_tasks
  假设 ended/paused/active 各一
  当 deleteInactive 两次
  那么 首次 deleted=1 剩余 2；再次 deleted=0

场景: view 返回 entry 或 miss
  测试:
    Package: fr-schedule
    Filter: view_answers_the_entry_or_not_found
  假设 任务在册
  当 view 存在/不存在 id
  那么 entry 带 scheduledAtLocal 或 {id,code:schedule_not_found}

场景: runtime 定时等待与失败停车
  测试:
    Package: fr-schedule
    Filter: future_deadline_parks_the_runtime_thread
  假设 未来任务在册
  当 runtime 空闲 100ms
  那么 扫描次数有界（不 spin）
  测试:
    Package: fr-schedule
    Filter: failed_due_delivery_parks_instead_of_spinning
  假设 到期任务投递失败
  当 runtime 150ms
  那么 只尝试一次并停车

### Rule: rrule — RRULE 解析与求值

场景: 规范化与 TZID 别名
  测试:
    Package: fr-schedule
    Filter: keeps_the_trimmed_lines_and_zone_as_written
  假设 DTSTART;TZID=US/Eastern 与首尾空白
  当 解析
  那么 expression 保留两行文本，timeZone=America/New_York，首次 occurrence 按 EST 换算

场景: COUNT/BYSETPOS 稀疏规则
  测试:
    Package: fr-schedule
    Filter: counts_sparse_and_bysetpos_rules_once
  假设 YEARLY COUNT=1000 闰日周一 与 WEEKLY BYSETPOS=2,-3 COUNT=4
  当 next/resolve
  那么 首次 2044-02-29、下一 2072-02-29；BYSETPOS 重复选中只计一次

场景: DST 与 latest-only resolve
  测试:
    Package: fr-schedule
    Filter: resolves_latest_and_next_and_handles_dst
  假设 每日规则与 America/New_York 回拨/前跳
  当 resolve
  那么 取最近到期与下一 occurrence，缺口跳过不计数

场景: 非法规则稳定诊断
  测试:
    Package: fr-schedule
    Filter: rejects_invalid_rules_with_stable_diagnostics
  假设 12 种非法/过密/坏时区输入
  当 解析
  那么 reason/detail 逐字匹配

场景: 本地时间渲染
  测试:
    Package: fr-schedule
    Filter: formats_local_time_with_offset
  假设 UTC/Asia/Shanghai/America/New_York 规则
  当 format_local_time
  那么 带数字偏移且回拨两实例偏移不同

### Rule: tool-forwarding — 模型工具转发

场景: 服务缺席内部错误
  测试:
    Package: fr-tools-builtin
    Filter: schedule_tool_answers_internal_error_when_the_face_is_absent
  假设 无 link 或 inert host
  当 execute_create 合法参数
  那么 {code:internal_error,message:'The schedule operation failed.'}

场景: 子代理调用拒绝先于服务调用
  测试:
    Package: fr-tools-builtin
    Filter: subagent_callers_are_refused_before_any_schedule_call
  假设 delegationDepth=1
  当 execute_list
  那么 subagent_session 且无 schedule require

场景: create 目标解析与 modelTask 投影
  测试:
    Package: fr-tools-builtin
    Filter: create_resolves_the_target_and_projects_the_model_task
  假设 调用者属 workspace w1、preset standard，target=new_once
  当 execute_create
  那么 request.target={kind:new_once,create:{workspaceId:w1,agentPreset:standard}}；结果剥离 involvedSessionIds/createdAt 且保留 scheduledAtLocal

场景: edit 本地参数校验
  测试:
    Package: fr-tools-builtin
    Filter: edit_argument_checks_run_before_the_service_call
  假设 delete 带 title / update 空 patch
  当 execute_edit
  那么 invalid_selector 且无 schedule require

场景: delete 转发与 view not-found 直传
  测试:
    Package: fr-tools-builtin
    Filter: edit_delete_forwards_and_view_passes_the_not_found_value
  假设 script host 答 deleted 与 schedule_not_found
  当 execute_edit(delete) / execute_view
  那么 值形直传

场景: list 投影条目并保留分页字段
  测试:
    Package: fr-tools-builtin
    Filter: list_projects_each_item_and_keeps_the_page_fields
  假设 page items 1 条
  当 execute_list
  那么 items[0] 为 modelTask，total/limit/offset 保留

场景: 未声明错误码收敛 internal_error
  测试:
    Package: fr-tools-builtin
    Filter: undeclared_service_error_codes_become_internal_error
  假设 create 返回未声明 code
  当 execute_create
  那么 internal_error

场景: 四个注册与 0.4 schema/guidance 对齐
  测试:
    Package: fr-tools-builtin
    Filter: schedule_registrations_match_the_frozen_catalog
  假设 四个 schedule 工具注册
  当 verify 检查
  那么 描述/参数/output union/guidance order 2500 与 0.4 定义一致

### Rule: event-live — 事件与网关

场景: provision 审计同步
  测试:
    Package: fr-wire
    Filter: each_forwarded_event_provision_is_one_of_the_four_kinds
  假设 forwarded_events 表
  当 跑 provision 审计
  那么 schedule/changed=Live

场景: 网关白名单含 changed
  测试:
    Package: fr-web-gateway
    Filter: broadcast_listened_events_carries_the_schedule_edge
  假设 网关 descriptor
  当 broadcast_listened_events()
  那么 含 schedule/changed

### Rule: web-adapter — web 适配器

场景: list 转发新分页面
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_forwards_list_and_answers_records
  假设 script services 答 {items:[...],shown,total,limit,offset}
  当 schedule_dispatch(list,{active:true})
  那么 value 直传且调用 METHOD_LIST 一次

场景: 未知方法如实拒绝
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_refuses_unknown_methods_truthfully
  假设 schedule 命名空间
  当 method='pause' / 'update'
  那么 None（owned-unknown）

场景: edit 请求对象直传
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_passes_edit_fields_verbatim
  假设 args 含 id/action/patch/expectedUpdatedAt
  当 schedule_dispatch(edit,…)
  那么 METHOD_EDIT 载荷逐字；conflict 值形直传

场景: history 游标透传
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_forwards_history_with_the_optional_cursor
  假设 args 含 id/limit/before
  当 schedule_dispatch(history,…)
  那么 page 直传且调用 METHOD_HISTORY 一次

场景: 输入错误映射 schedule/input-invalid
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_maps_input_errors_to_schedule_input_invalid
  假设 create 返回 {code:invalid_rule,message}
  当 schedule_dispatch(create,…)
  那么 RpcResult::Err(code=schedule/input-invalid, details.code=invalid_rule)

场景: 9 个 0.4 方法与兼容 delete 的 descriptor
  测试:
    Package: fr-web-api
    Filter: the_descriptor_table_covers_the_schedule_rows
  假设 descriptors()
  当 检查 schedule 行
  那么 全部 unary/global/无 cancellation，参数名集合匹配

### Rule: frontend-consumption — Web 0.4 消费面

场景: header 触发器计数与 overdue 行
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_schedule_catalog_anchors
  假设 web/test-fixtures schedule catalog 样本（含 overdue 行）
  当 vitest 渲染断言
  那么 aria-label、overdue 行、删除中 disabled、relative 文本按 fixture 数值表

场景: 装配探针（真 cdylib）
  测试:
    Package: fr
    Filter: web_assembly_serves_the_schedule_face
  假设 web profile boot
  当 schedule/catalog → schedule/list{} → schedule/edit{id,action:'delete'} → schedule/pause
  那么 裸 catalog 数组、空分页 list、not-found 值形、owned-unknown 拒绝
