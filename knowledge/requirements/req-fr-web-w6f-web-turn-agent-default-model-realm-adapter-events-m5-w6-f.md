---
kind: requirement
id: REQ-FR-WEB-W6F
title: "Web 下 turn 不驱动根修：agent-default-model 服务 + 入口迁移 + 会话 realm 路由补齐 + adapter 目录 + $events 源 + 活读快照（M5 W6-f 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, agent-loop, llm, defect, m5]
---

## Problem

`fr --profile web` 下 `session/prompt` 答 `accepted:true`，模型永不响应：mock provider 收到 0 个真实 turn 请求，而 `fr headless` 同一 provider 同一 prompt 正常。本切片用 `FR_KERNEL_DEBUG=1` 台账 + 会话日志真机取证，得到一条根因与四处连带缺陷。

**根因（根）**：web 的 `session/create` 从不携带 `provider`/`model`。driver 线程正常启动、收到 followup、开 turn 1 与 step 1，随后在 `prepare_request` 处按设计拒绝（缺少路由即拒绝）；会话日志逐事件为 `turn/start → step/start → step/end → turn/end{reason:error,"has no provider/model"}`，且 ledger 中该会话零 `svc=llm` require。对照 dsh：`agents.create`/`resume` 都传 `agentOptions: this.agentOptions()`，而 `agentOptions()` 读 `ctx.agentDefaultModel.currentSelection()`（`packages/api/session-controller/src/agent.ts`）。fr 此前把这个选择烘成 host 专有 facts（`crates/fr/src/assembly.rs::model_facts`，从 `llm-primary` 行 config 拼），而 dsh 的 `llm-deepseek` 行根本不声明 `provider`/`model`——这是 fr 的发明物，且 headless/TUI 各读一份、web 一份都没有，天然多源。

**连带一**：`session/selectModel` 必失败——`agent#METHOD_SET_OPTIONS`(14) 不在 `session_method_entry()` 的会话 realm 路由表里，`dispatch_routed` 不路由进 realm，落到 parent 本地 session 表并答 `agent "<sid>" is not registered`（会话其实是活的）。

**连带二**：`session/modelCatalog` 恒空——`fr-llm-deepseek::production_dependencies` 从不设 `discover_models`，DeepSeek adapter 的 `list_models` 因此只回空表；dsh 的 `llm-deepseek-api-key` 明确 `discoverModels: () => connection.models.map(catalogModelInfo)`。目录空使 `/model` 菜单无项。

**连带三**：`$events` 流 open 恒答 `gateway/service-unavailable`——hub 的 Host facts（事件源）在生产路径从未注册（`METHOD_REGISTER_EVENTS` 零生产调用者），浏览器整个实时传输（timeline follow、control 流、交互事件）打不开。dsh 由 `api-remotes` 插件 `registerRemoteEvents` 注册。

**连带四**：follow 快照走持久化冷读，其 cursor 落后于活总线并合成开口回合收尾，导致 `session event stream skipped seq N`。dsh 的 `inspect`/`inspectApiSession` 走 `ctx.sessionQuery.observeSession`（活优先）。

## Requirements

- [REQ-FR-WEB-W6F-1] 默认模型服务 MUST（dsh `packages/core/agent-default-model` 逐源）：新增 `fr-agent-default-model` cdylib 插件，provide `agent-default-model`，零静态 inject、零 listen；config 键 `provider`/`model`/`reasoning-effort`；`currentSelection` 答 `{provider, model, reasoningEffort?}`（effort 缺席则无该键）；`provider`/`model` 缺省取 fr-schema rail 默认（`deepseek-official`/`deepseek-flash`，与 dsh base patch 同值）；非字符串或空串拒绝激活并把原因写 stderr（ABI 无拒绝文本通道）。服务只提供读面，不实现 dsh 的 `saveSelection`（fr 无 `configEditor`；沿用 headless 合约既有「写回结构性缺席」备案）。

- [REQ-FR-WEB-W6F-2] 五 bundle 行 MUST：headless/tui/acp/sdk/web 各加 `agent-default-model` 行并携带 `deepseek-official`/`deepseek-flash`（TUI 保留其既有 `reasoning-effort: high`）；`llm-primary` 行去掉 `provider`/`model`/`reasoning-effort`（dsh 的 `llm-deepseek` 行不声明这些键）。

- [REQ-FR-WEB-W6F-3] 入口迁移 MUST：headless runner、TUI、web-api 的 create/resume 改经 `agent-default-model#currentSelection` 读路由（headless/TUI 描述符 inject 该面，web-api inject 该面）；ACP 保持读自身行 `provider`/`model`、SDK 保持读 `initialize` 参数（dsh 对位）。**撤销 host 的 facts 烘 model**（`model_facts`/`entry_facts` 的 `model` 键/`relay_facts` 的 model 段）；`entryConfig`（声明行配置）保留（TUI `show-reasoning` 门读它）。服务缺席或拒绝时入口不伪造路由，driver 自报 `has no provider/model`。

- [REQ-FR-WEB-W6F-4] 会话 realm 路由补齐 MUST：`session_method_entry` 增补 `METHOD_SET_OPTIONS → "set-options"`，使 `selectModel` 落到 realm child（与 `STATUS`/`INBOX_MUTATE`/maintenance 同表）；缺这条的形态是「活会话答 not registered」。

- [REQ-FR-WEB-W6F-5] adapter advisory 目录接线 MUST：`fr-llm-deepseek::production_dependencies` 设 `discover_models`，用既有的 `model_info::catalog_model_info`（dsh `catalogModelInfo` 逐源）把 `connection.models` 投影成 `LlmModelInfo`；`session/modelCatalog` 与 `/model` 菜单因此有项。

