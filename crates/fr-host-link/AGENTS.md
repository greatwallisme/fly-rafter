# fr-host-link（crates/fr-host-link/）

跨插件壳共享的宿主 vtable 链接支撑件：`Vtable(pub HostExports)` + `HostLink`，集中唯一的 `Send`/`Sync` 安全论证与 `read_host_slice` 空指针/零长度规则。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件）；仅依赖 `dougong-abi` 与 `fr-wire`（缓冲常量 + `call_growable`）。
- `unsafe impl Send/Sync` 仅落在 `Vtable`（唯一安全论证），`HostLink` 持有 `Vtable` 自动满足 Send/Sync。
- 安全契约（dougong-abi v10+）：所有 vtable 入口允许任意插件线程并发调用；vtable 副本在本次激活 `teardown` 返回前有效；`teardown` 之后调用是 UB。
- 方法面：`require`/`require_with_initial`/`require_status`/`require_raw`（经 `fr_wire::outbound::call_growable` 增长缓冲，超限文案统一）、`emit`/`emit_checked`、`grant`、`watch`、`dispatch`，以及只读探测 `caller_activation`/`self_activation`/`activation_alive`。
- `unsafe fn read_host_slice`：集中处理空指针/零长度，避免各 shell 复写 `from_raw_parts`。

## 测试与合约

- `cargo test -p fr-host-link`。
