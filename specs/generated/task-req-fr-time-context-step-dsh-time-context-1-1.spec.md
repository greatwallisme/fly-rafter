spec: task
name: "fr-time-context 全量实现：请求时钟上下文（dsh time-context 1:1）"
satisfies: [REQ-FR-TIME-CONTEXT]
tags: [context, time, time-context, prompt]
---
## 意图

模型没有内建时钟：它不知道「现在几点」，也无法判断「下周一」属于哪个时区。dsh 的 `@deepseek-ai/dsh-time-context` 在每个合格 step 追加一条持久的、带来源归属的读数，让模型能解释未限定的日期与时间。fr 此前没有这个能力，`knowledge/requirements/req-fr-config-requirement.md` 里那两条 `dsh-time-context refreshIntervalMs` 场景一直停在 pending。

本片把该插件全量移植为独立的 dylib 工件 `fr-time-context`：三行读数逐字、时间戳与偏移形状逐字、浏览器区政策与三段校验逐字、`refresh-interval-ms` 调度与校验文案逐字、`timeContext` 投影 `stateVersion 2` 折叠逐条对位，并把行挂进五个入口 bundle。

**勘察中确立的两个关键事实**：其一，dsh 的 time-context 源码里 `preset` 出现 0 次——它是否在场完全由 preset 的 `plugins` 子树是否真被 mount 决定；fr 无嵌套 loader/scope（PRD 19.2 条 52(e)），所以 fr 侧 preset 不参与插件在场判定，改为 bundle 行即部署级开关（19.2 条 82 登记）。其二，dsh 的 canonical 校验读 ICU/CLDR 的 `resolvedOptions().timeZone`，而 jiff 与 bundled tzdb 只记录等价偏移、不记录哪个拼写规范（`Etc/UTC` 在 jiff 里原样返回，在 ICU 里折叠为 `UTC`），故别名表由脚本从 ICU 生成。

## 决策

- **三行读数逐字**（dsh `renderText`）：`Time sampled while preparing turn {turn}, step {step}: {timestamp}` / `Browser time zone for this request: {policy}` / `Elapsed since the preceding {baseline}: {elapsed}.`；`baseline` 在 step 1 为 `model-visible message`、之后为 `step context`；无基线 `unavailable`；倒退钳 `0s`。时长按 dsh `formatDuration` 的整秒拆分（日/时/分仅在非零时出现，秒恒出现）。

- **时间戳形状逐字**（dsh `timestamp.ts`）：`{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{offset}[{zone}]`，偏移为 `±HH:MM`（dsh 的 `GMT` → `GMT+00:00` → `slice(3)` 三步的等价结果）。显示区在装载期解析一次并保留，`TZ` 后续变更不影响。

- **浏览器区派生只认 user 源的双字段**（dsh `request-zone.ts`）：source 的 `kind === 'user'` 且同时带字符串 `rpcId` 与字符串 `clientTimeZone`；去重后 0/1/多 → `missing`/`resolved`/`mixed`（排序数组）。三段政策文本逐字。

- **区域校验按 dsh 的三段顺序**：形态（`UTC` 或 `^[A-Za-z][A-Za-z0-9_+.-]*(?:\/[A-Za-z0-9_+.-]+)+$`）→ 规范拼写 → 可服务。fr 把后两段的判据落到「生成的 CLDR 别名表」与「jiff 能否解析」，顺序以 dsh 的可观察文案为准：表内非规范拼写答可规范性拒绝（ICU 能建 formatter，所以 dsh 不会走到 unsupported），表外且 jiff 不认识才答 unsupported。

- **CLDR 别名表由脚本生成**：`scripts/generate-time-context-zones.py` 以 Node 的 `Intl`（dsh 运行的同一引擎）解析 `/usr/share/zoneinfo` 的全集加 `tzdata-legacy` 的分裂候选，输出 `crates/fr-time-context/src/zone_aliases.rs`（108 行，含 `--check` 漂移闸）。手抄违反 PRD 22 的抽取纪律。

