spec: task
name: "Phase 10 切片 2b（chat preset）：web 档第五个 dsh chat preset"
tags: [requirements, web, preset, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-WEB-WORKSPACE]
---

## Intent

补齐 dsh 0.4.0-rc.1 web-app 的第五个 agent preset `chat`：web presets 层声明 `preset-chat`（order 2，其余 dsh preset 顺延为 3/4/5，TUI `full` 顺延为 6），其工具面只含 `web_search`/`web_fetch`（不读写文件、不运行命令）；preset 执行器识别 `tool-registry-native.config.allow` 限制并保持既有行驱动一致性；Web 设置页补 `chat` 的本地化名称/描述，配置目录同步。

## Decisions

- `fr-config` web presets MUST：声明 `preset-chat`（`id: chat`、`name: Chat mode`、en description、`order: 2`），plugins 顺序为 `latest-reminder`、`tool-registry-native`（`allow: [web_search, web_fetch]`）、`tool-web`（`fetch: true`、`searchTimeoutMs: 60000`）、`compaction` 组（`compaction-basic` + `command-compact`）；`ptc`/`minimal`/`cordis` order 改为 3/4/5；不声明 `optional-working-directory-context` 行（fr 无 preset-row 载体，按 task_plan 记录）。
- `fr-config` TUI MUST：`preset-full` order 由 5 改为 6（避免与 `cordis` 同序）。
- `fr-agent-preset` MUST：`PRESET_IDS` 含 `chat`；`PRESET_TOOLS` 覆盖新 leaf 行（`latest-reminder` 等）；`tool-registry-native` 的 `config.allow` 存在时把编译出的 allow 集合限制为其交集（空数组得到空 allow）；chat 的 allow 恰为 `["web_fetch", "web_search"]`、mode 为 `native`、无 mounts、无 working directory 工具。
- Web 客户端 MUST：`BUILT_IN_PRESET_COPY` 增加 `chat` 中文名/描述；`codingView` 关闭时仅隐藏 `ptc`/`minimal`，`chat` 保持可见。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`：`latest-reminder` 行仅元数据（fr-latest-reminder 为 opt-in、不在 shipped bundle；chat 元数据不挂载每会话插件）；`persona` 与 `optional-working-directory-context` 无 preset-row 载体。

## Boundaries

### Allowed Changes
- crates/fr-config/src/bundles/web/presets.yml
- crates/fr-config/src/bundles/tui/presets.yml
- crates/fr-config/src/stack.rs
- crates/fr-config/src/dump.rs
- crates/fr-agent-preset/src/executor.rs
- crates/fr-agent-preset/src/registry.rs
- crates/fr-agent-preset/src/plugin_shell/tests.rs
- crates/fr/tests/web_entry.rs
- web/src/components/settings/sections/AgentPresetSection.tsx
- web/tests/components/settings.test.ts
- web/tests/e2e/sidebar-batch2.spec.ts
- doc/catalog/config-catalog.md
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase10-chat-preset.spec.md
- specs/generated/task-req-fr-web-w3b-config-batch.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 auxiliary-model/mcpManager/terminal/session-status 等 2b 其他切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: web presets 层声明五个 dsh preset 且顺序正确
  Test:
    Package: fr-config
    Filter: the_web_presets_layer_declares_the_five_dsh_presets
  假设 读取 web presets 层并组合
  当 检查五个 fr-agent-preset 声明与 order
  那么 声明 id 为 standard/chat/ptc/minimal/cordis，order 为 1/2/3/4/5，registry 默认仍为 standard

Scenario: chat preset 只编译 web_search/web_fetch 工具面
  Test:
    Package: fr-agent-preset
    Filter: chat_allow_is_web_tools_only
  假设 读取 web presets 层的 chat 声明 plugins
  当 tool_plan 编译
  那么 allow 恰为 web_fetch/web_search，mode 为 native，mounts 为空，sample_over_cap 为空

Scenario: tool-registry-native 的 allow 配置限制编译集合
  Test:
    Package: fr-agent-preset
    Filter: native_registry_allow_restricts_the_compiled_allow_set
  假设 一个 plugins 列表同时含 tool-web 与 tool-registry-native allow=[web_search]
  当 tool_plan 编译
  那么 allow 只剩 web_search（不因其它行泄漏 web_fetch）

Scenario: 五个 preset 的真实名册顺序与默认标记
  Test:
    Package: fr-agent-preset
    Filter: the_web_roster_orders_the_five_shipped_presets
  假设 真实 web bundle 快照（五 preset 行）
  当 registry list
  那么 五个 preset 按 order 1..5 排列，isDefault 仅 standard

Scenario: Web 设置页本地化 chat preset 名称与描述
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_chat_preset_copy
  假设 读取 AgentPresetSection 的 presetDisplay
  当 对 id=chat 的声明解析显示文案
  那么 返回中文名称「聊天模式」与 dsh zh 描述

