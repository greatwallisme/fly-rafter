spec: task
name: "M5 W2-e Web interaction/aux RPC 命名空间（commands/goals 七法/userQuestions answer+attachWait/permissionPresets/skills/fileReferences）"
tags: [requirements, web, entry, rpc, interaction, w2e]
satisfies: [REQ-FR-WEB-INTERACTION]
depends: [task-req-fr-web-w2a-rpc-bridge, task-req-fr-web-w2b-session]
---

## Intent

M5 W2 收尾批次的 interaction/aux 命名空间（附录 v3 §11.3/§12 W2 余量面；dsh `interaction/commands`、`goal/goal`、`interaction/user-questions`、`interaction/permission-presets`、`api/session-controller/src/{skill-catalog,file-references}`）：在 W2-a 派发桥与 W2-b session 命名空间判例之上，把 11 个方法面经 `webApi#rpc-call` 聚合入口组合既有 fr domain 服务。`commands.list/execute` 转发 `commands` 服务；goals 七法转发 `goals` 服务（fr-wire 补 `METHOD_COMPLETE`、fr-tools-builtin 补 serve 分支）；`userQuestions.answer` 走新 `user-questions#answer` 面（校验 continued 投影 + `agent#steer` 回消息——Q16d archival ruling 的 answer 缺席由本片撤销）；`userQuestions.attachWait` 为 stream（新 `wait-status` 面 + 切片轮询，锁序守 W2-d 判例）；`permissionPresets.catalog` 投影 wire 键；`skills.list` 转发 1501 并补 `modelInvocable`；`fileReferences.list` 按 fr-tui `complete.rs` 权威移植的双路由语义在 fr-web-api 内落（fs 服务承载）。适配器对域失败答域 code 直传或 dsh 映射码，对域服务不可达答 `gateway/internal`，绝不伪造业务值。

## Decisions

