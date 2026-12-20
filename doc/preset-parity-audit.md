# Agent preset 与 dsh 对位审计（2026-12-16）

审计对象：

- fr：`crates/fr-config/src/bundles/web/presets.yml`
- fr：`crates/fr-agent-preset/src/executor.rs`
- fr：`crates/fr-config/src/bundles/web/fr.patch.yml`
- fr：`crates/fr-tools-builtin/src/service.rs`
- dsh：`packages/bundle/web-app/presets/{standard,ptc,minimal,cordis}.patch.yml`
- dsh 固定参考检出：`687f282e8625c6b8d11ff58211a90524be2e4317`

本文如实记录四个 preset 与 dsh 的全部差异。凡是 fr 已有对应模块、此前只因 preset 漏行或漏映射导致缺失的内容，均已实现，不做优先级裁剪或延后；fr 目前没有对应模块、或架构上已合并到其他模块而无法按 dsh 独立行装配的内容，也逐项列出原因与现状。

## 一、已修复的缺失

### 1. `tool-skill`（standard / ptc / cordis）
- dsh 三个 preset 都有 `id: tool-skill` 行。
- 修复前 fr 缺少该行，且 `PRESET_TOOLS` 缺少映射，导致全局已注册的 `skill` 工具被 preset allow 列表屏蔽。
- 现状：三个 preset 补回 `tool-skill` 行，执行器增加 `("tool-skill", &["skill"])`；standard / ptc / cordis 的 allow 列表均包含 `skill`。

### 2. `present`（standard / ptc / cordis）
- dsh 三个 preset 都有 `id: present` 行。
- 修复前 fr 已全局注册 `present`，但 preset 缺行也缺映射，同样被 allow 列表屏蔽。
- 现状：三个 preset 补回 `present` 行，执行器增加 `("present", &["present"])`；standard / ptc / cordis 的 allow 列表均包含 `present`。

### 3. `modelSelectionSettings: true` / `list_subagent_models`
- dsh 的 standard / ptc / cordis 中，`tool-subagent` 行配置 `modelSelectionSettings: true`。
- 修复前 fr 的 preset 行没有该配置，`PRESET_TOOLS` 也没有把 `list_subagent_models` 纳入 allow；web bundle 的 `fr-subagent` 行没有打开 `model-selection`。
- 现状：
  - 三个 preset 的 `tool-subagent` 行补回 `modelSelectionSettings: true`；
  - web bundle 的 `fr-subagent` 行增加 `model-selection: true`；
  - 执行器在 `modelSelectionSettings: true` 时把 `list_subagent_models` 加入该 preset 的 allow 列表；
  - `FROZEN_REGISTRATION_SET` 补入 `list_subagent_models`（38 → 39）。

### 4. `command-compact` 与 `tool-result-pruner`
- dsh 的 standard / ptc / cordis compaction 分组含 `command-compact`、`tool-result-pruner`（`thresholdChars: 8192`、`headChars: 4096`、`tailChars: 1024`）；minimal 含 `command-compact`。
- 修复前 fr 的 preset 只声明了 `compaction-basic`，缺少上述子行与配置。
- 现状：三个 preset 补齐 `command-compact`、`tool-result-pruner` 及配置；minimal 补齐 `command-compact`。执行器原有映射（空 allow）保留，实际运行继续由 `fr-compaction` / `fr-commands` 承载。

### 5. `skill-filesystem`
- dsh 的 standard / ptc / cordis 都有 `skill-filesystem` 行。
- 修复前 fr 将 skill 文件系统能力合并进 `fr-tools-builtin`，但 preset 声明直接省掉了该行。
- 现状：三个 preset 补回 `skill-filesystem` 行（name 指向 `fr-tools-builtin`），执行器映射为空 allow（技能服务由 `fr-tools-builtin` 提供）。
- cordis 的 `customSkillDirs` 仍未携带，原因见下文第二节第 2 条。

### 6. `tool-subagent-list-agents`
- dsh 的 standard / ptc / cordis 有独立的 `tool-subagent-list-agents` 行。
- 修复前 fr 将 `list_agents` 合并在 `tool-subagent-control` 映射中，preset 缺少该行声明。
- 现状：三个 preset 补回 `tool-subagent-list-agents` 行（name 为 `fr-subagent`），执行器映射为空 allow（`list_agents` 仍由 `tool-subagent-control` 的映射进入 allow）。

