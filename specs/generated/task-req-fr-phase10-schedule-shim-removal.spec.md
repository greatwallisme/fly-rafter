spec: task
name: "Phase 10：删除旧 web schedule 兼容垫片并切到 0.4 API"
tags: [requirements, web, schedule, phase10]
satisfies: [REQ-FR-WEB-SCHEDULE]
---

## Intent

删除 Phase 8 slice 3d 为 pre-0.4 web 客户端保留的 `schedule` 兼容垫片：`fr-web-api` 适配器不再接受 `schedule/list {sessionId}` 与 `schedule/delete`，`schedule/list` 与 `schedule/history` descriptor 去掉 `sessionId` 字段，`schedule/delete` descriptor 行退役，`schedule/catalog` 按 dsh 0.4 `@Remote` 契约返回裸 entry 数组；Web 客户端（`web/src/api/schedule.ts`、`ScheduleCatalog.tsx`、`AutomationPanel.tsx`、fixture/tests）切换到 0.4 wire：目录裸数组、分页 `list {active,limit,offset}`、`history {id,limit,before?}`、删除经 `schedule/edit {id, action:'delete'}`，entry 类型改为 `target`/`involvedSessionIds`/`status: active|paused|ended` 并支持 `rrule` 记录。前端 TS 行为由 web 门（tsc/vitest/build）承担，合约场景绑 Rust 侧适配器/descriptor/真机 boot 钉测。

## Decisions

- `fr-web-api` `schedule_dispatch` MUST：`list` 把扁平 `{active?,limit?,offset?}` 请求原样转发 `schedule/list`（`{request: args}`），不再按 `sessionId` 走旧 `{records}` 过滤垫片；`history` 只转发 `{id,limit,before?}`；不再认领 `delete`（返回 `None`，旧 0.2.1 `update`/未知方法同理）。
- `fr-web-api` `schedule/catalog` MUST：把服务 wire 的 `{entries}` 投影为裸 entry 数组（dsh 0.4 `catalog(): Promise<ScheduleCatalogEntry[]>`）；服务缺失 `entries` 或返回错误值时答 `gateway/internal`。
- `fr-web-api` descriptor 表 MUST：移除 `("schedule","delete")` 行；`schedule/list` 参数为 `active`/`limit`/`offset`，`schedule/history` 参数为 `id`/`limit`/`before`（不再声明 `sessionId`，网关严格键集拒绝旧调用）。
- Web 客户端 MUST：`scheduleCatalog` 读取裸数组；`scheduleList(rpc, {active?,limit?,offset?})` 返回 `{items,shown,total,limit,offset}`；`scheduleHistory(rpc, id, limit, before?)` 不带 sessionId；删除经 `scheduleEdit(rpc, {id, action:'delete'})`（不再有 `scheduleDelete`/`schedule/delete`）；`ScheduleCatalogEntry` 携带 `target`/`involvedSessionIds`/`status` 与可选元数据，`ScheduleRecord` 含 0.4 `rrule` 变体并格式化频率。
- Web 组件 MUST：`ScheduleCatalog` 的删除回调只传任务 id 并经 `scheduleEdit` 删除；`AutomationPanel` 搜索/详情会话来自 `scheduleTargetSessionId`（`target.sessionId`，`new` 目标取 `lastDelivery.targetSessionId`），状态标签覆盖 `active/paused/ended`，未启用筛选匹配 paused+ended，删除结果按 `edit` 值形状判断（`deleted:true` / `schedule_not_found` / `schedule_conflict`）。
- 旧 W4-b 合约文字（`task-req-fr-web-w4b-schedule.spec.md`）仍描述垫片行为，测试名不变、行为场景由本切片更新；文字在 Phase 12 文档收口统一更新（记录在 task_plan）。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`。

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr/tests/web_entry.rs
- web/src/api/schedule.ts
- web/src/components/ScheduleCatalog.tsx
- web/src/components/automation/AutomationPanel.tsx
- web/test-fixtures/schedule-catalog.json
- web/tests/**
- crates/fr-web-api/AGENTS.md
- specs/generated/task-req-fr-phase10-schedule-shim-removal.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得改动 `fr-schedule` 服务 wire 形状（TUI 仍消费 `{entries}`）、`schedule` 工具 schema 或非 schedule 命名空间
- 不得把 goal-round-driver、session-auto-resume 或其他 Phase 10 切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: schedule/list 转发 0.4 分页请求并返回分页结果
  Test:
    Package: fr-web-api
    Filter: schedule_dispatch_forwards_list_and_answers_records
  假设 fr-schedule 的 list 服务返回一个含 items/shown/total/limit/offset 的页
  当 schedule_dispatch 处理 list 请求（带 active 过滤）
  那么 返回该分页结果且服务 list 方法被调用一次

Scenario: schedule 适配器不再认领已退役的 delete 与 update 方法
  Test:
    Package: fr-web-api
    Filter: schedule_dispatch_refuses_unknown_methods_truthfully
  假设 无任何脚本化服务
  当 schedule_dispatch 处理 pause、update、delete 方法
  那么 均返回 None（0.2.1 方法与 pre-0.4 兼容垫片已退役）

Scenario: schedule/catalog 返回裸 entry 数组
  Test:
    Package: fr-web-api
    Filter: schedule_dispatch_answers_the_bare_catalog_array
  假设 fr-schedule 的 catalog 服务返回 `{entries: [entry]}` 包装
  当 schedule_dispatch 处理 catalog 请求
  那么 适配器返回裸数组（首项为 entry）且服务 catalog 方法被调用一次

Scenario: schedule/history 只转发 id/limit/可选 before
  Test:
    Package: fr-web-api
    Filter: schedule_dispatch_forwards_history_with_the_optional_cursor
  假设 fr-schedule 的 history 服务返回一页记录
  当 schedule_dispatch 处理带 id/limit/before 的 history 请求
  那么 返回该页且服务 history 方法被调用一次

Scenario: schedule/edit 原样透传编辑字段（含删除动作）
  Test:
    Package: fr-web-api
    Filter: schedule_dispatch_passes_edit_fields_verbatim
  假设 fr-schedule 的 edit 服务返回 `{id, code: schedule_conflict}`
  当 schedule_dispatch 处理带 id/action/patch/expectedUpdatedAt 的 edit 请求
  那么 返回值原样透传且服务 edit 方法被调用一次

Scenario: schedule descriptor 表覆盖 0.4 行并移除 delete 与 sessionId 字段
  Test:
    Package: fr-web-api
    Filter: the_descriptor_table_covers_the_schedule_rows
  假设 读取 descriptors() 表
  当 检查 schedule 命名空间各方法 descriptor
  那么 create/list/catalog/view/history/edit/deleteInactive/run/deliveryLimits 均存在且 unary/global/无取消；不存在 delete 行；list 参数为 active/limit/offset，history 参数为 id/limit/before

Scenario: 真机装配经 0.4 schedule 面回答（裸目录、空分页、edit 删除未命中值）
  Test:
    Package: fr
    Filter: web_assembly_serves_the_schedule_face
  假设 真实 web 组合 boot（真实 cdylib 插件）且冷存储为空
  当 经网关依次调用 schedule/catalog、schedule/list（空请求）与 schedule/edit {id, action:delete}
  那么 catalog 答空数组、list 答空 items 页、edit 答 `{code: schedule_not_found}` 值形状
