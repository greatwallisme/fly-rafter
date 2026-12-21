# fr-ssh-helper-runtime（crates/fr-ssh-helper-runtime/）

远程 POSIX SSH helper 可执行体与运行时（dsh `ssh-helper-runtime` + `ssh/src/helper.ts`/`helper-processes.ts` 行为；PRD 19.2 条 134/141）。

## 形态与契约

- 形态：rlib + bin `fr-ssh-helper`（非 cdylib）；`fr-ssh` 依赖以 `default-features = false` 链接；本地 provider 经共享 `fr-fs-domain`（文件系统域与策略围栏）以及 `fr-shell`/`fr-sandbox` 的 rlib 工作面包（`plugin` feature 关闭以隔离导出符号）；不再依赖 `fr-tools-builtin`。
- 协议：stdin/stdout 上运行的 `fr_ssh::protocol::RpcPeer` 服务端，严格首请求 `hello`，随后按方法分派 `fs.*`/`process.*`/`terminal.*`/`sandbox`/`executable`/`heartbeat`/`close`。
- 配置：无（部署/launch 参数经 hello 与进程启动传递）。

## 关键文件

- `src/helper.rs` — hello 校验与摘要、租约看门狗、信号/EOF 清理、请求分派与幂等 close。
- `src/fs_ops.rs` — `HelperFs`：本地 FsDomain 适配、target/policy/结果映射、8MiB 文本帽、128 pull text stream 子线程迭代与取消、fr 扩展 `fs.mkdir`。
- `src/process_ops.rs` — `RemoteProcesses`：每进程 0700 目录与 0600 Unix socket、per-stream 256-bit capability 监听与握手、prepared/started/done/wait/terminate 状态、collect 快照 RPC 与 spill、pipe/inherit 原始流、stdin 流、终端 PTY 与 activity 保守 unknown、完成缓存与释放。
- `src/sandbox_ops.rs` — `HelperSandbox`：fr-sandbox LocalSandboxProvider 的 confine 适配与 facts 映射。
- `src/bin/fr-ssh-helper.rs` — 可执行体入口（拒绝命令行参数、`fr-ssh-sandbox:` 错误前缀、退出码 127）。

## 数据流与不变量

- `fs.next`/`process.start` 等长操作由 RpcPeer 每请求线程执行，不阻塞其他请求；collect 输出以 done 最终快照为权威，快照通道失败不阻断进程收集。
- 所有进程/流/iterators 生命周期由记录拥有，helper close/EOF/租约过期/信号停止时统一终止并删除 root；清理失败聚合为 `SSH remote process cleanup failed` 而不假装静默。
- 结构偏差见 PRD 19.2 条 141：无 Node 运行时/嵌入 PTC worker、无 fd 7 control、同步 prepare/start 与 30s 预留关闭简化。

## 测试与合约

- `cargo test -p fr-ssh-helper-runtime --test ssh_direct`（真实 helper 可执行体 + fr-fs-ssh/fr-sandbox-ssh/fr-subprocess-ssh 服务端到端 5 条）。
- 主合约：`specs/generated/task-req-fr-ssh-ssh.spec.md`（REQ-FR-SSH）。
