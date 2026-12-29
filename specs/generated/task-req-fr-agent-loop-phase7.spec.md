spec: task
name: "Agent 主循环 / 系统提示 / 压缩（Phase 7）"
tags: [requirements, agent-loop, system-prompt, compaction, tools, phase7]
satisfies: [REQ-FR-AGENT-LOOP, REQ-FR-COMPACTION, REQ-FR-PROMPT, REQ-FR-TOOLS, REQ-FR-SUBAGENT]
---

## Intent

按 dsh 0.4.0-rc.1 的 Agent 主循环、系统提示、压缩与工具管线契约完成 fr 的 Phase 7 对齐：`agent/request-finish` 取代 `agent/request-error`；模型选择在 step 准备时固定；`create`/`createFromData` 拆分与 `AGENT_INVALID_OPTIONS`；declarative agent config 与 launcher identity 移除；system prompt section 生命周期（replacement/retirement/重名）、`systemSections` admission 与 `systemUpdates`、provider/model prompt variables；工具管线 `ToolStep`/`AgentToolRegistry`/`ToolDefinition.guidance`/`parent {token,host}`/`exit_plan_mode` 条件声明；plan mode `plan:policy`/`plan:status` 与 stateVersion 5 `entered`；compaction 新默认值/公式/引用/省略循环/模型切换检查；agent-runtime-owner 余项（subagent `rootOf` 与 parent route 继承）。

## Decisions

