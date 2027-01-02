spec: task
name: "ACP 服务器入口"
tags: [requirements, generated-draft, acp, entry, protocol]
satisfies: [REQ-FR-ACP]
---

## Intent

ACP 让外部编辑器/客户端接入。fly-rafter 遵循 ACP v1（对齐 dsh @agentclientprotocol/sdk@1.4.0 行为），stdio JSON-RPC，一连接多会话并行。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- MUST 遵循 ACP v1：stdio JSON-RPC，stdout 只承载协议流量；一连接多会话并行；`agentInfo` 为 `fly-rafter-acp/0.0.1`。
- 方法面 MUST 对齐 dsh packages/acp/acp/README.md Protocol contract：initialize（通告 v1 + session/list/resume/close + Streamable HTTP MCP）、authenticate（直接成功）、session/new（新建持久会话；workspace 与 stdio/HTTP MCP 先校验后发布；返回完整配置选项态）、session/list（持久可恢复根会话 newest-first 分页）、session/resume（恢复非活动持久会话，不重放旧更新）、session/close（静默取消 → 排干更新 → 子孙处置 → 持久化 flush → 处置该会话 scope）、session/set_config_option（model / reasoning_effort，返回完整结果态）、session/prompt（每会话同时仅一个 in-flight prompt；text/resource-link/受支持图片；settlement 等根与子孙全部完成）、session/cancel 与 $/cancel_request（未知 id no-op）。
- 下行 MUST：session/update（每会话串行：已提交助手消息/thought、通用工具生命周期、配置变化、context 用量；不含原始 provider delta/重试/专有呈现）；session/request_permission（一次性 allow/reject，客户端可自动应答）。
- 映射 MUST：一个 ACP session = 一个持久 agent+session；模型选择以会话记录的 `modelSelection` 投影（`pending ?? lastUsed`，否则部署配置兜底）为唯一状态，prompt 准入只用其做图片路由校验而不整 turn pin；选项变更写 live 选项并追加 `model/selection`，从下一个 model step（含当前 turn 的 tool continuation）生效，已准备 step 与重试保留捕获选择。
- MUST NOT 支持（与 dsh 一致）：session/load、删除、fork、额外目录、SSE/ACP-transport MCP、modes、commands、plans、terminals、客户端文件系统操作、elicitation。
- 配置 MUST：provider / model / `session-list-page-size`（默认 100）。
- 生命周期细则 MUST：image 能力条件通告且 audio 与 embeddedContext 恒 false；resume 要求 cwd realpath 物理等同，接受普通 fork 并排除 `origin: subagent`，恢复会话记录的选择（`pending ?? lastUsed`，否则部署兜底；记录选择无 effort 即 provider default，不回落日志请求头 effort）；list 游标 base64url canonical 防伪并支持 cwd 过滤；prompt 准入期两次 agent 存活校验；config id 仅 model 与 reasoning_effort；更新经 outputTail promise 链每会话串行、交付失败仅记 outputError 不阻断；settlement 循环 race（whenIdle 对 cancelled）（dsh index.ts:180-335,479-506; session.ts:78-94,246-565）。
- 协议引擎 MUST：ACP v1 换行分隔 JSON-RPC over stdio；首包必须为 `initialize` 请求（非 initialize 的首包或首包为通知/响应 → 错误后关闭连接）；坏 JSON 回 `-32700`、非对象帧回 `-32600`、未注册方法回 `-32601`、handler 失败回 `-32603`；`$/cancel_request{requestId}` 中止对应在途请求并回 `-32800`，未知 id no-op；v1 不启用 JSON-RPC 批量；`initialize` 的 protocolVersion 协商为「客户端请求 >= 1 选 v1」。
- MCP 声明与会话隔离 MUST：session/new 与 session/resume 的 mcpServers 先校验后挂载（stdio 绝对 command、http(s) URL、env/header 合法性与去重、名称归一后重复拒绝、SSE/ACP transport 拒绝）；挂载只属于该会话（跨会话同名服务器互不可见、各自独立）；close 只卸载该会话的服务器且邻居会话不受影响；校验或挂载失败回滚未发布 agent 并以 invalidParams/internal 失败。
- 入口 MUST：`fr acp` profile 启动 ACP 服务器；`--help` 打印用法后退出且不启动 transport；stdin EOF 触发静默收尾退出；stdout 全程只承载协议流量。
- 2026-11-10 用户裁 Q1A：会话作用域工具层——工具注册可携带 owner 会话；模型可见 schema 投影、执行解析与 PTC 枚举按调用方会话过滤；fr-mcp 增 mount/unmount `{sessionId, servers}` 服务面，同名 MCP 服务器跨会话独立，close 注销本会话全部服务器（fr-mcp-resources hub 的服务器注册同样按会话键隔离）。
- 2026-11-10 用户裁 Q2A：agent 服务增 SET_OPTIONS（对后续 turn 生效）与 followup 携带 selection（claim 时 pin、turn/end 释放）；STATUS 附加路由字段供目录回读；并发变更按接收顺序串行。（0.4 对齐后由会话记录选择与下一 model step 生效取代 ACP 的整 turn pin。）
- 2026-11-10 用户裁 Q3A：agent 服务增 DISPOSE `{sessionId}`（取消、等 idle、flush、retire 会话 realm）；subagents 服务增 DRAIN_DESCENDANTS（子孙 child-first 排干）；close 顺序 = 静默取消 → 排干更新 → 子孙处置 → 持久化 flush → 处置会话 scope。
- 2026-11-10 用户裁 Q4A：session-persistence 增 PERSISTED_REQUEST_HEADER `{id}`（冷日志最后一条 request/header）；resume 选择 = 日志记录路由优先、部署配置回落（dsh selectionFor 1:1）。（0.4 对齐后 resume 以会话记录的 `modelSelection` 为唯一状态，不再回落日志请求头 effort。）
- 2026-11-10 用户裁 Q11A：MCP 运行时挂载面由新单实例插件 fr-mcp-mount 提供（provide `mcp`：mount/unmount `{sessionId, servers}`）；连接核心抽入共享 rlib fr-mcp-core（PRD 4.5 已增列）；fr-mcp 静态连接行不变，作用域参数为 None。
- 2026-11-10 用户裁 Q12A：system-prompt 增会话作用域 section（注册/注销带 sessionId；assembly 只纳入本会话的 scoped sections）；动态 MCP 与资源 hub 的 `mcp:<server>`/`mcp-resource-servers` 段按会话注册。
- 2026-11-10 用户裁 Q5A：ACP wire 类型、方法常量、ndjson 帧引擎与错误码集中于 fr-wire 的 acp 模块，fr-acp 与 fr-subagent-acp 共用；`@agentclientprotocol/sdk@1.4.0` 的 schema.json 作为冻结 fixture 入 `crates/fr/tests/fixtures/acp/`（含出处与 sha256），一致性由全帧校验测试证明。
- 2026-11-10 用户裁 Q9A：验收客户端 = Rust ACP 客户端（fr-subagent-acp 的客户端引擎）驱动真实 `fr acp` 进程；双向全部帧通过 SDK 1.4.0 schema 校验，Node SDK 不进四关门。
- 入口决策：`fr acp` 为 profile 名（决策 27/Q1A 同构）；EntryKind::Acp + acp bundle（headless 行集 + acp-entry，无 fr-commands）+ `acp/exit` 退出事件；fr-acp rail 键 provider/model/session-list-page-size（默认 100）。
- 会话模型：一个 ACP session = 持久 agent+session；会话 realm 仍由 fr-agent-loop 在 CREATE 时自建；fr-acp 只经服务面驱动，不引入 dsh scope 全栈；模型配置选项目录来自 llm 服务的 LIST_PROVIDERS/LIST_MODELS 与精确模型 RESOLVE_MODEL_INFO，选值为 `[provider,model]` 的 JSON 串，reasoning 空串为 Provider default（仅当模型无 defaultEffort）。

