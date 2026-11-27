---
kind: requirement
id: REQ-FR-WEB-W6B
title: "Web 斜杠命令面 + 引用菜单：/ 菜单 8 项 + @ 文件/会话引用 + /export host 命令 + /model popupSelect（M5 W6-b 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, frontend, commands, references, export, model]
---

## Problem

PRD 18.5 的第 6 项「斜杠命令」与第 9 项设置页之前的交互面，后端在 W2-e 已全部交付（`commands.list/execute`、`fileReferences.list`、`sessionReferenceResolver.remoteExportCandidates`、`skills.list`、`permissionPresets.catalog`），但 `web/src` 里没有任何入口：输入框不认识 `/`、不认识 `@`、没有菜单、没有键盘仲裁、没有命令执行。用户在 Web 端只能发纯文本 prompt。

真源核对的结论（2026-11-26 用户三裁后确定）：
- dsh 的斜杠菜单是 **8 项**（`ui-commands/src/client/presentation.ts:19-22` `add:[file,goal,plan,feedback]` + `commands:[compact,permission,model,export]`），样本页只画了 7 项（缺 `/model`）。
- `/export` 是 **host command**（`session-query/session-log-export/src/index.ts:79`），只挂在 web-app bundle（`packages/bundle/web-app/cordis.patch.yml:76`）；TUI bundle 无此命令。fr 的 `fr-commands` 内置 5 条且同时挂 tui+web 两个 bundle。
- `/model` **不是** host command，是 **client contribution**（`ui-model-selection/src/client/index.ts:130`，`kind:'popupSelect'`，选项来自 `session.modelCatalog`，选中走 `session.selectModel`）。dsh 的 host `commands.list` 永不含 `model`。
- `/file` 同样是 client contribution（`ui-conversation/src/client/apply.ts:296-307`，`kind:'action'` 调 `inputHub.pickFiles`），对位 fr 已有的隐藏 `<input type=file>`。
- `@` 引用菜单在两处后端都已就绪（`fileReferences.list` 与 `sessionReferenceResolver.remoteExportCandidates`），前端全缺。

## Requirements

- [REQ-FR-WEB-W6B-1] 触发检测 MUST（dsh `ui-input-trigger/src/core/detect.ts` 逐字）：`detectTrigger(draft, caret, guard)` 返回 `{trigger, query, quoted, position, span}` 或 null。`@` 先走共享文法（`/(?:^|\s)(@"([^"]*))$/u` 优先于 `/(?:^|\s)(@([^\s]*))$/u`）；`/` 从 caret 反向扫到首个空白，并做词边界判定（起点、空白之后、标点之后才算触发；`/` 后接 `:` 且再前一字符非空白 = scheme 分隔符，`//` 的第二斜杠，都判非触发）。守卫三档 `plain`（两字符都活）/`claimed`（只压 `/`）/`frozen`（全压）。`position` 为 `leading`（去掉前导空白后起点即在 trigger）或 `inline`。

- [REQ-FR-WEB-W6B-2] 菜单归约 MUST（dsh `ui-input-trigger/src/core/menu.ts` 逐字）：`seedGroups` 按 source 顺序造 pending 组；`hit` 换 generation 且保留既有 items（stale-while-revalidate）；`source-settled` 只在 generation 与 open 对齐时收；`source-failed` 静默移除该组；全组 ready 且为空（或无组）自动关闭；`move` 在 ready 项之间跨组循环；`hover` 只停在 ready 项；stale / 无变化的 reduce 返回同一引用。

- [REQ-FR-WEB-W6B-3] 斜杠候选合成 MUST（dsh `ui-commands/src/client/service.ts:216-244`）：候选 = host 目录行（内置命令换成 zh 字典的 label/description/token）+ client contribution 行（按 `available` 过滤；与 host 同名即**抛错**，不遮蔽）。`position==='leading' || hint===undefined` 的可见性过滤。空 query 走 `sectionRows`（`add` 段 4 项按用法序 + `commands` 段 4 项按用法序 + 未列出的行按目录序收尾，每行带所在段名），非空 query 走 `rankByName`。目录缓存按 `commands/change` 转发帧失效。

