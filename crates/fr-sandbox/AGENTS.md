# fr-sandbox（crates/fr-sandbox/）

沙箱策略home + 进程限制 seam：三模式词汇、每会话解析与 fail-closed 后端链（dsh `sandbox-policy` + `sandbox` + `sandbox-local` 一 crate）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；支持 `plugin` feature（默认开）隔离 DSO 导出符号。
- provide：`sandbox-policy`, `sandbox`（双服务同工件；sandbox-policy 0-4，sandbox 1000-1001）。
- inject：`system-prompt`, `session-persistence`, `session-projections`。
- listen：无。

## 关键文件

- `src/policy.rs` — 策略 home：部署 fallback + 每会话解析（file-effect mode、workspace-write root、override kit）。
- `src/seam.rs` — 进程限制 seam：每次受限执行携带自己的 file-effect 策略。
- `src/provider.rs` — 本地后端：平台 runner 链选择与一次性探针。
- `src/roots.rs` — 可写根推导（workspace root + 平台 temp）。
- `src/escalation.rs` — 升级词汇与编排（严格更宽阶梯、参数配对、拒绝/hint 标记）。
- `src/diagnostics.rs` — runner 失败与 file-effect 拒绝分类。
- `src/path_boundary.rs` / `src/workspace_sid.rs` / `src/profiles.rs` — Windows ACL/边界与平台 profile。
- `src/service.rs` — 双服务面（policy 0-4 + sandbox 1000+）。
- `src/plugin_shell.rs` — dylib 壳与导出表。

## 数据流与状态机

- 每会话解析：部署 fallback → 日志中最后一个 `sandbox/mode` 覆盖 → 得出 file-effect mode 与 workspace root。部署 fallback 取自激活行 `mode`/`workspace-root`（dsh `static Config`）；键缺席时回落 `FR_PERMISSION_MODE` 的 bundle 表达式烘焙。
- 每次 agent 请求前：把解析后的策略写入 cache-safe runtime-context 快照，重放可重建同一 mode/root。
- 受限执行：多候选链（Linux bwrap→Landlock）按序功能探针；单候选链（Seatbelt/Windows ACL）静态选定 → wrap 精确 argv → 报告执法事实与 stderr 分类；行键 `backend: ssh` 时 CONFINE 经 grant 的 `sandbox-ssh` 服务返回远端事实（失败纯 `SANDBOX_UNAVAILABLE:` fail-closed）。

## 失败路径与不变量

- 后端缺失/不可用 → `SANDBOX_UNAVAILABLE` fail-closed；绝不静默无限制放行。
- 升级只允许严格更宽；参数必须成对；审批 ask 缺席按 fail-closed。
- 策略写入只经日志事件（`sandbox/mode`），不得旁路修改内存。
- 探针只执行一次，结果不得随请求漂移。

## 测试与合约

- `cargo test -p fr-sandbox`（policy/roots/escalation 单测）。
- 集成：`cargo test -p fr-sandbox --test landlock_e2e`。
- 主合约：`task-req-fr-sandbox-requirement.spec.md`（REQ-FR-SANDBOX）。

- `fr-sandbox` 配置行含可选 `additional-writable-roots`（字符串数组，schema/config 同步）；配置级根由 `PolicyHome` 应用于每个会话（含子代理），`register-writable-root` 仍保留为运行时按会话叠加。
