---
kind: requirement
id: REQ-FR-WEB-W6H
title: "会话统计投影单元 sessionStats：fr-session-stats 插件 + Activity pill 的 tok/s 与时间弹层（M5 W6-h 切片模型）"
status: proposed
liveness: auto
tags: [web, projection, stats, m5]
---

## Problem

fr 的 web 前端逐字移植了 dsh 的统计条（`web/src/components/stats/StatsPills.tsx` 的 Activity/Usage pill），但 dsh 的 **`sessionStats` 投影单元**在 fr 侧从未存在：dsh 由独立包 `@deepseek-ai/dsh-session-stats` 注册（`packages/session/session-stats`，web bundle 行 `session-stats`），而 `rg 'sessionStats' crates/` = 0 命中。

后果：`web/src/components/composer-base/ComposerBase.tsx` 的 `useProjection('sessionStats')` 恒返回 `undefined`，`ActivityPill` 因此**恒走窗口回退** `deriveStats`；而 `App.tsx` 的 `timelineFoldRows` 只填 `kind/turn/outputTokens`，`ttftMs`/`decodeMs` 恒 `null`、无 timing、无 tool-result 行——于是**Active pill 的 tok/s（`decodeSpeed`）与时间弹层（llm/tool/ttft）恒空**。dsh 该投影存在的整个理由=窗口是分页的（`maxMessages` 默认 50、`hasMore`），投影给 **whole-log** 总计；fr 用窗口 fold 顶替，翻旧页/compaction 后计数还会漂。用户要求 fr 准确记录并显示 token 消耗，此缺口使 dsh 统计条的一半读数在 fr 不可达。

## Requirements

- [REQ-FR-WEB-W6H-1] `sessionStats` 投影单元 MUST（dsh `@deepseek-ai/dsh-session-stats` 1:1）：新增 cdylib 插件 `fr-session-stats`（provide `session-stats`、inject `session-projections`、listen 空），setup 先 grant `session-projections` relay 本插件的 fold-call 权（Q110′A′）、再注册单元 `sessionStats`（key `sessionStats`、stateVersion `1`、fold/view 端点）。装配面：workspace member、web bundle 行 `session-stats`（dsh web-app 行 1:1；**不入 manifest**——dsh 只在 web bundle 挂该行）。`fr-wire::services::session_stats` 名字常量入冻结 extension roster。
- [REQ-FR-WEB-W6H-2] fold 语义 MUST（dsh `projection.ts` 逐条）：`step/start` 开 `openStep{turn,step,startTime,firstTokenTime:null}`；`assistant/attempt`（同 turn/step）记录首个非空 delta 时间（首 token 一经记录不再覆盖，跨步内 `llm/retry` 存活）；`assistant/message`（同 turn/step）累加 `llmMs += max(0, time - startTime)` 并清 `openStep`，有首 token 时 `ttftMs += max(0, firstToken - startTime)`、`ttftSteps += 1`，再有 provider output tokens 时 `decodeMs += max(0, time - firstToken)`、`decodeTokens += outputTokens`；`tool/call` 记 `pendingCalls[callId]=time`；`tool/result` 按 message source 的 callId 配对（命中才 `toolMs += max(0, time - dispatched)` 并移除），未配对 result 不计；`step/end` 计 `steps += 1` 且 turn 变化时 `turns += 1`、清 `openStep`；`turn/end` 清空 `pendingCalls`。**计数权威是 `step/end` 而非 `assistant/message`**（completed/failed/cancelled/max-tokens 步都恰落一条）。
- [REQ-FR-WEB-W6H-3] wire view MUST：单元 wire view 裁剪为八 totals（`turns/steps/llmMs/toolMs/ttftMs/ttftSteps/decodeMs/decodeTokens`，camelCase），fold 的边界状态（`lastTurn/openStep/pendingCalls`）绝不下发；fold 端 `{events,...}`→`{state}`、view 端 `{state}`→`{value}`。
- [REQ-FR-WEB-W6H-4] 前端消费 MUST：`ComposerBase` 的 `composerBase.sessionStats` 由 `useProjection('sessionStats')` 供给，`ActivityPill` 取该值优先、未服务时回退窗口 fold（`StatsPills.tsx` 既有注释口径）；前端**零改**即接上（投影到场后 tok/s 与时间弹层恢复）。真机 boot 后 `session/projections` 读必带 `sessionStats` 键。

## Scenarios

Rule: REQ-FR-WEB-W6H-1 — 插件与注册

场景: 注册序列 grant 后注册一个单元
  假设 setup 带 fake host vtable
  当 装配
  那么 grants 含 (`session-projections`, `session-stats`)；requires 恰一条 register，key=`sessionStats`、stateVersion=1、fold/view 指向本服务

场景: descriptor 声明 provide/inject 且 listen 空
  假设 读 fr-session-stats descriptor
  当 解析
  那么 provide=[session-stats]、inject=[session-projections]、listen={}

Rule: REQ-FR-WEB-W6H-2 — fold 语义

场景: step/end 区分 turn 与 step
  假设 两 turn 三步各一条 step/start→assistant/message→step/end
  当 fold
  那么 turns=2、steps=3、llmMs=各步 wall 之和

场景: 首 token 与 decode 折叠
  假设 step/start(100)→attempt 首 token(150)→message(400) 带 12 output
  当 fold
  那么 ttftSteps=1、ttftMs=50、decodeMs=250、decodeTokens=12

场景: 无首 token 的消息不计 ttft/decode
  假设 step/start→message 无 attempt 首 token
  当 fold
  那么 llmMs 照常、ttftSteps=0、decodeMs=0、decodeTokens=0

场景: tool 按 callId 配对
  假设 tool/call c1(10)→tool/result c1(40)、c2(100)→c2(130)
  当 fold
  那么 toolMs=60

场景: 未配对 tool/result 不计
  假设 单个无前置 call 的 tool/result
  当 fold
  那么 toolMs=0

场景: turn/end 丢弃未落 result 的 pending
  假设 tool/call 后 turn/end，再补迟到 result
  当 fold
  那么 toolMs=0

场景: seeded fold 从检查点续算
  假设 一 turn 的 fold 作 seed + 第二 turn 的 tail
  当 fold_from
  那么 turns=2、steps=2、llmMs 为两步之和

Rule: REQ-FR-WEB-W6H-3 — wire view 裁剪

场景: view 只发八 totals
  假设 状态含 totals 与 lastTurn/openStep/pendingCalls
  当 view
  那么 value 八键齐、不含边界状态

Rule: REQ-FR-WEB-W6H-4 — 真机装配与消费

场景: web 装配后投影键可读
  假设 真装 web profile 并创建会话
  当 读 session/projections
  那么 values 含 sessionStats 且为全零八键

## Dependencies

- REQ-FR-WEB-SESSION（session/create 与会话号）
- REQ-FR-SESSION-PROJECTIONS（投影注册 relay 与 fold/view 端点面）
- REQ-FR-WEB（§18.5 能力清单统计条）
- REQ-FR-WEB-COMPONENTS（前端统计条组件本体，本片恢复其数据源）

## Source Trace

- doc/prd.md#18.5（Web 能力清单）、PRD 19.2 条 85（本片相邻切片）；参考实现 `packages/session/session-stats/src/{index,projection,types,client}.ts`、`packages/bundle/web-app/cordis.patch.yml:102`（web bundle 行）
- 客户端真源：`packages/client/ui-chat/src/client/chat/StatsPills.tsx`（`useSessionStats` 的 projection-or-fallback）、`web/src/components/composer-base/ComposerBase.tsx` 的投影读
