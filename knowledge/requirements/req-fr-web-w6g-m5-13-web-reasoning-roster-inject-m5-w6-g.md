---
kind: requirement
id: REQ-FR-WEB-W6G
title: "M5 验收取证：§13 九条逐条落测 + web 时间线 reasoning 行 + roster inject 缺口根修（M5 W6-g 收口切片）"
status: proposed
liveness: auto
tags: [web, acceptance, roster, reasoning, m5]
---

## Problem

M5 的五入口实现与 W0–W6-f 各切片已收口，但附录 §13 的九条验收从未逐条落成可复现的测试证据：多条只有能力代码、没有「该能力在真实入口上确实成立」的判据。本片把九条逐条变成测试或证据索引，并在取证过程中修复两处真缺口。

**缺口一（PRD 18.5 第 3 项，真缺陷）**：PRD 18.5 的对话时间线要求「流式 markdown、工具卡、reasoning」，样本页 `app.js` 有 `thinkRow`（`reasoningRoot`/`reasoningTitle`/`reasoningSummary`/`thinkBody`），样式表也已逐字节移植，但 `web/src/components/ChatFlow.tsx` 的 `contentText()` 只拼接 `type==='text'` 块，`reasoning` 块被整块丢弃——只有 reasoning 的 assistant 消息会渲染成空正文。dsh 有专门的 `ui-chat/src/client/chat/ReasoningRow.tsx`。W1-e-3 合约只显式排除了「markdown 富渲染」，从未排除 reasoning。

**缺口二（§13 第 7 条取证逮住，真装配缺陷）**：`fr-web-api` 的 `INJECTED_SERVICES` 缺 `subagents`/`officeToPdf`/`pluginInventory`/`pluginManager` 四项。这四个命名空间的 descriptor 都注册了（`descriptors.rs` 有行），但适配器 `require` 这些服务时因未 inject 被 dougong 的 `undeclared_dependency` 门拒绝，浏览器调用恒答 `undeclared_dependency`（渲染为死面）。这类「descriptor 注册了但服务没注入」正是装配完备性纪律点名的盲区：五道门只验证「写了的写得对」，完备性只有合同全集与真机探点两个来源。

其余七条是取证落测，不是新能力：第 3 条需要一次真实 web 装配下的 turn 会话日志与冻结 dsh golden 同型；第 7 条需要浏览器逐 namespace 真实调用；第 8 条需要 18.5 九项的浏览器证据。

## Requirements

- [REQ-FR-WEB-W6G-1] web 时间线 reasoning 渲染 MUST（PRD 18.5 第 3 项）：`assistant/message` 的内容块里 `type==='reasoning'` 的块必须按样本 `thinkRow` 形状渲染为可折叠思考行——根 `disclosureRoot reasoningRoot`、按钮行 `disclosureRow` 带 think 字形 + hover chevron、`disclosureTitle reasoningTitle`（文案「思考」）、`toolSep` 装饰、`reasoningSummary`（折叠摘要取思考文本首个非空行）、`thinkBody`（展开显全文）。文字按 React 默认转义逐字呈现（不引入 markdown 库，与正文块同语义）。同一消息同时有 reasoning 与 text 块时两者都渲染；纯 reasoning 消息渲染思考行而非空正文；无 reasoning 的消息不渲染思考行（不伪造空壳）。折叠切换镜像样本 `bindDisclosures`（`data-expanded` + `hidden`）。

- [REQ-FR-WEB-W6G-2] web-api roster 域服务注入完备 MUST（§13 第 7 条装配缺口根修）：`fr-web-api` 的 `INJECTED_SERVICES` 必须包含其归属 roster 命名空间适配器实际 `require` 的全部域服务：`subagents`（subagents/prompt+interruptByParent）、`officeToPdf`（officeToPdf/render+getGeneration）、`pluginInventory` 与 `pluginManager`（pluginInventory/list、pluginManager 十二法，两者都由 `fr-plugin-inventory` provide）。缺任一项时该命名空间的每个调用答 `undeclared_dependency`。必须有一等值钉测锁住该集合，防回退。

- [REQ-FR-WEB-W6G-3] web 会话日志与 headless 逐事件同型 MUST（§13 第 3 条）：同一任务经真实 web 装配（真 cdylib 工件 + 网关 `rpc-dispatch` 面上的 `session/create` 与 `session/prompt`）驱动的一轮 bash 往返，其落盘 v4 会话日志必须与冻结 dsh golden 在三维度一致——工具名集、事件类型集、每类事件的字段路径集。Web 入口在 `user/message` 的 `source` 上记录调用方（恒 `rpcId`，可选 `clientTimeZone`/`principal`，dsh `session-controller/src/index.ts:480-486`）是入口差异而非 wire 偏差，这六个路径作为可选路径放行；除此以外不得有多余字段路径。

- [REQ-FR-WEB-W6G-4] roster 逐 namespace 浏览器取证 MUST（§13 第 7 条）：浏览器 e2e 必须经页面同源 cookie 对每个 roster unary 命名空间发一次真实 `/api/<namespace>/<method>` 调用，判据是应答不得为 `gateway/invocation-unavailable`（descriptor 未注册）且不得为 `undeclared_dependency`（服务未注入）；至少一个命名空间（pluginInventory/list）必须答出真实业务值。stream 型 roster 行（job/list、terminal/attach+retain、workspace/follow、workspaceFiles/changes）走 mux，不在 unary 循环内，由 Rust mux 探针覆盖。

