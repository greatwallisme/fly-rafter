# fr-fs-util（crates/fr-fs-util/）

纯 std 的有界文件读取 helper：`read_to_string_bounded` / `read_bounded` 与 [`BoundedReadError`]，集中分级上限常量（配置/设置 ≤ 8 MiB、工具读/compaction/快照 ≤ 64 MiB、session 单行另设）。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件），无依赖。
- 先 `metadata().len()` 预检，再以 `take(max_bytes + 1)` 读取；超限返回 `TooLarge`（不整读大文件）。
- 常量：`CONFIG_LIMIT`/`SETTINGS_LIMIT` 8 MiB；`TOOL_READ_LIMIT`/`COMPACTION_SNAPSHOT_LIMIT`/`SESSION_SNAPSHOT_LIMIT`/`SESSION_LINE_LIMIT` 64 MiB；`ARTIFACT_READ_LIMIT` 512 MiB（SSH helper 工件哈希）。
- 缺失/权限/目录等保留 `io::Error` 与调用方上下文；非 UTF-8 返回 `NotUtf8`；`into_io`/`From<BoundedReadError> for io::Error` 保留 Io 源错误类型。
- `From<BoundedReadError> for String` 便于既有 `Result<_, String>` 调用点迁移。

## 测试与合约

- `cargo test -p fr-fs-util`（超限/缺失/非 UTF-8/目录/符号链接）。
