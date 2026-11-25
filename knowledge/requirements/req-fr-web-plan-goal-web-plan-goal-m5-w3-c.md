---
kind: requirement
id: REQ-FR-WEB-PLAN-GOAL
title: "Web plan/goal 面板与导出（M5 W3-c 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, projection, goal]
---

## Problem

composer 区两块面板与导出入口：plan 模式 chip（`session.projections`/`session.control` 的 `plan` projection 客户端视图 + `commands.execute('/plan off')` 退出）、goal 长期目标条（`goals.*` 编辑面 + `goal/activation-changed` 实时 activation 徽标）、会话导出按钮（`/api/session.export` ZIP/HEAD 下载接线）。dsh 真源（全链）：plan 投影单元（plan-mode/src/index.ts:129-168——wire.view 裁剪 `{active,pending}`、client view schema；ui-plan/src/client/PlanModeControl.tsx——`pending ? !active : active` 显隐判据 + exitPlanMode）；goal 投影单元（goal/goal/src/index.ts:167——wire.view=`state.current`，SessionProjectionMap.goal=`GoalProjection|null`；goal/goal/src/index.ts:496-516 setActivation——activation 边仅在实际变化时发布，载荷 `{sessionId, goal?:{id,revision,activation}}`、clear 后无 goal 键；ui-goal/src/client/{GoalBar.tsx,activation-source.ts,slots.ts}——phase 标签表 active/paused/blocked、complete 不渲染条、active+armed 显暂停、paused 或 active+disarmed 显续跑、编辑走 inline 表单、pendingRef 防同帧双 CAS）；客户端投影值仓库（api/session-controller/src/client/sessions/projection-store.ts——`sequenced` 行高 seq 胜、`cached` 行无 seq 让位一切 sequenced 写、baseline 丢弃全部 cached 再播种）。fr 既有承载与缺口：goals.* 七法（REQ-FR-WEB-INTERACTION-2 已交付）、`/api/session.export` ZIP/HEAD（REQ-FR-WEB-API 已交付）、plan/goal 投影注册+push 链（W0 起）；三处真缺口——(a) fr push 值形状泄露宿主 fold 状态（plan 推 PlanUnitState 四键而非 wire view 裁剪 `{active,pending}`、goal 推 GoalProjectionState 三键而非 `current`），浏览器按 dsh 客户端视图 schema 解析必失败；(b) `goal/activation-changed` 白名单标 Live 但 fr 生产者侧在 M1「无消费者即丢弃」裁决下从未 emit（goal 面板消费者入场，装配完备性=消费方存在即注册义务存在；credentials 两个 Live 事件的生产者缺口归 credentials 面切片，不在本片）；(c) 前端 plan/goal 面板与导出按钮未消费。

## Requirements

