# fr-llm-openai（crates/fr-llm-openai/）

OpenAI 兼容 provider：`openai-completions` 与 `openai-responses` 两种 wire 协议，路由手工声明。

## 形态与契约

- 形态：cdylib 插件（ABI v10）+ rlib 行为库。
- provide：`llm-openai`。
- inject：`llm`, `attachments`, `fs`。
- listen：无。
- 无内置模型目录：每个模型必须手工声明（PRD 19.2 第 20 条）；两种协议都没有 tool-update 能力（基线折叠语义）。

## 关键文件

- `src/adapter.rs` — 双协议执行壳入口（`LlmAdapter` 实现）：一次捕获 route profiles，拒绝路由不具备的能力。子模块：`adapter/options.rs`（模型目录/路由与配置解析）、`adapter/translate.rs`（消息/工具/流翻译）、`adapter/transport.rs`（HTTP/SSE、流读取与终态）、`adapter/tests.rs`。
- `src/compat.rs` — 每 route/model 的 `CompatProfile` 开关解析。
- `src/params.rs` / `src/responses.rs` — Completions / Responses 请求参数装配（key 顺序按 dsh 插入序）。
- `src/sse.rs` — OpenAI SDK 风格 SSE 解码（不是 deepseek 的 WHATWG 解析器）。
- `src/translate.rs` / `src/responses_stream.rs` — 两种协议的流翻译。
- `src/convert.rs` / `src/history_transform.rs` / `src/transcript.rs` — 历史转换与折叠。
- `src/usage.rs` / `src/settle.rs` — usage 解析、finish reason 映射与终态分类。
- `src/overflow.rs` / `src/estimate.rs` / `src/json_parse.rs` — 溢出检测、token 估算、宽松工具参数 JSON。
- `src/prompt_cache.rs` — prompt-cache key 钳制。
- `src/models.rs` / `src/config.rs` — 路由模型物化与配置解析。
- `src/plugin_shell.rs` — dylib 壳。

## 数据流与状态机

- route profile 解析 → transcript 折叠（所有 fr 路由 `supportsMidConvoSystemMessages=false`）→ history transform → 协议转换 → 参数装配 → SSE → 翻译为流 → 结算。
- Responses 协议在每个 item 边界关块；Completions 按 chunk 增量累积。

## 失败路径与不变量

- 无目录：不得凭空生成模型条目；路由缺能力时在装配期拒绝。
- 工具调用参数走宽松 JSON 解析（dsh patched 语义）；任何宽松都必须可回放。
- 错误体归一化保留 provider 原文至 4000 字符展示上限（超出截断）；错误 code 逐字。
- 溢出检测覆盖三类：错误文本族、静默 stop 超窗、零输出 length stop 且输入 ≥ 窗口 99%。
- 生产装配必须给 `attachments` 注入 `WireAttachmentRead`（`attachments` wire 的 `METHOD_READ_IMAGE_REQUEST`）；缺它时即使 route 声明 `image`，任何含图请求也会以 `UNSUPPORTED_CONTENT`（`fr-llm-openai image input requires the durable attachment service`）拒绝。

## 测试与合约

- `cargo test -p fr-llm-openai`。
- e2e：`cargo test -p fr --test provider_wiring`。
- 主合约：`task-req-fr-llm-provider.spec.md`（REQ-FR-LLM）。
