spec: task
name: "会话持久化 SQLite 后端实现与切换（Phase 5）"
tags: [requirements, session, persistence, sqlite, backend, phase5]
satisfies: [REQ-FR-SESSION]
---

## Intent

按 Phase 2 决策（`doc/review/2026-12-28-session-persistence-backend-decision.md`）为 `fr-session-data-persisted` 实现 SQLite 会话持久化后端并支持按行配置切换：`backend: zstd|sqlite`（默认 `zstd`），SQLite 使用 dsh `session-persistence-sqlite` v3 schema（`segments`/`segment_paths`/`sessions`/`cold_segments`/`events`、触发器、生成列、视图、派生表与 `derivations` 注册表）、WAL + `busy_timeout` 多进程写、每会话单写者、fork 共享父段、冷归档/恢复、JSONL 首次打开导入（源文件保留）、`recovery: replace|report`、`PRAGMA optimize`/`VACUUM` 维护、导出/导入与删除能力报告（SQLite `delete: false`）。默认后端保持 zstd，SQLite 通过 patch 显式启用。

## Decisions

- 配置 MUST：`fr-session-store` 行新增 `backend`（`zstd`|`sqlite`，默认 `zstd`）、`compression`（`zstd`|`none`，默认 `zstd`）、`sqlite` 子对象（`busy-timeout-ms` 默认 5000、`recovery` 默认 `replace`、`cold-after-days` 默认 30 且 ≤36500、`compression` 默认 `zstd`、`list-concurrency` 默认 3，独立于顶层）；非法取值在配置解析与 `fr-schema` 校验处拒绝；默认 `zstd` 行为不变。
- 路径 MUST：数据库位于 `<root>/.segments/sessions.sqlite`，冷归档目录位于 `<root>/.segments/sessions.sqlite.cold/`，路由记录位于 `<root>/.segments/<sha256(sessionId)>.json`。
- 打开 pragma MUST：`PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL; PRAGMA page_size = 16384; PRAGMA journal_size_limit = 67108864; PRAGMA temp_store = MEMORY;` 后 `PRAGMA journal_mode = WAL`（busy 时在 `busy_timeout` 内重试）；`busy_timeout` 可配置。
- schema MUST：空库执行 dsh v3 schema 原样并写入 `application_id = 0x44535043`、`user_version = 3`；v1→v2（frames→events）与 v2→v3（冷存储）升级步骤按 dsh 迁移链执行；外来应用、更新版本、缺表或升级失败 MUST 以 `Format`/`Upgrade` 拒绝且不改动文件。
- 事件行 MUST：每事件一行（`segment_id`/`seq`/`type`/`time`/`surface_op`/`source_seqs`/`ignorable`/`codec`/`data`）；`data` 为 JSON 文本（codec 0）或 zstd 帧（codec 1，≥1024 字符且压缩更小时）；冷归档行 codec 254；不可读占位行 codec 255；读取按行解码并校验 v4 准入与连续性。
- 派生表 MUST：维护 `llm_calls`/`tool_calls`/`tool_results`/`compactions` 四张表、`session_*` 视图与 `session_tools` 视图；`derivations` 注册表记录版本与重建游标；打开时安装缺失/过期表并分块重建落后表；`session_llm_calls`/`session_tools` 等视图返回正确行。
- 事务 MUST：写事务 `BEGIN IMMEDIATE`；每会话单写者（数据库级 + 工件级跨进程租约）；跨会话/跨进程写者通过 `busy_timeout` 串行化；锁超时映射为 `Locked` 且绝不替换数据库文件。
- fork MUST：子会话共享父会话已存储前缀（新 Segment 挂在父 Segment 的切点），continuation 写入新 Segment；子会话读取返回完整历史；`session_summary.inherited_count` 与 `session_events` 正确；SQLite 报告 `capabilities().delete == false` 且删除/预留删除以 `SESSION_DELETE_UNSUPPORTED` 措辞拒绝。
- 冷归档 MUST：`cold-after-days > 0` 时空闲且未共享的根段会话写入 `<archive>.jsonl.zst`（zstd level 12 + checksum、sha256、0o600），记录 `cold_segments` 并把事件 payload 迁为 codec 254；读取/打开时校验长度与 sha256、恢复 payload、删除 `cold_segments` 行与归档文件；归档目录在写入前创建。
- 恢复 MUST：`recovery: replace` 把不可读数据库、WAL/SHM、冷归档目录与路由记录移到 `.unreadable-<stamp>` 后创建空库；`recovery: report` 拒绝并保留原文件；锁不是损坏，永不替换。
- 导入/导出 MUST：首次打开/读取 SQLite 中不存在的 JSONL 会话时导入 SQLite 并保留源 JSONL 文件；`export_text` 输出 canonical JSONL，`import_jsonl` 导入后再次导出逐字节一致；撕裂尾部拒绝导入。
- 维护 MUST：关闭时执行 `PRAGMA optimize`；内部 `compact_storage` 在独立连接上执行 `VACUUM` + `wal_checkpoint(TRUNCATE)` 且保持会话可读；SQLite 后端支持多进程/多连接写者串行化。
- 依赖 MUST：`rusqlite = "=0.43.0"`（`bundled`）；无 `openssl-sys`/`native-tls`；`check-deps.py` 无新增重复依赖族（rusqlite 解析到 workspace 既有 hashbrown 0.17.1/smallvec 1.16.3）；musl 构建 `NEEDED` 仅 `libc.so`。