- [REQ-FR-WEB-PLAN-GOAL-1] 投影客户端视图形状 MUST（dsh wire.view 语义）：fr 四键 push 值与 `session.projections`/`session.control` baseline 交付给浏览器的每键值必须是 dsh 客户端视图形——`todos`=状态全量（dsh `view: state => state`）、`goal`=`state.current`（`GoalProjection|null`；非 null 时 `{goal,roundsStarted,createdAt,updatedAt}` 键序逐字）、`plan`=裁剪视图 `{active,pending}`（pending=`(running?.wanted ?? wanted) 存在且 ≠ active`）、`userQuestions`=`state.questions`。宿主 fold 状态（PlanUnitState 四键、GoalProjectionState 三键）绝不跨 wire。`session.projections` 应答与 control baseline/projection 替换帧同形受益（同一 push 值源）。
- [REQ-FR-WEB-PLAN-GOAL-2] goal/activation-changed 生产者 MUST（dsh setActivation :496-516 + types.ts :150）：fr-tools-builtin goal 激活机在实际 activation 变化点（commit 应用臂与 pending 清除臂）发布 `goal/activation-changed`（复制的 emit vtable，llm/adapters-updated 判例同形）；载荷 `{sessionId, goal:{id,revision,activation}}`，投影缺失/失败或无 current goal 时省略 goal 键（`{sessionId}`）；activation 未变不发布（dsh `if (runtime.activation === activation) return`）。白名单 provision Live 断言与现实对齐（fr-web-gateway 自监听广播即达 `$events`）。审批侧 credentials 两个 Live 事件（credentials/record-updated、credentials/reference-updated）的生产者缺口不在本片范围，其白名单条目维持 Live 分类（网关监听无害），生产者落地归 credentials 面切片并在该切片合同点名。
- [REQ-FR-WEB-PLAN-GOAL-3] plan chip 前端 MUST（dsh PlanModeControl + 样本页 planChip 几何）：值源=本会话 `plan` 投影客户端视图（follow snapshot `projections.values.plan` 播种 → control 替换帧与 follow 后续事件帧驱动更新，高 seq 胜、cached 让位——projection-store 语义）；显隐判据 `pending ? !active : active`（undefined=能力缺席不渲染）；点击退出经 `commands.execute{agentId,line:'/plan off',submittedAttachments:[]}`，失败呈现错误文本不伪造成功；几何/类名逐值样本转写（planChipWrap/planChip/planChipGlyph/planRest/planExit）。
- [REQ-FR-WEB-PLAN-GOAL-4] goal bar 前端 MUST（dsh GoalBar + activation-source + 样本页 goalDock/goalBar 几何）：值源=`goal` 投影客户端视图（GoalProjection|null；complete/absent 不渲染条）；编辑面=goals.get 初始读 + `goals.edit{agentId,ref{ id,revision},request:{objective}}` inline 表单 + `goals.pause`/`goals.resume`/`goals.clear`（ref=投影 current goal 的 `{id,revision}` CAS；错误呈现 `{code,message}` 文本）；activation 徽标=goals.get 活跃读播种 + `goal/activation-changed` 订阅实时刷新（按 payload.sessionId 过滤；clear 事件无 goal 键=清空徽标）；按钮显隐=dsh GoalBar 判据（active+armed 显暂停、paused 或 active+disarmed 显续跑、编辑/清除恒显）；pendingRef 同帧双 CAS 防抖；几何/类名逐值样本转写（goalDock/goalBar/goalGlyph/goalLabel/goalObjective/goalActions/goalIconBtn）。
- [REQ-FR-WEB-PLAN-GOAL-5] 会话导出接线 MUST（W1-d 路由消费）：会话菜单导出动作经 `GET /api/session.export?sessionId=<id>`（HEAD 探测同路由；成功=浏览器下载 ZIP；4xx/5xx 呈现错误文本不伪造成功）；凭据 cookie 随请求同源携带（fetch credentials:'include' 判例）；前端只接线既有路由，不改路由语义（REQ-FR-WEB-API 既有）。

## Scenarios

Rule: REQ-FR-WEB-PLAN-GOAL-1 — 投影客户端视图形状

场景: plan 键裁剪视图
  假设 fr-tools-builtin 收到 plan/mode 事件（active=true）
  当 projection push 链交付 plan 键值
  那么 值恰为 {"active":true,"pending":false} 两键；无 wanted/running/activeAtLastHeader 宿主键

场景: goal 键裁剪视图
  假设 目标已创建（current=GoalProjection）
  当 projection push 链交付 goal 键值
  那么 值为 {"goal":{...},"roundsStarted":N,"createdAt":T,"updatedAt":T}；clear 后值为 null（非三键宿主形）

Rule: REQ-FR-WEB-PLAN-GOAL-2 — activation 事件生产者

场景: 暂停目标发布激活边
  假设 会话有 active goal（activation=armed）
  当 goals.pause 成功（activation 翻 disarmed）
  那么 bus emit goal/activation-changed {sessionId, goal:{id,revision,activation:"disarmed"}}；网关 $events 收到同载荷

场景: 激活未变不发布
  假设 会话有 active goal（activation=armed）
  当 goals.edit（不改 activation）
  那么 无 goal/activation-changed 发布（日志有 goal/change 但事件面无新帧）

