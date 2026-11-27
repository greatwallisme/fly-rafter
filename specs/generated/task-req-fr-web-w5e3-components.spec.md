spec: task
name: "M5 W5-e-3 四面组件：插件清单卡 + 交付物卡 + 反馈面 + 子代理徽标核实"
satisfies: [REQ-FR-WEB-W5E3]
tags: [web, entry, frontend, components, deliverables, feedback, plugins, m5]
---
## 意图

把 W5 已落地的后端面接到前端可见面：设置页的插件清单卡、会话 turn 尾的交付物卡（declared files + changed files）、助手消息动作行的反馈按钮与反馈弹窗。落地的同时根修一处会让反馈面首写必然失败的既有缺陷——`messageFeedback.put` 的 `ifVersion` 在 dsh 类型里是 `MessageFeedbackVersion | null`（首写传 `null` 表示"尚无项"），fr 的三层（descriptor 的 string kind、roster 适配器的必需字段闸、engine 的折叠）联合把显式 `null` 打回 `gateway/bad-request`。子代理徽标面按 dsh 事实核实为"两处已齐，不新增"。

## 决策

- **`ifVersion` 的 wire 声明用 `any` kind + 适配器严格校验**：`fr-schema` 的 `Union` 没有 null 变体（`Schema` 九种形态里没有一个能表达 `string | null`），而 dsh 类型要求该字段「必需且可为 null」。按既有嵌套参数自校验判例（`address`/`content`/`turnWindow` 都用 `any`），descriptor 声明 `any("ifVersion", true)`，由 roster 适配器的 `version_is_legal` 执行精确的 `null | 非空字符串` 闸。这是结构差异（fr 无法在 schema 层表达），行为与 dsh 一致。
- **`put` 与 `delete` 分开校验**：`MessageFeedbackPutRequest.ifVersion` 是 `Version | null`；`MessageFeedbackDeleteRequest.ifVersion` 是裸 `MessageFeedbackVersion`。前者接受 `null`，后者保持字符串必需。混用一个闸会让 delete 接受无意义的 null。
- **engine 不动**：`put(..., if_version: Option<&str>)` 的 `None` 折叠与 dsh `request.ifVersion !== (existing?.version ?? null)` 同构——显式 `null` 与缺失在此语义下等价（`existing?.version ?? null` 在无项时就是 `null`）。plugin_shell 的 `optional_str` 折 null 为 `None` 因此正确，无需改。
- **插件清单卡不提供安装入口**：`pluginManager.installBundle`/`removeBundle` 按 PRD 19.2 条 26/31 结构性拒绝（无 npm 载体、无 registry、无 HMR），卡片只读 `pluginInventory.list` 的快照。「启用/停用」文案对 enabled 行显示为装配事实；重启生效这一收敛已在 PRD 19.2 条 48 登记，卡片文案「重启生效」如实说明。
- **交付物卡挂 `turn/end` 之后**（dsh `conversation.chat.turnTail` 对位）：ChatFlow 增 `turnTail` 座位，在 `turn/end` 事件后渲染该 turn 的交付物；presented 与 changed-files 两源在 `turnDeliverablesOf` 里按 turn 分组，presented 按 path 去重保首见序（dsh `presentedForClosing` 语义）。
- **打开按钮如实失败**（2026-11-26 用户裁决）：fr 无桌面打开器，`/api/present.open` 结构性返回 `409 Host desktop unavailable.`（PRD 19.2 条 59(7)）。卡片保留样本的「打开」按钮，点击后把后端的拒绝文本经 toast 如实呈现；不伪造成功，也不实现无载体的「侧边栏预览」文案。
- **反馈分类 chip 用 dsh 7 类真实 durable id**（2026-11-26 用户裁决）：样本 `app.js` 的 6 个示意标签（回答不准确/遗漏上下文/工具使用不当/过度冗长/风格不符/其它）无法映射到 7 个 durable id（`task-result`/`instruction-following`/`product-interaction`/`service-stability`/`resource-cost`/`security-privacy-permission`/`other`）。wire 词表胜出，zh 标签用 dsh 字典原文；几何沿用样本 `fbDialog`/`fbCategories`/`fbChip`。
- **反馈 controller 按 dsh `controller.ts` 转写**：single-seed（一次 `list` 播种所有控件）、`operationTail` 串行（排队操作总看到已提交版本）、`version-conflict` 用 `error.current` 对账（不重取全量）、dispose 双闸（进行中的播种读与 mutation 各自复查）、畸形失败信封兜底 `'carrier'`（不 dereference undefined）。
- **14 份样本样式表保持逐字节一致**：`.fbFailure` 这类样本没有的规则落独立表 `web/src/styles/feedback.css`（与 `subagent.css` 同判例），不内联改动 17 份逐字节钉测表；`main.tsx` 的导入序把它排在已转写表之后。
- **子代理徽标不新增第三处**：rg 实证 dsh 全仓无 per-message 子代理徽标；徽标只有 `SessionHeader` 的 `.subagentBadge` 与 `SubagentReadOnlyComposer` 位两处（前序切片已落地并经锚点钉测）。本片核实并记录，不新造。

