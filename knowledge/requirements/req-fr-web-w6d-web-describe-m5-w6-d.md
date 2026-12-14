---
kind: requirement
id: REQ-FR-WEB-W6D
title: "Web 设置页真数据面：describe 镜像 + 配置表单族 + 逐行设置节 + 外观本地偏好（M5 W6-d 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, settings, form, m5]
---

## Problem

M5 的设置页（`web/src/components/SettingsPage.tsx`）只是 75 行静态壳：三张样本卡（外观/模型/审批）写死文案，加一个插件清单卡座位，**没有任何 describe 读取、表单、写入**。后端端面却已全绿：`settings.describe/update/replace/mutate/openSettingsDocument`（`crates/fr-settings`，W3-a，REQ-FR-WEB-SETTINGS）、`credentials.describe/set/unset` + `llm.listProviders/listConfigurableProviders/remoteDiscoverModels` + `agentPresets.*`（`crates/fr-web-api/src/config_batch.rs`，W3-b）。缺口 100% 在前端。

dsh 的设置真面是十二个包：`ui-settings`（1061 行，describe 镜像 + 配置表单服务 + 节槽契约）、`ui-settings-general`（1286 行 + 418 CSS，壳与 General 行族）、`ui-settings-models`（4560 行 + 916 CSS，provider 卡/API key/模型列表/推理档/发现）、`ui-settings-agent-loop`（218）、`ui-settings-shell`（244）、`ui-settings-subagent`（955 + 189 CSS）、`ui-settings-web-search`（601 + 30 CSS）、`ui-settings-session-log`（164 + 20 CSS）、`ui-settings-plugins`（248 + 108 CSS）、`ui-settings-plugin-inventory`（740 + 488 CSS，fr 已在 W5-e-3 交付只读清单）、`ui-secret-mask`（878 + 62 CSS）、`ui-theme`（1368 + 1145 CSS），外加表单原语 `ui-primitives/src/settings-form/`（816 行 + 251 CSS）。

fr 的载体差异必须如实处置：`settings.describe` 的 ns 是**装配行 id**（`web-entry`/`llm-primary`/`agent-loop`/`shell`/`subagent`/`tools-builtin`/…），不是 dsh 的 profile entry id（`general`/`models`/`bash-sandbox`/`web-search-deepseek`/…）；fr 没有 `ui-theme` 宿主行，也没有 `session-log-deepseek` 行。

## Requirements

- [REQ-FR-WEB-W6D-1] describe 镜像 MUST（dsh `ui-settings/src/client/settings-mirror.ts` 逐源）：`SettingsDescribeMirror` 持 `{status: idle|loading|ready, view: {namespaces, writable, hasDocument}|undefined, error}`；`load()` 在途时只标记一次 rerun（`ensure()` 复用同一在途读，`status==='idle'` 才起读）；`generation` 单调，写应答折入（`acceptView`）使在途读失效；`acceptView` 在无 held view 时不发布部分文档，且有在途读时置 rerun；读失败时无 view 回 idle（下次 ensure 重试）、有 view 保留并只报 error。订阅者每次快照替换被通知。

- [REQ-FR-WEB-W6D-2] 配置表单 MUST（dsh `ui-settings/src/client/config-form.ts` 逐源）：`ConfigFormController` 从镜像派生一份快照 `{status: loading|ready|unavailable, value, base, user, revision, writable}`；`value` 为对象（非对象/数组判不可用）；`mutate(ops, expectedRevision?)` 串行排队（一个失败的订阅者不得截断后续），revision 取 `expectedRevision ?? pendingRevision ?? snapshot.revision`，成功后最新代折入镜像（`acceptView`），被更新代超越时只记录 `pendingRevision`；失败时最新代 `mirror.load()` 恢复；`set`/`unset` 是 `mutate` 的单字段包装；`dispose` 停止派生、停止排队、等在途结算。

- [REQ-FR-WEB-W6D-3] 分阶段表单 MUST（dsh `ui-primitives/src/settings-form/form-model.ts` 逐源）：`SettingsFormModel` 暂存草稿、**只 save 才写**；`field(field)` 答 `{text, overridden, invalid}`——无草稿时 `text=spec.format(sectionValue)`、`overridden=user 层含该键（Object.hasOwn，不是值比较）`、`invalid=false`；有草稿时 `overridden=(write.kind==='set')`、`invalid=(write===undefined)`；`resetField` 暂存 `clear:true` 并把 `baseValue` 格式化后显示；`plan()` 逐字段产 op——`clear` 只在 `stored(field)` 时产 `unset`，草稿等于当前格式化值时不产 op，空白数字草稿=clear；`shell()` 答六态 `{available, writable, dirty, invalid, saving, failed}`；`save()` 在 `invalid`/`saving`/不可写时直接返回，成功后清草稿，失败保留草稿。