- [REQ-FR-WEB-W6F-6] `$events` 事件源注册 MUST：`fr-web-api` 的 `attach` 在注册描述符与路由之后调 `typertGateway#register-events {home}`（dsh `api-remotes` 的 `registerRemoteEvents` 座；`home` 取 `$HOME`，仅用于显示路径缩写，缺席时为空、不作访问判据）。

- [REQ-FR-WEB-W6F-7] follow/page 快照走活优先观察面 MUST：`read_log` 改调 `session-query#observe`（活优先），再把 `{source,header,inheritedEventCount,events}` 重排成既有 `{header,inheritedEventCount,events}` 文档；这消除 `skipped seq N`，因为快照 cursor 现在等于活日志最后 seq。

- [REQ-FR-WEB-W6F-8] 浏览器 e2e turn 用例转真用例 MUST：`web/tests/e2e/chat-turn.spec.ts` 第 1 条断言 `#convScroll` 含 `mocked answer` 且 provider `turnCount()>0`，不得 `test.fixme`；`crates/fr/tests/web_entry.rs` 的护栏钉测反转为「不得是 fixme 且必须断言答案」。

- [REQ-FR-WEB-W6F-9] 协议逐字不变量 MUST：不改任何工具名、工具 schema、提示词文本或会话事件字段；本片全部落点为装配与读取源。`agent-default-model` 的 wire 面是 fr-own（dsh 同进程函数调用，无 wire 对位）。

## Scenarios

Rule: REQ-FR-WEB-W6F-1 — 默认模型服务

场景: 裸行取 rail 默认对
  假设 行 config 为空
  当 currentSelection
  那么 provider=deepseek-official、model=deepseek-flash、无 reasoningEffort 键

场景: 行配置胜默认
  假设 行声明 provider=openai/model=gpt-5/reasoning-effort=high
  当 currentSelection
  那么 三个值原样出现在应答里

场景: 非字符串拒绝激活
  假设 行声明 provider=7
  当 setup 解析配置
  那么 激活拒绝且 stderr 写下 provider must be a string

场景: 描述符零依赖边
  假设 读描述符
  当 检查 inject/listen
  那么 inject=[] 且 listen={}

Rule: REQ-FR-WEB-W6F-2/3 — 入口迁移

场景: headless 读服务取路由
  假设 agent-default-model 答 deepseek-official/deepseek-flash
  当 创建会话
  那么 create 携带 provider/model，run 完成退出 0

场景: web create 携带默认选择
  假设 agent-default-model 答 deepseek-official/deepseek-flash
  当 session/create
  那么 agent#create 携带 provider=deepseek-official、model=deepseek-flash

场景: web fork 携带默认选择含 effort
  假设 agent-default-model 答 p1/m1/high
  当 session/fork
  那么 agent#create 携带三字段

场景: 服务缺席即不伪造路由
  假设 agent-default-model 未挂载
  当 session/fork
  那么 create 不带 provider/model

场景: host 不再烘 model facts
  假设 headless 启动
  当 读回入口 facts
  那么 只有 app.argv，无 model 段

Rule: REQ-FR-WEB-W6F-4 — 会话 realm 路由

场景: SET_OPTIONS 路由进 realm
  假设 父已为 s1 spawn realm 41
  当 dispatch_routed(SET_OPTIONS, {sessionId:s1,...})
  那么 realm_require 打到 realm 41、method 14、原 payload

场景: 未注册会话仍拒绝
  假设 会话 ghost 无 realm
  当 dispatch_routed(send, ghost)
  那么 答 agent "ghost" is not registered

Rule: REQ-FR-WEB-W6F-5 — adapter 目录

场景: 生产目录答声明模型
  假设 production_dependencies 用默认行
  当 discover_models(deepseek-official)
  那么 回两条默认目录项，provider 字段均为路由键

Rule: REQ-FR-WEB-W6F-6 — 事件源

场景: attach 注册事件源
  假设 attach 走完
  当 检查 require 记录
  那么 含对 typertGateway 的 require

Rule: REQ-FR-WEB-W6F-7 — 活读快照

场景: follow 快照走 observe 而非冷读
  假设 observe 答三事件日志
  当 session/follow
  那么 cursor=2 且调用记录里有 session-query#observe、无 session-persistence

Rule: REQ-FR-WEB-W6F-8 — 浏览器端到端

场景: 完整 turn 在浏览器流出答案
  假设 chrome e2e lane 跑 chat-turn
  当 新建会话→填 prompt→发送
  那么 时间线含 mocked answer 且 provider turnCount>0；该 spec 不得是 test.fixme

## Dependencies

- REQ-FR-WEB-ASSEMBLY（入口装配与 CLI 先于本切片的行装配）
- REQ-FR-WEB-SESSION（消费该面的 session create/prompt/fork 契约）
- REQ-FR-AGENT-LOOP（driver 在缺少路由时即拒绝，是本缺陷的显影面）
- REQ-FR-LLM（provider 路由与 listModels 面）
- REQ-FR-WEB-EVENTS（转发事件桥的既有契约，本片补事件源注册座）

## Source Trace

- doc/w6f-web-turn-not-driven.md（缺陷报告与真机取证链）
- doc/prd.md#19.2（本切片登记的偏差，见 PRD 19.2 条 79/80）
- 参考实现：`packages/core/agent-default-model/src/index.ts`、`packages/api/session-controller/src/{agent,commands}.ts`、`packages/bundle/base/cordis.patch.yml`（agent-default-model 行）、`packages/llm/llm-deepseek-api-key/src/index.ts`（discoverModels）、`packages/api/remotes/src/index.ts`（registerRemoteEvents）
