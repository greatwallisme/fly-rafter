spec: task
name: "子代理系统"
tags: [requirements, generated-draft, subagent, agents]
satisfies: [REQ-FR-SUBAGENT]
---

## Intent

复杂任务需要委派子代理。fly-rafter 提供进程内 spawn/fork 与 ACP 委派桥；明确不做 claude-code / codex 委派桥（用户裁决）。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- 进程内 spawn MUST：child id = randomUUID 会话 id（external = provider 铸造、跨父跨 provider 唯一）；重复 id → `subagent "X" already exists` 码 DUPLICATE_CHILD；subagent 工具即时返回 `{kind:'activation', name}` 渲染 `started subagent <name>`；父 durable log 收 subagent/catalog v3 分块清单记录（childId/label/mode/name，名字同创建者子代间唯一，根为 `lead`）；生命周期边为事件 subagent/start（{runId,provider,id,local}）与 subagent/end（+stopReason,lastAssistantMessage?）作用于委派父；spawn 不共享任何对话上下文（inheritsParentContext:false、agentPreset 能力 true）；子会话创建窗口事件（header/preset/descriptor/policy）MUST 在 `subagent/start` 生命周期边发射前同步 flush 落盘（跨 realm 冷读即时可见）；子代理 observe/read MUST 直接经 `session-persistence` 分页读，不经 `session-query` 服务，descriptor inject 不声明 `session-query`（切断 tools-builtin → session-projections → subagent → tools-builtin 锁环）。
- 结果送达 MUST：manager 清理后以 user 消息投递（父空闲 queue、运行中 steer）；文案族逐字 `Background subagent <name> finished and will do no further work unless you send it more.` / `…finished. It cannot receive follow-up messages.` / `…was stopped before it finished.` / `…ran out of room…` / `…declined the task.` / `…failed before it finished.`，后接 `Its closing message:`（无则 `It left no closing message.`）与可选 `Structured result: <json>`；source {kind:'subagent-settled',form:'notice',summary,senderSessionId}；stop reasons completed/aborted/error/max-tokens/refusal；子初始任务以 `agent-message`（form relay、senderSessionId 父 id）投递，父投递子追加 0.4 `Your final answer is delivered automatically…` 指引（caller delivery 不追加）。
- fork MUST：种子 = 委派时父日志的全部事件，排除进行中的 step（open turn 且最后 step 边界为 step/start 时截断到该 step/start 之前；否则整段），创建时一次捕获为子自有持久 transcript，创建后经 `agent#METHOD_INBOX_CLEAR` 清空继承的待处理 inbox；子继承 preset 组合与委托策略；cwd 默认父生效目录；fork agentPreset:false、inheritsParentContext:true。
- interrupt_agent MUST：按 name（或 Session id）寻址，同步输出 `interrupt requested for agent <name>` 与 {accepted:true}，不等待；取消信号下目标可继续运行至观察点；未领取 inbox、Activation 与已发布后代保留；external 目标永久停止；local 目标 cancel({kind:'user'|'parent'},{keepInbox:true})；目标不存在为 accepted no-op；受信任 user 权限（dsh `{kind:'user'}`）直接受理；UNAUTHORIZED 判三情形：非活跃祖先、self-interrupt、非后代。
- send_message MUST：按 `agent` name（或 Session id）寻址（`lead` 为树根，斜杠路径经 catalog 解析，否则视为 Session id；找不到斜杠路径报 AGENT_NAME_NOT_FOUND）；运行中目标下 step 准入（steer）、空闲目标开新 turn（queue/followup）；渲染 `message delivered to agent <name>` 返回 {messageId}（送达确认非答案）；child→parent 投递包裹 `Agent <name> sent a message: …` source {kind:'agent-message',form:'relay',senderSessionId}；缺席 direct child 从持久层冷续；非驻留 child 向父发送拒绝 `…cannot send to parent…` UNAUTHORIZED；external child → NOT_CONTINUABLE。
- list_agents MUST：无输入参数，返回 `{running, limit, agents}`（调用者整棵树 + 共享容量；根行 `lead` 描述 `root agent`，descendant 行 `{name,status,description?}`，name 为自根斜杠路径或 Session id）；one-shot 与 external 子代不列出；诊断行 status 为 corrupt/unsupported/unavailable；status running/inactive；渲染首行 `Subagent capacity: running=N, limit=M` 后每行 `<name> [<status>] — <description>`（无 description 时省略 ` — …`）。
- 容量与深度 MUST：per-root ActivationPool 经不间断可续父链全后代共享；超限 → `subagent limit reached (active child limit: N); wait for an existing child to finish or complete this work with the current agents`；子深度 = 父 + 1、持久头为单调下界（resume 不归零）；超帽 → `subagent depth D exceeds maxDepth M`；数字 maxDepth 需 provider depthLimit 能力否则装载失败 `provider "X" cannot enforce maxDepth (no depthLimit capability) — set maxDepth: 'provider-managed'…`；到帽 agent 获模型上下文 `Delegation depth for \`subagent\`: current D, maximum M, remaining levels 0. Do not call…`。
- preset 门控 MUST：请求 agentPreset 需能力且 !inheritsParentContext，否则 UNSUPPORTED_CAPABILITY "does not support independent agent preset selection"；缺 agent-presets 服务 → PRESET_UNAVAILABLE；新建 append agent-preset/selected 与 subagent/descriptor 事件；省略继承父 preset；独立选 preset 的子冷续需 preset 投影否则 NOT_RESUMABLE。
- 委托策略 MUST：子审批钉 'never'；父沙箱 override 与 Auto/Full-access preset 以 source:'delegation' 事件捕获；子获固定上下文 "You are a delegated subagent: your permission scope was fixed…"。
- subagent-acp 委派桥 MUST 把任务委派给外部 ACP agent（permission 默认 reject；`disposeEofGraceMs`/`disposeGraceMs` 配置；spawn 环境在清洗后的父环境上合并显式 env），与 fr-acp 共享 ACP 客户端代码（fr-wire 的 acp 协议模块）；外部子进程只收集 `agent_message_chunk` 文本作为最终输出；stopReason 映射 end_turn→completed、max_tokens→max-tokens、refusal→refusal、cancelled→aborted、max_turn_requests 与未知→error；MUST NOT 实现 claude-code / codex 委派桥。
- 外部 provider 线上面 MUST：subagents 服务接受外部 provider 注册（name、capabilities、inheritsParentContext、service 端点）；启动前按能力门控拒绝不支持的 agentOptions/agentPreset/outputSchema/数字 maxDepth；外部运行结果可轮询结算、stop 只中止该子；external 子代不列 catalog、send_message 报 NOT_CONTINUABLE、interrupt 永久停止；dispose 排干 external 子代；诊断只含 provider 级固定安全事实（不含工具标题/选项文本）。
- 2026-11-10 用户裁 Q6A：subprocess 服务增 WRITE（流式 stdin）；委派桥经服务缝驱动子进程（stdin pipe、stdout collect、stderr inherit），不自建进程内管道、不走 PTY。
- 2026-11-10 用户裁 Q7A：subagents 服务增 REGISTER_EXTERNAL/RESULT/STOP；External 槽改为可轮询结算 + 独立 stop；fr-subagent 行 config 的 provider 键接受任意已注册名（未注册在委派时 fail-closed）；fr-subagent-acp 激活期注册 acp provider（capabilities 四项 false、inheritsParentContext false）。
- 2026-11-10 用户裁 Q8A：与 dsh 一致，acp bundle 不含 subagent-acp 行；委派桥 e2e 用 `--patch` 组合挂载该行（provider: acp）。
- 2026-11-10 用户裁 Q1A：fr-schema 增 union 变体；fr-subagent 行 max-depth 接受整数|"provider-managed"（省略=宿主默认）；装载期按 provider 的 depthLimit 能力门控（数字深度×无能力 → 拒绝注册并提示 provider-managed；ACP 桥行的 max-depth 必须声明 provider-managed）。
- 2026-11-10 用户裁 Q5A：ACP 客户端帧/类型/错误码复用 fr-wire 的 acp 协议模块，不复制协议实现。
- 桥配置（kebab-case，fr-subagent-acp rail）：provider-name（默认 acp）、command（必填）、args（默认 []）、permission（reject|allow，默认 reject）、env（默认 {}）、dispose-eof-grace-ms（默认 6000）、dispose-grace-ms（默认 3000）；grace 为正有限且不超过 MAX_TIMER_DELAY_MS。

