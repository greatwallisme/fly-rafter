---
kind: requirement
id: REQ-FR-WEB-W6C
title: "Web 会话 fork 面 + 会话行菜单 5 项：fork-seed 端口 + agent#create 编排 + workspace 挂靠 + 行菜单/分支钮（M5 W6-c 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, session, fork, menu, m5]
---

## Problem

PRD 18.5 的第 8 项「会话 fork」在 fr 只落地了**转发**：`session.fork` 把 `{source, childId, boundary}` 交给 `session-persistence#SESSION_FORK` 就返回一个 id（`crates/fr-web-api/src/session.rs:785-822`），子会话只有持久化句柄、没有 Agent driver，列表里 `agentAvailable:false`，不可续聊。前端则完全没有入口：会话行右侧是 `aria-hidden` 的死按钮（`web/src/components/SessionList.tsx:79-84`），turn 尾的「在新对话中分支」座位（`ChatFlow.tsx:84` `onBranch`）没接任何实现。

dsh 在 **api/session-controller** 这一层做的是完整编排（`packages/api/session-controller/src/commands.ts:227-320`）：`observeSession` 读源（活→冷）→ 算边界（显式 `atSeq`，或 `latestCompletedPrefixBoundary` 取最近完成 turn 的前缀）→ `buildForkSeed` → `agents.create({seed, inheritedEventCount, meta:{cwd,parentSession,isSeeded,agentPreset?}, agentOptions:{provider,model}})` → 把子会话挂靠源所在 workspace（源是子代理时沿 `parentSession` 链回溯祖先）。五件事 fr 一件都没有。

前端入口同样是完整的一套（`packages/client/ui-workspace/src/client/index.ts:224-233,315-321` + `ui-chat/src/client/apply.ts:285-296`）：会话行菜单 5 项（pin / rename / fork / archive / copy-id，order 100/200/300/400/450）+ turn 尾分支钮；fork 的 `increaseTitle` 是 **client 侧**编排（`client/sessions/service.ts:459-483`：fork 成功后 `rename(childId, increasedForkTitle(sourceTitle))`，rename 失败抛错但 child 已创建），不是 host 参数。

## Requirements

- [REQ-FR-WEB-W6C-1] 会话行菜单原语 MUST（组件真源缺失处的逐源移植）：样本页只有 `.menuOpen` 类钩子（`doc/appendix-web-sample/sidebar.css:817-828`），没有菜单 DOM 也没有菜单 CSS；本片按 dsh `packages/client/ui-primitives/src/Menu.tsx`（564 行）+ `MenuSurface.tsx`（46）+ `Menu.module.css`（285）与支撑面（`pointer-grace.ts`、`overlay-top-margin.ts`、`useModalLayer.ts`、`keyboard-composition.ts`、`ShortcutKeys.tsx`、`focus.ts`）逐源移植到 `web/src/components/menu/`，类名语义化转写、CSS 落独立样式表。行为面 MUST 保留：Tab 结算当前高亮行（触发器上 Tab 进入列表）、Escape/Shift+Tab 关闭并把焦点还给触发器、↑↓/Home/End 在可选项间走格并循环、disabled 行跳过、submenu 悬停/跟进焦点打开且父行不触发、portal 定位与视口夹取。**禁止**修改 17 份样本转写样式表的任何字节。

- [REQ-FR-WEB-W6C-2] 会话行菜单 5 项 MUST（dsh `ui-workspace/src/client/session-actions/` 逐源）：顺序固定为 `pin`(100) / `rename`(200) / `fork`(300) / `archive`(400) / `session-id`(450)。`pin`：已置顶显示「取消置顶 / 实心图钉」、未置顶显示「置顶会话 / 空心图钉」，**已归档行不渲染**；行内 hover 按钮同语义（order 200）。`rename`：唤起对话框并带入当前标题，**未改名不阻止提交**（与 Workspace rename 不同）、空名阻止、IME composition 中的 Enter 不提交、失败在对话框内以 `role="alert"` 展示原文。`fork`：仅当该会话的 `session/fork` 访问判定为允许时渲染。`archive`：已归档显示「取消归档」并换图标、未归档显示「归档会话」，行内 hover 按钮同语义（order 100）。`session-id`：关闭菜单后写剪贴板，成功/失败各答 `toast.sessionIdCopied` / `toast.sessionIdCopyFailed`。

