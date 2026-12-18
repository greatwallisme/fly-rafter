# fr-agent-default-model（crates/fr-agent-default-model/）

默认模型选择服务（dsh `packages/core/agent-default-model` 1:1；PRD 决策 47-3A / W6-f）。

## 形态与契约

- 形态：cdylib 插件（ABI v10；`crate-type = ["cdylib", "rlib"]`，空 doctest 阶段关闭）。
- provide：`agent-default-model`（方法 0 `describe` / 1 `currentSelection`）。
- inject：无；listen：无。零依赖边是刻意的：五个入口 bundle 都要能激活该行。
- 消费方：headless（`runner::ModelSelection::read`）、TUI（`read_default_model`）、web-api（`session::default_selection`）；ACP/SDK 按 dsh 对位各读自己的行/`initialize` 参数，不经此服务。

## 关键文件

- `src/core.rs` — `Selection` 与 `parse`：行配置 `provider` / `model` / `reasoning-effort` 的读取、空串/非字符串拒绝、rail 默认（`deepseek-official` / `deepseek-flash`）。
- `src/wire.rs` — 服务面常量转出 `fr_wire::services::agent_default_model`；仅插件名与三个 kebab-case 配置键留在工件内。
- `src/plugin_shell.rs` — descriptor（provide 一项、inject `[]`、listen `{}`）、`setup` 配置捕获、`currentSelection` 应答、激活拒绝的 stderr 行。
- `crates/fr-schema/src/registry.rs::agent_default_model_row` — 配置 schema（三个键、effort 枚举、rail 默认）。
- `crates/fr-config/src/bundles/*/fr.patch.yml` — 五个 bundle 各一行；headless/TUI/ACP/SDK/web 的 `agent-default-model` 行携带默认对（TUI 另带 `reasoning-effort: high`）。

## 数据流与状态机

- 激活期：loader 把该行 config 作为一份 JSON 交给 `setup`；`parse` 一次解析为 `Selection`，此后只读。
- 缺省/`null` 文档 → `fr-schema` 的 rail 默认（provider `deepseek-official`、model `deepseek-flash`）；effort 缺省则应答中无 `reasoningEffort` 键（dsh 条件展开）。
- 行值优先于默认；`reasoning-effort` 原样透传（adapter 自己解释枚举）。
- 运行期没有 `saveSelection`：dsh 的 profile 写回经 `configEditor`，fr 无 editor 依赖，按 PRD 19.2 备案为结构性缺席；服务保持零依赖。

## 失败路径与不变量

- config 不是 JSON、字段非字符串或为空串 → `setup` 返回 null（拒绝激活）并写一行 stderr；不降级成默认值掩盖坏配置。
- 未知方法 fail-loud（`STATUS_FAILED` + `{"error": ...}`）。
- 消费方读失败不伪造路由：headless/TUI 以空选择继续，由 driver 报自己的 `has no provider/model`；web create/fork 省略 route 字段。
- descriptor 的 provide/inject/listen 与 `fr-wire` 服务面逐字一致；`descriptor_declares_no_dependency_edge` 钉住零依赖边。

## 测试与合约

- `cargo test -p fr-agent-default-model`（12：core 6 + shell 6）。
- 合约：W6-f `specs/generated/task-req-fr-web-w6f-web-turn-agent-default-model-realm-adapter-events-m5-w6-f.spec.md`（`REQ-FR-WEB-W6F`，Rule `default-model-service` 四场景绑定本节测试）。
- 入口迁移钉测：`fr-headless` 的 `create_path_drives_to_completion_and_prints_the_answer` / `descriptor_declares_the_runner_surface`，`fr-tui` 的 `create_session_carries_the_default_model_selection`，`fr-web-api` 的 `create_carries_the_default_model_selection` / `fork_carries_the_default_model_selection` / `fork_omits_the_route_when_the_default_model_is_absent`。
