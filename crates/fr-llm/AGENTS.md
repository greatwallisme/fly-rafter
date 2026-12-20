# fr-llm（crates/fr-llm/）

LLM seam：`llm` 服务工件 + 行为库（流结算、错误分类、重试策略、请求投影、归因）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）+ rlib 行为库。
- provide：`llm`。
- inject：无（meter 面 `file_request_text` 的解析链能力由 fr-tools-builtin 的 D31 grant 对 `attachments`+`fs` 授予；静态 inject 会闭合成环 fr-llm→attachments/fs→fr-tools-builtin→llm→fr-llm，双激活 Pending）。
- listen：`llm/provider-chunk-ready`。
- 路由注册：provider 插件在 `setup` 时把路由注册进 `llm` 运行时（通道侧注册协议）。

## 关键文件

- `src/generation.rs` — B2 generation hub 入口/方法号常量：每次模型调用的 FIFO 缓冲，`prepare_call`/`begin`/`drain`/`abort`（`begin`/`drain`/`abort` 为 generation 三件套，无 `stream` 服务方法）。子模块：`generation/wire.rs`（wire DTO 与转换）、`generation/generation_types.rs`（源 trait/类型/通知与 emit vtable）、`generation/hub.rs`（GenerationHub/FIFO/worker）、`generation/service.rs`（GenerationService 方法面与 serve）、`generation/tests.rs`。
- `src/assembler.rs` — chunk → block 的增量组装结算（唯一 canonical 算法）。
- `src/assistant_stream.rs` — 单次 attempt 无损紧凑表示与记录级读取器。
- `src/adapter.rs` — `LlmAdapter` seam（provider trait，一必需方法 + 七个默认臂）。
- `src/error.rs` — provider 中立错误分类（dsh `LlmError` 构造校验逐字）。
- `src/retry_policy.rs` — 重试策略结构、校验与延迟计算。
- `src/projection.rs` — 请求装配的内容块投影（文件/图片路由替换文本）。
- `src/attribution.rs` — 发往 provider 的静态应用身份（无秘密/路径/会话 id）。
- `src/api_key.rs` — API key 合法性唯一判定。
- `src/plugin_shell/mod.rs` — dylib 壳与 `llm` 服务面（含 meter 的 file_request_text 解析链：attachments fileHostPath → fs processPathFromHostPath）。

## 数据流与状态机

- provider 注册路由 → `llm` 服务 `begin` → 生成线程写 provider 自有 FIFO → 通知 `llm/provider-chunk-ready` → fr-llm 代理 drain 后写入自身 hub → 通知 `llm/chunk-ready` → agent-loop 批量拉取 → assembler 结算为块。
- 消费方只拉已提交/已缓冲事实；通知是唤醒，不是数据本身。
- 请求投影：消息 → 内容块投影（文件确定性句柄文本、图片路由替换文本）→ provider 序列化。

## 失败路径与不变量

- provider 错误必须走统一分类；重试策略只算延迟，不自行 sleep。
- 归因头是静态常量：不得包含秘密、本地路径、会话 id、提示词或用户标识。
- 模型流 attempt 必须无损记录；结算算法只有 assembler 一份。
- 方法号在 `generation.rs`（部分以等值钉测绑定 `fr_wire`）；`llm/provider-chunk-ready` 在 `fr_wire::services::events`，`llm/chunk-ready` 是本地副本（agent-loop 持有同值副本）。

## 测试与合约

- `cargo test -p fr-llm`（assembler/generation/adapter 单测）。
- e2e：`cargo test -p fr --test provider_wiring`。
- 主合约：`task-req-fr-llm-provider.spec.md`（REQ-FR-LLM）。
