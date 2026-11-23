---
kind: requirement
id: REQ-FR-WEB-REMOTE-ACCESS
title: "Web remote-access 策略机制（M5 W1-c 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, access]
---

## Problem

Web 的非 owner 方法级访问控制机制（附录 v3 §7 与 §12 W1-c）：网关在 codec 解码之后、lookup 解析之前调用 `decide()`；每个 principal kind 只能注册一条业务策略；策略的 `bindings()` 每次决策重算（不跨决策缓存，时间态语义）；策略抛错收敛为 `policy-failed` 且同策略后续失败静默直至 `invalidate()`；资源解析有三级优先级；每个 Peer 各自读取访问快照（index 基线 + `follow()` 流）。M5 只交付**机制**——业务策略（liveshare 类）另裁，W1-c 用测试策略钉住 decide/快照/follow。本需求是 `REQ-FR-WEB` 的访问控制切片——拆出为独立需求，使 W1-c 合同恰好对应一个就绪工作单元，其合同为 `task-req-fr-web-w1c-gateway.spec.md`。

## Requirements

- [REQ-FR-WEB-REMOTE-ACCESS-1] decide MUST（附录 §7）：签名 `{principal, action, resources, args?}`；返回 allow 或 `{deny, reason}`；**owner 恒 allow**、`remoteAccess/follow` 恒 allow（动作名 camelCase 逐字，不是 `remote-access/follow`）；无策略 → `deny no-allow`；一个动作在**每一个**列出的资源上都须有「资源匹配 + 角色列出该动作 + 无 condition 或 condition 允许」的绑定；首个拒绝 condition 的 reason 优先，其次 `explain()`，再次 `no-allow`；`bindings()`/condition/`explain()` 抛错 → `deny policy-failed`。
- [REQ-FR-WEB-REMOTE-ACCESS-2] 单策略与时态 MUST（附录 §7）：每个非 owner principal kind **至多一条**策略，二次注册即错误；`bindings()` 每次决策/过滤/快照各调一次，**不跨决策缓存**（同一决策内不得二次调用）；策略失败后同策略的后续失败**静默**直至 `invalidate()`（首失败记日志）；`invalidate(principal?)` 清除已报告集合并在有 principal 时只唤醒该 principal 的 follow 生成。
- [REQ-FR-WEB-REMOTE-ACCESS-3] 资源解析 MUST（附录 §7、§6.3）：三优先级=方法 `resources` reader > lookup 参数 provider 声明 > `typert.resources` 默认字段；无资源 → `global` 单元素；`global` 授权不外推（资源独立）；无效资源（reader 抛错、reader 返回空列表、默认字段是数组、资源 id 非非空字符串）→ `resource-invalid`，**不经** decide 直接拒。
- [REQ-FR-WEB-REMOTE-ACCESS-4] 快照与 follow MUST（附录 §7）：`snapshotFor(principal)`——owner → `{type:'baseline',owner:true}`；非 owner → `{type:'baseline',owner:false,grants:[...]}`，每资源一条 grant（动作集=该资源上无参可 allow 的动作，**`event:` 动作不入快照**，空集无行，动作序集排序）；`follow` 流 = 一条 baseline + upsert/remove 帧，仅在 `invalidate()` 与策略注册/移除后重算，`signal` 中止或服务卸载即终。
- [REQ-FR-WEB-REMOTE-ACCESS-5] 事件帧决策与注入 MUST（附录 §7）：事件动作名 `event:<name>`，按转发条目 reader 命名的资源**整帧**决策（拒则对该流丢弃，payload 永不修剪）；每事件至多一资源；index 注入恒发 `__FR_REMOTE_ACCESS__` 全局行 = owner baseline。

## Scenarios

Rule: REQ-FR-WEB-REMOTE-ACCESS-1 — decide 语义

场景: owner 与 follow 恒 allow
  假设 owner principal 对一个其策略会拒绝的动作请求 decide；非 owner 请求 `remoteAccess/follow`
  当 判定
  那么 两者都 allow（越过策略查表）

场景: 无策略即 no-allow，首拒绝原因优先
  假设 某 non-owner kind 未注册策略；另一 kind 有策略但其 condition 拒绝并给 reason
  当 判定
  那么 前者 `deny no-allow`；后者 `deny` 且 reason 为该 condition 的 reason

场景: 全资源须允许
  假设 动作列出两个资源，策略只授权其一
  当 判定
  那么 拒绝（每个列出的资源都须有允许绑定）

场景: condition 抛错即 policy-failed 且后续静默
  假设 策略的 condition 首次抛错，随后同一策略再被问
  当 判定
  那么 首次 `deny policy-failed` 并记一条日志；第二次仍拒绝但不再记日志，直到 `invalidate()`

Rule: REQ-FR-WEB-REMOTE-ACCESS-2 — 单策略与时态

场景: 二次注册即错误
  假设 已有 kind `k` 的策略，再注册一次 `k`
  当 注册
  那么 报错且原策略保持

场景: bindings 不跨决策缓存
  假设 `bindings()` 首次返回空、第二次返回允许绑定
  当 连续两次 decide
  那么 第一次拒绝、第二次允许（证明每次重算）；同一决策内 `bindings()` 只被调用一次

Rule: REQ-FR-WEB-REMOTE-ACCESS-3 — 资源解析

场景: 三优先级与 global 兜底
  假设 方法声明 reader、其 lookup 参数有 provider 资源、且存在 typert 默认字段
  当 解析资源
  那么 reader 覆盖 lookup 与默认字段；无任何资源来源时得 `global` 单元素

场景: 无效资源不经 decide
  假设 reader 抛错、reader 返回空列表、默认字段是数组、资源 id 为空串
  当 解析
  那么 四种都以 `resource-invalid` 拒，且不调用 decide

Rule: REQ-FR-WEB-REMOTE-ACCESS-4 — 快照与 follow

场景: owner 与非 owner 的 baseline 形状
  假设 owner 与持有两资源授权的 non-owner 分别请求快照
  当 生成
  那么 owner 得 `{type:'baseline',owner:true}`；non-owner 得带 grants 的 baseline，且 grant 的动作集合里不含 `event:` 动作、按排序、空集资源无行

场景: follow 仅在 invalidate 后重算
  假设 非 owner 的 follow 流已打开，策略授权在某次 `invalidate()` 后变化
  当 流产生
  那么 先得一条 baseline；`invalidate()` 之后得 upsert/remove 帧；没有 `invalidate()` 时流不回推变化

Rule: REQ-FR-WEB-REMOTE-ACCESS-5 — 事件与注入

场景: 事件帧整帧决策
  假设 事件携带 session 资源，非 owner 的该资源被拒
  当 转发
  那么 对该流丢弃该帧（payload 不修剪），其它流不受影响

场景: index 注入恒发 owner 基线
  假设 渲染 index 的注入行
  当 收集行
  那么 恒有 `__FR_REMOTE_ACCESS__` 全局行，值等于 owner baseline

## Dependencies

- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §7（remote-access 全量移植）、§6.3（access 决策点时序）、§9.1（fr-remote-access 装配行）、§12 W1-c
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/remote-access/src/{index,types,snapshot}.ts、packages/api/gateway/src/access.ts
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）
- confidence: high（附录 v3 定稿；dsh remote-access 574 行逐函数锚定）

## Open Questions

None.
