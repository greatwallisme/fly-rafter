spec: task
name: "Phase 10（ACP）：普通 fork list/resume、下一 step 模型选择与 resume 恢复选择"
tags: [requirements, acp, phase10]
satisfies: [REQ-FR-ACP]
---

## Intent

对齐 dsh 0.4.0-rc.1 的 ACP 服务器行为：`session/new` 经 `fs` 服务解析并记录规范化工作区路径；`session/list` 与 `session/resume` 接受普通 fork（含历史 `parentSession` 头）并继续排除 `origin: subagent`；ACP 的模型/推理选项以会话记录的 `modelSelection` 投影（`pending ?? lastUsed`，否则部署配置兜底）为唯一状态，选项变更写入 live 选项并追加 `model/selection` 持久事件，从下一个 model step 生效（含当前 turn 的 tool continuation，已准备 step 与重试保留捕获选择），prompt 准入不再携带整 turn pin 的选择，resume 恢复记录的选择（包括尚无请求头的 pending 选择）。

## Decisions

- `fr-acp` 的 `ModelControl` MUST 以会话的 `modelSelection` 投影为唯一选择状态：先读 `session-projections#state-of{id,key:"modelSelection"}` 的 `pending`，其次 `lastUsed`，都缺失时回落到创建/恢复时的部署配置；投影读取失败或状态文档畸形 MUST 以内部错误失败（不得静默采用部署配置）。
- 设置 `model` 或 `reasoning_effort` 选项 MUST 先按 dsh 规则校验（非字符串值、未知选项、无选择、未知模型选项、未知推理强度为 invalid params；目录/路由解析/投影/写入失败为 internal）；解析成功后经 `agent#set-options` 更新 live 选项并追加 `session-persistence#session-append` 的 `{type:"model/selection",data:{provider,model,reasoningEffort?}}` 事件；与已记录选择完全相同的选择为 no-op（不写 live、不追加事件）；持久事件追加失败 MUST 回滚 live 选项并返回内部错误。
- `session/set_config_option` MUST 返回完整的配置选项态（模型分组、当前模型值、依赖的推理选项与当前值），并把上述选择变更写入 `model/selection` 与 live 选项。
- `session/prompt` MUST 在准入时读取当前记录的选择用于图片路由校验，但 `agent#followup` 载荷 MUST NOT 携带选择（不再整 turn pin），使选项变更对下一个 model step（包括当前 turn 的 tool continuation）生效；已准备的 step 及其重试保留该 step 捕获的选择。
- `session/resume` MUST 以会话记录的 `modelSelection`（`pending ?? lastUsed`，否则部署配置）恢复运行选择：`agent#resume` 请求携带该选择并在有记录选择时标记 `selectionRecorded: true`（无记录选择时 false，仅用部署兜底；agent loop 不把历史请求头的显式 effort 续用到记录选择之上，记录选择无 effort 即 provider default）；记录读取失败 MUST 返回内部错误且不发布会话。
- `session/list` 与 `session/resume` MUST 接受普通 fork（含带历史 `parentSession` 头的会话）并 MUST 继续排除 `origin: subagent` 会话；resume 仍拒绝活动会话与 cwd 不匹配会话。
- `session/new` MUST 通过 `fs#resolve` + `fs#process-path` 解析请求的绝对 cwd，并把规范化路径写入 create 请求的 `cwd` 与 `meta.cwd`（即会话头 `cwd`）；fs 主体 `{error:{code,message}}` 拒绝 MUST 作为含 code/message 的内部错误透传；MCP server 声明仍按请求的 cwd 校验。
- `fr-acp` 插件 descriptor MUST 注入新增依赖服务 `session-projections` 与 `fs`（随 shipped acp bundle 已有的行提交）。
- 已知偏差（已解决于 Phase 10.8）：`knowledge/requirements/req-fr-acp-acp.md` 的 REQ-FR-ACP-4/7 已更新为 0.4 的“会话记录 `modelSelection` 唯一状态 / prompt 准入不 pin / 下一 model step 生效 / resume 接受普通 fork”口径并重新生成 knowledge 与本 spec。

## Boundaries

