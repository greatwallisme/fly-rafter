spec: task
name: "M5 W6-h 会话统计投影单元 sessionStats：fr-session-stats 插件 + Activity pill 的 tok/s 与时间弹层"
satisfies: [REQ-FR-WEB-W6H]
tags: [web, projection, stats, m5]
---
## 意图

fr 的 web 前端逐字移植了 dsh 统计条（`web/src/components/stats/StatsPills.tsx` 的 Activity/Usage pill），但 dsh 的 `sessionStats` 投影单元在 fr 侧从未存在：dsh 由独立包 `@deepseek-ai/dsh-session-stats` 注册（web bundle 行 `session-stats`），fr 的 `rg 'sessionStats' crates/` = 0 命中。于是 `ComposerBase.tsx` 的 `useProjection('sessionStats')` 恒 `undefined`、`ActivityPill` 恒走窗口回退 `deriveStats`，而 `App.tsx` 的 `timelineFoldRows` 只填 `kind/turn/outputTokens`（`ttftMs`/`decodeMs` 恒 null、无 timing、无 tool-result 行）——**Activity pill 的 tok/s 与时间弹层恒空**。dsh 该投影存在的整个理由=窗口分页（`maxMessages` 默认 50），投影给 whole-log 总计；fr 用窗口 fold 顶替，翻旧页/compaction 后计数还会漂。本片按 dsh 逐源落地该单元并接回前端数据源（前端零改）。

## 决策

- **独立 crate `fr-session-stats`**（2026-12-06 用户裁决：新建独立包，1:1 对标 dsh `@deepseek-ai/dsh-session-stats`）：cdylib+rlib，provide `session-stats`、inject `session-projections`、listen 空。setup 先 grant `session-projections` relay 本插件的 fold-call 权（Q110′A′ permission-presets 判例）、再注册单元 `sessionStats`（key、stateVersion 1、fold/view 端点）。
- **装配只在 web bundle**：dsh 只在 `packages/bundle/web-app/cordis.patch.yml:102` 挂 `session-stats` 行（base/headless/tui/acp/sdk 皆无），故 fr 只在 web bundle 加行、**不入 manifest**。`fr-wire::services::session_stats` 名字常量入 `quality_scope_gates.rs` 的冻结 extension roster；config-catalog 随行再生。
- **fold 逐条对齐 dsh `projection.ts`**：计数权威是 `step/end`（completed/failed/cancelled/max-tokens 步都恰落一条），而非 `assistant/message`；llm/ttft/decode 三个 wall 面按 step/start→首 token→message 三锚累积；tool 时间按 callId 配对 `tool/call`→`tool/result`，`turn/end` 清未落 result 的 pending。
- **wire view 裁剪为八 totals**：fold 的边界状态（lastTurn/openStep/pendingCalls）绝不下发（dsh `wire.view` = `state` 的八键子集）。
- **前端零改**：`composerBase.sessionStats` 由既有 `useProjection('sessionStats')` 供给；投影到场后 `ActivityPill` 优先取投影值、未服务才回退窗口 fold（`StatsPills.tsx` 既有注释口径）。

## 边界