## 边界

### Allowed Changes
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/roster/feedback.rs
- crates/fr-web-api/src/roster/tests.rs
- crates/fr-feedback/src/engine.rs
- crates/fr/tests/web_components_contract.rs
- web/src/**
- web/tests/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w5e3-components.spec.md

### Forbidden
- 不引入 jsdom 或任何 DOM 测试依赖（W1-e-1 判据，web 门保持 node-only）
- 不修改 17 份样本转写样式表的字节（`web/tests/sample-source.test.ts` 钉死）
- 不为 `pluginManager` 提供安装/移除入口（无 npm 载体，PRD 19.2 条 26/31）
- 不实现 `/api/changes.diff` 查看器与右栏 review tab（无右栏载体）
- 不伪造 `fiberPhase`、display meta、`parentAvailable` 或任何缺失能力的值
- 不改 engine 的版本比较语义（`None` 折叠与 dsh 同构）

## 排除范围

- `/api/changes.diff` 的差异查看器与右栏 review tab（无右栏载体）
- 交付物卡的「侧边栏预览」主操作（同上）
- 反馈的 session-level 弹窗入口（`/feedback` 命令面，W6 前置片）
- Playwright e2e（W6）

## 完成条件

### Rule: if-version — 冷写臂根修

场景: 显式 null 走通冷写（critical）
  标签: critical
  测试:
    Package: fr-web-api
    Filter: message_feedback_put_accepts_an_explicit_null_version_and_refuses_the_illegal_arm
  假设 消息 m1 尚无反馈
  当 `messageFeedback.put` 携带 `ifVersion: null`
  那么 适配器放行并转发到 domain 一次（calls_of(METHOD_PUT) 递增），返回创建项

场景: 非法 ifVersion 被拒且不触达 domain
  测试:
    Package: fr-web-api
    Filter: message_feedback_put_accepts_an_explicit_null_version_and_refuses_the_illegal_arm
  假设 put 的 ifVersion 缺失 / 为数字 7 / 为空串
  当 适配器校验
  那么 `gateway/bad-request` 且消息含 ifVersion，`calls_of(METHOD_PUT)` 不增

场景: delete 保持字符串必需
  测试:
    Package: fr-web-api
    Filter: message_feedback_put_refuses_missing_fields_and_unknown_methods
  假设 delete 请求缺 ifVersion
  当 适配器校验
  那么 `gateway/bad-request`

场景: engine 冷写与版本对账（critical）
  标签: critical
  测试:
    Package: fr-feedback
    Filter: put_cold_writes_then_gates_on_the_observed_version
  假设 无现有项
  当 冷写创建后，以陈旧版本再 put
  那么 version-conflict 携带 current 项；以匹配版本 put 则替换并换新 token；再次冷写冲突

### Rule: sample-bytes — 样本样式表逐字节

场景: 样本转写表未被本片改动
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_feedback_face
  <!-- The byte-for-byte sample pin lives in the web gate
       (`web/tests/sample-source.test.ts`, 17 sheets); the Rust face here
       asserts the supplement sheet exists instead of a copied sheet having
       been edited (the `.fbFailure` rule must not live in roster.css). -->
  假设 `.fbFailure` 规则属样本没有的补充
  当 检查样式表落位
  那么 该规则落 `web/src/styles/feedback.css`，样本转写表不被改动

### Rule: plugin-inventory — 插件清单卡

场景: 卡片锚点与 wire 面齐备（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_plugin_inventory_card
  命中: web/src/components/PluginInventoryCard.tsx
  假设 PluginInventoryCard 与 plugins.ts 在仓
  当 跑锚点钉测
  那么 wire 面名 `pluginInventory/list` 与 14 个样本类名锚全在，且不出现 installBundle/removeBundle

场景: 清单读取失败如实呈现
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_plugin_inventory_card
  假设 `pluginInventory.list` 抛错
  当 卡片渲染
  那么 呈现失败原因与重试按钮，不呈现空列表伪装成功（卡片含 error 臂文案）

场景: 清单卡不安广告安装入口
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_plugin_inventory_card
  命中: web/src/components/PluginInventoryCard.tsx
  假设 卡片源码
  当 检索安装族
  那么 不出现 `installBundle`/`removeBundle`（无 npm 载体，[platform-specific]：fr 为静态 Rust 装配，npm 生态面不适用）

### Rule: deliverables — 交付物卡

场景: 两源分派与锚点（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_deliverables_cards
  假设 DeliverablesCard 与 deliverables.ts 在仓
  当 跑锚点钉测
  那么 `deliverables/presented`/`workspace/changes`/`/api/changes.summary`/`/api/present.open` 与 17 个样本类名锚全在，ChatFlow 含 turnTail 与 turn/end

场景: 解码守卫在锚点钉测面被覆盖
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_deliverables_cards
  <!-- The decoder/grouping runtime behavior (`presentedPayloadOf` /
       `turnDeliverablesOf` / `decodeChangesSummary`) is a TS-only face the
       2026-11-24 ruling hands to `scripts/check-web.sh`; this contract pins
       its presence and shape on the Rust anchor face instead. -->
  假设 deliverables.ts 的四个解码/取数函数在仓
  当 跑锚点钉测
  那么 函数名 `presentedPayloadOf`/`changesTurnOf`/`turnDeliverablesOf`/`decodeChangesSummary` 全在

### Rule: feedback — 反馈面

场景: 反馈面锚点与七类词表（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_feedback_face
  假设 FeedbackActions 与 feedback.ts 在仓
  当 跑锚点钉测
  那么 四方法名、7 个 durable id 与 zh 标签、六码描述与 fb 类名族全在

### Rule: badge — 子代理徽标核实

场景: 徽标两处已齐（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_subagent_face_anchors
  假设 前端徽标位在仓
  当 跑已有锚点钉测
  那么 会话头与只读 composer 两处 `.subagentBadge` 齐备（本片不新增第三处）

## 约束

- MUST 零警告零错误：`cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace` / `cargo doc` 四关全绿；web 门 `scripts/check-web.sh`（tsc + vitest + build）同判。
  <!-- lint-ack: coverage — the web gate is a build gate, not a behavior scenario -->
- MUST dsh 文案逐字：反馈六码描述（`this session is no longer persisted` / `this message is not a persisted assistant message` / `feedback changed elsewhere` / `a note must contain a non-whitespace character` / `the note is too long`）与 7 类 zh 标签。
- MUST 不修改 17 份样本转写样式表的字节（逐字节钉测）。
- MUST 不在插件清单卡提供安装/移除入口（无 npm 载体）。

## 问题

None.
