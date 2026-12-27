spec: task
name: "MCP 客户端"
tags: [requirements, generated-draft, mcp, tools]
satisfies: [REQ-FR-MCP]
---

<!-- lint-ack: output-mode-coverage — 文件输出面由「headless 装配 MCP 全链」场景的 v4 会话日志文件断言覆盖（落盘+内容），linter 未识别该场景键 -->
<!-- lint-ack: bdd-rule-grouping — 51 场景按需求条款平铺即需求 Rule 分组的镜像（REQ-FR-MCP-1..9 各成组），不再二次分组 -->

## Intent

MCP 是外部工具接入通道。fly-rafter 需要与 dsh mcp-client 对齐的 transport 与动态工具注册。

## Decisions

- D1（2026-11-07 用户裁决）crate 形态=双 crate：fr-mcp（每服务器一 loader slot 的 connection 插件，dsh mcp-client 1:1）+fr-mcp-resources（单例 hub：provide `mcp-resources` 服务+三资源工具+mcp-resource-servers section+realm-keyed provider 注册表，dsh mcp-resources 1:1）。bundle 占位行 id: mcp 退役，恒在行改 `id: mcp-resources name: fr-mcp-resources`（dsh base/cordis.patch.yml:492 同位）；fr-mcp 无 bundle 行，纯用户 insert（每服务器一行，loader 同工件多槽位机制）。
- 协议栈手搓：JSON-RPC 2.0 + stdio（行分隔）+ Streamable HTTP（POST + SSE 响应）+initialize 握手+tools/list 分页聚合+tools/list_changed 通知+调用方取消透传+CallToolResult 校验器；不引入 rmcp 等 tokio 族依赖（dougong 同步 require 架构+fr-net ureq 唯一 HTTP 站点约束），SSE 解析判例 fr-llm-deepseek。
- initialize 协议版本钉 SDK 2.2.0 LATEST 常量（实现期取），auto 协商形=发钉死值、收服务器选定并沿用。
- hub 注册表 realm-keyed from day one：ambient label=全局服务器，父链合并=未来 agent-scoped 服务器（dsh ScopedLayers 语义载体=dougong (name,label) 槽位）；M1 仅走全局路径。
- 每服务器一 loader slot=dsh 生命周期：apply 以有界宽限等待该行 connection.ready（fail-soft 默认 2 s 即返回，PRD 19.2 条 56；failOnStartupError 行无界等待=dsh 原路径）、failOnStartupError 每行生效、dispose 每行、HMR=行更新；serverName 活跃重名装载失败逐字 `mcp-client: serverName "X" is already in use...` 由 fr-mcp 实例间守卫（per-realm 活跃集）。
- 配置键 kebab-case（server-name/tool-call-timeout-ms/fail-on-startup-error/max-instruction-bytes/reconnect.initial-delay-ms/max-delay-ms/max-attempts/enabled）；serverName 等协议值域逐字不动。
- 图片准入消费面：fr-attachment SAVE_IMAGE 循环代 dsh saveImages+fr-llm resolveModelInfo input-modalities 门+执行信号取消检。
- D2（2026-11-07 用户裁决，AskUserQuestion「图片准入门控」选项 1）图片准入腿落地为全链实现：①模型路由载体=WireExecution 增 `route: {provider, model}` 可选字段（ToolExecution/ToolExecutionInput/WireCall 同步增员；fr-agent-loop driver 每 attempt 记 current_route 随 PlannedCall  stamp——dsh request-header config 的 per-request 语义等价，规避全局路由表的并发子 realm 错门）；②hub 每服务器路由三元组（execute/render/project-content；kind=偏移%3；AllocatedRoute 增 project_method）；③fr-mcp 注册文档增 projectContent 端点+execute 期 decode 预检（PNG/JPEG/WebP/GIF+canonical base64 正则与往返）+SAVE_IMAGE 循环+input-modalities 门+取消检+按执行 token 暂存投影（dsh projections WeakMap 孪生）；projectContent 路由腿带三守卫（failure 臂/value 等值/fallback 等值）；④传输死亡信号=Transport.set_down_hook（stdio 读线程 EOF、HTTP 连接级失败/SSE 流断、显式 close 三臂触发；连接侧按世代指针守卫防陈旧唤醒）；⑤give-up 臂全注销（工具+段+hub 公告）+diagnostics::line stderr 沉槽（dougong ABI 无日志出口，fr-llm-retry eprintln 判例；fr: mcp-client(<server>): 前缀+dsh 消息逐字）；reconnected 与 giving-up 与 fail-on-startup-error 三文案逐字 dsh connection.ts/tools.ts；⑥合同 Allowed Changes 扩 crates/fr-tools/src/{types.rs,service.rs}、crates/fr-agent-loop/src/{driver.rs,tools_client.rs}、crates/fr-guard-repeat-reminder/src/{lib.rs,plugin_shell.rs}、crates/fr-guard-timeout/src/{lib.rs,plugin_shell.rs}（route 字段机械补 None/clone，fake 与映射点）。
- fr-mcp MUST 支持 stdio 与 Streamable HTTP 两种 transport：stdio 子进程环境 = 净化父环境 + 配置 env；http 携 url/headers（对齐 dsh mcp-client/index.ts:119-142、transport.ts:22-36）。
- 服务器名 MUST 匹配 [A-Za-z0-9_-]{1,32} 且实例间唯一，活跃重名装载失败 "mcp-client: serverName \"X\" is already in use..."；MCP 工具 MUST 以 raw JSON Schema 动态注册进 tools 注册表：公名 `mcp__<server>__<raw>` 归一到 64 字符上限 [A-Za-z0-9_-]，有损变更追加 `_<12hex sha256("server\0raw")>`；raw 名仅上 wire tools/call；description/inputSchema 透传（description 缺省空串）、outputSchema 仅在支持时保留。
- 资源工具 3 件 MUST 提供：list_mcp_resources / read_mcp_resource / list_mcp_resource_templates；渲染逐字 `MCP server: <server>\n<JSON>`、blob 字段替换 `[binary resource: N base64 characters; available to programmatic callers]`；系统提示词 section 'mcp-resource-servers' 文本逐字 `## MCP resource servers\n\nUse list_mcp_resources, list_mcp_resource_templates, or read_mcp_resource with one of these names as the server argument: ["a","b"].`；未知/越权 server → `MCP resource server "X" is unavailable in this agent's scope`；资源操作共用 toolCallTimeoutMs。
- 生命周期 MUST（PRD 19.2 条 56，2026-12-27 用户裁决）：apply 等待 connection.ready（首连+同步，成败都返回）至多 FAIL_SOFT_STARTUP_GRACE=2 s——首连在宽限内结算则 dsh 形状不变（工具与 `mcp:<server>` 段就位后槽位才激活）；超时即返回激活（槽位不再 Loading 等握手），监督线程完成首连与工具同步，并在世代首次 live 且带指令时发布 `mcp:<server>` 段（每连接至多一次；首代无指令则后续非空代仍发布；注册被拒绝不消耗这次发布——下一个 live 世代重试，每次拒绝各出一行诊断）；failOnStartupError 默认 false，true → 无界等待首连并抛 `mcp-client(<server>): initial connection or tool synchronization failed`；首次同步 registrationFailure 仅 failOnStartupError 时 throw、此后一律 contain；dispose 停重连、5s 关闭确认、等在途尝试与同步链、注销全部工具与指令段；dispose 之后到达的世代 MUST 不落地（关闭确认上限过期而被分离的监督线程若随后完成握手，其工具、hub 公告与指令段全部撤回并出 `connection attempt landed after disposal` 诊断，替代实例不被陈旧公告拒住）；`startup()`/`startup_within()` 的结算 MUST 在唤醒锁下写谓词（等待方读到 None 后不会被丢失的唤醒拖到 deadline）。
- 服务器指令 MUST：捕获为 `### MCP server: <serverName>\n\n<trim 文本>`（无则空串）；超 maxInstructionBytes（默认 32768）该次尝试失败；发布为系统提示词 section `mcp:<server>`、order MCP_SERVERS、interpolate:false。
- 重连 MUST：默认 enabled、initialDelayMs 500、maxDelayMs 30000、maxAttempts 10；延迟 = min(maxDelayMs, initialDelayMs × 2^(失败次数−1))；预算仅在连接存活 ≥ maxDelayMs（稳定窗）后掉线才重置；超限 → 注销全部工具、清指令、日志 `giving up after 10 consecutive failed reconnect attempts — tools unregistered; reload the plugin or restart the Host to reconnect`，仅插件重载可再连；enabled=false → 工具持续失败或永不注册；失败尝试 5s 内无法确认 transport 关闭 → 停止重连；断连期间工具保持注册、资源请求抛 `mcp-client(<server>): server is disconnected`、死代在途调用作废；重连成功日志 `reconnected and re-synced tools (attempt N/M)`。
- 工具同步 MUST 两段式：先取完整新代（失败旧代不动）；raw 重名 → `server listed tool "X" more than once — invalid tool list`；换装先 dispose 旧代再注册新代；注册表冲突回滚该服务器全部工具并 contain（启动时 throw）；tools/list_changed 触发串行重同步（cacheMode 'refresh'）。
- 工具调用 MUST：toolCallTimeoutMs 默认 60000 并随执行信号；超时 → isError 结果；MCP isError 结果抛出提取文本；非法 CallToolResult → `Tool "<raw>" returned an invalid MCP result: <issues>`；task-required 工具 → `Tool "<raw>" requires task-based execution, which this bridge does not support`；非对象模型参数坍缩为 {}。
- 能力门 MUST：initialize 应答的 `capabilities.tools` 缺席时不得发 `tools/list`（dsh tools.ts:119-121 直接答空集）——连接照常就绪、零工具注册、资源路由可用；`tools/list_changed` 重同步同样重新读该能力而非强发列举。
- 服务器反向请求 MUST：带 `method` + `id` 的帧（sampling/roots/elicitation 等）一律以 `{"code":-32601,"message":"Method not found"}` 应答且 `id` 原样回传（stdio 走上游写入，Streamable HTTP 走独立 POST）；带 `method` 无 `id` 的帧仍是通知，交给监听器。静默丢弃会让服务器永久等待。应答写入不得阻塞读线程（stdio 的应答各起线程、并发上限 16，HTTP 的应答 POST 同样离线执行）：读线程一旦停在 stdin 锁上，子进程又停在写满的 stdout 上，双方互等。
- 资源读取入参 MUST：`resources/read` 缺 `uri` 时在发帧之前拒绝（framing 失败 `resources/read requires uri`），不得以 `{"uri":""}` 上 wire。
- 路由归属 MUST：hub 广播的路由帧（`mcp-tools/route`、`mcp-resources/request`）的 `session` 承载**归属作用域**（会话层遮蔽全局层；全局归属为 `null`），不是调用方会话。连接插件以「会话字段为空才认全局名」判定归属，故帧若携带调用方会话，会话调用全局服务器时会静默无人应答（模型侧 no connection answered，而提示词仍列出该 server）。
- 工具路由 kind MUST：帧的 `kind` 只接受三值词表 `execute` / `render` / `project-content`；缺席或未知一律以 `{"error":{"message":"mcp-client: unknown tool route kind"}}` 拒绝，不得回落到工具执行（回落会把损坏帧或未来第四端点当作一次调用上 wire）。未知资源操作同样以回复信封 `{"ok":false,"error":"mcp-client: unknown resource operation"}` 拒绝。
- 挂载入口 MUST：`mcp` 面 mount 与 loader 行执行同一 `server-name` 模式校验（`[A-Za-z0-9_-]{1,32}`，拒绝文案逐字 `mcp-client: serverName "X" must match [A-Za-z0-9_-]{1,32}`），两条入口的校验面必须对称。
- 失败可见性 MUST：`fail-on-startup-error` 默认 false 时连接保持挂载并持续重连，故每次失败尝试 MUST 向诊断汇（stderr）写一行 `fr: mcp-client(<server>): connection attempt failed: <reason>`；激活期 config / 重连策略拒绝在返回 null 之前同样先写拒绝原因（loader 只能报 setup returned null，原因否则永久丢失）。
- 内容投影 MUST 逐字：text 块 '\n' 连接；resource_link → `Resource link: <name> (<uri>)`（缺名或 uri → `[resource link unavailable: the MCP block is missing its name or URI]`）；audio → `[audio result unsupported: <mime>; raw audio data remains available to programmatic callers]`；embedded → `[embedded resource unsupported; raw resource data remains available to programmatic callers]`；未知类型 → `[unsupported MCP content type: <type>]`；非对象块 → `[unsupported MCP content block: expected an object]`；空内容 → `(<toolName> returned no model-visible content)`；图片仅 PNG/JPEG/WebP/GIF canonical base64 且模型路由声明 image input 才准入，拒绝投影 `[image unavailable: <mime>; <reason>; raw image data remains available to programmatic callers]` 且 canonical 值保留原始数据。

