# fr-session-title-llm（crates/fr-session-title-llm/）

模型型 session-title provider 的共享执行策略：slot 路由解析、输入/ token/时间边界、精确辅助请求日志、流组装。

## 形态与契约

- 形态：纯 rlib 支撑件；不依赖 dougong-abi，无插件导出。
- 宿主 seam：调用方实现两组 seam——slot 路由解析（`resolve_route(primary)`）+ LLM generation pull trio 与 session-log append。

## 关键文件

- `src/lib.rs` — 执行策略与 seam 契约（dsh `session-title-llm` 包 1:1）；`SessionTitleLlmConfig` 仅 `max-input-bytes`/`max-output-tokens`/`timeout-ms` 三键，`provider`/`model` 键报 `Move provider and model into config.model in the auxiliary-model-session-title entry.`。

## 数据流与状态机

- slot 路由解析（`TitleLlmStream::resolve_route`，返回 `TitleRoute{provider, model, reasoning_effort}`；错误保留 `AuxiliaryModelError`/`LlmError` code）→ 套用输入/token/时间边界 → 发起辅助 LLM 请求（精确记录请求事实）→ 拉取流 → 返回 `blocks`/`finish`/`model`；最终文本与标题由 provider 提取。
- 标题措辞、长度目标与输出解释属于各 provider，不在本 crate；路由与 reasoning effort 选择属于 `auxiliaryModel` slot。

## 失败路径与不变量

- 本 crate 不得替 provider 决定标题语义；只提供执行政策。
- 辅助请求必须精确落日志（不可采样/省略）。
- 边界超限按策略失败，不重试放大请求。

## 测试与合约

- `cargo test -p fr-session-title-llm`。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION-24）。