- [REQ-FR-WEB-W6G-5] 18.5 九项浏览器证据 MUST（§13 第 8 条）：Playwright 覆盖 18.5 九项——完整 turn 含流式思考渲染（1）、审批无幽灵卡（2）、时间线 reasoning 行（3）、附件座位与草稿（4）、设置页 live describe（5）、斜杠菜单（6）、新建会话行 + 行菜单 + fork 入口（8/2）、plan/goal（7，各切片证）、TLS 一次 https 会话 + 反代部署面（8）。markdown 富渲染不在 M5（PRD 19.2 条 81）。

- [REQ-FR-WEB-W6G-6] 九条验收证据索引 MUST（§13）：落 M5 验收证据索引（PRD §19.2 决策记录 + `specs/generated/` 对应 web 合约与测试选择器），逐条给出证据载体（测试名/脚本）与复现命令，供 Contract Acceptance 与后续回归直接引用。

## Scenarios

Rule: REQ-FR-WEB-W6G-1 — 时间线 reasoning 行

场景: reasoning 与正文并存都渲染
  假设 assistant/message 含 [reasoning「先确认形状。
再动手实现。」, text「答案正文」]
  当 ChatFlow 渲染该事件
  那么 markup 含 reasoningRoot/reasoningTitle/reasoningSummary/thinkBody 与「思考」，折叠摘要含「先确认形状。」，正文仍含「答案正文」

场景: 纯 reasoning 消息不渲染空正文
  假设 assistant/message 只含 [reasoning「只有思考」]
  当 ChatFlow 渲染
  那么 含 reasoningRoot 与「只有思考」，不因无 text 块而只剩空 assistantBody

场景: 无 reasoning 不伪造思考行
  假设 assistant/message 只含 [text「普通回答」]
  当 ChatFlow 渲染
  那么 不含 reasoningRoot，含「普通回答」

Rule: REQ-FR-WEB-W6G-2 — roster 注入完备

场景: roster 域服务全部注入
  假设 读 fr-web-api 的 INJECTED_SERVICES
  当 逐个核对 subagents/officeToPdf/pluginInventory/pluginManager 及其余 roster 域服务
  那么 每项都在集合内（缺任一项即 undeclared_dependency，浏览器面变死）

Rule: REQ-FR-WEB-W6G-3 — web 日志同型

场景: web turn 会话日志与冻结 golden 同型
  假设 真实 web 装配 + 脚本 provider（bash 工具往返）经网关 RPC 驱动 create+prompt
  当 读回落盘 v4 日志与 golden 比较
  那么 工具名集、事件类型集、每类字段路径集一致（六个入口专属 source 路径可选），且 tool/result 文本为 CLI_TOOL_ROUND_TRIP

Rule: REQ-FR-WEB-W6G-4 — roster 浏览器取证

场景: 每个 roster unary 命名空间应答非 undeclared
  假设 浏览器带 cookie 对每个 unary 命名空间发真实调用
  当 收集应答
  那么 无一答 gateway/invocation-unavailable 或 undeclared_dependency，且 pluginInventory/list 答真实值

场景: deliverables 路由在线
  假设 浏览器 GET /api/present.host
  当 收集状态
  那么 状态为 200（桌面臂）或 409（无桌面打开器），非 404-from-no-route

Rule: REQ-FR-WEB-W6G-5 — 18.5 浏览器面

场景: 真实会话的行与 fork 入口
  假设 浏览器新建会话
  当 会话行出现后打开其行菜单
  那么 行菜单（role=menu）可见且含「分叉会话」

场景: 斜杠菜单可开
  假设 浏览器新建会话后在 composer 输入「/」
  当 斜杠菜单挂载
  那么 .slashMenu 出现

Rule: REQ-FR-WEB-W6G-6 — 验收索引

场景: 九条逐条有证据
  假设 读 M5 验收证据索引（PRD §19.2 + web 合约）
  当 逐条核对九项
  那么 每项都给出至少一个测试名或脚本载体与复现命令

## Dependencies

- REQ-FR-WEB-COMPONENTS（时间线组件本体，本片补 reasoning 行）
- REQ-FR-WEB-API（roster 适配器注入面）
- REQ-FR-WEB-SESSION（session create/prompt 的 wire 面）
- REQ-FR-WEB-W6F（web turn 驱动的前置：默认模型选择 + 事件源 + 活读快照）
- REQ-FR-WEB（§13 九条验收的总需求；其第 9 条款承载前端与验收收口口径）

## Source Trace

- PRD 18.5/§19.2 §13（九条验收标准原文）
- doc/prd.md#18.5（能力清单，第 3 项含 reasoning）、doc/prd.md#19.2 条 81（markdown 富渲染延后 + reasoning 形状）
- 参考实现：`packages/client/ui-chat/src/client/chat/ReasoningRow.tsx`、`ReasoningContent.tsx`（dsh 思考行）、`packages/api/session-controller/src/index.ts:480-486`（user 消息 source）、`doc/dsh-web-reference/` 的 `thinkRow`/`disclosure`
- 样本真源：`doc/dsh-web-reference/`（thinkRow 形状）、`web/src/styles/chat.css`（reasoningRoot/reasoningSummary/thinkBody 样式已移植）
