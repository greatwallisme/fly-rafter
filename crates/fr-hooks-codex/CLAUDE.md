# fr-hooks-codex（crates/fr-hooks-codex/）

Codex hooks 桥插件：dsh `packages/experimental/hooks-codex` 1:1。薄 cdylib 壳，全部逻辑在 `fr-hook-protocol`。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；插件名 `fr-hooks-codex`（配置行/schema 键）。
- provide：`hooks-codex`（tools 回调端点面：describe=0 / pre-execute=1 / post-execute=2）。
- inject：`shell`、`jobs`、`session-projections`、`working-directory`、`tools`、`agent`、`session-persistence`。
- listen：同 Claude 桥的六个事件 id；Codex 侧仅处理 `agent/created`、`agent/pre-step`、`agent/turn-stopping`、`session/disposed`（subagent 事件透传 no-op，保持 dsh 五事件子集）。
- 激活期：schema 校验 → 声明事件类型 → 读 `config-path` 解析（`PreToolUse`/`PostToolUse`/`SessionStart`/`UserPromptSubmit`/`Stop`；跳过 `async:true` 与非 command chunk 并告警）→ active 时 grant/注册 tools listener。

## 关键文件

- `src/plugin_shell.rs` — descriptor/导出表；转发到 `BridgeState`（`Dialect::Codex`）。

## 配置（kebab-case）

`config-path`（必填）、`model`（默认空串，payload 的 `model` 字段）、`default-timeout-ms`（默认 600000）、`stderr-summary-max-chars`（默认 500）。行默认休眠，经部署 patch 启用。

## 测试与合约

- `cargo test -p fr-hook-protocol`；真实装配 `cargo test -p fr --test hooks_e2e`。
- 需求 `REQ-FR-HOOKS`；PRD 19.2 条 138 登记结构性偏差。
