---
kind: requirement
id: REQ-FR-WEB-SUBAGENT
title: "Web 子代理读面：注册协议 view 端点根修 + session.list 子会话行 + subagentCatalog 交付 + 谱系导航与只读 composer（M5 W5-e-2 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, subagent, projections]
---

## Problem

Web 端必须能看见并进入子会话：会话头要在子会话上给出谱系徽标与父会话目录切换器，选中子会话后 composer 要换成只读接管面，且 `subagentCatalog` 要能驱动目录树。勘察发现三处缺口，前两处是既有缺陷（非本片引入）但本片数据正踩在上面：

1. **投影交付边缘的 wire view 缺失**：`fr-wire::delivery_view::client_view_of` 只有 `plan`/`goal` 两键的裁剪表，其余已注册投影把**内部 fold 状态**直发浏览器。dsh 的 `ProjectionDefinition.wire.view` 不是恒等：`subagentCatalog` 要物化成 `[{id,createdAt,mode,label?}]`、`subagent` 是 `state.identity ?? null`、`subagentTiming` 是三字段子集、`tokenUsage` 是 `state.totals`、`contextBreakdown` 是 `state.breakdown`、`contextPressure` 是三字段+派生 `projectedTokens`、`userQuestions` 是 `state.questions`、`permissions` 是 `{currentValue: derive(state)}`；`turnBoundary`/`titleInput`/`sandboxMode` 在 dsh **没有 wire 声明**，即客户端不可见（`snapshot()` 显式跳过），而 fr 此前把它们直发。`permissions` 无法在中央表裁剪——dsh 的 `derive` 需要插件本地 preset 表 + 实时 sandbox/approval 配置。

2. **`session.list` 排除了子会话**：dsh `ApiSessionList.list` 只跳过无 `cwd` 的记录，子会话照列；浏览器自己用 `sessionVisible` 隐藏 `origin === 'subagent'` 的行。fr 此前在适配器侧就过滤掉子会话，导致侧栏无法解析子会话的父标题、也无法把子会话作为可寻址会话选中。

3. **缺少子代理读面**：前端无谱系切换器、无目录树、无只读 composer；`session.follow`/`page` 的地址校验也缺 dsh `validateAddress` 的两条拒绝臂。

用户裁决（2026-11-26）：缺口 1 走 **B 案根修**——注册协议加 owner 侧 view 端点，中央裁剪表废除。

## Requirements

- [REQ-FR-WEB-SUBAGENT-1] 注册协议 owner 侧 view 端点 MUST（B 案根修，`fr-session-projections`）：`METHOD_REGISTER` 增可选 `view: {service, method}`（缺失 = host-only 单元：`METHOD_VIEW` 跳过该键、`serve_update` 不发布该键的变更帧，对齐 dsh `wire` absent 的 `snapshot()`/`cachedSnapshot()`/change-feed 三处跳过）；同一 key 的两个注册方 MUST 一致声明 view（不一致拒绝共享，避免交付形状依赖激活顺序）；`METHOD_VIEW` 对每个 `ver` 匹配的行调用该单元 owner 的 view 端点，view 应答 `{value}` 缺键 = 拒绝该行（dsh `viewSchema.parse` throw 臂），该行从 values 省略且不计入 `asOfSeq`；`serve_update` MUST NOT 回调 owner（owner → relay → owner 是跨实例环，dougong 等待图必然报 `reentrancy_cycle`，设计文档 D-V3-3）：push 载荷新增可选 `view` 字段由 registrant 直接携带自己算出的 wire 值，relay 原样作为变更帧 value 发布，缺失 `view` 的 push 不发布变更帧。宿主侧 `WireViewCaller` 经 require 调 owner 端点。`fr-wire::delivery_view` 删除，web-api `view_rows` 与 gateway `projection_changed` 不再二次裁剪。

- [REQ-FR-WEB-SUBAGENT-2] 九个 owner 插件的 wire view MUST（逐键对齐 dsh `wire.view`）：`fr-tools-builtin`（`todos`=恒等、`goal`=`state.current ?? null`、`userQuestions`=`state.questions`、`plan`=`{active,pending}` 且按 dsh `pending = wanted !== undefined && wanted !== active`，选择子 921-924；push 载荷的 `view` 同步携带四键 crop）；`fr-subagent`（`subagentCatalog`=`entries(state)` 物化 chunked-list、`subagentTiming`=`{settledMs, active?, lastTurnCompleted?}`、`subagent`=`state.identity ?? null`、`agentPreset`=恒等，选择子 921-924）；`fr-token-meter`（`tokenUsage`=`state.totals`、`contextPressure`=三字段子集+派生 `projectedTokens`、`contextBreakdown`=`state.breakdown`，选择子 7-9）；`fr-session-title`（`title`=恒等，选择子 1707；`titleInput` 无 wire 不注册）；`fr-permission-presets`（`permissions`=`{currentValue: derive(state knobs)}`，选择子 4；derive 用 owner 的 preset 表 + `SandboxModeRead`）；`fr-working-directory`（`workingDirectory`=恒等，选择子 907）；`fr-agent-loop`（`inbox`=恒等，选择子 20；`turnBoundary` 无 wire 不注册）；`fr-sandbox` 的 `sandboxMode` 无 wire 不注册。

