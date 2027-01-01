spec: task
name: "Phase 10.2：SDK / ACP 语义、取消与等待深度对齐"
tags: [requirements, sdk, acp, phase10]
satisfies: [REQ-FR-SDK, REQ-FR-ACP, REQ-FR-TOOLS, REQ-FR-SUBAGENT, REQ-FR-MCP, REQ-FR-COMMANDS, REQ-FR-CONFIG]
---

## Intent

收口 dsh 0.4.0-rc.1 在 SDK / ACP 语义、取消与等待上的遗留偏差：把 SDK 应答端点拆入独立 `fr-sdk-answerer` 激活，使等待客户端答复不再占用 `fr-sdk` 实例锁，并接通每工具 abort signal 取消（`user-question.cancelled`）；`session/resume permissionMode` 改为 setup 窗口内先在 `preopened` 活会话上写入权限再挂接 Agent；`session/resume` 子代理源判定改读单一 `persisted-stat`；`session/query` 命令图片改由 `commands` executor 准入；`mcpManager#when-settled` 提供原生阻塞等待供 `initialize startup-wait-ms` 单次等待；ACP 的树工作等待按 dsh `waitForTreeWork` 口径覆盖未结/unsettled/失败待结算子代理；`assertLiveAgent` 附带可观测处置上下文；goals provider 卸载时结束等待中的 goal query。

## Decisions

- `fr-sdk-answerer` MUST 作为独立 cdylib 插件激活（sdk bundle 行 `sdk-answerer`），provide `sdk-answerer`，inject `sdk-startup`/`tools`/`approval`/`user-questions`；激活期向 approval 与 user-questions 授予 `sdk-answerer` 访问权并注册端点方法 10/11（失败回滚并记 stderr），teardown 尽力注销两个 token。
- `fr-sdk` MUST 不再 provide `sdk-answerer` 且不再静态 inject `approval`/`user-questions`；`sdk-startup` 提供非阻塞 `answer-begin`（4）/`answer-poll`（5）/`answer-cancel`（6）握手；`Server::begin_answer` 做能力/归属/预发送取消校验并发出客户端请求后立即返回 `{pending, token?}`（或立即 `{reply}`）；`poll_answer` 结算请求并映射答复；`cancel_answer` 以 `tool`/`shutdown` cause 取消活动请求。
- 应答桥等待 MUST 由 `fr-sdk-answerer` 自身实例锁承担：循环轮询 `answer-poll` 与 `tools#abort-state {token}`（payload 携带工具执行 token；approval 由 `fr-tools` 审批载荷附 `token`，question 由 `fr-tools-builtin` `AskRequest.token` 透传），工具 abort 时以 `tool` cause 取消（审批回 `cancelled`，问题写 `user-question.cancelled` 并回 `ASK_ABORTED`），activation 失活以 `shutdown` cause 取消，主握手不可答时 fail-closed 回退；`fr-sdk` 实例锁在等待期间保持空闲，并发客户端请求与事件通知不被阻塞。
- `mcpManager#when-settled` MUST 接受可选 `{timeoutMs}`（非法值拒绝），在 `Inner.cv` 上原生等待状态清空、预算耗尽或 activation 失活，状态/条目变更 `touch()` 唤醒；`fr-sdk` `initialize` MUST 以单次 `when-settled {timeoutMs: startup-wait-ms}` 调用等待并记录超时 pending 名单，不再 25ms 轮询。
- `fr-commands` executor MUST 承担命令附件准入：声明不支持/无 store 先 settle 错误结果；encoded image 块（`type:'image', data, mediaType, name?`）经 `attachments#save-images` 批量持久化为 `{type:'image', attachment}` 块且保持顺序；`AttachmentError`（`attachmentError.message`）settle 错误结果，其他存储/传输失败 settleThrown 后传播；`fr-sdk` 命令分支只传 encoded image 附件，不再提前写入附件存储。
- `fr-agent-loop` `resume` MUST 接受 `preopened:true`：跳过 `session-persistence#session-resume`（不再要求第二次打开），仅读 header 取得 cwd 后挂接 driver；`fr-sdk` 在 `session/resume` 带 `permissionMode` 时 MUST 先 `permission-presets#resolve`，再 `session-persistence#session-resume` 预开会话、`permission-presets#set` 写入，再以 `preopened:true` 调 `agent#resume`；setup 失败时释放预开会话（`session-dispose`），且 `agent/created` 与首个 pre-step 均观察新权限。
- `session-persistence` MUST 提供 `persisted-stat`（1019，`{id}` → `{header, revision?}` 或 `{}`，corrupt 走 cold-read 错误前缀）；`fr-sdk` `session/resume` 子代理源校验 MUST 用该单条读取而非 `persisted-list` 全量列表。
- `fr-subagent` `METHOD_WAIT_FOR_CHILDREN` 探针 MUST 按 dsh `waitForTreeWork` 口径：非根普通成员返回 false；树内任何未 settled 的 resident（运行、等待结算、失败待结算、外部未终态）或根的在途结算投递返回 true；已 settled 的 caller-delivery resident 不算工作；ACP/SDK 的 settle 循环据该探针避免提前返回。
- `fr-sdk` `assertLiveAgent` 失败消息 MUST 附处置上下文：runtime 失活时 `the runtime is shutting down; last process event before teardown: <event> at <ISO>` 或 `no process event was observed before teardown`（引擎观察到 stdin 关闭）；服务器关停时 `the SDK server is shutting down`；否则 `the agent loop was unloaded at <ISO> while the runtime keeps running`（`session/disposed` 到达时同步记录时刻）或未观察处置时 `the agent loop was unloaded while the runtime keeps running`。
- `fr-tools-builtin` teardown MUST 在状态释放前发 `goals/unavailable`；`fr-sdk` MUST 监听该事件并以错误 `The goal service was unloaded before the goal finished.` 结算等待中的 active goal query。
- 已知偏差（记录）：fr 无运行期单插件卸载事件，`assertLiveAgent` 的 `first plugin unloading at that time: "<origin>"` 后缀仅在 dsh 有源时出现，fr 组合不产生；并发审批请求仍在 provider 侧（fr-approval / fr-tools-builtin）同步串行化，SDK 服务器自身不再串行化。