- [REQ-FR-WEB-W6D-4] 表单控件 MUST（dsh `fields.tsx` + `SettingsForm.tsx` 逐源）：`SettingsValueField` 渲染 label、覆盖徽标（`overridden`）、重置按钮、hint/invalid 消息（`aria-describedby`）、可选 help 折叠区（`aria-expanded`/`aria-controls`）、`numeric` 只提示键盘不约束草稿、`disabled` 统一关断；`SettingsSecretField` 是 `type=password` + `autocomplete=new-password`，只报「已配置/未配置」状态，空白草稿不写；`SettingsForm` 在命名空间不可用时只渲一行说明，加只读提示条、失败提示条与保存按钮（`disabled = !dirty || invalid || saving`）。

- [REQ-FR-WEB-W6D-5] 写后重启生效提示 MUST（PRD 19.2 条 48 + 2026-11-27 用户裁③）：保存成功后在表单内以 `role="status"` 给出一行「已保存，重启后生效」提示；**不得**暗示或伪造热生效；该提示随下一次编辑或保存清除。

- [REQ-FR-WEB-W6D-6] 设置节 MUST（2026-11-27 用户裁②：按 fr 装配行 id 自建节，不映射 dsh 名）：
  - `WebServiceSection`：`web-entry` 行的全部声明字段（host/port/tls.cert-file/tls.key-file/compression/compression-level/compression-threshold-bytes/open-browser/print-url/public-url/surface-context），字段由行 schema 驱动（JSON Schema 遍历：`anyOf` 取非 loaderExpression 分支、`enum` 出下拉、`minimum`/`maximum` 出数字边界、`default`/`description` 出提示）。
  - `ModelsSection`：`llm-primary`/`llm-openai`/`llm-anthropic` 三行；provider 目录 = `llm.listProviders`（活路由）join `llm.listConfigurableProviders`（声明目录）；每个 provider 的 API key 走 `credentials.describe/set/unset`，ref 为目录行的 `settingsPath` 所指 `api-key-env`，未声明时按 `<ROUTE>_API_KEY` 派生；模型列表与推理档源自行 schema，模型发现走 `llm.remoteDiscoverModels`。
  - `AgentLoopSection`：`agent-loop` 的 `max-parallel-tool-calls`（数字字段）。
  - `ShellSection`：`shell` 的 `timeout-ms` 与 `bash-local.max-output-bytes`（dsh 两执行器合一，字段以 fr 行 schema 为准）。
  - `SubagentSection`：`subagent` 的 `max-depth`（≥0）/`max-active-subagents`（≥1）/`model-selection.*`。
  - `WebSearchSection`：`tools-builtin` 的 `web.search-provider`/`web.fetch-provider`/`web-deepseek-api.*`/`web-search-*` 字段（fr 三组并入一行，nested 前缀保留）。
  - `ApprovalSection`/`SandboxSection`/`CompactionSection`：`approval-policy`/`sandbox`/`compaction` 行，schema 驱动。
  - `PluginsSection`：tabs——「插件清单」tab 复用已交付的 `PluginInventoryCard`（W5-e-3），各配置页 tab 复用上述节。
  - **不存在**的行如实不渲染该节（`session-log-deepseek` 无 fr 对位、`ui-theme` 无宿主行）；不伪造命名空间。

- [REQ-FR-WEB-W6D-7] 外观本地偏好 MUST（fr 无 theme 宿主行的如实处置，PRD 19.2 登记）：`AppearanceSection` 提供三个偏好（light/dark/system）+ 三个字号 + 三个字体族；写入 `localStorage`（键 `fr-theme-preference`/`fr-font-size-*`/`fr-font-family-*`），生效为 `document.body[data-ds-dark-theme]` 属性与 `--dsh-content-font-size`/`--dsh-code-font-size`/`--dsh-terminal-font-size` 变量；首帧由 `theme.ts` 的 boot 装配应用（与样本页 `app.js` 的深色开关同语义）；不写 settings 文档、不调 `settings.*`。

- [REQ-FR-WEB-W6D-8] 设置壳 MUST（dsh `ui-settings-general/src/client/SettingsRoot.tsx` 对位）：左侧节导航（按 `order` 排序，`aria-current` 标当前）、右侧内容列、关闭按钮、Escape/遮罩点击关闭、焦点入面板；节列表由本片的节注册表投影；`openSettingsDocument` 只在 owner principal 显示（读 `__FR_REMOTE_ACCESS__.owner`），失败如实展示后端 `gateway/internal` 文案。

- [REQ-FR-WEB-W6D-9] 失效刷新 MUST：订阅 `settings/document-updated`、`credentials/record-updated`、`credentials/reference-updated`、`llm/adapters-updated` 四条已转发的 live 事件，收到即调镜像 `load()`（且 Models 页只在已加载后才刷新，未打开的页不后台取数）；连接重建同样刷新。

