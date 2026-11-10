spec: task
name: "SDK JSON-RPC 服务器入口"
tags: [requirements, generated-draft, sdk, entry, protocol]
satisfies: [REQ-FR-SDK]
---

## Intent

SDK 以协议即契约方式暴露运行时：换行分隔 JSON-RPC 2.0 over stdio；不提供官方客户端 SDK（含 Python SDK 裁剪，用户裁决）。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- 传输 MUST：换行分隔 JSON-RPC 2.0 over stdio；帧规则对齐 dsh protocol/src/transport.ts（有 id+method 为请求、仅 id 为响应、仅 method 为通知；malformed 行忽略；handler 失败变错误帧）；错误码 MUST（勘误同步，源码 transport.ts:226-237 + server.ts:374-375）：SDK 方法面恒有 handler，未知方法经 default handler 抛普通 Error 得 **-32603**；-32601 仅出现在 transport 层未装配 handler 时；handler 内部错误同为 -32603；对端错误透传 wire code + data。
- 请求方法 MUST 全集：initialize（cwd/provider/model/reasoningEffort?/maxTokens? → serverInfo: {name: 'fly-rafter-sdk-runtime', version: CARGO_PKG_VERSION}）；session/prompt（sessionId 未知 id 惰性创建；contentBlocks 支持文本与图片块 `{type:'image', data: base64, mimeType: png/jpeg/webp/gif}` 经 durable attachment store 准入、无 store 则拒绝 → messageId；同一会话重叠 prompt 排队不互相阻塞）；session/resume（不存在或被占用则拒绝、绝不创建替代会话；仅恢复不入队 prompt，恢复使用 initialize 确立的路由但保留存储的会话身份与目录）；session/wait（等该会话及托管子孙全部结束；从不创建）；session/working-directory/get 与 set（未知 id 同样惰性创建且不启动模型 turn）；shutdown（进程级；协议内无 session/close，协议亦无 cancel 面——在途 turn 不因客户端放弃而中断）。
- 下行通知 MUST 全集：session.event {sessionId, event}（运行时内所有会话含子孙的完整事件逐条实时下发、服务端不过滤——过滤是客户端职责；resume 后历史事件不补发、只报新提交事件；未知事件类型按信封 {type,seq,time,data,ignorable?} 透传不拒不解释）；session.status {sessionId, status: idle|running}（状态转发不归属 turn 结果）；subagent.started {parentSessionId, childSessionId}；subagent.finished {provider, agentId, parentSessionId, childSessionId, status: ok|error, stopReason, lastAssistantMessage?}（仅 local 子女；已提交通知先于 session/wait 响应到达同一传输）。
- serverInfo.name MUST 为 `fly-rafter-sdk-runtime`（wire 稳定，一经发布不改）；serverInfo.version MUST 为 fr 自身 CARGO_PKG_VERSION（2026-11-10 裁决 48；dsh 恒字面量 '0.0.1'，协议无版本协商、客户端不校验）。
- MUST NOT 提供官方客户端 SDK；MUST NOT 交付 Python SDK（协议即契约，调用方自行封装）。
- 语义细则 MUST：请求 id 由客户端生成（`req_<uuid>` 格式，dsh transport.ts:122），服务端原样回显；params 非对象坍缩为空对象；subagent.finished 仅 local 子女；max-tokens 仅 maxTokensAsSuccess 才计 ok（默认 false）；initialize 为就绪边界——装配 settle 后才应答、未完成前 prompt/resume/工作目录三族一律拒绝，无适配器仅 deepseek-official 允许 fallback 并路由预检、已注册适配器不重挂、非 deepseek 无适配器直接拒绝；并发 prompt 的会话创建去重合并；wait 从不创建会话且退出有 failure 则抛；shutdown 单飞逆序 dispose、竞速关停只退出一次、在途 resume 完成后才释放（dsh server.ts:73-76,155-189,240-257,298-334,349-355,374-375）。
- Q1A（裁决 48）：max-tokens-as-success 装配默认=shipped 语义——bundle sdk-entry 行走 env 映射（FR_MAX_TOKENS_AS_SUCCESS unset→true、给定则 JSON.parse、非法值装配编译期拒绝）；fr-schema rail 默认 false 不变（dsh server/src/index.ts:35-37 同构）
- crate 形态=cdylib+rlib 双输出（fr-acp 判例同款）；descriptor inject [agent, working-directory, attachments, llm, subagents]（2026-11-10 裁决 49 Q2A：dsh descriptor 只列 ['agents','workingDirectory'] 系 cordis ctx.get 无声明强制，dougong require 未声明即 STATUS_UNDECLARED——图片准入需 attachments、路由预检需 llm、子孙探针需 subagents），listen 五事件=session/event、agent/error、agent/status、subagent/start、subagent/end（裁决 49 Q1A：dsh server.ts 五订阅 1:1，agent/error 为 wait 活 failure 语义所必需；session/created 不在列——subagent.started 由 subagent/start 首边派生，fr-sdk 按 childId 去重，委派与 fork 同路径覆盖，等同 dsh created+header.parentSession 的进程内覆盖面）
- parentSessionId 载体（2026-11-10 裁决 49 Q3B）：fr-subagent 的 subagent/start|subagent/end payload 增 fr-additive `parent` 字段（dsh scoped-carrier parent 的 wire 载体）；fr-subagent 创建边 START 发射先于初轮输入入队（dsh announce 时序 1:1）；fr-sdk 按 childId 去重取首条 START 为 started 边、END 为 finished 边
- 装配=EntryKind::Sdk + bundles/sdk/fr.patch.yml（headless 行集+sdk-entry 行；无 mcp-mount——18.4 方法表无挂载面）+ 宿主 `fr sdk` 入口与 exit 监听（headless/acp 判例同款）
- dsh fallback 挂载（server.ts:170-173）=fr 组合等价：bundle llm-primary 行恒在则 deepseek-official 恒有适配器，行为等价非偏差
- e2e 载体=crates/fr/tests 进程级 sdk_flow（mock SSE+ndjson 驱动客户端写在测试内；SDK 协议无 schema 真源，帧钉测手写）