## Boundaries

### Allowed Changes
- crates/fr-mcp/**
- crates/fr-mcp-core/**（Q11A：连接核心共享 rlib）
- crates/fr-mcp-mount/**（Q11A：单实例运行时挂载面）
- crates/fr-system-prompt/**（Q12A：会话作用域 section）
- crates/fr-mcp-resources/**
- crates/fr-wire/src/services.rs
- crates/fr-tools/src/types.rs
- crates/fr-tools/src/service.rs
- crates/fr-tools/src/registry.rs（会话作用域工具层的注册/可见性共振；M3 ACP）
- crates/fr-agent-loop/src/driver.rs
- crates/fr-agent-loop/src/tools_client.rs
- crates/fr-guard-repeat-reminder/src/lib.rs
- crates/fr-guard-repeat-reminder/src/plugin_shell.rs
- crates/fr-guard-timeout/src/lib.rs
- crates/fr-guard-timeout/src/plugin_shell.rs
- crates/fr-config/src/bundles/headless/fr.patch.yml
- crates/fr/tests/host_boot.rs
- crates/fr/tests/headless_run.rs
- crates/fr/tests/mcp_run.rs
- crates/fr/tests/ptc_run.rs
- crates/fr/tests/common/**
- crates/fr/tests/mock_reader.rs
- doc/prd.md
- specs/generated/task-req-fr-mcp-mcp.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目
- 不得引入 tokio/rmcp 等异步运行时或 MCP SDK 依赖（协议栈手搓）
- connection 插件实例不得 provide `mcp-resources`（hub 独占，fr-mcp 描述符无 provide）

## Completion Criteria

Scenario: stdio 服务器连接
  Test:
    Package: fr-mcp-core
    Filter: stdio_transport_handshakes_and_lists_tools
  层级: unit
  替身: 脚本化假 stdio 服务器（内存管道）
  假设 以 kebab-case 配置键（server-name/transport/command）配置了一个 stdio MCP 服务器
  当 建立连接并完成握手（initialize 发钉死协议版本、收服务器选定）时
  那么 连接就绪且子进程环境为净化父环境加配置 env，可列举工具

Scenario: Streamable HTTP 服务器连接
  Test:
    Package: fr-mcp-core
    Filter: http_transport_handshakes_and_lists_tools
  层级: unit
  替身: 本地 TcpListener 假 HTTP 服务器
  假设 配置了一个 Streamable HTTP MCP 服务器
  当 建立连接并完成握手时
  那么 连接就绪且请求携带配置 url 与 headers，可列举工具

Scenario: 工具以命名空间前缀注册
  Test:
    Package: fr-mcp-core
    Filter: sync_registers_namespaced_tools
  假设 已连接一个 MCP 服务器
  当 列举其工具时
  那么 工具以命名空间前缀按 raw JSON Schema 动态注册进 ToolRegistry

Scenario: 注册名预留不持锁跨插件调用
  Test:
    Package: fr-mcp-resources
    Filter: the_registry_lock_is_not_held_across_tool_attachment
  层级: unit
  替身: 记录型 FakeSeams（在 register_tool 内重入 hub）
  假设 首个服务器注册触发三件共享工具的跨插件注册
  当 注册 seam 内重入 hub 查询已预留的服务器名时
  那么 注册表锁已释放、重入可见该名字并返回；持锁跨插件调用会死锁（变异即 45s 挂死）

Scenario: 资源工具三件可用
  Test:
    Package: fr-mcp-resources
    Filter: resource_tools_route_and_render
  当 分别调用 list_mcp_resources、read_mcp_resource、list_mcp_resource_templates 时
  那么 三者均返回对应资源数据且渲染逐字 MCP server: <server> 前缀格式

Scenario: 资源工具越权与提示词段
  Test:
    Package: fr-mcp-resources
    Filter: unavailable_server_and_prompt_section
  假设 agent scope 不含某服务器而调用其资源
  当 结算时
  那么 报 MCP resource server "X" is unavailable in this agent's scope，且系统提示词含逐字 mcp-resource-servers 段

Scenario: stdio 工具命名模式
  Test:
    Package: fr-mcp-core
    Filter: clean_names_join_verbatim
  层级: unit
  替身: 纯函数无 I/O
  假设 已连接 stdio 服务器 server-a 且其工具名为 raw-tool
  当 注册进 ToolRegistry 时
  那么 注册名严格为 mcp__server-a__raw-tool

Scenario: server 名约束
  Test:
    Package: fr-mcp-core
    Filter: server_name_pattern_and_uniqueness_enforced
  假设 服务器名含非法字符或超过 32 字符
  当 配置加载时
  那么 拒绝（须 [A-Za-z0-9_-]{1,32} 且实例间唯一）

Scenario: 长名有损归一
  Test:
    Package: fr-mcp-core
    Filter: lossy_names_normalize_with_hash
  假设 server 加 raw 拼接超 64 字符或含非法字符
  当 生成公名时
  那么 归一到合法形态并追加 _加 12hex sha256 后缀，raw 名仅在 wire tools/call 使用

Scenario: 启动失败双形态
  Test:
    Package: fr-mcp-core
    Filter: startup_failure_dual_modes
  假设 首连失败且分别以 failOnStartupError false 与 true 部署
  当 apply 结算时
  那么 false 时含错返回不影响装配其余部分，true 时抛 mcp-client(<server>): initial connection or tool synchronization failed

Scenario: fail-soft 激活宽限有界
  Test:
    Package: fr-mcp
    Filter: a_stalled_server_outlives_the_fail_soft_grace_but_not_fail_on_startup_error
  层级: unit
  替身: 真实 stdio 子进程（sh -c 'sleep 3'，不应答握手后关闭）
  假设 服务器停顿超过宽限且分别以 fail-on-startup-error false 与 true 部署
  当 setup 结算时
  那么 false 时约 2 s 返回非空句柄（槽位不再 Loading 等握手），true 时等满首次尝试并以逐字 mcp-client(stalled): initial connection or tool synchronization failed 拒绝

Scenario: 指令段随首连落地发布
  Test:
    Package: fr-mcp-core
    Filter: a_deferred_connection_publishes_the_section_when_the_generation_goes_live
  层级: unit
  替身: 脚本化假 transport（一具即时应答、一具延迟 400 ms）
  假设 延迟激活的连接首连分别落在宽限内与宽限外
  当 世代首次 live 时
  那么 监督线程以逐字 ### MCP server: <server> 头发布 mcp:<server> 段恰好一次；宽限内 startup_within 回结算结果、宽限外回 None；dispose 注销该段

Scenario: 等待型调用方自行发布指令段
  Test:
    Package: fr-mcp-core
    Filter: an_awaiting_caller_publishes_nothing_from_the_supervisor
  层级: unit
  替身: 脚本化假 transport（initialize 带 instructions）
  假设 以 Connection::start 启动并等待 startup() 的调用方（fail-on-startup-error 行、运行时挂载）
  当 首连 live 时
  那么 监督线程不发布指令段（调用方自发布），instructions() 仍返回捕获文本

Scenario: dispose 后到达的世代被丢弃
  Test:
    Package: fr-mcp-core
    Filter: a_generation_landing_after_disposal_is_discarded
  层级: unit
  替身: 脚本化假 transport（握手延迟 300 ms）
  假设 延迟激活的连接首连在途时处置方置 stopping（关闭确认上限过期后监督线程被分离的形状）
  当 握手完成、世代落地时
  那么 世代不成为 live：已注册的工具被撤回、hub 公告被撤回、不发布指令段，监督线程退出

Scenario: 指令段注册被拒绝后由下一世代重试
  Test:
    Package: fr-mcp-core
    Filter: a_refused_section_registration_is_retried_once_on_the_next_generation
  层级: unit
  替身: 脚本化假 seams（首次 register_section 拒绝）+ 假 transport 重连
  假设 首代 live 时指令段注册被拒绝，随后重连两代
  当 第二、三代 live 时
  那么 第二代重试并恰好发布一次（逐字 ### MCP server: demo 头），第三代不再发布

Scenario: 首代无指令则后续非空代发布
  Test:
    Package: fr-mcp-core
    Filter: an_empty_first_generation_leaves_the_publication_to_a_later_one
  层级: unit
  替身: 脚本化假 transport（首代无 instructions，重连带 instructions）
  假设 首代 live 无指令
  当 重连后的非空代 live 时
  那么 首代零发布，非空代发布恰好一次

Scenario: 启动结算在唤醒锁下串行
  Test:
    Package: fr-mcp-core
    Filter: the_startup_settle_serializes_on_the_wakeup_mutex
  层级: unit
  替身: 无监督线程的分离连接夹具
  假设 测试线程持有唤醒互斥锁（等待方已读 None 未 park 的形状）
  当 另一线程调用 settle_startup 时
  那么 结算阻塞直至锁释放，随后写出结果并完成

Scenario: dispose 语义
  Test:
    Package: fr-mcp-core
    Filter: dispose_quiesces_and_unregisters
  假设 插件被卸载
  当 dispose 结算时
  那么 停止重连、5s 关闭确认、等待在途尝试与同步链、注销全部工具

Scenario: 指令捕获与超限
  Test:
    Package: fr-mcp-core
    Filter: instructions_captured_published_and_capped
  假设 服务器返回 instructions 且长度逼近上限
  当 发布提示词段时
  那么 以逐字 ### MCP server 头发布为 mcp:<server> 段（interpolate:false），超 32768 字节该次尝试失败

Scenario: 退避与稳定窗
  Test:
    Package: fr-mcp-core
    Filter: backoff_doubles_and_stable_window_resets
  假设 连续 3 次连接失败
  当 计算重试延迟时
  那么 依次 500ms、1000ms、2000ms（封顶 30000ms）；仅存活满 30000ms 后掉线才重置计数

Scenario: 重连耗尽
  Test:
    Package: fr-mcp-core
    Filter: exhaustion_unregisters_with_give_up_log
  假设 连续失败超过 10 次
  当 结算时
  那么 注销全部工具并清指令，日志 giving up after 10 consecutive failed reconnect attempts — tools unregistered; reload the plugin or restart the Host to reconnect

Scenario: 能力门缺席时不列举工具
  Test:
    Package: fr-mcp-core
    Filter: tools_capability_gates_the_list_request
  层级: unit
  替身: 脚本化假 transport（initialize 只声明 resources 能力）
  假设 服务器 initialize 应答未声明 tools 能力
  当 连接就绪且随后收到 tools/list_changed 时
  那么 全程不发 tools/list，零工具注册，连接保持就绪

Scenario: stdio 服务器反向请求答 method-not-found
  Test:
    Package: fr-mcp-core
    Filter: stdio_transport_answers_a_server_request_with_method_not_found
  层级: unit
  替身: 真 StdioTransport（sh 脚本子进程，主动发 sampling/createMessage 请求）
  假设 服务器向客户端发起带 id 的请求
  当 读线程收到该帧时
  那么 回 -32601 Method not found 且 id 原样回传，服务器观测到应答

Scenario: HTTP 服务器反向请求答 method-not-found
  Test:
    Package: fr-mcp-core
    Filter: http_transport_answers_a_server_request_with_method_not_found
  层级: unit
  替身: 本地 TcpListener 假 HTTP 服务器（SSE 流内插入服务器请求）
  假设 SSE 流里在应答之前插入一个带字符串 id 的服务器请求
  当 客户端排空该流时
  那么 以独立 POST 回 -32601 且 id 逐字回传，同时等待的响应照常返回

Scenario: 缺 uri 的资源读取被拒
  Test:
    Package: fr-mcp-core
    Filter: a_uri_less_read_is_rejected_before_the_wire
  层级: unit
  替身: 记录型假 transport
  假设 调用 resources/read 但未提供 uri
  当 发起请求时
  那么 以 framing 失败 resources/read requires uri 拒绝，零帧上 wire

Scenario: 资源请求帧携带归属作用域
  Test:
    Package: fr-mcp-resources
    Filter: resource_frames_carry_the_owner_scope_not_the_caller_session
  层级: unit
  替身: 记录型假 hub seams
  假设 全局注册了 shared 且会话 s1 注册了 scoped-a，s2 与全局同名注册了 dup
  当 s1/s3 调用 shared、s1 调用 scoped-a、s2 与 s3 分别调用 dup 时
  那么 广播帧的 session 依次为 null/null/"s1"/"s2"/null（全局归属帧 null，会话层遮蔽全局层）

Scenario: 未知工具路由 kind 被拒
  Test:
    Package: fr-mcp-core
    Filter: routing_frames_classify_by_kind_and_refuse_unrecognized_ones
  层级: unit
  替身: 脚本化假 transport
  假设 路由帧的 kind 分别为 execute、render、project-content、缺席、"dispatch"、"Execute"、空串
  当 连接按帧分派时
  那么 三值词表各达自己的端点，其余一律回 unknown tool route kind 且不产生任何 tools/call

Scenario: 未知资源操作以回复信封拒绝
  Test:
    Package: fr-mcp-core
    Filter: resource_frames_refuse_unknown_operations_in_the_envelope_shape
  层级: unit
  替身: 脚本化假 transport
  假设 资源路由帧的 op.method 不在三操作词表内
  当 连接处理该帧时
  那么 回 {"ok":false,"error":"mcp-client: unknown resource operation"}，不落到任何资源请求

Scenario: 挂载入口拒绝非法服务器名
  Test:
    Package: fr-mcp-mount
    Filter: mount_refuses_names_the_loader_row_would_refuse
  层级: unit
  替身: inert vtable（不建连接）
  假设 mount 载荷的 server-name 分别为 "a b"、"dot.name"、"slash/name" 与 33 字符
  当 逐条挂载时
  那么 每条均以 must match [A-Za-z0-9_-]{1,32} 拒绝且不启动任何连接

Scenario: fail-soft 挂载报告失败尝试
  Test:
    Package: fr-mcp-mount
    Filter: a_fail_soft_mount_reports_every_failed_attempt
  层级: unit
  替身: inert vtable（spawn 一个不存在的可执行文件）
  假设 fail-on-startup-error 默认 false 且服务器启动失败
  当 mount 结算时
  那么 挂载仍成功、连接保持，且诊断汇出现 connection attempt failed 行

Scenario: 连接失败尝试逐次报告原因
  Test:
    Package: fr-mcp-core
    Filter: every_failed_attempt_reports_its_reason
  层级: unit
  替身: 脚本化假 transport（initialize 恒失败）
  假设 首连失败且 fail-on-startup-error 为 false
  当 监督线程重试时
  那么 每次失败向诊断汇写 connection attempt failed 并带上失败原因

Scenario: 激活配置拒绝带原因
  Test:
    Package: fr-mcp
    Filter: a_refused_config_reaches_the_operator_with_its_reason
  层级: unit
  替身: inert vtable
  假设 行配置的 server-name 非法或重连阶梯倒置
  当 setup 解析时
  那么 返回 null 之前先写拒绝原因（模式拒绝 / initial-delay-ms 必须不大于 max-delay-ms）

Scenario: 脚本应答按整帧读取
  Test:
    Package: fr
    Filter: persistent_state_survives
  层级: e2e
  替身: 真进程（脚本 LLM SSE 服务器）
  假设 脚本 LLM 的辅助 title 请求体分片到达
  当 mock 服务器读取该连接时
  那么 读满 Content-Length 再判 title 标记，脚本应答不因分片错位（同一会话两次求值各自拿到自己的脚本）

Scenario: 脚本 mock 读取器按 Content-Length 重组
  Test:
    Package: fr
    Filter: a_marker_split_across_segments_is_still_recognized
  层级: e2e
  替身: 真 TCP 回环（请求头与请求体分两次写入）
  假设 请求头与请求体分两次到达，且 title 标记本身被切在两个片段之间
  当 共享 mock 读取器读取该连接时
  那么 按 Content-Length 读满后标记可见；单次 `read` 的写法在旧代码上漏判该标记

Scenario: 非 JSON 行不被静默丢弃
  Test:
    Package: fr-mcp-core
    Filter: a_non_json_line_is_reported_not_silently_dropped
  层级: unit
  替身: 真 StdioTransport（sh 脚本子进程先灌五条非 JSON 行与一条半截帧）
  假设 服务器在 stdout 上混入非协议行（崩溃尾或噪声）
  当 读线程解析该行时
  那么 带服务器标签写一行诊断（每代最多三条），同代后续请求仍正常服务；旧实现静默 continue 且子进程 stderr 被丢弃

Scenario: 读线程不被应答写入阻塞
  Test:
    Package: fr-mcp-core
    Filter: the_reader_never_waits_on_an_answer_write
  层级: unit
  替身: 真 StdioTransport（sh 脚本子进程，先灌 2000 条服务器请求再读 stdin）
  假设 服务器在读取任何客户端帧之前先发出超出管道容量的反向请求
  当 客户端读线程必须在应答写入与继续排空 stdout 之间取舍时
  那么 握手与后续请求仍在期限内完成（应答写入不在读线程上同步执行）

Scenario: 断连期间调用
  Test:
    Package: fr-mcp-core
    Filter: disconnected_window_call_semantics
  假设 服务器断连且重连进行中
  当 调用其工具与资源接口时
  那么 工具保持注册但调用失败，资源请求抛 mcp-client(<server>): server is disconnected，死代在途调用被作废

Scenario: 两段式同步与回滚
  Test:
    Package: fr-mcp-core
    Filter: fetch_failure_keeps_old_and_conflict_rolls_back
  假设 新代获取失败与注册表冲突两种故障
  当 同步结算时
  那么 取代失败旧代不动；注册冲突回滚该服务器全部工具并 contain

Scenario: 重复工具名拒绝
  Test:
    Package: fr-mcp-core
    Filter: duplicate_raw_name_rejects_sync
  假设 服务器列表返回同名工具两次
  当 同步时
  那么 报 server listed tool "X" more than once — invalid tool list

Scenario: list_changed 触发重同步
  Test:
    Package: fr-mcp-core
    Filter: list_changed_triggers_serial_resync
  假设 服务器发 tools/list_changed 通知
  当 处理时
  那么 串行重同步且 cacheMode 为 refresh，不打断在途调用

Scenario: 超时与错误投影
  Test:
    Package: fr-mcp-core
    Filter: timeout_and_iserror_projections
  层级: unit
  替身: 脚本化假 transport（可控延迟与错误结果）
  假设 调用超过 60000ms 默认与服务器返回 isError 两种情形
  当 结算时
  那么 超时产生 isError 结果；isError 抛出提取文本作为错误结果

Scenario: 非法结果与 task 工具
  Test:
    Package: fr-mcp-core
    Filter: invalid_result_and_task_required_errors
  假设 服务器返回不合 schema 的 CallToolResult 与声明 task 必需的工具
  当 结算时
  那么 分别报 Tool "<raw>" returned an invalid MCP result 与 requires task-based execution 文案

Scenario: 非对象参数坍缩
  Test:
    Package: fr-mcp-core
    Filter: non_object_arguments_collapse_to_empty
  假设 模型对某 MCP 工具提交非对象参数
  当 调用时
  那么 参数坍缩为 {} 上 wire

Scenario: 调用方取消透传
  Test:
    Package: fr-mcp-core
    Filter: cancellation_reaches_an_in_flight_mcp_call
  层级: unit
  替身: 脚本化假 transport（可控延迟）与假 abort-state 探针
  假设 调用方已取消某在飞 MCP 工具调用（tools abort-state 探针答已取消）
  当 该调用仍在等待服务器应答时
  那么 在飞请求按取消臂结束（the tool call was canceled）而非等到超时，且结算后回收该 token 的取消表项

Scenario: 无 token 调用不共享取消槽
  Test:
    Package: fr-mcp-core
    Filter: token_less_calls_do_not_share_a_cancellation_slot
  层级: unit
  替身: 脚本化假 transport 与恒答已取消的探针
  假设 一个不带 token 的工具调用帧（无执行身份）
  当 调用时
  那么 该调用不被任何探针代表（仍正常结算），且不铸造共享零号取消槽、不暂存无人可寻址的图片投影

Scenario: 特殊内容块逐字投影
  Test:
    Package: fr-mcp-core
    Filter: content_blocks_project_verbatim
  假设 结果分别含 resource_link、audio、embedded resource、未知类型、非对象块
  当 投影时
  那么 五种情形各自产出逐字占位文案，text 块以换行连接

Scenario: 图片准入门控
  Test:
    Package: fr-mcp-core
    Filter: image_admission_and_refusal_projection
  假设 图片结果分别为合法 canonical base64 且模型支持、与模型不支持 image input
  当 投影时
  那么 前者经 attachments 存图+模型路由 input-modalities 门准入，后者投影逐字 image unavailable 占位且 canonical 值保留原始数据供程序调用方

Scenario: 空内容占位
  Test:
    Package: fr-mcp-core
    Filter: empty_content_placeholder_uses_the_tool_name
  假设 工具成功返回零内容块
  当 投影时
  那么 产出 (<toolName> returned no model-visible content)
Scenario: headless 装配 MCP 全链
  Test:
    Package: fr
    Filter: mcp_stdio_tool_round_trips
  层级: e2e
  替身: 真进程（python3 假 stdio 服务器+脚本 LLM SSE）
  假设 headless 补丁 insert 了一个 stdio MCP 服务器行且 fr-mcp-resources 恒在装载
  当 跑通一次模型调用该服务器工具并结算
  那么 v4 会话日志文件落盘且含 mcp__ 公名工具调用，子进程经净化环境+配置 env 起服务

Scenario: hub 行装载收口
  Test:
    Package: fr
    Filter: mcp_hub_row_resolves_in_headless_assembly
  层级: e2e
  替身: 真 dylib 装载（既有 host_boot 载体）
  假设 headless bundle 恒在行 id: mcp-resources name: fr-mcp-resources
  当 编译装载并启动
  那么 fr-mcp-resources 工件真实解析且无配置 MCP 服务器时三资源工具与 section 静默缺席

Scenario: 只读列出当前会话 active MCP server
  Test:
    Package: fr-mcp-resources
    Filter: list_servers_answers_the_sorted_visible_scope
  层级: unit
  替身: fake HubSeams
  假设 global realm 注册 server-a，会话 s1 注册 server-b
  当 调 LIST_SERVERS {sessionId:"s1"} 与空 payload
  那么 s1 答复 [server-a, server-b]、全局答复 [server-a]，均按字典序

## Questions

- [x] Source trace: doc/prd.md#14: transport、命名空间、动态注册、资源工具 3 件, confidence: high
- [x] Replace pending test selectors with real test names before lifecycle verification.