- [REQ-FR-WEB-W6B-4] 斜杠三条选择路径 MUST（dsh `service.ts:246-420`）：①菜单拾取（contribution → popup/action；host 有 input → claim；host 无 input → 消费 token 后 detached execute）；②空格式（只 host `leadingInput` 声称，同步读热目录）；③Enter（contribution 只接受 bare token；host 有 input → claim；host 无 input → detached execute；**带附件而命令不声明 `attachments` → 抛 `/{command} 不接受附件，请先移除附件`**）。claim 的 `token` 是菜单拾取用本地化拼写、空格/Enter 用用户输入拼写，而 `submit` 恒用目录名。

- [REQ-FR-WEB-W6B-5] `/export` host 命令 MUST：`fr-commands` 新增内置 `export`（`definition_id = "fr-command-export"`、description `Download this Session log as a ZIP archive`、无 hint、不接受附件、`record_input: true`），handler 逐字 dsh：`rawInput.trim()` 为空答 `success{text:"Session log download requested."}`，非空答 `error{text:"The Web /export command does not accept a path."}`。它**只在 web bundle 注册**（TUI bundle 无该命令）：`fr-commands` 的 setup 读配置开关（`web-commands: true`），web 行置 true、tui 行不置（默认 false）。前端在 `commands.execute` 成功且命令名为 `export` 时调用既有的 `downloadSessionExport` → `saveExportBlob` 链（dsh 靠 `command/executed` 本地事件；fr 的 unary 应答已足以判定，不新增事件面）。**形态差异（PRD 19.2 登记）**：dsh 用「独立插件 + bundle 挂载」控制，fr 用「同 crate + 配置开关」。

- [REQ-FR-WEB-W6B-6] `@` 引用候选 MUST（dsh `ui-reference/src/client/index.ts:105-130`）：`fileReferences.list{agentId,query}` 与 `sessionReferenceResolver.remoteExportCandidates{query}` **并行**取；文件行 `{name: name + ('/' if directory), description: parent（有面包屑头时省略）, icon:'folder'|'file', section:'文件'|'目录', value: JSON}`，目录行带 `drill: true`；会话行 `{name: label, description: 位置?'位置 · 年龄':年龄, icon:'session', section: 子会话段或普通段}`，子会话行排在普通会话之前；两处失败都按空数组降级且不阻断另一路。

- [REQ-FR-WEB-W6B-7] `@` 的 drill 与插入 MUST（dsh 同文件 `onPick`/`header`）：目录行的 drill 动作（Tab / 行内 chevron / 面包屑）答 `{text: mention, continue: true}`（保持菜单开、草稿文本加深一层）；settle 答 `insert`（`ref = mention`、`label`、`appearance: 'folder'|'file'|'session'`、`clipboardText = mention`）。面包屑只在「drilled 且 query 含 `/`」时给出（根 + 每层段，末段 `current: true`）；任何一段无法写回 mention 文本时整条头不显示。mention 格式逐字 dsh `formatFileMention`：目录尾带 `/`，含空白或显式引号时用 `@"…"`（目录保持引号开），非法字符（控制字符或 `"`）返 undefined 即不出该行。

- [REQ-FR-WEB-W6B-8] `/model` popupSelect MUST（dsh `ui-model-selection` + `ui-commands/popup.ts`/`PopupSelectView.tsx`）：一个持焦的选择壳——内层 search input 拿焦点，本地过滤（`fuzzy-label` 模式按 label 模糊排名；空搜索保留全量），Enter/Tab 接受当前高亮、↑↓ 走格（循环、滚动可见）、Esc/Shift+Tab 关闭并回焦 composer、任何壳外指针交互关闭。选项来自 `session.modelCatalog`（`{default,routableProviders,groups,failures}`）按 provider 分组，失败 provider 也列但不可选且带 `目录加载失败：{message}`；打开时高亮停在「当前值」行（`current`），否则首行。选中走 `session.selectModel{sessionId,provider,model,reasoningEffort?}`；成功即更新共享目录、失败在壳内展示 `错误码: 消息` 并保留可重试。