- [REQ-FR-WEB-W6C-3] 行内通知 MUST（dsh `session-actions/RowActionToast.tsx` + `toast/register.ts` 逐源）：通知载体是每条通知一个 keyed 呈现，七种 kind 各给文案与色调——`archived`（success，带「撤销」与「或」「筛选已归档会话」两动作）、`stoppedAndArchived`（success，同上两动作）、`forkRequiresOpen`（warning，6000ms，带「打开原会话」动作）、`sessionIdCopied`（success）、`sessionIdCopyFailed`（plain）、`pinFailed`（plain）、`unpinFailed`（plain）。「打开原会话」动作遇源会话已归档时改答 `toast.archivedNotOpenable` 且不打开。文案取 dsh `ui-workspace/src/client/locales.ts` zh 字典逐字。

- [REQ-FR-WEB-W6C-4] fork 后端编排 MUST（dsh `api/session-controller/src/commands.ts:227-320` 对位）：`session.fork` 不再直接转发 `SESSION_FORK`，改为①经 `session-persistence#SESSION_FORK_SEED` 取 `{source, boundary?}` 的 `{seed, inheritedEventCount, cwd, parentSession, agentPreset?}`；②经 `agent#create` 以 `{sessionId, cwd, meta:{cwd,parentSession,isSeeded:true,agentPreset?}, seed, inheritedEventCount, provider, model}` 建子会话（`provider`/`model` 取 `initializeDefaultModel` 的同一「目录首个可路由模型」取法）；③把子会话挂靠源所在 workspace（源是子代理时沿 `parentSession` 链回溯最近持有它的祖先，深度有界）。错误映射：源缺失 → `session/not-found`；无可用边界/边界不存在 → `session/fork-unavailable`（文案逐字 dsh：`session "S" has no completed turn to fork from` / `event N does not exist in session "S" (last seq: L)`）；`atSeq` 非安全非负整数 → `gateway/bad-request`；agent 创建失败 → `gateway/internal`；workspace 挂靠失败 → `session/workspace-attach-failed`（携带 `{sessionId, workspaceId}`，文案逐字 dsh）。**结构性差异（PRD 19.2 登记）**：dsh 的 `allowMigration:false` → `session/migration-required` 臂在 fr 不可达——PRD 19.1 排除 v0–v3 迁移链、v4-only 工件没有 `formatStatus`，故不伪造该码。

- [REQ-FR-WEB-W6C-5] fork-seed 端口 MUST（`fr-session` 新增）：`session-persistence#SESSION_FORK_SEED`（`{source, boundary?}` → `{seed, inheritedEventCount, cwd, parentSession, agentPreset?}`）。源解析必须**先活后冷**：`SESSION_READ` 命中即用（含 `inheritedEventCount`），否则 `PERSISTED_COLD_READ`，两者皆无 → 逐字 `session "S" not found`。缺省边界 = 最近完成 turn 的前缀：取最后一个 `turn/end` 的 seq 作为起点，向后吞并紧随其后、且不是 `turn/start` / `surfaceOp==='append'` 的 `user/message` / `agent/inbox/spliced` 的事件（dsh `commands.ts:80-90` 逐字）；无任何 `turn/end` → 逐字 `no completed turn to fork from`。显式边界必须存在且 seq 连续，否则逐字 `event N does not exist in session "S" (last seq: L)`。seed 由既有 `build_fork_seed` 构造（`session/end-seed` 标记 + 打开 turn/step 的 `forked` closers），`inheritedEventCount = boundary + 1`。**不写任何事件、不改源会话**。

- [REQ-FR-WEB-W6C-6] workspace 挂靠面 MUST：新增 `workspace#METHOD_ATTACH_SESSION`（`{workspaceId, sessionId}` → `{workspace}`），转发到既有 `Registry::attach_session`（幂等；已在该 workspace 的会话不重复插入）。**结构差异（PRD 19.2 登记）**：dsh 的 `attachSession` 是进程内 `Workspace` 对象方法、不在 appendix §11.4 的 10 个 workspace Remote 方法表里；fr 跨 crate 调用必须开 wire 面。

- [REQ-FR-WEB-W6C-7] fork 前端编排 MUST（dsh `client/sessions/service.ts:459-483` + `ui-workspace/index.ts:224-233` 逐源）：会话行 fork = `fork({sessionId, allowMigration:false})` → 成功后 `rename(childId, increasedForkTitle(sourceTitle))`，**rename 失败抛错但 child 已创建**（不撤销、不回滚）。`increasedForkTitle` 逐字：`^(.*?)\((\d+)\)$` 半角括号自增、`^(.*?)（(\d+)）$` 全角括号自增、其余追加 ` (1)`。失败处置照 dsh：`session/migration-required` → `forkRequiresOpen` 通知；**其余失败静默**（`apply.client.spec.ts:788-800` 钉了三种失败形状都不弹通知）。fork 成功后刷新会话列表让子会话行落地，**不切换当前选中**。

