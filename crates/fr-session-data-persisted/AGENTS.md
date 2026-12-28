# fr-session-data-persisted（crates/fr-session-data-persisted/）

持久化 SessionData provider：在 JSONL 后端上实现 `session-data` 服务（create/open/fork/State Map/导入导出）（dsh `session-data-persisted` 1:1）。

## 形态与契约

- 形态：provider 库（rlib），由 `fr-session-store` 插件进程内组合；v4 JSONL 物理层复用 `fr_session::persist`（`pub use` 再导出）。
- 关键类型：`PersistedSessionDataService`（实现 `SessionDataService`）、`PersistedSessionData`/`ReadonlyPersistedSessionData`、`ServiceHandle`、`SharedVocabulary`。
- 后端操作：`list`/`stat`/`delete`/`cold_read*`/`export_text`/`request_header`/`cold_append`/`route_live`/`flush_session`/`append_suffix`/`close_session`/`close_all`/`has_writer`。
- 导入导出：`import_jsonl`（canonical JSONL → 物化 v4 工件，源文本不改；重复 id 拒绝）、`export_text`（均衡日志 + interrupted closers 的 canonical JSONL）。

## 数据流与状态机

- `create`：`assert_live` → `check_session_log`（fork 时补 inherited marker 并重放 surface）→ `backend.create` → `PersistedSessionData`（`stored_count = 0`，由 `flush`/store hook 写种子）。
- `open_write`：`assert_live` → `backend.open(Write)` → 读全量 → 补 interrupted closers → `check_session_log(Restore)` 补 restore marker → 只追加未存后缀 → `PersistedSessionData`。
- `open_read`：`assert_live` → `backend.open(Read)` → 读全量 → 关句柄 → 内存补 closers → `ReadonlyPersistedSessionData`（`persisted_event_count` = 存储事件数）。
- `hydrate`：临时 `ReadonlyArraySessionData` 播种 State Map 并折到日志末尾，返回刷新后的 rows。

## 失败路径与不变量

- 过期实例在存储访问前拒绝（`SESSION_DATA_SERVICE_UNAVAILABLE`）。
- 读打开校验失败归 `SESSION_DATA_CORRUPT`；写打开失败关闭句柄。
- 只实现 v4；物理层不变量（单行上限、世代命名、append 回滚）沿用 `fr-session` 的 `persist`。

## 测试与合约

- `cargo test -p fr-session-data-persisted`（provider 往返/过期/fork/State Map/导入导出）。
- 主合约：`specs/generated/task-req-fr-session-data-phase3.spec.md`。