### Allowed Changes
- crates/fr-acp/**
- crates/fr-agent-loop/**
- crates/fr/tests/acp_flow.rs
- crates/fr-acp/AGENTS.md
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-acp-parity.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 CLI、sdk-preset profile、goal-round-driver、session-auto-resume、workspaceFiles/search 或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: 记录的选择优先于部署兜底且 pending 先于 lastUsed
  Test:
    Package: fr-acp
    Filter: model_control::tests::recorded_selection_overrides_the_deployment_fallback_and_prefers_pending
  假设 会话投影同时有 pending 与 lastUsed，或仅有 lastUsed，或两者皆空，且部署配置提供另一路由
  当 ModelControl 读取当前选择
  那么 依次取 pending、lastUsed、部署兜底，且 recorded_selection 返回 pending 优先的记录值

Scenario: 选项变更写 live 选项并记录持久选择，重复选择不写
  Test:
    Package: fr-acp
    Filter: model_control::tests::set_selection_records_the_durable_selection_and_skips_unchanged_picks
  假设 会话无记录选择但有部署兜底路由
  当 选择与兜底相同的模型、再次选择同一模型、再选择推理强度 high
  那么 首次与推理变更各发一次 agent#set-options 与一次 model/selection 追加（载荷含 sessionId/provider/model/reasoningEffort），重复选择不产生任何写入

Scenario: 持久选择写入失败回滚 live 选项
  Test:
    Package: fr-acp
    Filter: model_control::tests::a_failed_selection_record_reverts_the_live_options
  假设 会话已有记录选择且 model/selection 追加会被拒绝
  当 设置新的推理强度
  那么 返回内部错误，agent#set-options 先收到新选择再收到旧选择的回滚载荷

Scenario: 投影读取失败以内部错误暴露
  Test:
    Package: fr-acp
    Filter: model_control::tests::a_projection_read_failure_surfaces_as_an_internal_error
  假设 modelSelection 投影读取返回服务错误
  当 读取配置选项或设置选项
  那么 options 返回投影错误文本，set 返回非 invalid 的内部错误而不静默采用兜底

Scenario: session/new 记录规范化工作区路径
  Test:
    Package: fr-acp
    Filter: server::handler_tests::new_session_records_the_canonical_workspace_directory
  假设 fs#resolve 把请求路径映射为不同的规范化目标键且 fs#process-path 返回该目标路径
  当 调用 session/new
  那么 agent#create 载荷的 cwd 与 meta.cwd 都是规范化路径

Scenario: session/new 透传 fs 失败主体错误
  Test:
    Package: fr-acp
    Filter: server::handler_tests::new_session_reports_the_fs_error_body
  假设 fs#resolve 返回带 code 与 message 的 error 主体
  当 调用 session/new
  那么 返回含 workspace resolve failed、FS_NOT_FOUND 与原始 message 的内部错误且不创建 agent

Scenario: session/list 接受普通 fork 且排除子代理
  Test:
    Package: fr-acp
    Filter: server::handler_tests::list_sessions_filters_and_pages_newest_first
  假设 持久列表同时包含普通 fork（带 parentSession 头）、子代理 origin 会话、活动过期会话与相对/缺失 cwd 行
  当 调用 session/list 分页
  那么 fork 按 newest-first 出现在列表中，子代理与不可恢复行被排除，续页游标正确

Scenario: session/resume 接受普通 fork 并拒绝活动会话、子代理与 cwd 不匹配
  Test:
    Package: fr-acp
    Filter: server::handler_tests::resume_refuses_active_sessions_and_subagents_but_admits_ordinary_forks
  假设 持久列表包含普通 fork、子代理会话与 cwd 不匹配会话，且已有一个活动会话
  当 分别调用 session/resume
  那么 普通 fork 成功发布，活动会话回 already active，子代理回 not resumable，cwd 不匹配回 cwd does not match

Scenario: session/resume 恢复记录的最后使用选择且不重放更新
  Test:
    Package: fr-acp
    Filter: server::handler_tests::resume_restores_the_recorded_selection_without_replaying_updates
  假设 会话记录的 modelSelection.lastUsed 为 alpha/a-1 且无 pending
  当 调用 session/resume
  那么 agent#resume 携带 alpha/a-1 与 selectionRecorded=true 且不携带 reasoningEffort、无后续 agent#set-options 调用，配置选项当前值为该模型，且不发送 session/update

Scenario: session/resume 恢复无请求头的 pending 选择
  Test:
    Package: fr-acp
    Filter: server::handler_tests::resume_restores_a_pending_selection_without_a_request_header
  假设 会话记录的 modelSelection 只有 pending（alpha/a-1，reasoningEffort=low）且没有请求头
  当 调用 session/resume
  那么 agent#resume 携带该完整选择与 selectionRecorded=true，配置选项的模型与推理当前值分别为 alpha/a-1 与 low

Scenario: session/resume 记录选择读取失败时不发布会话
  Test:
    Package: fr-acp
    Filter: server::handler_tests::resume_fails_when_the_recorded_selection_cannot_be_read
  假设 modelSelection 投影读取返回错误
  当 调用 session/resume
  那么 返回含 model selection read failed 的内部错误，且会话未发布、未调用 agent#resume

Scenario: set_config_option 记录选择并返回完整配置状态
  Test:
    Package: fr-acp
    Filter: server::handler_tests::set_config_option_records_the_selection_and_answers_the_complete_state
  假设 会话以部署路由 alpha/a-1 创建且无记录选择
  当 通过 session/set_config_option 设置 reasoning_effort=low，再传入未知选项与非字符串值
  那么 成功调用发出 agent#set-options 与 model/selection 追加并返回 reasoning currentValue=low，未知选项与非字符串值分别以 invalid params 拒绝

Scenario: prompt 准入不 pin 选择
  Test:
    Package: fr-acp
    Filter: session::tests::prompt_followup_carries_no_pinned_selection
  假设 会话投影记录 pending 选择 q/n（low）
  当 提交文本 prompt
  那么 agent#followup 载荷不含 selection 字段，prompt 以 EndTurn 结算

Scenario: 中途模型变更在下一个 step（tool continuation）生效
  Test:
    Package: fr-agent-loop
    Filter: driver::tests_loop::a_mid_turn_selection_switch_reaches_the_following_step
  假设 第一个 step 发出工具调用且工具 dispatch 期间应用 live 选择 q/n（low）
  当 同一 turn 执行后续 step
  那么 第一个请求使用原路由 p/m，第二个请求使用 q/n（low）且 turn 包含两个 step

Scenario: 真实 ACP 入口记录规范化工作区并保持协议帧有效
  Test:
    Package: fr
    Filter: the_client_engine_drives_a_real_acp_session_with_schema_valid_frames
  假设 真实 acp bundle 装配启动 fr acp，客户端经 session/new 以临时目录为 cwd 创建会话并完成一轮工具调用
  当 会话日志头部与全部双向协议帧被检查
  那么 日志头 cwd 等于该临时目录的规范化路径，所有帧通过 ACP v1 schema 校验
