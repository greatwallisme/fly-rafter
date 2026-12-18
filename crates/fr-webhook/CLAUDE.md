# fr-webhook（crates/fr-webhook/）

webhook 运行时插件（dsh `packages/experimental/webhook` 1:1；PRD 19.2 条 134/139）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；插件名 `fr-webhook`；provide `webhookRuntime`。
- inject：`agent`、`agent-default-model`、`agentPresets`、`permission-presets`、`session-title`、`workspace`。
- 服务方法：describe=0 / register=1 / dispatch=2 / release-by-owner=3（常量在 `fr_wire::services::webhook_runtime`）。
- 规则端点：`register {id, kind, run:{service, method}}`；worker 以 `{"delivery": ...}` 调用 `run`，reply 为 `null` 或 `{workspacePath,title,prompt,agentPreset,permissionPreset,model?}`。owner 取 `caller_activation`；宿主 `watch` 的 release-by-owner 隐藏并 drain 规则；无跨 dylib AbortSignal，取消标志在异步边界检查。
- 休眠行：不进入五入口 bundle，经部署 patch 启用；schema 为空对象行。

## 关键文件

- `src/runtime.rs` — 规则表、delivery 校验、fire-and-forget worker、会话创建事务（default-model→permission resolve→preset resolve→workspace create→agent create→preset select→attach→permission set→title→followup）与回滚。
- `src/plugin_shell.rs` — descriptor/setup/call/teardown 与 growable require 客户端。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与不变量

- delivery 同步校验后快照；每个 kind 匹配规则在独立 worker 启动，dispatch 立即返回；失败只告警；重复 delivery 再次运行（无去重/队列/等待）。
- 回滚：attach 前只 dispose；attach 后 detach workspace + dispose；原错误保留；workspace 创建不回滚；followup 为提交点。
- teardown 关闭并 join 全部 worker；release-by-owner 非内核调用必须 caller_activation == owner。
- 初始权限 set 与 permission-presets 的 session/created pin lane 由 domain 操作锁串行（避免竞写）。

## 测试与合约

- `cargo test -p fr-webhook`。
- 真实装配：`cargo test -p fr --test webhook_e2e`（先 `cargo build --workspace`）。
- 合约：`specs/generated/task-req-fr-webhook-webhook-github.spec.md`（REQ-FR-WEBHOOK）。