## Boundaries

### Allowed Changes
- crates/fr-sdk/**
- crates/fr-sdk-answerer/**
- crates/fr-wire/**
- crates/fr-mcp-manager/**
- crates/fr-commands/**
- crates/fr-agent-loop/**
- crates/fr-approval/**
- crates/fr-subagent/**
- crates/fr-acp/**
- crates/fr-tools/**
- crates/fr-tools-builtin/**
- crates/fr-session-store/**
- crates/fr-config/**
- crates/fr/tests/**
- crates/*/AGENTS.md
- Cargo.toml
- Cargo.lock
- AGENTS.md
- doc/size-baseline.json
- doc/catalog/config-catalog.md
- specs/generated/task-req-fr-phase10-sdk-parity.spec.md
- specs/generated/task-req-fr-phase10-sdk-answerer.spec.md
- specs/generated/task-req-fr-phase10-2-sdk-acp.spec.md
- .planning/**

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖（rlib 支撑件除外）、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: mcpManager when-settled 原生等待与参数校验
  Test:
    Package: fr-mcp-manager
    Filter: when_settled_waits_natively_and_validates_the_timeout
  假设 一个首连接 attempt=0 的 connecting 条目与非法 timeoutMs
  当 调用 when-settled 立即/带预算等待并在等待期间发布 connected 状态
  那么 非法 timeoutMs 拒绝，零预算立即答 pending，状态变更唤醒等待且超时后仍答当前 pending

Scenario: SDK initialize 单次原生等待 MCP settle
  Test:
    Package: fr-sdk
    Filter: initialize_validates_approval_flags_and_waits_for_mcp_settlement
  假设 approvalRequests 非布尔与 startup-wait-ms 配置
  当 initialize 执行
  那么 非布尔拒绝；只发起一次 when-settled {timeoutMs} 调用并记录超时仍 pending 的名单

Scenario: session/resume permissionMode 在发布前 setup 窗口写入
  Test:
    Package: fr-sdk
    Filter: resume_applies_permission_mode_and_validates_wire_params
  假设 未知参数、非法 permissionMode、未知预设与合法预置
  当 调用 session/resume
  那么 校验/解析先于打开会话；合法预置按 resolve→session-resume→set→agent-resume(preopened:true) 顺序执行；失败释放预开会话并可重试

Scenario: agent-loop 挂接已预开会话
  Test:
    Package: fr-agent-loop
    Filter: preopened_resume_attaches_an_already_opened_session
  假设 调用方已通过 session-persistence 打开持久会话并置 preopened:true
  当 agent#resume 挂接 driver
  那么 不发出第二次 session-resume，会话保持 live 并可再次拒绝重复挂接

Scenario: persisted-stat 单条读取会话头
  Test:
    Package: fr-session-store
    Filter: persisted_stat_answers_one_header_and_absence
  假设 空存储与一条已存储会话
  当 调用 persisted-stat
  那么 缺失答 {}，存在答 header/revision

Scenario: resume 子代理源校验走单条 stat
  Test:
    Package: fr-sdk
    Filter: resume_refuses_an_open_or_occupied_session_and_never_replays
  假设 会话未占用时调用 session/resume 并拒绝再次打开
  当 归属守卫读取会话头
  那么 仅执行 persisted-stat 与 agent#resume，不读取 persisted-list 全量列表

Scenario: 命令图片由 commands executor 准入并保持顺序
  Test:
    Package: fr-commands
    Filter: command_images_are_admitted_into_durable_blocks_before_the_handler
  假设 声明 attachments:true 的命令与两个 encoded image 块
  当 commands#execute 执行
  那么 先调 attachments#save-images 原顺序批处理后把 durable 块交给 handler

Scenario: 命令附件存储错误 settle 为命令结果
  Test:
    Package: fr-commands
    Filter: attachment_store_errors_settle_as_command_results
  假设 attachment store 返回 attachmentError 文档
  当 commands#execute 执行
  那么 以 attachmentError.message 作为命令错误结果结算且不调用 handler

Scenario: SDK 命令分支仅传 encoded image 附件
  Test:
    Package: fr-sdk
    Filter: query_runs_native_commands_and_preserves_prompt_blocks
  假设 /plan 查询携带 encoded image 与普通多块 prompt
  当 session/query 执行
  那么 命令分支把 encoded image 作为 attachments 传给 commands#execute 且自身不调用 attachments#save-images，普通分支保持原块序

Scenario: 子代理树工作探针覆盖失败/未结算清理
  Test:
    Package: fr-subagent
    Filter: tree_work_probe_waits_for_failed_or_unsettled_children_and_ignores_members
  假设 根下存在未 settled 的本地子代理且其处于 idle/失败待结算
  当 调用 descendants_progressing 探针
  那么 根报告工作、普通成员报告 false、结算后根报告无工作

Scenario: liveness 失败附带处置上下文
  Test:
    Package: fr-sdk
    Filter: liveness_failure_reports_the_observed_disposal_context
  假设 记录已处置、运行时失活（有/无进程事件）、服务器关停与未观测处置
  当 assertLiveAgent 对死 Agent 判失败
  那么 消息按状态附 ISO 时刻/最后进程事件/服务器关停/未观测分支，ISO 格式为 toISOString 形状

Scenario: goals provider 卸载结束等待中的 goal query
  Test:
    Package: fr-sdk
    Filter: query_activity_settles_an_active_goal_when_the_goal_provider_unloads
  假设 命令查询已观测 active goal 且仍在等待
  当 收到 goals/unavailable 事件
  那么 发送 session.query.completed 且 finishReason=error、finalResponse 为 provider 卸载文案

Scenario: 独立 answerer 激活注册与注销端点
  Test:
    Package: fr-sdk-answerer
    Filter: registration_grants_and_installs_endpoints_then_teardown_unregisters
  假设 脚本 seam 记录 grant/require 调用
  当 ShellState 激活后 teardown
  那么 向 approval/user-questions 授予 sdk-answerer，注册方法 10/11，teardown 注销两个 token；question 注册失败回滚 approval

Scenario: answerer 握手轮询、工具 abort 取消与失活回退
  Test:
    Package: fr-sdk-answerer
    Filter: answer_returns_immediate_replies_and_polls_pending_requests
  假设 begin 返回立即 reply 或 pending+token，poll 先 pending 后 reply
  当 logic::answer 驱动握手
  那么 立即 reply 直接返回，pending 轮询时附带 tools#abort-state 探针并返回最终 reply

Scenario: answerer 工具 abort 以 tool cause 取消
  Test:
    Package: fr-sdk-answerer
    Filter: tool_abort_cancels_a_pending_request_with_the_tool_cause
  假设 tools#abort-state 返回 aborted=true
  当 answerer 轮询挂起请求
  那么 先调用 answer-cancel{cause:tool} 再 poll 结算

Scenario: answerer 失活以 shutdown cause 取消并 fail-closed
  Test:
    Package: fr-sdk-answerer
    Filter: dead_activation_cancels_with_shutdown_and_fails_closed
  假设 activation_alive=false 且 poll 返回错误
  当 answerer 处理问题请求
  那么 先调用 answer-cancel{cause:shutdown} 并回退 ASK_ABORTED

Scenario: SDK 服务器 begin/poll/cancel 握手与取消通知
  Test:
    Package: fr-sdk
    Filter: begin_poll_and_cancel_handshake_settle_pending_requests
  假设 启用 approval/userQuestions 且会话归属
  当 begin/poll 结算客户端结果，cancel(tool) 取消挂起审批与问题
  那么 审批回 allowed-once/cancelled，问题回 ASK_ABORTED 并写 user-question.cancelled{requestId,sessionId}

Scenario: 真实装配下应答等待期间并发客户端请求可用
  Test:
    Package: fr
    Filter: sdk_flow_bridges_user_questions_over_the_wire
  假设 SDK profile 真实装配，ask_user_question 已发出 user-question/ask 且客户端尚未回答
  当 客户端在回答前发送 session/working-directory/get
  那么 并发请求先得到响应，随后回传答案批次完成工具调用与 session/wait

Scenario: 审批 ask 与问题 ask 载荷携带工具 token
  Test:
    Package: fr-tools
    Filter: set_approval_allowed_once_allows_the_ask
  假设 工具管线以审批 endpoint 执行一次 ask
  当 发送 approval 请求
  那么 载荷包含 agent/tool_name/call_id 以及工具执行 token

Scenario: 问题端点链透传工具 token
  Test:
    Package: fr-tools-builtin
    Filter: user_question_endpoint_payload_carries_the_ask_token
  假设 AskRequest 携带 token=42
  当 answer_via_endpoints 分发端点
  那么 端点载荷包含 token=42

Scenario: 审批端点载荷透传工具 token
  Test:
    Package: fr-approval
    Filter: wire_answerer_payload_carries_the_tool_token
  假设 ApprovalAsk 携带 token=7 与不带 token 的非工具审批请求
  当 WireAnswerer 构建端点载荷
  那么 带 token 的载荷含 call_id 与 token=7，非工具请求保持历史载荷形状（无 token 键）

Scenario: 动态命令接收准入后的附件块
  Test:
    Package: fr-commands
    Filter: dynamic_command_receives_admitted_attachment_blocks
  假设 动态命令声明 attachments:true 且收到 encoded image
  当 commands#execute 准入后调用端点
  那么 端点载荷包含按序持久化的 durable image 块，不再丢弃附件

Scenario: answerer 工具取消后失活不覆盖取消原因
  Test:
    Package: fr-sdk-answerer
    Filter: activation_death_keeps_an_already_sent_tool_abort_cancel
  假设 工具 abort 已发送 answer-cancel(tool) 随后 activation 失活且 poll 失败
  当 answerer 结算审批请求
  那么 不再发送 shutdown cancel，fallback 保持 cancelled
