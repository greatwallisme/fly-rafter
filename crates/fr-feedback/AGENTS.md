# fr-feedback（crates/fr-feedback/）

反馈面：message + session（附录 v3 §8.5/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：messageFeedback、sessionFeedback。
- inject：`storage-domain`, `session-persistence`, `agent`。
- listen：无。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、方法分派、激活期声明 `feedback/message-put` / `feedback/message-delete`（`feedback/record` 归 `fr-commands` 声明）。
- `src/engine.rs` — 反馈引擎：messageFeedback list/put/delete 的折叠与版本闸、sessionFeedback record；经 `session-persistence` 写 live/cold 日志、经 `agent` 判 live。

## 数据流与状态机

- messageFeedback：按 session 读日志（live 走 `SESSION_APPEND`，冷会话走 `PERSISTED_COLD_READ` / `PERSISTED_COLD_APPEND`）折叠 `feedback/message-put` / `feedback/message-delete`；首次 put 的 `ifVersion` 为 null，后续按当前版本做乐观并发；sessionFeedback 追加 `feedback/record`。
- 目标不存在、版本失配、rating/note 非法等以 dsh 值形状错误返回；`/feedback` 命令面在 `fr-commands`。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名/方法常量取自 `fr-wire::services`；descriptor 静态边与附录 §9.1 行表一致。
- 日志读取/追加失败经错误体返回；note 长度受 `max-note-bytes` 配置帽约束。

## 测试与合约

- `cargo test -p fr-feedback`（engine 折叠/版本闸/冷写与壳分派单测）。
- 合约：REQ-FR-WEB（`specs/generated/task-req-fr-web-w5e3-components.spec.md` 的反馈面；装配常量见 `task-req-fr-web-w0-assembly.spec.md`）。
