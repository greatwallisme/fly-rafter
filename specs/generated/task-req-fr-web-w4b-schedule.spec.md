spec: task
name: "M5 W4-b fr-schedule 平移与 schedule 五法"
satisfies: [REQ-FR-WEB-SCHEDULE]
tags: [web, entry, rpc, schedule, m5]
---
## 意图

把 fr-tools-builtin 内已 1:1 落地的 schedule 域（domain/occurrences/service/runtime 五文件）平移为独立插件 fr-schedule（dsh 同构：schedule/schedule 是独立 package），fr-tools-builtin 四个 schedule_* 工具改经 fr-wire require 转发；fr-wire schedule band 扩五法选择子、forwarded_events 表 schedule/changed 翻 Live；fr-web-api roster 增 schedule 五法适配器；前端 schedTrigger/schedMenu/viewSchedule 消费实数据。本片不改任何域判定文本/常量/排序（语义零漂移），只动承载位置与 wire 面。

## 决策

- 平移源：crates/fr-tools-builtin/src/schedule/{domain,occurrences,service,runtime}.rs 逐字节平移为 crates/fr-schedule/src 模块（pub(crate) 边界翻 pub；tests 模块随迁）；tools.rs 的 execute_*/validate_*/timing_change/render/present_call 留在 fr-tools-builtin（模型输入校验属工具面），其中调 Schedules 的臂改 require wire。
- fr-schedule 壳：provide=["schedule"]；inject=["storage-domain","agent","session-persistence"]（dsh inject 五件 fr 对位；delegation_depth 恒 0 判例逐字维持）；dispatch=describe(0)+LIST(1)+CATALOG(2)+HISTORY(3)+DELETE(4)+UPDATE(5)；激活期两阶段 open schedule 域（key≠record.id → REFUSE，fr-tools-builtin 判例逐字）；runtime 线程在全部 fallible 步后 spawn；teardown=signal.shutdown+join+storage-domain CLOSE（进程内再激活判例）。
- fr-wire：schedule band METHOD_LIST=1..METHOD_UPDATE=5（请求/应答注释逐条）；forwarded_events 表 schedule/changed provision Dead→Live；provision 审计钉测与网关 whitelist gate 同步（forwarded emit 12→13）。
- 工具转发：四个注册行的 execute method 语义变为转发代理（载荷 {call:{agent,arguments}} 本地校验后 require schedule#METHOD_*）；应答即最终 value（render/presentCall 不变）；schedule 服务缺席 → {code:'internal_error',message:'The schedule operation failed.'}（dsh internalError 逐字）。
- web 适配器：roster schedule 命名空间五法全 global（dsh @Remote 无 resources 声明）、无 stream；域值应答直传（false 型与 {code,message} 都是值）；未知方法 → gateway/invocation-unavailable。
- 前端：HeaderUtility 时钟按钮 + schedMenu（catalog + schedule/changed 订阅 + delete + retry + 展开期 1s 时钟）；viewSchedule 页（catalog 行 + 过滤 tabs/搜索本地过滤 + 选中任务 history 分页 + retention 线）；格式化按 dsh schedule-format.ts 忠实转写（六臂 frequency/nextRunParts/orderScheduleRecords overdue 判据/zh 字典）。
- 偏差登记三条（PRD 19.2 草条）：delegation_depth 恒 0 维持；workspace archive admission schedule 臂不接（fr-workspace 无 provider 水面）；web presets tool-schedule 行 name 改 fr-tools-builtin（真实注册者对位）。

## 边界

