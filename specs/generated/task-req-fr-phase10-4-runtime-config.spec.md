spec: task
name: "Phase 10.4：运行期配置 / 热生效与实验开关"
tags: [requirements, web, settings, runtime-config, worktree, mcp, phase10]
satisfies: [REQ-FR-MCP, REQ-FR-WEB, REQ-FR-WEB-WORKSPACE]
---

## Intent

清零 Phase 10 的运行期配置偏差：auxiliary-model 行向设置面报 `autoGenerate:false`（dsh `settings.configure({auto:false})` 自定义页语义）；写入成功后在插件主行额外发射 fr 内部 `settings/applied` 事件携带新合成配置；`fr-worktree` 的 `retain-on-archive` 与 `fr-mcp-manager` 的 `servers` 随事件实时生效（无需重启）；宿主新增运行期装配 reconcile 桥（`fr/assembly/reconcile` waterfall），pluginManager / `plugin_manager` 工具的启用/停用写入成功后热重编译并 reconcile 活树（应用成功回 `application: "applied"`），并在 Web Plugins 页提供「实验功能」开关热启用/停用随包禁用的 `session-auto-resume`。

## Decisions

- `fr-schema` MUST 提供 `auto_generate(plugin) -> bool`：`fr-auxiliary-model`/`fr-auxiliary-model-slot` 为 `false`，其余第一方插件为 `true`；`fr-settings` 的 `NamespaceView` 携带该位并投影为 `autoGenerate`（键序不变）。
- `fr-settings` 写入成功且目标 `ns` 是其插件名的主行（`compile_to_loader_doc` 取的首个同名行）时，除 `settings/document-updated` 外 MUST 发射 `settings/applied`（载荷 `{ns, name, value}`，`fr-wire::services::settings::EVENT_APPLIED`；fr 内部事件，不进入转发白名单）。
- `fr-worktree` MUST 在 descriptor listen 表登记 `settings/applied`（id 3）；`name=fr-worktree` 的更新经 `Config::parse` 校验后仅热更新 `retain-on-archive` 原子开关（非法更新记 stderr 保留旧值）；归档清理在事件到达后的下一次尝试读取新值。
- `fr-mcp-manager` MUST 在 descriptor listen 表登记 `settings/applied`（id 3）；事件只把最新配置投递到插件自有 reconcile 工作线程（不阻塞事件处理器）；工作线程按 dsh `entriesChanged`/`reconcileOnce`：未变配置条目保留连接；变更/移除条目 dispose 旧连接（清理失败保留并阻塞替换至 Host 重启）；新增/变更条目 mount；禁用条目发布 disabled 状态；插件注册条目不受影响；配置名与注册名冲突记 stderr；teardown 先停并 join 工作线程。
- 宿主 MUST 在 boot 末安装 in-process `fr-reconcile-bridge` 插件监听 waterfall `fr/assembly/reconcile`（`fr-wire::services::ASSEMBLY_RECONCILE_EVENT`），在共享 `Arc<tokio::sync::Mutex<Reconciler>>` 上按 patch 文件重编译（与 boot 同一 `compile_stage` + 必需行审计 + 必需槽位存在性守卫）并 `replace`/`apply` 活树，等待 inserted/updated 行有界（10s）Active；失败回错误文本并保留已成功部分；shutdown 先 dispose 桥再 retire 树。
- `fr-plugin-inventory` 的 `pluginManager.setPluginEnabled` 与 `fr-tools-builtin` 的 `plugin_manager set_plugin` MUST：支持 bundle 层已声明但 patch 尚未点名的行（模块名从内置 bundle 层解析）；写入成功后经插件自有线程 dispatch waterfall `fr/assembly/reconcile`；宿主成功答 `application:"applied"` 并移除 `restartReason`/`nextStep`（无变化的成功写也答 applied），失败答 `application:"failed"` + `operation-error`；写入后生效启用态与请求不符（home 层覆盖）答 `application:"overridden"`（不调用 reconcile，`nextStep` 为 dsh 逐字覆盖提示）；无 host link（单元测试）保持 `restart-required`/`no-hmr` 形状。
- Web Plugins 页 MUST 渲染「实验功能」区列出 `session-auto-resume`（会话自动恢复），读取 `pluginInventory/list` 的行启用态，点击经 `pluginManager/setPluginEnabled` RPC 切换并展示即时生效/`nextStep` 结果；设置表单保存提示改为中性「已保存」。

