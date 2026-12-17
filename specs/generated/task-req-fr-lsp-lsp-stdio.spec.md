spec: task
name: "LSP 服务与 stdio 提供者"
tags: [requirements, generated-draft, lsp, provider]
satisfies: [REQ-FR-LSP]
---

## Intent

代码智能操作需要语言服务器支持：模型经 `lsp` 工具查询定义/引用/实现/悬停，操作必须精确到符号而不是文本匹配。dsh 以三包承载——`lsp`（服务：provider 注册表 + 四操作选路）、`lsp-stdio`（通用 stdio 提供者：每 provider 一进程池，瞬态 didOpen→请求→didClose）、`tool-lsp`（模型工具）。fr 1:1 对齐为 fr-lsp / fr-lsp-stdio / fr-tool-lsp 三 crate（2026-11-14 36g 六裁：Q1a 新需求含服务+提供者、Q2c 探针+body 截止都做、Q3a 自动回收含 dougong 内核、Q4a 全休眠挂载、Q5 watch+alive 混合、Q6 身份双面；2026-12-17 决策 137 将默认挂载面改为五 bundle 默认挂 fr-lsp 与 fr-tool-lsp，fr-lsp-stdio 因 servers 必填继续经部署 patch 启用）。工具面行为留守内置工具需求（REQ-FR-BUILTIN-TOOLS）；本需求覆盖服务与提供者。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- 契约形态（2026-11-14 36g 用户六裁）：新需求 REQ-FR-LSP 覆盖服务（fr-lsp）与提供者（fr-lsp-stdio）；`lsp` 工具行为留守 REQ-FR-BUILTIN-TOOLS spec，工具插件由 fr-tool-lsp 独立承载（Q93-A「fr-tools-builtin 单插件 provide 全部域服务+注册全部工具」在 lsp 域随新裁变更——PRD 19.2 登记）。
- wire 面（fr-wire `services` 模块）：`lsp` = SERVICE_NAME "lsp"（DESCRIBE=0、REGISTER_PROVIDER=1、QUERY=2、RELEASE_BY_OWNER=3）；`lsp-stdio` = SERVICE_NAME "lsp-stdio"（DESCRIBE=0、QUERY=1，请求携 provider id 与 languageId）。方法号 fr 自有判例（dsh 无 wire 面）。
- 所有权接线（dougong ABI v8，0.10.0）：REGISTER 分发内以 `caller_activation` 取 owner（内核执法，非请求体字段）；fr-lsp-stdio setup 登记 `watch("lsp", RELEASE_BY_OWNER)`；处置时内核投递 `{"owner": id}` → fr-lsp 按 owner 批量摘除；注册/查询前以 `activation_alive` 摘除死 owner 残留（惰性兜底）。fr-lsp-stdio 的 descriptor inject = [fs, lsp, subprocess, tools]（tools 供 abort 探针；dsh inject 为 [fs,lsp,subprocess]——fr 增设面记此）。
- 取消载体（Q2c 两者都做）：tools 面增只读探针 `METHOD_ABORT_STATE = 20`（`{token}` → `{aborted, timeoutCode?}`；0-19 已占用，20 为 fr-wire 下一次可用号）；fr-tool-lsp 把 timeoutMs 预算与 token 随 QUERY 下传；fr-lsp-stdio 在队列等待与 subprocess 等待切片间轮询探针，命中走 abort 阶梯。探针不可达（tools 服务缺席或应答不可解码）必须与「未取消」区分但不升级为查询失败（2026-11-17 用户裁决「按容错性取舍」）：首次故障即熔断该次调用的轮询、写一行诊断，此后由 body 截止（deadline）单独兜底——取消是优化，deadline 才是保证查询必定结束的界。无 token 的调用不探测 0 号槽（没有调度代表它）。调用方中止对 wire-body 的既有平台缺口（findings 2026-10 既录）本片不改。
- 配置面：fr-schema 增 `lsp-stdio` rail 组（servers 必填非空、逐键默认值见 REQ-FR-LSP-2、未知键拒、timer 上限与正整数约束）；插件 setup 激活期再校验（002/22d 判例）。`tool-lsp` rail 组沿用（maxLocations/maxResultChars/timeoutMs）。
- 挂载（Q4a，2026-12-17 决策 137 修订）：headless/tui/acp/sdk/web 五 bundle 默认挂 `fr-lsp` 与 `fr-tool-lsp`（无 provider 时 `lsp` 工具仍可见并返回结构化 `LSP_UNAVAILABLE`）；`fr-lsp-stdio` 因 servers 必填非空不进入默认 bundle，经部署 patch 启用；e2e 以 headless 默认 bundle + 测试 patch 挂 stdio provider 真装三工件 + Python fixture stdio 服务器（`scripts/lsp-fixture-server.py`）。
- catalog 常量随工具迁移：`scripts/generate-tool-catalog.py` 的 lsp 输出改投 `crates/fr-tool-lsp/src/catalog_gen.rs`（每插件自持冻结行）；fr-tools-builtin 删除 lsp 面。
- PRD 账本：4.4 缝位表 lsp 由「工具承载」改为 fr-lsp 服务面（quality_scope_gates roster 同步：lsp 移出 PRD_44_TOOL_CARRIED_SEAMS、加入 FR_WIRE_SERVICE_NAMES）；PRD 19.2 增 abort 探针（fr 增设面）与工具载体变更两条；条 137 登记五 bundle 默认挂 fr-lsp/fr-tool-lsp（相对 dsh shipped base 的默认装配差异）。