### Allowed Changes
- crates/fr-schedule/**
- crates/fr-tools-builtin/src/schedule/**
- crates/fr-tools-builtin/src/plugin_shell.rs
- crates/fr-tools-builtin/src/service.rs
- crates/fr-tools-builtin/src/tools.rs
- crates/fr-tools-builtin/src/lib.rs
- crates/fr-tools-builtin/tests/**
- crates/fr-wire/src/services.rs
- crates/fr-web-api/src/roster/**
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/tests/**
- crates/fr-web-gateway/src/plugin_shell.rs
- crates/fr-web-gateway/tests/**
- crates/fr-config/src/bundles/web/presets.yml
- crates/fr/tests/web_entry.rs
- web/src/**
- web/test-fixtures/**
- specs/generated/task-req-fr-web-w4b-schedule.spec.md

### Forbidden
- 不改 domain/occurrences/service/runtime 的判定文本、常量、排序比较器（逐字节平移纪律）
- 不给 fr-tools-builtin 增加对 fr-schedule 的 rlib 依赖（跨插件直链撞 DOUGONG_PLUGIN_EXPORTS）
- 不给 schedule 五法声明 session-scoped resources（dsh @Remote 无 resources）
- 不动 appendDelivery/deliveryHistoryPage 之外的 delivery 语义（appendDelivery 已随 occurrences 平移，不改）
- 不把 delegation_depth 接到真实读边（恒 0 判例维持，登记归 delegation registry 切片）

## 排除范围

- workspace archive admission 的 schedule 臂（session-activity/session-stop waterfall）
- terminal/job 面（W4-c）
- ClockPicker/DatePicker/TaskManager 编辑表单（dsh update 远程面已备，前端编辑表单归 W5 尾批）
- delegation registry 真实深度接线

## 完成条件

### Rule: migrate-assembly — 平移与装配

场景: 插件激活提供 schedule 服务（critical）
  标签: critical
  测试:
    Package: fr
    Filter: web_assembly_serves_the_schedule_face
  假设 web profile boot（真 cdylib 装配）
  当 fr-schedule 激活完成
  那么 schedule 服务可达（describe 面答名单）；fr-tools-builtin 不再打开 schedule 域（单挂）

场景: 存储行损坏拒绝激活
  测试:
    Package: fr-schedule
    Filter: open_refuses_a_row_unbound_to_its_record_id
  假设 schedule.tasks 含 key≠record.id 的行
  当 fr-schedule 激活 open
  那么 两阶段走 REFUSE（stderr 诊断含行键）；无 COMMIT

场景: 工具经转发落行
  测试:
    Package: fr-schedule
    Filter: create_over_the_wire_persists_and_emits
  假设 wire seams 双（真实 storage-domain 域或 script double）
  当 create{title,prompt,after_seconds:60}
  那么 应答 record 形 {kind:'after'}；行落 {sessionId,status:'active'}；emit_changed 计 1；requestDrive 已请求

场景: 到期投递经平移 runtime
  测试:
    Package: fr-schedule
    Filter: the_due_task_delivers_and_commits
  假设 after_seconds=1 的任务在册、seams 记录 followup/flush
  当 runtime 线程 drive
  那么 followup 收 framing 消息（[SCHEDULE REMINDER] 头）、flush 同会话、行转 inactive 且 lastDelivery/history 落行

### Rule: wire-five-methods — 五法服务面

场景: list 过滤与会话隔离
  测试:
    Package: fr-schedule
    Filter: wire_list_filters_by_session_in_storage_order
  假设 s1 与 s2 各有 active 任务
  当 METHOD_LIST{sessionId:s1}
  那么 records 只含 s1 的、storage 序

场景: catalog 排序与条目形状
  测试:
    Package: fr-schedule
    Filter: wire_catalog_sorts_by_target_then_id
  假设 任务 a(T1) b(T2>T1) inactive c(T0)
  当 METHOD_CATALOG
  那么 entries 序 [c,a,b]；每条含 sessionId/status；lastDelivery 可选携带

场景: history limit 越界拒绝
  测试:
    Package: fr-schedule
    Filter: wire_history_refuses_out_of_range_limit
  假设 任务在册
  当 HISTORY{limit:0}、{limit:101}
  那么 值形 {code:'invalid_rule',message:'Delivery history limit must be a safe integer from 1 through 100.'}

场景: history 游标翻页
  测试:
    Package: fr-schedule
    Filter: wire_history_pages_by_message_cursor
  假设 deliveryHistory.records=[m1..m5]
  当 HISTORY{limit:2}
  那么 records newest-first [m5,m4] 且 nextBefore=m4.messageId；再 HISTORY{limit:2,before:m4.messageId} → [m3,m2] nextBefore=m2；HISTORY{limit:2,before:'ghost'} → {code:'delivery_cursor_not_found'}

场景: delete 幂等值形
  测试:
    Package: fr-schedule
    Filter: wire_delete_answers_the_not_found_value
  假设 任务 t1 属 s1
  当 DELETE{sessionId:s2,id:t1}
  那么 {id,deleted:false,code:'schedule_not_found'}
  当 DELETE{sessionId:s1,id:t1}
  那么 {id,deleted:true} 且行删除（saved deliveries 同亡）

场景: update CAS 三值形
  测试:
    Package: fr-schedule
    Filter: wire_update_carries_the_cas_value_shapes
  假设 任务 t1 属 s1 active
  当 update 带 expected 过期
  那么 {id,updated:false,code:'schedule_conflict'}
  当 update 打 inactive 任务（expected 一致）
  那么 {id,updated:false,code:'schedule_ended'}
  当 update 的 sessionId 错位
  那么 {id,updated:false,code:'schedule_not_found'}
  当 depth 注入 >0（subagent 绑定）
  那么 {code:'subagent_session',message 逐字} 且无写入

### Rule: tool-forwarding — 工具转发

场景: 工具本地校验先于转发
  测试:
    Package: fr-tools-builtin
    Filter: schedule_tool_validates_locally_before_forwarding
  假设 arguments 双 selector 或空白 prompt/title
  当 execute_create/execute_update
  那么 本地 {code:'invalid_selector'|'invalid_prompt'} 拒；无 wire require 发生（记录计数 0）

场景: schedule 插件缺席内部错误
  测试:
    Package: fr-tools-builtin
    Filter: schedule_tool_answers_internal_error_when_the_face_is_absent
  假设 schedule 服务 require 不可达（inert seams）
  当 execute_create（合法参数）
  那么 {code:'internal_error',message:'The schedule operation failed.'}

场景: update 工具 miss 臂序
  测试:
    Package: fr-tools-builtin
    Filter: schedule_update_tool_ranks_the_miss_arms_over_the_forward
  假设 转发 list 未命中该 id、catalog 命中（sessionId+id 对）
  当 schedule_update{id}
  那么 {id,updated:false,code:'schedule_ended'}

### Rule: event-live — 事件翻活

场景: provision 审计同步
  测试:
    Package: fr-wire
    Filter: each_forwarded_event_provision_is_one_of_the_four_kinds
  假设 forwarded_events 表
  当 跑 provision 审计
  那么 schedule/changed=Live；forwarded emit 计数=13

场景: 网关白名单含 changed
  测试:
    Package: fr-web-gateway
    Filter: broadcast_listened_events_carries_the_schedule_edge
  假设 网关 descriptor
  当 broadcast_listened_events()
  那么 含 schedule/changed（13 条）；id 映射回事件名一致

### Rule: web-adapter — web 适配器

场景: schedule.list 端到端
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_forwards_list_and_answers_records
  假设 script services schedule 面答 {records:[...]}
  当 schedule_dispatch(list,{sessionId:s1})
  那么 require 载荷 {sessionId:s1}、应答 value 直传

场景: 未知方法如实拒绝
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_refuses_unknown_methods_truthfully
  假设 schedule 命名空间
  当 method='pause'
  那么 gateway/invocation-unavailable（roster owned-unknown 判例形）

场景: update 请求对象直传
  测试:
    Package: fr-web-api
    Filter: schedule_dispatch_passes_update_fields_verbatim
  假设 args 含 expected/change/title/prompt
  当 schedule_dispatch(update,…)
  那么 载荷四字段逐字；域 false 值形直传不翻错误

### Rule: frontend-consumption — 前端消费

场景: header 触发器计数与 overdue 行
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_schedule_catalog_anchors
  假设 web/test-fixtures schedule catalog 样本（含 overdue 行）
  当 vitest 渲染断言
  那么 aria-label「定时任务 2 个」、schedMetadataOverdue 行、删除中 disabled、relative 文本按 fixture 数值表

场景: changed 事件驱动重读
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_schedule_catalog_anchors
  假设 fixture 事件帧
  当 vitest catalog source 断言
  那么 changed 触发 supersede 重读；connection/reset 同臂

场景: 管理页交付历史分页
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_schedule_catalog_anchors
  假设 fixture records=[m1..m5]、retention {days:30,records:200}
  当 vitest history 断言
  那么 newest-first、before 游标载荷 {limit:100,before}、retention 线文本逐字
