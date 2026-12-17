---
kind: requirement
id: REQ-FR-LSP
title: "LSP 服务与 stdio 提供者"
status: proposed
liveness: auto
tags: [lsp, provider]
---

## Problem

代码智能操作需要语言服务器支持：模型经 `lsp` 工具查询定义/引用/实现/悬停，操作必须精确到符号而不是文本匹配。dsh 以三包承载——`lsp`（服务：provider 注册表 + 四操作选路）、`lsp-stdio`（通用 stdio 提供者：每 provider 一进程池，瞬态 didOpen→请求→didClose）、`tool-lsp`（模型工具）。fr 1:1 对齐为 fr-lsp / fr-lsp-stdio / fr-tool-lsp 三 crate（2026-11-14 36g 六裁：Q1a 新需求含服务+提供者、Q2c 探针+body 截止都做、Q3a 自动回收含 dougong 内核、Q4a 全休眠挂载、Q5 watch+alive 混合、Q6 身份双面；2026-12-17 决策 137 将默认挂载面改为五 bundle 默认挂 fr-lsp 与 fr-tool-lsp，fr-lsp-stdio 因 servers 必填继续经部署 patch 启用）。工具面行为留守内置工具需求（REQ-FR-BUILTIN-TOOLS）；本需求覆盖服务与提供者。

## Requirements

