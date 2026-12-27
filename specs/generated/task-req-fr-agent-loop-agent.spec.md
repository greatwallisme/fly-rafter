spec: task
name: "Agent 主循环插件"
tags: [requirements, generated-draft, agent-loop, core]
satisfies: [REQ-FR-AGENT-LOOP]
---

## Intent

fly-rafter 是字面全插件系统：agent 主循环不是宿主内置，而是 dougong 插件。宿主对循环零感知，循环与基础设施只经服务缝与事件解耦。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- fr-agent-loop MUST 是 dougong 插件：inject llm/tools/system-prompt/session-persistence，provide `agent` 服务（send/steer/inject/followup 入 inbox）；每会话一个循环 fiber，置于该会话 realm。
- 控制流 MUST 对齐 PRD 8.2 七步：输入入 inbox → turn()（append turn/start）→ preStep（inbox.claim → system-prompt.assemble → agent/pre-step waterfall → 拒绝或空输入直接收尾 turn）→ step（agent/request waterfall 提出 LlmCallConfig → llm.prepare_call → system prompt 提交 surface → append user/message → 按需 request/header、developer/message、request/context → deriveMessages 冻结请求 → 发起流）→ 流结算（error/aborted 时 append assistant/attempt + agent/request-error waterfall 决定重试或抛错；正常 append assistant/message；finish.kind == 'max-tokens' 粘滞结束 step）→ 工具执行（按 executionMode 分组）→ 收尾（step/end → agent/turn-stopping serial → turn/end；队列有 pending 开新 turn；llm.prepare_call 在无适配器时容忍中间件路由）。
- 每次请求 MUST 从会话日志 deriveMessages 投影并冻结，不经内存数组直传。
- step 抛错时 MUST 补齐缺失 tool/result（7.6 语义）；适配器级重试策略由 provider 插件经 provider_retry_policy 声明。
- 会话内热路径（agent/assistant-stream chunk）MUST 使用批量事件分发；分发开销基准测试 MUST 纳入 M1 验收。
- request/header 发布判定 MUST：首条 initial/resume；此后仅 canonical header 变化才 change（tool schema 用 JSON.stringify 顺序敏感比较）、仅序列边界才 series；工具增删 developer/message 仅 baseline 存在且名字集合有差，headerSeq 仅 additions 大于 0 时携带（dsh agent.ts:635-665、request-header.ts:21-52）。
- 缓存友好路由 MUST：capable 模型同世代提示词增量 in-history 追加；runtime-context 以 user 消息快照追加、完整当前值跟随保留历史之后（清空文案逐字 'Current runtime context: none. Earlier runtime-context snapshots no longer apply.'）；runtime-context 快照每个变更恰好 admitted 一次，重试 MUST NOT 重复注入；组装确定性保证 prompt 前缀逐字节稳定（dsh runtime-context.ts:14-16,96-119、agent.ts:425-440）。
- inbox 语义 MUST：claim 一次性取走全部 next-step、next-turn 至多 1 条；splice 规范化、message id 跨队列唯一、每次变更加 agent/inbox/spliced（dsh inbox.ts:109-114,198-243）。
- 长任务维持 MUST：每 turn 换新 AbortController 使旧信号闩失效；max-tokens 粘滞不得被 completed 降级；turn-stopping 仅 turnEnds 已设且 nextStep 空时派发；NO_ADAPTER 容忍中间件路由；缺 provider/model 配置 MUST 直接报错（dsh agent.ts:154-161,319-397,573-610）。
- attempt 结算 MUST 三分支：流 aborted 且中断内容非空白 → assistant/message 且 interrupted:true；error/aborted → assistant/attempt 并交 agent/request-error waterfall 裁决重试或抛错；正常 → assistant/message；user/message 仅 firstAttempt 落盘，重试 MUST NOT 重复注入（dsh agent.ts:425-441,464-545）。
- turn/step 状态机 MUST：相位 idle/maintenance/running；pre-step reject 置 turnEnds={blocked}；step0 无可领取输入 → turn reason completed 且不发起模型调用；turnEnds 已设后的空步静默收尾（dsh agent.ts:154-161,298-397）。
- fr-agent-loop 形态 MUST（2026-10-27 Q79-A 裁决，PRD 决策 46）：单实例为每会话维持一个循环线程跑自然阻塞控制流；入站五入口（send/steer/inject/followup/cancel）= 宿主 call() 快速入队 + condvar 唤醒即返；出站 = dougong v3 require（请求响应面）+ emit（事件面）；插件线程 teardown 返回前 join（v3 UB 纪律）；dsh「每会话一个循环插件 fiber」按 19.2 条 24 勘误为循环线程驱动体。
- LLM 流消费 MUST（2026-10-27 Q80-B/Q84-B2 裁决）：provider 侧 per-generation FIFO 缓冲 + 极小通知事件 {session_id, generation_id}（乱序/重复/丢失无害，丢失由下次通知或步边界兜底补偿）；循环线程非阻塞 require('llm','drain') 批量拉取（次序由 provider 缓冲保证，绕开 emit 次序无承诺契约）。
- 服务方法快路径不变量 MUST（全仓纪律，Q79-A/Q84-B2 推论）：服务方法 = 内存操作级快路径，慢工作（网络流/长 I/O）= 插件自有 worker 线程 + 通知/拉取；on_event 处理器内禁止 require、禁止阻塞（只入信箱/置唤醒标志）；whenIdle 跨 ABI 重建 = agent/status 事件 + 查询型 require（禁止阻塞等 idle 的 require）；initiator 因果归因 = 载荷显式携带（dsh AsyncLocalStorage 面结构性消失，行为等价；PRD 决策 46）。
- 切片边界（2026-10-27 Q81-A/Q83-A 裁决）：本切片循环侧建 tools/system-prompt 消费端封装（fr-wire 编解码 + 类型），以测试桩驱动全控制流；真 crate 随 Phase 14/15 装配对接；fr-system-prompt 含 scripts/extract-prompts 抽取脚本为切片 8。
- 生命周期臂 MUST（2026-11-04 18b Q2A 裁决）：`'agent'` 服务增 METHOD_CREATE=10 / METHOD_RESUME=11 / METHOD_LIVE=12（no-create 存活探测）。create = 会话创建（session-persistence METHOD_SESSION_CREATE）+ 立即 METHOD_SESSION_FLUSH 物化持久日志（跨 realm/根侧冷读在 create 返回前可见）+ 驱动线程 spawn（决策 46 形态；dsh agents.create 行为 1:1）；resume = 持久层 resume/restore（方法带 6/7）组合 + 驱动构造 + setup 发布（dsh agents.resume→resumeWith 行为 1:1，agent-loop/index.ts:843-935）；wire 方法号 fr 自有（dsh 为进程内函数调用无 wire 层）；STATUS 按需建邮箱语义不变，探测臂禁建箱（dsh agents.get 存活判定 index.ts:266-276 的 fr 等价面）。Allowed += crates/fr-wire/src/services.rs（跨插件契约常量单文件，Q61A 判例同形）。
- `agent/error` 事件面 MUST（2026-11-04 18b Q4B 裁决）：驱动边界失败 containment 处 emit `agent/error` `{sessionId, turn, step, error, seq}`（dsh agent.ts:244-249 throwError 1:1：running 相位取 turn/step，否则 lastTurn/0；seq = 失败时会话 seq，即消费方 atOffset）；失败保留至消费方由其后终结事件治愈（dsh headless index.ts:365-372 治愈契约的发射半）。
- 生命周期路由投影 MUST（2026-11-04 18b Q9A 裁决）：CREATE/RESUME 载荷增可选 `reasoningEffort`/`maxTokens`（dsh agentOptions 四字段 1:1 投影，request seed 双消费 dsh agent.ts:581-582；`maxTokens` 按 assertAgentOptions 校验正安全整数、文案逐字 'agent maxTokens must be a positive safe integer'）；CREATE/RESUME 回 `{sessionId}`（会话句柄面）。
- provider 重试执行 MUST（2026-11-05 18c Q1A 裁决；决策 47-2A 引：独立 fr-llm-retry 插件，dsh llm-retry/src/index.ts 259 行 1:1）：经内核 waterfall 监听 `agent/request-error`（descriptor listen+CPS 续延，STATUS_DEFERRED 拉 next 续延→on_next 收下游结果）；两段载体=监听器即决即返（`llm/retry` 先持久 1:1 dsh backoff 先行 append；链值 fr 自有扩展 `{"kind":"retry","delayMs":N}`）→驱动做可取消 park 等待（deadline|cancel 命令|shutdown 三源唤醒，其余命令留队）→中止=丢弃决策（`llm/retry` 留存、无 `llm/retry-started`=dsh 逐字节同）→到期=驱动补 append `llm/retry-started` `{retryId,turn,step,retry}`→重试 step。durable 面零偏差、取消即时。门语义 1:1：policy 缺/码不可重试/normal 超限=放行下游（恒等回包=untouched→in-process 兜底）；always=先审下游再无帽退避（下游 warn `'llm-retry: provider "X" always policy ignored a downstream recovery failure: %o'`）；providerRetryAfterMs 有限>0 直用（超 maxDelayMs：normal 放行/always 本地退避）；localDelay 指数+对称抖动（fr-llm local_delay 单源）。Allowed += crates/fr-llm-retry/**。
- 重试状态与事件权 MUST（2026-11-05 18c 裁决）：llmRetry=fr-llm-retry 自持 (session,turn,step,provider,policyKey) 键控表（fr-compaction 自持会话表判例；dsh sessionProjections 通用投影服务不建——消费方到场纪律），首见会话冷读折叠重建（`llm/retry` 事件数据自带 turn/step/provider/policyKey/retry/retryId 全字段=精确 dsh fold 语义含重启恢复；同 (retry,retryId) 幂等守卫 1:1）；事件类型所有权=激活期 persistence DECLARE_EVENT_TYPES 声明 `llm/retry`+`llm/retry-started`（Q34A 通道）；retryId=uuid v4（dsh RetryId 品牌串，同链复用）。
- fiber_realm 落地 MUST（2026-11-06 18e 裁决，决策 47-1A 兑现）：fr-agent-loop 单工件双角色——加载激活为父（全局 `agent` 面：CREATE/RESUME/LIVE + 会话方法按 sessionId→(realm,child) 注册表 realm_require 原号路由）；CREATE/RESUME 臂经插件自有线程（scope spawn+join，realm-partner 判例安全条件成文：join 窗内子只触全局服务、永不 require 父 `agent`）realm_spawn 自身工件入新 realm（realm=0 取 fresh）；工件路径=镜像宿主解析器（FR_PLUGIN_PATH 各目录→exe 目录→exe 父目录找 libfr_agent_loop.so，缺席 fail-closed 拒）；spawn 后 realm_require 子 METHOD_REALM_ADOPT=13（载荷 {"role":"child"}）握手，角色采用制：Undefined 首 CREATE/RESUME→Parent、首 ADOPT→Child；未采用/父收到会话方法按 realm 查表，未注册会话拒 `agent "X" is not registered`；REALM_ADOPT 在已采用角色上拒绝（二次握手/父激活）；子在其 realm 内以本地臂服务路由进的 CREATE/RESUME（持久层+驱动 attach 不变）；子 CREATE/RESUME 失败 realm_retire 不留残（child 句柄注册表内持）；会话方法在子=今日本地快路径（wire 号与语义不变）；descriptor 共享监听，父壳幻影邮箱可忽略（每 session id 一个，teardown 随 state 释放）；teardown 内核级联处置子（子=父 fiber effect），子 teardown=广播+join 子驱动线程。循环实现仍仅在 fr-agent-loop dylib 工件，宿主零循环逻辑。wire 常量双源同增（fr-wire services.rs agent 面+agent_service.rs+互钉测试）。Allowed 不变（crates/fr-agent-loop/** 与 fr-wire/src/services.rs 已含）。
- header 判定对齐 MUST（2026-11-06 18f Q1A 归属核对）：`log_request_header` 的 change 判定与 `tools_changed` 两处比较切换为 dsh `headerEquals` 语义（fr-session `header_equals`：tool schema JSON.stringify 键序敏感、config 四控制字段、absent≡empty）；请求 header 判定三态（initial/resume/change/series）与工具 schema 仅顺序不同=change 由 driver 测试钉住。Allowed += crates/fr-session/**（header_equals 消费面）。
- skills 预步生产接线 MUST（2026-11-09 22h 用户裁选项1）：fr-agent-loop descriptor inject 增 `skills`（子 realm 驱动直接消费，避免 grant 只授权父激活的缺陷）；反向消费者 fr-tools-builtin / fr-working-directory / fr-approval 的 `agent` 声明 inject 移除，fr-shell 的无用 `agent` inject 移除；fr-agent-loop setup 以 D31 grant 把 `agent` 授予 builtin-tools / working-directory / approval。`production_deps.skills` 改为 `Some(SkillsClient)`，走 `require("skills", METHOD_PRE_STEP=1500)`；预步时点（waterfall 后、instructions 前，仅 Enter）与失败语义（step 边界失败，不静默）不变。Allowed += crates/fr-tools-builtin/src/plugin_shell.rs、crates/fr-working-directory/src/plugin_shell.rs、crates/fr-approval/src/plugin_shell.rs、crates/fr-shell/src/plugin_shell.rs、crates/fr/tests/skills_wiring.rs。
- 投影注册接线 MUST（2026-11-12 用户裁载体 A+inbox 同片；dsh agent-loop/index.ts:378-380 同位注册 1:1）：fr-agent-loop descriptor inject 含 `session-projections` 与 `session-folds`（纯端点激活在场约束）；setup 注册 `turnBoundary`（stateVersion 2，fold 端点 {service:"session-folds",method:1}，折叠语义=turn_boundary.rs 既有纯函数）与 `inbox`（stateVersion 1，fold 端点 {service:"session-folds",method:2}、view {service:"session-folds",method:4}，重建 next-turn/next-step 待领输入，无效 splice 历史报 dsh 逐字 'invalid persisted inbox splice at session seq N'）与 `modelSelection`（fold {service:"session-folds",method:3}、view method 5，2026-12-24 补遗）；relay 不再获授权调用 `agent` 本激活（避免 relay 持锁折叠等待生命周期锁跨线程 join），`session-folds` 激活 grant session-projections←session-folds（2026-12-24）；旧 `agent` METHOD_FOLD=16/METHOD_FOLD_INBOX=17 仅保留 owner 侧服务面与测试入口；fold wire 契约=请求 {header,inheritedEventCount,events,seed,fromSeq}→应答 {state}（relay 判例面）；seed+fromSeq 尾折语义=全量折叠同态；driver 构造期本地 fold 保留（免 agent↔relay 互读环，两路折叠同一纯函数无分歧面）。真装配链验证=tui 冒烟 /plan 探点（plan-mode SET 经 STATE_OF→冷读→FOLD 全链）。Allowed += scripts/tui-smoke.sh、crates/fr/tests/tui_smoke.rs。
- agents 配置启动 MUST（2026-11-13 36e 用户五裁 Q1b/Q2a/Q3a/Q4a；dsh agent-loop/src/index.ts:226-466 1:1）：fr-agent-loop rail 增 `agents` 行（默认 []；entry 唯 `id` 必填，可选 `session-id`/`provider`/`model`/`reasoning-effort`/`max-tokens`/`cwd`/`resume-session-id`；自有键 kebab-case、wire 键原拼写）与 `configured-agent-identities` 宿主注入键（Q1b launcher 身份机制 fr 等价物：宿主组合层注入、patch 文件不设，applyLauncherIdentities 语义=按 config id 整体替换两身份键、未命中不动）；setup 消费 config 并起插件自有启动线程（Q2a，fr-headless runner 线程判例同形）驱动三臂——无 resume-session-id 按 session-id 或生成 `${id}-session-${uuid}` 直建；有 session-id 先恢复、仅持久化 NotFound 回落同 id 直建（dsh SessionPersistenceNotFoundError 同型判定），其余错误响亮包容；有 resume-session-id 恢复该持久会话。装载期互斥+重复身份逐字拒绝先于一切启动（dsh 构造器同序）。失败包容=stderr 警告+`agent-loop/config-start-failed` 事件 {sessionId,error}（Q3a：fr-wire 事件词汇增名逐字、Outbound::emit 面，无消费者同 dsh；teardown 后抑制）。exact 身份 drain-wait 全量 1:1（Q4a：听 agent/disposed+session/disposed 释放后继续）。启动线程随 teardown join（v3 UB 纪律）。dsh FactoryOwnership 的 startupTasks/liveAgents 全等语义由启动线程 join+会话 realm 级联处置承载。Allowed += crates/fr-schema/**（事件常量落 fr-wire/src/services.rs events 模块=已 Allowed，实现期勘误）。
- 活选路由 MUST（2026-12-27 用户裁「按 dsh 语义结构性修复、不打补丁、控制耦合」；dsh agent-loop/src/agent.ts:564-610 与 core/agent/src/model-selection.ts:81-134）：每步 pre-step 以 `SessionMailbox::effective_options`（turn 内 followup pin 优先，否则 `SET_OPTIONS` 的 declared）快照进 `TurnState::assembled_options`（dsh `selection.assembled`），本步全部 attempt 的请求 seed 复用该快照，`SET_OPTIONS` 中途落地从下一步生效；seed 为纯函数 `driver/request.rs::request_seed`（dsh `prepareRequest` 组合 `installModelSelection` 的 `agent/request` override——fr 无插件监听 `agent/request`，故在同一缝内联而非另起监听插件）：首请求取生效路由/effort（选集 effort ?? 同路由 logged 显式 effort，adapter 默认 effort 不算会话选择）/maxTokens，后续请求以 `requestProposal(logged header)` 为基线叠加生效路由，effort 三分（有选集=pick 所声明、无选集=logged 选集）——`/model`、ACP `session/set_config_option`、followup selection 的切换 MUST 到达下一请求并以 `request/header change` 落盘，旧 pick 的 effort 不随任何 pick 存活（同路由重选、provider-default 同口径），未声明路由保留 logged 路由（中间件路由容忍）；请求路由统一经 `model_selection::effective_route`（声明半边优先、未声明半边回落 logged header，dsh `selection.current = picked ?? loggedHeader.config`）并同供 seed 的 effort 比较与 pre-step notice 判定——未声明选集保留 logged 路由与其显式 effort，半声明选集只改其声明的半边（路由已变则旧 effort 不继承，notice 同样追加）；`SET_OPTIONS` 按 dsh pick 整体替换：effort 严格等于 pick 所声明的（不带 effort = provider 默认），使 Change header 与落盘的 `model/selection {provider,model}` 匹配退休 pending；`resume` 命名路由但不带 effort 时沿用 logged header 对该路由的显式 effort（dsh resume 的 options 不是 pick），不带路由的 resume 从首请求起继续 logged 路由与 effort，带与 logged 不同路由的 resume 按命名路由从首请求生效并追加 notice（2026-12-27 用户裁定：保留 fr 语义，有意不对齐 dsh 的 resume-options-非-pick），空串 provider/model 在 `set_options` 边界按字段名拒绝；缓存 header 快照被失败步骤取走未还时 `ensure_persisted_header` MUST 重读会话而非让后续 turn 持续报「logged header 缺席」；`agent STATUS` 路由字段与实际请求一致（修复前 seed 一直沿用上次 header，切换只到达 status/投影面）。路由切换时 pre-step MUST 在已接纳批次尾追加 dsh `modelSwitchNotice`（`[model changed: assistant turns above this point were generated by X; the session continues with Y]`，user 角色、source `{kind:'model-selection', form:'notice', summary}` 经 merge-extensible 回落，以 `user/message` 落盘但不计入 prompt 历史/user-admitted；比较基线为最近 `request/header`，header 落盘前失败则下一请求重复）；空批次（step 1 空或被清空的 continuation）MUST NOT 因 notice 变成请求。TUI 以既有 Context 卡（label=model-selection）渲染该消息，web 芯片读 `modelSelection.next`，两者均无需改动。Allowed += crates/fr-agent-loop/src/driver/tests_request_seed.rs。

## Boundaries

### Allowed Changes
- crates/fr-agent-loop/**
- crates/fr-wire/src/services.rs（跨插件契约常量单文件，Q61A 判例同形）
- crates/fr-llm-retry/**
- crates/fr-session/**（2026-11-06 18f Q1A：headerEquals 语义消费面）
- crates/fr-tools-builtin/src/plugin_shell.rs（2026-11-09 22h：移除 agent inject，agent-loop grant 反向授予）
- crates/fr-working-directory/src/plugin_shell.rs（移除 agent inject）
- crates/fr-approval/src/plugin_shell.rs（移除 agent inject）
- crates/fr-shell/src/plugin_shell.rs（移除无用 agent inject）
- crates/fr/tests/skills_wiring.rs（真实装配预步 e2e）
- scripts/tui-smoke.sh（2026-11-12 投影注册真装配链 /plan 探点）
- crates/fr/tests/tui_smoke.rs（同上适配）
- crates/fr-schema/**（2026-11-13 36e：agents rail 行与 configured-agent-identities 宿主注入键）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: agent 服务四入口入 inbox
  Test: four_entries_queue_inputs_with_their_targets
  假设 会话循环运行中
  当 调用 agent 服务的 send、steer、inject 或 followup 时
  那么 输入进入 inbox 并唤醒 driver

Scenario: 每会话循环 fiber 置于会话 realm
  Test: create_spawns_the_driver_in_its_own_realm
  假设 新会话启动
  当 CREATE 经父激活到达
  那么 realm_spawn 在新 realm 建立子激活并以 METHOD_REALM_ADOPT 握手采用，循环驱动运行于该会话 realm，循环实现仅存在于 fr-agent-loop dylib 工件，宿主代码不含循环实现

Scenario: 会话方法按会话 realm 路由
  Test: parent_routes_session_calls_into_the_realm
  假设 父激活已建立某会话的 realm
  当 send/steer/inject/followup/cancel/status/maintenance 到达父激活
  那么 按 sessionId 查注册表 realm_require 原方法号入 realm；未注册会话拒 `agent "X" is not registered` 且不建邮箱

Scenario: 未采用角色失败关闭
  Test: unadopted_activation_refuses_session_calls
  假设 激活尚未采用任何角色
  当 会话方法到达
  那么 拒绝且不建邮箱；首个 CREATE/RESUME 采用 Parent，首个 ADOPT 采用 Child，REALM_ADOPT 在已采用角色上拒绝

Scenario: 子创建失败清理子激活
  Test: failed_child_create_retires_the_child
  假设 realm_spawn 成功而子 CREATE 失败
  当 父激活结算失败
  那么 realm_retire 处置该子激活且不留 realm 残项，错误原样上抛

Scenario: 完整 turn 无工具调用
  Test: full_turn_commits_the_boundary_shape
  假设 headless 任务提交后模型返回纯文本
  当 turn 结束时
  那么 会话日志含 turn/start、step/start、user/message、assistant/message、step/end、turn/end 且 reason 为 completed

Scenario: 含工具调用的 turn
  Test: tool_round_settles_calls_and_completes_the_turn
  假设 模型请求调用 bash 工具
  当 工具结果回填后继续下一 step
  那么 会话日志含模型序的 tool/call 与 tool/result，且无更多 tool-call 时 turn 为 completed

Scenario: max-tokens 粘滞结束
  Test: max_tokens_finish_sticks_the_turn_reason
  假设 流结算 finish kind 为 max-tokens
  当 结算完成时
  那么 step 粘滞结束且 turn reason 为 max-tokens

Scenario: steer 输入排队开新 turn
  Test: steer_during_a_turn_feeds_the_next_step
  当 turn 进行中调用 steer 时
  那么 输入入 inbox，当前 turn 正常收尾后开启下一 turn

Scenario: 冻结请求拒绝内存改动
  Test: derive_messages_skips_empty_and_log_only_and_caches_tail_growth
  假设 deriveMessages 已产出冻结请求
  当 尝试在内存中修改请求内容时
  那么 修改被拒绝，请求仍与日志投影一致

Scenario: step 抛错补齐缺失 tool/result
  Test: tool_abort_records_synthetic_results_for_unstarted_calls
  假设 step 抛错时存在未结算的工具调用
  当 失败恢复运行时
  那么 缺失的 tool/result 被补齐且重放合法

Scenario: provider 重试策略生效
  Test: provider_retry_retries_within_the_policy_and_throws_past_the_limit
  假设 provider 插件声明了 provider_retry_policy 且独立 fr-llm-retry 插件监听 agent/request-error
  当 流错误发生时
  那么 按策略重试（llm/retry 先持久、等待后 llm/retry-started、step 内重试），超限后向循环抛错

Scenario: 重试等待被取消中断
  Test: cancel_during_the_retry_wait_skips_retry_started_and_aborts
  假设 一次失败的 attempt 获得带延迟的重试决策且 llm/retry 已持久
  当 等待期间取消到达
  那么 决策被丢弃、不落 llm/retry-started、attempt 走中止结算路径（dsh backoff 可取消等待逐字节同）

Scenario: assistant-stream 批量分发基准
  Test: stream_dispatch_meets_the_m1_benchmark_floor
  假设 会话内 assistant-stream chunk 高频到达
  当 运行 M1 验收的分发开销基准时
  那么 chunk 经批量分发送达监听者且基准达标

Scenario: pre-step 拒绝或空输入收尾 turn
  Test: pre_step_reject_ends_the_turn_blocked
  假设 agent/pre-step waterfall 拒绝输入或 inbox 无可领取输入
  当 preStep 结算时
  那么 不发起请求，turn 直接收尾并 append turn/end

Scenario: turn 收尾前派发 turn-stopping
  Test: turn_stopping_dispatches_before_the_end_event
  假设 turn 即将正常结束
  当 收尾时
  那么 先以 serial 语义派发 agent/turn-stopping，再 append turn/end

Scenario: 无适配器时中间件路由容忍
  Test: no_adapter_prepare_call_falls_back_to_the_proposal
  假设 agent/request waterfall 提出的配置无绑定适配器
  当 调用 prepare_call 时
  那么 容忍中间件路由不报错，由后续件决定行为

Scenario: 多输入按入队顺序 claim
  Test: claim_takes_the_step_batch_then_one_turn_message
  假设 inbox 中排队多个输入
  当 preStep claim 时
  那么 按入队顺序消费

Scenario: incapable 模型走归一化路由
  Test: normalization_empties_tail_and_rewrites_head
  假设 当前模型不支持提示词缓存增量
  当 提交 system prompt surface 时
  那么 走归一化路由整段重写首节点

Scenario: header reason 判定
  Test: header_reason_tracks_initial_change_and_series
  假设 会话经历新建、工具集变更、仅序列推进三种情形
  当 发布 request/header 时
  那么 reason 分别为 initial、change、series；工具 schema 仅顺序不同的相等比较按顺序敏感判定

Scenario: 运行中切换的模型路由到达下一请求
  Test: a_live_selection_switch_routes_the_next_request
  假设 实例已记录首个 request/header，期间 agent SET_OPTIONS 更新了 provider/model/effort
  当 组装下一请求时
  那么 prepare_call 收到新路由与新 effort，request/header 以 change 记录新路由；未切换的连续请求仍不重复 header

Scenario: 请求 seed 的路由与 effort 规则
  Test: a_later_request_overlays_the_switched_route_on_the_logged_header
  假设 实例已记录 header 且选集切换路由/effort
  当 计算 seed
  那么 首请求取生效路由/effort（选集 effort ?? 同路由 logged 显式 effort）与 maxTokens；后续请求以 logged header（去 adapter 默认值）为基线叠加生效路由，effort 严格等于 pick 所声明的（同路由不带 effort 的重选即 provider 默认，logged effort 不经 header 回流），无选集时为 logged 选集（路由+显式 effort），未声明/半声明路由保留 logged 路由

Scenario: followup selection 只钉住其 turn
  Test: a_pinned_selection_routes_its_turn_then_releases
  假设 followup 携带 selection 入队
  当 该消息被 claim 开启 turn
  那么 本 turn 的请求走 pinned 路由，turn 结束后下一 turn 回落到 declared 路由

Scenario: 路由切换向模型追加 model changed 提示
  Test: a_switched_route_appends_the_model_changed_notice
  假设 本步生效路由与最近 request/header 的路由不同且本步确有已接纳输入
  当 pre-step 裁决 Enter 后
  那么 批尾追加 `[model changed: …]` user 角色消息（source kind model-selection、form notice）并以 user/message 落盘；未切换路由的请求无此消息；step 1 空批次或被清空的 continuation 不因提示变成请求

Scenario: 改路由而不带 effort 的切换不继承旧 effort
  Test: a_route_switch_without_an_effort_drops_the_previous_effort
  假设 declared 路由 p/m 带显式 effort，用户以只含 provider/model 的 SET_OPTIONS（/model、web selectModel）切换到 q/n
  当 组装下一请求时
  那么 prepare_call 收到 (q, n) 且无 effort，request/header change 不带 effort，使落盘的 model/selection {q,n} 能与之匹配退休 pending

Scenario: 同路由不带 effort 的重选即 provider 默认
  Test: a_same_route_repick_without_an_effort_clears_it
  假设 declared 路由 p/m 带显式 effort 且首个 header 已落盘，用户以同路由不带 effort 的 SET_OPTIONS 重选（ACP provider-default、/model 重选同模型并跳过 effort 选择器）
  当 组装下一请求与再下一请求时
  那么 prepare_call 两次都不带 effort，request/header change 记录 effort 的移除；被移除的 effort 不经 header 回流

Scenario: 选集的 pick 规则
  Test: apply_selection_follows_the_dsh_pick_rule
  假设 declared 为 {p,m,effort high}
  当 依次应用只带 effort、同路由不带 effort、改路由带 effort、只带 provider 半边且不带 effort 的 SET_OPTIONS
  那么 分别为安装 effort、清空 effort（provider 默认）、安装新 effort、保留另一路由半边且清空 effort；其余声明字段（maxTokens）不变，查询路由事实跟随

Scenario: resume 续上会话上次显式运行的 effort
  Test: resume_continues_the_logged_explicit_effort
  假设 持久会话的最近 request/header 为 {p,m,effort high}（或 adapter 默认 effort、或另一路由的 effort），resume 载荷命名路由 p/m 但不带 effort
  当 RESUME 臂装配 driver
  那么 declared effort 为同路由的显式 high；adapter 默认 effort 与另一路由的 effort 都不续上（dsh resume 的 options 不是 pick，`selection.current = picked ?? loggedHeader.config`）

Scenario: 不带路由的 resume 继续会话停下的地方
  Test: a_resumed_instance_without_a_route_continues_the_logged_selection
  假设 会话最近 request/header 为 {p,m,effort high}，resume 载荷不带 provider/model
  当 组装首请求与下一请求时
  那么 两次 prepare_call 都收到 (p, m, high)，首 header 以 resume 记录且不追加 `[model changed]`（路由未变）；dsh 同形，而不再每 turn 报「has no provider/model」

Scenario: 带不同路由的 resume 按命名路由生效
  Test: a_resume_naming_another_route_runs_it
  假设 会话最近 request/header 为 {p,m,effort high}，resume 载荷命名另一路由 q/n 且不带 effort
  当 组装首请求并做 pre-step 判定
  那么 prepare_call 收到 (q, n) 且无 effort（旧路由的 effort 不继承），pre-step 追加 `[model changed: p/m → q/n]`——fr 尊重显式路由（2026-12-27 用户裁定），dsh 会无视 resume 路由回到 logged 路由

Scenario: 空串路由半边在边界拒绝
  Test: set_options_refuses_an_empty_route_half
  假设 SET_OPTIONS 的 provider 或 model 为空串
  当 调用 set-options 面
  那么按字段名拒绝（set-options: <field> must not be empty），不改任何声明字段与查询路由事实

Scenario: 失败步骤取走未还的 header 快照在下一 turn 重读
  Test: a_lost_header_snapshot_is_reread_on_the_next_turn
  假设 build_request 取走缓存 header 后 request/header 提交被拒，turn 以 error 结束
  当 下一 turn 的 pre-step 读取快照时
  那么 ensure_persisted_header 重读会话取回已落盘 header，该 turn 正常完成并记录切换后的 header，而不是每个 turn 都报「logged header 缺席」

Scenario: 半声明选集的生效路由
  Test: a_half_declared_route_changes_exactly_that_half
  假设 实例已记录 header {a,x,effort high}，选集只声明 provider（或只声明 model）
  当 计算 seed
  那么 未声明的半边回落 logged header、声明的半边替换；因路由已变旧 effort 不继承

Scenario: 生效路由的半边回落规则
  Test: effective_route_prefers_the_declared_half
  假设 logged header 为 p/m
  当 选集声明双半边、全不声明或只声明一半
  那么 生效路由分别为选集、logged 路由、声明半边+logged 另一半；无 header 时未声明半边为空

Scenario: 切换通知按生效路由判定
  Test: route_change_notice_follows_the_effective_route
  假设 logged header 为 p/m
  当 选集全切换、只换 provider、同路由或全不声明，且 seed 是否回落 header 分别为真或假
  那么 全切换与半切换（seed 回落时）追加 notice 且 summary 为 p/m → q/n 或 p/m → q/m；同路由、全不声明、首请求的半声明不追加

Scenario: 策略变化不打破前缀
  Test: capable_series_appends_changed_text
  假设 会话中途审批策略变化
  当 构造下一请求时
  那么 历史前缀逐字节不变，新 runtime-context 快照追加在保留历史之后

Scenario: claim 队列语义
  Test: claim_takes_the_step_batch_then_one_turn_message
  假设 inbox 中有两条 next-step 与一条 next-turn 输入
  当 preStep claim 时
  那么 next-step 全部取走、next-turn 至多取一条，且变更产生 inbox/spliced 事件

Scenario: 新 turn 旧信号失效
  Test: waking_input_after_abort_starts_the_next_turn
  假设 上一 turn 的 AbortController 已触发
  当 开启新 turn 时
  那么 换新 controller，旧信号上的闩不再影响新 turn

Scenario: 中断保留部分内容
  Test: cancel_mid_stream_settles_the_interrupted_prefix
  假设 流 aborted 时已积累非空白文本与 reasoning 内容
  当 结算该 attempt 时
  那么 追加 assistant/message 且 interrupted:true，中断内容进入历史

Scenario: 重试不重复 user/message
  Test: retry_ruling_keeps_one_user_message
  假设 首次 attempt 失败进入重试
  当 第二次 attempt 发起请求时
  那么 user/message 仅存在 firstAttempt 的一条，未重复注入

Scenario: 错误 attempt 走 waterfall 裁决
  Test: error_attempt_settles_and_reports_the_failure
  假设 流以 error 结束
  当 结算时
  那么 追加 assistant/attempt 并交 agent/request-error waterfall 裁决，默认不重试则抛错

Scenario: step0 空输入不花模型调用
  Test: step0_empty_turn_completes_without_model_calls
  假设 turn 开启后 preStep 无可领取输入
  当 step0 结算时
  那么 turn reason 为 completed 且未发起任何模型请求

Scenario: pre-step reject 置 blocked
  Test: pre_step_reject_ends_the_turn_blocked
  假设 agent/pre-step waterfall 以 reject 裁决
  当 结算时
  那么 turnEnds 置为 blocked 并收尾 turn

Scenario: 维护相位不接受新步
  Test: maintenance_refuses_active_work_and_replays_a_latched_wake
  假设 循环处于 maintenance 相位
  当 请求发起新 step 时
  那么 该请求不被执行，循环仅在恢复 running 后继续

Scenario: runtime-context 恰好 admitted 一次
  Test: observe_follows_events
  假设 某步因流错误重试
  当 重试请求组装时
  那么 本步已注入的 runtime-context 快照不重复出现

Scenario: create 臂建会话并 spawn 驱动
  Test: create_arm_spawns_a_session_driver
  假设 组合内 session-persistence 与 fr-agent-loop 均已激活
  当 以 `{sessionId, cwd, provider?, model?, reasoningEffort?, maxTokens?}` 调用 agent 服务 METHOD_CREATE 时
  那么 持久层创建该会话并立即 flush 使其可冷读、驱动线程 spawn 并回含会话句柄面

Scenario: resume 臂接续持久化会话
  Test: resume_arm_adopts_the_persisted_session
  假设 存在一个已持久化会话
  当 以该 id 调用 METHOD_RESUME 时
  那么 持久层 resume/restore 组合后驱动构造并发布 setup，会话历史可续

Scenario: live 探测不建邮箱
  Test: live_probe_reports_without_creating_mailboxes
  假设 进程内无该会话驱动
  当 以该 id 调用 METHOD_LIVE 时
  那么 回报非存活且会话邮箱表不新增条目

Scenario: 驱动边界失败发 agent/error
  Test: driver_boundary_failure_emits_agent_error
  假设 turn 循环内错误逸出到驱动边界
  当 containment 记录失败时
  那么 emit `agent/error` 载荷含 sessionId、turn、step、error、seq，running 相位取当前 turn/step、否则 lastTurn/0

### Rule: skills-production-wiring — skills 预步生产消费（2026-11-09 22h 用户裁选项1）

Scenario: 生产驱动携带 skills 预步
  Test: production_driver_carries_the_skills_pre_step
  假设 以 production_deps 构造 LoopDriver
  当 检查 skills 字段时
  那么 skills 为 Some(SkillsClient)，其 require 目标为服务 skills、方法号 1500

Scenario: grant 破除声明环
  Test: skills_grant_breaks_the_declaration_cycle
  假设 fr-agent-loop 与 fr-tools-builtin 同时装配，agent-loop descriptor 含 skills，反向消费者经 agent-loop 的 grant
  当 boot 完成时
  那么 装配无 declaration cycle，agent-loop 可 require skills，反向 agent 消费者可 require agent

Scenario: 技能目录到达首个请求
  Test: skill_catalog_reaches_the_first_request
  假设 真实装配含一个项目 .fly-rafter/skills 技能，用户发起 turn
  当 预步运行并冻结首个请求时
  那么 request messages 含 available_skills system-reminder 且技能名出现

Scenario: 预步失败使 step 失败
  Test: skills_transform_failure_fails_the_step_boundary
  假设 skills 服务返回错误
  当 预步运行时
  那么 step 边界失败并保留 skills service call failed 诊断，不静默跳过

### Rule: mailbox-wake — 入队唤醒（2026-11-17 doc/review M08 P1-2）

命令由 driver 线程消费，因此任何命令在 driver 停驻 `wait_idle` 期间入队都必须唤醒该等待，
否则命令永不消费：`status` 一直把队列折成 `running`，headless 的完成栅栏永不解除，运行挂到超时。
不唤醒型注入（dsh `inject`）仍然只是「唤醒但不开启 turn」——driver 经 `apply_commands` 把消息
拼进 inbox 后重新停驻，与 dsh「inject 从不发起 driver activity」的契约一致。

Scenario: 不唤醒型注入唤醒已停驻的 driver
  Test: a_non_waking_injection_wakes_a_parked_driver
  假设 driver 线程已停驻在 `wait_idle`
  当 以 `wakeup: false` 入队一条注入消息时
  那么 该线程被唤醒、命令留在队列供 `apply_commands` 消费，且唤醒本身不开启 turn

### Rule: fallible-seams — 读/结算面错误通道（2026-11-17 doc/review M08 P1-3）

dsh 的 `session.get()`/`session.append()` 同步抛出，由 `kick()` 的 `try/catch` 在 driver 边界
contained 成 `turn/end { reason: error }`：会话存活、错误可见、下一次 send 仍能工作。fr 把同一
失败面翻成 driver 线程 panic，把「服务暂时不可用」升级成「会话永久死亡」——mailbox 还在、
`status` 仍回答、后续 send 只入队永不执行。正确形状是 trait 方法返回 `Result`，driver 把错误
映射为 `DriverError` 并走既有 step/turn 错误臂（`agent/error` + `turn/end { reason: error }`）。

Scenario: 会话读失败只结束一个 turn 且会话存活
  Test: a_session_read_failure_ends_the_turn_and_keeps_the_session_alive
  假设 driver 运行中且会话读面对下一次读返回传输失败
  当 turn 到达该读时
  那么 该 turn 以 `turn/end { reason: error }` 收尾并发出携带该失败的 `agent/error`，driver 线程不死，紧随其后的下一 turn 正常完成

Scenario: 工具结算拉取失败只结束一个 turn 且会话存活
  Test: a_settle_pull_failure_ends_the_turn_and_keeps_the_session_alive
  假设 一次工具轮次进行中且工具面的下一次结算拉取返回失败
  当 driver 拉取结算时
  那么 该 turn 以 `turn/end { reason: error }` 收尾并携带该失败文本，driver 线程不死，紧随其后的下一 turn 正常完成

### Rule: projection-registration — turnBoundary/inbox 投影注册（2026-11-12 用户裁载体 A+inbox 同片）

Scenario: 激活期注册两投影指向纯折叠激活
  Test: setup_registers_turn_boundary_and_inbox_with_fold_grant
  假设 以 fake vtable 驱动真实 setup
  当 激活完成时
  那么 require 面出现 turnBoundary(v2) 与 inbox(v1) 两条 REGISTER 且分别带 fold:{service:"session-folds",method:1} 与 fold:{service:"session-folds",method:2}（inbox view method:4），grant 面不含 session-projections←agent

Scenario: turnBoundary FOLD 冷读折叠
  Test: fold_endpoint_folds_the_cold_log_rows
  假设 relay 携冷读日志行调 session-folds#1（turnBoundary fold，底层同 agent#FOLD 纯函数）
  当 折叠含 turn/start、turn/end、step/start、step/end 的行集时
  那么 应答 {state} 且 openTurnStartSeq/lastStepBoundary/lastTurn 与本地 fold 同态；seed+fromSeq 尾折与全量折叠同态

Scenario: inbox FOLD 重建待领输入
  Test: fold_endpoint_reconstructs_pending_inbox_input
  假设 relay 携日志行调 session-folds#2（inbox fold，底层同 agent#FOLD_INBOX 纯函数），行含 agent/inbox/spliced 事件
  当 折叠时
  那么 应答状态以 next-turn/next-step 两队列重建待领输入；无效 splice 历史拒绝并报 invalid persisted inbox splice at session seq N

Scenario: 真装配链 /plan 开启成功
  Test: tmux_smoke_covers_approvals_questions_holdback_and_exit
  假设 tui bundle 真装配且脚本端点在案
  当 提交 /plan 时
  那么 plan-mode SET 经 STATE_OF→冷读→FOLD 全链回 "Plan mode on. Use /plan off to leave." 且输入行清空

Scenario: 配置 agent 无 session-id 直建新会话
  Test: configured_startup_drives_the_create_arm_over_the_realm
  假设 fr-agent-loop 已装配且 agents 行含一条无 session-id 的 entry
  当 插件启动完成
  那么 以 `${id}-session-${uuid}` 形态的新 id 创建 agent 并发布，entry 的 provider/model/reasoning-effort/max-tokens 作为 AgentOptions 生效

Scenario: exact session-id 优先恢复已有会话
  Test: startup_restores_an_exact_id_first
  假设 agents 行 entry 带 session-id 且持久层已有该会话
  当 插件启动完成
  那么 恢复该会话而非新建

Scenario: exact session-id NotFound 回落同 id 直建
  Test: startup_falls_back_to_create_only_on_not_found
  假设 agents 行 entry 带 session-id 且持久层无该会话
  当 插件启动完成
  那么 以该 session-id 直建新会话

Scenario: exact session-id 恢复遇非 NotFound 错误响亮包容
  Test: startup_falls_back_to_create_only_on_not_found
  假设 agents 行 entry 带 session-id 且持久层打开报非 NotFound 错误
  当 启动臂结算时
  那么 不做直建回落，发 `agent-loop/config-start-failed` 事件且进程不崩溃

Scenario: resume-session-id 臂恢复持久会话
  Test: startup_resumes_the_persisted_target_and_contains_a_missing_one
  假设 agents 行 entry 带 resume-session-id 且持久层有该会话
  当 插件启动完成
  那么 恢复该持久会话

Scenario: resume-session-id 缺失会话包容为失败事件
  Test: startup_resumes_the_persisted_target_and_contains_a_missing_one
  假设 agents 行 entry 带 resume-session-id 且持久层无该会话
  当 启动臂结算时
  那么 发 `agent-loop/config-start-failed` 事件，无 agent 且进程不崩溃

Scenario: 装载期互斥与重复身份逐字拒绝
  Test: validate_rejects_conflicting_and_duplicate_identities
  假设 agents 行某 entry 同时带 session-id 与 resume-session-id，或两条 entry 使用相同 exact 身份
  当 配置校验时
  那么 分别以 `agent "${id}": sessionId and resumeSessionId are mutually exclusive` 与 `agents "${firstId}" and "${id}" use duplicate exact session identity "${exactIdentity}"` 拒绝，且无任何 agent 启动

Scenario: 启动失败事件随插件处置抑制
  Test: configured_startup_reports_failures_and_suppresses_them_after_stop
  假设 配置 agent 启动失败且随后插件 teardown
  当 teardown 后迟到的启动失败结算时
  那么 不再发 `agent-loop/config-start-failed` 事件

Scenario: exact 身份 drain-wait 后启动
  Test: startup_waits_for_a_draining_exact_identity
  假设 同 id 旧生命周期仍占用 registry 未释放
  当 配置启动臂到达该 exact 身份
  那么 等待 agent/disposed 或 session/disposed 释放后继续恢复或直建

Scenario: launcher 身份键按 config id 覆盖
  Test: launcher_identities_replace_named_entries_only
  假设 宿主注入 configured-agent-identities 键
  当 插件启动应用 launcher 身份时
  那么 被命名 entry 的 session-id 与 resume-session-id 两键被整体替换，未命中 entry 保持原样

Scenario: 启动线程随插件 teardown 汇合
  Test: configured_startup_thread_joins_before_teardown_returns
  假设 配置 agent 启动线程仍在运行
  当 插件 teardown 执行时
  那么 teardown 返回前 join 启动线程，无孤儿线程存活


Scenario: 助理流批载荷携带会话标识
  Test:
    Package: fr-agent-loop
    Filter: stream_mirror_batches_frames_across_the_boundary
  假设 一个 driver 的 AgentEvents 收到若干 attempt 帧
  当 批达到边界或显式 flush 并经总线镜像
  那么 该批载荷除 frames 外还携带 sessionId（同一 AgentEvents 实例服务单会话，队首会话名即批名），边界消费者据此按会话过滤

## Questions

- Source trace: doc/prd.md#8.1: agent 主循环本身是插件；provide agent 服务（send/steer/inject/followup 入 inbox）, doc/prd.md#8.2: 控制流与 dsh agent-loop/src/agent.ts 逐步对齐（七步）, doc/prd.md#8.3: 失败恢复；provider_retry_policy, confidence: high（PRD 第 8 节流程级规格）, doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- Replace pending test selectors with real test names before lifecycle verification.
