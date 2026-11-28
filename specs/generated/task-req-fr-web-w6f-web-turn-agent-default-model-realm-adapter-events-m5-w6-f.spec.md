spec: task
name: "M5 W6-f web 下 turn 不驱动根修：agent-default-model 服务 + 入口迁移 + 会话 realm 路由补齐 + adapter 目录 + $events 源 + 活读快照"
satisfies: [REQ-FR-WEB-W6F]
tags: [web, entry, agent-loop, llm, m5, defect]
---
## 意图

W6-e 的浏览器 e2e 落定时暴露出 P0 缺陷：`fr --profile web` 下 `session/prompt` 答 `accepted:true`，模型却永不响应（mock provider 收到 0 个真实 turn 请求；`fr headless` 同一 provider 同一 prompt 正常）。W6-f 用 `FR_KERNEL_DEBUG=1` 台账 + 会话日志真机取证，把根因钉到**一条装配缺口与四处连带缺陷**，逐源对齐 dsh 修复：

1. **根因**：web 的 `session/create` 从不携带 `provider`/`model`。driver 在 `prepare_request` 处按设计 fail-closed，日志逐事件为 `turn/start → step/start → step/end → turn/end{reason:error,"has no provider/model"}`，且 ledger 中该会话零 `svc=llm` require。对照 dsh：`agents.create`/`resume` 都传 `agentOptions: this.agentOptions()`，而 `agentOptions()` 读 `ctx.agentDefaultModel.currentSelection()`（`session-controller/src/agent.ts`）。fr 此前把这个选择烘成 host 专有 facts（`assembly.rs::model_facts`，从 `llm-primary` 行 config 拼），而 dsh 的 `llm-deepseek` 行根本不声明 `provider`/`model`——这是 fr 的发明物，且 headless/TUI 各读一份、web 一份都没有，天然多源。
2. **连带一**：`session/selectModel` 必失败。`agent#METHOD_SET_OPTIONS`(14) 不在 `session_method_entry()` 的会话 realm 路由表里，`dispatch_routed` 于是不路由进 realm，落到 parent 本地 session 表并答 `agent "<sid>" is not registered`（会话其实是活的）。
3. **连带二**：`session/modelCatalog` 恒空。`fr-llm-deepseek` 的 `production_dependencies` 从不设 `discover_models`，DeepSeek adapter 的 `list_models` 因此只回空表；dsh 的 `llm-deepseek-api-key` 明确 `discoverModels: () => connection.models.map(catalogModelInfo)`。目录空使 `/model` 菜单无项。
4. **连带三**：`$events` 流 open 恒答 `gateway/service-unavailable`。hub 的 Host facts（事件源）在生产路径从未注册（`METHOD_REGISTER_EVENTS` 零生产调用者），浏览器整个实时传输（timeline follow、control 流、交互事件）因此打不开。dsh 由 `api-remotes` 插件 `registerRemoteEvents` 注册；fr 的 gateway 已自带转发桥，由 API 行在 attach 时补上该座。
5. **连带四**：follow 快照走持久化冷读，其 cursor 落后于活总线并合成开口回合收尾，导致 `session event stream skipped seq N`。dsh 的 `inspect`/`inspectApiSession` 走 `ctx.sessionQuery.observeSession`（活优先）。fr 的 `session-query#observe` 已是活优先，`read_log` 改用它。

## 决策

