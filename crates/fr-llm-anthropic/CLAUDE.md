# fr-llm-anthropic（crates/fr-llm-anthropic/）

Anthropic provider：`anthropic-messages` wire 协议，路由手工声明。

## 形态与契约

- 形态：cdylib 插件（ABI v10）+ rlib 行为库。
- provide：`llm-anthropic`。
- inject：`llm`, `attachments`, `fs`。
- listen：无。
- 无内置目录；tool-update 能力缺席；OAuth stealth 面按 `sk-ant-oat` 值检测逐字（D15-a）。

## 关键文件

- `src/adapter.rs` — 协议执行壳（一次捕获 profiles，拒绝路由不具备的开关）。
- `src/compat.rs` — `ANTHROPIC_COMPAT_GATE`：七个可开开关，六个 withheld 名称。
- `src/params.rs` — `buildParams` / `streamSimple` 请求构造。
- `src/sse.rs` — pi-ai 的 anthropic-messages SSE 解码器（非 WHATWG 通用解析器）。
- `src/translate.rs` — 六类 wire 事件的合并翻译。
- `src/convert.rs` / `src/history_transform.rs` / `src/transcript.rs` — 历史转换与折叠。
- `src/settle.rs` / `src/overflow.rs` / `src/estimate.rs` — 终态分类、溢出、token 估算。
- `src/models.rs` / `src/config.rs` — 路由模型物化与配置解析。
- `src/plugin_shell.rs` — dylib 壳。

## 数据流与状态机

- profile 解析 → transcript 折叠 → history transform → wire 消息转换 → 参数构造 → SSE → 事件翻译 → 结算。
- 六类事件按序消费；tool-call id 过长时用 cyrb53 变体哈希缩短。

## 失败路径与不变量

- withheld 开关不得被手工路由打开；打开即装配错误。
- 无目录：不得生成模型条目。
- 错误分类按文本 pattern 族；code 逐字，措辞可适配（Q76-B）。
- 溢出检测用 pattern 族与窗口阈值；仅 max-tokens 钳制使用 3.5 chars/token + 4096 安全边距。
- 生产装配必须给 `attachments` 注入 `WireAttachmentRead`（`attachments` wire 的 `METHOD_READ_IMAGE_REQUEST`）；缺它时即使 route 声明 `image`，任何含图请求也会以 `UNSUPPORTED_CONTENT`（`fr-llm-anthropic image input requires the durable attachment service`）拒绝。

## 测试与合约

- `cargo test -p fr-llm-anthropic`。
- e2e：`cargo test -p fr --test provider_wiring`。
- 主合约：`task-req-fr-llm-provider.spec.md`（REQ-FR-LLM）。
