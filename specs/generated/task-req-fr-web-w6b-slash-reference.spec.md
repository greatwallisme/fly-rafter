spec: task
name: "M5 W6-b 斜杠命令面 + 引用菜单：/ 菜单 8 项 + @ 文件/会话引用 + /export host 命令 + /model popupSelect"
satisfies: [REQ-FR-WEB-W6B]
tags: [web, entry, frontend, commands, references, export, model, m5]
---
## 意图

PRD 18.5 的第 6 项「斜杠命令」在 Web 端没有任何入口：输入框不认识 `/`、不认识 `@`、没有菜单、没有键盘仲裁、没有命令执行。后端 RPC 面在 W2-e 已全部交付（`commands.list/execute`、`fileReferences.list`、`sessionReferenceResolver.remoteExportCandidates`、`session.modelCatalog`、`session.selectModel`），缺口全在前端，外加两处后端增量。

本片按 dsh 真源（2026-11-26 用户三裁）落地：`/` 菜单 8 项（`add:[file,goal,plan,feedback]` + `commands:[compact,permission,model,export]`）、`@` 文件/会话引用菜单、`/export` host 命令（仅 web bundle）、`/model` popupSelect 贡献项（client contribution，不是 host 命令）。

## 决策

- **`/export` 是 host command，`/model` 不是**：dsh `session-log-export/src/index.ts:79` 用 `ctx.commands.register` 注册 `export`；`ui-model-selection/src/client/index.ts:130` 用 `command.register` 注册 `model`（`kind:'popupSelect'`，走 `session.modelCatalog` + `session.selectModel`）。host 的 `commands.list` 永不含 `model`。菜单 8 项来自 `presentation.ts:19-22` 的 `SECTION_ROWS`；样本页 7 项缺 `/model`，是实现而非真源。
- **`/export` 只在 web bundle 注册**：dsh 的 `session-log-export` 只挂 web-app（`packages/bundle/web-app/cordis.patch.yml:76`），TUI 无此命令。fr 的 `fr-commands` 同时挂 tui+web，故增一个配置开关 `web-commands`（默认 false，web 行置 true），`setup` 读它决定是否注册 `export`。**这是结构差异，登记 PRD 19.2**：dsh 用「独立插件 + bundle 挂载」，fr 用「同 crate + 配置开关」。
- **`/export` 的前端触发面**：dsh 靠 client-local `command/executed` 事件（`ui-model-selection` 同款事件，`service.ts:397` `notifyExecuted`）。fr 的 `commands.execute` 是 unary 且应答已带 `commandId` + `result`，浏览器已知请求的 `line`——足以判定 `name === 'export' && result.kind === 'success'`。不新增事件面。
- **`/model` 的当前值来源 = 新增 `modelSelection` 投影（1:1 对位 dsh）**：dsh 有 `modelSelection` 会话投影（`model-selection-projection.ts`，key=`modelSelection`，stateVersion=2，view=`{lastUsed,next}`，`apply` 认 `model/selection` 与 `request/header`）。fr 原无 `model/selection` 词汇、`session.selectModel` 只改进程内 live 值——浏览器无法知道「当前是哪个」。本片按 1:1 补齐：`fr-wire` 加 `model/selection` 类型名；`fr-agent-loop` 新增 `model_selection` 组（fold + view 自持端点，owner 注册，沿 W5-e-2 判例不开 reentrancy 环）并声明该事件入词汇；`fr-web-api` 的 `selectModel` 成功后追加 `model/selection`（append 失败不撤销已生效的 live 选择，与 dsh 一致）。前端 `current = projected.next ?? catalog.default`，读不到即 `null`，popup 无 active 行——**绝不伪造当前模型**。
- **触发检测与菜单归约逐字移植**：`core/detect.ts`（66 行）与 `core/menu.ts`（169 行）是零 DOM 的纯函数，可逐字转写为 TS 并用 vitest 覆盖。URL 词边界规则（`/` 后接 `:` 且再前一字符非空白 = scheme 分隔符、`//` 的第二斜杠）必须保留：否则地址栏文本会弹出菜单。
- **输入面沿用 `<input>`，不换 contenteditable**：样本用 contenteditable（多行），fr W1-e-3 已定 `<input>`。触发检测只需要 caret 偏移，`selectionStart` 完全够用；多行草稿不在本片范围（既有差异，不扩大）。
- **菜单几何取样本，popup 几何也取样本**：`slashMenu`/`slashViewport`/`slashItem`/`slashItemIcon`/`slashItemName`/`slashItemAlias`/`slashItemDesc`/`slashSectionTitle` 与 `cmdSelect`/`cmdSearch`/`cmdRow`/`cmdBadge`/`cmdDetail`/`cmdCheck`/`cmdStatus` 两组类全部已存在于样本 `composer.css`（`web/src/styles/` 已逐字节移植）。17 份样本转写表不改一个字节；若需补充规则则落独立样式表。
- **`@` 菜单复用斜杠菜单的几何**：样本 `refMenu` 是 `class="slashMenu refMenu"`（同一个壳），且 dsh 的 reference source 声明 `showGroupTitle: false`（组标题不渲染，靠行内 `section` 分段）。
- **`@` 引用不做 chip 渲染**：dsh 的 `conversation.user.text.node` slot 会把手写引用渲染成 chip（`FileReference.tsx`）；fr 无 user-text 节点体系。本片只实现「插入 mention 文本」与「model 序列化是恒等」（dsh `codec: {clipboardText: ref => ref, serialize: ref => Promise.resolve(ref)}`），不实现 chip。登记 PRD 19.2。
- **两路 `@` 候选并行且互不阻断**：dsh `Promise.all` 里两路各自 `.then(result => result.ok ? result.value : [])`——一路失败降级为空数组，另一路照常出。这条必须保留：会话引用解析失败不该让文件补全消失。
- **候选与 host 同名即抛错**：dsh `service.ts:229-231` `throw new Error('ui-commands: contribution /X collides with a host command')`。不遮蔽、不静默丢弃。
- **`commands/change` 使目录缓存失效**：dsh `ctx.remote.$on('commands/change', () => this.directory.invalidateAll())`。fr 的该事件已在 web 转发白名单（`web/src/api/events.ts:52`）。

