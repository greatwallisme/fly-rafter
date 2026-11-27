spec: task
name: "M5 W6-d 设置页真数据面：describe 镜像 + 配置表单族 + 逐行设置节 + 外观本地偏好"
satisfies: [REQ-FR-WEB-W6D]
tags: [web, entry, settings, form, m5]
---
## 意图

M5 的设置页至今只是 75 行静态壳（`web/src/components/SettingsPage.tsx`：三张样本卡写死文案 + 插件清单卡座位），没有任何 describe 读取、表单或写入。后端端面全部已交付：`settings.describe/update/replace/mutate/openSettingsDocument`（`crates/fr-settings`，REQ-FR-WEB-SETTINGS）、`credentials.describe/set/unset` + `llm.listProviders/listConfigurableProviders/remoteDiscoverModels` + `agentPresets.*`（`crates/fr-web-api/src/config_batch.rs`，W3-b）。

本片按 dsh 十二个设置包逐源移植前端：describe 镜像、配置表单、分阶段表单模型、表单控件、设置壳与逐行设置节；并补一处后端对齐（写应答改为完整 `NamespaceView`）。

## 决策

- **节按 fr 装配行 id 自建，不映射 dsh 名**（2026-11-27 用户裁②）：`settings.describe` 的 ns 是装配行 id（`web-entry`/`llm-primary`/`agent-loop`/`shell`/`subagent`/`tools-builtin`），dsh 的 `general`/`models`/`bash-sandbox`/`web-search-deepseek` 在 fr 没有对位。节注册表以 fr 行 id 为键；每节的「编辑字段集」是前端常量（dsh `settingsNumberField('timeoutMs')` 同构），字段不存在时表单如实显示不可用。
- **外观落浏览器本地偏好，不写设置文档**（fr 无 theme 宿主行的如实处置）：dsh 的 `ui-theme` 是 Host 插件、经 `settings.describe` 暴露；fr 的 web bundle 没有 theme 行，样本页的深色开关本就是 `app.js:669` 的 DOM 属性切换。故 light/dark/system + 三字号 + 三字体族写 `localStorage` 并映射到 `body[data-ds-dark-theme]` 与三个 CSS 变量，不发任何 `settings.*` 请求。**结构差异，登记 PRD 19.2**。
- **写入如实提示重启生效**（2026-11-27 用户裁③ + PRD 19.2 条 48）：保存成功给 `role="status"` 一行「已保存，重启后生效」，不暗示热生效。
- **写应答对齐 dsh**（2026-11-27 用户裁决）：dsh 的 `settings.update/replace/mutate` 回完整 `SettingsNamespaceView`（`ns/autoGenerate/schema/value/base/user/applies/secrets/revision`），dsh 前端 `SettingsDescribeMirror.acceptView` 靠它折入镜像做 revision 围栏。fr 此前只回 `{value}`，缺 `revision` 与 secrets。本片把 `fr-settings` 的 `write_arm` 改为写后 `view_after_write` 重读并回 `to_value()`；无 fr-schema 声明的行答 `schema: null`（写面本就接受全部装配行），`describe` 的 absent 过滤不变。REQ-FR-WEB-SETTINGS-2 的分句随此修订。
- **镜像与表单逐源移植，不改语义**：`SettingsDescribeMirror` 的在途单读 + 单次 rerun + generation 失效、`ConfigFormController` 的 revision 围栏与 `pendingRevision`、`SettingsFormModel` 的「只 save 才写」与「override 判据是 user 层含键而非值比较」全部照搬。这些是 dsh 在真实并发与冲突下验证过的不变量，任何简化都会让「写成功但界面显示旧值」复活。
- **JSON Schema 驱动通用字段树**：fr-schema 的投影是 JSON Schema 2020-12（`anyOf`/`enum`/`minimum`/`maximum`/`default`/`description`），不是 dsh 的 schemastery 内部形（`{type:'union',list:[...]}`）。故 dsh `schema.ts` 的 `nodeAtPath`/`getPath` 语义保留，但节点遍历改写为读 JSON Schema；dsh `protocolChoices`/`reasoningLevelChoices` 从 schemastery 读的两处改为从 `anyOf`/`enum` 读。
- **模型节 join 三源，不重复行**：活路由（`llm.listProviders`）与声明目录（`llm.listConfigurableProviders`）按 provider id join，目录行优先（它带 `settingsNs`/`settingsPath`），只活在路由里的 provider 追加在后且无设置地址；排序把 `deepseek-account`/`deepseek-official` 提到最前（dsh `store.ts:joinProviderDirectory` 逐字）。优先级链为「声明目录 > 活路由追加」，同名两侧都在时取目录行的设置地址，不产生第二行。
- **API key 引用按目录 `settingsPath` 解析，未声明时派生**：dsh `store.ts:apiKeyEnvOf` 读 profile 的 `apiKeyEnv`；缺席时 dsh 页面按 `deriveKeyRef(provider)` = `<ROUTE>_API_KEY` 派生。fr 同形：目录行的 `settingsPath` 指向行内 profile，读不到 `api-key-env` 即用派生名。
- **不存在的行如实缺席**：`session-log-deepseek`（fr 无上传域，PRD 19.2 条 26 无 npm/远端载体）与 `ui-theme`（无宿主行）不渲染节；`PluginsSection` 的插件清单 tab 复用 W5-e-3 已交付的 `PluginInventoryCard`，不新增安装入口。`session-log-deepseek` 的 npm 载体面 [platform-specific] 在本平台不适用（fr 无包管理器安装通道）。
- **`openSettingsDocument` 只在 owner 显示**：dsh 依据 `ctx.remote.$host.isLoopback`（`ui-settings-general/src/client/index.ts:107`）；fr 依据 `__FR_REMOTE_ACCESS__.owner`。失败如实展示后端 `gateway/internal` 文案。
- **设置页是会话列里的视图，不是门户模态**：组件真源是样本页（`doc/appendix-web-sample/index.html:218-300` 的 `viewArea#viewSettings` + `pmPage` + `pageHead` 卡列），fr 的侧栏本来就是 `data-panel="settings"` 的中心视图切换。dsh 的 `SettingsRoot` 之所以是 portal 对话框，是因为 dsh 从侧栏底部触发器打开设置——两条入口形态不同。故本片按样本形状渲染（居中滚动页 + 横向节标签 + 卡列），节导航落为页内 `role="tablist"`。
- **候选失效事件用既有转发白名单**：`settings/document-updated`/`credentials/record-updated`/`credentials/reference-updated`/`llm/adapters-updated` 四条已在 `web/src/api/events.ts:52-58` 的 `LIVE_EMIT_EVENTS`，本片只消费，不改转发表。
- **样式落独立表**：样本页没有设置表单的 DOM 与 CSS（只有静态三卡），按 17 份样本表逐字节纪律，新增 `web/src/styles/settings.css`，**不改任一样本转写表**；该表的类名集合以 `settings-` 前缀隔离，避免与样本表既有类名冲突（`web/tests/sample-source.test.ts` 的逐字节钉测因此保持绿）。