- [REQ-FR-WEB-W6C-8] turn 尾分支钮 MUST（dsh `ui-chat/src/client/apply.ts:285-296` 对位）：分支钮按 `turn/end` 事件的 `seq`（不是 message id）发起 fork → 成功后 `openSession(childId)`（切到子会话）；失败静默（dsh 注释「Fork or child-title failure leaves the source view unchanged.」）。分支钮在 `hasLaterChatNode` 或宿主声明 `branchUnavailable` 时禁用（`data-unavailable='true'`，样本 CSS 已备该选择器）。样本 `iconActions` 行里的「复制」保持既有实现不动。

- [REQ-FR-WEB-W6C-9] 归档确认对话框不实现 MUST（结构不可达的如实登记）：dsh 的「停止并归档」确认对话框依据 `workspace/session-active` 的 `details.activity`（`ui-workspace/src/client/index.ts:357-361`）；fr 的 `archive_session`（`crates/fr-workspace/src/registry.rs:512-543`）注释明写「a composition without providers archives freely, so fr's absent provider set never refuses and stopActivity has no providers to ask」——fr 永不返回 `session-active`。因此 `archiveSession` 直接归档 + `archived` 通知；不实现确认对话框与 activity 清单，**不伪造** `session-active` 拒绝。PRD 19.2 登记。

## Scenarios

Rule: REQ-FR-WEB-W6C-1 — 菜单原语

场景: Tab 结算当前高亮行
  假设 菜单打开且高亮在第 2 行
  当 按 Tab
  那么 第 2 行被选中，菜单关闭

场景: 触发器上 Tab 进入列表
  假设 菜单关闭且焦点在触发器
  当 按 Tab
  那么 焦点落到列表首行，菜单不关闭

场景: Escape 关闭并回焦触发器
  假设 菜单打开且焦点在列表
  当 按 Escape
  那么 菜单关闭且焦点回到触发器

场景: 上下走格循环且跳过禁用行
  假设 3 行中第 2 行 disabled，高亮在第 1 行
  当 依次按 ↓ 两次
  那么 高亮先到第 3 行，再回到第 1 行

场景: 子菜单悬停打开且父行不触发
  假设 某行带 submenu
  当 悬停该行
  那么 子菜单打开且该行未被选中

场景: 视口夹取
  假设 菜单在某行底部附近打开
  当 测量定位
  那么 菜单不越出视口下边界

Rule: REQ-FR-WEB-W6C-2 — 行菜单五项

场景: 五项固定顺序
  假设 一个未归档未置顶的会话行
  当 打开行菜单
  那么 顺序为 置顶会话、重命名、分叉会话、归档会话、复制 Session ID

场景: 已归档行不渲染置顶项
  假设 会话已归档
  当 打开行菜单
  那么 无置顶项，归档项显示「取消归档」

场景: 已置顶行显示取消置顶
  假设 会话在 pinnedSessionIds 中
  当 打开行菜单
  那么 置顶项显示「取消置顶」

场景: 未改名不阻止提交
  假设 对话框带入标题 "abc"
  当 不改动直接确认
  那么 发出 session/rename 且标题为 "abc"

场景: 空名阻止提交
  假设 对话框标题被清空
  当 确认
  那么 不发请求且确认按钮不可用

场景: 重命名失败在对话框内展示
  假设 session/rename 答 session/title-invalid
  当 确认
  那么 对话框保留并显示该错误原文

场景: fork 无权限不渲染
  假设 该会话的 session/fork 访问判定为拒绝
  当 打开行菜单
  那么 无分叉项

场景: 复制 ID 成功与失败两支
  假设 剪贴板写入分别成功与抛错
  当 拾取复制 Session ID
  那么 成功答「Session ID 已复制」，失败答「复制失败，请重试」

场景: 菜单项拾取先关闭菜单再执行
  假设 菜单打开
  当 拾取任一项
  那么 菜单先关闭，随后才发出该项的调用

Rule: REQ-FR-WEB-W6C-3 — 行内通知

场景: 归档通知带撤销与筛选两动作
  假设 归档成功
  当 呈交通知
  那么 文案以「会话已归档，可」开头，含「撤销」与「或」「筛选已归档会话」两个动作

场景: 置顶失败答固定文案
  假设 pinSession 抛错
  当 拾取置顶
  那么 呈交通知「置顶失败，请稍后重试」

