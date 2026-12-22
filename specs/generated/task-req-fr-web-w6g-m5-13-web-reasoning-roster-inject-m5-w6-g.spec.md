spec: task
name: "M5 W6-g 验收取证：§13 九条逐条落测 + web 时间线 reasoning 行 + roster inject 缺口根修"
satisfies: [REQ-FR-WEB-W6G]
tags: [web, acceptance, roster, reasoning, m5]
---
## 意图

W0–W6-f 各切片把 M5 的五入口能力实现完毕，但附录 §13 的九条验收从未逐条落成可复现的测试证据：多条只有能力代码、没有「该能力在真实入口上确实成立」的判据。本片把九条逐条变成测试或证据索引，取证过程中逮住并修复两处真缺口。

**缺口一（PRD 18.5 第 3 项，真缺陷）**：PRD 18.5 的对话时间线要求「流式 markdown、工具卡、reasoning」。样本页 `app.js` 有 `thinkRow`（`reasoningRoot`/`reasoningTitle`/`reasoningSummary`/`thinkBody`），样式表也已逐字节移植进 `web/src/styles/chat.css`，但 `web/src/components/ChatFlow.tsx` 的 `contentText()` 只拼接 `type==='text'` 块，`reasoning` 块被整块丢弃——只有 reasoning 的 assistant 消息会渲染成空正文。dsh 有专门的 `packages/client/ui-chat/src/client/chat/ReasoningRow.tsx`。W1-e-3 合约只显式排除了「markdown 富渲染」，从未排除 reasoning。

**缺口二（§13 第 7 条取证逮住，真装配缺陷）**：`fr-web-api` 的 `INJECTED_SERVICES` 缺 `subagents`/`officeToPdf`/`pluginInventory`/`pluginManager` 四项。这四个命名空间的 descriptor 都注册了（`descriptors.rs` 有行），但适配器 `require` 这些服务时因未 inject 被 dougong 的 `undeclared_dependency` 门拒绝，浏览器调用恒答 `undeclared_dependency`（渲染为死面）。这正是装配完备性纪律点名的盲区：五道门只验证「写了的写得对」，完备性只有合同全集与真机探点两个来源。

其余七条是取证落测，不是新能力：第 3 条需要一次真实 web 装配下的 turn 会话日志与冻结 dsh golden 同型；第 7 条需要浏览器逐 namespace 真实调用；第 8 条需要 18.5 九项的浏览器证据。

## 决策

- **时间线 reasoning 行按样本 `thinkRow` 逐值转写**：`ChatFlow` 在 `assistant/message` 分支先渲染 `ReasoningRow`（根 `disclosureRoot reasoningRoot`、`disclosureRow` 按钮带 think 字形 + hover chevron、`disclosureTitle reasoningTitle`「思考」、`toolSep` 装饰、`reasoningSummary` 折叠摘要、`thinkBody` 展开全文），再渲染正文块。摘要取思考文本首个非空行；展开/折叠镜像样本 `bindDisclosures`（`data-expanded` + `hidden`），用 React `useState` 承载（样本是 DOM 点击切换，无状态库）。think 字形逐值取自样本 `thinkSvg`（14px 盒、1.3 stroke、三条路径），落在 `icons.tsx` 的 `IconThinkOutlineRegular`。文字按 React 默认转义逐字呈现（与正文块同语义，不引 markdown 库）。dsh 的 `ReasoningRow` 在 `reasoning` 与 `text` 之外还带 Markdown 富渲染，本片按 PRD 19.2 条 81 只做纯文本。

- **roster 域服务注入按适配器真实 require 补齐**：`INJECTED_SERVICES` 增 `subagents`/`officeToPdf`/`pluginInventory`/`pluginManager`（后两者都由 `fr-plugin-inventory` provide）。`sessionReferenceResolver` 用 `session-persistence`、`directoryPicker` 用 `fs`、`subagents` 派发用 `agent`——这三个此前已注入，不重复。补一条等值钉测 `every_roster_domain_service_is_injected` 锁住整个集合。

- **web turn 日志同型复用 golden 三维判据**：`web_entry.rs` 加一条探针，在真实 web 装配上（真 cdylib + 网关 `rpc-dispatch` 面的 `session/create` 与 `session/prompt`，`llm-primary` 行经 patch 指向脚本 provider，`FR_PERMISSION_MODE=danger-full-access` 与本机无沙箱后端对齐）驱动一轮 bash 往返，读回落盘 v4 日志与冻结 golden 比较工具名集、事件类型集、每类字段路径集。Web 入口在 `user/message.source` 上记 `rpcId`（恒）/`clientTimeZone`/`principal`（可选）——dsh `session-controller/src/index.ts:480-486` 的入口差异，六个路径作可选放行。