## 边界

### Allowed Changes
- crates/fr-settings/src/document.rs
- crates/fr-settings/src/plugin_shell.rs
- crates/fr-settings/src/tests.rs
- crates/fr/tests/web_components_contract.rs
- web/src/api/settings.ts
- web/src/api/index.ts
- web/src/state/settings-mirror.ts
- web/src/state/config-form.ts
- web/src/state/index.ts
- web/src/components/settings/**
- web/src/components/SettingsPage.tsx
- web/src/components/index.ts
- web/src/components/theme.ts
- web/src/styles/settings.css
- web/src/App.tsx
- web/src/main.tsx
- web/tests/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w6d-settings-page.spec.md

### Forbidden
- 不得修改 17 份样本转写样式表的任何字节（`web/tests/sample-source.test.ts` 逐字节钉测即红）
- 不得给 `settings.*` 之外新增 wire 端点或转发事件
- 不得改动 `web/src/api/events.ts` 的 `LIVE_EMIT_EVENTS`/`DEAD_EVENTS` 表
- 不得让外观节调用任何 `settings.*` RPC
- 不得放宽 `settings/mutate` 的 revision 围栏或以值比较替代 user 层键存在判据
- 不得伪造 `session-log-deepseek`/`ui-theme` 命名空间

## 完成条件

### Rule: write-reply — 写应答对齐 dsh

场景: 写应答携带完整视图与秘密剥离
  测试:
    Package: fr-settings
    Filter: a_write_answers_the_full_namespace_view_with_the_bumped_revision
  层级: unit
  假设 web-entry 行有 fr-schema 声明
  当 写入 {port:3099, api-key:'sk-reply-secret'}
  那么 应答键序 ns/autoGenerate/schema/value/base/user/applies/secrets/revision；revision=1；值不含该字面量而 secrets 含 {path:['api-key'],set:true}；schema 是对象

场景: 无声明行的写应答答 schema null
  测试:
    Package: fr-settings
    Filter: a_write_reply_for_an_undeclared_row_reports_a_null_schema
  假设 assembly 含 settings 行（无 fr-schema 声明）
  当 写入 {note:'x'}
  那么 应答 schema=null 且 value.note='x'、revision=1；describe 仍不含该行

场景: describe 的 absent 过滤不变
  测试:
    Package: fr-settings
    Filter: the_web_bundle_snapshot_projects_every_row_in_composition_order
  层级: unit
  假设 web bundle 装配快照
  当 settings.describe
  那么 无声明行不进 namespaces，声明行按装配序全在

### Rule: describe-mirror — 镜像

场景: 镜像在途单读与一次重跑
  测试:
    Package: fr
    Filter: the_settings_mirror_folds_reads_and_write_answers
  假设 镜像 idle 无在途读
  当 连续 ensure 两次、随后在途期间两次 load
  那么 只发一次 describe；在途读结束后恰好再跑一次

场景: 写应答折入不发布部分文档
  测试:
    Package: fr
    Filter: the_settings_mirror_folds_reads_and_write_answers
  假设 镜像尚无 view / 已有 view
  当 acceptView 分别送达
  那么 无 view 时仍为 undefined 并标记在途重跑；有 view 时同名行替换其余保留

场景: 读失败保留既有视图
  测试:
    Package: fr
    Filter: the_settings_mirror_folds_reads_and_write_answers
  假设 镜像已 ready
  当 下一次读失败
  那么 view 不变、error 置为失败文案

### Rule: config-form — 配置表单

场景: 值非对象即不可用
  测试:
    Package: fr
    Filter: the_config_form_derives_only_object_sections
  假设 镜像行 value 是数组
  当 派生表单快照
  那么 status=unavailable

场景: revision 围栏取 pendingRevision
  测试:
    Package: fr
    Filter: the_config_form_fences_writes_with_the_latest_revision
  假设 写 A 在途又被写 B 超越
  当 A 先结算
  那么 A 不折入镜像而只记 pendingRevision；B 携带该 revision

场景: 冲突触发恢复读
  测试:
    Package: fr
    Filter: the_config_form_fences_writes_with_the_latest_revision
  假设 最新代写应答 settings/conflict
  当 结算
  那么 返回 false 且调一次镜像 load

### Rule: form-model — 分阶段表单

场景: 覆盖判据是用户层含键
  测试:
    Package: fr
    Filter: the_settings_form_model_stages_edits_and_plans_writes
  假设 user 层含 maxParallelToolCalls=10 且 base 同为 10
  当 读字段状态
  那么 overridden=true

场景: 草稿等于现值不产写
  测试:
    Package: fr
    Filter: the_settings_form_model_stages_edits_and_plans_writes
  假设 字段现值 10
  当 键入 10 后保存
  那么 不发出任何 op

场景: 空白草稿即清除且只对已覆盖字段产 unset
  测试:
    Package: fr
    Filter: the_settings_form_model_stages_edits_and_plans_writes
  层级: unit
  假设 用户层含 timeoutMs / 不含某字段
  当 清空并保存
  那么 已覆盖字段产 unset，未覆盖字段不产写

场景: 非法草稿阻塞保存
  测试:
    Package: fr
    Filter: the_settings_form_model_stages_edits_and_plans_writes
  假设 数字字段草稿为 'abc'
  当 保存
  那么 shell invalid=true 且不调用 mutate

场景: 重置回到组合层基值
  测试:
    Package: fr
    Filter: the_settings_form_model_stages_edits_and_plans_writes
  层级: unit
  假设 base.timeoutMs=120000 用户层 60000
  当 点重置并保存
  那么 草稿显示 120000 且产出 unset

### Rule: form-controls — 表单控件

场景: 不可用命名空间只渲染说明
  测试:
    Package: fr
    Filter: the_settings_form_frame_carries_the_dsh_gates
  假设 state.available=false
  当 渲染表单
  那么 只出 status 行，无控件无保存按钮

场景: 只读文档禁写
  测试:
    Package: fr
    Filter: the_settings_form_frame_carries_the_dsh_gates
  假设 state.writable=false 且有草稿
  当 渲染表单
  那么 出现只读提示且保存按钮 disabled

场景: 秘密字段不回显
  测试:
    Package: fr
    Filter: the_settings_form_frame_carries_the_dsh_gates
  假设 credentials.describe 答 configured=true
  当 渲染 API key 控件
  那么 type=password、初值空白、显示已配置

场景: 保存成功提示重启生效
  测试:
    Package: fr
    Filter: the_settings_form_frame_carries_the_dsh_gates
  假设 一次保存被接受
  当 结算
  那么 出现 role=status 的「已保存，重启生效」行，下次编辑清除

### Rule: sections — 逐行设置节

场景: web 服务节由行 schema 驱动
  测试:
    Package: fr
    Filter: the_settings_sections_are_built_from_fr_row_ids
  假设 节注册表以 web-entry 为键
  当 读该节的字段声明
  那么 字段来自 fr-schema 声明（非写死的 dsh 字段名），端口为数字、压缩为 enum

场景: 节注册表不伪造缺行
  测试:
    Package: fr
    Filter: the_settings_sections_are_built_from_fr_row_ids
  假设 注册表含 session-log/ui-theme 条目
  当 与 describe 的命名空间求交
  那么 两者都不渲染（fr 无对应行）

场景: 模型节 join 活路由与声明目录
  测试:
    Package: fr
    Filter: the_models_section_joins_the_provider_directory
  假设 listProviders 与 listConfigurableProviders 同答 deepseek-official
  当 join
  那么 只有一行且 active=true；只在路由里的 provider 追加在后且 settingsNs 为空

场景: API key 引用派生
  测试:
    Package: fr
    Filter: the_models_section_joins_the_provider_directory
  假设 profile 未声明 api-key-env
  当 计算凭据引用
  那么 为 <PROVIDER>_API_KEY（大写下划线化）

场景: JSON Schema 遍历取 anyOf 与 enum
  测试:
    Package: fr
    Filter: the_schema_field_tree_reads_the_json_schema_projection
  假设 字段投影是 {anyOf:[{type:'string',enum:[...]},{'$ref':'loaderExpression'}]}
  当 生成控件
  那么 取非 loaderExpression 分支，enum 出下拉，loaderExpression 不出现为选项

场景: 外观节不写设置文档
  测试:
    Package: fr
    Filter: the_appearance_section_stays_a_local_preference
  假设 用户切换主题并改字号
  当 观察调用
  那么 只写 localStorage 与 body 属性/CSS 变量，无 settings.* 调用

场景: 打开文档只在 owner
  测试:
    Package: fr
    Filter: the_settings_shell_gates_the_document_action_on_owner
  假设 __FR_REMOTE_ACCESS__.owner=false
  当 渲染设置头
  那么 无「打开设置文档」按钮

场景: 设置页是会话列视图而非模态
  测试:
    Package: fr
    Filter: the_settings_shell_gates_the_document_action_on_owner
  假设 打开设置
  当 渲染
  那么 输出 viewArea#viewSettings + pmPage + role=tablist 的节标签，且不创建 portal

场景: 失效事件触发重读
  测试:
    Package: fr
    Filter: the_settings_invalidations_refresh_the_mirror
  假设 镜像已 ready
  当 收到 settings/document-updated / credentials/*-updated / llm/adapters-updated
  那么 各触发一次镜像 load；事件名来自既有 LIVE_EMIT_EVENTS 白名单

### Rule: module-exports — 模块出口

场景: api 与 state 出口转出新设置面
  测试:
    Package: fr
    Filter: the_settings_modules_export_through_the_barrel_files
  假设 新增 api/settings.ts、state/settings-mirror.ts、state/config-form.ts
  当 读 api/index.ts 与 state/index.ts
  那么 两者都转出各自新模块的公开符号

场景: 组件出口转出设置面
  测试:
    Package: fr
    Filter: the_settings_modules_export_through_the_barrel_files
  假设 新增 components/settings/**
  当 读 components/index.ts
  那么 转出 SettingsRoot 与外观偏好入口

场景: 样式表以 settings 前缀隔离
  测试:
    Package: fr
    Filter: the_settings_modules_export_through_the_barrel_files
  假设 新增 web/src/styles/settings.css
  当 读该表
  那么 该表每条 CSS 规则均锚定 settings 前缀的类名（选择器文本本身即被测面），样本 17 份表字节未改
  <!-- lint-ack: bdd-implementation-detail-step — 该场景的被测对象就是样式表源码文本，无 UI 交互可绕开 -->

场景: 入口挂载设置壳与首帧外观
  测试:
    Package: fr
    Filter: the_settings_modules_export_through_the_barrel_files
  假设 main.tsx 引入新样式表
  当 读 main.tsx
  那么 导入 settings.css 且按既有顺序排在样本表之后

## Out of Scope

- dsh 的 `session-log-deepseek` 上传偏好（fr 无上传域，PRD 19.2 条 26）
- dsh 的 `ui-theme` Host 命名空间与 index 注入 boot 装配（fr 无 theme 宿主行）
- dsh 的 General 行族中依赖 fr 不存在宿主面的行（链接打开策略、性能用量、成绩单视图、开发者工具、版本更新）
- dsh 的 `account` 设置节（19.2 条 45 M2+ backlog）
- 设置写入的热生效（PRD 19.2 条 48 已裁重启生效）
