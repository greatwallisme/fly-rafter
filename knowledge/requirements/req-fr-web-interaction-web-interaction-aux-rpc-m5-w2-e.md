---
kind: requirement
id: REQ-FR-WEB-INTERACTION
title: "Web interaction/aux RPC 命名空间（M5 W2-e 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, rpc, interaction]
---

## Problem

`session` 命名空间（REQ-FR-WEB-SESSION）之外的交互与辅助 RPC 面：斜杠命令（`commands.list`/`commands.execute`）、goal 面板（`goals.*` 七法）、提问 continued 路径（`userQuestions.answer`）、权限预设目录（`permissionPresets.catalog`）、技能目录（`skills.list`）与 `@` 文件候选（`fileReferences.list`）。dsh 真源：`interaction/commands/src/index.ts`（list :314 / execute :360）、`goal/goal/src/index.ts`（get :276 / edit :328 / pause :351 / resume :363 / complete :390 / clear :432 / remoteExportCreate :646）、`interaction/user-questions/src/index.ts`（answer :164 / attachWait :215 stream）、`interaction/permission-presets/src/index.ts`（catalog :292）、`api/session-controller/src/{skill-catalog,file-references}.ts`（list :35 / list :32）。fr 侧把既有 domain 服务（`commands`/`goals`/`user-questions`/`permission-presets`/`skills`）经 `webApi#rpc-call` 聚合派发组合；`fileReferences` 无既有服务，按 fr-tui `complete.rs` 权威移植的双路由语义在 fr-web-api 内落（1:1 口径=复制不重写）。lookup 机制（dsh `typert.lookups.register('agent', {wire:'agentId', resource:'session'})`）由 descriptor 的 `agentId` 参数 + session-scoped 资源承载。

## Requirements