- **调度按持久日志还原**：跳过判定读本会话最近一次注入时间，来源是持久日志折叠（含被 compaction 遮蔽的读数），因此恢复会话的节流仍正确。`injection_due` 对倒退时钟不抑制（dsh 的 `now >= lastInjection` 项）。

- **注入时机为下游决定之后**：`on_event` 记 pending 并答 `STATUS_DEFERRED`；`on_next` 拿到链值后追加。链值有两种形状——短路监听器给 `{"kind":"enter"|"reject"}`，未短路的链回 loop 原始 payload（kernel waterfall 的 fallback 是恒等），后者须自造 `enter` 并保留其 batch。`reject`、链失败、pending 缺席都逐字透传。

- **读数消息形状**：user 角色 + 单 text 块 + `source:{kind:'time-context',form:'snapshot',sections:[{name,text}]}`，`append` 面落盘。该 source kind 天然使它不被 session-title 首提示词选取（只认 `user`）、不触发 `agent/user-admitted` 重置、也不进 runtime-context 快照替换逻辑——三处都靠 kind 隔离，不需要改任何消费方。

- **`timeContext` 投影 `stateVersion 2`**：三个读数按 dsh 的 `apply` 逐事件推进，`turn/start`/`turn/end` 清空本 turn 项，同时间戳视为不变。注册为 host-only（无 view，dsh 亦无 `wire`），fold 端点由 relay 经 D31 授权调用。

- **五入口挂行 + preset 元数据**：五个 bundle 各加一行；web presets 的 standard/ptc/cordis 子清单按 dsh 补回该行、minimal 不加（子清单是只读元数据，19.2 条 52(e)）。

## 边界

