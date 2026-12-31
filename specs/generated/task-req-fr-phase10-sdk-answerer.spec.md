spec: task
name: "Phase 10（SDK）：双向 JSON-RPC 与 approval/request、user-question/ask 应答桥"
tags: [requirements, sdk, phase10]
satisfies: [REQ-FR-SDK]
---

## Intent

对齐 dsh 0.4.0-rc.1 SDK JSON-RPC 服务的服务端→客户端双向请求与交互应答桥：引擎补齐出站请求 id 关联、响应路由、迟到响应忽略、取消/断开/关停结算；`fr-sdk` 提供 `sdk-answerer` 面向 approval/user-questions 注册应答端点，在客户端通过 `initialize` 显式启用且会话归属本 SDK 服务器时，分别发送 `approval/request` 与 `user-question/ask` 请求，逐字校验客户端答复并映射结果/错误；用户问题在取消或关停时发出 `user-question.cancelled` 通知；同时补齐 `fr-tools-builtin` 问题应答端点载荷的 `agent` 字段与声明式错误回包，使 SDK 的 BAD_ANSWER/PROVIDER_ERROR/ASK_ABORTED/ASK_CANCELLED 语义能经端点链原样到达工具结果。

## Decisions

- `fr-sdk` 协议引擎 MUST 支持服务端→客户端 JSON-RPC 请求：请求帧形如 `{"jsonrpc":"2.0","id":"req_<32 hex>","method":...,"params":...}`；应答帧按字符串 id 关联到挂起请求并移除等待项；未知/迟到 id 的应答静默忽略；错误对象应答产生结构化 RPC 失败，缺 `result` 视为 `null`。
- 引擎 MUST 在连接关闭、显式取消、服务关停时结算全部挂起出站请求；取消后迟到的应答不得唤醒或覆盖已结算结果；关闭/EOF 的关停顺序先执行服务器关停（取消挂起）再关闭连接，保证关停取消通知仍可写出。
- `fr-sdk` 插件 MUST 提供 `sdk-answerer` 服务（与 `sdk-startup` 并存，方法号互不冲突），并静态注入 `approval` 与 `user-questions`；启动时向两个提供者授予 `sdk-answerer` 调用权并分别注册 approval/question 应答端点，关停时尽力注销；注册失败记录 stderr 诊断且不阻断协议服务。
- 审批桥 MUST 仅在 `initialize` 的 `approvalRequests === true`、服务器未关停、请求 `agent` 归属本服务器（会话记录存在且 agent 存活，或 `subagents#root-of` 的根归属本服务器且存活）时认领请求：向客户端发送 `approval/request`，参数为 `{sessionId, toolName, callId?, reason?}`（缺失字段省略，null 视为缺失）。
- 审批桥 MUST 只接受对象应答中 `outcome` 为 `allowed-once`/`rejected`/`cancelled` 三者之一并回 `{answer: outcome}`；非法应答、RPC 错误、传输断开与关停取消 MUST fail-closed 回 `{answer: unavailable}`；会话处置取消回 `{answer: cancelled}`；未启用或非归属回 `{answer: delegate}`；归属查询的 `UNAUTHORIZED` 错误回 `delegate`，其他内部错误回 `unavailable`。
- 用户问题桥 MUST 逐一转发原始问题数组并生成 `requestId`：请求参数 `{requestId, sessionId, questions}`；仅启用且归属时认领，否则回 `{delegate: true}`；归属查询 `UNAUTHORIZED` 回 `delegate`，其他内部错误回 `PROVIDER_ERROR` 错误回包。
- 用户问题桥 MUST 按 dsh `parseHostAnswer` 校验并规范化宿主应答：`{cancelled: true}` 仅含该键时映射 `ASK_CANCELLED`（消息 `The user dismissed the SDK question`）；否则 `answers` 必须为数组且每项含字符串 `id`、字符串数组 `selected`、可选字符串 `custom`，答案 id 去重后数量等于问题数且覆盖全部问题 id；非法统一回 `BAD_ANSWER`（消息 `SDK host must answer each question id exactly once with selected labels and optional custom text`）；合法时回规范化后的 `{answers}`（丢弃未知字段）；RPC/传输失败回 `PROVIDER_ERROR`（消息 `SDK host could not answer the user question`）。
- 用户问题桥 MUST 在会话处置或服务器关停取消挂起问题时发出 `user-question.cancelled` 通知 `{requestId, sessionId}` 并回 `ASK_ABORTED`（消息 `SDK user question was cancelled`）；用户显式关闭（`{cancelled:true}`）与传输断开不发送该通知。
- `fr-tools-builtin` 用户问题端点链 MUST 在端点载荷中携带调用 `agent`（可缺失），并对端点返回的 `{"error":{"code","message"}}` 作为已认领错误原样传播（已知错误码保留，未知码归 `PROVIDER_ERROR`），不再继续委托；`{"delegate":true}`、传输/解码失败继续委托，`{"cancelled":true}` 仍结算 `ASK_CANCELLED`，`{"answers":[...]}` 仍认领成功。
- `fr-tools-builtin` wire `user-questions` ask MUST 按 `agent#live` 校验 `caller_live`、按已存会话 header origin 校验 `caller_root`（读取失败按 delegated 处理）；探针失败回 `CALLER_NOT_LIVE`，子代理或来源不可读回 `DELEGATED_CALLER`，无 `agent` 请求维持无需 fence，防止其他插件伪造 agent 路由到 SDK 应答桥。
- 已知偏差（记录）：fr 的 approval/user-questions 应答者经同步动态通道端点调用（`sdk-answerer` 的 `call` 入口），等待客户端答复期间宿主按实例锁串行化其他外来入口（含事件回调与通知投递，与 `fr-web-answerer` 同约束）；等待以 200ms 周期探测 activation 存活，teardown 时以关停取消结算而非悬挂；引擎内部的并发挂起请求与响应关联仍完整支持。
- 已知偏差（记录）：`fr-sdk` 静态注入 `approval` 与 `user-questions`（dsh 服务端只监听事件、可选应答者）；自定义 SDK 组合若缺少任一 provider 则 `fr-sdk` 不激活（shipped sdk bundle 均含两行；ABI 无可选注入）。
- 已知偏差（记录）：fr 动态通道不携带每工具 abort signal；挂起的 approval/question 仅在会话处置或服务关停/EOF 时取消（dsh 另可在工具 abort signal 触发时取消并发送 `user-question.cancelled`）；影响=小（工具被单独取消时端点等待至客户端答复或会话结束）。

