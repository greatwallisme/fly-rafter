# fr-session-data-persisted（crates/fr-session-data-persisted/）

持久化 SessionData provider：在选定持久化后端上实现 `session-data` 服务（create/open/fork/State Map/导入导出）（dsh `session-data-persisted` 1:1），并承载 v4 JSONL+zstd 与 SQLite 两个物理后端。

## 形态与契约

- 形态：provider 库（rlib），由 `fr-session-store` 插件进程内组合；v4 JSONL 物理层复用 `fr_session::persist`（`pub use` 再导出）。
- 后端缝：`backend::{PersistedBackend, PersistedHandle, Reservation}`；`build_backend` 按 `BackendConfig { backend: zstd|sqlite, compression, list_concurrency, sqlite: SqliteSettings }` 选择 `JsonlBackend` 适配器或 `sqlite::SqliteBackend`。默认 `zstd`；SQLite 通过行配置 `backend: sqlite` 显式启用。
- 关键类型：`PersistedSessionDataService`（实现 `SessionDataService`）、`PersistedSessionData`/`ReadonlyPersistedSessionData`、`ServiceHandle`、`SharedVocabulary`。
- 后端操作：`list`/`stat`/`delete`/`cold_read*`/`export_text`/`request_header`/`cold_append`/`route_live`/`flush_session`/`append_suffix`/`close_session`/`close_all`/`has_writer`；删除成员 `capabilities`/`reserve_deletion`（令牌）/`reservation_delete`/`reservation_release`（令牌表跨句柄克隆共享）。
- fork 创建（两条 `create` 路径共用 `create_backend_handle`）：`check_fork_source`（`inherited == endSeq`，先于任何存储访问）→ flush 打开的父写入者 → `cold_read` 父会话（缺失/过短拒绝）→ 以父会话**已存储**前缀替换子会话内存前缀 → inherited marker → 重放校验；SQLite 后端以 `create_fork` 共享父段并只写 continuation，JSONL 后端写完整独立日志。
- 导入导出：`import_jsonl`（canonical JSONL → 物化 v4 工件，源文本不改；重复 id 拒绝）、`export_text`（均衡日志 + interrupted closers 的 canonical JSONL）。

## SQLite 后端（`src/sqlite/`）

- 路径：`<root>/.segments/sessions.sqlite`；冷归档 `<root>/.segments/sessions.sqlite.cold/`；路由记录 `<root>/.segments/<sha256(id)>.json`。
- 打开：`PRAGMA foreign_keys=ON; synchronous=FULL; page_size=16384; journal_size_limit=67108864; temp_store=MEMORY;` 后 `PRAGMA journal_mode=WAL`（busy 重试）；`busy_timeout` 可配置。
- schema：dsh v3 原样（`segments`/`segment_paths`/`sessions`/`cold_segments`/`events`、触发器、生成列、视图、`derivations` 注册表）；v1→v2（frames→events）与 v2→v3（冷存储）升级链；`application_id=0x44535043`、`user_version=3`。
- 事件行：每事件一行；`data` 为 JSON 文本（codec 0）或 zstd 帧（codec 1，≥1024 字符且压缩更小）；冷归档 codec 254；不可读占位 codec 255。
- 派生表：`llm_calls`/`tool_calls`/`tool_results`/`compactions` + `session_*` 视图 + `session_tools`；打开时安装/重建落后表（分块 500 事件）。
- 事务/并发：写事务 `BEGIN IMMEDIATE`；每会话单写者（数据库级 + 工件级跨进程租约）；跨连接/进程写者由 `busy_timeout` 串行化；锁超时映射 `Locked` 且不替换文件。
- 冷归档/恢复：`cold-after-days` 空闲根段会话写 zstd level 12 + checksum 归档（sha256、0o600），记录 `cold_segments` 并驱逐 payload；读取/打开时校验并恢复。
- 恢复：`recovery: replace` 把不可读数据库/WAL/SHM/冷归档/路由记录移到 `.unreadable-<stamp>` 后新建空库；`report` 拒绝并保留文件。
- 维护：关闭 `PRAGMA optimize`；内部 `compact_storage` 在独立连接执行 `VACUUM` + `wal_checkpoint(TRUNCATE)`。
- 删除：SQLite 报告 `capabilities().delete == false`，`delete`/`reserve_deletion` 以 `SESSION_DELETE_UNSUPPORTED` 措辞拒绝。
- 遗留导入：首次打开/读取 SQLite 中不存在的 JSONL 会话时导入 SQLite，源 JSONL 保留；撕裂尾部拒绝。

## 数据流与状态机

- `create`：`assert_live` → `check_session_log`（fork 时经 `prepare_fork_log` 取父会话已存储前缀、补 inherited marker 并重放 surface）→ `backend.create`/`create_fork` → `PersistedSessionData`（`stored_count = 0`，由 `flush`/store hook 写种子）。
- `open_write`：`assert_live` → `backend.open(Write)` → 读全量 → 补 interrupted closers → `check_session_log(Restore)` 补 restore marker → 只追加未存后缀 → `PersistedSessionData`。
- `open_read`：`assert_live` → `backend.open(Read)` → 读全量 → 关句柄 → 内存补 closers → `ReadonlyPersistedSessionData`（`persisted_event_count` = 存储事件数）。
- `hydrate`：临时 `ReadonlyArraySessionData` 播种 State Map 并折到日志末尾，返回刷新后的 rows。

## 失败路径与不变量

- 过期实例在存储访问前拒绝（`SESSION_DATA_SERVICE_UNAVAILABLE`）。
- 读打开校验失败归 `SESSION_DATA_CORRUPT`；写打开失败关闭句柄。
- 只实现 v4；物理层不变量（单行上限、世代命名、append 回滚）沿用 `fr-session` 的 `persist`。
- SQLite 锁不是损坏；`replace` 只处理不可读字节，`Format`/`Upgrade`/`Locked` 永不替换文件。

## 测试与合约

- `cargo test -p fr-session-data-persisted`（provider 往返/过期/fork/State Map/导入导出 + `sqlite::tests` 14 项：schema/派生/遗留导入/fork/冷归档/恢复/锁/schema 拒绝/导出导入/并发/压缩/大会话/配置）。
- 主合约：`specs/generated/task-req-fr-session-data-phase3.spec.md`、`specs/generated/task-req-fr-session-backend-phase5.spec.md`。