### Allowed Changes
- crates/fr-session-stats/**
- crates/fr-wire/src/services.rs
- crates/fr/src/manifest.rs
- crates/fr-config/src/bundles/web/fr.patch.yml
- crates/fr/tests/quality_scope_gates.rs
- crates/fr/tests/web_entry.rs
- Cargo.toml
- doc/prd.md
- doc/requirements-intake.md
- doc/catalog/config-catalog.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w6h-sessionstats-fr-session-stats-activity-pill-tok-s-m5-w6-h.spec.md

### Forbidden
- 不得把 `session-stats` 行加进 base/manifest（dsh 只在 web bundle 挂该行）
- 不得让 view 下发 fold 边界状态（lastTurn/openStep/pendingCalls）
- 不得用 `assistant/message` 当计数权威（会重复计 max-tokens 空消息、漏计 cancelled 步）
- 不得让未配对的 `tool/result` 计 toolMs
- 不得修改本合约 `satisfies` 的 knowledge 条款

## 完成条件

### Rule: registered — 插件与注册

场景: 注册序列 grant 后注册一个单元
  测试:
    Package: fr-session-stats
    Filter: setup_grants_then_registers_one_unit
  层级: unit
  假设 setup 带 fake host vtable
  当 装配
  那么 grants 含 (`session-projections`, `session-stats`)；requires 恰一条 register，key=`sessionStats`、stateVersion=1、fold/view 指向本服务

场景: descriptor 声明 provide/inject 且 listen 空
  测试:
    Package: fr-session-stats
    Filter: descriptor_declares_service_inject_and_quiet_listen
  层级: unit
  假设 读 fr-session-stats descriptor
  当 解析
  那么 provide=[session-stats]、inject=[session-projections]、listen={}

### Rule: fold — 折叠语义

场景: step/end 区分 turn 与 step
  测试:
    Package: fr-session-stats
    Filter: step_end_counts_turns_and_steps_distinctly
  层级: unit
  假设 两 turn 三步各一条 step/start→assistant/message→step/end
  当 fold
  那么 turns=2、steps=3、llmMs 为各步 wall 之和

场景: 首 token 与 decode 折叠
  测试:
    Package: fr-session-stats
    Filter: first_token_and_decode_fold_from_the_attempt_and_message
  层级: unit
  假设 step/start(100)→attempt 首 token(150)→message(400) 带 12 output
  当 fold
  那么 ttftSteps=1、ttftMs=50、decodeMs=250、decodeTokens=12

场景: 无首 token 的消息不计 ttft/decode
  测试:
    Package: fr-session-stats
    Filter: a_message_without_first_token_records_no_ttft_or_decode
  层级: unit
  假设 step/start→message 无 attempt 首 token
  当 fold
  那么 llmMs 照常、ttftSteps=0、decodeMs=0、decodeTokens=0

场景: tool 按 callId 配对
  测试:
    Package: fr-session-stats
    Filter: tool_time_pairs_by_call_id
  层级: unit
  假设 tool/call c1(10)→tool/result c1(40)、c2(100)→c2(130)
  当 fold
  那么 toolMs=60

场景: 未配对 tool/result 不计
  测试:
    Package: fr-session-stats
    Filter: an_unmatched_tool_result_adds_nothing
  层级: unit
  假设 单个无前置 call 的 tool/result
  当 fold
  那么 toolMs=0

场景: turn/end 丢弃未落 result 的 pending
  测试:
    Package: fr-session-stats
    Filter: turn_end_drops_pending_calls
  层级: unit
  假设 tool/call 后 turn/end，再补迟到 result
  当 fold
  那么 toolMs=0

场景: seeded fold 从检查点续算
  测试:
    Package: fr-session-stats
    Filter: seeded_fold_continues_from_the_checkpoint_state
  层级: unit
  假设 一 turn 的 fold 作 seed + 第二 turn 的 tail
  当 fold_from
  那么 turns=2、steps=2、llmMs 为两步之和

### Rule: view — wire 裁剪与 fold 端点

场景: view 只发八 totals
  测试:
    Package: fr-session-stats
    Filter: view_crops_to_the_published_totals
  层级: unit
  假设 状态含 totals 与 lastTurn/openStep/pendingCalls
  当 view
  那么 value 八键齐、不含边界状态

场景: fold 端点答单元状态
  测试:
    Package: fr-session-stats
    Filter: fold_endpoint_answers_the_unit_state
  层级: unit
  假设 一条 step/start→assistant/message→step/end 的日志
  当 fold 端点
  那么 state.totals 的 turns/steps/llmMs 命中

### Rule: assembly — 真机装配与消费

场景: web 装配后投影键可读
  测试:
    Package: fr
    Filter: web_assembly_serves_the_session_stats_projection_key
  层级: integration
  假设 真装 web profile 并创建会话
  当 读 session/projections
  那么 values 含 sessionStats 且为全零八键

## Questions

- [x] RESOLVED: 落位——新建独立 crate `fr-session-stats`（2026-12-06 用户裁决，1:1 dsh 独立包）。
- [x] RESOLVED: 装配面——只入 web bundle 行（dsh web-app 行 1:1），不入 manifest。
- [x] RESOLVED: 前端——零改（`useSessionStats` 已读该 key）。