## Scenarios

Rule: REQ-FR-WEB-W6D-1 — describe 镜像

场景: 首次 ensure 起一次读
  假设 镜像 status=idle 且无在途读
  当 调用 ensure 两次
  那么 只发出一次 settings/describe，两次 ensure 复用同一在途结算

场景: 在途失效只排一次重跑
  假设 一次读在途
  当 连续两次 load
  那么 在途读结束后恰好再跑一次，不并发第二次读

场景: 写应答折入
  假设 镜像已 held 一份 view（两行）
  当 acceptView 带来同名行（新 revision）
  那么 该行被替换、其余行保留；无在途读被标记

场景: 无 held view 的折入不发布部分文档
  假设 镜像尚未 hold 任何 view
  当 acceptView 带来一行
  那么 view 仍为 undefined，且若当时有在途读则标记重跑

场景: 读失败保留既有视图
  假设 镜像已 hold 一份 view
  当 下一次读失败
  那么 status 保持 ready、view 不变、error 置为该失败文案

Rule: REQ-FR-WEB-W6D-2 — 配置表单

场景: 值非对象即不可用
  假设 镜像行 value 是数组或 null
  当 派生该行的表单快照
  那么 status=unavailable，不发布 value

场景: 串行排队保留顺序
  假设 连续两次 mutate
  当 第一次未结算
  那么 第二次在第一次结算后才发出，且携带第一次的 revision

场景: 冲突触发恢复读
  假设 mutate 应答 settings/conflict
  当 该写为最新代
  那么 返回 false 且发出一次镜像 load

场景: 被超越的写只记 revision
  假设 写 A 在途时又发出写 B
  当 A 先结算
  那么 A 的结果不折入镜像，只把其 revision 记为 pendingRevision 供 B 取用

Rule: REQ-FR-WEB-W6D-3 — 分阶段表单

场景: 覆盖判据是用户层含键
  假设 user 层含 maxParallelToolCalls=10 且 base 也是 10
  当 读该字段状态
  那么 overridden=true（值相等仍是覆盖）

场景: 草稿等于现值不产写
  假设 字段现值为 10
  当 键入 10 后保存
  那么 不发出任何 op

场景: 空白数字草稿即清除
  假设 用户层含 timeoutMs
  当 清空该字段并保存
  那么 产出一个 unset op

场景: 非法草稿阻塞保存
  假设 数字字段草稿为 "abc"
  当 保存
  那么 shell invalid=true 且不发出任何 mutate

场景: 重置回到组合层基值
  假设 base.timeoutMs=120000 且用户层覆盖为 60000
  当 点重置
  那么 草稿显示 120000 且保存产出 unset

Rule: REQ-FR-WEB-W6D-4 — 表单控件

场景: 不可用命名空间只渲染一行说明
  假设 表单 state.available=false
  当 渲染 SettingsForm
  那么 只出 status 行，不出控件与保存按钮

场景: 只读文档禁写
  假设 state.writable=false 且已有草稿
  当 渲染表单
  那么 显示只读提示且保存按钮 disabled

场景: 秘密字段不回显
  假设 credentials.describe 答 configured=true
  当 渲染 API key 控件
  那么 type=password、初值空白、显示「已配置」；空白草稿不产出写

Rule: REQ-FR-WEB-W6D-5 — 重启生效提示

场景: 保存成功给出重启提示
  假设 一次保存被 Host 接受
  当 保存结算
  那么 表单内出现 role=status 的「已保存，重启后生效」行

场景: 再次编辑清除提示
  假设 重启提示正在显示
  当 用户再次编辑任一字段
  那么 提示消失

Rule: REQ-FR-WEB-W6D-6 — 设置节

场景: web 服务节由行 schema 驱动
  假设 web-entry 行 schema 声明 11 个字段
  当 渲染 WebServiceSection
  那么 渲染 11 个控件；port 是数字（0..65535）；compression 是 enum（none/gzip）

场景: 模型节 join 三个来源
  假设 listProviders 答 deepseek-official，listConfigurableProviders 答同一 provider
  当 渲染 ModelsSection
  那么 该 provider 只出现一行且标为 active，不重复

场景: 模型节派生 API key 引用
  假设 目录行未在 settingsPath 指向处声明 api-key-env
  当 计算该 provider 的凭据引用
  那么 引用为 <PROVIDER>_API_KEY（大写、非字母数字折下划线）

场景: 无宿主行不渲染该节
  假设 设置节注册表含 session-log 条目但 describe 无对应命名空间
  当 渲染导航
  那么 该节不出现（明示空白，不伪造）

