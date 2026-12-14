---
kind: requirement
id: REQ-FR-WEB-SCHEDULE
title: "Web 定时任务面：fr-schedule 服务插件平移与 schedule 五法（M5 W4-b 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, rpc, schedule, storage]
---

## Problem

Web 定时面三消费面（header 钟形按钮 + schedMenu popover、viewSchedule 任务管理页 + 交付历史、schedule_create Turn 级创建卡片）需要的后端承载：dsh 真源（全链）：schedule/schedule（index.ts 471——ScheduleService：storage 域 `schedule` v1 tasks 表两阶段 open（key≠record.id 拒）、serialize FIFO 链、create（恰一 selector、title 必填 trim≤120、subagent 拒、queue-time now 锚）、list（storage 序 active 过滤）、catalog（scheduledAt localeCompare→id、record 展开 + sessionId/status/可选 lastDelivery）、history（limit safe-integer 1..100 否则 throw invalid_rule；task/sessionId 错位→{id,code:'schedule_not_found'}；delivery-history.ts 77 行 deliveryHistoryOf 回落 lastDelivery 单条+earlierRecordsUnavailable、deliveryHistoryPage before=messageId 游标 findIndex、-1→delivery_cursor_not_found、newest-first、prompt 可选、nextBefore=start>0 时最旧 messageId、retention 回显）、delete（serialize 内幂等 not_found 值形）、update（refusal/not_found/schedule_ended 值形、resolveScheduleUpdate CAS：expected 深比较→conflict、retainedTitle、scheduleTitle/schedulePrompt 校验、changedRecord 等价 timing 保 committed target 否则按 create 语法重算）、emitChanged（写后 emit schedule/changed 无载荷）、workspace archive admission（session-activity waterfall + session-stop——fr 无 provider 水面，W4-a 判例同型不接）、runtime.ts 166——单 timer、requestDrive 重算、drive（due 组批、recurring 同 session 批、followup→flush 确认→commit appendDelivery、失败 failed 集）、dispose 排空；types.ts 480——六种 record（after/at/every/daily/weekly/cron）、ScheduleCatalogEntry/ScheduleView(state+deliveryMode:host)/九错误码（invalid_prompt/invalid_selector/invalid_rule/invalid_time_zone/not_future/time_out_of_range/frequency_too_high/subagent_session/internal_error）/ScheduleUpdateMiss/ delivery history 形状、'schedule/changed'() 无载荷 emit；update.ts 179——validateChange（keys 恰 kind+selector）、retainedTitle、withContent、changedRecord 五臂等价判定；storage.ts 60——scheduleTaskSchema 严格键集 + lastDelivery-matches-latest refine + messageId 唯一）；tool-schedule/index.ts 590——四工具经 ctx.schedule 服务面（scheduleView 投影 state=now>=target?'overdue':'scheduled'+deliveryMode:'host'；validateCreateArgs/validateUpdateArgs/timingChange/subagentCallerRefusal 本地校验；operationError=值形错误直传；internalError='The schedule schedule operation failed.'——逐字 'The schedule operation failed.'）。fr 既有承载：fr-tools-builtin/src/schedule/ 5579 行已全量实现（domain 1604/occurrences 1755/service 1271/runtime 406/tools 505；Schedules 服务+ScheduleSeams 七法+runtime 线程+两阶段 open；WireScheduleSeams：storage-domain 三读写+agent#followup+session-persistence#flush+emit schedule/changed+delegation_depth 恒 0；四工具注册行 METHOD 113-124+service.rs 分派+BuiltinTools.schedules）。缺口：fr-schedule crate 是 W0 骨架（只答 describe）——dsh 同构（schedule/schedule 独立 package）要求平移为独立插件；web 适配器 schedule 五法全缺；forwarded_events 表 schedule/changed provision=Dead（活源缺席）；前端三消费面零实数据（schedTrigger/schedMenu/viewSchedule/schedCreateCard 全为样本静态形）。

## Requirements

