# fr-ssh（crates/fr-ssh/）

OpenSSH 连接插件与共享 SSH wire 运行时（dsh `packages/ssh/ssh` 1:1 行为；PRD 19.2 条 134/141）。

## 形态与契约

- 形态：cdylib+rlib（ABI v11）；默认 `plugin` feature 导出 `fr-ssh` DSO，rlib 消费者以 `default-features = false` 关闭导出表。
- provide：`ssh`；inject：空；listen：空。
- 服务方法：0 describe / 1 hello / 2 ptcLaunch / 3 requestStart / 4 requestPoll / 5 requestCancel / 6 streamAddress / 7 streamRelease（常量在 `fr_wire::services::ssh`）。
- 行 config kebab-case（必填 `host`/`launch`/`helper`/`helper-hash`/`workspace`）：`request-timeout-ms`(30000) / `max-frame-bytes`(64MiB, 上限同) / `max-pending`(128, 上限同) / `lease-ms`(30000, 3000..=600000)；`launch.kind` 为 `node-script`（含成对 `bootstrap-path`+`bootstrap-hash`）或 `executable`。

## 关键文件

- `src/config.rs` — Config 解析/校验（host 别名语法、绝对路径、SHA-256 形态、成对 bootstrap、上下界）。
- `src/protocol.rs` — 4 字节大端长度 + JSON 帧（request/result/error/cancel）、按方法分类容量（ordinary/heartbeat/close/process.terminate/fs.streamClose）、取消/超时/EOF 语义。
- `src/schemas.rs` — helper 严格 schema（camelCase wire）：hello/target/info/policy/spawn/prepared/done/snapshot/foreground/activity/sandbox facts。
- `src/security.rs` — capability 派生 HKDF-SHA256 互证握手 + AES-256-GCM 认证记录流水（TLS-PSK 的可审计替代，PRD 19.2 条 141(a)）。
- `src/connection.rs` — OpenSSH master 生命周期、launch 命令与 argv、hello/digest 校验、心跳、stream 转发地址/释放、dispose 清理；`connect_direct` 供验收测试直连 helper。
- `src/client.rs` — provider 插件经 HostLink 调 `ssh` 服务的同步桥（start/poll 轮询、stream address/release、结构化错误解析）。
- `src/plugin_shell.rs` / `src/export.rs` — 激活校验、请求 handle 表、DSO 壳与导出表。

## 数据流与不变量

- 激活期同步启动连接并完成 hello/digest 校验，失败即拒绝激活；服务处理器只操作 handle 表，远端等待由 worker 线程承担，不持实例锁等待。
- 请求超时/取消发送 cancel 帧且保持 pending 配额至远端回复；从不自动重放可能已执行的远端变更；连接失败使全部待决操作进入 unknown-outcome 错误。
- stream capability 仅经认证管理 RPC 下发；数据流握手校验双方 HMAC 证明后才进入 AES-256-GCM 记录层，错误 capability/原始字节永不进入记录层。
- dispose 幂等：尽力发送 close、关闭所有 forwarding、终止 master、移除临时目录。

## 测试与合约

- `cargo test -p fr-ssh`（config/security/protocol/plugin_shell 单测 9 条）。
- 端到端直连 helper：`cargo test -p fr-ssh-helper-runtime --test ssh_direct`。
- 主合约：`specs/generated/task-req-fr-ssh-ssh.spec.md`（REQ-FR-SSH）。

## 0.4 对齐（Phase 9 切片 2）
- `SSH_PROTOCOL_VERSION = 3`（客户端/helper/嵌入 PTC worker 共享）；exec-host 协议 1.0 不在 fr-ssh（无 exec-host 包，多主机随后续切片）。