场景: 打开原会话遇已归档源
  假设 通知 forkRequiresOpen 指向的源会话已归档
  当 点击「打开原会话」
  那么 答「已归档对话暂时无法查看，请取消归档后查看」且不打开

场景: 撤销归档
  假设 归档通知在显
  当 点击「撤销」
  那么 发出 workspace/unarchiveSession

场景: 通知各自超时与色调
  假设 依次呈交五种 kind
  当 读呈现参数
  那么 archived/stoppedAndArchived/forkRequiresOpen 为 6000ms，sessionIdCopied 为 success，sessionIdCopyFailed 与 pinFailed 为 plain

Rule: REQ-FR-WEB-W6C-4 — fork 后端编排

场景: 活源 fork 建出可续聊子会话
  假设 源会话 live 且有完成 turn
  当 session/fork 无 atSeq
  那么 子会话 agentAvailable 为 true，header.parentSession 为源 id，且 inheritedEventCount 为边界加一

场景: 冷源 fork 走冷读
  假设 源会话只在持久化里（非 live）
  当 session/fork
  那么 仍建出子会话且不 resume 源 Agent

场景: 无完成 turn 拒绝
  假设 源会话只有打开的 turn、无 turn/end
  当 session/fork 无 atSeq
  那么 答 session/fork-unavailable 且文案含 "no completed turn to fork from"

场景: 越界边界拒绝
  假设 源最后 seq 为 5
  当 session/fork atSeq 为 999
  那么 答 session/fork-unavailable 且文案含 "does not exist in session"

场景: atSeq 非法拒绝
  假设 atSeq 为 -1
  当 session/fork
  那么 答 gateway/bad-request 且未读取或创建任何会话

场景: 源缺失拒绝
  假设 目标会话在 live 与持久化中都不存在
  当 session/fork
  那么 答 session/not-found

场景: 子会话挂靠源所在 workspace
  假设 源会话属于某 workspace
  当 session/fork
  那么 子会话出现在该 workspace 的 sessionIds 中

场景: 子代理源沿祖先回溯挂靠
  假设 源是子代理会话、其父会话属于某 workspace
  当 session/fork
  那么 子会话挂靠到该祖先 workspace

场景: 无 workspace 时仍建出子会话
  假设 源会话不属于任何 workspace
  当 session/fork
  那么 子会话建成且不答 workspace-attach-failed

场景: 子会话继承源 agentPreset
  假设 源 header 带 agentPreset "reviewer"
  当 session/fork
  那么 子会话 header 的 agentPreset 为 "reviewer"

Rule: REQ-FR-WEB-W6C-5 — fork-seed 端口

场景: 显式边界取前缀并标 end-seed
  假设 源事件 0 到 4，边界为 3
  当 SESSION_FORK_SEED
  那么 seed 末尾带 session/end-seed，inheritedEventCount 为 4

场景: 打开 turn 被 forked closers 关闭
  假设 边界落在打开的 turn 内
  当 SESSION_FORK_SEED
  那么 seed 在 end-seed 之后追加 turn/end 且 reason 为 forked

场景: 缺省边界跳过完成 turn 后的孤立行
  假设 最后一个 turn/end 之后追加了一条 session/title
  当 SESSION_FORK_SEED 无 boundary
  那么 边界含该 session/title，inheritedEventCount 覆盖它

场景: 缺省边界不吞下一个 turn 的起点
  假设 最后 turn/end 之后紧跟 turn/start
  当 SESSION_FORK_SEED 无 boundary
  那么 边界停在 turn/end，inheritedEventCount 不含该 turn/start

场景: 不写源会话
  假设 源会话有 5 条事件
  当 SESSION_FORK_SEED
  那么 源会话事件数仍为 5

场景: 无完成 turn 时拒绝
  假设 源只有打开的 turn、无 turn/end
  当 SESSION_FORK_SEED 无 boundary
  那么 逐字答 no completed turn to fork from

场景: 冷源端口可用
  假设 源仅在持久化中
  当 SESSION_FORK_SEED
  那么 返回 seed 与 inheritedEventCount

Rule: REQ-FR-WEB-W6C-6 — workspace 挂靠面

场景: 挂靠写入 sessionIds
  假设 workspace 存在且会话已知
  当 workspace/attachSession
  那么 该会话出现在返回 workspace 的 sessionIds

场景: 重复挂靠幂等
  假设 会话已在该 workspace
  当 再次 attachSession
  那么 sessionIds 不出现重复项

Rule: REQ-FR-WEB-W6C-7 — fork 前端编排

