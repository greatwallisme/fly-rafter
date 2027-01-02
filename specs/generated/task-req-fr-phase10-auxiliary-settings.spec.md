spec: task
name: "Phase 10 切片 2b（auxiliary-model）：任务元数据、catalog 辅助字段与设置页挂接"
tags: [requirements, web, settings, auxiliary, phase10]
satisfies: [REQ-FR-WEB]
---

## Intent

完成 dsh 0.4.0-rc.1 `auxiliary-model` 的 Web 设置面：`fr-auxiliary-model` 的 `list` 返回完整 `AuxiliarySlotDescriptor`（`settingsNs`/`notice`/`id`/`label`/`defaultModel`/`defaultEffort`），声明或释放任务时发射 `auxiliary-model/changed`，并暴露 `previewAutomatic`；`models/catalog` 携带 `auxiliarySlots` 与 `auxiliaryAutomatic`；`auxiliary-model/changed` 进入转发白名单；Models 设置页渲染辅助模型共享默认行（模型与推理等级选择），Plugins 页面为内建任务（`rowId` 缺席，如 `session-title`）提供任务模型设置页。不引入账号模型初始化、OAuth 或 Translation/Timeline 任务消费者。

## Decisions

- `fr-auxiliary-model` MUST：`TaskDescriptor` 携带可选 `label`（字符串或非空本地化映射）与 `notice`（`history`/`fullAccess`/`sessionLog`），并参与声明冲突比较；`list` 按 dsh 字段输出 `settingsNs`、可选 `notice`、`id`、可选 `label`、`defaultModel`、`defaultEffort`。
- `fr-auxiliary-model` MUST：`register_task` 在任务 id 首次声明时、`release_owner` 在活动声明列表实际变化时经 `HostLink.emit` 发射 `auxiliary-model/changed`（空对象负载）；重复同元数据声明与空释放保持静默；发射失败写 stderr 不影响服务回复。
- `fr-auxiliary-model` MUST：新增 `METHOD_PREVIEW_AUTOMATIC = 7`，请求 `{catalog: {provider: [modelId...] | null}}`，按配置候选顺序返回 `{automatic: {provider, model} | "primary" | null}`：缺失 provider 继续下一候选，`null` 列表立即返回 `null`（阻塞），命中返回对应路由，全部落空返回 `"primary"`；非法 catalog 形状拒绝。
- `fr-session-title-first-prompt-llm` MUST：注册任务时携带 dsh `bindSessionTitleModel` 元数据（`notice: "sessionLog"` 与八语言 `label`）。
- `fr-web-api` MUST：`models/catalog` 在 `auxiliaryModel` 可用时附加 `auxiliarySlots`（`list` 的 `tasks`）与 `auxiliaryAutomatic`（`previewAutomatic` 传入由已列举 provider 构成的 map；列举失败的 provider 以 `null` 进入 map）；服务不可用时省略两字段；provider 列举失败仍为 `gateway/internal`。
- `fr-wire` MUST：转发白名单增加 `auxiliary-model/changed`（`Emit`、global、`Live`），web 前端事件表与订阅路由同步（32 行、16 条可转发 emit）。
- Web 客户端 MUST：`ModelCatalogValue` 携带 `auxiliarySlots?`/`auxiliaryAutomatic?` 与 `readModelCatalog`/`resolveLocalizedText`；`ModelsSettingsStore` 在 `auxiliary-model` 命名空间存在时读取 catalog，派生 `auxiliary` 状态（catalog 失败记录 `{error}`，无 slots 省略），提供 `slotLabel` 与 `reloadAuxiliary`；Models 页面渲染共享默认行，Plugins 页面对内建任务渲染 `AuxiliaryModels` 任务页；写操作走 `settings.mutate` 修订校验并刷新 store。
- Web 设置页 MUST：失效订阅包含 `auxiliary-model/changed`（转发路由使订阅可用）。
- 已知偏差（记录）：Phase 10.4 起 `autoGenerate` 不再恒为 true：fr-schema registry 的 `auto_generate(plugin)` 对 `fr-auxiliary-model`/`fr-auxiliary-model-slot` 报 `false`（对齐 dsh `settings.configure({auto:false})` 的自定义页语义，见 `task-req-fr-phase10-4-runtime-config.spec.md`）；`auxiliary-model` 首次渲染/重载仍按 fr 现有 store 流程读取 catalog。