- [REQ-FR-WEB-SUBAGENT-3] `session.list` 子会话行 MUST（dsh `ApiSessionList.list` 1:1）：列出每个持久会话（含 `origin=subagent` 子会话），仅跳过无 `cwd` 的记录；行字段保持 `sessionId/updatedAt/agentAvailable/running/blank/parentSessionId?/origin?/cwd?`，按 `updatedAt` 降序。子会话行携带 `origin:'subagent'` 与 `parentSessionId`，供前端解析父标题与判定只读。

- [REQ-FR-WEB-SUBAGENT-4] 地址校验两臂 MUST（dsh `validateAddress`）：`session.follow`/`session.page` 收到**普通 session 地址**但目标 header `origin === 'subagent'` → `session/agent-busy`，message `subagent Sessions require their durable parent address`，details `{reason:'use subagent delivery for this child session'}`；收到 **subagent 地址**时先校验 `parentSession` 归属（`subagent/unauthorized`），再读 `subagent` 身份投影：身份为 `null` → `subagent/catalog-diagnostic` `{reason:'corrupt'}`，地址声明的 `mode` 非 `unknown` 且与身份 `mode` 不符 → `subagent/unauthorized` `{childSessionId}`。

- [REQ-FR-WEB-SUBAGENT-5] 前端子代理面 MUST（样本几何/令牌不偏离）：(a) 侧栏 MUST 隐藏 `origin === 'subagent'` 的行（dsh `sessionVisible`），子会话只经会话头目录进入；(b) 会话头在选中子会话时必须渲染谱系切换器（当前标题 + 目录下拉，几何取自 dsh `SubagentHeaderLineage.module.css` 逐值：`saRoot` 等 331 行样式表），目录树每个直接子级一行（label/id、模式、活动状态点、次级信息）；根会话在有子级时渲染计数触发器（`N 个子智能体` / 运行中时带活动点与 `N 个子智能体，正在运行`）；空/未加载目录渲染「正在加载子智能体…」，绝不伪造叶子；(c) 选中子会话时 composer 位 MUST 换成只读接管面（样本 `.subagentComposer`）：一次性子会话 → 「一次性任务不支持后续消息…」、身份缺失 → 「读取子会话后才能确定是否可继续。」、continuable 且父会话在线 → 保持正常 composer（可经 `subagents.prompt` 续聊）。

- [REQ-FR-WEB-SUBAGENT-6] Web 子代理活动流 MUST（dsh `SubagentHeaderLineage` 与 `sidebar-chat`）：目录行 MUST 从子会话真实 `subagentTiming` 与 `tokenUsage` 投影派生活跃耗时、完成态和四桶 token 合计，绝不以浏览器时间或摘要 running 伪造；递归展开按 `session/projections` 读请求该级目录，读取失败给重试行，聚合 `asOfSeq` 是多 key 最低水位，只作 cached 填充而不覆盖高 seq 的控制帧。右栏 `subagentchat` tab MUST 使用 durable 直接 parent 子会话地址、复用共享 Conversation 的持续 follow 和 composer/subagents prompt/interrupt 面；session list 行刷新不得重启该流，同一子会话主视图与右栏 MUST NOT 各自跟随同一日志。

## Scenarios

Rule: REQ-FR-WEB-SUBAGENT-6 — 活动指标与右栏 Conversation

场景: 指标从真实投影派生且不伪造
  假设 子会话 `subagentTiming={settledMs:60000,active:{since:100000,through:250000},lastTurnCompleted:true}` 及 `tokenUsage` 四桶 100/23/7/2
  当 渲染目录行
  那么 耗时冻结在 210000ms、完成态为已完成、token 为 132，不依赖摘要 running

场景: 聚合水位不覆盖实时投影
  假设 子会话控制帧已把 `subagentTiming` 推进 seq=4，随后 `session/projections` 返回聚合 `asOfSeq=5` 的旧值
  当 刷新目录
  那么 保留 seq=4 的值，不把聚合最低水位误当该 key 的版本

