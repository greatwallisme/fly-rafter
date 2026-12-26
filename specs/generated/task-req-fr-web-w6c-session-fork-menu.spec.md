spec: task
name: "M5 W6-c 会话 fork 面 + 会话行菜单 5 项：fork-seed 端口 + agent#create 编排 + workspace 挂靠 + 行菜单/分支钮"
satisfies: [REQ-FR-WEB-W6C]
tags: [web, entry, session, fork, menu, m5]
---
## 意图

PRD 18.5 的第 8 项「会话 fork」在 fr 只落地了**转发**：`session.fork` 把 `{source, childId, boundary}` 交给 `session-persistence#SESSION_FORK` 就返回一个 id，子会话只有持久化句柄、没有 Agent driver，列表里 `agentAvailable:false`，不可续聊。前端则完全没有入口：会话行右侧是 `aria-hidden` 的死按钮，turn 尾的「在新对话中分支」座位没接任何实现。

本片按 dsh 真源（2026-11-27 用户两裁）落地：persistence 出 fork-seed 端口、`fr-web-api` 按 dsh api 层形状编排 `agent#create` + workspace 挂靠；前端按 dsh 完整落地会话行菜单 5 项（pin/rename/fork/archive/copy-id）+ turn 尾分支钮 + 行内通知。

## 决策