## Boundaries

### Allowed Changes
- crates/fr-sdk/**
- crates/fr-tools-builtin/**
- crates/fr/tests/**
- crates/*/AGENTS.md
- doc/size-baseline.json
- doc/unwrap-baseline.json
- specs/generated/task-req-fr-phase10-sdk-answerer.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 ACP、CLI、sdk-preset profile、goal-round-driver、session-auto-resume 或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: 引擎出站请求按 id 关联响应并忽略迟到帧
  Test:
    Package: fr-sdk
    Filter: engine::tests::outbound_requests_correlate_responses_and_ignore_late_frames
  假设 服务器同时发起多个出站请求并写入记录 writer
  当 客户端按不同顺序返回应答、包含错误对象与未知/重复 id
  那么 每个挂起请求收到自身结果，错误对象映射为 RPC 失败，缺 result 视为 null，未知与迟到应答不改变已结算结果

Scenario: 引擎出站请求在取消、断开与连接关闭时结算
  Test:
    Package: fr-sdk
    Filter: engine::tests::outbound_requests_settle_on_cancel_close_and_close_connection
  假设 三个挂起出站请求分别被显式取消、连接关闭与服务器关停取消
  当 等待各自结果并随后投递迟到应答
  那么 取消返回 Cancelled 原因，断开/关闭返回 Transport 失败，关停返回 Shutdown 取消，且迟到应答被忽略

Scenario: 审批桥转发归属会话并映射三种结果
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::approval_bridge_forwards_owned_sessions_and_maps_outcomes
  假设 approvalRequests 已启用且 SDK 会话存活
  当 审批应答端点收到请求且客户端分别答复 allowed-once、rejected、cancelled
  那么 每个客户端帧方法为 approval/request、参数仅含 sessionId/toolName 及存在的 callId/reason，并回 {answer: outcome}

Scenario: 审批桥对非法答复与传输失败 fail-closed
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::approval_bridge_fails_closed_for_invalid_and_broken_transports
  假设 客户端返回 null、{}、allow-always、布尔 outcome、JSON-RPC 错误或连接关闭
  当 审批应答端点等待答复
  那么 所有情形均回 {answer: unavailable}，不产生授权

