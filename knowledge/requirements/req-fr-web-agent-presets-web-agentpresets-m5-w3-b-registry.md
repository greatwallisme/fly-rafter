---
kind: requirement
id: REQ-FR-WEB-AGENT-PRESETS
title: "Web agentPresets 面（M5 W3-b 切片模型：registry 全量）"
status: proposed
liveness: auto
tags: [web, entry, rpc, agent-preset]
---

## Problem

设置页与 seat 的 agentPresets 命名空间：`remoteExportList`/`readDocument`/`select`，与 `agent-preset/selected` 事件。dsh 真源（全链）：registry（agent-preset-registry/src/index.ts——list:194 order 升序+id localeCompare、readDocument:217 YAML dump(entryListSchema 方言、!!js 原样)、select:348 串行+blank 判据 turnBoundary.openTurnStartSeq===null&&lastTurn===0+幂等+append+locked；resolve/retain 的 not-found/invalid 错误词表；default 行 config）；声明通道=装配行 `@deepseek-ai/dsh-agent-preset`（config={id,name?,description?,order?,plugins}；web-app 档 presets/{standard,ptc,minimal,cordis}.patch.yml 四份 + registry 行 config.default=standard）；session.create/resume/fork 的 composeAgent/claim/reuseLive/reuseSetup/presetForObservation 全链（agent.ts:387-538 + commands.ts:273-286/:521）；types.ts wire 形（AgentPresetRow/Roster/Document + RemoteErrorDetailsMap）。fr 承载（PRD 19.2 条 52 全量裁决）：装配行 `name: fr-agent-preset` 为声明通道；registry 本体=fr-agent-preset 激活枚举装配文档 preset 行；select 写入链=session-append(类型已声明)+投影(已注册)+bus emit(白名单 Dead→Live)；headless adopt preset-mismatch 真实生效；web 档四份 preset 行移植。结构偏差（条 52(e)）：plugins 子清单不运行时 mount（fr 装配静态），只读元数据保留。

## Requirements

