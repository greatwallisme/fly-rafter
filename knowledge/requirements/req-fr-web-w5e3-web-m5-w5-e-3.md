---
kind: requirement
id: REQ-FR-WEB-W5E3
title: "Web 四面组件：插件清单卡 + 交付物卡 + 反馈面 + 子代理徽标核实（M5 W5-e-3 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, frontend, components, deliverables, feedback, plugins]
---

## Problem

W5 的 roster 后端面已全部落地（`pluginInventory.list` 真快照、`deliverables/presented` 事件、`workspace/changes` + `/api/changes.summary` 真路由、`messageFeedback` 四法、`sessionFeedback.record`），但前端无对应组件：设置页没有插件清单卡，会话里没有交付物卡，消息动作行没有反馈按钮与弹窗。本片补齐这四面，并把一面（子代理徽标）的"已齐"结论坐实。

勘察中逮住一处会让反馈面首写必然失败的既有缺陷：`messageFeedback.put` 的 `ifVersion` 在 dsh 类型里是 `MessageFeedbackVersion | null`（首写传 `null` 表示"尚无项"），而 fr 的 descriptor 声明为必需 `string`、roster 适配器的必需字段闸要求非空字符串，三层联合把显式 `null` 打回 `gateway/bad-request`（探针实测）。本片必须一并根修，否则反馈面的第一个 👍 永远失败。

## Requirements

- [REQ-FR-WEB-W5E3-1] `messageFeedback.put` 的 ifVersion null 冷写臂 MUST 根修：dsh 类型是 `MessageFeedbackVersion | null`，首写传 `null`。修三层——(a) descriptor 的 `ifVersion` 声明为接受 null 的形态（`fr-schema` Union 无 null 变体，故用 `any` kind + 适配器严格校验，对齐 `address`/`content` 的嵌套参数自校验判例，`required` 保持 true）；(b) roster 适配器的必需字段闸接受显式 `null` 与非空字符串，缺失键与非字符串/非 null 值拒绝并点名字段；(c) `delete` 的 `ifVersion` 是裸 Version（dsh types.ts），保持字符串必需。engine 侧无需改（`None` 折叠与 dsh `(existing?.version ?? null)` 比较同构）。

- [REQ-FR-WEB-W5E3-2] 插件清单卡 MUST：读真实 `pluginInventory.list`（`entries:[{entryId,moduleName,enabled,fiberPhase:null}]`），样本 `invSection/invSectionHead/invStatus/invCatalog/invSearch/invCards/invCard/...` 几何逐值；loading/error/ready 三态与空行/空搜索如实；搜索过滤 moduleName+entryId；enabled 用 `stateDot dotRunning`「启用」，否则 `dotIdle`「停用」；不伪造 fiberPhase 与 display meta；不提供安装/移除入口（PRD 19.2 条 26/31 无 npm 载体）；挂设置页第四张 pmCardRow。

- [REQ-FR-WEB-W5E3-3] 交付物卡 MUST：presented 卡数据源=durable `deliverables/presented` 事件（`{turn,callId,files:[{path,description?}]}`，按 dsh `isPresentedData`/`isPresentedFile` 守卫解码）；changed-files 卡数据源=`workspace/changes` 事件的 turn + `/api/changes.summary` 真路由（五字段投影）；样本 `presentedCard`/`changedFilesCard`/`changedFilesHeader`/`changedFileRow`/`changedFilesToggle` 几何逐值；presented 折叠 4、changed 折叠 4；单文件只渲染 header；binary/oversized 分支；两卡挂在 `turn/end` 后（dsh `conversation.chat.turnTail` 对位）；打开按钮走 `/api/present.open`，409 如实 toast（fr 无桌面打开器，PRD 19.2 条 59(7)）；不实现 `/api/changes.diff` 查看器与右栏 review tab（无右栏载体，排除范围登记）。

- [REQ-FR-WEB-W5E3-4] 反馈面 MUST：`messageFeedback.list/put/delete` + `sessionFeedback.record` 四法；per-session controller 按 dsh `controller.ts` 语义（cold/loading/ready/error 四态、单次 list 播种、operationTail 串行、`version-conflict` 用 `error.current` 对账而非重取全量、dispose 双闸、畸形失败信封不 dereference undefined）；消息动作行 `fbAction` 上下两键（aria-pressed + data-active + disabled，hover/focus 播种）；`fbModal`/`fbDialog`/`fbCategories`/`fbChip`/`fbChipActive`/`fbDetail`/`fbSubmit` 几何逐值；分类 chip 用 dsh 7 类真实 durable id 与 zh 标签（用户 2026-11-26 裁决：样本 6 个示意标签无法映射 7 个 id，wire 词表胜出，偏差登记 PRD 19.2）；已记录评分点击撤回，未记录点击开弹窗、提交后才记录。

- [REQ-FR-WEB-W5E3-5] 子代理徽标 MUST 保持两处且不新增：dsh 全仓无 per-message 子代理徽标（rg 无匹配），徽标只有 `SessionHeader` 的 `.subagentBadge`（会话头）与 `SubagentReadOnlyComposer` 位两处，二者已在前序切片落地并经锚点钉测；本片核实并记录结论，不新造第三处。

