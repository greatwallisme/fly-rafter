---
kind: requirement
id: REQ-FR-TIME-CONTEXT
title: "时间上下文"
status: accepted
liveness: auto
tags: [context, time, time-context, prompt]
---

## Problem

模型没有内建时钟：它不知道"现在几点"，也无法区分"下周一"属于哪个时区。dsh 的 `@deepseek-ai/dsh-time-context` 在每个合格 step 追加一条持久的、带来源归属的读数，让模型能解释未限定日期与时间。fr 需要同一能力的全量移植。

## Requirements

- [REQ-FR-TIME-CONTEXT-1] 插件形态 MUST 为独立 dylib 工件 `fr-time-context`（provide `time-context`；inject `session-persistence` 与 `session-projections`；listen `agent/pre-step` / `session/event` / `session/created` / `session/disposed`）。激活期 MUST 向 `session-projections` 发放 D31 授权以注册 `timeContext` 投影单元（`stateVersion: 2`、无 view，host-only），任一注册拒绝或配置非法即 fail-closed 拒绝激活并向 stderr 写诊断（dougong 的 setup-null 无拒绝文本通道）。
- [REQ-FR-TIME-CONTEXT-2] 读数 MUST 为三行、逐字（dsh `renderText`）：`Time sampled while preparing turn {turn}, step {step}: {timestamp}`、`Browser time zone for this request: {policy}.`、`Elapsed since the preceding {baseline}: {elapsed}.`；`baseline` 在 step 1 为 `model-visible message`、之后为 `step context`；无基线时 `elapsed` 为 `unavailable`；墙钟倒退 MUST 钳为 `0s`。
- [REQ-FR-TIME-CONTEXT-3] 时间戳 MUST 为 `{year}-{month}-{day}T{hour}:{minute}:{second}{offset}[{timeZone}]`（年四位、其余两位、24 小时制、偏移 `±HH:MM`、方括号内为规范 IANA 名）；显示区 MUST 在插件装载时解析一次并保留（含进程区，`TZ` 后续变更不影响）。
- [REQ-FR-TIME-CONTEXT-4] 浏览器区策略 MUST 由本 turn 已进入与提议的 `user/message` 派生：仅当 source 同时带字符串 `rpcId` 与字符串 `clientTimeZone` 时计入；去重后零个为 `missing`、恰一个为 `resolved`、多个为 `mixed`（排序去重数组）。三段政策文本 MUST 逐字（`Interpret otherwise-unqualified dates and times in this zone.` / `mixed ["A","B"]. Ask the user to clarify otherwise-unqualified dates and times.` / `unavailable. Ask the user to clarify otherwise-unqualified dates and times.`）。
- [REQ-FR-TIME-CONTEXT-5] 浏览器区校验 MUST 依 dsh 的三段顺序拒绝：非 `UTC` 且不匹配 `^[A-Za-z][A-Za-z0-9_+.-]*(?:\/[A-Za-z0-9_+.-]+)+$` → `browser time zone must be canonical UTC or IANA Area/Location: "<v>"`；ICU/CLDR 规范名与拼写不同 → `browser time zone must be canonical: "<v>"`；tzdb 无法服务 → `browser time zone is unsupported: "<v>"`。CLDR 别名表 MUST 由脚本 `scripts/generate-time-context-zones.py` 从 ICU 生成并随产物入库（jiff 与 bundled tzdb 只记录等价偏移，不记录哪个拼写规范）。
- [REQ-FR-TIME-CONTEXT-6] 调度 MUST：`refresh-interval-ms` 缺省 `600000`；`0` 表示每个合格 step 都注入；正值时若距本会话最近一次注入不足该毫秒数则跳过。校验 MUST 为 `Number.isSafeInteger(x) && x >= 0`，拒绝文案逐字 `time-context: refreshIntervalMs must be a non-negative safe integer, got <String(x)>`（负值、小数、超 2^53-1、Infinity、NaN 全覆盖）。跳过判定 MUST 基于持久日志还原的最近注入时间（含被 compaction 遮蔽的读数），使恢复会话的节流仍正确。
- [REQ-FR-TIME-CONTEXT-7] 读数消息 MUST 为 user 角色、`content:[{type:'text',text}]`、`source:{kind:'time-context',form:'snapshot',sections:[{name:'time-context',text}]}`，并以 `append` 面进入日志。它 MUST NOT 触发 session-title 的首提示词选取（仅 `kind:'user'` 计入）、MUST NOT 触发 `agent/user-admitted` 重置链（仅 user 源计入）、MUST NOT 计入 runtime-context 快照的替换逻辑。
- [REQ-FR-TIME-CONTEXT-8] 注入时机 MUST 为下游决定之后：插件先委派 `agent/pre-step` 链并在拿到 `enter` 决策后追加读数（dsh `prepend: true` 的最外层语义）；链返回 `reject`、链失败、或中止（signal aborted）时 MUST NOT 提交读数，下游值逐字透传。链值为 loop 原始 payload（无 `kind`，即未短路）时 MUST 自行构造 `enter` 决定并保留其 batch。
- [REQ-FR-TIME-CONTEXT-9] `timeContext` 投影 MUST 折叠三个读数：`lastMessageTime`（最近 `user/message` / `assistant/message` / `tool/result` 的时间）、`lastInjectionTime`（最近一条本插件读数的来源时间）、`lastTurnInjectionTime`（本 turn 内最近一次读数，`turn/start` 与 `turn/end` 置空）；相同时间戳 MUST 视为不变（dsh 身份比较）。冷读端点 MUST 接受 `{seed?, fromSeq?, events}` 并从 seed 续折。
- [REQ-FR-TIME-CONTEXT-10] 配置行 MUST 为 kebab-case 两键：`time-zone`（可选字符串，省略用进程区）与 `refresh-interval-ms`（数字，默认 600000，下限 0）；fr-schema MUST 声明同一 rail 供装配期校验，插件激活期 MUST 以链接副本再校验。非法 `time-zone` MUST 以 `time-context: invalid IANA timeZone "<v>"` 拒绝激活、进程区不可解析 MUST 以 `time-context: failed to resolve the system time zone` 拒绝激活。
- [REQ-FR-TIME-CONTEXT-11] 五个入口 bundle（headless / tui / acp / sdk / web）MUST 各携带一行 `time-context`，且 web presets 的 `standard` / `ptc` / `cordis` 子清单 MUST 按 dsh 声明该行、`minimal` MUST NOT 声明（子清单为只读元数据，见 19.2 条 52(e)）。