## Boundaries

### Allowed Changes
- crates/fr-auxiliary-model/src/core.rs
- crates/fr-auxiliary-model/src/core/tests.rs
- crates/fr-auxiliary-model/src/plugin_shell.rs
- crates/fr-auxiliary-model/src/plugin_shell/tests.rs
- crates/fr-session-title-first-prompt-llm/src/plugin_shell.rs
- crates/fr-wire/src/services/misc.rs
- crates/fr-wire/src/services/tests.rs
- crates/fr-web-gateway/src/plugin_shell/tests.rs
- crates/fr-web-api/src/models.rs
- crates/fr-web-api/src/models/tests.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr/tests/web_components_contract.rs
- crates/fr/tests/web_components_phase10.rs
- crates/fr/tests/web_entry.rs
- web/src/api/model-directory.ts
- web/src/api/events.ts
- web/src/components/settings/models/AuxiliaryModels.tsx
- web/src/components/settings/models/ModelsSection.tsx
- web/src/components/settings/models/ModelsSection.module.css
- web/src/components/settings/models/locales.ts
- web/src/components/settings/models/store.ts
- web/src/components/settings/SettingsPage.tsx
- web/src/components/plugins/PluginsMainPanel.tsx
- web/tests/components/models-settings.test.ts
- web/tests/components/components.test.ts
- web/tests/components/plan-goal.test.ts
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase10-auxiliary-settings.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 mcpManager/terminal/SDK/ACP/CLI 等其他 2b/后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: 任务元数据、列表与声明变化通知
  Test:
    Package: fr-auxiliary-model
    Filter: dispatch_lists_descriptors_and_emits_changed_on_declaration_edges
  假设 假 vtable 记录 emit 且 caller activation 为 7
  当 首次注册带 label/notice 的 session-title 任务、重复注册、读取 list、预览 Automatic、释放 owner
  那么 仅首次注册与有效释放各发射一次 auxiliary-model/changed；list 输出完整描述符；预览返回首个候选路由

Scenario: 元数据校验与冲突比较
  Test:
    Package: fr-auxiliary-model
    Filter: declaration_metadata_round_trips_and_participates_in_conflict_checks
  假设 同一任务以不同 notice 再次声明且 label 为空/含空翻译
  当 注册与解析
  那么 冲突返回 AUXILIARY_TASK_CONFLICT，非法 label 被拒绝，合法本地化 label 往返一致

Scenario: Automatic 预览的候选遍历与阻塞语义
  Test:
    Package: fr-auxiliary-model
    Filter: automatic_preview_walks_candidates_and_reports_blocked_lookups
  假设 候选 provider 的列表分别为空/命中、null、缺失或未命中
  当 preview_automatic 执行
  那么 命中返回路由，null 立即阻塞，缺失或未命中继续并最终返回 primary

Scenario: models/catalog 附加辅助任务与自动预览
  Test:
    Package: fr-web-api
    Filter: model_catalog_projects_auxiliary_slots_and_the_automatic_preview
  假设 auxiliaryModel 服务返回任务列表与自动预览，provider 列表含成功与失败项
  当 models/catalog 执行
  那么 附带的 auxiliarySlots 与 auxiliaryAutomatic 正确，preview 请求的 catalog 含各 provider 的模型 id 或 null

Scenario: auxiliaryModel 不可用时省略辅助字段
  Test:
    Package: fr-web-api
    Filter: model_catalog_omits_auxiliary_fields_when_the_service_is_unavailable
  假设 auxiliaryModel 调用失败
  当 models/catalog 执行
  那么 响应不含 auxiliarySlots 与 auxiliaryAutomatic

Scenario: 转发白名单包含 auxiliary-model/changed
  Test:
    Package: fr-wire
    Filter: the_forwarded_event_whitelist_matches_the_dsh_source
  假设 检查 32 行白名单与 16 条可转发 emit
  当 比对事件名、模式与资源声明
  那么 auxiliary-model/changed 为 global Emit 且计入可转发行

Scenario: Web 辅助模型设置面接线
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_auxiliary_model_settings_face
  假设 读取 model-directory/store/AuxiliaryModels/ModelsSection/SettingsPage/PluginsMainPanel/events 源码
  当 检查辅助类型、catalog 读取、共享默认行、任务页、失效订阅与事件登记
  那么 各接线存在且一致
