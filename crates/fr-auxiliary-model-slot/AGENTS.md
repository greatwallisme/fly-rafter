# fr-auxiliary-model-slot（crates/fr-auxiliary-model-slot/）

`auxiliary-model-<task>` 偏好行插件（dsh `@deepseek-ai/dsh-auxiliary-model/slot`）：为单个任务向 `auxiliaryModel` 服务注册实时模型与 reasoning effort 偏好。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：无（`provide: []`）。
- inject：`auxiliaryModel`。
- listen：无。

## 关键文件

- `src/config.rs` — 行配置：`task`（必填；缺失/空 → dsh `Use auxiliary-model-<task> as the model preference row id.`）、`model`（`auxiliary`/`primary`/`{provider,model}`）、`reasoning-effort`；`registration_payload()` 产出 `register-preference` 载荷。
- `src/plugin_shell.rs` — dylib 壳：setup 双校验（fr-schema + parse）→ `auxiliaryModel#register-preference`（失败拒绝激活并写 stderr 诊断）；teardown → `unregister-preference`；无自有服务面。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 一个 bundle 行一个任务；五个 shipped bundle 各挂四行：`auxiliary-model-session-title` / `-timeline-report` / `-translation` / `-auto-review`。
- fr 结构差异：dsh 从 loader 行 id 推导 task；fr loader 只传 config，故行配置显式带 `task` 键（`config.task`）。

## 失败路径与不变量

- 重复偏好行由 `auxiliaryModel` 拒绝（`AUXILIARY_TASK_CONFLICT`），setup 返回 null 并打印消息。
- teardown 幂等（服务缺席时忽略失败）。

## 测试与合约

- `cargo test -p fr-auxiliary-model-slot`（5 项：配置/载荷/错误文本/描述符）。
- 合约：`specs/generated/task-req-fr-session-v4.spec.md`（REQ-FR-SESSION-24）。
