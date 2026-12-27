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

## 复审补遗（2026-12-27，`/code-review high --fix`）

复审上述修复又逮出 5 条（2 CONFIRMED / 3 PLAUSIBLE），全部修复并加钉测；用户裁定
"对齐 dsh、彻底解决、从使用角度推演"，故两条相邻观察也一并按 dsh 对齐：

1. **旧 effort 随 pick 存活**：`apply_selection` 的"缺省字段保留"把旧 effort 带过了
   `/model` 切换（dsh 的 pick 是整体替换：`selectModel` 以 `resolveCallConfig({provider,
   model, ...effort?})` 组 `selected`，不带 effort 的 pick 就没有 effort），而
   `request_seed` 的 `.or(persisted_effort)` 又让同路由重选把 logged effort 经 header
   回流。现在 effort 严格等于 pick 所声明的：`apply_selection` 直接赋值；`request_seed`
   三分（首请求 `pick ?? 同路由 logged 显式 effort` = dsh `prepareRequest`；后续有选集 =
   pick 所声明 = dsh `installModelSelection` override；后续无选集 = logged 选集）。
   使用面：TUI footer 改为跟随 pick（`select_model` 置 `reasoning_effort = pick`，再由
   路由声明默认值填充），与 agent 实际运行的 effort 一致；ACP provider-default 不再被
   静默忽略；web `model/selection {p,m}` 能与无 effort 的 Change header 匹配退休。
2. **生效路由只算了一套**：`effective_route`（声明半边优先、未声明半边回落 logged
   header）同供 seed 与 `route_change_notice`，半声明切换现在也会追加 notice；
   `ensure_persisted_header` 在缓存快照被失败步骤 `take` 后未还时重读会话；空串路由
   半边在 `set_options` 边界按字段名拒绝。
3. **resume 不带路由每 turn 报错**：dsh 的 resume options 不是 pick
   (`agents.resume({agentOptions: this.agentOptions()})`)，恢复后 `selection.current =
   picked ?? loggedHeader.config` 让会话从停下的地方继续。fr 现在：`effective_route` 对
   首请求也回落 logged header（不带路由的 resume 从首请求起继续 logged 路由与 effort）；
   `resume_session_driver` 对命名路由但不带 effort 的 resume 续上 logged 显式 effort
   （否则首请求与后续请求会在 effort 上撕裂）。**带不同路由的 resume 经用户裁定保留 fr
   语义**（按命名路由生效并追加 notice）：TUI `/resume` 传的是 footer 当前模型，fr 让
   footer 与请求一致；dsh 会无视 resume 路由回到 logged 路由（其 resume options 不是
   pick），有意不对齐——差异与理由记入 `METHOD_RESUME` 文档与 dsh-source-notes。

判例补充：
- **"缺省字段保留"这类补丁式 DTO 语义要逐字段对照 dsh 的来源**：路由半边在 dsh 是必填
  （合并只是 fr 对半截载荷的容忍），effort 在 dsh 是可选且"缺省 = 无"——把两者用同一条
  "缺省保留"规则覆盖，就会得到旧 effort 永不清除的静默缺陷。
- **从每个入口推演完整操作序列**（TUI 两段式 `/model`、ACP `set_config_option`、web
  `selectModel`、SDK/配置表 resume），而不是只验证被报告的那一条路径：本次两条相邻
  观察（同路由重选、resume 续 effort）都是推演其他入口时暴露的。
- **resume 的"继续"语义要落到边界**：fr 的 `declared` 不派生自 header，dsh 的
  `?? loggedHeader.config` 必须由 fr 显式承担——路由回落放在 seed（对任何请求成立），
  effort 续上放在 resume 边界（避免首请求与后续请求撕裂）。
