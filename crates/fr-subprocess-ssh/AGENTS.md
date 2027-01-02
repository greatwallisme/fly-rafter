# fr-subprocess-ssh（crates/fr-subprocess-ssh/）

远程子进程与终端提供者插件（dsh `packages/ssh/subprocess-ssh` 1:1 行为；PRD 19.2 条 134/141）。

## 形态与契约

- 形态：cdylib 插件（ABI v11），默认 `plugin` feature 导出 `fr-subprocess-ssh`；provide `subprocess-ssh`；inject `ssh`；listen 空；配置为空对象。
- 服务方法：0 describe / 1 spawn / 2 read / 3 wait / 4 terminate / 5 resolveExecutable / 6 write / 7 closeStdin / 8 waitOutput / 9 dispose / 10 hostExit；terminal 段 100 environment / 101 spawn / 102 write / 103 resize / 104 inspect / 105 activity / 106 signal / 107 terminate / 108 done / 109 read（`fr_wire::services::subprocess_ssh`）。
- 接线：setup grant `shell` 调 `subprocess-ssh`（fr-shell 行 `execution-backend: ssh` 时 subprocess 面 1–10 转发本服务，LocalExecutor/SandboxExecutor 经 `remote.rs` 的 ManagedProcess/OutputSource 镜像执行）。

## 关键文件

- `src/service.rs` — 完整服务实现：fr WireSpawnSpec 解析→helper spawn schema、prepare/stream 连接/start、collect 远端镜像（base/total/UTF-8 替换/非法坐标与回退检测/最终 done 快照与 spill）、stdin 流线程、monitor 线程、wait 超时切片、terminate/dispose/hostExit、terminal prepare/PTY 输出尾保留 4MiB 与 terminal 方法组。
- `src/plugin_shell.rs` / `src/export.rs` — HostLink/ServiceCaller 桥、stream prepare/release 闭包、grant 校验、结构化错误体与 DSO 壳。

## 数据流与不变量

- helper spawn/连接/启动失败释放 forwarding token 并尽力 terminate 预留；collect 模式配置与 done 返回不匹配时终止进程并拒绝 `SSH helper returned mismatched output collection modes`。
- 写入/关闭非 streamed stdin、未知 handle、已关闭 stdin 均按逐字错误拒绝；dispose 释放全部 forwarding token；hostExit 尽力终止全部远端 handle。
- 结构偏差见 PRD 19.2 条 141：内部 provider 服务面、同步 spawn 语义、无 fd 7 control、fr-shell 终端后端仍本地。

## 测试与合约

- `cargo test -p fr-subprocess-ssh`（描述符单测）与 `cargo test -p fr-ssh-helper-runtime --test ssh_direct subprocess_provider_collects_streams_stdin_and_cancel` / `terminal_provider_runs_remote_pty_and_environment`。
- 主合约：`specs/generated/task-req-fr-ssh-ssh.spec.md`（REQ-FR-SSH）。

## Phase 10.5 流式管道

- stdio 输出模式支持 `"pipe"`（`OutputKind::Pipe`）：helper 的 raw stdout/stderr 流由 `fr_shell::subprocess::PipeChannel` 承接（复用 fr-shell 的有界背压通道），`METHOD_READ_STREAM`（11）返回 `{data: base64, eof}`；`dispose` 关闭通道，spawn 缺 stream 端点按 omitted stream 拒绝。