### Allowed Changes
- crates/fr-time-context/**
- crates/fr-wire/src/services.rs
- crates/fr-schema/src/registry.rs
- crates/fr-config/src/bundles/**
- crates/fr/tests/time_context_run.rs
- crates/fr/tests/quality_scope_gates.rs
- crates/fr/tests/dump_cli.rs
- crates/fr/tests/host_boot.rs
- scripts/generate-time-context-zones.py
- Cargo.toml
- doc/catalog/config-catalog.md
- doc/prd.md
- doc/requirements-intake.md
- knowledge/requirements/**
- specs/generated/task-req-fr-time-context-step-dsh-time-context-1-1.spec.md
- .planning/2026-11-26-time-context/**

### Forbidden
- 不得改任何既有的提示词文本、工具名/工具 schema、会话事件字段（协议逐字纪律）；本插件新增的 `<source>.kind = "time-context"` 是 dsh 已有的 wire 值，逐字保留
- 不得手抄 CLDR 别名表或提示词文本（必须有生成脚本与 `--check` 闸）
- 不得给 `fr-time-context` 加运行时 preset 查询、也不得给 `agentPresets` 加只读方法来让压制生效——dsh 的该插件不认识 preset，fr 同一形状
- 不得让读数干扰 session-title 首提示词、`agent/user-admitted` 重置或 runtime-context 快照逻辑（靠 source kind 隔离，不改消费方）
- 不得用 `--test-threads=1` 掩盖并发 flake，不得放宽任何断言或 lint
- 不得在跨插件调用期间持有 `Mutex`（3A 判例）

## 完成条件

Rule: three-line-reading — 三行读数逐字

场景: 第一步读数测自最近模型可见消息
  Test: a_first_step_reading_measures_from_the_model_visible_message
  假设 turn 1 step 1 且基线为时刻 0
  当 用 Asia/Shanghai 在 +90061000ms 生成读数时
  那么 三行逐字为时间戳、唯一区政策、以及 1d 1h 1m 1s 的经过时间

场景: 后续 step 测自本 turn 前一次读数
  Test: a_later_step_reading_measures_from_the_preceding_step_context
  假设 turn 3 step 2 且本 turn 前一次读数在时刻 0
  当 在 +61000ms 生成读数时
  那么 基线词为 step context 且经过时间为 1m 1s

场景: 无基线读 unavailable
  Test: an_absent_baseline_reads_unavailable
  假设 previous 为 None
  当 生成读数时
  那么 末行以 unavailable 结尾

场景: 时钟倒退钳 0s
  Test: a_backward_clock_clamps_the_elapsed_time
  假设 采样时刻早于基线
  当 生成读数时
  那么 末行为 0s

场景: 时长整秒拆分
  Test: durations_render_compact_whole_second_units
  假设 经过毫秒数取 90061000/61000/0/999/负数/60000/3600000/86400000
  当 格式化时长时
  那么 输出依次为 1d 1h 1m 1s / 1m 1s / 0s / 0s / 0s / 1m 0s / 1h 0s / 1d 0s

Rule: timestamp-shape — 时间戳形状

场景: 偏移与区名逐字
  Test: a_reading_renders_the_iso_shape_with_offset_and_zone
  假设 显示区为 Asia/Shanghai 且瞬间为 BASE+90061000
  当 格式化时
  那么 输出 2026-07-15T09:01:01+08:00[Asia/Shanghai]

场景: 负偏移保留符号
  Test: a_negative_offset_keeps_its_sign
  假设 显示区为 America/New_York 且瞬间为 BASE
  当 格式化时
  那么 输出 2026-07-13T20:00:00-04:00[America/New_York]

场景: UTC 零偏移形
  Test: utc_renders_the_zero_offset_form
  假设 显示区为 UTC
  当 格式化 BASE 时
  那么 输出 2026-07-14T00:00:00+00:00[UTC]

场景: 偏移渲染表
  Test: the_offset_renderer_matches_the_dsh_slice
  假设 偏移秒数取 0/28800/-14400/19800/-34200
  当 渲染偏移时
  那么 输出 +00:00/+08:00/-04:00/+05:30/-09:30

场景: 未知区拒绝
  Test: an_unknown_zone_is_refused
  假设 显示区为 Not/A_Real_Zone
  当 解析时
  那么 返回含该名字的拒绝

Rule: browser-zone — 浏览器区派生与政策

场景: 缺省唯一与混合
  Test: several_zones_classify_mixed_in_sorted_order
  假设 本 turn 的用户消息带 Asia/Shanghai 与 America/New_York
  当 派生时
  那么 结果为 mixed 且数组为排序后的两个区

场景: 同区去重
  Test: one_zone_resolves_and_duplicates_collapse
  假设 两条用户消息带同一区
  当 派生时
  那么 结果为 resolved 单个区

场景: 上下文来源不计入
  Test: a_context_source_never_contributes_a_zone
  假设 本 turn 只有 time-context 来源消息
  当 派生时
  那么 结果为 missing

场景: 三段政策文本逐字
  Test: the_three_policy_texts_are_verbatim
  假设 三种浏览器区状态
  当 渲染政策时
  那么 三段文本与 dsh 逐字一致

Rule: zone-validation — 区域校验三段

场景: 形态非法先拒
  Test: a_non_area_shape_is_refused_before_the_zone_lookup
  假设 值为 +08:00
  当 校验时
  那么 拒绝文案含 must be canonical UTC or IANA Area/Location

场景: 非规范拼写拒绝
  Test: a_noncanonical_spelling_is_refused
  假设 值为 Etc/UTC 与 US/Eastern
  当 校验时
  那么 两者都以 must be canonical 拒绝且后者文案点出 America/New_York

场景: 不可服务拒绝
  Test: an_unserviceable_zone_is_refused
  假设 值为 Not/A_Real_Zone
  当 校验时
  那么 拒绝文案含 is unsupported

场景: 规范拼写通过
  Test: the_canonical_spelling_of_an_alias_target_passes
  假设 值为 America/New_York、Asia/Shanghai、Etc/GMT+1
  当 校验时
  那么 全部通过

场景: ICU 规范但 tzdb 缺的反向名
  Test: a_canonical_name_the_bundled_tzdb_lacks_is_refused_as_unsupported
  假设 值为 America/Asmera
  当 校验时
  那么 以 is unsupported 拒绝

场景: UTC 逐字接受
  Test: utc_is_accepted_verbatim
  假设 值为 UTC
  当 校验时
  那么 通过

Rule: scheduling — 调度与区间校验

场景: 零区间每步注入
  Test: a_zero_interval_injects_at_every_eligible_step
  假设 区间为 0
  当 判定注入时
  那么 恒为真

场景: 正区间阈值
  Test: a_positive_interval_suppresses_only_inside_the_window
  假设 距最近注入 599999ms 与 600000ms
  当 判定注入时
  那么 前者假、后者真

场景: 倒退时钟不抑制
  Test: a_backward_clock_never_suppresses
  假设 采样时间早于最近注入
  当 判定注入时
  那么 为真

场景: 合法区间取值
  Test: the_interval_validator_admits_non_negative_safe_integers
  假设 值为 0、600000、2^53-1
  当 校验时
  那么 返回对应毫秒数

场景: 非法区间文案逐字
  Test: the_interval_validator_refuses_the_dsh_set_with_verbatim_text
  假设 值为 -1、0.5、2^53、Infinity、NaN、-Infinity
  当 校验时
  那么 文案为 time-context: refreshIntervalMs must be a non-negative safe integer, got <值>

Rule: projection-fold — 投影折叠

场景: 三个读数各自推进
  Test: an_own_reading_advances_all_three
  假设 折叠一条 time-context 来源的用户消息
  当 折叠时
  那么 三个读数都等于该事件时间

场景: 普通用户消息只推进消息时间
  Test: a_user_message_advances_only_the_message_time
  假设 折叠一条 user 来源消息
  当 折叠时
  那么 只有 lastMessageTime 推进

场景: 同时间不变
  Test: an_event_repeating_the_message_time_changes_nothing
  假设 事件时间等于当前 lastMessageTime
  当 折叠时
  那么 状态保持不变

场景: turn 边界清空本 turn 项
  Test: a_turn_boundary_clears_the_open_turn_window
  假设 本 turn 项已设
  当 折叠 turn/start 或 turn/end 时
  那么 本 turn 项为空且持久读数保留

场景: 无关事件不变
  Test: an_unrelated_event_is_an_identity
  假设 折叠 step/start
  当 折叠时
  那么 状态保持不变

场景: 冷读窗口边界
  Test: a_cold_read_honours_the_seed_and_the_window_bound
  假设 fromSeq 取 0 与 1
  当 折叠两条事件时
  那么 前者折入末尾事件、后者不折任何事件

场景: 初始单元与 dsh init 一致
  Test: the_empty_cell_matches_the_dsh_init
  假设 空状态
  当 序列化时
  那么 三个键都为 null

场景: 助手与工具事件推进消息时间
  Test: assistant_and_tool_events_advance_the_message_time
  假设 折叠 assistant/message 或 tool/result
  当 折叠时
  那么 lastMessageTime 推进且注入时间不动

场景: turn 边界无本 turn 项时为恒等
  Test: a_turn_boundary_with_no_open_window_is_an_identity
  假设 本 turn 项为空
  当 折叠 turn/end 时
  那么 状态保持不变

Rule: config-surface — 配置面

场景: 空行取 dsh 缺省
  Test: a_bare_row_resolves_to_the_dsh_defaults
  假设 行配置为空
  当 解析时
  那么 refresh-interval-ms 为 600000

场景: 显式区与区间
  Test: an_explicit_zone_and_interval_resolve
  假设 行配置给出 Asia/Shanghai 与 0
  当 解析时
  那么 区名为 Asia/Shanghai 且区间为 0

场景: 非法区拒绝激活
  Test: an_invalid_zone_fails_the_activation
  假设 time-zone 为 Not/A_Real_Zone
  当 解析时
  那么 返回含 invalid IANA timeZone 与该名字的拒绝

场景: 非法区间拒绝激活
  Test: an_invalid_interval_fails_the_activation_verbatim
  假设 refresh-interval-ms 为 -1
  当 解析时
  那么 返回 dsh 逐字拒绝文案

场景: 非字符串区拒绝
  Test: a_non_string_zone_is_refused
  假设 time-zone 为数字
  当 解析时
  那么 返回 time-zone must be a string

场景: 行配置携带已解析区
  Test: the_row_config_carries_a_resolved_zone
  假设 构造成立的行配置
  当 检查线程安全时
  那么 RowConfig 满足 Send+Sync

场景: schema rail 固钉
  Test: time_context_rail_pins_the_zone_and_interval_keys
  假设 读取 fr-time-context rail
  当 检查声明时
  那么 两键、区间默认 600000、下限 0、负值被拒、外来键被拒

Rule: descriptor-and-face — 描述符与服务面

场景: 描述符声明
  Test: the_descriptor_declares_the_face_and_the_one_listener
  假设 解析 descriptor
  当 检查时
  那么 provide 为 time-context、inject 两服务、listen 四事件 id 正确

场景: 投影注册形状
  Test: the_projection_key_and_version_match_the_dsh_definition
  假设 构造注册载荷
  当 检查时
  那么 key 为 timeContext、stateVersion 为 2、fold 指向 time-context#1800

场景: outbound 可跨界
  Test: the_outbound_wrapper_is_send_and_sync
  假设 Outbound 类型
  当 检查线程安全时
  那么 满足 Send+Sync

场景: 别名表非空且有序
  Test: the_alias_table_is_populated_and_ordered
  假设 生成的别名表
  当 检查时
  那么 非空、按别名排序、无自映射

场景: 别名表解析
  Test: the_documented_aliases_resolve_to_their_icu_targets
  假设 若干别名与规范名
  当 解析时
  那么 Etc/UTC→UTC、US/Eastern→America/New_York、规范名与未知名原样返回

Rule: injection-timing — 注入时机与链值形状

场景: 下游拒绝不落读数
  Test: a_rejected_chain_takes_no_reading
  假设 链值为 reject 决策
  当 结算该步时
  那么 链值逐字透传且不追加读数

场景: 未短路链自造 enter
  Test: an_undecided_batch_becomes_an_enter_decision
  假设 链值为 loop 原始 payload（无 kind）
  当 结算该步时
  那么 返回 enter 决定且消息数比原始多一条

Rule: real-assembly — 真实装配

场景: 一轮 headless 落三行读数
  Test: a_headless_turn_persists_the_three_line_clock_reading
  假设 真实 fr 二进制、time-context 行经 --patch 装入、TZ 为 Asia/Shanghai
  当 跑一轮 headless turn 后读回会话日志
  那么 恰有一条 time-context 读数，三行逐字且以 +08:00[Asia/Shanghai] 结尾

场景: 零区间行落读数
  Test: a_zero_interval_row_injects_at_every_eligible_step
  假设 行配置 refresh-interval-ms 为 0 且 TZ 为 UTC
  当 跑一轮 headless turn 后读回日志
  那么 恰有一条读数且时间戳含 +00:00[UTC]

场景: 两步 turn 的步内基线与读数顺序
  Test: a_two_step_turn_reads_each_step_after_the_runtime_context
  假设 零区间行与一个跨两步的 turn（工具往返）
  当 跑完后读回日志
  那么 两步各一条读数，第二步的基线为 step context 而非 unavailable（投影只随已提交事件前进）

场景: 读数落在运行时上下文快照之后
  Test: a_reading_lands_after_the_runtime_context_snapshot
  假设 一轮 headless turn 同时产生运行时上下文快照与时钟读数
  当 读回该步的 user 消息序列时
  那么 快照先于读数（dsh 的 prepend listener 顺序）

场景: 缺省区间只取一次读数
  Test: the_default_interval_suppresses_a_second_turn_within_ten_minutes
  假设 缺省区间与单步 turn
  当 跑一轮后读回日志
  那么 恰一条读数且恰一次 step/start

场景: 非法行配置拒激活
  Test: an_invalid_row_config_refuses_the_activation
  假设 行配置 time-zone 为 Not/A_Real_Zone
  当 跑一轮时
  那么 stderr 出现该拒绝且不写任何读数