## Boundaries

### Allowed Changes
- crates/fr-acp/**（主 crate：ACP v1 协议引擎、会话管理、模型控制、MCP 挂载、审批桥、入口）
- crates/fr-wire/**（acp 协议模块：方法/帧/错误码/更新 DTO + ndjson 引擎；新增服务选择子）
- crates/fr-agent-loop/**（SET_OPTIONS/DISPOSE/PIN 会话面与 followup selection 载体）
- crates/fr-session/**（PERSISTED_REQUEST_HEADER 冷日志读取面）
- crates/fr-tools/**（会话作用域工具层：注册/可见性/执行解析；WIRE_SCHEMAS/LIST_ALL 会话参数）
- crates/fr-ptc/**（run_code 的会话作用域工具枚举）
- crates/fr-mcp/**（connection 插件的会话作用域注册；静态行保持无作用域）
- crates/fr-mcp-core/**（Q11A 新共享 rlib：连接核心 + wire seams）
- crates/fr-mcp-mount/**（Q11A 新插件：单实例 mount/unmount 服务面）
- crates/fr-mcp-resources/**（hub 服务器注册/routing/说明段的会话键隔离）
- crates/fr-system-prompt/**（Q12A 会话作用域 section）
- crates/fr-attachment/**（批量图片保存与 READ_IMAGE 回读）
- crates/fr-llm/**（LIST_PROVIDERS/LIST_MODELS 目录面）
- crates/fr-subagent/**（DRAIN_DESCENDANTS 消费面）
- crates/fr-config/**（EntryKind::Acp、acp bundle、shipped names）
- crates/fr-schema/**（fr-acp rail 声明）
- crates/fr/**（宿主入口选择/退出监听/acp e2e）
- crates/fr/tests/**（进程级 e2e、schema 一致性测试）
- crates/fr/tests/fixtures/acp/**（SDK 1.4.0 schema fixture 与出处说明）
- scripts/**（schema 冻结/校验辅助脚本，如需）
- Cargo.toml（workspace 成员 fr-acp）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: initialize 通告与 stdout 纯净
  Test: the_client_engine_drives_a_real_acp_session_with_schema_valid_frames
  当 ACP 客户端执行 initialize 时
  那么 响应通告 v1 与能力面，agentInfo 为 fly-rafter-acp 斜杠版本，且 stdout 无协议外流量

Scenario: session/new 先校验后发布
  Test: new_session_refuses_before_publishing_invalid_declarations
  假设 客户端携带 workspace 与 stdio/HTTP MCP 配置
  当 调用 session/new 时
  那么 先校验后发布，返回完整配置选项态

Scenario: 每会话仅一个 in-flight prompt
  Test: a_second_prompt_is_refused_while_one_is_in_flight
  假设 某会话已有进行中的 prompt
  当 第二个 session/prompt 到达该会话时
  那么 第二个被拒绝

Scenario: cancel 未知 id no-op
  Test: authenticate_succeeds_and_cancel_of_an_unknown_id_is_a_no_op
  当 session/cancel 或 $/cancel_request 携带未知 id 时
  那么 no-op 且不报错

Scenario: set_config_option 返回结果态
  Test: set_model_and_reasoning_return_the_resulting_state
  当 session/set_config_option 修改 model 或 reasoning_effort 时
  那么 返回修改后的完整结果态

Scenario: resume 不重放旧更新
  Test: resume_restores_the_recorded_selection_without_replaying_updates
  假设 持久会话已有历史更新
  当 session/resume 时
  那么 恢复成功且不重放 resume 前的更新

Scenario: close 排干并处置
  Test: close_cancels_drains_flushes_and_disposes_in_order
  假设 会话正在运行且有子代理
  当 session/close 时
  那么 静默取消、排干更新、处置子孙、flush 持久化并处置该会话 scope

Scenario: session/update 每会话串行
  Test: prompt_settles_end_turn_and_delivers_the_assistant_update
  假设 同一会话产生多个更新
  当 下行时
  那么 按序串行下发，且不含原始 provider delta 与重试细节

Scenario: request_permission 一次性
  Test: approval_asks_gate_and_round_trip_through_the_client
  假设 工具需要审批
  当 session/request_permission 下行时
  那么 客户端一次性 allow 或 reject 即结算

Scenario: 记录选择在下一个 model step 生效
  Test:
    Package: fr-agent-loop
    Filter: a_mid_turn_selection_switch_reaches_the_following_step
  假设 prompt 准入时记录选择为模型 A
  当 turn 运行中配置改为模型 B 并进入下一个 model step（含 tool continuation）
  那么 已准备 step 及其重试保留捕获的模型 A，下一个 model step 使用模型 B

Scenario: 不支持的方法被拒
  Test: an_unknown_method_answers_minus_32601_with_the_method_data
  当 调用 session/load、modes、commands 或 elicitation 等不支持面时
  那么 返回不支持，不提供部分实现

Scenario: session/list 分页与页大小
  Test: list_sessions_filters_and_pages_newest_first
  假设 存在多个持久根会话且页大小配置为默认 100
  当 调用 session/list 时
  那么 newest-first 返回且受页大小约束

Scenario: authenticate 直接成功
  Test: authenticate_succeeds_and_cancel_of_an_unknown_id_is_a_no_op
  当 客户端调用 authenticate 时
  那么 直接成功返回

Scenario: 一连接多会话并行
  Test: two_sessions_prompt_concurrently_on_one_connection
  假设 同一连接已建立两个会话且会话 A prompt 进行中
  当 会话 B 发起 prompt 时
  那么 B 正常执行，不受 A 阻塞

Scenario: resume 的 cwd 与记录选择
  Test: resume_restores_the_recorded_selection_without_replaying_updates
  假设 持久会话记录于另一 cwd，或记录过 modelSelection（含仅 pending 无请求头）
  当 resume 时
  那么 cwd 物理不等同即拒绝；恢复会话记录的模型选择（不回落日志请求头 effort）且不重放旧更新

Scenario: 游标防伪
  Test: cursors_round_trip_canonically_and_refuse_tampering
  假设 客户端提交被篡改的 list 游标
  当 session/list 分页时
  那么 canonical 校验失败即拒绝

Scenario: ACP initialize 契约
  Test: the_client_engine_drives_a_real_acp_session_with_schema_valid_frames
  假设 标准 ACP 客户端连接
  当 调用 initialize 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP authenticate 契约
  Test: authenticate_succeeds_and_cancel_of_an_unknown_id_is_a_no_op
  假设 标准 ACP 客户端连接
  当 调用 authenticate 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP session/new 契约
  Test: new_session_publishes_with_the_complete_config_options
  假设 标准 ACP 客户端连接
  当 调用 session/new 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP session/list 契约
  Test: list_sessions_refuses_tampered_cursors_and_filters_by_cwd
  假设 标准 ACP 客户端连接
  当 调用 session/list 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP session/resume 契约
  Test: resume_restores_the_recorded_selection_without_replaying_updates
  假设 标准 ACP 客户端连接
  当 调用 session/resume 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP session/close 契约
  Test: close_cancels_drains_flushes_and_disposes_in_order
  假设 标准 ACP 客户端连接
  当 调用 session/close 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP session/set_config_option 契约
  Test: set_model_and_reasoning_return_the_resulting_state
  假设 标准 ACP 客户端连接
  当 调用 session/set_config_option 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP session/prompt 契约
  Test: prompt_settles_end_turn_and_delivers_the_assistant_update
  假设 标准 ACP 客户端连接
  当 调用 session/prompt 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP session/cancel 契约
  Test: cancel_settles_the_cancelled_reason_and_releases_the_slot
  假设 标准 ACP 客户端连接
  当 调用 session/cancel 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: ACP $/cancel_request 契约
  Test: cancel_request_answers_minus_32800_once_and_drops_the_late_result
  假设 标准 ACP 客户端连接
  当 调用 $/cancel_request 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Scenario: resume 接受普通 fork 并拒绝活跃与子代理
  Test: resume_refuses_active_sessions_and_subagents_but_admits_ordinary_forks
  假设 目标会话分别为活跃或 activating、origin 为 subagent、普通 fork
  当 session/resume 时
  那么 活跃或 activating 与子代理会话以 invalidParams 拒绝；普通 fork 照常恢复

Scenario: list 过滤与同刻决胜
  Test: list_sessions_filters_and_pages_newest_first
  假设 会话集合含活跃、子代理、普通 fork、cwd 缺失或非绝对与会话
  当 session/list 时
  那么 活跃、子代理与不可恢复行被过滤，普通 fork 保留；createdAt 降序、同刻按 id 字节序决胜

Scenario: prompt 图片准入
  Test: images_require_the_advertised_capability_canonical_base64_and_route
  假设 prompt 含图片而能力未通告 image、或 base64 非 canonical
  当 准入校验时
  那么 以 invalidParams 拒绝；单 in-flight 冲突亦为 invalidParams

Scenario: request_permission 门控与排干
  Test: approval_asks_gate_and_round_trip_through_the_client
  假设 权限请求非本会话所有或缺 callId
  当 拦截结算时
  那么 不下行客户端、按 unavailable fail-closed；合法请求先 drainUpdates 再下行，选项为 allow-once 与 reject-once；configOptions 请求亦经 outputTail 串行化，未知 config id 报错

Scenario: 首包必须为 initialize
  Test: a_non_initialize_first_request_is_refused_and_closes
  假设 连接建立后首包是 session/new 请求或通知
  当 帧到达时
  那么 以 invalidRequest 拒绝并关闭连接，不注册任何 handler

Scenario: 帧与 handler 错误码族
  Test: a_parse_error_answers_minus_32700_with_a_null_id_and_reading_continues
  假设 客户端发送坏 JSON 行、非对象帧、未知方法、handler 抛错
  当 分别处理时
  那么 依次回 -32700、-32600、-32601、-32603

Scenario: $/cancel_request 与 session/cancel
  Test: cancel_request_answers_minus_32800_once_and_drops_the_late_result
  假设 在途请求 id 收到 $/cancel_request，另有未知 id 与无 prompt 的 session/cancel
  当 结算时
  那么 在途请求以 -32800 中止、未知 id no-op；session/cancel 无 prompt 时取消自主工作且未知会话 no-op

Scenario: MCP 声明先校验后发布
  Test: new_session_refuses_before_publishing_invalid_declarations
  假设 session/new 携带非法 command、非绝对 URL、重复名称或非法 header
  当 调用时
  那么 以 invalidParams 拒绝且不发布 agent，会话不出现在 list 中

Scenario: 同名服务器跨会话隔离
  Test: scoped_names_are_independent_across_sessions
  假设 两个会话各自挂载同名 MCP 服务器
  当 分别列出模型可见工具时
  那么 各自只看到本会话挂载的服务器工具，互不可见

Scenario: close 只卸载本会话
  Test: close_unmounts_only_the_closing_session
  假设 两个会话各挂载 MCP 服务器且 A 被 close
  当 B 继续 prompt 时
  那么 A 的服务器已卸载、B 的服务器仍可用

Scenario: fr acp 入口与 --help
  Test: acp_help_prints_usage_and_exits_zero
  当 执行 fr acp --help 时
  那么 打印用法并以 0 退出，不启动 transport，stdout 只有用法文本

Scenario: stdin EOF 收尾
  Test: acp_with_closed_stdin_shuts_down_quietly
  假设 客户端关闭 stdin
  当 服务器收尾时
  那么 静默取消在途工作、flush 持久化并以 0 退出，stdout 无协议外字节

Scenario: 配置选项目录与并发变更
  Test: concurrent_sets_serialize_on_the_selection
  假设 会话配置项由 live provider/model 目录与精确模型 reasoning 项构成
  当 并发提交两次 set_config_option 且首个 prompt 正在运行
  那么 变更按接收顺序串行应用，已准备 step 保留捕获选择，下一个 model step（含当前 turn 的 tool continuation）使用最后记录的选择

Scenario: 更新交付失败不阻断结算
  Test: an_update_delivery_failure_fails_the_settlement_with_the_output_error
  假设 客户端拒收 session/update 通知
  当 prompt 结算时
  那么 turn 正常完成（仅记 outputError），后续更新继续按序交付

Scenario: assistant 图片回读
  Test: assistant_images_read_back_from_the_attachment_store
  假设 已提交助手消息含图片附件
  当 下行 session/update 时
  那么 从附件存储回读并校验后以 base64 图片块交付

Scenario: 验收客户端全帧 schema 校验
  Test: the_client_engine_drives_a_real_acp_session_with_schema_valid_frames
  假设 Rust ACP 客户端驱动真实 fr acp 进程完成 initialize、new、prompt、update、permission、close
  当 抓取双向全部帧时
  那么 每帧通过 @agentclientprotocol/sdk@1.4.0 schema 校验且 stdout 无协议外字节

## Questions

- Source trace: doc/prd.md#18.3: ACP 协议契约级规格, confidence: high（契约级；方法字段细节以 dsh ACP README 为权威）, doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）, `@agentclientprotocol/sdk@1.4.0`（deepseek-harness/pnpm-lock.yaml:16111 版本锚）：ndjson 帧、首包 initialize、错误码、$/cancel_request、schema.json 方法面（REQ-FR-ACP-8）, dsh `packages/acp/acp/tests/bridge.spec.ts`：同名 MCP 服务器跨会话隔离、close 隔离邻居（REQ-FR-ACP-9）
- Replace pending test selectors with real test names before lifecycle verification.