- **roster 浏览器取证走页面同源 `/api`**：新增 `web/tests/e2e/fixtures/api.ts` 的 `callApi`（页面内 `fetch('/api/<endpoint>')`，浏览器 cookie v1 被 `/api` 当 browser Peer 接受），对每个 roster unary 命名空间发真实调用；判据是应答不得为 `gateway/invocation-unavailable`（descriptor 未注册）也不得为 `undeclared_dependency`（服务未注入），`pluginInventory/list` 必须答真实值。stream 型 roster 行走 mux，不在 unary 循环内。

- **18.5 九项浏览器证据补真实会话面**：会话行、行菜单、fork 入口、斜杠菜单都需真实会话才出现，新增用例经 `#brandNewSession` 建会话后断言行菜单（`sessionRowMenuTrigger` → `[role="menu"]` 含「分叉会话」）与 `/` 斜杠菜单。

- **markdown 富渲染仍延后**：PRD 19.2 条 81 登记「Web 时间线以转义纯文本渲染正文与思考」，本片只补 reasoning 行的形状与可折叠语义。

- **e2e 护栏钉测随本片扩展**：`web_e2e_specs_cover_the_acceptance_surface` 增补对 reasoning 断言、roster 全量 RPC 面、fork/slash 锚点的文件面断言，防回退。

## 边界