- [REQ-FR-WEB-W6B-9] 当前模型值读取 MUST（dsh `model-selection-projection.ts` 的对位）：本片新增持久 `modelSelection` 会话投影（key=`modelSelection`、stateVersion=2、view=`{lastUsed, next}`、fold 认 `model/selection` 与 `request/header` 两事件，owner=fr-agent-loop 自持视图端点），`session.selectModel` 成功后追加 `model/selection` 事件；前端 `current = projected.next ?? catalog.default`，读不到即 `null` 且 popup 无 active 行。

- [REQ-FR-WEB-W6B-10] 输入面接线 MUST：`/` 菜单与 `@` 菜单共用同一份触发与键盘仲裁（先菜单、后提交）；popup 壳与两者互斥（打开任一即关闭其它）；`prompting` 或只读子会话期间抑制触发（只读子会话取 `frozen`）。菜单几何逐值取样本 `slashMenu`/`slashViewport`/`slashItem`/`slashItemIcon`/`slashItemName`/`slashItemAlias`/`slashItemDesc`/`slashSectionTitle`，popup 几何取样本 `cmdSelect`/`cmdSearch`/`cmdRow`/`cmdBadge`/`cmdDetail`/`cmdCheck`/`cmdStatus`；`refMenu` 复用斜杠菜单几何且不显示组标题。补充样式（若需要）落独立样式表，不改 17 份样本转写表的任何字节。

## Scenarios

Rule: REQ-FR-WEB-W6B-1 — 触发检测

场景: 斜杠在行首触发
  假设 草稿为 `/go`，caret 在末尾
  当 detectTrigger with guard plain
  那么 trigger 为 `/`，query 为 `go`，position 为 `leading`

场景: URL 里的斜杠不触发
  假设 草稿为 `https://example.com/pa`，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: 双斜杠的第二斜杠不触发
  假设 草稿为 `see //foo`，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: 空白之后的斜杠触发且为 inline
  假设 草稿为 `hello /pl`，caret 在末尾
  当 detectTrigger
  那么 trigger 为 `/`，query 为 `pl`，position 为 `inline`

场景: at 引用带引号的路径跨空白
  假设 草稿为 `see @"my file.rs`，caret 在末尾
  当 detectTrigger
  那么 trigger 为 `@`，query 为 `my file.rs`，quoted 为 true

场景: 冻结档不触发任何菜单
  假设 guard tier 为 frozen
  当 detectTrigger 任一草稿
  那么 返回 null

场景: 声称档压制斜杠但保留 at
  假设 guard tier 为 claimed，草稿为 `/go` 与 `@src`
  当 detectTrigger
  那么 前者返回 null，后者正常返回

Rule: REQ-FR-WEB-W6B-2 — 菜单归约

场景: hit 换代并保留既有候选项
  假设 菜单已开且有候选
  当 以新 query 收 hit
  那么 generation 加一、各组转 pending、既有 items 保留

场景: 过期代次的结算被丢弃
  假设 当前 generation 为 3
  当 收到 generation 2 的 source-settled
  那么 状态引用不变

场景: 全组就绪且为空自动关闭
  假设 只有一个 source 且结算为空数组
  当 source-settled
  那么 菜单关闭

场景: move 跨组循环
  假设 两组各有 2 项且高亮在最后一组末项
  当 move(+1)
  那么 高亮回到第一组首项

场景: hover 只停就绪项
  假设 目标组为 pending
  当 hover 该组某项
  那么 状态引用不变

Rule: REQ-FR-WEB-W6B-3 — 候选合成

场景: 空 query 按段编排
  假设 host 目录含 compact/export/feedback/goal/permission/plan，contribution 含 file 与 model
  当 candidates with empty query
  那么 顺序为 file,goal,plan,feedback,compact,permission,model,export，且前 4 行段为「添加」、后 5 行段为「指令」