- [REQ-FR-WEB-INTERACTION-1] commands 面 MUST（dsh `commands.list`/`execute`）：`commands.list{agentId}` 经 `commands#list{agent}` 投影 `{commands:[{name,description,hint?}]}`（name 升序由域保证）；`commands.execute{agentId,line,submittedAttachments?}` 经 `commands#execute{agent,rawInput,attachments?}`，未匹配答 `value:null`（dsh `undefined` 的 wire 形），匹配答 `{commandId,result:{kind,text?}}`；agentId 空 → `gateway/bad-request`。
- [REQ-FR-WEB-INTERACTION-2] goals 七法 MUST（dsh `GoalService` @Remote 面）：`goals.get{agentId}` → `{goal:View|null}`；`goals.edit{agentId,ref,request}` / `goals.pause{agentId,ref}` / `goals.resume{agentId,ref}` / `goals.complete{agentId,ref}` → `{goal:View}`；`goals.clear{agentId,ref}` → `{}`；`goals.remoteExportCreate{agentId,request}` → `{ref:{id,revision}}`（不是完整 view）。fr-wire `goals` 补 `METHOD_COMPLETE=1607`、fr-tools-builtin 补 serve 分支（GoalService::complete 已存在）；`ref` 形 `{id,revision}`（`ref.revision` 非整数 → `gateway/bad-request`）。域错误 GoalError 直传 wire（`{code:GOAL_*,message,details:{}}`——dsh rpcFailure 对非 RemoteError 的 HarnessError 压 `gateway/internal`+message，fr 直传域 code 属 1:1 内有意偏差，须在 spec Decisions 点名：UI 只透传 `{code,message}` 文本，语义等价）；域服务不可达 → `gateway/internal`。
- [REQ-FR-WEB-INTERACTION-3] userQuestions.answer MUST（dsh `answer` :164）：`userQuestions.answer{agentId,callId,answer}`；答案批 `{answers:[{id,selected:[labels],custom?}]}`；continued 问题（折叠投影 `userQuestions` 中 state=continued 的 callId）之外 → 答 `false`；批不恰好命名每个问题一次 → `userQuestions/BAD_ANSWER` 文本语义（`the answer batch for <callId> must name each of its N questions exactly once`）；已排队重复回复 → `REPLY_QUEUED` 同语义；通过则组 `user-question-reply` source 消息（content 文本=`JSON.stringify({kind:'answer_to_pending_question',tool:'ask_user_question',callId,questions,answers})`）经 `agent#steer` 入 inbox 答 `true`；折叠 fold 已消费该 source 形状 settle 问题（fr-tools-builtin 既有）。fr-wire `user_questions` 补 `METHOD_ANSWER=1204`、fr-tools-builtin 补 serve 分支（Q16d archival ruling 的 answer 缺席由本片撤销）。非 live 会话 → `session/not-found`（dsh lookup resolve `agents.get` 失败 → `gateway/lookup-failed` 族；fr 按 W2-b 冷会话判例以 `session/not-found` 呈现）。
- [REQ-FR-WEB-INTERACTION-4] userQuestions.attachWait stream MUST（dsh `attachWait` :215 + `TimedQuestionWait.attach`）：`userQuestions.attachWait{agentId,callId}` stream；无挂起 foreground wait → 开流即 end（dsh `wait === undefined` 静默返回）；有则挂 claim、首帧 `{remainingMs}`（Host 时钟剩余），wait settle（close/timeout/answer）→ 尾帧 end 并释放 claim；断连/取消释放 claim（dsh `release` 恢复 Host 侧计时）。fr 适配器等待按切片轮询 `user-questions` 新 `wait-status` 面（或既有 TimedWaits#get + TimedQuestionWait#aborted/reason），切片 ≤200ms、无总预算上限（流随连接生命周期）但 MUST NOT 持任何 dougong per-instance 锁等待（锁边 L_web-api → L_tools-builtin 单向，web_lock_order 判例形状）。fr-wire `user_questions` 补 `METHOD_WAIT_STATUS=1205`、fr-tools-builtin TimedWaits 补 `get(agent,call_id)`。
- [REQ-FR-WEB-INTERACTION-5] permissionPresets.catalog MUST（dsh `catalog` :292）：无参 → `permission-presets#catalog(1)` 应答投影为 dsh wire 键 `{options:[{value,name,description?}],defaultOptions:[...],defaultPreset}`（fr serde 无 rename，投影改键是适配器职责）；服务不可达 → `gateway/internal`。
- [REQ-FR-WEB-INTERACTION-6] skills.list MUST（dsh `skill-catalog.list` :35）：`skills.list{sessionId}`；会话不在持久列表 → `session/not-found`（dsh SESSION_QUERY_SESSION_NOT_FOUND 映射逐字）；经 `skills#list(1501){session}` 转发并投影补 `modelInvocable:false`（fr registry 无 model-invocation 行的如实值——dsh `SkillEntry.modelInvocable` 为必填键）；`{skills:[{name,path?,description,whenToUse?,modelInvocable}]}`；域失败 → `gateway/internal`（`skill listing failed: ...`）。
- [REQ-FR-WEB-INTERACTION-7] fileReferences.list MUST（dsh `file-references.list` :32 → `file-reference-local` 双路由）：`fileReferences.list{agentId,query}`；会话 cwd 解析=活会话 cwd / persisted header.cwd / working-directory 默认目录（dsh skill-catalog 同序）；双路由语义逐行为对齐 fr-tui `complete.rs` 权威移植（查询含 `/` → 列一个活目录直接子项、打分排序；裸词 → 有界 ≤50000 项的整树索引打分；排除目录/隐藏段规则同）；候选 `{path,kind:'file'|'directory'}` 数组；fs 访问经 `fs` 服务（`list-dir`/`stat`），不走 std::fs 直读；查询为空答空数组。
- [REQ-FR-WEB-INTERACTION-8] 聚合归属与资源 MUST：11 方法全部由 `fr-web-api::interaction::dispatch` 按 `<namespace>/<method>` 派发（非本组命名空间答 `None` 交后续适配器；未导出方法答 `gateway/invocation-unavailable`）；descriptor 表逐方法声明参数（`agentId`/`sessionId` string required、其余按 dsh wire 形）与 `session` 资源（lookup 对位：`agentId`/`sessionId` 参与既有 session-resource reader——reader 扩展读 `agentId`）；`attachWait` 为 stream 模式（cancellation true）；静态 inject 集合不变（`commands`/`goals`/`user-questions`/`permission-presets`/`skills`/`fs`/`session-persistence`/`working-directory` 走请求期 require）。

## Scenarios

Rule: REQ-FR-WEB-INTERACTION-1 — commands 面

场景: 列表转发与未匹配执行
  假设 commands#list 返回两条描述符；execute 对 `/bogus` 答 matched:false
  当 commands.list 与 commands.execute(`/bogus`)
  那么 列表投影 {commands:[...]}; execute 答 value:null

场景: 匹配执行与参数拒绝
  假设 execute 对 `/clear` 答 {matched:true,commandId,result}
  当 commands.execute{line:'/clear'} 与 agentId 缺失
  那么 前者投影 {commandId,result:{kind,text?}}; 后者 gateway/bad-request

Rule: REQ-FR-WEB-INTERACTION-2 — goals 七法