- [REQ-FR-WEB-AGENT-PRESETS-1] registry 声明面 MUST（条 52(a)(b) + agent-preset/src/index.ts + registry register/activate/list :152-207）：fr-agent-preset 激活时经 fr-config 直链读装配文档（boot 快照同源：bundle 层+profile 层+用户层 compose 后的行集），枚举全部 `name == "fr-agent-preset"` 的行 → 定义表 `{id, name?, description?, order?, plugins:<原样值含 !!js tagged 表示>, broken?}`；`config.default`（registry 行）→ defaultId（缺省恒 standard；selectedDefault volatile 不移植——条 48 收敛）；重复 id/空 id → 行级 broken（entryListProblem 对位文案）；`list()` 排序 order 升序（Infinity 兜底）+ id localeCompare；broken 行如实入列。
- [REQ-FR-WEB-AGENT-PRESETS-2] remoteExportList MUST（index.ts:194-202 + types.ts AgentPresetRoster）：`{presets:[{id, isDefault, name?, description?, order?, broken?}]}`（isDefault=id==defaultId；键序逐字；缺省键不出现）；无参 descriptor。
- [REQ-FR-WEB-AGENT-PRESETS-3] readDocument MUST（index.ts:217-235 + types.ts AgentPresetDocument）：`{agentPreset}` → `{agentPreset, content, name?, description?}`；content=该行 config.plugins 的 YAML 渲染（Loader 方言：!!js 表达式原样保留——fr-config tagged 值表示，serde_yaml_ng 序列化按 dsh entryListSchema 形状：id/name/config/disabled/group/isolate 键序逐字段对位 dsh dump 输出形状）；未知 id → `agent-preset/not-found {agentPreset, available:[<全部 id>]}` 消息 `Unknown agent preset: <id>` 逐字。
- [REQ-FR-WEB-AGENT-PRESETS-4] select MUST（index.ts:348-386 守卫序 + session.append + 事件）：`{agentId, agentPreset}` → (a) per-session 串行（switches 有序队列对位）；(b) blank 判据经 `session-projections#state-of(agentId,"turnBoundary")`：投影存在且 (openTurnStartSeq!==null || lastTurn>0) → `agent-preset/locked {sessionId, agentPreset}` 消息 `This session has already started` 逐字；(c) 目标存在且当前投影 agentPreset==目标 → 幂等返回目标；(d) 未知目标 → `agent-preset/not-found`；(e) broken 目标 → `agent-preset/invalid {agentPreset, reason}`；(f) 通过 → `session-persistence#session-append(agentId, "agent-preset/selected", {agentPreset})`（类型已声明）→ bus emit `agent-preset/selected` 载荷 `{sessionId, agentPreset}`（fr 承载形；白名单 provision Dead→Live 翻转，网关自监听转发）→ 应答 committed id 字符串；会话不存在 → `session/not-found`。headless adopt 消费链（adopt.rs current_preset/preset_mismatch）随记录真实生效——不需要新代码，钉测钉「select 后 adopt 拒绝」端到端形状。
- [REQ-FR-WEB-AGENT-PRESETS-5] session.create 链 MUST（agent.ts composeAgent:387-401/claim:459-505/reuseLive:516-539/commands.ts create:110-149 + rejectCreation :521-526）：`session.create{agentPreset}` → registry resolve（not-found/invalid 词表同上）→ meta.agentPreset 落 header（既有）；blank 复用链：复用候选按投影 `presetForSession`（state-of agentPreset）≠目标 → 走 select（locked → 放弃复用转 minted，逐字）；会话已开轮次（非 blank）复用点名 preset → `agent-preset/conflict {sessionId, requestedPreset}` 消息 `the deployment composes no agent preset roster, so session "<id>" cannot run preset "<requested>"` 逐字（fr registry 恒在——conflict 臂=装配破坏的结构化保留，spec Decisions 登记）；应答 `{sessionId, agentPreset?}`（创建走 resolvedId；复用走投影当前值——agent.ts created() 语义）。resume/fork：投影即事实，无新操作（fork child meta 继承既有已落）。
- [REQ-FR-WEB-AGENT-PRESETS-6] web 档四 preset 行与描述符 MUST：web bundle 追加 `agent-preset-registry` 行（config.default=standard）+ `crates/fr-config/src/bundles/web/presets/{standard,ptc,minimal,cordis}.yml` 四份 preset 声明行（以 dsh 同名文件为基底：fr 同名插件行直接对位、行序/排序/order 值逐字、dsh 独有件如实省行并在 spec Decisions 登记清单、!!js disabled 条件保留）；descriptor 三行（remoteExportList{}/readDocument{agentPreset}/select{agentId, agentPreset}——select lookup:agent session-scoped，readDocument/list global）；fr-web-api INJECTED_SERVICES 增 `agentPresets`；`agent-preset/selected` 白名单 provision Dead→Live（等值钉测 minted 集扩：api-session×5+settings+llm/adapters-updated 之外的 Live 化条目——该条从 NewEmit 等值断言中拆出为 Live 断言）。

## Scenarios

Rule: REQ-FR-WEB-AGENT-PRESETS-1 — registry 声明面

场景: web 档四行清单
  假设 web profile boot（bundle 四 preset 行 + 用户层无覆盖）
  当 registry list
  那么 四行 {id:standard,ptc,minimal,cordis} 按 order 1/2/3/4 升序；isDefault 仅 standard

场景: broken 行如实
  假设 用户层加一行 preset 重复 id=standard
  当 registry list
  那么 两行均列且 broken 文案指名重复/冲突（entryListProblem 对位）

Rule: REQ-FR-WEB-AGENT-PRESETS-2 — remoteExportList

场景: roster 形状
  假设 四行装配
  当 agentPresets.remoteExportList
  那么 {presets:[...]} 每行 isDefault/order 键形逐字；无 broken 键的行不出现该键

Rule: REQ-FR-WEB-AGENT-PRESETS-3 — readDocument

场景: content YAML 渲染
  假设 standard preset 行 plugins 含 persona 与 tool-bash（!!js disabled 条件）
  当 agentPresets.readDocument{agentPreset:"standard"}
  那么 content YAML 含 id/name/config 行序与 `disabled: !!js ...` 原样表达式；顶层键 agentPreset/name（如声明）