- [REQ-FR-LSP-1] fr-lsp MUST 是 dougong 插件（provide `lsp`；缝常量落 fr-wire）：provider 注册表以「id + 扩展名集」全有全无预留——空 id/空扩展表/非法扩展名/空语言 id/同 provider 重复扩展（归一化后）五拒 `LSP_INVALID_PROVIDER`，重复 id 或跨 provider 扩展冲突 `LSP_CONFLICT`，后验失败整体回滚零发布；选路按末扩展名（小写化、补前导点、`/`与`\` 双分隔符、点文件与无扩展名不匹配任何路由）、order-independent；查询经绑定提供者的自有服务面转发（`languageId` 由选路注入）；无路=`LSP_UNAVAILABLE` 逐字；注册以调用方激活为 owner（ABI v8 `caller_activation`），owner 处置时以 `watch` 投递释放、`activation_alive` 修剪挂死残留。
- [REQ-FR-LSP-2] fr-lsp-stdio MUST 是 dougong 插件（provide 提供者面，inject fs/lsp/subprocess）：config `servers` 必填非空（空表 load 期拒）；每项 command 与 extensionToLanguage 必填，args=[]/env={}/initializationOptions=null/configuration=null/maxMessageBytes=16000000/maxStderrBytes=1000000/maxDocumentBytes=4000000/shutdownTimeoutMs=5000/killGraceMs=2000 默认，timer ≤ MAX_TIMER_DELAY_MS、字节帽正整数；登记前解析全部可执行文件（任一失败零发布）；每 canonical workspace（fs realpath+目录校验+targetKey）单飞一进程 + 完整查询生命周期串行队列；执行面=源读取（containment+文档帽+UTF-8）→lazy spawn→initialize（processId null/workspaceFolders/UTF-16 位置编码协商/CLIENT_CAPABILITIES）→didOpen→请求（findReferences includeDeclaration）→归一化（Location/LocationLink/Hover 三形）→didClose；传输失败单次重试；关闭阶梯 shutdown→exit→SIGTERM→SIGKILL（预算内），SIGTERM 后等整范围静默；帧化 Content-Length（头帽 64KiB/消息帽/JSON 合法）；stderr 尾帽入退出诊断；服务器请求=configuration 静态答/三条 lifecycle no-op/applyEdit 拒/未知拒；abort 阶梯=队列等待可中断、请求竞速 `$/cancelRequest` + killGrace 未结算即 teardown、预中止不启动。
- [REQ-FR-LSP-3] 取消与超时载体 MUST：工具预算随查询下传（body 内截止兜底）；fr-lsp-stdio 在等待切片间轮询 tools 面只读 abort 探针（Q2c），命中即走 abort 阶梯；探针不可达时仅 body 截止生效（同 MCP/子代理既有 wire-body 先例）。
- [REQ-FR-LSP-4] config rail MUST：fr-schema 增 `lsp-stdio` 组（servers 表逐键形状与默认值；未知键拒），插件 setup 激活期再校验；`tool-lsp` 组沿用现状。
- [REQ-FR-LSP-5] 挂载面 MUST：headless/tui/acp/sdk/web 五 bundle 默认挂 fr-lsp 与 fr-tool-lsp（lsp 工具恒可见，无 provider 时查询返回结构化 LSP_UNAVAILABLE 且不改 schema）；fr-lsp-stdio 因 servers 必填非空不进入任何默认 bundle，经部署 patch 启用；e2e 经 headless 默认 bundle + 测试 patch 挂 stdio provider 真装三工件。
- [REQ-FR-LSP-6] PRD 19.2 MUST 登记偏离：工具由 fr-tool-lsp 独立插件承载（Q93-A 分组在新裁下变更）；abort 探针为 fr 增设面；调用方中止传播对 wire-body 的既有平台缺口本片以 body 截止兜底；默认装配 fr-lsp/fr-tool-lsp 相对 dsh shipped base 的差异按 19.2 条 137 登记。

## Scenarios

Rule: REQ-FR-LSP-1 — 注册表与选路

场景: 末扩展名归一化
  假设 路径分别为 `src/Foo.TS`、`a/b/foo.d.ts`、`C:\proj\Main.CS`、`Makefile`、`.bashrc`、`dir.d/file`
  当 取末扩展名时
  那么 输出前三者分别为 `.ts`/`.ts`/`.cs`，后三者不匹配任何路由

场景: 注册五拒与冲突回滚
  假设 注册分别携带空 id、空扩展表、`.tar.gz` 非法扩展、空语言 id、同 provider 两形重复扩展
  当 注册时
  那么 全部返回 `LSP_INVALID_PROVIDER`；重复 id 与跨 provider 扩展冲突返回 `LSP_CONFLICT`；后验冲突的注册整体回滚（先验合法的扩展不得被预留）

场景: 选路 order-independent 与释放
  假设 两个 provider 覆盖不同扩展
  当 以任意注册序查询两扩展时
  那么 输出各自路由到正确 provider（languageId 注入）；owner 释放后同一扩展返回 `LSP_UNAVAILABLE`

场景: 无路由拒绝
  假设 无 provider 覆盖该扩展
  当 查询时
  那么 返回 `LSP_UNAVAILABLE` 且消息逐字（`no LSP provider handles "<path>"`）

Rule: REQ-FR-LSP-2 — stdio 提供者

场景: servers 配置校验
  假设 servers 分别呈现空表、缺 command、缺 extensionToLanguage、timer 超限、字节帽非正
  当 插件 setup 时
  那么 空表 load 期拒且其余逐项拒（登记前解析，失败零发布）；可执行文件解析失败同样零发布

场景: initialize 与能力协商
  假设 服务器应答 capabilities（位置编码缺省或 utf-16）
  当 初始化完成时
  那么 请求体包含 processId=null/rootUri/工作区目录列表/capabilities；非 utf-16 协商返回错误拒绝；`initialized` 通告发出

场景: 瞬态文档生命周期与请求形状
  假设 一次 goToDefinition/findReferences/goToImplementation/hover 查询
  当 执行时
  那么 输出先 didOpen（languageId/text/version 1）后请求后 didClose；findReferences 请求包含 `context.includeDeclaration=true`；结果按 Location/LocationLink/Hover 归一化

场景: 能力缺失拒绝
  假设 服务器未宣告对应 provider 能力或 textDocumentSync 不支持 open/close
  当 查询时
  那么 返回 `LSP_UNSUPPORTED_OPERATION`

场景: 传输失败单次重试
  假设 已选进程在空闲或写路径死亡
  当 查询失败且原因属于传输面
  那么 干净处置后替换进程重试一次并输出结果；第二次失败原样上报

场景: 关闭阶梯与在途收敛
  假设 插件 dispose 时存在在途查询/排队查询/空闲进程
  当 处置时
  那么 先摘路由后逐进程 shutdown→exit→SIGTERM→SIGKILL（预算内、整范围静默后返回）；在途与排队查询以处置错误结束

场景: 帧化与诊断帽
  假设 服务器发送超帽头/超帽消息/非法 JSON/多帧粘包/大小写 Content-Length
  当 解码时
  那么 合法帧逐个产出；非法立即致命关闭并终止进程（stderr 尾帽入退出消息）

场景: 服务器请求应答四臂
  假设 服务器发起 workspace/configuration、三条 lifecycle 请求、workspace/applyEdit、未知方法
  当 应答时
  那么 configuration 每项返回静态值、lifecycle 返回空、applyEdit 返回错误拒绝、未知返回错误拒绝（均不终止服务）

场景: abort 阶梯
  假设 查询在队列等待或请求在途时收到中止
  当 中止到达时
  那么 队列等待立即放弃且不启动服务器；在途请求输出 `$/cancelRequest` 并在 killGrace 内等结算，未结算即 teardown；预中止不产生 I/O

Rule: REQ-FR-LSP-3 — 所有权与取消载体

场景: owner 取自身份
  假设 fr-lsp-stdio 在 setup 登记 provider
  当 注册分发运行在另一个插件的服务面内
  那么 返回的 owner 取自内核 `caller_activation`（非请求体字段）

场景: watch 释放
  假设 fr-lsp-stdio 已登记 watch("lsp", release-by-owner)
  当 其激活处置时
  那么 内核在活性门翻转后、teardown export 前投递 `{"owner": id}`，fr-lsp 输出按 owner 批量摘除路由与 id 预留

场景: alive 修剪残留
  假设 某 owner 的 teardown 被 cleanup 预算孤儿化且释放投递未达
  当 fr-lsp 下一次注册或查询时
  那么 输出以 `activation_alive` 摘除已死 owner 的条目（查询撞死 owner 先摘后按 `LSP_UNAVAILABLE` 返回）

场景: 取消探针与 body 截止
  假设 工具调用超预算或调用方中止
  当 查询等待切片轮询 tools abort 探针时
  那么 命中中止即走 abort 阶梯并以取消性错误结算；探针服务缺席时 body 截止独立生效

Rule: REQ-FR-LSP-4 — 配置面

场景: lsp-stdio rail 默认与约束
  假设 插件 fr-lsp-stdio 已注册
  当 读取解析后配置并校验时
  那么 servers 逐键默认值按目录行生效、未知键返回错误拒绝、timer 上限与正整数约束生效并输出

Rule: REQ-FR-LSP-5 — 装配面

场景: 五 bundle 默认挂载 service 与 tool
  假设 headless/tui/acp/sdk/web 五 bundle 装配
  当 检查装配清单时
  那么 均含 fr-lsp 与 fr-tool-lsp 行，且不含 fr-lsp-stdio 行

场景: e2e 真装三工件
  假设 headless 默认 bundle + 测试 patch 挂 fr-lsp-stdio + mock stdio 服务器
  当 `fr` 二进制跑 lsp 查询时
  那么 查询经真实 dylib 装配链返回归一化结果，会话日志记录工具调用

## Dependencies

- REQ-FR-TOOLS
- REQ-FR-CONFIG
- REQ-FR-BUILTIN-TOOLS

## Source Trace

- PRD 17（`lsp` 工具行）与 PRD 4.4（`lsp` 缝名逐字）
- dsh packages/lsp/lsp/src/index.ts:158（registry/finalExtension/四操作选路）及其 tests/lsp.spec.ts
- dsh packages/lsp/lsp-stdio/src/*.ts（index/instance/connection/translate/host/framing/protocol/abort，1952 行）及 tests 矩阵
- dsh docs/config-catalog.md:2143-2184（lsp-stdio 配置面）
- dougong doc/maintenance/ownership_requirements.md（ABI v8：caller_activation/watch/activation_alive；0.10.0 已发布）
- confidence: high（源码级 1:1 对齐）

## Open Questions

None.