场景: get 与 remoteExportCreate 的返回形差
  假设 会话有一个 active goal; 另一会话无 goal
  当 goals.get 与 goals.remoteExportCreate
  那么 get 答 {goal:View}|{goal:null}; create 答 {ref:{id,revision}}（无 goal 键）

场景: 完整迁移链与域错误直传
  假设 一个 goal 经 create→pause→resume→complete→clear; 每步带正确 revision; 另一次带 stale revision
  当 七法顺序调用
  那么 每次 mutation 答 {goal:View}（clear 答 {}）; stale revision 答 GOAL_STALE_REVISION 域 code 直传

场景: 编辑校验与 ref 形拒绝
  假设 edit 请求 objective 与 maxGoalRounds 均缺; ref.revision 为非整数
  当 goals.edit
  那么 前者 GOAL_INVALID_EDIT; 后者 gateway/bad-request

Rule: REQ-FR-WEB-INTERACTION-3 — userQuestions.answer

场景: continued 命中与批量校验
  假设 折叠投影有一个 continued callId（两问题）; answer 批恰好命名两问题; 另一批只命名一个
  当 userQuestions.answer
  那么 前者组 user-question-reply 消息经 steer 入 inbox 答 true; 后者 BAD_ANSWER 同文本

场景: 未知 callId 与重复排队
  假设 callId 不在任何 continued 问题; 同 callId 已有一条排队回复
  当 userQuestions.answer
  那么 前者答 false; 后者 REPLY_QUEUED 同语义

场景: 非 live 会话
  假设 agentId 不在 live 集
  当 userQuestions.answer
  那么 session/not-found

Rule: REQ-FR-WEB-INTERACTION-4 — attachWait

场景: 无挂起 wait 即结束
  假设 callId 无 foreground wait
  当 打开 userQuestions.attachWait
  那么 流立即 end（零数据帧）

场景: 挂起 wait 的首帧与 settle
  假设 一个 timed wait 挂起（剩余 5000ms）
  当 打开 attachWait
  那么 首帧 {remainingMs}>0; wait settle 后尾帧 end 并释放 claim

Rule: REQ-FR-WEB-INTERACTION-5 — permissionPresets.catalog

场景: 目录投影 wire 键
  假设 permission-presets#catalog 答 {options,default_options,default_preset}
  当 permissionPresets.catalog
  那么 应答 {options,defaultOptions,defaultPreset}（dsh wire 键）

Rule: REQ-FR-WEB-INTERACTION-6 — skills.list

场景: 会话存在与缺失
  假设 sessionId 在持久列表; 另一 id 不在
  当 skills.list
  那么 前者经 1501 转发投影 [{name,description,whenToUse?,modelInvocable:false}]; 后者 session/not-found

Rule: REQ-FR-WEB-INTERACTION-7 — fileReferences.list

场景: 目录路由与索引路由
  假设 会话 cwd 下有 doc/ 目录（含 a.md）; 裸词查询 "a"
  当 fileReferences.list{query:'doc/'} 与 {query:'a'}
  那么 前者列 doc/ 直接子项 {path,kind}; 后者按索引打分返回 a.md（kind:'file'）

场景: 空查询与越界会话
  假设 query 为空串; agentId 非 live 且无持久行
  当 fileReferences.list
  那么 前者答 []; 后者 session/not-found

Rule: REQ-FR-WEB-INTERACTION-8 — 聚合归属与资源

场景: 命名空间隔离与未导出方法
  假设 endpoint 为 session/list（非本组）; goals/bogus
  当 聚合派发
  那么 前者不认领（session 适配器接手）; 后者 gateway/invocation-unavailable

场景: agentId 贡献 session 资源
  假设 非 owner 调 goals.get{agentId:'s1'} 且策略拒绝 s1
  当 access decide
  那么 拒绝为 remote-access/denied（资源=[s1]——reader 从 agentId 读出）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §11.3（端点源码行号）、§12 W2（余量面）、§8.6（RPC 契约纪律）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/interaction/commands/src/index.ts、packages/goal/goal/src/{index,runtime,domain,types}.ts、packages/interaction/user-questions/src/{index,types,timed-wait}.ts、packages/interaction/permission-presets/src/{index,types}.ts、packages/api/session-controller/src/{skill-catalog,file-references}.ts、packages/context/file-reference/{types,src}、packages/api/gateway/src/index.ts（rpcFailure :1499 / resolveParameter :1045 / lookup 注册 core/agent :258）
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型）；attachWait/answer 的 continued 路径在 REQ-FR-WEB-EVENTS-7 中明示归本片
- confidence: high（dsh 源码逐函数锚定；fr 域服务面现状逐一核对，缺口=goals.complete 分支/user-questions answer+wait-status/TimedWaits#get）