## Boundaries

### Allowed Changes
- crates/fr-subagent/**
- crates/fr-subagent-acp/**
- crates/fr-wire/**（acp 协议模块共享；subagents 外部 provider 选择子）
- crates/fr-shell/**（subprocess WRITE 流式 stdin 与句柄写入口）
- crates/fr-schema/src/registry.rs（fr-subagent-acp rail）
- crates/fr-schema/src/schema.rs（2026-11-10 用户裁 Q1A：Schema union 变体支撑 max-depth 的整数|"provider-managed" 表达）
- crates/fr/tests/**（委派桥进程级 e2e 与 --patch 组合）
- Cargo.toml（workspace 成员 fr-subagent-acp）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: spawn 子会话 realm 隔离
  Test: headless_spawn_places_the_child_session_in_its_own_realm
  假设 主会话 spawn 一个子代理
  当 子代理运行时
  那么 子 agent 与子会话置于子 realm，工具即时返回 started subagent <id> 形态的 activation，子会话不进入模型主历史

Scenario: catalog 与生命周期事件
  Test: parent_log_gains_the_catalog_chunks_and_lifecycle_edges
  假设 子代理自创建到结束
  当 检查父日志与事件时
  那么 父日志含 subagent/catalog 分块清单，subagent/start 与 subagent/end 事件载荷含 runId/provider/id/local 与 stopReason

Scenario: 重复 id 拒绝
  Test: duplicate_child_ids_refuse_with_the_dsh_code
  假设 请求的 child id 已存在
  当 创建时
  那么 报 subagent "X" already exists 码 DUPLICATE_CHILD

Scenario: 完成通知文案族
  Test: settlement_notices_carry_the_verbatim_wording_family
  假设 子代理分别以 completed、refusal、failed 结束且带收尾消息
  当 送达父会话时
  那么 对应逐字文案族出现并接 Its closing message: 与内容，source 为 subagent-settled notice

Scenario: 无收尾消息与结构化结果
  Test: settlement_notices_cover_empty_output_and_structured_result
  假设 子代理未留消息但产出结构化结果
  当 送达时
  那么 出现 It left no closing message. 与 Structured result: <json>

Scenario: 送达时机
  Test: settlement_delivery_queues_for_idle_and_steers_for_running_parents
  假设 父会话分别处于运行中与空闲
  当 子代理结束送达时
  那么 运行中走 steer 队列、空闲走 queue 开新轮

Scenario: fork 前缀派生
  Test: fork_seeds_the_completed_turn_prefix_and_stamps_depth
  假设 主会话含完成 turn 与排队输入时调用 subagent_fork
  当 子会话创建时
  那么 种子为委派时父日志全部事件（排除进行中 step，含排队输入）、delegationDepth 递增，子创建后继承 inbox 被清空，后续冷续重放该 transcript 而非重新 fork

Scenario: fork 无完成 turn
  Test: fork_with_no_completed_turn_starts_empty
  假设 父日志仅含进行中 turn 的 turn/start（尚未进入 step）
  当 fork 时
  那么 种子保留该 turn/start（锁定子 preset）且子会话照常创建；空日志无种子

Scenario: 中止请求不等待
  Test: interrupt_requests_return_without_waiting
  假设 子代理运行中
  当 调用 interrupt_agent 时
  那么 立即返回 interrupt requested for agent <name> 与 accepted:true；目标可运行至观察点，未领取 inbox 与已发布后代保留

Scenario: 非法目标三情形
  Test: interrupt_rejects_the_three_unauthorized_shapes
  假设 分别对不存在目标、自身、他父子代、非活跃后代调用
  当 结算时
  那么 不存在为 accepted no-op；自身、非活跃祖先与非后代报 UNAUTHORIZED；受信任 user 权限直接受理

Scenario: 送达确认非答案
  Test: send_message_returns_delivery_confirmation
  假设 子代理运行中收到 send_message
  当 结算时
  那么 渲染 message delivered to agent <name> 并返回 messageId，消息于该子下 step 准入

Scenario: child 到 parent 中继
  Test: child_to_parent_messages_use_the_relay_wording
  假设 子代理向父发消息
  当 投递时
  那么 以 Agent <name> sent a message: … 包裹且 source 为 agent-message relay（senderSessionId 为子 Session id）

Scenario: external 与缺席目标
  Test: external_children_refuse_followups_and_absent_children_cold_resume
  假设 对 external child 发消息、缺席 direct child 发消息
  当 结算时
  那么 external 报 NOT_CONTINUABLE，缺席者自持久层冷续后送达

Scenario: 清单行格式与空态
  Test: list_agents_renders_children_descendants_and_the_empty_state
  假设 存在直接子代与孙代、另有 one-shot 子代
  当 无参数列举整棵树时
  那么 返回容量 {running,limit} 与根行 lead 及全部可续后代（路径名），one-shot 不列；渲染首行 Subagent capacity 后每行 `<name> [<status>] — <description>`

Scenario: 诊断行与状态
  Test: list_agents_emits_diagnostic_rows_and_live_status
  假设 catalog 存在损坏记录且部分子代活跃
  当 列举时
  那么 诊断行以 corrupt/unsupported/unavailable 为 status 且活跃行 status 为 running

Scenario: list_agents 工具 execute 帧过真实管线
  Test:
    Package: fr-subagent
    Filter: list_agents_tool_execute_unwraps_the_pipeline_frame
  假设 工具管线以 `{call:{agent,arguments}}` execute 帧调用 list_agents（空参）
  当 壳臂分发时
  那么 解 call 帧取调用者后应答容量 + agents 对象（含根行 lead），不因顶层缺 agent 字段拒绝
  并且 缺 call 包装帧按同族形状拒绝（requires call）

Scenario: wait_agent inbox 等待
  Test:
    Package: fr-tools-builtin
    Filter: subagent_wait_tests
  假设 调用方有/无待处理 inbox 输入
  当 调用 wait_agent 时
  那么 有待处理输入立即返回 timedOut:false；超时返回 timedOut:true；非法 timeout 报 WAIT_INVALID_TIMEOUT；无存活调用方报 WAIT_UNAVAILABLE

Scenario: 主子代理模型选择
  Test:
    Package: fr-subagent
    Filter: model_selection_tests
  假设 委派工具启用 modelSelection 且 Host 设置行提供 allowlist/default-model（或未启用）
  当 以显式 provider/model/reasoning_effort 委派或 selectModel 时
  那么 显式路由经 allowlist 授权（未启用时仅允许父路由），显式 pair 清除继承 effort，未授权报 MODEL_ROUTE_NOT_ALLOWED，设置畸形报 INVALID_MODEL_SELECTION_SETTINGS，子记录 model/selection

Scenario: 激活池超限
  Test: the_activation_pool_enforces_the_active_child_limit
  假设 活跃子代达 maxActiveSubagents 上限后再次 spawn
  当 结算时
  那么 报 subagent limit reached (active child limit: N) 文案且建议等待或收敛

Scenario: 深度超帽
  Test: depth_caps_refuse_with_the_dsh_wording_and_context
  假设 委派深度达 maxDepth 后继续委派
  当 结算时
  那么 报 subagent depth D exceeds maxDepth M；到帽 agent 收到逐字 Delegation depth 上下文

Scenario: maxDepth 能力门控
  Test: the_acp_bridge_refuses_a_numeric_depth_at_mount
  假设 provider 无 depthLimit 能力而配置数字 maxDepth
  当 装载时
  那么 失败并报 cannot enforce maxDepth (no depthLimit capability) 指引 provider-managed

Scenario: 独立 preset 能力校验
  Test: preset_selection_gates_on_provider_capability
  假设 fork（inheritsParentContext）请求自定义 agentPreset
  当 结算时
  那么 UNSUPPORTED_CAPABILITY does not support independent agent preset selection；spawn 路径合法放行并 append agent-preset/selected 与 subagent/descriptor

Scenario: 冷续投影要求
  Test: cold_resume_requires_the_preset_projection
  假设 独立选 preset 的子代理进程消失后冷续
  当 恢复时
  那么 preset 投影存在则恢复，缺失报 NOT_RESUMABLE

Scenario: 子审批与沙箱委托
  Test: delegated_children_pin_never_approval_and_record_delegation
  假设 父会话携带沙箱 override 与 Full-access preset 委派子代理
  当 子会话组装时
  那么 子审批策略钉 never、委托事实以 delegation 来源事件留存、子获固定委派上下文文案

Scenario: ACP 桥端到端委派
  Test: the_patched_acp_provider_delegates_to_a_real_child_agent
  假设 外部 ACP agent 进程可用
  当 通过 subagent-acp 委派任务时
  那么 任务完成结果回流主会话且权限请求默认 reject

Scenario: 委派桥清单仅含 ACP
  Test: assembly_excludes_the_prd_191_items
  当 列举全部委派桥时
  那么 仅存在 subagent-acp，无 claude-code 与 codex 桥

Scenario: 桥的 stopReason 与诊断映射
  Test: stop_reason_mapping_covers_the_closed_union
  假设 外部 ACP agent 分别以 end_turn、max_tokens、refusal、cancelled、max_turn_requests 结束
  当 子代理结果结算时
  那么 依次映射 completed、max-tokens、refusal、aborted、error；max_turn_requests 与未知不得记为 completed，诊断只含固定安全事实

Scenario: 桥的权限策略
  Test: permission_prompts_are_answered_by_the_policy
  假设 permission 配置为 reject 或 allow，外部 agent 请求权限
  当 应答时
  那么 reject 模式回 cancelled（denied），allow 模式选择首个 allow_once 或 allow_always 选项

Scenario: 外部 provider 注册与能力门控
  Test: external_start_gates_every_unsupported_capability
  假设 注册 acp provider（四项能力 false、inheritsParentContext false）
  当 请求携带 agentOptions、agentPreset、outputSchema 或数字 maxDepth 时
  那么 以 UNSUPPORTED_CAPABILITY 拒绝，provider-managed 深度放行

Scenario: 外部运行结算与停止
  Test: interrupting_one_external_child_leaves_the_other_running
  假设 两个外部子任务分别运行中与已结算
  当 轮询结果并 stop 运行中的子时
  那么 结算返回 output/stopReason/diagnostic，stop 只中止该子且不触碰其他子代

Scenario: external 子代语义
  Test: external_children_refuse_followups_and_absent_children_cold_resume
  假设 对外部子代发送消息、列举、interrupt
  当 结算时
  那么 send_message 报 NOT_CONTINUABLE、list 不列出、interrupt 永久停止

Scenario: 子代理行配置驱动工具名与并发上限
  Test: the_row_config_carries_the_tool_name_and_live_cap
  假设 激活行配置为 tool-name=other_delegate、max-active-subagents=2
  当 解析行配置并生成工具注册规格时
  那么 首个注册工具名即 other_delegate（模型可见名与深度上下文同步），存活子代理上限为 2，而不是硬编码的 subagent/8

Scenario: 子代理行配置的 max-depth null 与缺键同义
  Test: row_config_requires_a_provider_name
  假设 激活行显式写 max-depth: null
  当 解析行配置时
  那么 取 host 默认深度（与键缺席一致），而不是拒绝激活

Scenario: 结算的根池随最后一个子代理释放
  Test: settled_roots_release_their_retained_pool
  假设 某顶层会话已通过委派产生一个子代理（其根池条目被保留）
  当 该子代理结算时
  那么 根池表不再保留该会话的条目（dsh 的 WeakMap 语义，长驻宿主不按顶层会话 id 累积）

Scenario: ACP 运行结算自回收其表项
  Test: a_settled_run_retires_its_own_row
  假设 一条外部 ACP 运行已登记在运行表并完成引擎调用
  当 worker 发出结算事件时
  那么 该运行自己的表项先被删除，运行表只保留在跑项

Scenario: maxDepth 非安全整数拒收
  Test: a_malformed_max_depth_refuses_at_the_start_decode
  假设 委派请求的 maxDepth 为 1.5、-1 或超 MAX_SAFE_INTEGER 的值
  当 解码 start 请求时
  那么 以 subagent maxDepth must be a non-negative safe integer 拒绝（BAD_REQUEST），绝不静默降级为「不限深度」；行配置 max-depth 走同一校验

Scenario: 深度策略随委派请求下发
  Test: the_delegation_start_body_carries_the_resolved_depth_cap
  假设 委派工具的行策略为数字 max-depth（或宿主默认）
  当 工具调用构造 start 请求时
  那么 request.maxDepth 携带解析后的上限，使 resolveChildDepth 的超帽拒绝能触发；provider-managed 省略该键

Scenario: 冷恢复子会话保留委派身份
  Test: a_cold_resumed_child_keeps_its_delegated_identity
  假设 一个已结算的子会话被冷恢复，其持久 header 标记 origin: subagent 且不再驻留
  当 组装委派上下文时
  那么 仍组装固定委派陈述（按持久 origin 判定，不按 resident 成员资格）；顶层会话与不可读会话不组装

Scenario: 创建窗口日志在 subagent/start 前落盘
  Test: the_creation_start_edge_precedes_the_initial_input_enqueue
  假设 本地子代理启动并追加 descriptor/policy 等创建窗口事件
  当 发出 subagent/start 与初始 followup 时
  那么 session_flush 落在 descriptor append 之后、start 边之前，且 start 仍先于初始输入入队

Scenario: 子代理观察面不依赖 tools-builtin session-query
  Test: descriptor_does_not_depend_on_tools_builtin_session_query
  假设 检查 fr-subagent descriptor 与服务注入表
  当 解析 inject 列表时
  那么 声明 session-persistence 且不含 session-query；observe 直接读持久化分页面以保持投影锁环开口

## Questions

- Source trace: doc/prd.md#15: 进程内 spawn/fork、配套工具、ACP 委派桥、不做 claude-code/codex, doc/prd.md#18.3: ACP 方法面与委派桥共享客户端代码（fr-subagent-acp 行）, confidence: high, dsh `packages/subagent/subagent-acp/src/{index,run}.ts`：外部 provider 能力矩阵、stopReason 映射、permission 策略、dispose 阶梯（REQ-FR-SUBAGENT-10）, dsh `packages/subagent/subagent/src`：registerProvider 外部槽（REQ-FR-SUBAGENT-11）
- Replace pending test selectors with real test names before lifecycle verification.