## Scenarios

Rule: REQ-FR-TIME-CONTEXT-2 — 三行读数逐字

场景: 第一步读数测自最近模型可见消息
  假设 turn 1 step 1 且存在先前模型可见消息
  当 生成读数时
  那么 三行依次为时间戳、浏览器区政策、以上述消息为基线的经过时间

场景: 后续 step 测自本 turn 前一次读数
  假设 turn 3 step 2 且本 turn 已有读数
  当 生成读数时
  那么 基线词为 step context 且经过时间为两次读数的差

场景: 无基线与时钟倒退
  假设 首步无先前消息，或采样时间早于基线
  当 生成读数时
  那么 经过时间为 unavailable，或倒退时钳为 0s

Rule: REQ-FR-TIME-CONTEXT-3 — 时间戳形状

场景: 偏移与区名
  假设 显示区为 Asia/Shanghai 且时刻为 2026-07-15T01:01:01Z
  当 格式化时间戳时
  那么 输出 2026-07-15T09:01:01+08:00[Asia/Shanghai]

场景: UTC 与负偏移
  假设 显示区分别为 UTC 与 America/New_York
  当 格式化同一瞬间时
  那么 偏移分别为 +00:00 与 -04:00 且区名随显示区

Rule: REQ-FR-TIME-CONTEXT-4 — 浏览器区派生

场景: 缺省唯一与混合
  假设 本 turn 的用户消息分别不带区、带同一区、带两个不同区
  当 派生浏览器区时
  那么 结果依次为 missing、resolved、mixed（数组排序去重）

场景: 上下文来源不计入
  假设 本 turn 只有 time-context 来源的消息
  当 派生浏览器区时
  那么 结果为 missing

Rule: REQ-FR-TIME-CONTEXT-5 — 区域校验三段

场景: 形态非法先拒
  假设 浏览器区为 +08:00
  当 校验时
  那么 拒绝文案含 must be canonical UTC or IANA Area/Location