Scenario: 审批桥委托未启用与非归属会话并区分归属查询错误
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::approval_bridge_delegates_and_classifies_ownership_errors
  假设 approvalRequests 未启用、会话未归属、子代理根归属、root-of 返回 UNAUTHORIZED 或其他错误
  当 审批应答端点处理请求
  那么 未启用/非归属/UNAUTHORIZED 回 delegate 且不发送客户端请求，内部归属错误回 unavailable，子代理根归属则转发

Scenario: 问题桥转发原问题并校验宿主答复
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::question_bridge_forwards_questions_and_validates_host_answers
  假设 userQuestions 能力已启用且会话归属
  当 客户端分别返回合法 answers（含 custom 与额外字段）、cancelled:true 与多种非法答复
  那么 请求 params 含新生成 requestId、sessionId 与原 questions；合法答复规范化后返回，取消映射 ASK_CANCELLED，非法统一映射 BAD_ANSWER

Scenario: 问题桥映射宿主错误与取消通知
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::question_bridge_maps_errors_and_emits_cancellation
  假设 客户端返回 JSON-RPC 错误、传输断开、会话处置取消或服务器关停取消
  当 问题桥等待并结算
  那么 RPC/传输失败回 PROVIDER_ERROR，取消回 ASK_ABORTED 并向客户端发送 user-question.cancelled{requestId,sessionId}

Scenario: 问题桥委托未启用、无 agent 与非归属会话
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::question_bridge_delegates_for_foreign_and_disabled_hosts
  假设 userQuestions 未启用、请求缺 agent、会话非归属或 root-of 查询失败
  当 问题应答端点处理请求
  那么 未启用/缺 agent/非归属/UNAUTHORIZED 回 delegate 且不发送客户端请求，其他归属查询错误回 PROVIDER_ERROR

Scenario: 关停与会话处置结算挂起应答者请求
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::pending_answerer_requests_settle_on_shutdown_and_disposal
  假设 审批与问题请求正在等待客户端响应
  当 会话处置通知到达后再触发关停
  那么 会话处置令审批回 cancelled、问题回 ASK_ABORTED 并发送取消通知；关停令审批回 unavailable、问题回 ASK_ABORTED；等待线程均被唤醒且不悬挂

Scenario: 应答端点注册授予并在关停时注销
  Test:
    Package: fr-sdk
    Filter: server::answerer_tests::answerer_registration_grants_and_installs_endpoints
  假设 脚本链接记录 grant 与 require 调用
  当 执行应答端点注册与关停清理
  那么 先向 approval 与 user-questions 授予 sdk-answerer，再注册两个端点方法并保存 token，关停时对两个 token 调用 unregister-answerer

Scenario: 问题端点链携带 agent 并传播声明错误
  Test:
    Package: fr-tools-builtin
    Filter: user_question_endpoints_carry_agent_and_propagate_claimed_errors
  假设 端点链收到 agent 与问题批，脚本端点返回 error 回包、delegate、cancelled 或 answers
  当 answer_via_endpoints 分发
  那么 载荷携带 agent 与原问题，error 回包作为已认领错误原样传播且不再询问后续端点，delegate/传输失败继续委托，cancelled 与 answers 行为保持

Scenario: 真实入口装配下用户问题应答桥完成工具调用
  Test:
    Package: fr
    Filter: sdk_flow_bridges_user_questions_over_the_wire
  假设 SDK profile 真实装配，模型调用 ask_user_question，客户端在 initialize 声明 userQuestions 能力
  当 客户端收到 user-question/ask 并回传答案批次
  那么 请求携带 sessionId、requestId 与原问题，工具调用以答复完成且 session/wait 返回空结果，进程正常退出

Scenario: wire ask 校验调用者存活与根归属
  Test:
    Package: fr-tools-builtin
    Filter: wire_ask_caller_seams_validate_liveness_and_root
  假设 脚本宿主对不同 agent 分别返回存活/不存活、root/subagent header 与读取失败
  当 ask_caller_seams 解析调用者事实
  那么 无 agent 放行；不存活回 caller_live=false；存活 root 为真；subagent 与来源读取失败为 caller_root=false
