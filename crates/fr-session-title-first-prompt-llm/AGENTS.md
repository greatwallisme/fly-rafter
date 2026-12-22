# fr-session-title-first-prompt-llm（crates/fr-session-title-first-prompt-llm/）

session-title 的首条人类消息模型 provider：五行系统提示词、单行解析（去强调）、仅 stop 接受。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`fr-session-title-provider`。
- inject：`session-title`, `llm`, `session-persistence`。
- listen：无。

## 关键文件

- `src/provider.rs` — provider 核心（dsh 1:1）：五行系统提示词、JSON 消息框架、单行解析与强调剥离、stop-only 判定。
- `src/prompt.rs` — 生成的系统提示词常量（禁止手改；`scripts/source/sync-from-dsh.py title-prompt`）。
- `src/plugin_shell.rs` — dylib 壳：激活期向 session-title 注册（`automatic: 'first-prompt'`）、LLM/日志 seam、generate/cancel 服务臂。

## 数据流与状态机

- 激活 → 向 session-title 服务注册 provider；首条人类消息只登记 pending，匹配的 `request/header` 到达后才调用 provider generate（显式 refresh 例外）。
- 生成：取首条人类消息 → JSON 框架 → 选择 route 支持的最低 reasoning effort → LLM 流 → 组装文本。
- 接受条件：自然 stop 且输出可解析为单行标题；否则本轮不产出标题。

## 失败路径与不变量

- 只接受自然 stop；错误/截断/空输出一律不产出标题，不猜测。
- 输出解析必须剥离强调标记；只取一行。
- 系统提示词必须脚本抽取，禁止手抄；provider 不得自行改写措辞。

## 测试与合约

- `cargo test -p fr-session-title-first-prompt-llm`。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION-24）。