场景: contribution 与 host 同名抛错
  假设 contribution 取名 `plan` 且 host 目录含 plan
  当 candidates
  那么 抛错「/plan 与 host 命令冲突」，不遮蔽 host 行

场景: 带 hint 的行在内联位置不可见
  假设 某命令声明 hint，query 非空且 position 为 inline
  当 candidates
  那么 该行不在结果里

场景: commands/change 使缓存失效
  假设 目录已缓存
  当 收到 commands/change 转发帧
  那么 下一次 candidates 重新向 host 请求

Rule: REQ-FR-WEB-W6B-4 — 三条选择路径

场景: 菜单拾取无参命令走 detached execute
  假设 命令 `export` 无 input 声明
  当 菜单拾取该行
  那么 消费触发 token 并执行 `/export`

场景: 带附件执行不接受附件的命令被拒
  假设 草稿有 2 个附件
  当 Enter 执行 `/compact`
  那么 抛「/compact 不接受附件，请先移除附件」，且不执行

场景: 带附件执行声明接受附件的命令
  假设 命令 `/goal` 声明 attachments
  当 Enter 执行 `/goal 目标` 且带附件
  那么 正常声称并提交

场景: 空格不声称非 leadingInput 命令
  假设 命令 `export` 无 input 声明
  当 完成 leading token `/export` 后敲空格
  那么 不产生 claim，空格按普通文本输入

场景: claim 的显示拼写与提交名分离
  假设 用户输入 `/计划`
  当 Enter 声称
  那么 claim token 为 `/计划 `，提交行以 `/plan ` 开头

Rule: REQ-FR-WEB-W6B-5 — /export

场景: 无参导出请求成功
  假设 web bundle 活跃
  当 执行 `/export`
  那么 命令结果为 success 且文本为 `Session log download requested.`，随后浏览器触发一次 `/api/session.export` 下载

场景: 带参导出报错
  假设 任意 bundle
  当 执行 `/export some/path`
  那么 命令结果为 error 且文本为 `The Web /export command does not accept a path.`

场景: TUI bundle 无 export 命令
  假设 tui bundle 活跃且未置 web-commands
  当 commands.list
  那么 结果不含 export

场景: 导出路由失败如实呈现
  假设 `/api/session.export` 答 500
  当 触发下载
  那么 呈现失败文本，不产生文件

Rule: REQ-FR-WEB-W6B-6 — at 候选

场景: 文件与会话两路并行合成
  假设 fileReferences 答 2 个文件、sessionReferenceResolver 答 1 个会话
  当 candidates for `@`
  那么 结果含 2 个文件行 + 1 个会话行

场景: 目录行带 drill 且名称带尾斜杠
  假设 fileReferences 答 kind 为 directory 的 `src`
  当 candidates
  那么 该行 name 为 `src/`、icon 为 folder、drill 为 true

场景: 一路失败不阻断另一路
  假设 sessionReferenceResolver 答失败
  当 candidates
  那么 文件行仍完整返回

场景: 子会话行排在普通会话之前
  假设 会话路答 1 个子会话与 1 个普通会话
  当 candidates
  那么 子会话行在前

Rule: REQ-FR-WEB-W6B-7 — at 的 drill 与插入

场景: 目录 drill 保持菜单并加深文本
  假设 目录行 `src/` 高亮
  当 按 Tab
  那么 草稿变为 `@src/`，菜单仍开

场景: 目录 settle 插入目录引用
  假设 目录行 `src/` 高亮
  当 行点击
  那么 插入 `@src/` 且 appearance 为 folder

场景: 含空白路径用引号形式
  假设 文件名含空格
  当 插入
  那么 文本为 `@"my file.rs"`

场景: 非法字符不出行
  假设 路径含控制字符
  当 候选合成
  那么 该行被跳过

场景: 面包屑只在 drill 后给出
  假设 未 drill、query 为 `src/pl`
  当 header
  那么 不给面包屑

Rule: REQ-FR-WEB-W6B-8 — /model popup