### Allowed Changes
- web/src/components/ChatFlow.tsx
- web/src/components/icons.tsx
- web/tests/components/components.test.ts
- web/tests/e2e/fixtures/api.ts
- web/tests/e2e/chat-turn.spec.ts
- web/tests/e2e/roster.spec.ts
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-approval/src/lib.rs
- crates/fr/tests/web_entry.rs
- crates/fr/tests/web_components_contract.rs
- doc/prd.md
- doc/requirements-intake.md
- PRD §19.2 / specs/generated web 合约（M5 验收证据索引）
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w6g-m5-13-web-reasoning-roster-inject-m5-w6-g.spec.md
- .planning/2026-11-22-m5-web-entry/**

### Forbidden
- 不得引入任何新 npm 依赖（markdown 渲染库、状态库、DOM 测试环境均禁）
- 不得改 `web/src/styles/**`（样本 CSS 逐字节真源）、`web/src/transport/**`（W1-e-2 已收口面）
- 不得改任何工具名、工具 schema、提示词文本或会话事件字段（协议逐字纪律）
- 不得把 web 入口的 `user/message.source` 入口字段塞进 golden 或反向从 golden 删除（入口差异以可选路径承载，不改 golden）
- 不得用 `--test-threads=1` 掩盖并发 flake，不得放宽任何断言或 lint
- 不得让任何 roster 命名空间的 descriptor 注册而服务不 inject（本片根修的缺陷）

## 完成条件

### Rule: timeline-reasoning — 时间线 reasoning 行

场景: reasoning 与正文并存都渲染
  测试: component_sources_carry_the_sample_geometry_anchors
  层级: unit
  假设 assistant/message 含 reasoning 块与 text 块
  当 ChatFlow 渲染该事件
  那么 源码含 reasoningRoot/reasoningTitle/reasoningSummary/reasoningSummaryText/thinkBody 五锚，且浏览器 e2e 中 `.reasoningRoot` 可见、`.reasoningSummary` 含脚本思考首行 `pondering`、正文仍到达

场景: 纯 reasoning 消息不渲染空正文
  测试: component_sources_carry_the_sample_geometry_anchors
  假设 assistant/message 只含 reasoning 块
  当 ChatFlow 渲染
  那么 渲染思考行（reasoningRoot + 摘要/全文含思考文本），不因无 text 块而只剩空 assistantBody

场景: 无 reasoning 不伪造思考行
  测试: component_sources_carry_the_sample_geometry_anchors
  假设 assistant/message 只含 text 块
  当 ChatFlow 渲染
  那么 不渲染 reasoningRoot，正文含该文本

场景: 思考折叠摘要取首个非空行
  测试: component_sources_carry_the_sample_geometry_anchors
  假设 reasoning 文本首行为空、次行有内容、后续行有内容
  当 渲染折叠态
  那么 摘要恰为次行内容（不取空行、不取全文本）

场景: think 字形取自样本
  测试: component_sources_carry_the_sample_geometry_anchors
  假设 渲染 reasoning 行的 leading 图标
  当 读 `icons.tsx` 的 `IconThinkOutlineRegular`
  那么 以样本 `thinkSvg` 的 14px 盒、1.3 stroke、三条路径转写

### Rule: roster-inject — roster 域服务注入完备

场景: roster 域服务全部注入
  测试: every_roster_domain_service_is_injected
  层级: unit
  假设 读 fr-web-api 的 INJECTED_SERVICES
  当 逐个核对 subagents/officeToPdf/pluginInventory/pluginManager 及 workspace/schedule/jobs/terminals/messageFeedback/sessionFeedback/fs/session-persistence/agent
  那么 每项都在集合内（缺任一项即 undeclared_dependency，浏览器面变死）

场景: 每个 roster unary 命名空间应答非 undeclared
  测试: web_e2e_specs_cover_the_acceptance_surface
  假设 浏览器带 cookie 对每个 unary 命名空间发真实调用
  当 收集应答
  那么 无一答 gateway/invocation-unavailable 或 undeclared_dependency，且 pluginInventory/list 答真实值

场景: deliverables 路由在线
  测试: web_e2e_specs_cover_the_acceptance_surface
  假设 浏览器 GET /api/present.host
  当 收集状态
  那么 状态为 200（桌面臂）或 409（无桌面打开器），非 404-from-no-route

### Rule: web-log-parity — web 会话日志同型

场景: web turn 会话日志与冻结 golden 同型
  测试: web_turn_session_log_matches_the_frozen_dsh_structure
  假设 真实 web 装配 + 脚本 provider（bash 工具往返）经网关 RPC 驱动 create+prompt
  当 读回落盘 v4 日志与 golden 比较
  那么 工具名集、事件类型集、每类字段路径集一致（六个入口专属 source 路径可选），且 tool/result 文本为 CLI_TOOL_ROUND_TRIP

场景: 入口专属 source 路径不冒充 wire 偏差
  测试: web_turn_session_log_matches_the_frozen_dsh_structure
  假设 比较 web 日志与 headless 生成的 golden
  当 user/message 的 source 带 rpcId/clientTimeZone/principal
  那么 这六个路径按可选放行，其余任何多余字段路径判失败

### Rule: browser-185 — 18.5 九项浏览器面

场景: 真实会话的行与 fork 入口
  测试: web_e2e_specs_cover_the_acceptance_surface
  假设 浏览器新建会话
  当 会话行出现后打开其行菜单
  那么 行菜单（role=menu）可见且含「分叉会话」

场景: 斜杠菜单可开
  测试: web_e2e_specs_cover_the_acceptance_surface
  假设 浏览器新建会话后在 composer 输入「/」
  当 斜杠菜单挂载
  那么 .slashMenu 出现

场景: 完整 turn 含流式思考渲染
  测试: web_e2e_specs_cover_the_acceptance_surface
  假设 脚本 provider 先发 thinking 块再发文本
  当 浏览器发一轮 prompt
  那么 时间线含 mocked answer 与 reasoningRoot，provider turnCount>0

### Rule: approval-fail-closed — 审批 fail-closed 链（第 2 条）

场景: 空链与全 delegate 链都落 unavailable
  测试: an_exhausted_delegating_chain_fails_closed_with_the_audit_pair
  层级: unit
  假设 注册一个恒 delegate 的 answerer（web answerer 无浏览器连接时的形态）
  当 approval.request
  那么 outcome=unavailable，审计对写 approval/asked + approval/decided{outcome:unavailable}

场景: 审批无幽灵卡
  测试: web_e2e_specs_cover_the_acceptance_surface
  假设 部署尚未有 turn 请求审批
  当 浏览器挂载
  那么 #composerSeat .qcFrame 计数为 0（不伪造审批卡）

## Out of Scope

- markdown 富渲染（PRD 19.2 条 81：正文与思考都以转义纯文本渲染，不引 markdown 库）
- stream 型 roster 行的浏览器 `/api` 调用（job/list、terminal/attach+retain、workspace/follow、workspaceFiles/changes 走 mux，由 Rust mux 探针覆盖）
- 真实沙箱后端下的审批触发（本机无沙箱后端；第 2 条以 approval 域与 web-answerer 的链语义取证，浏览器侧只证无幽灵卡）
- ACP/SDK 入口的 §13 面（§13 是 Web 入口验收；ACP/SDK 有各自 M2/M4 验收）
