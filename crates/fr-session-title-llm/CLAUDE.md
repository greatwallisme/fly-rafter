# fr-session-title-llm（crates/fr-session-title-llm/）

模型型 session-title provider 的共享执行策略：路由解析、输入/ token/时间边界、精确辅助请求日志、流组装。

## 形态与契约

- 形态：纯 rlib 支撑件；不依赖 dougong-abi，无插件导出。
- 宿主 seam：调用方实现两组 seam——LLM generation pull trio 与 session-log append。

## 关键文件

- `src/lib.rs` — 执行策略与 seam 契约（dsh `session-title-llm` 包 1:1）。

## 数据流与状态机

- route 解析在本 crate（`resolve_route`）→ 套用输入/token/时间边界 → 发起辅助 LLM 请求（精确记录请求事实）→ 拉取流 → 返回 `blocks`/`finish`/`model`；最终文本与标题由 provider 提取。
- 标题措辞、长度目标、reasoning 选择与输出解释属于各 provider，不在本 crate。

## 失败路径与不变量

- 本 crate 不得替 provider 决定标题语义；只提供执行政策。
- 辅助请求必须精确落日志（不可采样/省略）。
- 边界超限按策略失败，不重试放大请求。

## 测试与合约

- `cargo test -p fr-session-title-llm`。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION-24）。
