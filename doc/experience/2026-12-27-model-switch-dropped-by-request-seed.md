# 2026-12-27 `/model` 切换后 footer 已变、请求仍发旧模型：移植了 dsh 的循环半边、漏了 `installModelSelection` 的监听半边

## 现象与复现

- TUI `/model p2/m2` 后 footer 立即显示新路由，`/status` 也答新路由，但下一条消息的
  `agent/error` 仍是旧 provider 的报错原文；web 的模型芯片（读 `modelSelection.next`）
  同样显示新模型而请求照旧发往旧模型，且 pending 永不退休。
- 复现（driver 级，`fr-agent-loop` `ScriptedLlm` 记录 `prepare_call` 配置）：
  turn 1 跑 `p/m` → `apply_selection(q/n)`（与 `SET_OPTIONS` 同一邮箱写）→ turn 2，
  修复前记录 `[("p","m"), ("p","m")]`。
- 旁证：`/clear`、`/resume`、重启后切换"又生效"——新 driver 的首个请求走另一分支。

## 根因

1. **`prepare_request` 的 seed 分支**：`route`（来自 `pinned_selection`/`declared_options`）
   只在 `!request_header_logged()` 时作为 seed；之后一律 `request_proposal(persisted)`，
   provider/model 取自上一次 `request/header`（旧路由）。`SET_OPTIONS` 只更新了
   `declared`/`route` facts（status 面）与 durable `model/selection`，从未进入请求。
   这与 dsh `prepareRequest` 逐字一致——但 dsh 的 `Agent.options` 是 `readonly`，
   切模型靠的是另一个 `agent/request` waterfall 监听器 `installModelSelection`
   （`packages/core/agent/src/model-selection.ts:81-134`）覆盖 provider/model/effort。
2. **fr 没有移植监听半边**：全仓无插件监听 `agent/request`（只有 `agent/request-error`
   有 fr-llm-retry/fr-compaction）。fr 把可变选集放进了 loop 邮箱（M3 ACP `SET_OPTIONS`），
   却没有把它接到请求 seed 上；首个请求之后的 effort 切换、ACP followup selection pin
   同样被丢弃。
3. **为何五道门都没拦住**：合约只钉了 `SET_OPTIONS` 的 status/declared 面
   （`set_options_updates_the_declared_route`、`pinned_selection_lives_for_one_turn`），
   没有"切换后下一请求携带新路由"的场景；TUI/web 的 e2e 不驱动真实模型请求。
   这是「合同场景凡消费服务 X 的投影/状态，必须携带提供方注册 X 场景」判例的行为版：
   消费面（status/投影）有钉测，生效面（请求路由）没有。

## 修复（结构性，不打补丁）

- `SessionMailbox::effective_options(turn)`：pin 优先、否则 declared——选集策略的唯一读取面。
- `TurnState::assembled_options`：`pre_step` 每步快照一次（dsh `selection.assembled`），
  本步全部 attempt 复用；`SET_OPTIONS` 中途落地从下一步生效。
- `driver/request.rs::request_seed`（纯函数）：首请求取选集路由/显式 effort/maxTokens
  （resume 仅恢复同路由的显式 effort）；后续以 `requestProposal(logged header)` 为基线
  叠加选集 provider/model/effort——即把 dsh 监听器的 override 内联到同一缝，而不是
  新建一个监听插件再跨插件回读邮箱（那会引入 agent→plugin→agent 的环）。
- `model_selection.rs::switch_notice`：dsh `modelSwitchNotice` 逐字（source
  `{kind:'model-selection',form:'notice',summary}`，经 merge-extensible 回落），
  `pre_step` 在已接纳批次尾追加；空批次不加（不得让 notice 买到一次请求）。
- 钉测：`tests_request_seed.rs` 6 条纯规则、`tests_loop.rs` 3 条 driver 级
  （live switch / pinned selection / notice + header change）、`model_selection.rs` 5 条。
- 合约：`task-req-fr-agent-loop-agent.spec.md` 新增 4 场景并绑定上述测试。

## 判例

- **移植 dsh 的"半边"是系统性风险**：dsh 把一个行为拆在循环 + agent-scoped 监听器两处，
  逐字移植循环而不盘点其 `ctx.on(...)` 监听器全集，就会得到"状态面对、生效面错"的
  静默缺陷。勘察义务要扩到 `install*` 系列函数注册的监听器（同装配完备性纪律的
  "激活期 effect 全集"）。
- **"消费了投影/状态"≠"消费了生效面"**：合同场景必须钉到实际生效点（这里是
  `prepare_call` 收到的 config），而不是 status/投影回读。
- **不以"重启后好了"结案**：首个请求走另一分支这一事实本身就是分支不一致的证据。
