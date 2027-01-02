# fr-feedback（crates/fr-feedback/）

反馈面：message + session（附录 v3 §8.5/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：messageFeedback、sessionFeedback。
- inject：`storage-domain`, `session-persistence`, `agent`。
- listen：无。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、方法分派、激活期声明 `feedback/message-put` / `feedback/message-delete`（`feedback/record` 归 `fr-commands` 声明）。
- `src/engine.rs` — 反馈引擎（dsh 0.4 `message-feedback-live-sessions`）：messageFeedback list/put/delete 的 live 会话解析（live 直通；冷普通会话经存储路由 `agent#resume`；子代理归属 `session/agent-busy`）、折叠与版本闸、sessionFeedback record；经 `session-persistence` 读 `SESSION_READ`、写 `SESSION_APPEND` 并 `SESSION_FLUSH`。

## 数据流与状态机

- messageFeedback：每次操作先 `resolve_live`（dsh `liveSession`），再读 live 日志折叠 `feedback/message-put` / `feedback/message-delete`；首次 put 的 `ifVersion` 为 null，后续按当前版本做乐观并发；每次 put/delete（含匹配 no-op 与 absent delete）追加后等待 `SESSION_FLUSH`（`participated=false` 报 `message-feedback: no durability listener participated for live session '<id>'`）；版本 token 为纯 UUID；sessionFeedback 只对 live 会话追加 `feedback/record`（不 flush，dsh `recordFeedback` 同形）。
- 目标不存在、版本失配、rating/note 非法等以 dsh 值形状错误返回；live 解析失败经失败通道报 `session/not-found` / `session/agent-busy` / `gateway/internal`（fr-web-api 适配器映射为同名 RPC code）；`/feedback` 命令面在 `fr-commands`。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名/方法常量取自 `fr-wire::services`；descriptor 静态边与附录 §9.1 行表一致。
- 日志读取/追加/flush 失败经错误体返回；note 长度受 `max-note-bytes` 配置帽约束。
- 冷写/冷读路径已移除（dsh 0.4 同形）；`feedback/committed` 事件不存在。

## 测试与合约

- `cargo test -p fr-feedback`（engine 折叠/版本闸/live 解析/flush/壳分派单测）。
- 合约：REQ-FR-WEB（`specs/generated/task-req-fr-web-w5e3-components.spec.md` 的反馈面；装配常量见 `task-req-fr-web-w0-assembly.spec.md`）。
