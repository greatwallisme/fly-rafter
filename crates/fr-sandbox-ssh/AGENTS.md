# fr-sandbox-ssh（crates/fr-sandbox-ssh/）

远程沙箱提供者插件（dsh `packages/ssh/sandbox-ssh` 1:1 行为；PRD 19.2 条 134/141）。

## 形态与契约

- 形态：cdylib 插件（ABI v10），默认 `plugin` feature 导出 `fr-sandbox-ssh`；provide `sandbox-ssh`；inject `ssh`；listen 空；配置为空对象。
- 服务方法：0 describe / 1 confine（`fr_wire::services::sandbox_ssh`）。
- 接线：setup grant `sandbox-policy` 调 `sandbox-ssh`（fr-sandbox 行 `backend: ssh` 时 CONFINE 经本服务转发，DESCRIBE 保持本地响应）。

## 关键文件

- `src/service.rs` — fr SandboxPolicy（snake）→ helper camelCase policy、调用 helper `sandbox {argv,policy}`、SandboxFacts 严格校验与 fr ConfinedArgv 映射（`leading_line_only = allowed_exit_codes.is_none()`）。
- `src/plugin_shell.rs` / `src/export.rs` — HostLink/ServiceCaller 桥、grant 校验、结构化错误体与 DSO 壳。

## 数据流与不变量

- 不缓存/不本地改写：每次 confine 独立查询远端；任何 helper/畸形 facts 失败由 fr-sandbox 调用方 fail-closed 为 `SANDBOX_UNAVAILABLE: ` 前缀，无本地回退。
- helper 对 `danger-full-access` 拒绝（`Unconfined argv does not need a sandbox wrapper`）。

## 测试与合约

- `cargo test -p fr-sandbox-ssh`（描述符单测）与 `cargo test -p fr-ssh-helper-runtime --test ssh_direct sandbox_provider_returns_facts_or_fails_closed`。
- 主合约：`specs/generated/task-req-fr-ssh-ssh.spec.md`（REQ-FR-SSH）。