### 7. `workflow-ptc` / `tool-workflow` 声明对齐
- dsh：standard 与 cordis 启用 `workflow-ptc` 和 `tool-workflow`；ptc 将两者标为 `disabled: true`。
- 修复前 fr：standard 完全没有这两行；ptc 只有 `workflow-ptc`（disabled）；cordis 的 `workflow-ptc` 被错误标为 disabled 且缺 `tool-workflow`。
- 现状：按 dsh 补齐声明行与 disabled 状态（standard / cordis 启用声明，ptc 两行 disabled）；执行器把 `tool-workflow` 映射为 `workflow` allow。运行期由 `fr-workflow-ptc`（`workflowEngine` 服务）与 `fr-tool-workflow`（`workflow` 工具 + `tool:workflow` section）实现（PRD 19.2 条 140）。

### 8. minimal 的 `persistent-pwsh` 与 persistent shell 描述
- dsh 的 minimal 在 persistent-shell 分组中同时含 `persistent-bash` 与 `persistent-pwsh`，且两行都带长 `description`。
- 修复前 fr minimal 缺 `persistent-pwsh` 行，`persistent-bash` 也没有 `description`，导致 Windows 下没有持久 PowerShell 挂载，且工具描述丢失。
- 现状：
  - minimal 补回 `persistent-pwsh` 行（平台条件与 dsh 一致），`persistent-bash` 补回 `description`；
  - 执行器读取挂载行的 `config.description` 并通过 `mount_descriptions` 传给 `METHOD_PERSISTENT_SHELL_REGISTRATIONS`；
  - `fr-tools-builtin` 的 persistent-shell 注册面支持 `descriptions` 覆盖注册文档的 `description`；
  - 挂载平台条件在原始 YAML 场景下也按当前宿主平台过滤，避免在错误平台挂载持久 shell。

## 二、fr 目前没有对应模块 / 无法按独立行实现的内容（如实记录，不伪造实现）

### 1. `persona` 与 `agent-instructions`
- dsh 用独立插件行 `persona`（带 `prefix` 模板）和 `agent-instructions`（`maxBytes: 65536`）。
- fr 没有独立插件：这两项能力合并实现在 `fr-system-prompt` 中，通过 `persona-prefix` / `persona-suffix` / `max-bytes` 等配置与 instructions 模块承载。
- 此外 fr 的身份句是固定品牌句 `You are an AI agent powered by Fly Rafter.`，与 dsh 的 `coding agent powered by {{model}} model` 不同（项目既定约束）。
- 因此四个 preset 均不声明这两个独立行；能力已在 fr-system-prompt 中存在，但不是 dsh 的按 preset 独立挂载形态。

### 2. cordis 的 `skill-filesystem.customSkillDirs` / 内置 cordis 技能资产
- dsh cordis preset 的 `skill-filesystem` 通过 `customSkillDirs` 指向 `@deepseek-ai/dsh-agent-preset/skills`，随包附带 21 个 cordis/preset 编写技能文件（`agent-experience`、`editing-cordis-compositions`、`cordis-composition-reference`、`cordis-plugin-development` 等）。
- fr 当前仓库没有这些内置技能资产，也没有与 dsh `plugin_manager` / cordis 组合编辑配套的模块（这些技能正文依赖 dsh 的 `plugin_manager` 动作与 cordis 包目录）。
- 现状：preset 行只恢复 `skill-filesystem` 声明本身，不携带 `customSkillDirs`；fr 的 skill 服务仍只扫描常规 fr 技能根（项目/用户/自定义目录/`FR_BUNDLED_SKILL_DIR`）。如果后续引入 fr 的 cordis 插件编写模块与内置技能资产，再补该目录配置。

### 3. workflow 引擎（`workflow-ptc` / `tool-workflow` 的运行期实现）
- 已实现：`fr-workflow`（缝词汇与校验 rlib）、`fr-workflow-ptc`（provide `workflowEngine`，经 fr-ptc 的 `ptcRuntime` 服务执行脚本并扇出子代理）、`fr-tool-workflow`（注册 `workflow` 工具与 `tool:workflow` section）；两行进入五入口默认 bundle 并在 standard/cordis 启用、ptc 禁用。
- 结构性偏差（如服务 handle/回调端点、`delivery:"caller"`、jobs 外部生产者、持久记录归引擎侧）按 PRD 19.2 条 140 登记。

