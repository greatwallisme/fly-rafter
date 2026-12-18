# fr-session-title（crates/fr-session-title/）

日志驱动的会话标题服务：确定性回退、归一化截断、单槽 provider 注册、重命名钉住与刷新解钉、`title`/`titleInput` 投影。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`session-title`。
- inject：`session-persistence`, `session-projections`。
- listen：`session/created`, `session/disposed`, `session/event-title`。

## 关键文件

- `src/service.rs` — 服务核心（dsh `SessionTitleService` 1:1）：回退、caps、单槽注册、钉住/解钉。
- `src/normalize.rs` — UTF-8 安全截断与标题归一化（诊断文案逐字）。
- `src/types.rs` — 标题域纯类型（wire 形状 camelCase 逐字）。
- `src/plugin_shell.rs` — dylib 壳：激活期词汇声明、投影注册、服务臂与事件 marshal。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 空会话不产生标题；首个合格用户消息才触发 `ensure_fallback` → `session/title` → 投影可见。
- provider 生成成功 → 标题落 `session/title`（durable）→ 更新投影。
- 用户重命名 → 钉住；显式刷新 → 解钉并允许下一次 provider 结果覆盖。
- `session/title-llm-request` 记录辅助请求事实。

## 失败路径与不变量

- 单槽 provider：第二个注册必须被拒绝，不得静默覆盖。
- 截断必须 UTF-8 安全；caps 与诊断逐字对齐 dsh。
- 重命名钉住后，自动刷新不得覆盖用户选择。
- 本 crate 只依赖服务面，不直接读日志文件。

## 测试与合约

- `cargo test -p fr-session-title`。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION，REQ-FR-SESSION-24）。