场景: 标题自增半角括号
  假设 源标题为 "abc (2)"
  当 increasedForkTitle
  那么 结果为 "abc (3)"

场景: 标题自增全角括号
  假设 源标题为 "计划（9）"
  当 increasedForkTitle
  那么 结果为 "计划（10）"

场景: 无编号标题追加后缀
  假设 源标题为 "abc"
  当 increasedForkTitle
  那么 结果为 "abc (1)"

场景: fork 成功后改名子会话
  假设 源标题 "abc" 且 fork 成功返回 child
  当 会话行 fork
  那么 发出 session/rename，目标为 child、标题为 "abc (1)"

场景: 改名失败不回滚子会话
  假设 fork 成功但 rename 失败
  当 会话行 fork
  那么 抛出错误且不再发出第二次 fork

场景: 非迁移失败静默
  假设 fork 答 session/fork-unavailable
  当 会话行 fork
  那么 不呈现任何通知

场景: fork 成功不切换选中
  假设 当前选中源会话
  当 会话行 fork 成功
  那么 选中仍是源会话，列表刷新出子会话行

Rule: REQ-FR-WEB-W6C-8 — 分支钮

场景: 按 turn 结束序号分支
  假设 某 turn 的 turn/end seq 为 17
  当 点击该 turn 的分支钮
  那么 fork 请求带 atSeq 17

场景: 分支成功后切到子会话
  假设 fork 答 child
  当 点击分支钮
  那么 打开 child 会话

场景: 分支失败保持原视图
  假设 fork 答 session/fork-unavailable
  当 点击分支钮
  那么 当前会话不变且无通知

场景: 有后续节点时禁用
  假设 该 turn 之后仍有聊天节点
  当 渲染分支钮
  那么 按钮带 data-unavailable="true"

Rule: REQ-FR-WEB-W6C-9 — 归档不确认

场景: 运行中会话直接归档
  假设 会话 running 为 true
  当 拾取归档
  那么 直接发出 workspace/archiveSession，不弹确认对话框

场景: 不伪造 session-active
  假设 归档目标已 running
  当 调用 workspace/archiveSession
  那么 应答不含 workspace/session-active 错误码

## Dependencies

- REQ-FR-WEB-SESSION
- REQ-FR-WEB-WORKSPACE
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB
- REQ-FR-SESSION

## Source Trace

- doc/appendix-web-v3.md#8.1（`session.fork` 迁移语义）、#11.1 第 8 项、#11.3（session.fork 行）、#11.4（workspace 十方法表，attachSession 不在其中）
- doc/appendix-web-sample/sidebar.css:808-850（`.rowActions`/`.rowActionButton`/`.menuOpen` 钩子）、chat.css:787-845（`.turnTail`/`.iconAction` 含 `[data-unavailable]`）
- dsh 检出 687f282e: packages/api/session-controller/src/{commands.ts:80-90/227-320/550-560,index.ts:442-456,types.ts:330-338,client/sessions/service.ts:134-146/459-483,client/sessions/manager.ts:556-576}、packages/client/ui-workspace/src/client/{index.ts:150-233/315-321,navigation.ts:307-320,locales.ts:48-106,session-actions/{PinSession,RenameSession,ForkSession,ArchiveSession,SessionId,RowActionToast}.tsx,toast/register.ts}、packages/client/ui-primitives/src/{Menu.tsx,MenuSurface.tsx,Menu.module.css,pointer-grace.ts,overlay-top-margin.ts,useModalLayer.ts,keyboard-composition.ts,ShortcutKeys.tsx,focus.ts,icons/index.tsx}、packages/client/ui-chat/src/client/apply.ts:285-296
- fr 承载：crates/fr-web-api/src/{session.rs:785-822,descriptors.rs:335-345,plugin_shell.rs（INJECTED_SERVICES）}、crates/fr-session/src/{service.rs:758-799/1090-1092,store.rs:663-760,fork.rs:35-70,repair.rs（open_turn_closers）}、crates/fr-workspace/src/{registry.rs:405-420/512-543,plugin_shell.rs:520-620}、crates/fr-wire/src/services.rs（session_persistence/workspace 模块）、crates/fr-tools-builtin/src/session_query.rs:1553-1588
- 2026-11-27 用户两裁：整菜单 5 项 + 分支钮；persistence 出 fork-seed 端口、web-api 编排 agent#create
- 2026-11-27 用户裁：直接修订 REQ-FR-WEB-SESSION-2 与 W2-b 合约的 fork 场景
- confidence: high（后端既有 store.fork/attach_session/open_turn_closers 全部在手；缺的是端口、编排、菜单原语与前端接线）