- `agent/request-finish` MUST：每次模型请求尝试后派发 waterfall，载荷 `{turn, step, attemptId, config, reason, usage?, startTime, endTime, retryPolicy, signal}`；`RequestFinishAction` 为 `{kind:'retry', beforeResend?}` 或空；失败尝试先落 `assistant/attempt` 再派发，非失败尝试后派发；默认失败抛错、默认非失败提交 `assistant/message`；`agent/request-error` 与 `RequestErrorAction` 移除；`fr-llm-retry` 与 `fr-compaction` 监听 `agent/request-finish` 并按 `reason.kind` 裁决。
- 模型选择 MUST：step 准备时读取 `modelSelection`（pending 选择优先，否则最近 logged 路由）并固定；`agent/pre-step` 载荷与 `AssembleContext` 携带 `modelSelection`；`agent/request` 拒绝 provider/model/effort 变更并给出 dsh 逐字文案；`modelSelection` 投影 stateVersion 3，adapter 默认 effort 省略；模型切换前对目标上下文压力做 `requireBelowThreshold` 检查，失败以 `MODEL_SWITCH_COMPACTION_FAILED` 拒绝并保留上一请求模型。
- Agent 创建 MUST：`create` 拒绝非空 seed/inheritedEventCount>0/meta.isSeeded/parentSource 并以 `AGENT_INVALID_OPTIONS` 拒绝；`createFromData` 接受这些输入并拒绝 `mode:"restore"`；fork 消费者（web-api、TUI、subagent）改用 `createFromData`；`agents` 配置字段成为 deprecated-and-ignored（truthy 非空警告一次，空数组静默），不再有启动线程、launcher identity 或 `agent-loop/config-start-failed`。
- System prompt MUST：`PromptSection` 支持 `replacement`/`retirement` 与重名（最近 scope、最新 live 注册胜出；disposal 揭示下一个；retirement 仅对已接纳该名字的 Session 生效）；`systemSections` 投影（stateVersion 4）折叠 `system/message` 与 `compaction/summary`（`sections`/`complete`/`needsRebuild`）；`assembleSystemAdmission` 产出 append delta 或 rebuild（清空后续非空 system 节点后最后替换 head）；`system-prompt/assemble` waterfall 载荷为 `PromptPresentation`（不含 tools）；provider/model prompt variables 由 agent-loop setup 注册；`instruction-home-override` 读取 `$FR_HOME` 并支持 `~\`。
- 工具管线 MUST：`ToolStep.capture` 在 preStep 组装前捕获 Agent 可见定义（PTC 模式只声明 transport）；step 的调用只执行声明的精确定义（替换/移除/新增 → `UNKNOWN_TOOL`）；`AgentToolRegistry` 条件工具（`register_agent_tool`/`set_agent_tools`）按 Agent 可见集过滤，未注册名以 dsh 文案拒绝；`ToolDefinition.guidance` 注册同生命周期 system prompt section（`requiresTool` 门控）；`ToolExecutionInput.parent` 为 `{token, host}`；`wire-schemas` 按 `toolStep` 列出声明；`execution-mode` 按 step 分类（未声明为 exclusive）。
- Plan mode MUST：`plan` 投影 stateVersion 5 记录 `entered`（首次进入后保持）；`plan:policy` 文本带 active-only 前缀与 retirement；`plan:status` 文本按 entered/active 切换并带 `replacement: ""` 与 retirement；`exit_plan_mode` 为条件工具（`conditional: true`），仅在 plan mode 被选中或已进入时对 Agent 声明；`agent/created`、`agent-preset/selected` 与加载期 `agents.list()` 触发 `offerExit`；`exit_plan_mode` 批准后记录静默离开并保持 exit 工具。
- Compaction MUST：默认 `thresholdRatio 0.9`、`headroomTokens 32768`、`maxTokens = maxTokens ?? headroomTokens ?? 65536`、`retainTail false`、`quoteRatio 0.16`、`quoteTokens 32768`、`minSummaryTokens min(16384,maxTokens)`、`maxSummaryOmissions 3`、`summaryToolResultLimits {2048,1536,448}`、`maxPressureFailures 3`；压力阈值 `floor(min(W×ratio, W−headroom))` 不扣输出上限；摘要输出空间不足拒绝；`<recent-messages>` 引用帧；省略循环产出 `omittedSeqs`/`toolResultLimits`；`compaction-retries` 移除。
- Agent runtime owner MUST：subagent `rootOf` 解析活树根（resident 子代 → 激活根；delegated 无 owner → `UNAUTHORIZED`；非活调用者 → exact-live-caller 拒绝；根不活 → no active runtime owner）；子代理 route 继承父 `modelSelection`（pending 优先，否则 lastUsed）与 `maxTokens`；goal 工具的 direct-human 授权按 `rootOf(agent) === agent` 判定。
- 范围 MUST：不实现 PRD 19.1 排除项；不引入跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件或深层 tests 目录；不增长 size/unwrap/dependency 基线（拆分文件保持基线只降不升）。

## Boundaries

### Allowed Changes
- crates/fr-wire/**
- crates/fr-agent-loop/**
- crates/fr-system-prompt/**
- crates/fr-compaction/**
- crates/fr-tools/**
- crates/fr-tools-builtin/**
- crates/fr-subagent/**
- crates/fr-llm/**
- crates/fr-llm-retry/**
- crates/fr-schema/**
- crates/fr-config/**
- crates/fr-session/**
- crates/fr-session-store/**
- crates/fr-session-folds/**
- crates/fr-session-projections/**
- crates/fr-web-api/**
- crates/fr-tui/**
- crates/fr-headless/**
- crates/fr-acp/**
- crates/fr-sdk/**
- crates/fr-ptc/**
- crates/fr-agent-preset/**
- doc/catalog/**
- doc/size-baseline.json
- doc/unwrap-baseline.json
- doc/dependency-baseline.json
- AGENTS.md
- crates/*/AGENTS.md
- specs/generated/task-req-fr-agent-loop-phase7.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得恢复 `agent/request-error`、declarative agent config 启动、launcher identity 或 `agent-loop/config-start-failed`
- 不得把 `exit_plan_mode` 恢复为无条件全局声明

## Completion Criteria

Scenario: Compaction 默认值解析与显式上限保留
  Test:
    Package: fr-compaction
    Filter: defaults_summary_generation_to_headroom_and_keeps_explicit_caps
  假设 空配置与显式 maxTokens 配置
  当 解析 compaction 配置
  那么 默认 thresholdRatio 0.9、headroomTokens 32768、maxTokens 65536、retainTail false、quoteRatio 0.16、quoteTokens 32768、minSummaryTokens 16384、maxSummaryOmissions 3、summaryToolResultLimits 2048/1536/448、maxPressureFailures 3；显式 maxTokens 保留且 minSummaryTokens 取 min(16384,maxTokens)

Scenario: 压力阈值不扣输出上限
  Test:
    Package: fr-compaction
    Filter: reserves_headroom_without_deducting_the_output_cap
  假设 上下文窗口 W 与输出上限 O
  当 计算压力阈值
  那么 阈值为 floor(min(W×ratio, W−headroom))，与 O 无关

Scenario: 摘要输出空间不足拒绝
  Test:
    Package: fr-compaction
    Filter: rejects_a_trigger_that_leaves_less_than_min_summary_tokens
  假设 一个使摘要输出空间小于 minSummaryTokens 的触发配置
  当 解析 compact spec
  那么 以摘要空间不足拒绝

Scenario: 引用与 retainTail 解析
  Test:
    Package: fr-compaction
    Filter: resolves_quote_tokens_and_retain_tail_forms
  假设 retainTail 开/关与 quoteRatio/quoteTokens 组合
  当 解析 quote tokens
  那么 retainTail 时 quote 为 0；否则取 min(quoteTokens, floor(W×quoteRatio))

Scenario: 摘要过大与输入过大分类
  Test:
    Package: fr-compaction
    Filter: classifies_summary_size_and_input_failures
  假设 摘要过大与输入过大两类失败
  当 分类失败
  那么 摘要过大归入 size 类、输入过大归入 input 类

Scenario: 最近消息引用帧
  Test:
    Package: fr-compaction
    Filter: frames_recent_messages_after_or_before_the_summary
  假设 摘要与最近消息引用
  当 组装摘要帧
  那么 默认在 `</compacted-summary>` 之后放 `<recent-messages>`；quoteBeforeSummary 时放在之前

Scenario: 省略循环产出 omittedSeqs 与 toolResultLimits
  Test:
    Package: fr-compaction
    Filter: summary_omissions_round_trip_only_when_present
  假设 含省略与工具结果限制的 compaction/summary 事件
  当 往返编解码
  那么 字段存在时保留、缺席时不写

Scenario: 压力失败上限耗尽
  Test:
    Package: fr-compaction
    Filter: pressure_retry_loop_exhausts_with_the_verbatim_error
  假设 连续压力压缩失败达到 maxPressureFailures
  当 再次触发压力压缩
  那么 以 dsh 逐字错误暂停并停止重试

Scenario: 模型切换目标压力压缩成功
  Test:
    Package: fr-compaction
    Filter: model_switch_compacts_the_destination_pressure
  假设 一个已路由会话与一个更小上下文的目标模型
  当 pre-step 携带切换后的 modelSelection
  那么 目标压力压缩执行并追加 compaction/start、compaction/summary、compaction/end

Scenario: 模型切换压缩失败拒绝
  Test:
    Package: fr-compaction
    Filter: model_switch_failure_refuses_with_the_coded_error
  假设 目标压力压缩的摘要失败
  当 pre-step 携带切换后的 modelSelection
  那么 以 MODEL_SWITCH_COMPACTION_FAILED 拒绝，文案为 `Cannot switch to {p}/{m}: context compaction failed: ... The previous request model is preserved; retry or select a model with a larger context window.`

Scenario: request-finish waterfall 裁决重试
  Test:
    Package: fr-agent-loop
    Filter: request_finish_waterfall_rules_a_retry
  假设 一次失败的模型请求尝试
  当 agent/request-finish waterfall 返回 retry
  那么 驱动按裁决重试；无裁决时默认失败抛错

Scenario: create 拒绝历史输入且 createFromData 接受
  Test:
    Package: fr-agent-loop
    Filter: create_rejects_history_inputs_and_create_from_data_accepts_them
  假设 带 seed/inheritedEventCount/meta.isSeeded/parentSource 的创建请求
  当 分别调用 create 与 createFromData
  那么 create 以 AGENT_INVALID_OPTIONS 拒绝；createFromData 接受并拒绝 mode:"restore"

Scenario: declarative agents 配置被忽略
  Test:
    Package: fr-agent-loop
    Filter: deprecated_agents_config_is_ignored_without_startup
  假设 配置含非空 agents 字段
  当 激活 agent-loop
  那么 不启动配置代理、不发 config-start-failed，仅警告一次

Scenario: 重名 section 使用最新 live 注册
  Test:
    Package: fr-system-prompt
    Filter: repeated_section_names_use_the_latest_live_registration
  假设 同一名字的多次 section 注册
  当 组装提示词
  那么 最新 live 注册胜出；disposal 揭示下一个

Scenario: 退休仅对已接纳该名字的 Session 生效
  Test:
    Package: fr-system-prompt
    Filter: disposed_section_retires_only_for_sessions_that_admitted_it
  假设 一个已接纳 section 的 Session 与一个未接纳的 Session
  当 该 section 被注销
  那么 已接纳 Session 收到 retirement 通知，未接纳 Session 不收到

Scenario: compaction 标记 needsRebuild 且 rebuild 清除
  Test:
    Package: fr-system-prompt
    Filter: compaction_marks_needs_rebuild_and_rebuild_clears_it
  假设 已提交的 systemSections 状态
  当 折叠 compaction/summary 与后续 system/message
  那么 compaction 置 needsRebuild，rebuild 后清除

Scenario: 工具 guidance 按可用工具集门控
  Test:
    Package: fr-system-prompt
    Filter: tool_guidance_sections_follow_the_available_tool_set
  假设 带 requiresTool 的 guidance section 与不同可用工具集
  当 组装提示词
  那么 工具不在可用集时 section 被省略

Scenario: ToolStep 只承认捕获的定义
  Test:
    Package: fr-tools
    Filter: tool_step_declarations_admit_only_the_captured_definition
  假设 捕获 step 后替换/新增工具
  当 以该 step 执行调用
  那么 替换/新增的工具以 UNKNOWN_TOOL 失败；下一步承认新定义

Scenario: AgentToolRegistry 条件工具可见性
  Test:
    Package: fr-tools
    Filter: agent_tool_registry_set_controls_conditional_tools
  假设 一个条件工具注册
  当 未设置/设置/清空 Agent 工具集
  那么 未设置时 Agent 不可见、设置后可见、清空后再次不可见；未注册名以 dsh 文案拒绝

Scenario: PTC 模式 step 只声明 transport
  Test:
    Package: fr-tools
    Filter: step_capture_under_ptc_declares_only_the_transport
  假设 一个 ptc 呈现的 Agent
  当 捕获 step
  那么 声明只含 run_code；native Agent 声明全部可见工具

Scenario: step 未声明调用分类为 exclusive
  Test:
    Package: fr-tools
    Filter: execution_mode_for_step_undeclared_is_exclusive
  假设 捕获 step 后新增一个并发安全工具
  当 以该 step 分类调用
  那么 未声明调用为 exclusive；无 step 时为 parallel

Scenario: guidance 随工具注册与注销
  Test:
    Package: fr-tools
    Filter: register_guidance_registers_and_unregisters_the_section
  假设 一个带 guidance 的工具注册
  当 注册与注销该工具
  那么 注册时以 requiresTool 注册 section，注销时移除该 section

Scenario: wire-schemas 列出 step 声明
  Test:
    Package: fr-tools
    Filter: capture_step_and_wire_schemas_list_the_step_declarations
  假设 捕获 step 后新增工具
  当 以该 step 请求 wire-schemas
  那么 只列出捕获时的声明；释放后以 unknown model step 拒绝

Scenario: set-agent-tools 控制条件可见性
  Test:
    Package: fr-tools
    Filter: set_agent_tools_controls_conditional_visibility
  假设 一个 conditional 工具注册
  当 对 Agent 设置/不设置工具集
  那么 仅被命名的 Agent 看到该工具；未注册名拒绝

Scenario: plan section 文本跟随 entered 与 pending
  Test:
    Package: fr-tools-builtin
    Filter: section_texts_follow_the_entered_and_pending_facts
  假设 entered/active/pending 组合
  当 计算 plan:policy 与 plan:status 文本
  那么 policy 仅在 entered 或 pending active 时带前缀；status 按 active 切换并在未 entered 且未 active 时为空

Scenario: plan 两个 section 注册带 retirement 与 replacement
  Test:
    Package: fr-tools-builtin
    Filter: plan_sections_register_with_retirement_and_replacement
  假设 激活 plan-mode 服务
  当 注册 plan:policy 与 plan:status
  那么 policy order 500 带 retirement；status order 501 带 retirement 与 replacement ""

Scenario: 批准 exit 后静默离开并保留 exit 工具
  Test:
    Package: fr-tools-builtin
    Filter: approve_exit_queues_a_silent_leave_and_keeps_the_exit_tool
  假设 一个处于 plan mode 的会话
  当 exit_plan_mode 被批准
  那么 下一次边界提交静默离开且不产生 narration，exit 工具保持声明

Scenario: 加载期为活 Agent 提供 exit 工具
  Test:
    Package: fr-tools-builtin
    Filter: offer_exit_all_offers_the_exit_tool_to_live_agents
  假设 已进入 plan mode 的活 Agent 列表
  当 服务加载调用 offer_exit_all
  那么 每个活 Agent 的可见集包含 exit_plan_mode

Scenario: exit_plan_mode 为条件工具
  Test:
    Package: fr-tools-builtin
    Filter: interaction_registrations_match_the_frozen_catalog
  假设 exit_plan_mode 注册行
  当 读取注册
  那么 带 conditional: true 且保持 presentCall/presentResult

Scenario: subagent rootOf 解析与拒绝
  Test:
    Package: fr-subagent
    Filter: root_of_resolves_resident_children_and_refuses_delegated_orphans
  假设 活父、resident 子、delegated 孤儿、非活调用者与死根
  当 调用 rootOf
  那么 父为自身根、子为父根、孤儿与死根以 no active runtime owner 拒绝、非活调用者以 exact live caller 拒绝

Scenario: 子代理 route 继承父模型选择与 maxTokens
  Test:
    Package: fr-subagent
    Filter: parent_route_reads_the_model_selection_and_max_tokens
  假设 父的 modelSelection（pending 或 lastUsed）与 maxTokens
  当 创建子代理
  那么 子 route 取 pending 优先否则 lastUsed，并继承 maxTokens

Scenario: 驱动每步捕获并释放工具声明
  Test:
    Package: fr-agent-loop
    Filter: the_model_step_captures_and_releases_its_tool_declarations
  假设 一个带工具调用的 turn
  当 驱动执行两步
  那么 每步捕获一次、调用携带 step id、每步结束后释放