- **fork 的分层归属 = persistence 出 seed 端口，web-api 编排**：dsh 在 `api/session-controller/src/commands.ts:227-320` 一层完成 `observeSession`（活→冷）→ 算边界 → `buildForkSeed` → `agents.create` → workspace 挂靠。fr 对位为 `session-persistence#SESSION_FORK_SEED`（`{source, boundary?}` → `{seed, inheritedEventCount, cwd, parentSession, agentPreset?}`）+ `fr-web-api` 侧编排。反向 require（persistence 直接建 live 子会话）会与既有 `agent → persistence` 边闭合为 dougong `reentrancy_cycle`，结构上不可选。
- **缺省边界 = 最近完成 turn 的前缀，不是日志尾部**：dsh `commands.ts:80-90` 的 `latestCompletedPrefixBoundary` 取最后一个 `turn/end` 的 seq，向后吞并紧随其后、且不属于下一个 turn 的 standalone 行，遇 `turn/start` / `surfaceOp==='append'` 的 `user/message` / `agent/inbox/spliced` 即停。fr 现状是 `left - 1`（最后事件的前一条），语义不同，必须改。
- **`allowMigration` 臂在 fr 结构性不可达，不伪造**：PRD 19.1 排除 v0–v3 迁移链，`fr-session` 是 v4-only 工件、`PERSISTED_LIST` 不携带 `formatStatus`（`service.rs:1091-1092` 注释明写）。适配器保留参数校验但不产出 `session/migration-required`；登记 PRD 19.2。
- **workspace 挂靠需要新 wire 面**：dsh 的 `attachSession` 是进程内 `Workspace` 对象方法，不在 appendix §11.4 的 10 个 workspace Remote 方法表里；fr 跨 crate 必须开面。`workspace#METHOD_ATTACH_SESSION = 14`（既有 selector 带 0–13，14 是下一个空位）。登记 PRD 19.2。
- **祖先回溯走本侧 `parentSession` 链，不开 trace 面**：dsh 用 `sessionQuery.traceSession` 取祖先链；fr 的 `session-query#observe` 只答单会话。对位为沿 `PERSISTED_LIST` 的 `header.parentSession` 向上走，深度有界（子代理递归上限）。登记为 fr 载体差异。
- **菜单原语逐源移植，样式落独立表**：样本页只有 `.menuOpen` 类钩子（`sidebar.css:817-828`），无菜单 DOM 也无菜单 CSS。按 dsh `ui-primitives/Menu.tsx`（564 行）+ `MenuSurface.tsx` + `Menu.module.css`（285 行）+ 五个支撑模块逐源移植，类名语义化转写；补样式落 `web/src/components/menu/menu.css`。**17 份样本转写样式表一字不改**。
- **菜单 5 项顺序是固定契约**：`pin`(100) / `rename`(200) / `fork`(300) / `archive`(400) / `session-id`(450)，来自 `ui-workspace/src/client/index.ts:315-321`。归档行不渲染 pin；已置顶行显示「取消置顶」；fork 仅在该会话的 `session/fork` 访问判定允许时渲染。
- **重命名的「未改名」不阻止提交**：dsh 对 Session rename 没有 name-conflict 规则、也不阻止 unchanged title（`RenameSession.tsx:55-58` 注释明说），与 Workspace rename 相反。空名阻止；IME composition 中的 Enter 不提交；失败在对话框内以 `role="alert"` 展示。
- **`increaseTitle` 是 client 侧编排，rename 失败不回滚**：dsh `client/sessions/service.ts:459-483` 在 fork 成功后 `rename(childId, increasedForkTitle(sourceTitle))`，rename 失败抛错但 child 已创建。`increasedForkTitle` 逐字三条：半角括号自增、全角括号自增、否则追加 ` (1)`。fr 的 child 标题基数改用 ui-workspace 行标题规则（`title || 未命名`，PRD 19.2 条 154(a)），无标题源的 child 为 `未命名 (1)` 而非 cwd basename；rename 失败抛 `ForkChildRenameError`（与 fork 拒绝可区分，仍不重试、child 已创建）。
- **fork 失败进 UI（2026-12-26 评审 WEB-16 用户裁决，偏离 dsh 三形状静默，PRD 19.2 条 154(b)）**：dsh `ui-workspace/src/client/index.ts:224-233` 的 `.catch` 只对 `migration-required` 发 `forkRequiresOpen`，其余静默（`apply.client.spec.ts:788-800`）。fr 保留该 migration 分支，其余 fork 拒绝（含 `session/fork-unavailable` 的「无已完成轮次」形）以 warning toast 可见（无已完成轮次给专属文案，其余附原因），child-rename 失败单独呈报且列表仍刷新——评审 WEB-16 要求失败可见，不再静默。
- **归档确认对话框不实现**：dsh 依据 `workspace/session-active` 的 `details.activity`；fr 的 `archive_session`（`registry.rs:512-543`）在无 provider 组合时恒不拒，`session-active` 不可达。归档直接执行 + `archived` 通知；**不伪造** `session-active`。登记 PRD 19.2。
- **分支钮按 `turn/end` 的 seq 取分支点**：dsh `ui-chat/src/client/apply.ts:285-296` 从 timeline 找 `turn.end?.seq === seq` 的 turn 并 `fork({atSeq: seq})`；成功后 `openSession(childId)`。fr 现有 `onBranch(messageId)` 座位签名改为按 seq。
- **W2-b 合约的 fork 场景同步修订**（2026-11-27 用户裁决）：`REQ-FR-WEB-SESSION-2` 的 fork 分句与 `task-req-fr-web-w2b-session.spec.md` 的 `fork 边界与不可用` 场景改绑新形态；旧断言「转发 boundary=3」由新断言「fork-seed 取边界再加 agent#create」取代。

## 边界