- **新增 `agent-default-model` 服务，五入口统一读它**（2026-11-28 用户裁决 A）：按 dsh `packages/core/agent-default-model` 逐源建 `fr-agent-default-model` cdylib 插件（provide `agent-default-model`，零 inject/listen，config `provider`/`model`/`reasoning-effort`，方法 `describe`/`currentSelection`），五 bundle 各加一行。headless、TUI、web-api 三个消费方改经该服务读；ACP/SDK 保持各自行的 `provider`/`model`/`initialize` 参数（dsh 对位：ACP 读 `acp` 行 config，SDK 读 `initialize` 参数）。**撤销 host 的 facts 烘 model**（`assembly.rs` 的 `model_facts`/`entry_facts` 的 `model` 键/`relay_facts` 的 model 段），因为它既是 fr 发明物又是多源之一。`entryConfig`（声明行配置）保留：TUI 的 `show-reasoning` 门读它。
- **服务只提供读面，不提供 dsh 的 `saveSelection`**：dsh 的 `saveSelection` 经 `configEditor` 服务写 profile 入口；fr 的 settings 行只在 web bundle，静态 inject 会让其余四入口 `inactive_dependency` 永久 Pending。headless 合约早已备案「saveSelection 写回结构性缺席」；本片沿用该裁决，服务保持零依赖、五 bundle 皆可激活。
- **`llm-primary` 行去掉 `provider`/`model`/`reasoning-effort`**：dsh 的 `llm-deepseek` 行不声明这些键；它们迁到 `agent-default-model` 行。五 bundle 的 `agent-default-model` 行携带 dsh base patch 的 `deepseek-official`/`deepseek-flash` 对（TUI 额外保留其既有 `reasoning-effort: high`）。`provider_wiring` 的路由补丁测试同步改打在 `agent-default-model` 行。
- **会话 realm 路由表补齐 `SET_OPTIONS`**：`session_method_entry` 增补 `METHOD_SET_OPTIONS → "set-options"`，使 `selectModel` 落到 realm child（与 `STATUS`/`INBOX_MUTATE`/maintenance 三件套同表）。缺这条的形态是「活会话答 not registered」，由 `parent_routes_session_calls_into_the_realm` 钉测的反例锁死。
- **adapter advisory 目录接线**：`fr-llm-deepseek::production_dependencies` 设 `discover_models`，用既有的 `model_info::catalog_model_info`（dsh `catalogModelInfo` 逐源）把 `connection.models` 投影成 `LlmModelInfo`。
- **`$events` 事件源在 web-api attach 注册**：`fr-web-api` 的 `attach` 在 `register_descriptors`/`register_on_carrier` 之后调 `typertGateway#register-events {home}`（dsh `api-remotes` 的 `registerRemoteEvents` 座，`home` 取 `$HOME`，仅用于显示路径缩写）。`fr-web-api` 的 descriptor inject 表加 `session-query`（活读）与 `agent-default-model`（路由）。
- **follow/page 快照走 `session-query#observe`**：`read_log` 改调 observe（活优先），再把 `{source,header,inheritedEventCount,events}` 重排成既有 `{header,inheritedEventCount,events}` 文档，所有读者不变。这条消除 `skipped seq`，因为快照 cursor 现在等于活日志最后 seq。
- **e2e turn 用例由 `test.fixme` 转真用例**：`web/tests/e2e/chat-turn.spec.ts` 的第 1 条现在断言 `#convScroll` 含 `mocked answer` 且 provider `turnCount()>0`；`web_entry.rs` 的护栏钉测反转为「不得是 fixme 且必须断言答案」。
- **不改 dsh 协议逐字面**：工具名/提示词/会话事件字段/wire 形状零改动；本片的全部落点都是装配与读取源，`agent-default-model` 的 wire 面是 fr-own（dsh 是同进程函数调用，无 wire 对位）。

## 边界