## Boundaries

### Allowed Changes
- crates/fr-schema/src/lib.rs, crates/fr-schema/src/registry.rs, crates/fr-schema/src/registry/tests.rs
- crates/fr-wire/src/services.rs, crates/fr-wire/src/services/web.rs
- crates/fr-settings/src/document.rs, crates/fr-settings/src/plugin_shell.rs, crates/fr-settings/src/tests.rs
- crates/fr-worktree/src/archive_host.rs, crates/fr-worktree/src/archive_tests.rs, crates/fr-worktree/src/plugin_shell.rs, crates/fr-worktree/src/service.rs
- crates/fr-mcp-core/src/config.rs
- crates/fr-mcp-manager/src/config.rs, crates/fr-mcp-manager/src/plugin_shell.rs, crates/fr-mcp-manager/src/plugin_shell/tests.rs
- crates/fr-plugin-inventory/src/engine.rs, crates/fr-plugin-inventory/src/plugin_shell.rs
- crates/fr-tools-builtin/src/lib.rs, crates/fr-tools-builtin/src/plugin_manager_live.rs, crates/fr-tools-builtin/src/plugin_manager_live_tests.rs, crates/fr-tools-builtin/src/plugin_manager_tools.rs, crates/fr-tools-builtin/src/service.rs
- crates/fr/src/assembly.rs, crates/fr/src/lib.rs, crates/fr/src/reconcile_bridge.rs
- crates/fr/tests/host_boot.rs, crates/fr/tests/runtime_config_e2e.rs, crates/fr/tests/web_components_phase10.rs, crates/fr/tests/web_components_contract.rs
- web/src/api/plugins.ts, web/src/components/plugins/PluginsMainPanel.tsx, web/src/components/settings/SettingsForm.tsx
- web/tests/api/plugins.test.ts, web/tests/components/shell-surfaces.test.ts, web/tests/components/settings.test.ts
- crates/*/AGENTS.md, web/AGENTS.md, doc/size-baseline.json
- specs/generated/task-req-fr-phase10-4-runtime-config.spec.md, specs/generated/task-req-fr-phase10-auxiliary-settings.spec.md, specs/generated/task-req-fr-phase10-mcp-manager.spec.md, specs/generated/task-req-fr-phase10-archive-worktrees.spec.md, specs/generated/task-req-fr-phase10-session-auto-resume.spec.md
- .planning/**

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖（rlib 支撑件除外）、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长
- 不得把运行期 reconcile 扩展成文件 watcher/HMR 模块热替换（PRD 19.1 排除项）；只经显式控制事件驱动

## Completion Criteria

Scenario: 辅助模型行报告 autoGenerate=false
  Test:
    Package: fr-schema
    Filter: auxiliary_model_rows_suppress_the_auto_generated_settings_form
  假设 查询 fr-schema registry 的 auto_generate
  当 传入 fr-auxiliary-model / fr-auxiliary-model-slot 与普通插件名
  那么 辅助模型两行为 false，普通行为 true。

Scenario: 设置面 describe 投影 autoGenerate
  Test:
    Package: fr-settings
    Filter: auxiliary_model_namespaces_report_auto_generate_false
  假设 web bundle 快照的设置引擎
  当 读取 describe
  那么 auxiliary-model 与其 slot 行 autoGenerate=false，web-entry 仍为 true。

Scenario: worktree 活体接受 settings/applied 热更新 retain-on-archive
  Test:
    Package: fr-worktree
    Filter: a_settings_applied_event_flips_retain_on_archive_live
  假设 默认 retain-on-archive=false 的 worktree shell
  当 收到 name=fr-worktree 的 settings/applied（true），再收到他插件事件
  那么 开关翻为 true 且他插件事件不回退。

Scenario: worktree descriptor 登记 settings/applied 监听
  Test:
    Package: fr-worktree
    Filter: descriptor_pins_the_service_face_and_injects
  假设 fr-worktree descriptor
  当 检查 listen 表
  那么 包含 settings/applied=3 且原有两个事件不变。

Scenario: mcp-manager descriptor 登记 settings/applied 监听
  Test:
    Package: fr-mcp-manager
    Filter: the_descriptor_names_the_service_and_the_two_routing_events
  假设 fr-mcp-manager descriptor
  当 检查 listen 表
  那么 包含 settings/applied=3 且原有两个路由事件不变。

Scenario: mcp-manager 配置 reconcile 替换变更条目并保留注册条目
  Test:
    Package: fr-mcp-manager
    Filter: reconcile_config_replaces_configured_entries_and_leaves_registered_servers
  假设 初始配置 keep/changed/removed 与注册条目 registered
  当 reconcile 新配置 keep/changed(改 command)/added
  那么 removed 被移除、changed 更新、added 挂载、keep 保留、registered 不动。

Scenario: mcp-manager settings/applied 事件驱动工作线程热 reconcile
  Test:
    Package: fr-mcp-manager
    Filter: a_settings_applied_event_reconciles_the_configured_fleet_live
  假设 初始配置 github 的 shell
  当 on_event 收到 name=fr-mcp-manager 的 settings/applied 新配置 added
  那么 工作线程把配置舰队替换为 added 且 teardown 干净 join。

Scenario: pluginInventory 可寻址 bundle 层可选行并写 patch
  Test:
    Package: fr-plugin-inventory
    Filter: bundle_shipped_optional_row_is_addressable_before_the_patch_names_it
  假设 web profile 的 patch 尚无 session-auto-resume 行
  当 manager.setPluginEnabled(session-auto-resume, true)
  那么 changed=true 且 patch 写入 disabled:false 行。

Scenario: plugin_manager 工具可寻址 bundle 层可选行
  Test:
    Package: fr-tools-builtin
    Filter: bundle_shipped_row_is_addressable_and_written_by_the_tool
  假设 web profile 的 patch 为空
  当 set_plugin(session-auto-resume, true, None)
  那么成功写行并保留 restart-required 无 host 形状；未知行仍 unknown-plugin。

Scenario: home 层覆盖启用写答 overridden 且不热应用
  Test:
    Package: fr-tools-builtin
    Filter: a_home_layer_override_reports_overridden_and_skips_apply
  假设 web profile patch 无 session-auto-resume 行，home patch 将该行 disabled:true
  当 set_plugin(session-auto-resume, true, None)
  那么 结果 application=overridden、无 restartReason、nextStep 含 higher-priority layer。

Scenario: 宿主运行期 reconcile 热启用并停用实验 bundle
  Test:
    Package: fr
    Filter: plugin_manager_enables_the_experimental_bundle_without_restart
  假设 真实 web 装配 boot（session-auto-resume 行随包 disabled）
  当 pluginManager.setPluginEnabled 依次启用与停用该行
  那么 两次均答 application=applied 且无 restartReason；sessionAutoResume 服务先出现后消失。

Scenario: 设置写 mcp-manager servers 实时生效
  Test:
    Package: fr
    Filter: settings_mutation_applies_mcp_servers_live
  假设 真实 web 装配 boot 与 settings 服务
  当 settings.mutate 把 mcp-manager.servers.demo 写为 disabled stdio 条目
  那么 settings/applied 到达 mcp-manager，list 在窗口内出现 configured demo/disabled 状态（无需重启）。

Scenario: Web Plugins 页实验功能开关源码合约
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_experimental_bundle_store
  假设 读取 PluginsMainPanel 与 plugins API 源码
  当 检查实验功能区与 pluginManager/setPluginEnabled 调用
  那么 实验功能/会话自动恢复/session-auto-resume/data-experimental 与 RPC 封装齐备。