- [REQ-FR-WEB-SCHEDULE-1] fr-schedule 服务插件平移 MUST（用户裁决④逐字：fr-schedule=平移独立插件；fr-tools-builtin 四工具改 require schedule 服务转发）：domain.rs/occurrences.rs/service.rs/runtime.rs 从 fr-tools-builtin/src/schedule 逐字节平移为 crates/fr-schedule/src 模块（语义零漂移：dsh domain/occurrences 已 1:1 落地，平移不改任何判定文本/常量/排序）；插件壳 provide=["schedule"]、inject=["storage-domain","agent","session-persistence"]（dsh ScheduleService.inject 五件的 fr 对位：storageDomain+agents(followup 写面)+sessions(flush)；delegation_depth 保持恒 0——M1 wiring 判例逐字，session-persistence 只供 flush 不供 depth 读）；ShellState 持 Schedules+runtime JoinHandle+signal，dispatch=describe+五法 1..5；激活期两阶段 open schedule 域（key≠record.id→close+refuse，fr 判例逐字）+ runtime spawn 在全部 fallible 步后（插件线程判例）；teardown=signal.shutdown+join+storage-domain CLOSE（进程内再激活判例）；emitChanged 保持 link.emit("schedule/changed") 无载荷。
- [REQ-FR-WEB-SCHEDULE-2] schedule 五法服务面 MUST（dsh @Remote 五签名 1:1）：fr-wire schedule band 增 METHOD_LIST=1/METHOD_CATALOG=2/METHOD_HISTORY=3/METHOD_DELETE=4/METHOD_UPDATE=5；应答载荷逐字——list→`{records:[ScheduleRecord]}`（storage 序 active 过滤）、catalog→`{entries:[...record 展开+sessionId,status,lastDelivery?]}`（scheduledAt localeCompare→id）、history→limit 校验（非 safe-integer 或出 1..100→值形 {code:'invalid_rule',message 逐字}；task 缺/sessionId 错位→{id,code:'schedule_not_found'}；命中→deliveryHistoryPage 全形含 retention/nextBefore?）、delete→{id,deleted:true}|{id,deleted:false,code:'schedule_not_found'}、update→refusal/not_found/ended/conflict 值形或 {id,updated,record}；错误信封=域 to_error_value 值形（{code,message}），传输失败才宿主信封（registry_refusal 解包判例不适用——schedule 域答值不答 STATUS_FAILED 信封）。
- [REQ-FR-WEB-SCHEDULE-3] 工具转发面 MUST（dsh tool-schedule 执行序 1:1）：fr-tools-builtin 四工具 execute 改 require(schedule#METHOD_*)；本地校验序不动（agent 缺→internal_error 逐字、subagentCallerRefusal（恒不拒，M1 判例）、validateCreateArgs/validateUpdateArgs/timingChange 纯本地、id trim 校验、update 的 list→catalog miss 臂经转发读面）；转发应答即最终 value（render 的 JSON.stringify 语义在 value.to_string()——现有 render 不变）；schedule/模块的域文件删除、WireScheduleSeams/open_schedule_domain/schedule worker/schedule_signal/BuiltinTools.schedules 字段迁出；跨插件 rlib 直链禁止（wire 值面 JSON），preset 三处 tool-schedule 行 name 改 fr-tools-builtin（真实注册者，tool-jobs 判例同形）。
- [REQ-FR-WEB-SCHEDULE-4] schedule/changed 白名单翻活 MUST：fr-wire forwarded_events 表 schedule/changed provision Dead→Live（fr-schedule 是真实 emit 者）；provision 审计钉测（Live 名单 +1、forwarded emit 12→13）与网关 whitelist gate（12→13 entries）同步；$events 桥按既有 emit 通道转发（无载荷）。
- [REQ-FR-WEB-SCHEDULE-5] web 适配器五法 MUST（dsh Remote 应答形状逐字）：fr-web-api roster 增 schedule 命名空间（list/catalog/history/delete/update 全 global、无 session-scoped 行、无 stream）；descriptor 参数行=list{sessionId}/catalog{}/history{sessionId,id,limit,before?}/delete{sessionId,id}/update{sessionId,id,expected,change?,title?,prompt?}（expected/change 为 any，limit 为 integer）；域值应答直传（含 false 型 {id,deleted:false} / {id,updated:false,code} 与 {code,message} 错误值形）；未知方法→gateway/invocation-unavailable（roster 判例）。
- [REQ-FR-WEB-SCHEDULE-6] 前端定时面消费 MUST（样本页三面几何/令牌不偏离）：(a) header schedTrigger 实数据——catalog 读 + $events schedule/changed 订阅刷新 + 删除钮（delete 后重读，deleting 中禁用）+ aria-label「定时任务 N 个」逐字 + schedRow 行（title/frequency/nextRun 绝对+相对、overdue 行 Date.parse<=now 判据、翻单秒 interval 只在展开期）；(b) viewSchedule 任务管理页实数据——catalog 行列表（tmRow title/frequency/下次运行/已投递次数 lastDelivery 计数经 history）、过滤 tabs（全部/启用中/已完成=status）与搜索框本地过滤、交付历史分页（history limit 100 newest-first、retention 线「历史保留 30 天，逾期记录自动清理」、before 游标加载更早）；(c) schedCreateCard Turn 级卡片随工具渲染链既有面（value 含 state/deliveryMode 视图）；格式化按 dsh schedule-format.ts 忠实转写（formatScheduleFrequency 六臂、nextRunParts、orderScheduleRecords 逾期前置、zh 字典逐字）。

## Scenarios

Rule: REQ-FR-WEB-SCHEDULE-1 — 平移与装配

场景: 插件激活提供 schedule 服务
  假设 web profile boot
  当 fr-schedule 激活完成
  那么 schedule 服务在描述符表可用（web_entry 探点 SERVICES 含 schedule）；fr-tools-builtin 描述符不再含 schedule 域（无 storage-domain schedule open 双挂）

场景: 存储行损坏拒绝激活
  假设 schedule.tasks 存在 key≠record.id 的行
  当 fr-schedule 激活
  那么 两阶段 open 走 REFUSE（stderr 诊断含行键）；激活失败 fail-closed

场景: 工具经转发落行
  假设 agent 会话 s1 调 schedule_create{title,prompt,after_seconds:60}
  当 工具执行
  那么 转发 require schedule#METHOD_CREATE；应答 value 含 {kind:'after',state,deliveryMode:'host'}；storage 域 schedule.tasks 新行 sessionId=s1 status=active；schedule/changed 已 emit

场景: 到期投递经平移 runtime
  假设 s1 存在 after_seconds=1 的任务
  当 runtime 线程 drive
  那么 agent#followup 投递 framing 消息 + session-persistence#flush 确认后行转 inactive 且 lastDelivery/deliveryHistory 落行（appendDelivery 判定随平移原样）

Rule: REQ-FR-WEB-SCHEDULE-2 — 五法服务面

场景: list 过滤与会话隔离
  假设 s1 与 s2 各有 active 任务
  当 schedule#METHOD_LIST{sessionId:s1}
  那么 records 只含 s1 的（storage 序）；s2 不现

场景: catalog 排序与条目形状
  假设 任务 a(scheduledAt=T1) b(T2>T1) 与 inactive c(T0)
  当 schedule#METHOD_CATALOG
  那么 entries 序 [c,a,b]（scheduledAt 升序）；每条含 sessionId/status；c 含 lastDelivery 时条目携带

场景: history limit 越界拒绝
  假设 任务在册
  当 schedule#METHOD_HISTORY{limit:0} 与 {limit:101} 与 {limit:1.5}
  那么 值形 {code:'invalid_rule',message:'Delivery history limit must be a safe integer from 1 through 100.'}

场景: history 游标翻页
  假设 任务 deliveryHistory.records=[m1..m5]（append 序）
  当 schedule#METHOD_HISTORY{limit:2} → records newest-first [m5,m4] nextBefore=m4.messageId
  当 再 {limit:2,before:m4.messageId} → [m3,m2] nextBefore=m2.messageId；{limit:2,before:'ghost'} → {code:'delivery_cursor_not_found'}

场景: delete 幂等值形
  假设 任务 t1 属 s1
  当 schedule#METHOD_DELETE{sessionId:s2,id:t1} → {id,deleted:false,code:'schedule_not_found'}
  当 schedule#METHOD_DELETE{sessionId:s1,id:t1} → {id,deleted:true}；行删除且 saved deliveries 同亡

场景: update CAS 三值形
  假设 任务 t1 属 s1 status=active，expected 与存储一致
  当 update{sessionId:s1,id:t1,expected,change:{kind:'every',every_seconds:同值}} → 等价 timing 保 committed target，updated 反映内容变化
  当 expected 过期 → {id,updated:false,code:'schedule_conflict'}；status=inactive → schedule_ended；sessionId 错位 → schedule_not_found；subagent 绑定（depth>0 注入）→ {code:'subagent_session',message 逐字}

Rule: REQ-FR-WEB-SCHEDULE-3 — 工具转发

场景: 工具本地校验先于转发
  假设 arguments 双 selector 或 prompt 空白
  当 schedule_create/schedule_update 执行
  那么 本地 validate 拒（{code:'invalid_selector'|'invalid_prompt',message 逐字}），无 require 发生

场景: schedule 插件缺席内部错误
  假设 schedule 服务未装配（无 schedule require 路径）
  当 工具执行
  那么 {code:'internal_error',message:'The schedule operation failed.'}（dsh internalError 逐字）

场景: update 工具 miss 臂序
  假设 任务 t 已 inactive 且属 s1
  当 schedule_update{id:t}
  那么 转发 list 未命中 → 转发 catalog 命中（sessionId+id）→ {id,updated:false,code:'schedule_ended'}

Rule: REQ-FR-WEB-SCHEDULE-4 — 事件翻活

场景: changed 事件达 $events
  假设 浏览器 $events 世代已开
  当 schedule.create 落行
  那么 $events 收 {event:'schedule/changed'} 无载荷帧（白名单 emit 通道）

场景: provision 审计同步
  假设 fr-wire forwarded_events 表
  当 跑 provision 钉测与网关 whitelist gate
  那么 schedule/changed=Live；forwarded emit 计数=13；gate「13 entries」

Rule: REQ-FR-WEB-SCHEDULE-5 — web 适配器

场景: schedule.list 端到端
  假设 浏览器已过认证，会话 s1 有 active 任务
  当 POST /api {endpoint:'schedule/list',args:{sessionId:'s1'}}
  那么 200 {records:[record...]}（wire 形逐字；state 字段不在 list 应答——dsh list 返回 record 非 view）

场景: 未知方法如实拒绝
  当 POST /api {endpoint:'schedule/pause'}
  那么 gateway/invocation-unavailable {endpoint}

场景: update 请求对象直传
  假设 浏览器编辑定时任务（expected+change+title）
  当 schedule/update
  那么 adapter 把 expected/change/title 原样进载荷；应答 {id,updated,record} 直传

Rule: REQ-FR-WEB-SCHEDULE-6 — 前端消费

场景: header 触发器计数与行渲染
  假设 catalog=[t1,t2]，t2 scheduledAt 已过
  当 渲染 header
  那么 aria-label「定时任务 2 个」；schedMenu 行 t1（title+frequency+下次运行 绝对+相对）t2（schedMetadataOverdue 行）；删除中行 delete 钮 disabled

场景: changed 事件驱动重读
  假设 schedMenu 已开
  当 $events schedule/changed 帧
  那么 catalog 重读（supersede 在途读）行刷新；connection reset 同臂

场景: 管理页过滤与交付历史
  假设 catalog=[active t1,inactive t2]，t1 history 返回 2 条 + retention {days:30,records:200}
  当 过滤「启用中」→ 仅 t1 行；点开 t1 交付历史 → delivery 行 newest-first + retention 线文本逐字；before 游标按钮发 {limit:100,before}

场景: 管理页删除与失败如实
  假设 t1 在册
  当 点删除 → schedule/delete；成功后行消失（重读确认）；失败 toast 如实（行保留）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-EVENTS
- REQ-FR-WEB-COMPONENTS
- REQ-FR-SESSION

## Source Trace

- 拆出于 REQ-FR-WEB 附录 §8.5 roster 表 schedule 行（2026-11-23 逐切片需求模型）；W4 用户裁决（2026-11-26）：fr-schedule=平移独立插件、fr-tools-builtin 四工具改 require 转发
- dsh 检出 687f282e：packages/schedule/schedule/src/{index.ts:123-471,runtime.ts,delivery-history.ts,update.ts,storage.ts,types.ts}、packages/schedule/tool-schedule/src/index.ts:235-590、packages/api/remotes/src/remote-events.ts:53（schedule/changed emit 无 resources）、packages/bundle/web-app/{cordis.patch.yml:139-140,presets/*.patch.yml tool-schedule 行}、packages/client/ui-schedule/src/client/{index.ts:84-140,catalog-source.ts:81-191,ScheduleCatalogAction.tsx,schedule-format.ts,session-schedule-state.ts:36}
- fr 既有承载：crates/fr-tools-builtin/src/schedule/*（五文件平移源）、crates/fr-tools-builtin/src/plugin_shell.rs（WireScheduleSeams 2738-2830/open_schedule_domain 2845/注册行 2399-2560/register_tools 循环 260-274）、crates/fr-schedule（W0 骨架壳）、crates/fr-wire/src/services.rs（schedule band 2358-2364、forwarded_events 1755-1760、provision 审计 2642-2671）、crates/fr-web-api/src/roster（workspace 判例形）、crates/fr-storage（域面）、crates/fr-session（persisted-list/flush）
- 偏差登记（PRD 19.2 草条，随本片落 PRD）：(a) delegation_depth 恒 0 维持（M1 wiring 判例；dsh live-agent 深度读面在 fr 的对位=fr-subagent depth 纯函数已落地但 wire 读边缺席，接线归 delegation registry 切片）；(b) workspace archive admission（session-activity/session-stop schedule 臂）不接（fr-workspace 无 provider 水面，W4-a 空 provider 判例同型）；(c) web presets tool-schedule 行 name 改 fr-tools-builtin（真实注册者对位，dsh 行语义=包名 → fr 行语义=注册插件名）
- confidence: high
