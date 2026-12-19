# fr-fs-ssh（crates/fr-fs-ssh/）

远程文件系统提供者插件（dsh `packages/ssh/fs-ssh` 1:1 行为；PRD 19.2 条 134/141）。

## 形态与契约

- 形态：cdylib 插件（ABI v10），默认 `plugin` feature 导出 `fr-fs-ssh`；provide `fs-ssh`；inject `ssh`；listen 空；配置为空对象（未知键拒）。
- 服务方法：0 describe / 1 resolve / 2 stat / 3 lstat / 4 readText / 5 streamOpen / 6 streamNext / 7 streamClose / 8 readBytes / 9 readByteRange / 10 listDir / 11 writeText / 12 editText / 13 mkdir / 14 watch（`fr_wire::services::fs_ssh`）。
- 接线：setup grant `builtin-tools` 调 `fs-ssh`（fr-tools-builtin 行 `fs-backend: ssh` 时其 FsDomain 经 `RemoteFs`/`WireRemoteFs` 委托本服务）。

## 关键文件

- `src/service.rs` — 方法分派与 fr↔helper schema 转换：target snake↔camel、policy snake→camel、写 intent kebab→camel、edit、Write/Edit outcome 与 FsKind/PathKind 往返、13 码 FsError 结构化错误保留。
- `src/plugin_shell.rs` / `src/export.rs` — HostLink/ServiceCaller 桥、grant 校验、结构化错误体与 DSO 壳。

## 数据流与不变量

- watch 不发起 RPC，直接以 `Filesystem watching is not supported by this provider.`（FS_IO_ERROR）拒绝。
- helper 错误码未知时降级 FS_IO_ERROR；传输失败不重试可能已提交的写/编辑；流 close 失败吞掉（与 dsh 对齐），结束自然 done 后不额外 close。
- Worker 模式：provider 服务处理器经 `ssh` 服务的 requestStart/poll 桥等待，`ssh` 插件自身不持实例锁执行远端等待。

## 测试与合约

- `cargo test -p fr-fs-ssh`（描述符单测）与 `cargo test -p fr-ssh-helper-runtime --test ssh_direct fs_provider_guards_mutations_and_streams_remote_files`。
- 主合约：`specs/generated/task-req-fr-ssh-ssh.spec.md`（REQ-FR-SSH）。