场景: 插件节复用只读清单
  假设 describe 含 plugin-inventory 行
  当 打开插件 tab
  那么 渲染既有 PluginInventoryCard 的真实快照（不新增安装入口）

Rule: REQ-FR-WEB-W6D-7 — 外观本地偏好

场景: 偏好落 localStorage
  假设 localStorage 无主题键
  当 选择深色
  那么 localStorage 写入 dark 且 body 带上 data-ds-dark-theme

场景: 外观不写设置文档
  假设 用户切换主题并改字号
  当 观察网络
  那么 不发出任何 settings.* 请求

场景: system 偏好跟随媒体查询
  假设 偏好为 system 且系统为深色
  当 应用 boot 装配
  那么 body 带 data-ds-dark-theme 且 aria/pressed 状态按 system 选中

Rule: REQ-FR-WEB-W6D-8 — 设置壳

场景: 节导航排序与选中
  假设 注册了 order 10/15/20 三个节
  当 打开设置
  那么 导航按 10/15/20 排序，首个节为当前节且带 aria-current

场景: Escape 关闭设置
  假设 设置面板打开
  当 按 Escape
  那么 面板关闭且焦点回到触发器

场景: 打开文档只在 owner 显示
  假设 __FR_REMOTE_ACCESS__.owner=false
  当 渲染设置头
  那么 不出现「打开设置文档」按钮

场景: 打开文档失败如实展示
  假设 openSettingsDocument 答 gateway/internal
  当 点击该按钮
  那么 展示后端文案，不宣称成功

Rule: REQ-FR-WEB-W6D-9 — 失效刷新

场景: document-updated 触发重读
  假设 镜像已 ready
  当 收到 settings/document-updated
  那么 发出一次 settings/describe

场景: 未打开的模型页不后台取数
  假设 模型页从未加载过（status=idle）
  当 收到 llm/adapters-updated
  那么 不发出模型目录读

## Dependencies

- REQ-FR-WEB-SETTINGS
- REQ-FR-WEB-CREDENTIALS
- REQ-FR-WEB-LLM
- REQ-FR-WEB-AGENT-PRESETS
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB-FRONTEND
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#8.4（settings / credentials / llm / agentPresets）、#11.3（settings/credentials/llm 端点行）、#13 第 5 条（settings 面验收）
- dsh 检出 687f282e: packages/client/ui-settings/src/client/{index.ts,settings-mirror.ts,config-form.ts,schema.ts,config-form-types.ts,contract/slots.ts}、ui-settings-general/src/client/{SettingsRoot.tsx,GeneralSection.tsx,index.ts,shell-contract.ts}、ui-settings-models/src/client/{store.ts,operations.ts,schema-operations.ts,ModelsSection.tsx,ProviderEditor.tsx,ModelListEditor.tsx,ModelRow.tsx,DeepSeekModelsEditor.tsx,CustomProviderCard.tsx,ModelReasoningEfforts.tsx,ApiKeyInput.tsx,apiKey.ts,EditorFooter.tsx,ModelInputTypes.tsx,WelcomeNotice.tsx,welcome-store.ts,DeepSeekOnboardingDialog.tsx,slot-contract.ts}、ui-settings-agent-loop/src/client/*、ui-settings-shell/src/client/*、ui-settings-subagent/src/client/*、ui-settings-web-search/src/client/*、ui-settings-session-log/src/client/*、ui-settings-plugins/src/client/*、ui-settings-plugin-inventory/src/client/*、ui-theme/src/{index.ts,theme-settings.ts,boot-theme.ts,client/{index.ts,AppearanceRow.tsx,settings-store.ts,FontSizeRow.tsx,FontFamilyRow.tsx,FontSettingsGroup.tsx}}、ui-primitives/src/settings-form/{form-model.ts,SettingsForm.tsx,fields.tsx}、api/settings-controller/src/index.ts
- fr 承载：crates/fr-settings/src/{document.rs,plugin_shell.rs,tests.rs}、crates/fr-web-api/src/{settings.rs,config_batch.rs,descriptors.rs}、crates/fr-wire/src/services.rs（settings/credentials/llm/agent_presets 模块）、web/src/components/{SettingsPage.tsx,PluginInventoryCard.tsx}、web/src/api/{plugins.ts,events.ts,rpc.ts}、web/src/styles/{theme.css,tokens.css}
- 2026-11-27 用户三裁：全量十二包逐源移植；节 id 按 fr 装配行 id 自建；写入如实提示重启生效
- 2026-11-27 用户裁：修 fr-settings 写应答为完整 NamespaceView（对齐 dsh）
- REQ-FR-WEB-SETTINGS-2 的应答分句随该裁决修订
- confidence: high（describe/credentials/llm/agentPresets 端面全绿并有生命周期证据；缺口在表单与节渲染）