### Allowed Changes
- crates/fr-agent-default-model/**
- Cargo.toml
- crates/fr-wire/src/services.rs
- crates/fr-schema/src/registry.rs
- crates/fr-config/src/bundles/headless/fr.patch.yml
- crates/fr-config/src/bundles/tui/fr.patch.yml
- crates/fr-config/src/bundles/acp/fr.patch.yml
- crates/fr-config/src/bundles/sdk/fr.patch.yml
- crates/fr-config/src/bundles/web/fr.patch.yml
- crates/fr/src/assembly.rs
- crates/fr-headless/src/plugin_shell.rs
- crates/fr-headless/src/runner.rs
- crates/fr-tui/src/plugin_shell.rs
- crates/fr-web-api/src/session.rs
- crates/fr-web-api/src/session/tests.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-agent-loop/src/plugin_shell.rs
- crates/fr-llm-deepseek/src/plugin_shell.rs
- crates/fr/tests/dump_cli.rs
- crates/fr/tests/host_boot.rs
- crates/fr/tests/provider_wiring.rs
- crates/fr/tests/quality_scope_gates.rs
- crates/fr/tests/web_entry.rs
- doc/catalog/config-catalog.md
- web/tests/e2e/chat-turn.spec.ts
- doc/prd.md
- doc/requirements-intake.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w6f-turn-driven.spec.md

### Forbidden
- 不得改任何工具名、工具 schema、提示词文本或会话事件字段（协议逐字纪律）
- 不得让 `agent-default-model` 声明非空静态 inject（会让非 web 入口 `inactive_dependency` Pending）
- 不得在 `fr-agent-default-model` 里实现 `saveSelection` 写回（无 settings 依赖；沿用既有「写回结构性缺席」备案）
- 不得让 web 的 `session/create` 再回退到不带 route 的形态
- 不得用 `--test-threads=1` 掩盖并发 flake，不得放宽任何断言或 lint
- 不得把 `llm-primary` 行重新加回 `provider`/`model`

## 完成条件

### Rule: default-model-service — 默认模型服务

场景: 裸行取 rail 默认对
  测试:
    Package: fr-agent-default-model
    Filter: a_bare_row_takes_the_rail_defaults
  层级: unit
  假设 行 config 为空
  当 currentSelection
  那么 provider=deepseek-official、model=deepseek-flash、无 reasoningEffort 键

场景: 行配置胜默认
  测试:
    Package: fr-agent-default-model
    Filter: the_row_values_win_over_the_defaults
  假设 行声明 provider=openai/model=gpt-5/reasoning-effort=high
  当 currentSelection
  那么 三个值原样出现在应答里

场景: 非字符串与空串拒绝激活
  测试:
    Package: fr-agent-default-model
    Filter: a_non_string_field_is_refused
  层级: unit
  假设 行声明 provider=7
  当 setup 解析配置
  那么 激活拒绝且 stderr 写下 "provider must be a string"

场景: 描述符零依赖边
  测试:
    Package: fr-agent-default-model
    Filter: descriptor_declares_no_dependency_edge
  层级: unit
  假设 读描述符
  当 检查 inject/listen
  那么 inject=[] 且 listen={}（服务在五个 bundle 都能激活）

### Rule: entry-migration — 入口迁移

场景: headless 读服务取路由
  测试:
    Package: fr-headless
    Filter: create_path_drives_to_completion_and_prints_the_answer
  假设 agent-default-model 答 deepseek-official/deepseek-flash
  当 创建会话
  那么 create 携带 provider/model，run 完成退出 0

场景: headless 描述符注入服务
  测试:
    Package: fr-headless
    Filter: descriptor_declares_the_runner_surface
  假设 读 fr-headless 描述符
  当 检查 inject
  那么 含 agent-default-model（dsh runner 的 agentDefaultModel inject 对位）

场景: TUI 读服务取路由
  测试:
    Package: fr-tui
    Filter: create_session_carries_the_default_model_selection
  假设 agent-default-model 答 deepseek-official/deepseek-flash/high
  当 新建会话
  那么 agent#create 携带三个 route 字段

场景: web create 携带默认选择
  测试:
    Package: fr-web-api
    Filter: create_carries_the_default_model_selection
  假设 agent-default-model 答 deepseek-official/deepseek-flash
  当 session/create
  那么 agent#create 携带 provider=deepseek-official、model=deepseek-flash

场景: web fork 携带默认选择含 effort
  测试:
    Package: fr-web-api
    Filter: fork_carries_the_default_model_selection
  假设 agent-default-model 答 p1/m1/high
  当 session/fork
  那么 agent#create 携带三字段

场景: 服务缺席即不伪造路由
  测试:
    Package: fr-web-api
    Filter: fork_omits_the_route_when_the_default_model_is_absent
  假设 agent-default-model 未挂载
  当 session/fork
  那么 create 不带 provider/model（driver 自报 has no provider/model）

场景: host 不再烘 model facts
  测试:
    Package: fr
    Filter: entry_facts_injected_through_document_rows
  假设 headless 启动
  当 读回入口 facts
  那么 只有 app.argv，无 model 段

场景: 冻结 M1 清单含新行
  测试:
    Package: fr
    Filter: default_assembly_matches_the_frozen_m1_manifest
  假设 dump-config --default-only
  当 读 rows
  那么 含 agent-default-model 且其余行序不变

### Rule: realm-routing — 会话 realm 路由

场景: SET_OPTIONS 路由进 realm
  测试:
    Package: fr-agent-loop
    Filter: parent_routes_session_calls_into_the_realm
  假设 父已为 s1 spawn realm 41
  当 dispatch_routed(SET_OPTIONS, {sessionId:s1,...})
  那么 realm_require 打到 realm 41、method 14、原 payload

场景: 未注册会话仍拒绝
  测试:
    Package: fr-agent-loop
    Filter: parent_routes_session_calls_into_the_realm
  层级: unit
  假设 会话 ghost（未注册 id）无 realm
  当 dispatch_routed(send, ghost)
  那么 答 agent "ghost" is not registered

### Rule: adapter-catalog — adapter 目录

场景: 生产目录答声明模型
  测试:
    Package: fr-llm-deepseek
    Filter: the_production_catalog_answers_the_declared_models
  假设 production_dependencies(默认行)
  当 discover_models(deepseek-official)
  那么 回两条默认目录项（deepseek-flash/DeepSeek-V4.1-Flash、deepseek-v4-pro），provider 字段均为路由键

### Rule: events-source — 事件源

场景: attach 注册事件源
  测试:
    Package: fr-web-api
    Filter: the_rpc_call_face_is_registered_after_the_grant
  假设 attach 走完
  当 检查 require 记录
  那么 含对 typertGateway 的 require（事件源注册）

### Rule: live-snapshot — 活读快照

场景: follow 快照走活优先观察面而非冷读（活优先优先于冷读的回退链）
  测试:
    Package: fr-web-api
    Filter: follow_reads_the_live_first_observation_not_the_cold_read
  假设 observe 答三事件日志
  当 session/follow
  那么 cursor=2 且调用记录里有 session-query#observe、无 session-persistence

### Rule: e2e — 浏览器端到端

场景: 完整 turn 在浏览器流出答案
  测试:
    Package: fr
    Filter: web_e2e_specs_cover_the_acceptance_surface
  假设 chrome e2e lane 跑 chat-turn
  当 新建会话→填 prompt→发送
  那么 时间线含 mocked answer 且 provider turnCount>0；该 spec 不得是 test.fixme

## Out of Scope

- dsh 的 `saveSelection` 写回（无 settings 依赖；沿用「写回结构性缺席」既定备案）
- ACP/SDK 改读 `agent-default-model`（dsh 对位本就各读自己行/initialize 参数）
- `$events` 的 waterfall 应答链改造（本片只补事件源注册，不改瀑布语义）
- `llm-primary` 行之外 provider 行列的目录扩展（只接线 deepseek 的 advisory catalog）