场景: 未知 id
  假设 id="no-such"
  当 readDocument{agentPreset:"no-such"}
  那么 agent-preset/not-found {agentPreset:"no-such", available:[standard,ptc,minimal,cordis]}，消息逐字

Rule: REQ-FR-WEB-AGENT-PRESETS-4 — select

场景: blank 会话选择成功
  假设 新建会话（零轮次）；registry 四行
  当 agentPresets.select{agentId:<blank>, agentPreset:"ptc"}
  那么 应答 "ptc"；日志追加 agent-preset/selected {agentPreset:"ptc"}；投影 agentPreset="ptc"；$events 收到事件载荷

场景: 已开轮次拒绝
  假设 会话已完成一轮（turnBoundary.lastTurn=1）
  当 select
  那么 agent-preset/locked {sessionId, agentPreset}，消息 `This session has already started` 逐字；日志无追加

场景: 幂等与未知与 broken
  假设 会话投影已是 ptc；另一调用点名 no-such；第三调用点名 broken 行
  当 select 三连
  那么 幂等应答 "ptc" 无第二次 append；not-found 逐字；invalid {agentPreset, reason} 逐字

场景: select 后 headless 拒绝链
  假设 会话被 select 到 ptc 后 dispose
  当 fr headless --session-id <该会话>
  那么 拒绝消息 `runs under agent preset "ptc", which the one-shot runner does not compose`（既有 adopt 面，钉端到端形状）

Rule: REQ-FR-WEB-AGENT-PRESETS-5 — session.create 链

场景: create 带 agentPreset
  假设 registry 四行
  当 session.create{agentPreset:"minimal"}
  那么 应答 {sessionId, agentPreset:"minimal"}；header.meta.agentPreset=minimal

场景: create 未知 preset
  假设 agentPreset="no-such"
  当 session.create
  那么 agent-preset/not-found 词表逐字；会话未创建

场景: blank 复用换 preset（locked 转 minted）
  假设 已存在 blank 会话（投影 standard）；create{agentPreset:"ptc", sessionId:<blank>}
  当 create 走复用链
  那么 select 成功 → 应答 agentPreset="ptc"；若目标 locked（已开轮次）→ 转 minted 新会话（dsh reuseLive locked 分支逐字）

场景: 非 blank 复用点名 → conflict
  假设 会话已开轮次；create{sessionId:<该会话>, agentPreset:"ptc"}
  当 create
  那么 agent-preset/conflict {sessionId, requestedPreset} 消息逐字

Rule: REQ-FR-WEB-AGENT-PRESETS-6 — 描述符与白名单

场景: descriptor 与聚合派发
  假设 boot 后描述符注册
  当 /api/agentPresets/remoteExportList
  那么 fr-web-api 认领转发；/api/agentPresets/bogus → invocation-unavailable

场景: 事件转发接线
  假设 select 成功 emit
  当 网关自监听
  那么 $events 收到 {event:"agent-preset/selected", args:[<载荷>]}

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SETTINGS

## Source Trace

- doc/appendix-web-v3.md §8.4/§9.1（fr-agent-preset 行）/§11.3（三端点行号）/§11.8（agent-preset/selected）
- PRD 19.2 条 52（全量裁决：装配行声明/registry 本体/select 写入链/不 mount 登记/web 档四行）
- dsh 检出 687f282e：packages/preset/agent-preset-registry/src/{index,types,preset,session,mount,definition}.ts、packages/preset/agent-preset/src/index.ts、packages/bundle/web-app/{cordis.patch.yml:586,presets/*.patch.yml}、packages/api/session-controller/src/{agent,commands}.ts、packages/subagent/tool-subagent/src/preset-selection.ts（fr-subagent 能力位既有）
- fr 既有承载：crates/fr-subagent（PRESET_SELECTED_EVENT declare+fold 注册）、crates/fr-session（header agentPreset/vocabulary）、crates/fr-agent-loop（turn_boundary）、crates/fr-headless（adopt.rs preset 拒绝链）、crates/fr-web-api（session.create agentPreset 既有）
- confidence: high