## Boundaries

### Allowed Changes
- crates/fr-lsp/**
- crates/fr-lsp-stdio/**
- crates/fr-tool-lsp/**
- crates/fr-wire/**
- crates/fr-schema/**
- crates/fr-tools/**
- crates/fr-tools-builtin/**
- crates/fr-config/**
- crates/fr/**
- scripts/generate-tool-catalog.py
- scripts/lsp-fixture-server.py
- doc/prd.md
- doc/requirements-intake.md
- specs/generated/**
- Cargo.toml
- Cargo.lock

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 末扩展名归一化
  Test: lsp_final_extension_pins_the_shape
  假设 路径分别为 `src/Foo.TS`、`a/b/foo.d.ts`、`C:\proj\Main.CS`、`Makefile`、`.bashrc`、`dir.d/file`
  当 取末扩展名时
  那么 前三者分别为 `.ts`/`.ts`/`.cs`，后三者不匹配任何路由

Scenario: 注册五拒与冲突回滚
  Test: lsp_registry_refusals_are_atomic
  假设 注册分别携带空 id、空扩展表、`.tar.gz` 非法扩展、空语言 id、同 provider 两形重复扩展
  当 注册时
  那么 全部 `LSP_INVALID_PROVIDER`；重复 id 与跨 provider 扩展冲突 `LSP_CONFLICT`；后验冲突的注册整体回滚（先验合法的扩展不得被预留）

Scenario: 选路 order-independent 与释放
  Test: lsp_query_routes_by_extension
  假设 两个 provider 覆盖不同扩展
  当 以任意注册序查询两扩展时
  那么 各自路由到正确 provider（languageId 注入）；owner 释放后同一扩展 `LSP_UNAVAILABLE`

Scenario: 无路由拒绝
  Test: lsp_query_refuses_unrouted_path
  假设 无 provider 覆盖该扩展
  当 查询时
  那么 `LSP_UNAVAILABLE` 且消息逐字（`no LSP provider handles "<path>"`）

Scenario: servers 配置校验
  Test: lsp_stdio_config_refusals
  假设 servers 分别呈现空表、缺 command、缺 extensionToLanguage、timer 超限、字节帽非正
  当 插件 setup 时
  那么 空表 load 期拒且其余逐项拒（登记前解析，失败零发布）；可执行文件解析失败同样零发布

Scenario: initialize 与能力协商
  Test: lsp_stdio_initialize_negotiates_utf16
  假设 服务器应答 capabilities（位置编码缺省或 utf-16）
  当 初始化完成时
  那么 请求体含 processId=null/rootUri/workspaceFolders/capabilities；非 utf-16 协商拒；`initialized` 通告发出

Scenario: 瞬态文档生命周期与请求形状
  Test: lsp_stdio_transient_open_and_request_shape
  假设 一次 goToDefinition/findReferences/goToImplementation/hover 查询
  当 执行时
  那么 先 didOpen（languageId/text/version 1）后请求后 didClose；findReferences 请求含 `context.includeDeclaration=true`；结果按 Location/LocationLink/Hover 归一化

Scenario: 能力缺失拒绝
  Test: lsp_stdio_unsupported_operation_refused
  假设 服务器未宣告对应 provider 能力或 textDocumentSync 不支持 open/close
  当 查询时
  那么 `LSP_UNSUPPORTED_OPERATION`

Scenario: 传输失败单次重试
  Test: lsp_stdio_retries_transport_failure_once
  假设 已选进程在空闲或写路径死亡
  当 查询失败且原因属于传输面
  那么 干净处置后替换进程重试一次；第二次失败原样上报

Scenario: 关闭阶梯与在途收敛
  Test: lsp_stdio_dispose_drains_and_escalates
  假设 插件 dispose 时存在在途查询/排队查询/空闲进程
  当 处置时
  那么 先摘路由后逐进程 shutdown→exit→SIGTERM→SIGKILL（预算内、整范围静默后返回）；在途与排队查询以处置错误结束

Scenario: 帧化与诊断帽
  Test: lsp_stdio_framing_bounds
  假设 服务器发送超帽头/超帽消息/非法 JSON/多帧粘包/大小写 Content-Length
  当 解码时
  那么 合法帧逐个产出；非法立即致命关闭并终止进程（stderr 尾帽入退出消息）

Scenario: 服务器请求应答四臂
  Test: lsp_stdio_answers_server_requests
  假设 服务器发起 workspace/configuration、三条 lifecycle 请求、workspace/applyEdit、未知方法
  当 应答时
  那么 configuration 每项回静态值、lifecycle 回空、applyEdit 拒、未知拒（均不终止服务）

Scenario: abort 阶梯
  Test: lsp_stdio_abort_ladder
  假设 查询在队列等待或请求在途时收到中止
  当 中止到达时
  那么 队列等待立即放弃且不启动服务器；在途请求发 `$/cancelRequest` 并在 killGrace 内等结算，未结算即 teardown；预中止不产生 I/O

Scenario: owner 取自身份
  Test: lsp_registry_owner_from_caller_activation
  假设 fr-lsp-stdio 在 setup 登记 provider
  当 注册分发运行在另一个插件的服务面内
  那么 owner 取自内核 `caller_activation`（非请求体字段）

Scenario: watch 释放
  Test: lsp_registry_release_purges_owner
  假设 fr-lsp-stdio 已登记 watch("lsp", release-by-owner)
  当 其激活处置时
  那么 内核在活性门翻转后、teardown export 前投递 `{"owner": id}`，fr-lsp 按 owner 批量摘除路由与 id 预留

Scenario: alive 修剪残留
  Test: lsp_registry_prunes_dead_owners
  假设 某 owner 的 teardown 被 cleanup 预算孤儿化且释放投递未达
  当 fr-lsp 下一次注册或查询时
  那么 以 `activation_alive` 摘除已死 owner 的条目（查询撞死 owner 先摘后按 `LSP_UNAVAILABLE` 返回）

Scenario: 取消探针与 body 截止
  Test:
    Filter: lsp_query_abort_
  假设 工具调用超预算或调用方中止
  当 查询等待切片轮询 tools abort 探针时
  那么 命中中止即走 abort 阶梯并以取消性错误结算；探针不可达不计为取消、打一行诊断后熔断轮询，body 截止独立生效

Scenario: 探针不可达的容错
  Test: lsp_stdio_probe_outage_keeps_the_body_deadline
  假设 tools 服务缺席或 abort-state 应答不可解码
  当 一次查询在等待切片与 I/O 之前轮询探针时
  那么 查询照常执行并由自身 deadline 结算（不因别的插件故障失败），故障只记一次诊断

Scenario: 探针故障不阻塞 I/O 前检查
  Test: lsp_stdio_probe_outage_does_not_block_the_pre_io_check
  假设 tools 服务不可达（abort-state 探测故障）
  当 查询在 I/O 之前做取消检查时
  那么 不视为已取消：进程照常启动、查询照常执行，仅记一行诊断

Scenario: 服务面入参 fail-closed
  Test: lsp_query_refuses_incomplete_requests
  假设 QUERY 缺 operation、operation 不在四值词表、position 任一坐标为负、file_path 或 workspace_root 为空
  当 服务面（fr-lsp）或提供者面（fr-lsp-stdio）收到请求时
  那么 一律 `LSP_BAD_REQUEST` 且不产生任何 I/O（不得把缺省字段降级为 `0:0` 的 hover）

Scenario: 装配序列与失败回滚
  Test: lsp_stdio_setup_registers_grants_and_watches
  假设 lsp-stdio 行配置两个 provider，且第二次 provider/login 注册被拒
  当 插件 setup 时
  那么 成功路径按「逐 provider 注册 → grant lsp→lsp-stdio → watch 释放」顺序执行；任一注册失败即按 owner 释放已注册路由并返回 null

Scenario: 激活拒绝的诊断出口
  Test: lsp_stdio_setup_refusals_reach_the_operator
  假设 lsp-stdio 或 tool-lsp 的 row config 解码、schema 校验或领域解析失败
  当 插件 setup 时
  那么 拒绝文本先写入诊断汇（stderr）再返回 null（加载器只能报 setup returned null，不带原因）

Scenario: 工具行与 section 的注册顺序与回滚
  Test: lsp_setup_and_teardown_pin_the_sequence
  假设 tool-lsp 在脚本宿主上激活并随后处置
  当 setup 与 teardown 执行时
  那么 setup 先注册 section 再注册工具行再 grant，teardown 先注销工具行再注销 section；工具行注册失败时 section 被回滚且拒绝文本进诊断汇

Scenario: 处置状态经导出边界拒绝
  Test: disposed_state_refuses
  假设 shell 已置 closed
  当 经导出 call 进入 execute 端点时
  那么 返回 STATUS_FAILED 且 body 含 `LSP_DISPOSED`

Scenario: 优雅关闭预算与 pending 回收
  Test: lsp_stdio_dispose_honours_the_shutdown_timeout
  假设 服务器不应答 shutdown，且配置 shutdown-timeout-ms 大于 kill-grace-ms
  当 处置时
  那么 优雅腿按 shutdown-timeout-ms 等待后再走终止阶梯；写失败或预算耗尽的请求必须回收自己的 pending 行

Scenario: lsp-stdio rail 默认与约束
  Test: lsp_stdio_rail_pins_the_servers
  假设 插件 fr-lsp-stdio 已注册
  当 读取解析后配置并校验时
  那么 servers 逐键默认值按目录行生效、未知键拒、timer 上限与正整数约束生效

Scenario: 五 bundle 默认挂载 service 与 tool
  Test: bundles_mount_lsp_service_and_tool_without_stdio
  假设 headless/tui/acp/sdk/web 五 bundle 装配
  当 检查装配清单时
  那么 均含 fr-lsp 与 fr-tool-lsp 行，且不含 fr-lsp-stdio 行

Scenario: e2e 真装三工件
  Test: lsp_query_over_the_real_assembly
  假设 headless 默认 bundle + 测试 patch 挂 fr-lsp-stdio + mock stdio 服务器
  当 `fr` 二进制跑 lsp 查询时
  那么 查询经真实 dylib 装配链返回归一化结果，会话日志记录工具调用

## Questions

- Source trace: dsh packages/lsp/lsp/src/index.ts:158（registry/finalExtension/四操作选路）及其 tests/lsp.spec.ts, dsh packages/lsp/lsp-stdio/src/*.ts（index/instance/connection/translate/host/framing/protocol/abort，1952 行）及 tests 矩阵, dsh docs/config-catalog.md:2143-2184（lsp-stdio 配置面）, dougong doc/maintenance/ownership_requirements.md（ABI v8，0.10.0 已发布）, confidence: high（源码级 1:1 对齐）
- Replace pending test selectors with real test names before lifecycle verification.
