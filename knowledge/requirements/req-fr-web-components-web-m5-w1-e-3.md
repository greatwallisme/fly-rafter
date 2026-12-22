---
kind: requirement
id: REQ-FR-WEB-COMPONENTS
title: "Web 核心面组件（M5 W1-e-3 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, frontend, components]
---

## Problem

W1-e 的可见面：把真机 dsh 参照（`doc/dsh-web-reference/`，现行组件真源）的核心交互接到 W2 已建成的后端面上——会话列表/新建/续用（session.list/create + 冷会话 resume）、时间线流式渲染（session.follow + page 历史回填 + assistant 流折叠）、prompt/cancel（session.prompt/cancel）、审批 waterfall 与提问（$events waterfall 帧 → 应答卡 → `$events/result`）、`$events` 事件订阅注册。几何/令牌逐值对齐真机 dsh 参照（原样本页已删除；由每片 code-review 人工对照，2026-11-24 用户裁决）；不引入 dsh 之外的交互语义。

## Requirements

- [REQ-FR-WEB-COMPONENTS-1] 会话面 MUST：侧栏列表经 `session.list`（子会话排除、updatedAt 降序如实渲染后端行）；新建经 `session.create{cwd?}`；续用对非 live 会话先 resume 语义（后端 session.prompt 已内置 ensure_live，前端只透传）；搜索胶囊经 `session.search`（后端不可用态如实呈现错误行，不伪造结果）。
- [REQ-FR-WEB-COMPONENTS-2] 时间线 MUST：进入会话先 `session.page`（throughSeq=日志尾、turnWindow 对齐样本 turn 折叠头）回填历史，再 `session.follow` 开流；`assistant/message` 事件按后端 W2-c1 折叠语义渲染流式增量（样本页 shimmer/工具行/diff 卡几何）；`session.control` 的 projection 替换帧驱动 plan 面板占位（W3 落全量）；`session/disposed`/错误 terminal 帧按 RemoteStream 语义处理（业务流不注册 generation，不驱动全局重连）。
- [REQ-FR-WEB-COMPONENTS-3] 输入与审批 MUST：prompt 输入卡（样本 InputBar 几何）经 `session.prompt{content,clientTimeZone}`；cancel 钮经 `session.cancel`；审批/提问卡（样本 QuestionComposer 几何）由 `$events` waterfall 帧驱动，应答经 outcome 三形（`result`/`next`/`rejected`）回 `$events/result`；fail-closed 契约（应答链断裂 → 后端 `'unavailable'`）由后端保证，前端呈现不可用态不伪造成功。
- [REQ-FR-WEB-COMPONENTS-4] 事件订阅注册 MUST（附录 §11.8 白名单前端消费侧）：`$events` 的 emit 帧按白名单事件名分发到 UI（api-session/* 五条驱动列表刷新；其余 live emit（agent/assistant-stream 等）由时间线消费）；死源/排除条目不写进客户端类型、不注册监听。
- [REQ-FR-WEB-COMPONENTS-5] 呈现真源 MUST：DOM 结构/类名/令牌逐值来自真机 dsh 参照与已落位样式表（React 组件 + CSS 类名映射；原样本页已删除）；交互语义不得超出 dsh 可观察面（2026-11-24 裁决：几何/令牌对齐由每片 code-review 人工对照现行真机参照；行为面 vitest 钉测归 check-web.sh）。

## Scenarios

Rule: REQ-FR-WEB-COMPONENTS-1 — 会话面

场景: 列表与续用
  假设 后端 session.list 返回两行普通会话；点击其中一行
  当 渲染列表并进入会话
  那么 列表按后端行序渲染（子会话不出现——后端已滤）；prompt 提交后前端不额外发 resume 请求（后端 ensure_live 负责）

场景: 新建与搜索
  假设 新建按钮与搜索胶囊
  当 点击新建/提交搜索
  那么 新建经 session.create 并切到新会话空时间线；搜索经 session.search 且后端错误如实呈现（gateway/internal 显示诊断行）

Rule: REQ-FR-WEB-COMPONENTS-2 — 时间线

场景: 历史回填 + 流式增量
  假设 会话日志已有 3 条事件且 agent 正在流式输出
  当 进入会话
  那么 page 回填 3 条后 follow 开流，assistant 增量按折叠语义追加渲染（不重复基线帧）；turn 折叠头几何对齐样本

场景: 业务流终止不驱动重连
  假设 session.follow 收到 terminal 帧
  当 流结束
  那么 仅该会话时间线呈现终态（不触发全局 generation 重连——`$events` 才是 generation 源）

Rule: REQ-FR-WEB-COMPONENTS-3 — 输入与审批

场景: prompt 与 cancel
  假设 输入卡有文本；agent 运行中
  当 提交/点击取消
  那么 prompt 经 session.prompt（clientTimeZone=浏览器时区）、cancel 经 session.cancel；输入卡几何对齐样本 InputBar

场景: 审批卡 outcome 三形
  假设 `$events` 收到 approval/request waterfall 帧
  当 用户在审批卡选择 允许一次/拒绝/不答（断链模拟）
  那么 分别回 `{kind:'result',value:'allowed-once'}`、`{kind:'result',value:'unavailable'}`（拒绝语义）、断链时后端答 unavailable（前端呈现不可用态）；提问卡同几何（样本 QuestionComposer）

Rule: REQ-FR-WEB-COMPONENTS-4 — 事件订阅

场景: 白名单分发与死源不注册
  假设 `$events` emit `api-session/added` 与 `deepseek-account/*`（死源）
  当 事件到达
  那么 api-session/added 驱动列表刷新；死源事件名不在订阅表（白名单常量来自 fr-wire FORWARDED_EVENTS 同名清单的前端投影）

## Dependencies

- REQ-FR-WEB-TRANSPORT
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-WEB-EVENTS

## Source Trace

- doc/dsh-web-reference/: 真机 dsh 参照（现行真源；DOM/令牌/几何对照）
- PRD 18.5/§19.2 §10/#11.8: 核心面与白名单前端消费
- dsh 检出 687f282e: packages/client/ui-chat/ui-conversation/ui-approval/ui-user-questions/ui-plan（几何对照）；api/gateway/src/client/index.ts（invoke/invokeStream 语义）
- 2026-11-24 用户裁决: 几何/令牌对齐由 code-review 人工对照；行为面 vitest 归 check-web.sh
- confidence: high（后端面 W2 全部就绪；组件为纯消费侧）

## Open Questions

None.