- **聚合归属与隔离**：11 方法全部由新模块 `fr-web-api::interaction::dispatch` 按 `<namespace>/<method>` 派发（`commands`/`goals`/`userQuestions`/`permissionPresets`/`skills`/`fileReferences` 六 namespace），经 W2-a 既有 `rpc_call` 聚合入口经受；非本组命名空间答 `None`（session 适配器与后续切片接手），未导出方法答 `gateway/invocation-unavailable`。descriptors.rs 增第二张 namespace 表（方法名/mode/参数/session_scoped），与 session 表同构同漂移检查。
- **lookup 对位**：dsh `typert.lookups.register('agent', {wire:'agentId', resource:'session'})`（core/agent/src/index.ts:258）由 descriptor 参数 `agentId`（string required）+ `session_scoped: true` 承载；既有 `session-resource` reader（session.rs `session_resource`）扩展读 `args.agentId`（次序在 `address`/`sessionId` 之后）——非 owner 的 access 按该会话判（dsh `callResources` 的 lookup 贡献语义）。
- **commands 面**：`commands.list{agentId}` → `commands#list{agent}`，投影 `{commands:[...]}` 原样（域已 name 升序）；`commands.execute{agentId,line,submittedAttachments?}` → `commands#execute{agent,rawInput,attachments?}`：`matched:false` → `RpcResult::value(Value::Null)`（dsh `undefined` 的 wire 形），matched → `{commandId,result}` 原样；agentId 空/缺 → `gateway/bad-request`。
- **goals 七法与域错误直传**：`get{agentId}` → `{goal:View|null}`；`edit{agentId,ref,request}` / `pause` / `resume` / `complete` / `clear{agentId,ref}` → `{goal:View}` / `{}`；`remoteExportCreate{agentId,request}` → `{ref:{id,revision}}`。fr-wire `goals` 增 `METHOD_COMPLETE=1607`；fr-tools-builtin `serve_goals` 增分支（调 `GoalService::complete`，既有 1601-1606 形状不变）。`ref` 读 `{id,revision}`（revision 非整数 → `gateway/bad-request`）。域错误 reply（`goal_error_reply` 形）解出 `{code,message}` 直传 wire（`RpcError{code:GOAL_*,message,details:{}}`）；有意偏差（1:1 内，点名）：dsh `rpcFailure`（gateway/src/index.ts:1499）对非 RemoteError 的 HarnessError 压 `gateway/internal`+message——fr 直传域 code，UI 侧只透传 `{code,message}` 文本（ui-goal GoalBar.tsx:69 判例），语义等价。
- **userQuestions.answer**：fr-wire `user_questions` 增 `METHOD_ANSWER=1204`；fr-tools-builtin `serve_user_questions` 增分支：读折叠投影（`session-projections#state-of{key:'userQuestions'}`）找 `state=continued` 且 callId 命中的问题批 → 校验答案批恰命名每问题一次（违者错误 reply `BAD_ANSWER` 文本逐字 `the answer batch for <callId> must name each of its N questions exactly once`）→ 组 `user` 消息（`source:{kind:'user-question-reply',callId,outcome:'answered'}`、content 单 text 块=`JSON.stringify({kind:'answer_to_pending_question',tool:'ask_user_question',callId,questions,answers})`）→ 经 `agent#steer{sessionId,message}` 入 inbox → 答 `true`；无 continued 命中答 `false`；REPLY_QUEUED 语义=同 callId 已有 queued reply 的检测按 dsh 文本落（`a reply is already queued for this question`）；agentId 非 live → `session/not-found`（W2-b 冷会话判例）。web 侧 `interaction.rs` 只做转发与错误投影。
- **userQuestions.attachWait（stream）**：descriptor `mode:'stream'`、cancellation true、参数 `agentId`（session_scoped）。适配器流程：`agent#live` 验活（非 live → `session/not-found`）→ `user-questions#wait-status(1205){agent,callId}` 读 `{wait:null}` → 开流即 end（零数据帧）；`{deadlineMs}` → 组首帧 `{remainingMs}`（Host 时钟差，负值截 0）→ 切片轮询 wait-status（≤200ms，纯 require 即返、绝不持 dougong 等待——锁边 L_web-api→L_tools-builtin 单向无环，web_lock_order 判例）直到 `settled:true` → 尾帧 end。fr-tools-builtin：`TimedWaits::get(agent,call_id)` 新增；wait-status 答 `{wait:null}` 或 `{wait:{deadlineMs,settled}}`（`settled=aborted()`）。流随连接生命周期，无总预算上限。
- **permissionPresets.catalog**：转发 `permission-presets#catalog(1)`（无参）；应答投影改键 `default_options→defaultOptions`、`default_preset→defaultPreset`（dsh wire 键逐字；fr serde 无 rename 是域侧事实，投影是适配器职责）；`options[].{value,name,description?}` 键一致原样；传输失败 → `gateway/internal`。
- **skills.list**：先 `session-persistence#persisted-list` 验会话行存在（缺失 → `session/not-found`——dsh SESSION_QUERY_SESSION_NOT_FOUND 映射逐字）；转发 `skills#list(1501){session:sessionId}`；投影每行补 `"modelInvocable": false`（fr registry 面无 model-invocation 行的如实值；dsh SkillEntry 必填键）；`{skills:[{name,description,whenToUse?,modelInvocable}]}`；域失败 → `gateway/internal`（`skill listing failed: ...`）。
- **fileReferences.list**：按 fr-tui `plugin_shell.rs` 的 `file_completion_items`/`list_directory_candidates`/`collect_project_paths`/`score_candidate`/`visible_for_global_query`/`is_excluded_directory` 权威移植（复制语义不重写；`MAX_INDEX_ENTRIES=50000` 同值）；cwd 解析序=活会话（`agent#live` 后读 header cwd）→ persisted `header.cwd` → `working-directory#get` 默认（dsh skill-catalog cwd 序对位）；fs 访问全部经 `fs` 服务（`list-dir`/`stat`），不走 std::fs；查询含 `/` → 列该目录直接子项（隐藏段规则同 complete.rs），裸词 → 整树有界索引打分；候选投影 `{path,kind}`（目录=directory）；空查询答 `[]`；agentId 无持久行 → `session/not-found`。
- **测试替身**：适配器侧「真请求形状 + 脚本化 Services 假」（W2-b 判例）逐方法钉请求转发、投影键与错误映射；fr-tools-builtin 侧新增面用 recording vtable 钉 answer 的校验链与 steer 消息形状、wait-status 的 `{wait}` 形；锁序由既有 web_lock_order.rs 形状覆盖（不新增跨实例等待）。

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr-tools-builtin/**
- crates/fr-wire/**
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-interaction-web-interaction-aux-rpc-m5-w2-e.md
- specs/generated/task-req-fr-web-interaction-web-interaction-aux-rpc-m5-w2-e.spec.md
- .planning/**

### Forbidden
- 不得实现上传链（`fileUploads.upload`、`/api/session/uploadFileBinary`）——归 W2-f
- 不得伪造 skills 的 `modelInvocable:true` 或 fileReferences 的命中（fr 面没有的值如实）
- 不得让 attachWait 在持任何 dougong per-instance 锁期间等待（切片 require 即返）
- 不得修改 `GoalService`/`TimedQuestionWait` 的既有语义（只增分支与 getter）
- 不得改 `REQ-FR-WEB-INTERACTION` 条款来让验证通过
- 不得放宽既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: commands-face — commands 面

Scenario: 列表转发与未匹配执行
  Test:
    Package: fr-web-api
    Filter: interaction_commands_list_forwards_and_execute_unmatched_answers_null
  层级: unit
  替身: 脚本化 Services 假
  假设 commands#list 返回两条描述符；execute 对 `/bogus` 答 matched:false
  当 commands.list 与 commands.execute(`/bogus`)
  那么 列表投影 {commands:[...]}；execute 答 value:null

Scenario: 匹配执行与参数拒绝
  Test:
    Package: fr-web-api
    Filter: interaction_commands_execute_projects_result_and_rejects_missing_agent
  层级: unit
  替身: 脚本化 Services 假
  假设 execute 对 `/clear` 答 {matched:true,commandId,result}
  当 commands.execute{line:'/clear'} 与 agentId 缺失
  那么 前者投影 {commandId,result:{kind,text?}}；后者 gateway/bad-request

Rule: goals-seven — goals 七法

Scenario: get 与 remoteExportCreate 的返回形差
  Test:
    Package: fr-web-api
    Filter: interaction_goals_get_answers_view_and_remote_export_create_answers_ref
  层级: unit
  替身: 脚本化 Services 假
  假设 会话有一个 active goal；另一会话无 goal
  当 goals.get 与 goals.remoteExportCreate
  那么 get 答 {goal:View}|{goal:null}；create 答 {ref:{id,revision}}（无 goal 键）

Scenario: 完整迁移链与域错误直传
  Test:
    Package: fr-web-api
    Filter: interaction_goals_full_transition_chain_and_domain_error_passthrough
  层级: unit
  替身: 脚本化 Services 假
  假设 一个 goal 经 create→pause→resume→complete→clear，每步带正确 revision；另一次带 stale revision
  当 七法顺序调用
  那么 每次 mutation 答 {goal:View}（clear 答 {}）；stale revision 答 GOAL_STALE_REVISION 域 code 直传

Scenario: 编辑校验与 ref 形拒绝
  Test:
    Package: fr-web-api
    Filter: interaction_goals_edit_invalid_edit_and_non_integer_revision
  层级: unit
  替身: 脚本化 Services 假
  假设 edit 请求 objective 与 maxGoalRounds 均缺；ref.revision 为非整数
  当 goals.edit
  那么 前者 GOAL_INVALID_EDIT；后者 gateway/bad-request

Scenario: complete 选择子经 fr-tools-builtin 真分支可达
  Test:
    Package: fr-tools-builtin
    Filter: serve_goals_completes_a_current_goal
  层级: unit
  替身: recording vtable
  假设 一个 active goal 与正确 revision
  当 `goals` 服务 METHOD_COMPLETE(1607)
  那么 答 {goal:View} 且 goal.phase=complete、activation 语义与 GoalService::complete 一致

Rule: uq-answer — userQuestions.answer

Scenario: continued 命中与批量校验
  Test:
    Package: fr-tools-builtin
    Filter: serve_user_questions_answer_steers_reply_message_for_continued_call
  层级: unit
  替身: recording vtable
  假设 折叠投影有一个 continued callId（两问题）；answer 批恰好命名两问题；另一批只命名一个
  当 userQuestions.answer
  那么 前者经 agent#steer 收 user-question-reply 消息（source/content 文本逐字）答 true；后者 BAD_ANSWER 文本逐字

Scenario: 未知 callId 与重复排队
  Test:
    Package: fr-tools-builtin
    Filter: serve_user_questions_answer_unknown_call_and_duplicate_reply
  层级: unit
  替身: recording vtable
  假设 callId 不在任何 continued 问题；同 callId 已有一条排队回复
  当 userQuestions.answer
  那么 前者答 false；后者 REPLY_QUEUED 同文本语义

Scenario: 适配器对非 live 会话映射 not-found
  Test:
    Package: fr-web-api
    Filter: interaction_user_questions_answer_maps_cold_session_to_not_found
  层级: unit
  替身: 脚本化 Services 假
  假设 agentId 不在 live 集
  当 userQuestions.answer
  那么 session/not-found

Rule: attach-wait — attachWait stream

Scenario: 无挂起 wait 即结束
  Test:
    Package: fr-web-api
    Filter: interaction_attach_wait_without_pending_wait_ends_immediately
  层级: unit
  替身: 脚本化 Services 假
  假设 callId 无 foreground wait（wait-status 答 wait:null）
  当 打开 userQuestions.attachWait
  那么 流立即 end（零数据帧）

Scenario: 挂起 wait 的首帧与 settle
  Test:
    Package: fr-web-api
    Filter: interaction_attach_wait_emits_remaining_ms_then_ends_on_settle
  层级: unit
  替身: 脚本化 Services 假（wait-status 序列脚本）
  假设 一个 timed wait 挂起（deadlineMs 差 5000ms）
  当 打开 attachWait 并轮询
  那么 首帧 {remainingMs}=5000；wait-status 转 settled 后尾帧 end

Rule: presets-skills-filerefs — 目录与列表面

Scenario: 目录投影 wire 键
  Test:
    Package: fr-web-api
    Filter: interaction_permission_presets_catalog_projects_wire_keys
  层级: unit
  替身: 脚本化 Services 假
  假设 permission-presets#catalog 答 {options,default_options,default_preset}
  当 permissionPresets.catalog
  那么 应答 {options,defaultOptions,defaultPreset}（dsh wire 键，options 行原样）

Scenario: 会话存在与缺失
  Test:
    Package: fr-web-api
    Filter: interaction_skills_list_forwards_with_model_invocable_and_maps_not_found
  层级: unit
  替身: 脚本化 Services 假
  假设 sessionId 在持久列表；另一 id 不在
  当 skills.list
  那么 前者经 1501 转发投影 [{name,description,whenToUse?,modelInvocable:false}]；后者 session/not-found

Scenario: 目录路由与索引路由
  Test:
    Package: fr-web-api
    Filter: interaction_file_references_directory_route_and_index_route
  层级: unit
  替身: 脚本化 Services 假（fs list-dir 脚本）
  假设 会话 cwd 下有 doc/ 目录（含 a.md）；裸词查询 "a"
  当 fileReferences.list{query:'doc/'} 与 {query:'a'}
  那么 前者列 doc/ 直接子项 {path,kind}；后者按索引打分返回 a.md（kind:'file'）

Scenario: 空查询与越界会话
  Test:
    Package: fr-web-api
    Filter: interaction_file_references_empty_query_and_cold_session
  层级: unit
  替身: 脚本化 Services 假
  假设 query 为空串；agentId 非 live 且无持久行
  当 fileReferences.list
  那么 前者答 []；后者 session/not-found

Rule: aggregation — 聚合归属与资源

Scenario: 命名空间隔离与未导出方法
  Test:
    Package: fr-web-api
    Filter: interaction_dispatch_leaves_other_namespaces_and_answers_unavailable
  层级: unit
  替身: 脚本化 Services 假
  假设 endpoint 为 session/list（非本组）；goals/bogus
  当 聚合派发
  那么 前者不认领（dispatch None）；后者 gateway/invocation-unavailable

Scenario: agentId 贡献 session 资源
  Test:
    Package: fr-web-api
    Filter: interaction_session_resource_reads_agent_id_field
  层级: unit
  替身: 纯函数探针
  假设 args 携带 agentId:'s1'
  当 session-resource reader
  那么 resources=[s1]（reader 扩展读 agentId）

Scenario: 描述符表逐方法齐备且 attachWait 为 stream
  Test:
    Package: fr-web-api
    Filter: interaction_descriptors_cover_every_method_with_modes
  层级: unit
  替身: 纯函数探针
  假设 六 namespace 十一方法
  当 读 descriptors
  那么 表覆盖全部方法；attachWait mode=stream 且 cancellation=true；其余 unary

## Questions

- [x] RESOLVED: Source trace: doc/appendix-web-v3.md §11.3/§12 W2/§8.6；dsh 检出 687f282e（commands :314/:360、goal :276-:646、user-questions :164/:215/timed-wait、permission-presets :292、skill-catalog :35、file-references :32、gateway rpcFailure :1499/resolveParameter :1045）
- [x] RESOLVED: 域错误直传（goals/userQuestions）为 1:1 内有意偏差（dsh 压 gateway/internal），已按裁决记录于 Decisions 与 PRD 19.2 口径