## Scenarios

Rule: REQ-FR-WEB-W5E3-1 — ifVersion null 冷写臂

场景: 显式 null 走通冷写
  假设 消息 m1 尚无反馈
  当 `messageFeedback.put` 携带 `ifVersion: null`
  那么 适配器放行并转发到 domain，返回创建的项

场景: 非法 ifVersion 被拒
  假设 put 请求的 ifVersion 缺失 / 为数字 / 为空串
  当 适配器校验
  那么 `gateway/bad-request` 且点名字段 ifVersion，domain 未被触达

场景: delete 保持字符串必需
  假设 delete 请求的 ifVersion 为 null
  当 适配器校验
  那么 拒绝（dsh delete 的版本是裸 Version，不接受 null）

场景: engine 冷写与版本对账
  假设 无现有项
  当 put(if_version=None) 创建项后，用陈旧版本再 put
  那么 version-conflict 携带 current；用匹配版本 put 则替换并换新 token；再次 null put 冲突

Rule: REQ-FR-WEB-W5E3-2 — 插件清单卡

场景: 真实快照渲染与搜索
  假设 pluginInventory.list 返回若干行
  当 渲染卡片并按 moduleName 搜索
  那么 仅匹配行渲染，头行显示 "N 行 · M 启用"

场景: 不伪造与不安广告
  假设 后端返 fiberPhase:null 且无 meta
  当 渲染任一行
  那么 不显示 phase 与 display meta；卡片不出现安装/移除入口

场景: 读取失败如实
  假设 pluginInventory.list 抛错
  当 渲染
  那么 显示失败原因与重试，不显示空列表伪装成功

Rule: REQ-FR-WEB-W5E3-3 — 交付物卡

场景: presented 与 changes 两源分派
  假设 时间线含 deliverables/presented 与 workspace/changes 事件
  当 turnDeliverablesOf 分组
  那么 同一 turn 的两类事件归一组，presented 按 path 去重保首见序

场景: 畸形事件不渲染
  假设 deliverables/presented 的 turn/files 形状非法
  当 解码
  那么 返回 undefined，不渲染任何卡

场景: 打开如实失败
  假设 点击 presented 卡的打开
  当 /api/present.open 答 409
  那么 toast 显示后端拒绝文本，不显示已打开

Rule: REQ-FR-WEB-W5E3-4 — 反馈面

场景: 播种一次与版本对账
  假设 会话已有反馈项
  当 首次点击评分
  那么 只发一次 list；put 携带观测版本；冲突时用 current 更新本地

场景: 首写传 null 版本
  假设 会话无该消息反馈
  当 提交评分与备注/分类
  那么 put 的 ifVersion 为 null，note/category 原样携带

场景: 撤回与串行
  假设 已记录 positive
  当 撤回 negative / 撤回 positive；或并发两次 rate
  那么 前者 no-op 不发 delete、后者发 delete；并发两次的第二次看到第一次提交的版本

场景: 七类词表与失败文案
  假设 渲染分类 chip 与失败提示
  当 检查 id 与文案
  那么 7 个 durable id 与 zh 标签齐备，六码描述逐字 dsh

Rule: REQ-FR-WEB-W5E3-5 — 子代理徽标

场景: 两处徽标已齐不新增
  假设 检查前端徽标位
  当 检索 subagentBadge 使用点
  那么 仅会话头与只读 composer 两处（dsh 无 per-message 徽标）

## Dependencies

- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB-SUBAGENT
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#8.5 roster 表 pluginInventory/pluginManager/messageFeedback/sessionFeedback/deliverables 各行
- doc/appendix-web-sample/{index.html,app.js,roster.css}: 组件真源（invCard/presentedCard/changedFilesCard/fbAction/fbModal 几何与文案；2026-11-26 用户裁决反馈分类改用 dsh 7 类真实词表）
- dsh 检出 687f282e: packages/feedback/message-feedback/src/{index.ts:166-206,types.ts:94-133}（put 的 ifVersion Version|null）、packages/client/ui-message-feedback/src/client/{controller.ts,dialog.ts,MessageFeedbackActions.tsx,FeedbackDialog.tsx,locales.ts}、packages/client/ui-settings-plugin-inventory/src/client/PluginInventorySettingsTab.tsx、packages/client/ui-deliverables/src/client/{Deliverables.tsx,ChangedFiles.tsx,PresentedFileCard.tsx,turn-deliverables.ts,locales.ts}、packages/client/ui-subagent/src/client/SubagentReadOnlyComposer.tsx
- fr 承载：crates/fr-plugin-inventory/src/engine.rs（inventory_list）、crates/fr-feedback/src/{engine.rs,plugin_shell.rs}、crates/fr-changes/src/recorder.rs（summary）、crates/fr-web-api/src/{descriptors.rs,roster/feedback.rs,routes.rs}、crates/fr-tools-builtin/src/present_tool.rs
- confidence: high