### Allowed Changes
- crates/fr-wire/src/services.rs
- crates/fr-session/src/service.rs
- crates/fr-session/src/lib.rs
- crates/fr-workspace/src/registry.rs
- crates/fr-workspace/src/plugin_shell.rs
- crates/fr-web-api/src/session.rs
- crates/fr-web-api/src/session/tests.rs
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr/tests/web_components_contract.rs
- crates/fr/tests/web_entry.rs
- web/src/components/menu/**
- web/src/components/session-actions/**
- web/src/components/icons.tsx
- web/src/components/SessionList.tsx
- web/src/components/ChatFlow.tsx
- web/src/components/Sidebar.tsx
- web/src/components/Toasts.tsx
- web/src/components/index.ts
- web/src/api/session-actions.ts
- web/src/api/index.ts
- web/src/App.tsx
- web/src/main.tsx
- web/src/styles/menu.css
- web/src/styles/session-actions.css
- web/tests/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w6c-session-fork-menu.spec.md
- specs/generated/task-req-fr-web-w2b-session.spec.md

### Forbidden
- 不让 `session-persistence` 反向 require `agent`（闭合 `agent → persistence` 边成 reentrancy_cycle）
- 不在 fr 产出 `session/migration-required`（v4-only 工件无迁移态）
- 不伪造 `workspace/session-active` 拒绝
- 不实现归档确认对话框与 activity 清单
- 不改 17 份样本转写样式表的任何字节
- 不引入 jsdom 或任何 DOM 测试依赖
- 不在 fork 前端失败路径弹 dsh 之外的任何通知
- 不在 `increaseTitle` 的 rename 失败后回滚或重试 fork
- 不把 fork 的缺省边界退回「最后事件的前一条」
- 不让分支钮按 message id 取分支点（真源是 `turn/end` 的 seq）
- 不在 fork 成功后切换当前选中（会话行路径）
- 不给 `attachSession` 之外的 workspace 方法新增 selector

## 完成条件

### Rule: fork-seed-port — fork-seed 端口

场景: 显式边界取前缀并标 end-seed
  测试:
    Package: fr-session
    Filter: fork_seed_cuts_an_explicit_boundary_and_marks_the_seed
  假设 源事件序号 0 到 4，边界为 3
  当 `session-persistence#SESSION_FORK_SEED`
  那么 seed 的 inheritedEventCount 为 4，且末尾追加一条 `session/end-seed`（inherited 标记）

场景: 打开 turn 被 forked closers 关闭
  测试:
    Package: fr-session
    Filter: fork_seed_closes_an_open_turn_with_forked_closers
  假设 边界落在打开的 turn 内且该 turn 有未完成的 tool/call
  当 `SESSION_FORK_SEED`
  那么 seed 在 `session/end-seed` 之后追加 tool/result、step/end、turn/end，且 turn/end 的 reason.kind 为 `forked`

场景: 缺省边界吞并完成 turn 后的孤立行
  测试:
    Package: fr-session
    Filter: fork_seed_default_boundary_swallows_standalone_tail_events
  假设 最后一条 `turn/end` 之后追加了一条 `session/title`
  当 `SESSION_FORK_SEED` 不带 boundary
  那么 inheritedEventCount 覆盖该 `session/title`（边界停在其后）

场景: 缺省边界不吞下一个 turn 的起点
  测试:
    Package: fr-session
    Filter: fork_seed_default_boundary_stops_at_the_next_turn_start
  假设 最后一条 `turn/end` 之后紧跟一条 `turn/start`
  当 `SESSION_FORK_SEED` 不带 boundary
  那么 边界停在 `turn/end`，inheritedEventCount 不含该 `turn/start`

场景: 缺省边界不吞待处理用户输入
  测试:
    Package: fr-session
    Filter: fork_seed_default_boundary_stops_at_pending_input
  假设 最后一条 `turn/end` 之后有一条 `surfaceOp` 为 `append` 的 `user/message`
  当 `SESSION_FORK_SEED` 不带 boundary
  那么 边界停在 `turn/end`，inheritedEventCount 不含该 `user/message`

场景: 无完成 turn 拒绝
  测试:
    Package: fr-session
    Filter: fork_seed_reports_no_completed_turn
  假设 源只有打开的 turn、没有 `turn/end`
  当 `SESSION_FORK_SEED` 不带 boundary
  那么 失败文案为 `session "S" has no completed turn to fork from`

场景: 越界边界拒绝
  测试:
    Package: fr-session
    Filter: fork_seed_rejects_a_boundary_past_the_log
  假设 源最后 seq 为 4，边界为 999
  当 `SESSION_FORK_SEED`
  那么 失败文案含 `event 999 does not exist in session "S" (last seq: 4)`

场景: 冷源可用且不写源
  测试:
    Package: fr-session
    Filter: fork_seed_reads_a_cold_source_without_writing_it
  假设 源只在持久化中、共 5 条事件
  当 `SESSION_FORK_SEED`
  那么 返回 seed 与 inheritedEventCount 5 之前的前缀值，且源会话事件数仍为 5

场景: 源缺失拒绝
  测试:
    Package: fr-session
    Filter: fork_seed_reports_a_missing_source
  假设 目标 id 在 live 与持久化中都不存在
  当 `SESSION_FORK_SEED`
  那么 失败文案为 `session "S" not found`

### Rule: fork-orchestration — fork 后端编排

场景: 活源建出可续聊子会话
  测试:
    Package: fr-web-api
    Filter: fork_builds_a_live_child_through_agent_create
  假设 fork-seed 答 seed 与前缀，`agent#create` 成功
  当 `session/fork` 不带 atSeq
  那么 先调 `SESSION_FORK_SEED` 再调 `agent#create`，且 create 载荷携带 seed、inheritedEventCount 与 `meta.isSeeded` 为 true

场景: 子会话携带父线与预设
  测试:
    Package: fr-web-api
    Filter: fork_builds_a_live_child_through_agent_create
  假设 源的 header 带 cwd 与 agentPreset "reviewer"
  当 `session/fork`
  那么 create 载荷的 `meta.parentSession` 为源 id、`meta.cwd` 为源 cwd、`meta.agentPreset` 为 "reviewer"

场景: 子会话挂靠源所在 workspace
  测试:
    Package: fr-web-api
    Filter: fork_attaches_the_child_to_the_source_workspace
  假设 源会话属于 workspace "w1"
  当 `session/fork`
  那么 发出 `workspace#ATTACH_SESSION`，载荷为 `{workspaceId:"w1", sessionId:子 id}`

场景: 子代理源沿祖先回溯挂靠
  测试:
    Package: fr-web-api
    Filter: fork_walks_ancestors_for_a_subagent_source
  假设 源是 origin 为 subagent 的会话，其父会话属于 "w2"，且源本身不属于任何 workspace
  当 `session/fork`
  那么 挂靠目标是 "w2"

场景: 无 workspace 时仍建出子会话
  测试:
    Package: fr-web-api
    Filter: fork_survives_a_missing_workspace
  假设 源不属于任何 workspace 且其祖先链上也没有
  当 `session/fork`
  那么 子会话建成，且不发出 `ATTACH_SESSION`

场景: 挂靠失败如实答专用码
  测试:
    Package: fr-web-api
    Filter: fork_reports_a_workspace_attach_failure
  假设 `workspace#ATTACH_SESSION` 失败
  当 `session/fork`
  那么 答 `session/workspace-attach-failed` 且 details 携带 `{sessionId, workspaceId}`

场景: 无边界可用拒绝
  测试:
    Package: fr-web-api
    Filter: fork_maps_the_boundary_refusals
  假设 fork-seed 答 `no completed turn to fork from`
  当 `session/fork`
  那么 答 `session/fork-unavailable`，消息为该文案原文

场景: 越界边界拒绝
  测试:
    Package: fr-web-api
    Filter: fork_maps_the_boundary_refusals
  假设 fork-seed 答 `event 9 does not exist in session "s1" (last seq: 3)`
  当 `session/fork` 带 atSeq 9
  那么 答 `session/fork-unavailable`

场景: 源缺失映射 not-found
  测试:
    Package: fr-web-api
    Filter: fork_maps_the_boundary_refusals
  假设 fork-seed 答 `session "s1" not found`
  当 `session/fork`
  那么 答 `session/not-found`

场景: atSeq 非法在读之前拒绝
  测试:
    Package: fr-web-api
    Filter: fork_rejects_an_invalid_boundary_before_any_read
  假设 atSeq 为 -1
  当 `session/fork`
  那么 答 `gateway/bad-request`，且未发出 `SESSION_FORK_SEED` 与 `agent#create`

场景: Agent 创建失败映射 internal
  测试:
    Package: fr-web-api
    Filter: fork_reports_an_agent_create_failure
  假设 `agent#create` 失败
  当 `session/fork`
  那么 答 `gateway/internal`

场景: 默认模型缺席时省略路由字段
  测试:
    Package: fr-web-api
    Filter: fork_omits_the_route_when_no_model_is_routable
  假设 模型目录没有任何可用模型
  当 `session/fork`
  那么 create 载荷不含 provider 与 model，且子会话仍建成

### Rule: workspace-attach — workspace 挂靠面

场景: 挂靠写入 sessionIds
  测试:
    Package: fr-workspace
    Filter: attach_session_joins_the_workspace_ids
  假设 workspace 存在且会话已知
  当 `workspace#ATTACH_SESSION`
  那么 返回的 workspace 的 sessionIds 含该会话

场景: 重复挂靠幂等
  测试:
    Package: fr-workspace
    Filter: attach_session_is_idempotent
  假设 会话已在该 workspace 的 sessionIds 中
  当 再次 `workspace#ATTACH_SESSION`
  那么 sessionIds 中该 id 只出现一次

场景: 未知 workspace 拒绝
  测试:
    Package: fr-workspace
    Filter: attach_session_rejects_an_unknown_workspace
  假设 workspaceId 不存在
  当 `workspace#ATTACH_SESSION`
  那么 返回错误而非伪造一个 workspace

### Rule: menu-primitive — 菜单原语

场景: 键盘走格与关闭契约在源码面齐备
  测试:
    Package: fr
    Filter: the_menu_primitive_carries_the_dsh_keyboard_walk
  假设 读 `web/src/components/menu/Menu.tsx`
  当 检查关键行为锚点
  那么 含 Tab 结算当前行、Escape/Shift+Tab 关闭并回焦、方向键在可选项间循环、disabled 行跳过、submenu 打开不触发父行

场景: 定位与视口夹取在源码面齐备
  测试:
    Package: fr
    Filter: the_menu_primitive_carries_the_dsh_overlay_placement
  假设 读菜单原语的定位模块
  当 检查锚点
  那么 含 portal 挂载、顶部/底部视口夹取、与 modal 层的互斥判定

场景: 支撑模块逐源在位
  测试:
    Package: fr
    Filter: the_menu_primitive_carries_the_dsh_keyboard_walk
  假设 读 `web/src/components/menu/`
  当 列模块
  那么 pointer-grace、overlay-top-margin、useModalLayer、keyboard-composition、ShortcutKeys、focus 六个支撑面各有一份

### Rule: row-menu — 会话行菜单

场景: 五项固定顺序
  测试:
    Package: fr
    Filter: the_session_row_menu_carries_the_five_dsh_actions
  假设 一个未归档未置顶的会话行
  当 打开行菜单
  那么 顺序为 置顶会话、重命名、分叉会话、归档会话、复制 Session ID

场景: 已归档行不渲染置顶项
  测试:
    Package: fr
    Filter: the_session_row_menu_carries_the_five_dsh_actions
  假设 会话已归档
  当 打开行菜单
  那么 无置顶项，归档项显示「取消归档」并换图标

场景: 已置顶行显示取消置顶
  测试:
    Package: fr
    Filter: the_session_row_menu_carries_the_five_dsh_actions
  假设 会话在 pinnedSessionIds 中
  当 打开行菜单
  那么 置顶项显示「取消置顶」并使用实心图钉

场景: 无 fork 权限不渲染分叉项
  测试:
    Package: fr
    Filter: the_session_row_menu_carries_the_five_dsh_actions
  假设 该会话的 `session/fork` 访问判定为拒绝
  当 打开行菜单
  那么 无分叉项

场景: 拾取先关闭菜单再执行
  测试:
    Package: fr
    Filter: the_session_row_menu_carries_the_five_dsh_actions
  假设 菜单打开
  当 拾取任一项
  那么 先关闭菜单，随后才发出该项的调用

场景: 行按钮从死座位改为真触发器
  测试:
    Package: fr
    Filter: the_session_row_menu_carries_the_five_dsh_actions
  假设 读 `web/src/components/SessionList.tsx`
  当 检查行尾按钮
  那么 该按钮是可聚焦的真控件并携带菜单展开状态，不再是无交互的装饰节点

### Rule: rename-dialog — 重命名对话框

场景: 未改名不阻止提交
  测试:
    Package: fr
    Filter: the_rename_dialog_carries_the_dsh_submission_rules
  假设 对话框带入标题 "abc"
  当 不改动直接确认
  那么 发出 `session/rename` 且标题为 "abc"

场景: 空名阻止提交
  测试:
    Package: fr
    Filter: the_rename_dialog_carries_the_dsh_submission_rules
  假设 对话框标题被清空或只剩空白
  当 观察确认按钮
  那么 确认按钮不可用

场景: 失败在对话框内展示
  测试:
    Package: fr
    Filter: the_rename_dialog_carries_the_dsh_submission_rules
  假设 `session/rename` 答 `session/title-invalid`
  当 确认
  那么 对话框保留并显示该错误原文（alert 语义）

场景: IME 组合中的 Enter 不提交
  测试:
    Package: fr
    Filter: the_rename_dialog_carries_the_dsh_submission_rules
  假设 输入法正在组合
  当 按 Enter
  那么 不发出 `session/rename`

### Rule: row-toasts — 行内通知

场景: 归档通知带撤销与筛选两动作
  测试:
    Package: fr
    Filter: the_session_row_toasts_carry_the_dsh_kinds
  假设 归档成功
  当 呈交通知
  那么 文案以「会话已归档，可」开头，含「撤销」「或」「筛选已归档会话」

场景: 打开原会话遇已归档源
  测试:
    Package: fr
    Filter: the_session_row_toasts_carry_the_dsh_kinds
  假设 `forkRequiresOpen` 指向的源会话已归档
  当 点击「打开原会话」
  那么 答「已归档对话暂时无法查看，请取消归档后查看」且不打开该会话

场景: 置顶失败与取消置顶失败各自文案
  测试:
    Package: fr
    Filter: the_session_row_toasts_carry_the_dsh_kinds
  假设 pin 与 unpin 分别抛错
  当 拾取对应项
  那么 分别答「置顶失败，请稍后重试」与「取消置顶失败，请稍后重试」

场景: 复制 ID 成功与失败两支
  测试:
    Package: fr
    Filter: the_session_row_toasts_carry_the_dsh_kinds
  假设 剪贴板写入分别成功与抛错
  当 拾取复制 Session ID
  那么 成功答「Session ID 已复制」，失败答「复制失败，请重试」

场景: 七种 kind 的停留时长与色调
  测试:
    Package: fr
    Filter: the_session_row_toasts_carry_the_dsh_kinds
  假设 依次呈交七种 kind
  当 读呈现参数
  那么 archived/stoppedAndArchived/forkRequiresOpen 为 6000ms，sessionIdCopied/archived/stoppedAndArchived 为 success，sessionIdCopyFailed/pinFailed/unpinFailed 为 plain

### Rule: fork-front-end — fork 前端编排

场景: 半角括号自增
  测试:
    Package: fr
    Filter: the_fork_front_end_increases_the_child_title
  假设 源标题为 "abc (2)"
  当 `increasedForkTitle`
  那么 结果为 "abc (3)"

场景: 全角括号自增
  测试:
    Package: fr
    Filter: the_fork_front_end_increases_the_child_title
  假设 源标题为 "计划（9）"
  当 `increasedForkTitle`
  那么 结果为 "计划（10）"

场景: 无编号标题追加后缀
  测试:
    Package: fr
    Filter: the_fork_front_end_increases_the_child_title
  假设 源标题为 "abc"
  当 `increasedForkTitle`
  那么 结果为 "abc (1)"

场景: fork 成功后改名子会话
  测试:
    Package: fr
    Filter: the_fork_front_end_increases_the_child_title
  假设 源标题 "abc"、fork 成功返回 child
  当 会话行 fork
  那么 发出 `session/rename`，目标为 child、标题为 "abc (1)"

场景: 改名失败不回滚也不重试，且与 fork 拒绝可区分
  测试:
    Package: fr
    Filter: the_fork_front_end_increases_the_child_title
  假设 fork 成功但 rename 失败
  当 会话行 fork
  那么 抛出 `ForkChildRenameError`，且不再发出第二次 fork

场景: 非迁移失败以 toast 可见（2026-12-26 评审 WEB-16，PRD 19.2 条 154(b) 偏离 dsh 静默）
  测试:
    Package: fr
    Filter: the_fork_front_end_increases_the_child_title
  假设 fork 答 `session/fork-unavailable`
  当 会话行 fork
  那么 呈现 warning toast（无已完成轮次给专属文案，其余附原因）

场景: fork 成功不切换选中
  测试:
    Package: fr
    Filter: the_fork_front_end_increases_the_child_title
  假设 当前选中源会话
  当 会话行 fork 成功
  那么 选中仍是源会话，且刷新会话列表

### Rule: branch-button — turn 尾分支钮

场景: 按 turn 结束序号分支
  测试:
    Package: fr
    Filter: the_turn_tail_branch_button_forks_at_the_turn_end_seq
  假设 某 turn 的 `turn/end` seq 为 17
  当 点击该 turn 的分支钮
  那么 fork 请求携带 atSeq 17

场景: 分支成功后切到子会话
  测试:
    Package: fr
    Filter: the_turn_tail_branch_button_forks_at_the_turn_end_seq
  假设 fork 答 child
  当 点击分支钮
  那么 打开 child 会话

场景: 分支失败保持原视图
  测试:
    Package: fr
    Filter: the_turn_tail_branch_button_forks_at_the_turn_end_seq
  假设 fork 答 `session/fork-unavailable`
  当 点击分支钮
  那么 当前会话不变且无通知

场景: 有后续节点时标记不可用
  测试:
    Package: fr
    Filter: the_turn_tail_branch_button_forks_at_the_turn_end_seq
  假设 该 turn 之后仍有聊天节点
  当 渲染分支钮
  那么 按钮带 `data-unavailable="true"`

场景: 复制动作保持既有实现
  测试:
    Package: fr
    Filter: the_turn_tail_branch_button_forks_at_the_turn_end_seq
  假设 读动作行
  当 检查复制按钮
  那么 复制仍走既有剪贴板路径，未被分支改造替换

### Rule: archive-without-confirm — 归档不确认

场景: 运行中会话直接归档
  测试:
    Package: fr
    Filter: the_archive_surface_never_fabricates_session_active
  假设 会话 running 为 true
  当 拾取归档
  那么 直接发出 `workspace/archiveSession`，不弹确认对话框

场景: 不伪造 session-active
  测试:
    Package: fr
    Filter: the_archive_surface_never_fabricates_session_active
  假设 归档目标已 running
  当 调用 `workspace/archiveSession`
  那么 应答不含 `workspace/session-active` 错误码

场景: 归档成功给撤销通知
  测试:
    Package: fr
    Filter: the_archive_surface_never_fabricates_session_active
  假设 归档成功
  当 观察通知
  那么 呈现 `archived` 通知且撤销动作发出 `workspace/unarchiveSession`

## 排除范围

- 归档确认对话框与 activity 清单（`session-active` 在 fr 不可达）
- pin 的 saved-order 持久化写面（fr 以 pinned 集合为唯一真源）
- 会话行拖拽排序与 pin 顺序持久化
- workspace 行菜单（本片只做会话行）
- 快捷键注册表（`session.fork`/`session.rename`/`session.archive` 的 accelerator）
- Playwright e2e（W6 e2e 片）
