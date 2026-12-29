# fr-fs-domain（crates/fr-fs-domain/）

共享文件系统域 rlib：`fs_types`（错误/目标/结果词表）、`fsio`（本地 IO 原子写入/探测/有界读取）、`fence`（按次策略围栏）、`fs_domain`（本地+sandbox+远程 `RemoteFs` 组合域与 `fs` wire 面）。

## 形态与契约

- 形态：纯 rlib（非插件），无 dougong ABI 依赖；被 `fr-tools-builtin` 与 `fr-ssh-helper-runtime` 共同消费。
- 依赖方向：`fr-fs-domain` → `fr-fs-util`（有界读取）、`fr-sandbox`（可写根与模式解析）、`fr-wire`（base64 与 `fs` 服务常量）、`serde`/`serde_json`/`uuid`。
- `FsDomain::serve(plugin_name, method, payload)` 的 `describe` 回复使用调用方传入的 plugin 名，不在共享 crate 内硬编码宿主插件名。
- `fr-tools-builtin` 在 crate 根 `pub use fr_fs_domain::{fence, fs_domain, fs_patch, fs_types, fsio};` 保持既有 `fr_tools_builtin::fs_domain::...` 等公共路径不变。
- 观察门（observation policy）仍属于 `fr-tools-builtin`；本 crate 只承载文件系统域与围栏执法点。

## 关键文件

- `src/fs_types.rs` — `FsError`/`FsErrorCode`/`FsTarget`/`FsInfo`/写读结果等 wire 词表。
- `src/fsio.rs` — 本地文件探测、原子写入/编辑、有界读取（`fr_fs_util::read_bounded`）。
- `src/fence.rs` — `checked_target`/`is_path_under` 与 `read-only`/`workspace-write`/`danger-full-access` 策略执法。
- `src/fs_patch.rs` — dsh `fs-patch` 端口：Codex 风格补丁解析（`parse_patch`）与纯文本 hunk 应用（`apply_hunks`）。
- `src/fs_domain.rs` — `FsDomain`（含 `patch_text`/`delete_file`/`move_file`）、`FsDomainConfig`、`StandingPolicy`、`RemoteFs` 与 `fs` wire 面；测试在 `src/fs_domain/tests.rs`。
- `src/fs_domain/tests.rs` — 域与 wire 面单测。

## 测试与合约

- `cargo test -p fr-fs-domain`。
- `cargo test -p fr-tools-builtin` 与 `cargo test -p fr-ssh-helper-runtime --test ssh_direct` 验证消费者行为不变。