场景: 打开时高亮停在当前模型
  假设 catalog 有 2 组且 current 为第二组某模型
  当 打开 popup
  那么 高亮落在该 current 行

场景: 搜索本地过滤不重取
  假设 已加载 5 个选项
  当 输入搜索词
  那么 结果按 label 过滤，且不发生新的 catalog 请求

场景: 选中提交 selectModel
  假设 用户选中 provider=openai model=gpt-x
  当 接受
  那么 发 `session/selectModel`，成功后共享 current 更新

场景: 选中失败保留壳可重试
  假设 selectModel 答 `session/model-unavailable`
  当 接受
  那么 壳内展示 `session/model-unavailable: <message>`，并可重试

场景: 失败 provider 列出但不可选
  假设 catalog 的 failures 含 1 条
  当 打开 popup
  那么 该行显示 `目录加载失败：<message>` 且不可选

场景: 只读子会话不提供 model 入口
  假设 会话是寻址的 subagent
  当 打开斜杠菜单
  那么 不含 model 行

Rule: REQ-FR-WEB-W6B-9 — 当前模型读取

场景: 从 live route 读到当前模型
  假设 agent status 答 provider=deepseek model=deepseek-chat
  当 读当前模型
  那么 current 为 {provider:deepseek, model:deepseek-chat}

场景: 读不到时不伪造
  假设 agent status 无 route 字段
  当 读当前模型
  那么 current 为 null，popup 无 active 行

Rule: REQ-FR-WEB-W6B-10 — 输入面接线

场景: 菜单与 popup 互斥
  假设 slash 菜单已开
  当 打开 popup
  那么 slash 菜单关闭

场景: 只读子会话抑制触发
  假设 当前会话为只读子会话
  当 输入 `/` 或 `@`
  那么 不打开菜单

场景: 提交中不弹菜单
  假设 prompting 为 true
  当 输入 `/`
  那么 不打开菜单

## Dependencies

- REQ-FR-WEB-INTERACTION
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-ASSEMBLY
- REQ-FR-COMMANDS
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#11.1（18.5 第 6 项端点映射）、#11.3（commands.list/execute、fileReferences.list、session.modelCatalog/selectModel、sessionReferenceResolver 行）、#10（前端传输与组件真源）
- doc/appendix-web-sample/index.html:526-600（slashMenu + refMenu DOM）, composer.css:17-135（slashMenu 家族）, composer.css:140-198（cmdSelect 家族）
- dsh 检出 687f282e: packages/client/ui-input-trigger/src/{core/detect.ts,core/menu.ts,client/controller.ts,client/MenuView.tsx,types.ts}、packages/client/ui-commands/src/client/{service.ts,presentation.ts,resolution.ts,locales.ts,popup.ts,PopupSelectView.tsx,option-groups.ts,contract.ts}、packages/client/ui-reference/src/client/index.ts、packages/context/file-reference/src/grammar.ts、packages/client/ui-model-selection/src/client/{index.ts,directory.ts,service.ts,locales.ts}、packages/session-query/session-log-export/src/index.ts、packages/session-query/session-log-export/src/client/{index.ts,controller.ts}、packages/client/ui-conversation/src/client/apply.ts:296-307、packages/bundle/web-app/cordis.patch.yml:76
- fr 承载：crates/fr-web-api/src/aux_rpc.rs（commands/goals/fileReferences 适配器）、crates/fr-web-api/src/roster/session_references.rs、crates/fr-web-api/src/session.rs（modelCatalog/selectModel）、crates/fr-commands/src/{builtins/mod.rs,types.rs,execute.rs,plugin_shell.rs}、crates/fr-config/src/bundles/{tui,web}/fr.patch.yml、crates/fr-schema/src/registry.rs
- 2026-11-26 用户三裁：/model 按 dsh 真源落 client contribution（菜单 8 项）；@ 引用菜单本片一并做；单片一个合约
- confidence: high（后端 RPC 面全部已交付；缺口全在前端 + 两处后端增量：/export 内置命令的 bundle 开关、当前模型值读取）
