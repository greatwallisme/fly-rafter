# fr-auxiliary-model（crates/fr-auxiliary-model/）

`auxiliaryModel` 服务插件（dsh `@deepseek-ai/dsh-auxiliary-model` 1:1）：共享辅助模型、每任务偏好行与 slot 解析。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`auxiliaryModel`（方法 0 describe / 1 register-task / 2 register-preference / 3 unregister-preference / 4 select / 5 list / 6 release-by-owner）。
- inject：`llm`（模型目录 `list-models` 与 effort 元数据 `resolve-model-info`）。
- listen：无。

## 关键文件

- `src/config.rs` — `auxiliary-model` 行配置（`model`: `automatic` 或 `{provider, model}`；`reasoning-effort`；`candidates` 默认 dsh 两条 deepseek-flash 候选）。
- `src/core.rs` — 选择核心：任务声明冲突（`AUXILIARY_TASK_CONFLICT`）、偏好行重复拒绝、owner 释放、`automatic` 候选走查（provider 缺席/空目录前进，全部落空回落 primary）、`primary`/`auxiliary` 源、`lowest`/`inherit` effort 策略（显式不支持 → `UNSUPPORTED_REASONING_EFFORT`；继承不支持 → 警告并留默认）、`AUXILIARY_MODEL_UNAVAILABLE`。
- `src/plugin_shell.rs` — dylib 壳：配置双校验（fr-schema + parse）、方法分派（错误体 `{error:{code?,name,message}}`）、`WireLlm` 组合 llm 服务。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 任务声明由声明方（`fr-session-title-first-prompt-llm`）在激活期 `register-task`；偏好行由 `fr-auxiliary-model-slot` 行在激活期 `register-preference`，卸载时 `unregister-preference`。
- 声明方以 `watch(METHOD_RELEASE_BY_OWNER)` 注册释放钩子；`caller_activation()` 作为 owner 记入声明与偏好，teardown 时内核回调清理。
- `select` 请求：`{task, defaultModel, defaultEffort, primary?}` → `{route:{provider,model}, reasoningEffort?}`；provider 的 `primary` 缺席且候选落空 → `AUXILIARY_MODEL_UNAVAILABLE`。

## 失败路径与不变量

- 错误码逐字：`AUXILIARY_MODEL_UNAVAILABLE` / `AUXILIARY_TASK_CONFLICT` / `UNSUPPORTED_REASONING_EFFORT`。
- 配置校验：`fr-schema` 行（`fr-auxiliary-model`）与 `Config::parse` 双校验，坏值拒绝激活。
- fr 结构差异：dsh 的 slot 行从 loader 行 id 推导 task；fr loader 只传 config，故 slot 行显式携带 `task` 键（见 `fr-auxiliary-model-slot`）。
- `auxiliary-model/changed` 事件当前不发射（fr 无设置页消费者；Phase 10 设置面需要时补 forwarded_events 白名单）。

## 测试与合约

- `cargo test -p fr-auxiliary-model`（12 项：配置/选择/冲突/owner 释放/解析/错误体）。
- 合约：`specs/generated/task-req-fr-session-v4.spec.md`（REQ-FR-SESSION-24）与 dsh 0.4 对齐记录。