## Boundaries

### Allowed Changes
- crates/fr-sdk/**
- crates/fr-config/**
- crates/fr-schema/**
- crates/fr/**
- crates/fr/tests/**
- crates/fr-subagent/**（裁决 49 Q3B：parent 字段与创建边时序前移）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: initialize 返回 serverInfo
  Test: initialize_answers_the_wire_stable_serverinfo
  当 发送 initialize 请求时
  那么 响应含 name 为 fly-rafter-sdk-runtime 的 serverInfo 与版本号

Scenario: 未知方法 -32603
  Test: an_unknown_method_answers_minus_32603_never_minus_32601
  当 发送未定义方法请求时
  那么 default handler 抛普通 Error，返回错误码 -32603 的错误帧（-32601 仅 transport 层未装 handler 时出现）

Scenario: handler 抛错 -32603
  Test: a_handler_failure_answers_minus_32603_with_the_message
  假设 某方法 handler 内部出错
  当 该请求被处理时
  那么 返回错误码 -32603 的错误帧

Scenario: malformed 行忽略
  Test: a_malformed_line_is_ignored_with_no_answer_and_reading_continues
  当 输入流中出现无法解析的行时
  那么 忽略该行并继续服务

Scenario: prompt 未知会话惰性创建
  Test: prompt_lazily_creates_and_queues_a_followup_with_the_route
  假设 session/prompt 携带未知 sessionId
  当 处理该请求时
  那么 惰性创建会话并返回 messageId 入队回执

Scenario: 重叠 prompt 排队
  Test: prompt_lazily_creates_and_queues_a_followup_with_the_route
  假设 同一会话已有在途 turn
  当 再对同一会话发送 session/prompt
  那么 请求入队返回新 messageId，两个 turn 串行不互相阻塞；并发首帧 prompt 的会话创建去重合并为同一会话

Scenario: resume 拒绝不存在与占用
  Test: resume_refuses_an_open_or_occupied_session_and_never_replays
  假设 目标会话不存在或正被占用
  当 session/resume 时
  那么 拒绝该请求

Scenario: working-directory 相对解析
  Test: working_directory_lazily_creates_and_answers_the_directory
  假设 session/working-directory/set 携带相对路径
  当 处理时
  那么 相对于当前工作目录解析并返回新 cwd

Scenario: working-directory 未知会话惰性创建
  Test: working_directory_lazily_creates_and_answers_the_directory
  假设 session/working-directory/get 携带未知 sessionId
  当 处理时
  那么 惰性创建该会话并返回 cwd，且不启动任何模型 turn

Scenario: wait 等待全部子孙
  Test: sdk_wait_covers_managed_descendants
  假设 主会话 spawn 了子代理会话
  当 对主会话调用 session/wait 时
  那么 等待主会话与全部托管子孙结束才返回

Scenario: shutdown 进程级
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  当 调用 shutdown 时
  那么 进程级关停且协议内无 session/close

Scenario: 事件与状态通知实时下发
  Test: the_worker_forwards_status_and_events_verbatim
  假设 运行时内有活动会话与子孙会话
  当 事件与状态变化时
  那么 session.event 逐条实时下发且含子孙会话，session.status 在 idle 与 running 间正确切换

Scenario: resume 历史不补发
  Test: resume_refuses_an_open_or_occupied_session_and_never_replays
  假设 目标会话已有历史事件
  当 session/resume 完成后产生新事件
  那么 仅新提交的事件经 session.event 下发，历史事件不再补发

Scenario: 通知先于 wait 响应
  Test: sdk_wait_covers_managed_descendants
  假设 会话事件与 session/wait 同时在途
  当 wait 返回时
  那么 已提交的通知先于该响应到达同一传输

Scenario: 未知事件类型透传
  Test: the_worker_forwards_status_and_events_verbatim
  假设 运行时产生未知 type 的事件
  当 转发 session.event 时
  那么 按信封字段原样透传，不拒绝也不解释

Scenario: subagent 生命周期通知
  Test: sdk_wait_covers_managed_descendants
  假设 主会话 spawn 子代理并结束
  当 子代理开始与结束时
  那么 下行 subagent.started 与 subagent.finished 通知

Scenario: status 转发不归属结果
  Test: the_worker_forwards_status_and_events_verbatim
  假设 某 turn 以错误结算
  当 session.status 转发时
  那么 状态通知只反映 idle|running，不携带也不归属该 turn 的结果

Scenario: 仓库不提供客户端 SDK 产物
  Test: no_official_client_sdk_artifacts_exist
  当 检查交付物清单时
  那么 不存在官方客户端 SDK 与 Python SDK 产物

Scenario: 图片块经 attachment store
  Test: image_blocks_are_replaced_by_their_durable_references_in_order
  假设 session/prompt 的 contentBlocks 含 png/jpeg/webp/gif 图片块
  当 处理该请求时
  那么 图片经 durable attachment store 准入并进入消息

Scenario: 无 attachment store 时图片拒绝
  Test: image_blocks_are_replaced_by_their_durable_references_in_order
  假设 装配中不存在 attachment store
  当 session/prompt 的 contentBlocks 含图片块
  那么 该请求被拒绝，图片不进入消息

Scenario: serverInfo 名称冻结
  Test: initialize_answers_the_wire_stable_serverinfo
  假设 SDK 服务器多次版本迭代
  当 检查 serverInfo.name 常量时
  那么 恒为 fly-rafter-sdk-runtime 且 wire 层一经发布不改动

Scenario: local 过滤与 maxTokens 结算
  Test: the_finished_notification_maps_the_end_payload
  假设 子代理含非 local 来源且 turn 以 max-tokens 结束
  当 下行 subagent.finished 与状态结算时
  那么 非 local 不发 finished；max-tokens 默认计 error

Scenario: SDK initialize 契约
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 JSON-RPC 客户端连接
  当 调用 initialize 时
  那么 行为与 PRD 18.4 表逐字一致

Scenario: SDK session/prompt 契约
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 JSON-RPC 客户端连接
  当 调用 session/prompt 时
  那么 行为与 PRD 18.4 表逐字一致

Scenario: SDK session/resume 契约
  Test: resume_refuses_an_open_or_occupied_session_and_never_replays
  假设 JSON-RPC 客户端连接
  当 调用 session/resume 时
  那么 行为与 PRD 18.4 表逐字一致

Scenario: SDK session/wait 契约
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 JSON-RPC 客户端连接
  当 调用 session/wait 时
  那么 行为与 PRD 18.4 表逐字一致

Scenario: SDK session/working-directory/get 契约
  Test: working_directory_lazily_creates_and_answers_the_directory
  假设 JSON-RPC 客户端连接
  当 调用 session/working-directory/get 时
  那么 行为与 PRD 18.4 表逐字一致

Scenario: SDK session/working-directory/set 契约
  Test: working_directory_lazily_creates_and_answers_the_directory
  假设 JSON-RPC 客户端连接
  当 调用 session/working-directory/set 时
  那么 行为与 PRD 18.4 表逐字一致

Scenario: SDK shutdown 契约
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 JSON-RPC 客户端连接
  当 调用 shutdown 时
  那么 行为与 PRD 18.4 表逐字一致

Scenario: SDK 通知 session.event
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 运行时内会话活动
  当 触发 session.event 时
  那么 载荷字段与 PRD 18.4 一致且实时下发

Scenario: SDK 通知 session.status
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 运行时内会话活动
  当 触发 session.status 时
  那么 载荷字段与 PRD 18.4 一致且实时下发

Scenario: SDK 通知 subagent.started
  Test: sdk_wait_covers_managed_descendants
  假设 运行时内会话活动
  当 触发 subagent.started 时
  那么 载荷字段与 PRD 18.4 一致且实时下发

Scenario: SDK 通知 subagent.finished
  Test: sdk_wait_covers_managed_descendants
  假设 运行时内会话活动
  当 触发 subagent.finished 时
  那么 载荷字段与 PRD 18.4 一致且实时下发

Scenario: initialize 参数校验
  Test: initialize_refuses_an_empty_effort_and_a_non_positive_max_tokens
  假设 initialize 分别携带空串 reasoningEffort、非正或非整数 maxTokens
  当 处理时
  那么 两种情形均报错；合法值正常受理；无适配器时仅 provider 为 deepseek-official 允许惰性挂载并做路由预检

Scenario: wait 未知 id 报错
  Test: wait_refuses_an_unknown_session_without_creating_one
  假设 session/wait 携带从未存在的 sessionId
  当 处理时
  那么 报错且不创建任何会话；等待循环在 whenIdle 且子孙完成且事件序未变时才退出

Scenario: loader 就绪与 shutdown 退出序
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 初始化请求先于插件装载完成到达、随后调用 shutdown
  当 结算时
  那么 initialize 先等待 loader 就绪再处理；shutdown 先行响应，随后 flush 持久化、按逆序 dispose、失败聚合后 exit 0

Scenario: initialize 就绪边界三拒
  Test: initialize_refuses_an_empty_effort_and_a_non_positive_max_tokens
  假设 initialize 尚未完成
  当 分别发送 session/prompt、session/resume 与工作目录请求
  那么 三族请求一律拒绝；initialize 在装配 settle 后才应答

Scenario: adapter 已注册不重挂
  Test: initialize_refuses_an_unlisted_provider_with_the_verbatim_wording
  假设 所选 provider 的适配器已注册
  当 处理 initialize 时
  那么 不重复挂载，直接以既有适配器做路由预检；非 deepseek provider 无适配器时拒绝

Scenario: shutdown 竞速只退一次
  Test: sdk_flow_initializes_prompts_waits_and_shuts_down
  假设 shutdown 与 SIGINT 几乎同时到达
  当 结算时
  那么 进程只执行一次关停序列：应答先行→flush 持久化→逆序 dispose→失败聚合后 exit 0；在途 resume 先完成再释放

## Questions

- Source trace: doc/prd.md#18.4: SDK 协议契约级规格（传输、方法表、通知、不提供官方客户端）, confidence: high（契约级）, doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）, doc/prd.md 决策记录 48: M4 SDK 批 0 四裁决（maxTokensAsSuccess env 映射 / serverInfo.version / 请求 id 归属勘误 / 细则全管线钉入 REQ-FR-SDK）, dsh packages/sdk 全读勘察（2026-11-10，checkout 0.2.1-rc.2）：server/src/server.ts（就绪边界 197,223,286 / 路由 170-173,422-424 / 懒创建 379-396 / wait 246-256 / local 129-147 / status 映射 73-76 / shutdown 298-334 / 错误码 349-355,374-375）、server/src/index.ts:20-21,35-37,65-92、protocol/src/transport.ts:122,226-238、protocol/src/types.ts:16-153、bundle/sdk-app/cordis.patch.yml:21、docs/config-catalog.md:2742-2764
- Replace pending test selectors with real test names before lifecycle verification.