## Boundaries

### Allowed Changes
- crates/fr-session/**
- crates/fr-session-data-persisted/**
- crates/fr-session-store/**
- crates/fr-schema/**
- crates/fr-config/**
- Cargo.toml
- Cargo.lock
- doc/catalog/**
- doc/dependency-baseline.json
- doc/size-baseline.json
- doc/unwrap-baseline.json
- AGENTS.md
- crates/*/AGENTS.md
- specs/generated/task-req-fr-session-backend-phase5.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目或 turso-db 依赖
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得把 SQLite 设为默认后端；默认必须保持 `zstd`

## Completion Criteria

Scenario: SQLite 后端创建 v3 schema 并往返事件
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_creates_schema_and_round_trips_events
  假设 一个启用 sqlite 后端的空存储根
  当 创建会话、追加两轮事件、flush、close 并读回
  那么 读回 4 个事件；数据库 `application_id` 为 0x44535043、`user_version` 为 3；`segments`/`segment_paths`/`sessions`/`events`/`cold_segments`/`derivations` 表与 `session_events`/`session_summary`/`session_llm_calls`/`session_tools` 等视图存在；`session_events` 与 `session_summary.event_count` 均为 4

Scenario: SQLite 派生表记录模型调用与工具调用
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_derives_llm_tool_and_compaction_tables
  假设 一个含 assistant/message（带 usage 与 model source）、tool/call、tool/result（surfaceOp append 且 sourceEventSeqs 指向 tool/call）的合法会话
  当 写入 SQLite 并查询派生视图
  那么 `session_llm_calls` 的 provider/model/turn/step/input/output/cache_read 正确；`session_tools` 的 tool/result_seq/is_error/duration_ms 正确；`derivations` 四张表均已追平（cursor 为 NULL）

Scenario: 首次打开导入遗留 JSONL 并保留源文件
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_imports_legacy_jsonl_on_first_open_and_keeps_source
  假设 一个由 zstd 后端写入的 JSONL 会话
  当 以 sqlite 后端首次读取该会话
  那么 会话被导入 SQLite 且可读；源 `.jsonl.zstd` 文件仍存在；`list` 与 `stat` 返回该会话

Scenario: fork 共享父段并读取完整历史
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_fork_shares_parent_segment_and_reads_full_history
  假设 父会话已存储 4 个事件
  当 在边界 1 创建 fork 子会话并读回
  那么 子会话 `inheritedEventCount` 为 2、前两个事件等于父前缀；数据库存在一个 `parent_id IS NOT NULL` 的 Segment；`session_summary.inherited_count` 为 2；`session_events` 行数等于子日志长度；`capabilities().delete` 为 false 且预留删除以“不支持删除”拒绝

Scenario: 冷归档驱逐 payload 并在读取时恢复
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_cold_archive_evicts_and_restores_payloads
  假设 一个启用 `cold-after-days: 1` 的 SQLite 会话
  当 以两天后的时间运行归档扫描
  那么 `cold_segments` 有 1 行、事件 codec 为 254、归档目录有 1 个文件；随后读取会话恢复 payload、删除 `cold_segments` 行与归档文件

