# fr-session-stats（crates/fr-session-stats/）

会话统计投影单元插件：注册 `sessionStats` 投影单元（stateVersion 1），给聊天统计条提供 whole-log 的轮/步计数与 LLM/工具/首 token/decode 三个 wall 时间面。dsh `@deepseek-ai/dsh-session-stats` 全量 1:1。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`session-stats`（仅 describe + fold/view）。
- inject：`session-projections`（唯一静态边）。
- listen：空（fold 由 relay 冷读驱动，fr-token-meter 判例，无内核事件）。
- 激活期向 `session-projections` 发放 D31 授权（relay 要回调本插件的 fold 端点，而 relay 无法声明对本插件的 inject），再注册单元 `sessionStats`（key、stateVersion 1）。
- 服务面常量单点在 `fr_wire::services::session_stats`（1900+ band）。

## 关键文件

- `src/types.rs` — `SessionStatsProjection` 八 totals（wire view 形）。
- `src/projection.rs` — `sessionStats` 纯折叠：`step/start`/`assistant/attempt`/`assistant/message`/`tool/call`/`tool/result`/`step/end`/`turn/end` 七臂（1:1 dsh `projection.ts`）。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup（grant→register）、fold/view/describe 分派、导出表。

## 数据流与状态机

- 激活：`try_new` 先 grant `session-projections` relay 本插件的 fold-call 权，再注册单元 `sessionStats`（key/stateVersion/fold/view）；任一拒绝即整体 fail-closed（setup 返回 null）。
- fold（relay 冷读）：`{header,inheritedEventCount,events,seed?,fromSeq?}` → 逐事件折叠 → `{state}`。计数权威是 `step/end`（completed/failed/cancelled/max-tokens 步都恰落一条），非 `assistant/message`。
- view：`{state}` → `{value}`，裁剪为八 totals，fold 边界状态（`lastTurn`/`openStep`/`pendingCalls`）绝不下发。
- wall 三面按 step/start → 首 token（`assistant/attempt` 首个非空 delta，跨步内 `llm/retry` 存活）→ message 三锚累积；tool 时间按 callId 配对 `tool/call`→`tool/result`，`turn/end` 清未落 result 的 pending。

## 失败路径与不变量

- 任一 grant/registration 拒绝 → 拒绝激活（无半装配单元）。
- fold/view 端点无 outbound requires（Q110′A′：relay 持锁期绝不回调）。
- 未配对的 `tool/result` 不计 toolMs；迟到 result 在 `turn/end` 清 pending 后也不计。
- 不得用 `assistant/message` 当计数权威（会重复计 max-tokens 空消息、漏计 cancelled 步）。
- 装配只在 web bundle（dsh web-app 行 1:1），不入 manifest。

## 测试与合约

- `cargo test -p fr-session-stats`（15 单测：fold 语义 + 注册序列 + view 裁剪）。
- 真机装配探点：`crates/fr/tests/web_entry.rs` 的 `web_assembly_serves_the_session_stats_projection_key`。
- 主合约：`specs/generated/task-req-fr-web-w6h-sessionstats-fr-session-stats-activity-pill-tok-s-m5-w6-h.spec.md`。
- 前端消费：`web/src/components/composer-base/ComposerBase.tsx` 的 `useProjection('sessionStats')` → `ActivityPill`（零改）。