场景: 非规范拼写与不可服务
  假设 浏览器区分别为 Etc/UTC 与 Not/A_Real_Zone
  当 校验时
  那么 前者以 must be canonical 拒绝，后者以 is unsupported 拒绝

Rule: REQ-FR-TIME-CONTEXT-6 — 调度与区间校验

场景: 零区间每步注入
  假设 refresh-interval-ms 为 0
  当 判定是否注入时
  那么 每个合格 step 都注入

场景: 正区间按阈值抑制
  假设 相距最近注入分别为 599999ms 与 600000ms
  当 判定是否注入时
  那么 前者跳过、后者注入

场景: 非法区间拒绝激活且文案逐字
  假设 refresh-interval-ms 取 -1、0.5、2^53、Infinity、NaN
  当 激活时
  那么 拒绝文案为 time-context: refreshIntervalMs must be a non-negative safe integer, got <值>

Rule: REQ-FR-TIME-CONTEXT-7 — 读数消息形状与旁路

场景: 读数落盘形状
  假设 一轮 headless 装配跑了带该行的一次 turn
  当 读回会话日志时
  那么 存在一条 source.kind 为 time-context、form 为 snapshot、sections 名为 time-context 的 user 消息，正文为三行读数

场景: 不扰乱标题与插话链
  假设 会话含时钟读数
  当 选取首个标题提示词、或判定用户插话重置
  那么 读数都不计入

Rule: REQ-FR-TIME-CONTEXT-8 — 注入时机

场景: 下游拒绝不落读数
  假设 下游 pre-step 监听器返回 reject 或链路失败
  当 结算该步时
  那么 不提交读数且下游值逐字透传

场景: 链值为原始 payload 时自造 enter
  假设 链上无监听器短路，链值仍为 loop 原始 payload
  当 结算该步时
  那么 构造 enter 决定并保留原 batch，追加读数

Rule: REQ-FR-TIME-CONTEXT-9 — 投影折叠

场景: 三个读数各自推进
  假设 日志依次含用户消息、本插件读数、助手消息与 turn 边界
  当 折叠 timeContext 时
  那么 lastMessageTime/lastInjectionTime/lastTurnInjectionTime 按 dsh 规则推进，turn 边界清空本 turn 项

场景: 重复时间不变
  假设 折叠一条时间与当前 lastMessageTime 相同的事件
  当 折叠时
  那么 状态保持不变

Rule: REQ-FR-TIME-CONTEXT-10 — 配置面

场景: 缺省与显式值
  假设 行配置为空，或显式给出 Asia/Shanghai 与 0
  当 解析行配置时
  那么 缺省为进程区与 600000，显式时采用给定值

场景: 非法区与区间拒绝激活
  假设 time-zone 为 Not/A_Real_Zone 或 refresh-interval-ms 为 -1
  当 激活时
  那么 分别以 invalid IANA timeZone 与 refreshIntervalMs 文案拒绝

Rule: REQ-FR-TIME-CONTEXT-11 — 入口挂载

场景: 五入口行与 preset 声明
  假设 读取五个 entry bundle 与 web presets
  当 检查装配行时
  那么 五个 bundle 各有一行 time-context，standard/ptc/cordis 子清单各有该行，minimal 没有

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION-PROJECTIONS
- REQ-FR-CONFIG
- REQ-FR-PROMPT

## Source Trace

- dsh 真源：`packages/context/time-context/src/{index,request-zone,timestamp}.ts`（226+81+37 行，全读）
- dsh 测试蓝本：`packages/context/time-context/tests/{time-context.spec,request-zone.spec,time-context.e2e}.ts`（543+64+80 行）
- dsh 挂载位置：`packages/bundle/web-app/presets/{standard,ptc,cordis}.patch.yml`（minimal 无）
- 结构对位：`crates/fr-working-directory`（投影 + D31 授权 + fold 端点判例）、`crates/fr-tools-builtin`（pre-step CPS 与 3A push 折叠判例）、`crates/fr-llm-retry`（deferred 续链判例）
- 差异登记：PRD 19.2 条 82（fr 静态装配下 preset 不决定插件在场；CLDR 别名表由脚本生成）
