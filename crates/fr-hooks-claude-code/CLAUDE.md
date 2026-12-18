# fr-hooks-claude-code（crates/fr-hooks-claude-code/）

Claude Code hooks 桥插件：dsh `packages/experimental/hooks-claude-code` 1:1。薄 cdylib 壳，全部逻辑在 `fr-hook-protocol`。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；插件名 `fr-hooks-claude-code`（配置行/schema 键）。
- provide：`hooks-claude-code`（tools 回调端点面：describe=0 / pre-execute=1 / post-execute=2）。
- inject：`shell`、`jobs`、`session-projections`、`working-directory`、`tools`、`agent`、`session-persistence`。
- listen：`agent/created`(1)、`agent/pre-step`(2)、`agent/turn-stopping`(3)、`subagent/start`(4)、`subagent/end`(5)、`session/disposed`(6)。
- 激活期：校验 config schema → 声明 `hook/invoked`、`hook/result`（ENSURE 幂等）→ 读 `config-path` 并解析 → active 时 grant tools 回调服务并注册 pre/post listener；任一步失败 fail-closed 返回 null。

## 关键文件

- `src/plugin_shell.rs` — descriptor/`setup`/`call`/`on_event`/`on_next`/`teardown` 导出表；把回调转发给 `fr_hook_protocol::bridge::BridgeState`（`Dialect::ClaudeCode`）。

## 配置（kebab-case）

`config-path`（必填）、`plugin-root`、`project-dir`、`default-timeout-ms`（默认 600000）、`stderr-summary-max-chars`（默认 500，正整数字运行期再校验）。行默认休眠，经部署 patch 启用（dsh experimental 面不进入 base bundle）。

## 测试与合约

- `cargo test -p fr-hook-protocol`；真实装配 `cargo test -p fr --test hooks_e2e`。
- 需求 `REQ-FR-HOOKS`；PRD 19.2 条 138 登记结构性偏差。