### 4. `tool-plugin-manager` 与 `tool-plugin-market`
- dsh 的四个 preset 都声明了 `tool-plugin-manager` / `tool-plugin-market`，但在 dsh 中均为 disabled（或依 profile 条件关闭）。
- fr 没有插件管理器/插件市场模块（PRD 范围排除插件市场），也没有对应工具注册。
- 现状：按既有规则不添加伪声明行，保持省行；如未来引入对应模块再恢复行。

## 三、当前剩余差异清单（与 dsh 行 ID 对比）

- standard：仅缺 `persona`、`agent-instructions`、`tool-plugin-manager`、`tool-plugin-market`（原因分别见第二节 1、4）。
- ptc：仅缺 `persona`、`agent-instructions`、`tool-plugin-manager`、`tool-plugin-market`。
- minimal：仅缺 `persona`。
- cordis：仅缺 `persona`、`agent-instructions`、`tool-plugin-manager`、`tool-plugin-market`。
- 行内配置剩余差异：
  - cordis 的 `skill-filesystem.customSkillDirs` 缺失（第二节 2）；
  - `persona` 的 dsh persona 文本不复制（fr 固定身份句 + 合并模块，第二节 1）。

## 四、验证

本次改动后运行：

- `cargo test -p fr-agent-preset`
- `cargo test -p fr-config`
- `cargo test -p fr-tools-builtin`
- `cargo fmt --all -- --check`
- `cargo clippy -p fr-agent-preset -p fr-config -p fr-tools-builtin --all-targets -- -D warnings`

相关新测试：

- `standard_allow_is_the_row_driven_31`：standard allow 集合含 `skill`、`present`、`list_subagent_models`。
- `standard_rows_restore_skill_present_and_subagent_models`：标准/ptc/cordis 暴露三工具，minimal 不暴露。
- `minimal_mounts_the_persistent_bash`：minimal 挂载 persistent bash 且带 description。
- `persistent_shell_registrations_honor_preset_descriptions`：persistent-shell 注册面接受并覆盖 description。


## 五、全功能 preset（full，内置 TUI 预设层）

- 位置：`crates/fr-config/src/bundles/tui/presets.yml`（TUI 入口的 `tui-presets` 附加内置层，`fr dump-config --profile tui` 可见，`fr tui` 默认装配；PRD 19.2 条 146）。
- 行 id `preset-full`，preset id `full`（order 5，名称 Full mode），把当前 fr 全部托管工具纳入 allow 集合：
  - 原有 standard/cordis 工具之外，补 `tool-terminal`（六个 terminal_*）、`tool-lsp`（`lsp`）、`tool-worktree`（`create_worktree`）、`tool-working-directory`（`working_directory`）、`tool-session-query`（五个 session-query 工具）；
  - 使用 `persistent-shell` 分组挂载持久 `bash`/`pwsh`（覆盖 plain shell），其余标准工具继续由对应行声明。
- 执行器配套（`crates/fr-agent-preset/src/executor.rs`）：`PRESET_MANAGED_TOOLS` 增补 `create_worktree`（48 项），`PRESET_TOOLS` 增补上述扩展行映射；测试 `built_in_tui_full_preset_covers_every_managed_tool` 验证内置 full 的 allow 全集与持久 shell 挂载，`every_preset_leaf_row_has_a_table_entry` 同时扫描 web 与 tui 两个预设层。
- `tui-presets` 层同时挂载 full 依赖的可选能力：worktree 服务与 `create_worktree` 工具、LSP stdio provider（默认 `rust-analyzer`，`FR_LSP_COMMAND` 覆盖）、环境变量门控的 Claude Code/Codex hooks 桥（`FR_HOOKS_CLAUDE_CONFIG` / `FR_HOOKS_CODEX_CONFIG`）与 SSH 远程执行（`FR_SSH_HOST` 等；设置后 tools-builtin/shell/sandbox 三后端切换为 `ssh`）。未设置环境变量时对应插件行 disabled，不阻断 TUI 启动。
- 使用方式：直接 `fr tui`，在 TUI 中执行 `/preset full` 即可；默认 preset 仍为 `standard`（保持 dsh 对齐）。若希望默认即 full，把 `example/patch/fr.patch.tui-full.example.yml` 合并进 `<FR_HOME>/fr.patch.yml`（注册表读内置层 + profile bundle + 家目录 patch，不读 `--patch` overlay）。
- 需要按用户环境配置的其余能力（MCP 服务器、外部 ACP 子代理、webhook）仍以独立补丁插入，见 `doc/catalog/config-catalog.md`。