场景: 清除目标省略 goal 键
  假设 会话有 goal 且 activation=disarmed
  当 goals.clear 成功
  那么 事件载荷恰为 {sessionId}（无 goal 键）

Rule: REQ-FR-WEB-PLAN-GOAL-3 — plan chip

场景: 计划模式 chip 显示与退出
  假设 会话 plan 投影 {active:true,pending:false}
  当 渲染 composer 区
  那么 planChip 显示；点击后 commands.execute('/plan off') 发出；投影 {active:false} 后 chip 消失

场景: 能力缺席不渲染
  假投 会话无 plan 投影值（undefined）
  当 渲染 composer 区
  那么 planChipWrap 不出现在 DOM

Rule: REQ-FR-WEB-PLAN-GOAL-4 — goal bar

场景: 编辑目标走 CAS
  假设 goal 投影 current {id,revision,objective,phase:'active'}
  当 编辑提交新目标文本
  那么 goals.edit{agentId,ref:{id,revision},request:{objective}} 发出；成功后条内文本更新

场景: paused 显续跑 armed 显暂停
  假设 投影 phase='paused'、activation='armed' 的 active goal 各一会话
  当 渲染 goal bar
  那么 paused 会话显续跑钮（resume）、armed active 会话显暂停钮（pause）；complete 会话不渲染条

场景: activation 事件实时刷新徽标
  假设 goal bar 已挂载（goals.get 已播种 armed）
  当 goal/activation-changed {sessionId:<本会话>, goal:{...,activation:'disarmed'}} 到达
  那么 徽标更新为 disarmed 文案；其它会话的事件不触碰本条

场景: 错误呈现不伪造
  假设 goals.resume 因 revision 过期被域拒绝（GOAL_REVISION_MISMATCH 族）
  当 点击续跑
  那么 条内呈现 {code,message} 文本行；条不消失、值不伪造更新

Rule: REQ-FR-WEB-PLAN-GOAL-5 — 导出接线

场景: 导出下载
  假设 会话 s1 存在且可导出
  当 点击导出
  那么 GET /api/session.export?sessionId=s1 发出（cookie 同源携带）；ZIP 字节落地下载

场景: 导出失败如实
  假设 sessionId 不存在
  当 点击导出
  那么 404 应答呈现错误文本行；不落下载、不伪造成功

## Dependencies

- REQ-FR-WEB-INTERACTION
- REQ-FR-WEB-RPC
- REQ-FR-WEB-EVENTS
- REQ-FR-WEB-COMPONENTS
- REQ-FR-SESSION-PROJECTIONS

## Source Trace

- 拆出于 REQ-FR-WEB 附录条款 7（plan mode 与 goal 面板）与条款 3/4 的消费侧（2026-11-23 逐切片需求模型）
- PRD 19.2 偏差登记：投影 wire view 形状根修（宿主 fold 状态不跨 wire，dsh ProjectionDefinition.wire.view 语义补齐）与 goal/activation-changed 生产者补齐（M1 无消费者裁决撤销，消费方入场）
- dsh 检出 687f282e：packages/plan/plan-mode/src/index.ts:129-168（wire.view 裁剪）、packages/client/ui-plan/src/client/PlanModeControl.tsx、packages/goal/goal/src/index.ts:167（wire.view=state.current）/:496-516（setActivation）、packages/goal/goal/src/types.ts:107-152、packages/client/ui-goal/src/client/{GoalBar.tsx,activation-source.ts,slots.ts,index.ts:90-145}、packages/api/session-controller/src/client/sessions/projection-store.ts、packages/api/remotes/src/remote-events.ts:39
- fr 既有承载：crates/fr-tools-builtin（states() push 链/goal_service 激活机/plan_controller）、crates/fr-session-projections（push 注册/view 面/checkpoint）、crates/fr-web-api（session.projections 读面 + interaction goals 派发 + export 路由）、crates/fr-web-gateway（session.control 基线/替换帧 + 白名单广播）、web/src（transport stream/events + state app-store）
- confidence: high