## 边界

### Allowed Changes
- crates/fr-commands/src/builtins/export.rs
- crates/fr-commands/src/builtins/mod.rs
- crates/fr-commands/src/plugin_shell.rs
- crates/fr-commands/src/builtins/tests_export.rs
- crates/fr-schema/src/registry.rs
- crates/fr-config/src/bundles/web/fr.patch.yml
- crates/fr-web-api/src/session.rs
- crates/fr-web-api/src/descriptors.rs
- crates/fr-wire/src/services.rs
- crates/fr/tests/web_components_contract.rs
- crates/fr/tests/web_entry.rs
- web/src/api/commands.ts
- web/src/api/references.ts
- web/src/api/model-directory.ts
- web/src/api/index.ts
- web/src/api/rpc.ts
- web/src/components/slash/**
- web/src/components/reference/**
- web/src/components/Composer.tsx
- web/src/components/SlashMenu.tsx
- web/src/components/ModelSelect.tsx
- web/src/components/ReferenceMenu.tsx
- web/src/components/index.ts
- web/src/App.tsx
- web/src/styles/composer-slash.css
- web/src/main.tsx
- web/tests/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w6b-slash-reference.spec.md

### Forbidden
- 不把 `/model` 实现成 host command（真源是 client contribution）
- 不在 TUI bundle 注册 `export`（默认关，仅 web 行置 true）
- 不在 `selectModel` 的 `model/selection` 追加失败时回滚已生效的 live 选择（dsh 警告并保留）
- 不伪造当前模型（读不到即 `null`，无 active 行）
- 不修改 17 份样本转写样式表的字节
- 不引入 jsdom 或任何 DOM 测试依赖
- 不把 `@` 引用做成 chip 渲染（无 user-text 节点体系）
- 不把 host 与 contribution 同名做成「shadow」（必须抛错）
- 不在 `@` 两路候选里让一路失败阻断另一路
- 不在当前模型读不到时伪造一个值
- 不把 `detectTrigger` 的 URL 词边界规则简化掉

## 完成条件

### Rule: trigger-detection — 触发检测

场景: 行首斜杠触发且为 leading
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 草稿为 "/go"，caret 在末尾
  当 detectTrigger 以 plain 档调用
  那么 返回 trigger "/"、query "go"、position "leading"

场景: 空白之后斜杠触发且为 inline
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 草稿为 "hello /pl"，caret 在末尾
  当 detectTrigger
  那么 返回 trigger "/"、query "pl"、position "inline"

场景: URL 的 scheme 分隔斜杠不触发
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 草稿为 "https://example.com/pa"，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: 双斜杠第二斜杠不触发
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 草稿为 "see //foo"，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: 单词内部斜杠不触发
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 草稿为 "a/b"，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: 引号 at 引用跨空白
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 草稿为 "see @\"my file.rs"，caret 在末尾
  当 detectTrigger
  那么 返回 trigger "@"、query "my file.rs"、quoted true

场景: 裸 at 引用取到空白
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 草稿为 "see @src/pl"，caret 在末尾
  当 detectTrigger
  那么 返回 trigger "@"、query "src/pl"、quoted false

场景: 邮箱中间 at 不触发
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 草稿为 "mail me@example.com"，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: frozen 档不触发任何菜单
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 guard 档为 frozen
  当 对 "/go" 与 "@src" 调用 detectTrigger
  那么 两次都返回 null

场景: claimed 档只压斜杠
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 guard 档为 claimed
  当 对 "/go" 与 "@src" 调用 detectTrigger
  那么 前者 null，后者返回 trigger "@"

### Rule: menu-reduction — 菜单归约

场景: hit 换代并保留既有候选项
  测试: the_slash_menu_reducer_carries_the_dsh_reduction_rules
  假设 菜单已开且有 2 个候选项，generation 为 1
  当 收到新 query 的 hit
  那么 generation 为 2、组状态转 pending、2 个候选项仍保留

场景: 过期代次的结算被丢弃
  测试: the_slash_menu_reducer_carries_the_dsh_reduction_rules
  假设 菜单的 generation 为 3
  当 收到 generation 2 的 source-settled
  那么 返回的状态引用与输入相同

场景: 全组就绪且为空时自动关闭
  测试: the_slash_menu_reducer_carries_the_dsh_reduction_rules
  假设 菜单开且只有一个 source 组，状态 pending
  当 该组结算为空数组
  那么 菜单关闭

场景: 结算后高亮落到首个就绪项
  测试: the_slash_menu_reducer_carries_the_dsh_reduction_rules
  假设 菜单开、两组的 items 都为空且 highlight 为 null
  当 第二组结算出 2 项
  那么 highlight 指向第二组第 0 项

场景: move 跨组循环
  测试: the_slash_menu_reducer_carries_the_dsh_reduction_rules
  假设 两组各 2 项，highlight 在第二组第 1 项
  当 move 方向 +1
  那么 highlight 为第一组第 0 项

场景: hover 只停就绪项
  测试: the_slash_menu_reducer_carries_the_dsh_reduction_rules
  假设 目标组状态为 pending
  当 hover 该组第 0 项
  那么 返回的状态引用与输入相同

场景: source-failed 静默移除该组
  测试: the_slash_menu_reducer_carries_the_dsh_reduction_rules
  假设 两组各有 1 项，第一组结算失败
  当 source-failed 命中第一组
  那么 只剩第二组，highlight 仍在第二组第 0 项

### Rule: slash-catalogue — 候选合成

场景: 空 query 按 add/commands 两段编排
  测试: the_slash_catalogue_carries_the_dsh_sections_and_collision
  假设 host 目录含 compact/export/feedback/goal/permission/plan，贡献项含 file 与 model
  当 以空 query 合成候选
  那么 名序为 file,goal,plan,feedback,compact,permission,model,export

场景: 前四项段名为添加、其后为指令
  测试: the_slash_catalogue_carries_the_dsh_sections_and_collision
  假设 同上一场景的目录
  当 合成候选
  那么 前四行 section 为「添加」，第 5 至第 8 行 section 为「指令」

场景: 贡献项与 host 同名抛错
  测试: the_slash_catalogue_carries_the_dsh_sections_and_collision
  假设 host 目录含 plan，贡献项也取 plan
  当 合成候选
  那么 抛错且消息含 "collides with a host command"

场景: 声明 hint 的行在内联位置不可见
  测试: the_slash_pick_paths_carry_the_dsh_three_columns
  假设 host 目录含一个声明 hint 的命令，query 非空
  当 以 position "inline" 合成
  那么 该行不在结果里

场景: 未列出的命令按目录序收尾
  测试: the_slash_catalogue_carries_the_dsh_sections_and_collision
  假设 host 目录含 add/commands 两段之外的 deploy 命令
  当 以空 query 合成
  那么 deploy 排在 export 之后且段名为「指令」

### Rule: slash-pick-paths — 三条选择路径

场景: 菜单拾取无参命令走 detached execute
  测试: the_slash_pick_paths_carry_the_dsh_three_columns
  假设 host 目录有 export（无 hint），draft 为 "/export"
  当 菜单拾取该行
  那么 发出 commands/execute 且 line 为 "/export"

场景: 带附件运行不接受附件的命令被拒
  测试: the_slash_pick_paths_carry_the_dsh_three_columns
  假设 draft 为 "/compact"，附件数为 2
  当 以 Enter 仲裁
  那么 抛出错误且消息含 "不接受附件"

场景: 带附件运行声明接受附件的命令
  测试: the_slash_pick_paths_carry_the_dsh_three_columns
  假设 draft 为 "/goal 目标"，命令声明 attachments，附件数为 1
  当 以 Enter 仲裁
  那么 返回 claim 且 token 为 "/goal "

场景: 空格不声称无 hint 的命令
  测试: the_slash_pick_paths_carry_the_dsh_three_columns
  假设 host 目录有 export（无 hint）
  当 对 leading token "/export" 做空格仲裁
  那么 返回 undefined

场景: 声称 token 用用户拼写而提交用目录名
  测试: the_slash_pick_paths_carry_the_dsh_three_columns
  假设 用户输入 "/计划 x" 且 plan 命令在目录中
  当 以 Enter 仲裁
  那么 claim 的 token 以 "/计划" 开头，提交行以 "/plan " 开头

### Rule: export-command — /export host 命令

场景: 无参导出答成功文本
  测试: an_empty_input_requests_the_download
  假设 export 命令已注册
  当 以 rawInput "" 执行
  那么 结果为 success 且文本为 "Session log download requested."

场景: 带参导出答错误文本
  测试: a_path_argument_is_refused
  假设 export 命令已注册
  当 以 rawInput " some/path" 执行
  那么 结果为 error 且文本为 "The Web /export command does not accept a path."

场景: 未置 web-commands 时不注册 export
  测试: credential_surface_tui_has_no_command
  假设 fr-commands 以默认配置装配
  当 读命令目录
  那么 名序为 goal,compact,feedback,permission,plan，不含 export

场景: 置 web-commands 时出现 export
  测试: the_web_surface_appends_the_export_command
  假设 fr-commands 以 web-commands=true 装配
  当 读命令目录
  那么 含 export 且位于 plan 之后

场景: web bundle 行置 web-commands
  测试: the_web_bundle_turns_the_web_commands_switch_on
  假设 读 web bundle 的 patch 文本
  当 定位 fr-commands 行
  那么 其 config 含 web-commands true

场景: 导出成功触发浏览器下载
  测试: the_web_components_contract_pins_the_export_wiring
  假设 commands/execute 答 success 且请求 line 为 "/export"
  当 前端处理该应答
  那么 调用 downloadSessionExport 一次

场景: 导出失败不触发下载
  测试: the_web_components_contract_pins_the_export_wiring
  假设 commands/execute 答 error
  当 前端处理该应答
  那么 不调用 downloadSessionExport

### Rule: at-candidates — @ 候选

场景: 文件与会话两路并行合成
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 fileReferences 答 2 个文件、sessionReferenceResolver 答 1 个会话
  当 合成 @ 候选
  那么 结果含 2 个文件行与 1 个会话行

场景: 目录行带尾斜杠与 drill
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 fileReferences 答 kind "directory" 的 "src"
  当 合成 @ 候选
  那么 该行 name 为 "src/"、icon 为 "folder"、drill 为 true

场景: 文件行描述是父目录
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 fileReferences 答 "crates/fr-web/src/lib.rs"
  当 合成 @ 候选且无面包屑头
  那么 该行 name 为 "lib.rs"、description 为 "crates/fr-web/src"

场景: 一路失败不阻断另一路
  测试: the_model_directory_reads_the_catalogue_and_selects
  假设 sessionReferenceResolver 答失败，fileReferences 答 1 个文件
  当 合成 @ 候选
  那么 仍有 1 个文件行且无会话行

场景: 子会话行排在普通会话之前
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 会话路答 1 个子会话与 1 个普通会话
  当 合成 @ 候选
  那么 子会话行在普通会话行之前

场景: 含空白路径用引号 mention
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 fileReferences 答 "my file.rs"
  当 合成 @ 候选
  那么 该行 value 里的 mention 为 "@\"my file.rs\""

场景: 含控制字符的路径不出行
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 fileReferences 答一个含控制字符的路径
  当 合成 @ 候选
  那么 该路径没有对应的行

### Rule: at-pick — @ 的 drill 与插入

场景: 目录 drill 保持菜单并加深文本
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 目录行 "src/" 被以 drill 动作拾取
  当 onPick 返回结果
  那么 结果为 text 且 continue 为 true，文本为目录 mention

场景: 目录 settle 插入目录引用
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 目录行 "src/" 被以 settle 动作拾取
  当 onPick
  那么 结果为 insert 且 appearance 为 "folder"

场景: 文件 settle 插入文件引用
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 文件行 "lib.rs" 被拾取
  当 onPick
  那么 结果为 insert 且 appearance 为 "file"

场景: 会话 settle 插入会话引用
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 会话行被拾取
  当 onPick
  那么 结果为 insert 且 appearance 为 "session"

场景: 面包屑只在 drill 后的含斜杠 query 给出
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 未 drill、query 为 "src/pl"
  当 读菜单头
  那么 不给面包屑

场景: drill 后的含斜杠 query 给出面包屑
  测试: the_reference_grammar_and_rows_carry_the_dsh_shapes
  假设 已 drill、query 为 "src/web/pl"
  当 读菜单头
  那么 面包屑为根 + "src" + "web"，末段标记为当前

### Rule: model-popup — /model popupSelect

场景: 打开时高亮停在当前模型
  测试: the_model_popup_shell_carries_the_dsh_popup_contract
  假设 目录有 2 组各 1 模型，当前值为第二组模型
  当 打开 popup
  那么 高亮落在该行

场景: 当前值缺失时高亮首行
  测试: the_model_directory_reads_the_catalogue_and_selects
  假设 目录有 2 组，当前值为 null
  当 打开 popup
  那么 高亮落在第 0 行

场景: 搜索只本地过滤
  测试: the_model_popup_shell_carries_the_dsh_popup_contract
  假设 已加载 3 个选项
  当 设置搜索词命中 1 个
  那么 可见行数为 1 且 catalog 请求次数不变

场景: 选中提交 selectModel
  测试: the_model_directory_reads_the_catalogue_and_selects
  假设 选中 provider "openai" model "gpt-x"
  当 接受
  那么 发出 session/selectModel 且带该 provider 与 model

场景: 选中失败在壳内展示并保留可重试
  测试: the_model_popup_shell_carries_the_dsh_popup_contract
  假设 selectModel 答 session/model-unavailable
  当 接受
  那么 壳状态为 error 且错误文本含该错误码，壳仍打开

场景: 只读子会话不提供 model 入口
  测试: the_slash_catalogue_carries_the_dsh_sections_and_collision
  假设 会话是寻址子会话
  当 合成斜杠候选
  那么 不含 model 行

场景: 失败 provider 列出但不可选
  测试: the_model_popup_shell_carries_the_dsh_popup_contract
  假设 目录 failures 含 1 条
  当 打开 popup
  那么 该失败行存在且不带 provider/model 选择语义

### Rule: current-model — 当前模型读取

场景: modelSelection 投影按 dsh fold 推进
  测试: the_model_selection_fold_and_view_agree
  假设 日志先有 model/selection 为 openai/gpt-x，再有 request/header 为 openai/gpt-x
  当 折 modelSelection 并读 view
  那么 lastUsed 为 openai/gpt-x，pending 被消化，next 为 openai/gpt-x

场景: 空投影视图是双 null 不伪造
  测试: an_empty_state_views_nulls
  假设 modelSelection 初始状态
  当 读 view
  那么 lastUsed 与 next 都为 null

### Rule: composer-wiring — 输入面接线

场景: 菜单与 popup 互斥
  测试: the_slash_surface_carries_the_sample_slash_menu_anchors
  假设 斜杠菜单已开
  当 打开 popup
  那么 斜杠菜单关闭

场景: 只读子会话抑制触发
  测试: the_slash_trigger_core_carries_the_dsh_word_boundary_rules
  假设 会话为只读子会话
  当 输入 "/" 或 "@"
  那么 不打开任何菜单

场景: 提交中不弹菜单
  测试: the_slash_surface_carries_the_sample_slash_menu_anchors
  假设 prompting 为 true
  当 输入 "/"
  那么 不打开菜单

场景: 命令执行后清空输入
  测试: the_slash_surface_carries_the_sample_slash_menu_anchors
  假设 draft 为 "/export"，命令执行成功
  当 处理应答
  那么 输入框文本为空

## 排除范围

- 多行草稿与 contenteditable 输入面
- `@` 引用的 chip 渲染与点击预览
- `skills.list` 与 `permissionPresets.catalog` 的菜单行
- composer 的模型具名座位（`conversation.input.model`）
- Playwright e2e
