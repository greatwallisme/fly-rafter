spec: task
name: "工具目录 parity A（Phase 8 收口：slice 6）"
tags: [requirements, tools, session, mcp, auxiliary-model, terminal, feedback, phase8]
satisfies: [REQ-FR-TOOLS, REQ-FR-SESSION, REQ-FR-MCP, REQ-FR-WEB]
---

## Intent

按 dsh 0.4.0-rc.1 工具目录增量完成 fr 的 Phase 8 slice 6 对齐：会话列表工具（`list_session`/`list_workspace` + `sessionListMetadata` 投影）、跨会话消息（`session_send_message`）、MCP 服务器舰队（`mcpManager` + server 行）、共享辅助模型（`auxiliaryModel` + slot 行 + session-title 接入）、交付文件引用段（`ui:deliverable-file-references`）、live 会话反馈语义、`latest-reminder` 插件与只读用户终端工具（`user_terminal_list`/`user_terminal_read`）。

## Decisions

- 会话列表 MUST：`list_workspace`/`list_session` 为 opt-in 工具（新 crate `fr-tool-session-list`），经 `sessionListMetadata` 投影（stateVersion 1，折叠 `{blank,lastPromptAt}`）与投影缓存读取；过滤归档与子代理后按活动时间/id 排序并分页（默认 20，上限与非法参数拒绝）；`workspace` 选择只列成员；schema 与 dsh catalog 一致。
- 跨会话消息 MUST：`session_send_message`（新 crate `fr-tool-session-control`）要求调用者 agent，拒绝自发送与空消息，拒绝归档目标，子代理目标报控制错误，投递走 `agent` 服务并以真实发送者身份入队，支持 abort 与 inbox 写入失败上报；web bundle 以 disabled 行挂载。
- MCP 舰队 MUST：`fr-mcp-manager` 提供 `mcpManager` 服务（describe/list/status/restart/probe/register/unregister/when-settled/release-by-owner），状态形状对齐 dsh `McpConnectionStatus`；`servers` entry 解析支持 `enabled`/`startup-timeout-ms`/`tool-loading`/`close-timeout-ms`（校验）与 dsh 默认值；`mcp-manager/status` 事件；`fr-mcp-manager-server` 行插件拆分 `server-name` 并拒绝 `enabled`；web+sdk bundle 挂 `mcp-manager` 行。
- 辅助模型 MUST：`fr-auxiliary-model` 提供 `auxiliaryModel`（describe/register-task/register-preference/unregister-preference/select/list/release-by-owner）；`select` 按候选与 lowest policy 选择、显式 override 校验 reasoning effort、声明冲突与 owner 释放；`fr-auxiliary-model-slot` 行注册/注销 preference；`fr-session-title-llm` 去掉 provider/model 配置键并从 slot 解析路由；`fr-session-title-first-prompt-llm` 注册 `session-title` 任务。
- 系统段 MUST：`fr-deliverable-file-references` 注册 `ui:deliverable-file-references` 段（order 9000，dsh 文本/retirement 逐字），web+sdk bundle 挂载。
- 反馈 MUST：messageFeedback list/put/delete 先解析 live 会话（live 直通、冷普通会话经存储路由 resume、子代理归属 `session/agent-busy`），读 `SESSION_READ`、写 `SESSION_APPEND` 并等待 `SESSION_FLUSH`（`participated=false` 拒绝；匹配 no-op 与 absent delete 仍 flush）；版本 token 为纯 UUID；sessionFeedback record 仅 live 且不 flush；`fr-web-api` 映射 `session/not-found`/`session/agent-busy` RPC code。
- 提醒 MUST：`fr-latest-reminder` 配置 `language`（默认进程 locale）与 `time-zone`（默认进程时区，非法拒绝激活），pre-step 延迟续体在 `enter` 决策有 `user` source 消息时于其后追加 `<system-reminder>` 用户消息（source `latest-reminder` snapshot 段），尊重 `source.clientTimeZone`；拒绝/纯工具 step/失败链不追加。
- 用户终端 MUST：`fr-terminal-panel` 注册只读 `user_terminal_list`/`user_terminal_read`（dsh 逐字描述与 schema），经 `terminals` 浏览器带 `METHOD_LIST`/`METHOD_ACTIVITY`/`METHOD_SCREEN_READ` 读取；无 agent 拒绝、子代理逐字拒绝、未知 id 报 dsh 文案、`lines` 正整数默认 500、渲染带 `[lines: a-b of n]` 与截断标记并受 `max-read-bytes` 界。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`（goal-round-driver、session-auto-resume、terminal-panel 侧栏接管、mcp-manager Web watch 等转 Phase 10）。

## Boundaries

### Allowed Changes
- crates/fr-tool-session-list/**
- crates/fr-tool-session-control/**
- crates/fr-auxiliary-model/**
- crates/fr-auxiliary-model-slot/**
- crates/fr-deliverable-file-references/**
- crates/fr-latest-reminder/**
- crates/fr-mcp-manager/**
- crates/fr-mcp-manager-server/**
- crates/fr-terminal-panel/**
- crates/fr-tools-builtin/**
- crates/fr-mcp-core/**
- crates/fr-mcp-resources/**
- crates/fr-feedback/**
- crates/fr-session-title-llm/**
- crates/fr-session-title-first-prompt-llm/**
- crates/fr-shell/**
- crates/fr-wire/**
- crates/fr-schema/**
- crates/fr-config/**
- crates/fr-web-api/**
- crates/fr/tests/**
- doc/catalog/**
- doc/size-baseline.json
- doc/unwrap-baseline.json
- doc/dependency-baseline.json
- AGENTS.md
- crates/*/AGENTS.md
- specs/generated/task-req-fr-tools-phase8.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目（agent-team/im/ralph/cua/telemetry/account/shared-texture/device-hub/remote-config/host-auth/plugin-market）
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得恢复已移除工具（`working_directory`/`create_worktree`/旧 `schedule_*` 等）

## Completion Criteria

Scenario: 会话列表过滤归档与子代理后排序分页
  Test:
    Package: fr-tool-session-list
    Filter: filters_archive_and_subagents_before_sorting_and_pagination
  假设 工作区含归档会话、子代理会话与普通会话
  当 调用 `list_session`
  那么 归档与子代理被过滤，其余按活动时间与 id 稳定排序并分页

Scenario: 会话列表拒绝非法分页参数
  Test:
    Package: fr-tool-session-list
    Filter: rejects_invalid_pagination_with_invalid_args
  假设 分页参数为 0、负值或超过上限
  当 调用 `list_session` 或 `list_workspace`
  那么 返回 typed 的非法参数拒绝而不是截断或 panic

Scenario: sessionListMetadata 投影折叠
  Test:
    Package: fr-tools-builtin
    Filter: the_fold_starts_blank_and_clears_on_the_first_turn
  假设 会话日志从空开始并包含人类提示与后续步骤
  当 折叠 `sessionListMetadata`
  那么 初始为 blank，首轮后清空，且只有人类提示移动最近提示时间

Scenario: 跨会话消息以真实发送者身份投递
  Test:
    Package: fr-tool-session-control
    Filter: delivers_to_another_session_under_the_real_sender
  假设 调用者 agent 与目标会话均存在且未归档
  当 调用 `session_send_message`
  那么 消息以真实发送者身份入队并返回 message_id

Scenario: 跨会话消息拒绝自发送与缺调用者
  Test:
    Package: fr-tool-session-control
    Filter: requires_a_calling_agent_and_refuses_self
  假设 无调用者 agent 或目标即调用者自身
  当 调用 `session_send_message`
  那么 在激活目标前拒绝并给出 dsh 文案

Scenario: mcpManager 解析条目默认值
  Test:
    Package: fr-mcp-manager
    Filter: parses_stdio_and_http_entries_with_the_dsh_defaults
  假设 配置含 stdio 与 streamable-http 两个条目
  当 解析 mcp-manager 配置
  那么 enabled/startup-timeout-ms/tool-loading 取 dsh 默认或显式值

Scenario: mcpManager 状态形状对齐 dsh
  Test:
    Package: fr-mcp-manager
    Filter: status_shapes_match_the_dsh_connection_status_union
  假设 连接处于 connecting/connected/reconnecting/failed/closed
  当 序列化状态
  那么 字段与 dsh `McpConnectionStatus` 一致（toolCount/connectedAt/nextRetryAtMs/lastError）

Scenario: mcp-manager server 行拆分与拒绝 enabled
  Test:
    Package: fr-mcp-manager-server
    Filter: splits_the_server_name_from_the_entry_fields
  假设 行配置含 server-name 与 entry 字段
  当 拆分行配置
  那么 返回 server-name 与 entry，且携带 enabled 时拒绝

Scenario: auxiliaryModel 自动选择候选并回落主路由
  Test:
    Package: fr-auxiliary-model
    Filter: automatic_walks_candidates_then_falls_back_to_the_primary
  假设 任务声明多个候选模型与主路由
  当 以 automatic 策略 select
  那么 按候选顺序选择，候选均不可用时回落主路由

Scenario: auxiliaryModel 声明冲突与 owner 释放
  Test:
    Package: fr-auxiliary-model
    Filter: declarations_conflict_and_owners_release_their_rows
  假设 两个 owner 声明同名任务或 preference
  当 注册与释放
  那么 冲突被拒绝，release-by-owner 只清理该 owner 的行

Scenario: auxiliary-model slot 行解析
  Test:
    Package: fr-auxiliary-model-slot
    Filter: parses_the_task_and_optional_preferences
  假设 slot 行配置含 task 与可选 model/reasoning-effort
  当 解析行配置
  那么 task 必填，缺省时按 dsh slot-id 文案拒绝

Scenario: session-title-llm 路由键迁移与 slot 解析
  Test:
    Package: fr-session-title-llm
    Filter: resolve_config_moves_route_keys_and_checks_the_timeout_ceiling
  假设 title provider 配置携带 provider/model 旧键或合法新配置
  当 解析配置
  那么 provider/model 被拒绝并提示移入 config.model，合法配置校验超时上限

Scenario: session-title-llm 经 slot 选择路由
  Test:
    Package: fr-session-title-llm
    Filter: execute_resolves_the_slot_with_the_logged_primary_route
  假设 辅助模型服务提供 slot 选择
  当 执行标题请求
  那么 以日志路由为 primary 解析 slot 并记录选择

Scenario: deliverable-file-references 段载荷逐字
  Test:
    Package: fr-deliverable-file-references
    Filter: the_section_payload_matches_the_dsh_registration
  假设 插件 setup 注册系统段
  当 构造注册载荷
  那么 段名/顺序/文本/retirement 与 dsh 逐字一致

Scenario: 反馈 live 写入与版本闸
  Test:
    Package: fr-feedback
    Filter: put_writes_the_live_log_and_gates_on_the_observed_version
  假设 live 会话含一条助手消息
  当 首次 put、版本冲突、匹配 no-op、替换与删除
  那么 日志按 dsh 语义追加/不追加，版本 token 为 UUID，冲突报 version-conflict

Scenario: 反馈 flush 未参与时拒绝
  Test:
    Package: fr-feedback
    Filter: a_silent_flush_refuses_the_mutation
  假设 durability flush 未参与
  当 put/delete 反馈
  那么 返回 dsh 的 no durability listener 拒绝

Scenario: latest-reminder 追加到用户消息之后
  Test:
    Package: fr-latest-reminder
    Filter: appends_one_reminder_behind_a_user_message
  假设 pre-step enter 决策含一条 user source 消息
  当 结算延迟续体
  那么 在消息后追加一条 source 为 latest-reminder snapshot 的 `<system-reminder>` 用户消息

Scenario: latest-reminder 拒绝与工具 step 不追加
  Test:
    Package: fr-latest-reminder
    Filter: tool_result_steps_and_rejections_receive_no_line
  假设 决策为 reject 或消息均来自工具
  当 结算延迟续体
  那么 原样透传不追加提醒

Scenario: user_terminal 只读工具渲染与拒绝
  Test:
    Package: fr-terminal-panel
    Filter: renders_the_list_and_screen_through_the_endpoint_face
  假设 用户终端列表与屏幕页可用
  当 调用 render 端点
  那么 列表按 `id · title · cwd · command running: ...` 渲染，屏幕带位置与截断标记

Scenario: user_terminal 工具无 agent 拒绝
  Test:
    Package: fr-terminal-panel
    Filter: execute_without_an_agent_refuses_before_any_service_call
  假设 工具调用帧缺少 agent
  当 执行 `user_terminal_list`
  那么 在任何服务调用前返回 require an initiating agent 拒绝