场景: 右栏 durable 地址和消息操作
  假设 当前目录的 parent 是 P、子是 C，带 `subagentchat` 资源地址
  当 打开右栏并发送/停止消息
  那么 follow、`subagents.prompt`、`subagents.interruptByParent` 都以 P/C 为直接父子地址，不丢失嵌套关系

场景: 会话列表刷新不重启单一跟随
  假设 右栏子会话正在跟随，session/list 产生同 id 的新 summary 行 / 主视图选中同一子会话
  当 任一边发生
  那么 保持同一个长留 follow 写入一份 timeline，snapshot 继承 assistant 缓冲，无重复帧

 — 注册协议 view 端点

场景: 有 view 的单元经 owner 端点裁剪
  假设 单元 `todos` 注册时带 `view:{service,method}`
  当 `METHOD_VIEW` 处理该单元的行
  那么 交付值等于 owner view 的应答，Host fold 的内部键不出现在浏览器面

场景: host-only 单元被跳过
  假设 单元 `turnBoundary` 注册时不带 `view`
  当 `METHOD_VIEW` 处理该单元的行 / `serve_update` 接受该单元的一次 push
  那么 `values` 不含该键，且不发布变更帧（dsh `wire` absent 三处跳过）

场景: view 拒绝时省略该行
  假设 owner view 应答 `{}`（无 `value` 键，dsh viewSchema.parse throw 臂）
  当 `METHOD_VIEW` 处理该行
  那么 `values` 不含该键，`asOfSeq` 不计该行的 seq

场景: 共享键的 view 声明不一致被拒
  假设 `todos` 已带 view 注册，另一注册方不带 view 再次注册
  当 `METHOD_REGISTER`
  那么 拒绝并点名「already registered with a view endpoint」

场景: push 携带 wire 值，不回调 owner
  假设 有 view 的单元 push 载荷带 `view`
  当 `serve_update`
  那么 变更帧 value 等于 push 的 `view`，relay 全程未调用 owner 端点

Rule: REQ-FR-WEB-SUBAGENT-2 — 九个 owner 的对外形状

场景: subagentCatalog 物化为目录行
  假设 父会话 fold 状态里 `head` 是 chunked-list 的两个 chunk
  当 该单元 view（owner 端点）
  那么 交付值是按插入序的 `[{id,createdAt,mode,label?}]`，`head`/`inheritedEventCount` 不出现

场景: permissions 在 owner 侧派生
  假设 knob 状态 preset/sandbox/approval 命中表内某项 / 无命中的组合
  当 该单元 view
  那么 前者交付 `{currentValue:<name>}`，后者交付 `{currentValue:'custom'}`

场景: token 三键裁剪
  假设 tokenUsage/contextBreakdown/contextPressure 的 host 状态
  当 三个 view 端点分别调用
  那么 依次交付 `totals` / `breakdown` / 三字段子集（`surfaceTokens`、`claim` 不出现）

Rule: REQ-FR-WEB-SUBAGENT-3 — 会话列表

场景: 子会话出现在列表且无 cwd 的被跳过
  假设 persisted-list 返回普通会话、子会话、无 cwd 行
  当 `session/list`
  那么 返回前两行按 `updatedAt` 降序，子会话行带 origin/parentSessionId

Rule: REQ-FR-WEB-SUBAGENT-4 — 地址校验

场景: 普通地址命名子会话
  假设 header `origin==='subagent'`，地址 `{kind:'session'}`
  当 `session.follow`
  那么 `session/agent-busy` + reason `use subagent delivery for this child session`

场景: subagent 地址的 mode 不符与身份缺失
  假设 身份投影 mode=continuable；另一例身份为 null
  当 地址 mode=one-shot / 地址 mode=continuable
  那么 前者 `subagent/unauthorized`；后者 `subagent/catalog-diagnostic` reason corrupt；mode=unknown 时读通

Rule: REQ-FR-WEB-SUBAGENT-5 — 前端子代理面

场景: 侧栏隐藏子会话行
  假设 列表含普通行与子会话行
  当 渲染侧栏
  那么 子会话行不出现在侧栏，普通行照常

场景: 只读 composer 三臂
  假设 选中子会话
  当 身份 mode=one-shot / 身份为 null / 身份 continuable
  那么 依次渲染「一次性任务…」/「读取子会话后…」/ 正常 composer

场景: 目录树不伪造叶子
  假设 会话无 subagentCatalog 值 / 值为空数组
  当 渲染目录
  那么 前者「正在加载子智能体…」，后者按 dsh isKnownLeaf 视为已知叶子
## Source Trace

- doc/appendix-web-v3.md#8.5