Scenario: 损坏数据库在 replace 模式下移开并重建
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_recovery_replace_moves_damaged_database_aside
  假设 一个已关闭的 SQLite 数据库文件被写入非数据库字节
  当 以 `recovery: replace` 打开该存储根
  那么 原文件被移到 `.unreadable-*` 旁路文件、新数据库被创建、原会话读取为 not found

Scenario: 损坏数据库在 report 模式下拒绝且保留文件
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_recovery_report_refuses_damaged_database
  假设 一个已关闭的 SQLite 数据库文件被写入非数据库字节
  当 以 `recovery: report` 打开该存储根
  那么 打开以损坏/数据库错误拒绝，原文件字节保持不变

Scenario: 锁超时报告 locked 且不替换数据库
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_locked_database_reports_locked_and_does_not_replace
  假设 另一个连接持有 `BEGIN IMMEDIATE` 写锁且 `busy-timeout-ms` 很短
  当 打开该存储根
  那么 返回 locked/busy 错误、数据库文件保留且无 `.unreadable-*` 文件；释放锁后重新打开成功

Scenario: 外来或更新版本 schema 被拒绝
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_refuses_foreign_or_newer_schema
  假设 一个 `application_id` 非本应用或 `user_version` 大于 3 的数据库
  当 以 sqlite 后端打开
  那么 分别以“belongs to another application”与“newer than version 3”拒绝

Scenario: 导出与导入往返逐字节一致
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_export_and_import_round_trip
  假设 一个 SQLite 会话
  当 导出 canonical JSONL 并导入到一个全新的 SQLite 存储根后再次导出
  那么 两次导出文本逐字节一致，导入后的会话可读且事件数相同

Scenario: 多连接写者串行化
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_multi_connection_writers_serialize
  假设 两个 SQLite 后端实例指向同一存储根
  当 两个线程并发创建并写入不同会话
  那么 两个会话均成功落库且 `list` 同时列出

Scenario: 显式压缩保持存储可读
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_compaction_keeps_store_readable
  假设 一个含会话的 SQLite 存储
  当 调用内部 `compact_storage`
  那么 压缩成功且会话仍可完整读取

Scenario: 大会话往返在预算内完成
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_large_session_round_trip_stays_within_budget
  假设 一个 2000 事件的合法会话
  当 写入 SQLite 并读回
  那么 读回 2000 个事件且耗时低于 60 秒

Scenario: 配置默认 zstd 并可选 sqlite
  Test:
    Package: fr-session-data-persisted
    Filter: sqlite_backend_config_defaults_to_zstd_and_selects_sqlite
  假设 默认后端配置与显式 sqlite 配置
  当 读取配置字段
  那么 默认 backend 为 zstd、sqlite 默认 busy-timeout 5000/recovery replace/cold-after-days 30；显式配置 backend 为 sqlite

Scenario: 行配置解析后端与 sqlite 子配置
  Test:
    Package: fr-session-store
    Filter: session_row_config_parses_backend_and_sqlite_settings
  假设 空配置、显式 sqlite 配置与多种非法配置
  当 解析行配置
  那么 默认值正确；显式 sqlite 字段逐一解析；省略的 sqlite compression/list-concurrency 保持各自默认值（zstd/3）；非法 backend/compression/recovery/cold-after-days/类型均拒绝

Scenario: SQLite 删除能力报告与拒绝
  Test:
    Package: fr-session-store
    Filter: capabilities_report_sqlite_deletion_unsupported_and_refuse_delete
  假设 一个启用 sqlite 后端的会话服务
  当 调用 capabilities、delete 与 reserve-deletion
  那么 capabilities 返回 `{"delete":false}`；delete 与 reserve-deletion 均以“不支持删除”拒绝

Scenario: schema 声明会话后端与 sqlite 设置
  Test:
    Package: fr-schema
    Filter: session_config_pins_root_backend_and_sqlite_settings
  假设 fr-session-store 的配置 schema
  当 校验默认配置、合法 sqlite 配置与非法取值
  那么 默认 backend/compression 为 zstd、list-concurrency 为 3；合法 sqlite 配置通过；非法 backend/recovery/cold-after-days/未知键被拒绝
