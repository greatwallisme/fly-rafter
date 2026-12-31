spec: task
name: "Phase 10 切片 2b（settings-section-plugins-page）：设置→插件打开 Plugins 页"
tags: [requirements, web, settings, plugins, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-WEB-WORKSPACE]
---

## Intent

对齐 dsh `settings-section-plugins-page` 升级指引行为：设置浮层中的「插件」页签不再内嵌盘点卡片，点击后关闭设置浮层并切换到 Plugins 主面板；Plugins 页面承载 `PluginInventoryCard`（真实 `pluginInventory/list` 只读快照），与侧栏「插件」入口同源。

## Decisions

- `SettingsRoot` MUST：导出纯选择助手 `selectSettingsSection(id, select, close, openPlugins)`；`id === 'plugins'` 时调用 `close()` 与 `openPlugins()`，其它 id 调用 `select(id)`。
- `AppView` MUST：`SettingsPage` 的 `onSelect` 经该助手分派，`openPlugins` 切换到 `'plugins'` 侧栏面板；设置浮层随 `close()` 隐藏。
- `SettingsPage` MUST：保留「插件」导航项但不再渲染 `PluginInventoryCard`/`PluginsCard`（渲染空内容）；不再从该文件导入盘点卡片。
- `PluginsMainPanel` MUST：在内置插件设置卡之外渲染 `PluginInventoryCard`（真实 inventory 读取），页面保留 `data-testid="plugins-page"`。
- 后端无新 RPC：沿用 `pluginInventory/list` 与 `agentPresets.compositions`；不改动 `mcp-manager` 等其它切片。

## Boundaries

### Allowed Changes
- web/src/components/settings/SettingsPage.tsx
- web/src/components/settings/SettingsRoot.tsx
- web/src/components/plugins/PluginsMainPanel.tsx
- web/src/app/AppView.tsx
- web/tests/components/settings.test.ts
- web/tests/e2e/settings-chrome.spec.ts
- crates/fr/tests/web_components_contract.rs
- specs/generated/task-req-fr-phase10-settings-plugins-page.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得改动设置后端、inventory RPC 或其它 2b 切片
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: 选择插件节关闭设置并打开 Plugins 面板
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_settings_plugins_page_navigation
  假设 读取 SettingsRoot/AppView/SettingsPage/PluginsMainPanel 源码
  当 检查插件页签分派与组件装配
  那么 selectSettingsSection 对 plugins 调 close+openPlugins，AppView 经该助手打开 plugins 面板，SettingsPage 不再导入或渲染 PluginInventoryCard，PluginsMainPanel 挂载 PluginInventoryCard

Scenario: 选择非插件节仍在设置浮层内切换
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_settings_plugins_page_navigation
  假设 读取 selectSettingsSection 的分支
  当 传入非 plugins 的节 id
  那么 只调用 select(id)，不调用 close 或 openPlugins

Scenario: 插件盘点卡仍在 Plugins 页可读
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_plugin_inventory_card
  假设 读取 PluginInventoryCard 与 PluginsMainPanel
  当 检查真实 inventory RPC 读取与页面挂载
  那么 盘点卡保持 pluginInventoryList 读取，并由 Plugins 主面板挂载
