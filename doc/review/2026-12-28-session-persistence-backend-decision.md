# 会话持久化后端选型决策：SQLite（rusqlite bundled） vs Turso-db（2026-12-28）

> 阶段：Phase 2（Turso-db 验证与日志持久化选型，spike）
>
> 分支：`spike/turso-db-verify`（off `develop`）；spike 代码与原始结果保留在该分支的 `spike/session-persistence/`，不进入 workspace、不合入 `develop`。
>
> 输入：`doc/review/2026-12-28-dsh-update-review.md`（Part II §4.1/§4.2、§5 M0、Q7–Q24）、dsh `packages/session/session-persistence-sqlite`（v3 schema/README）、dsh `packages/session-search/session-search-sqlite`（schema/README）、`crates/fr-session/src/persist/*`、Turso 官方文档（`docs/manual.md`、`docs/fts.md`、`docs.turso.tech`）。
>
> **结论：选择 SQLite（`rusqlite = "=0.43.0"` + `bundled`，SQLite 3.54.1）作为会话持久化与 Session Search 的 DB 后端；`zstd` JSONL 保留为默认后端；不采用 turso-db。**

## 1. 背景与范围

Phase 2 的目标是验证两条 DB 后端路线并选定其一（若两者均不可行则保留 `zstd` 并报告）：

- **Turso-db**：`turso = "=0.9.0-pre.10"`，MVCC（`PRAGMA journal_mode='mvcc'` + `BEGIN CONCURRENT`）、dsh-like schema 适配、Tantivy 系 FTS、单进程锁、实验开关、JSONL 导入、大会话性能、musl/静态链接/依赖基线。
- **SQLite**：`rusqlite = "=0.43.0"`（`bundled`，SQLite 3.54.1）、dsh v3 schema 原样、WAL、并发/多进程、FTS5、性能、musl/静态链接/依赖基线。

Phase 2 计划明确「先验证 turso-db 并选定日志持久化后端（sqlite 或 turso-db）」，此前「必须 turso-db MVCC」的预设由本次验证结果优先裁决（见 `.planning/2026-12-28-dsh-0-4-parity-implementation/findings.md`）。本决策取代 review 文档中 Q7/Q8/Q9/Q13/Q15/Q19/Q20/Q21/Q22/Q25 的 turso 预设，后续 Phase 3/5/6 按本决策落地。

> 方法说明：第一轮 turso spike 按 SQLite 习惯编写（手写 `BEGIN CONCURRENT`/`COMMIT`、逐条 `execute`、只测 SQLite 式行为），遗漏了 turso 官方文档中的 MVCC/FTS 限制与 Rust API 用法。第二轮按 Turso 官方 `docs/manual.md` / `docs/fts.md` 重做：改用 `Transaction`/`transactional_batch`/`prepare_cached`/`busy_timeout`/`read_only`，并补测 MVCC+FK 并发异常、MVCC 文件的外部 SQLite 可见性、FTS 事务内可见性、`WITHOUT ROWID`+索引、savepoint、checkpoint 阻塞、journal mode 切换、`PRAGMA optimize`、`MATCH` 操作符、逐列 tokenizer、索引方法开关、`PRAGMA` 默认值等。以下结果均为第二轮（35 项 turso 检查 + 12 项 SQLite 检查）的实测。

## 2. 验证环境与方法

| 项 | 值 |
| --- | --- |
| 主机 | Linux x86_64（本机开发机） |
| 工具链 | `rustc 1.99.1` / `cargo 1.99.1`；`x86_64-unknown-linux-musl` target + `scripts/build/musl-linker.sh` |
| Turso | `turso = "=0.9.0-pre.10"`，`default-features = false`，`features = ["fts", "simd"]`（不启用 `sync`/`tls-aws-lc`/`mimalloc`） |
| SQLite | `rusqlite = "=0.43.0"`，`features = ["bundled"]`（SQLite 3.54.1，`libsqlite3-sys 0.40.0`） |
| Spike 位置 | `spike/session-persistence/{turso-spike,sqlite-spike}`（独立 crate，不加入 workspace） |
| 负载 | 11,000 事件 / 25,938,300 B JSONL / 8,800 条可搜索文档；≥1024 字符的事件按 dsh 规则用 zstd 压缩为 `codec=1`，其余 `codec=0` |
| 并发负载 | 8 连接 × 50 次插入（不同 segment）；同 `(segment_id, seq)` 冲突重试；4 连接 × 10 次 FTS 写入 |
| 运行方式 | release 构建；GNU 与动态 musl 各跑一遍；每次运行输出 `[PASS]/[FAIL]` 与 `report.json` |

复现命令（在 `spike/session-persistence/` 下）：

```bash
cd turso-spike && cargo run --release -- /tmp/fr-persistence-spike/turso-data
cd sqlite-spike && cargo run --release -- /tmp/fr-persistence-spike/sqlite-data

# 动态 musl（与 fr 发布构建同参数）
RUSTFLAGS="-C target-feature=-crt-static -C linker=$PWD/scripts/build/musl-linker.sh" \
  cargo build --release --target x86_64-unknown-linux-musl
```

## 3. Turso-db 验证结果

Turso spike 共 35 项检查，GNU 与 musl 均 **35/35 通过**（检查通过表示行为已实测并记录，不表示行为满足 fr 需求）。关键结果：

### 3.1 MVCC 与事务

- `PRAGMA journal_mode = 'mvcc'` 成功；`PRAGMA journal_mode` 返回 `mvcc`。
- 8 连接并发写不同 segment：400 次 `BEGIN CONCURRENT` + `INSERT` + `COMMIT` 在 **46 ms** 内完成，**0 次重试**（`Transaction` API + `busy_timeout(5s)`）。
- 同 `(segment_id, seq)` 并发写：先提交者成功，后提交者得到 `Error("Write-write conflict")`；按官方示例用原始 SQL `ROLLBACK` 后改下一个 `seq` 重试成功。
- **`Transaction` API 的冲突恢复缺陷**：`Transaction::commit()` 失败后，默认 `DropBehavior::Rollback` 会在下次访问连接时执行 `ROLLBACK`，但事务已被 abort，连接报 `cannot rollback - no transaction is active`，后续语句无法执行。规避：提交前 `set_drop_behavior(DropBehavior::Ignore)`，或按官方 `concurrent_writes.rs` 示例使用原始 `BEGIN CONCURRENT`/`COMMIT`/`ROLLBACK`（并忽略 `ROLLBACK` 错误）。
- **语句级冲突后的 autocommit 回退**：并发事务内某条语句遇到 `Write-write conflict` 后事务被 abort；若调用方不立即中止，后续语句会在 autocommit 模式下逐条提交。实测：`UPDATE` 冲突后 `INSERT` 返回 `Ok(1)` 并落库，`COMMIT` 报 `cannot commit - no transaction is active`。应用必须检查每条语句的结果并在冲突时中止/重试。
- **MVCC + 外键并发异常**（官方 manual 明确记载）：`PRAGMA foreign_keys = ON` 时，事务 A 删除父行、事务 B 插入引用该父行的子行，两者都能提交，留下孤儿行；`PRAGMA foreign_key_check` 能找到。实测 `orphans=1`。manual 的缓解方式（子事务先 `UPDATE parent SET id = id WHERE id = ?`）会让子事务得到 `Write-write conflict`；调用方中止并重试后 `orphans_after=0`，但每次写子行都要额外写父行，牺牲并发。
- `transactional_batch` 原子性：批内重复主键导致整批回滚（`rows=0`），可用。
- `busy_timeout` 被接受；MVCC 冲突仍以 `Busy`/`BusySnapshot` 返回，由应用重试。

### 3.2 dsh-like schema 与 SQLite 兼容面

按 dsh v3 schema 适配后全部通过：

- `STRICT`、生成列（`json_valid`/`json_type`/`->>`）、`CHECK`、`UNIQUE(segment_id, seq)`、外键（`PRAGMA foreign_keys = ON` 后生效；默认 `foreign_keys=0`）、JSON 操作符（`->>`/`json_valid`/`json_type`/`json_each`/`json_extract`）均可用。
- 6 个触发器全部生效：`segments_index_paths`（`AFTER INSERT` 多语句 + `INSERT ... SELECT`）、`segments_no_reparent`、`paths_no_update`/`paths_no_delete`、`events_no_update`（复杂 `WHEN` + 子查询 + `IS NOT`）、`events_no_delete`。
- 10 个视图（`segment_extents`/`session_heads`/`session_segments`/`session_events`/`session_summary` + 派生视图）与派生表（`llm_calls`/`tool_calls`/`tool_results`/`compactions`/`derivations`）可用；`session_tools` 关联查询正确。
- 冷归档：`cold_segments` 记录后 `codec 0/1 ↔ 254` 的 payload 迁移被触发器允许；无 `cold_segments` 记录时更新被拒绝；zstd 归档写入/恢复通过。
- **适配点**：
  - `WITHOUT ROWID` 在未启用 `experimental_without_rowid` 时被拒绝；启用后可用，但 **`WITHOUT ROWID` 表上的二级索引不支持**（`CREATE INDEX on WITHOUT ROWID tables is not supported`）。dsh 的 `tool_results` 派生表有二级索引，因此必须去掉 `WITHOUT ROWID`（spike 采用去掉 `WITHOUT ROWID` 的适配 schema）。
  - 普通 `CREATE INDEX` 不需要 `experimental_index_method`；`USING fts` 需要该开关（未开启时报 `index method is an experimental feature`）。
  - `PRAGMA optimize` 被接受但 **是 no-op**（`Ok(0)`，`sqlite_stat1` 不变）；`ANALYZE` 才是真正的统计刷新。
  - `VACUUM` 在 MVCC 下需先 `PRAGMA wal_checkpoint(TRUNCATE)`；checkpoint 后 `VACUUM` 成功（总占用 436,372 B → 12,288 B）。
  - `PRAGMA wal_checkpoint(TRUNCATE)` 在存在活跃读者时立即返回 `Busy("database is locked")`（不是阻塞等待）；读者释放后成功。`PASSIVE` checkpoint 需要 `experimental_mvcc_passive_checkpoint`，未开启时报错。
  - savepoint 在 0.9.0-pre.10 **可用**（`SAVEPOINT`/`ROLLBACK TO`/`RELEASE` 实测 `values=[1,3]`），尽管 manual 写「No savepoints」。
  - `MATCH` 操作符在 0.9.0-pre.10 **可用**（`body MATCH 'fresh'` 命中），尽管文档写「No MATCH operator」。
  - 逐列 tokenizer 语法（`title WITH tokenizer=simple`）在 0.9.0-pre.10 **不支持**（`near "WITH": syntax error`），尽管文档已描述；只能整索引一个全局 tokenizer。
- **外部 SQLite 可见性（关键差异）**：MVCC 模式下数据库文件头 write/read version 为 `0xFF 0xFF`，标准 SQLite 客户端（Python `sqlite3`）打开报 `file is not a database`；即使 `PRAGMA wal_checkpoint(TRUNCATE)` 后仍不可读。切到 WAL 模式后文件头变为 `0x02 0x02`，Python 可读（`python_after_wal=2`）。dsh provider 承诺「任何 SQLite 3.38+ 客户端可在 DSH 运行时只读查询 `session_*` 视图」，turso MVCC 不满足该承诺。
- **schema 元数据**：`PRAGMA application_id = 0x44535043` / `user_version = 3` 可写可读；`derivations` 注册表 4 行可写入；冷归档使用 sha256 + 0o600 + locator 校验 + 256 MiB 解码上限（spike 已按 dsh 规则验证）。
- **只读 turso 连接**：写者持有文件时，`Builder::read_only(true)` 的 turso 连接可以打开并读到已提交的 MVCC 数据（`read_only_count=1`）。
- **journal mode 切换**：turso 重新打开 MVCC 库时仍保持 `mvcc` 模式（模式持久化）；切到 `wal` 会 checkpoint 并重写文件头，数据可见（`after_switch_visible=1`）。

### 3.3 FTS（Tantivy 系）

- `experimental_index_method(true)` 后 `CREATE INDEX ... USING fts (...)` 可用；`WITH (tokenizer = 'ngram', min_gram = 3, max_gram = 3, weights = 'title=4,body=1')` 可用。
- trigram 子串查询（`edle-1973`）、版本号（`0.2.3`）、路径（`/tmp/foo`，需加引号）、CJK 3 字（`好世界`）与 2 字（`你好`，`min_gram=2`）、日文/韩文查询均命中。
- `fts_score` BM25 排序可用；带 `weights` 时标题权重生效；不带 `weights` 时词频高者排前（实测分数越高越相关，`ORDER BY score DESC` 正确；官方文档「lower scores indicate higher relevance」与示例/实测矛盾）。
- `fts_highlight(body, '<b>', '</b>', 'needle')` 对 ASCII 词有效；**对 CJK/子串不生效**（内部使用 `SimpleTokenizer`，返回原文）。dsh 的搜索高亮本来就在 JS 侧按折叠文本计算 UTF-16 区间，因此不依赖 FTS 的 highlight。
- 增量维护：`INSERT`/`UPDATE`/`DELETE` 后索引即时更新；`OPTIMIZE INDEX` 可用。
- MVCC 并发写 FTS：4 连接 × 10 文档全部提交，40/40 可检索，0 次重试。
- **事务内可见性**：实测同一事务内插入的文档在提交前即可被 `fts_match` 查到（`before_commit=2`，`EXPLAIN` 确认走 `index=docs_fts`），与文档「No read-your-writes in transaction」相反；文档与 0.9.0-pre.10 行为不一致。
- **查询语法注意**：Tantivy 查询解析器把 `/` 等字符当语法；`/tmp/foo` 必须写成 `"/tmp/foo"`（dsh 的 trigram 表达式本来就对每个 gram 加引号，可直接复用该策略）。
- **查询语义**：裸多 gram 词（`needle`）按 AND 语义匹配（不匹配只含 `nee` 的 `knee`）；`"nee" AND "eed"` 命中 2，`"nee" OR "eed"` 命中 3，`nee` 命中 3。dsh 的 AND-of-trigrams 可直接映射。
- **CJK 1 字查询**：`你` 在 ngram(2,3) 下返回 0；dsh 的 1 字前缀查询 `"你"*` 无法直接映射到 ngram(2,3)。
- **FTS 构建性能**：8,800 文档 / 25 MB 文本，1,000 文档/事务批量写入耗时 **12.7 s**，索引 34.9 MB；SQLite FTS5 同负载 0.41 s / 37.0 MB（turso 慢约 30×）。

### 3.4 单进程锁、实验开关与运行时

- **单进程锁**：turso 在打开文件时对主 DB 文件加 `fcntl` 独占锁；第二个进程打开同一 DB 失败：`Locking error: Failed locking file '.../lock.turso'. File is locked by another process`。同进程内多连接不受影响。
- `experimental_without_rowid`：开启后 `WITHOUT ROWID` 可用；未开启时报错；`WITHOUT ROWID` 上的索引不支持。
- `experimental_vacuum`：`VACUUM` 需先 `PRAGMA wal_checkpoint(TRUNCATE)`；checkpoint 后成功。
- `experimental_multiprocess_wal`：与 MVCC **不兼容**：`journal_mode=mvcc is not supported with experimental multiprocess WAL: MVCC does not support multiprocess access`。
- `experimental_mvcc_passive_checkpoint`：`PRAGMA wal_checkpoint(PASSIVE)` 与 `TRUNCATE` 均可用。
- 运行时：turso 核心 API 可在 `futures::executor::block_on` 的专用线程上运行，**不需要 tokio**（Q9 A 的专用 executor 线程方案可行）；`Database` 可跨线程 clone，每线程独立 `Connection`。
- 官方 manual 的「No multi-threading / No triggers / No views / No vacuum / No savepoints」与 0.9.0-pre.10 实测不一致（触发器/视图/VACUUM/savepoint 均可用，多线程独立连接可用）；文档与 crate 版本存在漂移，集成时必须以实测为准。

### 3.5 JSONL 导入与大会话性能

11,000 事件 / 25.9 MB JSONL（zstd 压缩事件）导入与读取：

| 指标 | Turso（GNU） | Turso（musl） |
| --- | --- | --- |
| 导入（JSONL 逐行解析 + 500 事件/事务，`transactional_batch`） | 725–737 ms | 2,434 ms |
| 总占用（主 DB + `.db-log` + wal） | 3,641,798 B（3.64 MB） | 3,641,798 B |
| 全量读取 + 解码（25.1 MB） | 41–42 ms | 206 ms |
| 单事件点读（`prepare_cached`） | 146–159 µs | 218 µs |
| 派生查询（llm/tool/compaction） | 12 ms；`ANALYZE` 后 9 ms | 14 ms；`ANALYZE` 后 11 ms |
| FTS 构建（8,800 文档，1,000/事务） | 12,624–12,682 ms | 15,314 ms |
| FTS 索引占用 | 34.86 MB | 34.87 MB |
| FTS 查询（rare / common / CJK） | 1 ms / 5 ms / 0 ms | 1 ms / 6 ms / 0 ms |

> 注：turso MVCC 的数据主要落在 `<stem>.db-log` 逻辑日志中，主 DB 文件仅 8 KB；上表总占用已计入 `.db-log`。

### 3.6 musl / 静态链接 / 依赖

- 动态 musl 构建成功：`interpreter /lib/ld-musl-x86_64.so.1`，`NEEDED` 仅 `libc.so`；二进制 **31 MB**。
- musl 二进制运行 35/35 通过。
- 依赖树（musl target）：**270 crates**（tantivy、icu_collator、simsimd、zstd-sys 等）；无 `openssl-sys`/`native-tls`。
- 构建期有 `simsimd`/`zstd-sys` 的 vendored C 编译（静态库），无系统库链接。

## 4. SQLite 验证结果

SQLite spike 共 12 项检查，GNU 与 musl 均 **12/12 通过**。关键结果：

### 4.1 dsh v3 schema（原样）

- dsh `session-persistence-sqlite` v3 schema **逐字**执行成功：`WITHOUT ROWID`、`STRICT`、生成列、`CHECK`、外键、JSON 操作符、6 个触发器、10 个视图、派生表（`WITHOUT ROWID`）与 `session_tools` 视图全部可用。
- 行为检查与 turso 一致：外键/STRICT/CHECK/append-only/ancestry 触发器/冷归档 `codec 254` 迁移全部按预期拒绝或允许。
- `PRAGMA journal_mode = WAL`、`PRAGMA foreign_keys = ON`、`PRAGMA busy_timeout` 可用；`VACUUM`、`PRAGMA optimize`、`ANALYZE` 均可用。
- **外部 SQLite 可见性**：WAL 模式下任何 SQLite 3.38+ 客户端可只读打开并查询（dsh provider 的承诺成立）。

### 4.2 WAL / 并发 / 多进程

- 8 连接 × 50 次插入（不同 segment）：**443 ms**，0 次 busy 重试（`busy_timeout = 5 s`，写事务串行化）。
- 多进程锁：子进程持有 `BEGIN IMMEDIATE` 写锁时，父进程写入得到 `DatabaseBusy: database is locked`；子进程退出后写入成功。
- 多进程写：两个进程各写 50 行（`busy_timeout` + 重试），100 行全部落库，0 次 busy 重试。
- 读并发：WAL 下读者不被写者阻塞（dsh provider 的「readers share a database with an active writer」语义）。

### 4.3 FTS5（dsh 原样 schema）

- dsh `session-search-sqlite` 的 FTS5 schema 逐字可用：`docs_fts`（`content=''`, `contentless_delete=1`, `detail='none'`, `tokenize='trigram case_sensitive 1'`）与 `cjk_fts`（`unicode61 remove_diacritics 0`）。
- 查询必须使用 dsh 的 **trigram 表达式**（每个 3 字符 gram 单独加引号并 `AND`）：`detail=none` 拒绝多 token 短语查询（`fts5: phrase queries are not supported (detail!=full)`）。
- 子串（`edle-1973`）、版本号（`0.2.3`）、路径（`/tmp/foo`）、CJK 3 字（`好世界`/`テスト`/`테스트`）经 `docs_fts` 命中；CJK 2 字（`你好`）经 `cjk_fts` 大 gram 命中。
- **contentless 限制**：dsh 的 `docs_fts` 是 `content=''`，`highlight()` 返回 NULL、`bm25()` 返回 0（无法排序）；dsh 在 JS 侧自行计算 UTF-16 高亮区间与评分，Rust 侧按同一算法实现即可。内容表（contentful）上 `highlight()`/`bm25()` 在带 `MATCH` 时可用（实测 `highlight()` 返回 `the rare-<b>needle</b>-19739 appears here`）。
- **折叠**：`case_sensitive 1` 要求写入与查询前都做 NFKC + full case folding；原始 `Needle` 不被 `needle` 命中，折叠后命中。
- **trigram 表达式**：按 dsh 的 24 gram 上限均匀采样；<3 码点的词返回 `None` 走扫描路径。
- **CJK 范围**：`is_cjk` 覆盖 Han Ext B（U+20000+）、Hangul Jamo（U+1100+）、半角片假名等，实测 `𠀀𠀁` 与 `ᄀᄁ` 可被 `cjk_fts` 命中。
- 增量 `INSERT`/`DELETE`、`INSERT INTO docs_fts(docs_fts) VALUES('optimize')` 可用。

### 4.4 性能

| 指标 | SQLite（GNU） | SQLite（musl） |
| --- | --- | --- |
| 导入（JSONL 逐行解析 + 500 事件/事务，`BEGIN IMMEDIATE`） | 191–192 ms | 1,725 ms |
| 总占用（主 DB + WAL） | 6,492,600 B（6.49 MB） | 6,492,600 B |
| 全量读取 + 解码（25.1 MB） | 27 ms | 179 ms |
| 单事件点读 | 24–25 µs | 50 µs |
| 派生查询（llm/tool/compaction） | 1 ms；`ANALYZE` 后 1 ms | 1 ms；`ANALYZE` 后 1 ms |
| FTS5 构建（8,800 文档，500/事务） | 409–421 ms | 508 ms |
| FTS5 索引占用 | 37.00 MB | 37.00 MB |
| FTS5 查询（rare / common / CJK） | 0 ms / 0 ms / 0 ms | 0 ms / 0 ms / 0 ms |

### 4.5 musl / 静态链接 / 依赖

- 动态 musl 构建成功：`interpreter /lib/ld-musl-x86_64.so.1`，`NEEDED` 仅 `libc.so`；二进制 **4.1 MB**。
- musl 二进制运行 13/13 通过。
- 依赖树（musl target）：**26 crates**；新增 `rusqlite`、`libsqlite3-sys`、`hashlink`、`fallible-iterator`、`fallible-streaming-iterator`；`hashbrown 0.17.2` 与 workspace 的 `0.17.1`、`smallvec 1.16.7` 与 `1.16.3` 形成重复版本（需在 Phase 5 登记 `doc/dependency-baseline.json` 增长理由）。无 `openssl-sys`/`native-tls`。
- SQLite 以 vendored C 源码静态编译（`libsqlite3-sys` bundled），不链接系统库，符合静态链接红线（源码 vendored 静态编译）。

## 5. 决策矩阵

| 维度 | Turso 0.9.0-pre.10 | SQLite 3.54.1（rusqlite bundled） | 结论 |
| --- | --- | --- | --- |
| dsh v3 schema | 需适配（去 `WITHOUT ROWID`；`WITHOUT ROWID`+索引不支持；`PRAGMA optimize` no-op；`VACUUM` 需先 checkpoint） | **逐字可用**（`WITHOUT ROWID`、`VACUUM`、`PRAGMA optimize` 均可用） | SQLite |
| dsh session-search FTS | Tantivy ngram；无 contentless 表；无逐列 tokenizer（0.9.0-pre.10）；`fts_highlight` 不支持 CJK/子串；CJK 1 字查询 0；查询语法需转义 | **FTS5 原样 schema**（trigram + cjk_fts；`detail=none` 用 dsh trigram 表达式；24 gram 上限；CJK 2 字大 gram；折叠后索引） | SQLite |
| FTS 高亮/评分 | `fts_highlight` 仅 ASCII 词；CJK 返回原文；`fts_score` BM25 可用（分数越高越相关） | contentless `docs_fts` 的 `highlight()` 为 NULL、`bm25()` 为 0；contentful 表带 `MATCH` 时 `highlight()`/`bm25()` 可用；dsh 自算 UTF-16 高亮与评分 | SQLite（与 dsh 一致） |
| FTS 查询语义 | 裸多 gram 词按 AND 匹配；`"nee" AND "eed"`/`"nee" OR "eed"` 可用；CJK 1 字前缀不可用 | trigram 表达式（AND of 3-char grams，≤24）；CJK 1–2 字走 `cjk_fts`；短词走扫描 | SQLite |
| schema 元数据 | `application_id`/`user_version` 可写可读；`derivations` 注册表可写 | **同左**（dsh 原样） | 平手 |
| 外部 SQLite 客户端 | **不可读**（MVCC 文件头 `0xFF 0xFF`，报 `file is not a database`；切 WAL 后才可读） | **可读**（WAL，dsh 承诺成立） | SQLite |
| 并发写 | **MVCC 真并发**（400 插入 46 ms，0 重试） | WAL 单写者（400 插入 443 ms，0 busy 重试） | Turso（但 fr 负载可接受 SQLite） |
| 冲突恢复 | `Transaction` 默认 drop 路径报 `cannot rollback - no transaction is active`；语句级冲突后 autocommit 回退；需 `DropBehavior::Ignore` 或原始 SQL | WAL `busy_timeout` + 重试；无事务内 autocommit 回退 | SQLite |
| MVCC + FK | 并发父删/子插可留下孤儿；缓解需额外写父行并处理冲突 | 单写者下无此异常 | SQLite |
| 多进程 | **单进程**（fcntl 锁；`multiprocess_wal` 与 MVCC 不兼容） | **多进程**（WAL + busy_timeout；读者不阻塞） | SQLite（匹配 fr TUI/Web/headless 共享 sessions） |
| 导入 11k 事件（JSONL 解析 + 插入） | 725–737 ms | **192 ms** | SQLite（约 4×） |
| 全量读取 | 41–42 ms | **27 ms** | SQLite |
| 点读 | 146–159 µs | **25 µs** | SQLite |
| 派生查询 | 12 ms（ANALYZE 后 9 ms） | **1 ms** | SQLite |
| FTS 构建（8,800 文档） | 12.6–12.7 s | **0.41 s** | SQLite（约 30×） |
| FTS 查询 | 1–5 ms | **0 ms** | SQLite |
| DB 占用（25.9 MB JSONL） | **3.64 MB** | 6.49 MB | Turso（两者均可接受） |
| 读者并发 | 只读 turso 连接可见已提交 MVCC 数据 | WAL 读者在写者持锁时可读（实测 1→2） | 平手 |
| 稳定性 | pre-release，MVCC/FTS 实验性；文档与 crate 行为漂移（savepoint/MATCH/read-your-writes/逐列 tokenizer） | **成熟稳定**（3.54.1） | SQLite |
| 依赖规模 | 270 crates | **26 crates** | SQLite |
| musl 二进制 | 31 MB | **4.1 MB** | SQLite |
| musl `NEEDED` | 仅 `libc.so` | 仅 `libc.so` | 平手 |
| 静态链接红线 | 合规（vendored C 静态编译） | 合规（vendored SQLite C 静态编译） | 平手 |
| 运行时 | runtime-agnostic（专用 executor 线程可行） | 同步 API（专用线程/阻塞池即可） | 平手 |

## 6. 决策与理由

**选择 SQLite（`rusqlite 0.43.0` + `bundled` SQLite 3.54.1）**，理由按权重排序：

1. **dsh 1:1 parity**：dsh 的 v3 schema、派生表、视图、触发器、`WITHOUT ROWID`、`VACUUM`/`PRAGMA optimize` 与 session-search 的 FTS5 schema 全部原样可用，不需要 schema 适配，也不引入 turso 特有的 19.2 偏差。这符合 Q7「参照 dsh，不耍小聪明」与「保留 dsh 逻辑 schema/视图/派生表/冷归档/JSONL 导入语义」。
2. **外部 SQLite 客户端兼容**：dsh provider 承诺「任何 SQLite 3.38+ 客户端可在 DSH 运行时只读查询 `session_*` 视图」。SQLite 满足；turso MVCC 文件头为 `0xFF 0xFF`，标准 SQLite 客户端报 `file is not a database`，切 WAL 后才可读。
3. **性能**：导入约 4×、点读约 6×、派生查询约 12×、FTS 构建约 30× 于 turso；FTS 查询 0 ms 级。大会话首次打开/索引构建的用户体验明显更好。
4. **多进程**：fr 的 TUI/Web/headless 共享 `<FR_HOME>/sessions`；SQLite WAL 支持多进程读者 + 串行写者（`busy_timeout`），与 dsh provider 的语义一致。turso 强制单进程，选择 turso 会让 DB 后端在多进程场景 fail-closed，只能继续依赖 zstd。
5. **事务/并发语义可靠**：turso 0.9.0-pre.10 的 `Transaction` API 在冲突提交失败后连接报 `cannot rollback - no transaction is active`；语句级冲突后事务 abort、后续语句落入 autocommit；MVCC + FK 并发可留下孤儿。SQLite 单写者 + `busy_timeout` + `BEGIN IMMEDIATE` 语义简单可靠。
6. **稳定性与依赖纪律**：SQLite 3.54.1 成熟稳定；turso 0.9.0-pre.10 为 pre-release，MVCC/FTS 均带实验开关，且官方文档与 crate 行为存在漂移（savepoint/MATCH/read-your-writes/逐列 tokenizer）。SQLite 依赖树 26 crates、musl 二进制 4.1 MB；turso 270 crates、31 MB。SQLite 的 vendored C 静态编译符合静态链接红线。
7. **代价可控**：SQLite 没有 MVCC，写者串行。spike 中 8 连接 400 次插入 443 ms、0 busy 重试；fr 的会话写入本来就是每会话单写者 + 批量 append，跨会话写入串行化的吞吐足够。缓解措施：每会话 writer 串行、批量事务、`BEGIN IMMEDIATE`、`busy_timeout` + 有界重试、WAL。

**不采用 turso-db 的原因**：pre-release/实验特性风险；schema 需适配（去 `WITHOUT ROWID`、`WITHOUT ROWID`+索引不支持、`VACUUM` 需先 checkpoint、`PRAGMA optimize` no-op）；FTS 为 Tantivy 系，无 contentless 表、无逐列 tokenizer、`fts_highlight` 不支持 CJK、CJK 1 字前缀不可用、查询语义与 dsh 不同且构建慢约 30×；MVCC 文件外部 SQLite 不可读；`Transaction` API 冲突恢复缺陷与 autocommit 回退；MVCC + FK 并发孤儿；单进程限制与 fr 多进程架构冲突；依赖膨胀 270 crates。

**被取代的预设**：review 文档 Q7「turso-db 替代 dsh SQLite provider」、Q8/Q13「必须 turso-db MVCC / turso 单进程」、Q9「turso 专用 runtime/executor 线程」、Q15「在 turso 上实现 session-search」、Q19「turso SQL 适配」、Q20「所有写事务 MVCC + `BEGIN CONCURRENT`」、Q21「pin turso 0.9.0-pre.10」、Q22「FTS fallback 优先 turso 普通表 trigram」、Q25 里程碑中的「session persistence/turso」由本决策取代：会话持久化与 session-search 均用 SQLite（`backend: zstd|sqlite`，默认 `zstd`，SQLite 通过 patch 显式启用；session-search 用独立 SQLite DB + FTS5）。Q23（JSONL 首次打开导入、源文件保留、显式导出/迁移命令）与 Q24（session-search 独立 DB）保持不变。

## 7. 对后续 Phase 的约束

### Phase 3（会话持久化分层与数据层）

- 保留 dsh 分层：`fr-session`（库）/`fr-session-store`（插件）/`fr-session-data`（库）/`fr-session-data-persisted`（provider）。
- 保留 v4 格式；JSONL 首次打开导入 SQLite（源文件保留）；`fr sessions export` 导出/迁移命令。
- 合约与测试按本决策更新（原 turso 相关场景改为 SQLite）。

### Phase 5（选定后端实现与切换）

- `fr-session-data-persisted` 行配置：`backend: zstd|sqlite`（默认 `zstd`）；`sqlite` 子配置（`busyTimeoutMs`、`recovery: replace|report`、`coldAfterDays: 30`、`compression: zstd`、`listConcurrency: 3`）。
- DB 路径：`<root>/.segments/sessions.sqlite`（与 dsh 一致）；冷归档目录 `<root>/.segments/sessions.sqlite.cold/`。
- 打开 pragma 按 dsh：`PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL; PRAGMA page_size = 16384; PRAGMA journal_size_limit = 67108864;` 然后 `PRAGMA journal_mode = WAL`（带 busy 重试）；`busy_timeout` 可配置。
- schema：dsh v3 原样（含 `WITHOUT ROWID`、`STRICT`、触发器、生成列、视图、派生表）；`derivations` 注册表与派生表重建逻辑按 dsh。
- 事务：写事务 `BEGIN IMMEDIATE`；每会话单写者；跨会话写者通过 `busy_timeout` + 有界重试串行化；冲突/忙错误映射到 fr 的持久化错误面。
- 维护：关闭时 `PRAGMA optimize`；显式 `VACUUM`（`compactStorage` 内部能力，不暴露到公共 persistence 接口）；冷归档/恢复；JSONL 导入。
- 依赖：`rusqlite = "=0.43.0"`（`features = ["bundled"]`）；`libsqlite3-sys 0.40.0`；登记 `doc/dependency-baseline.json` 增长（新 crate + `hashbrown`/`smallvec` 重复版本），理由写入提交/评审；确认无 `openssl-sys`/`native-tls`；musl 构建按方案 A 验证 `NEEDED` 仅 `libc.so`。
- 多进程：SQLite 后端支持多进程（WAL + busy_timeout）；不再需要「第二进程 fail-closed」的单进程约束；`zstd` 仍为默认后端。

### Phase 6（Session Search）

- 独立 SQLite DB（可丢弃/重建；默认 `<FR_HOME>/cache/session-search/`，可配置 `indexPath`）；不与会话持久同 DB。
- schema 按 dsh `session-search-sqlite` 原样：`docs_fts`（trigram `contentless_delete=1`, `detail=none`）+ `cjk_fts`（`unicode61 remove_diacritics 0`，CJK 大 gram）+ `docs`/`paths`/`titles`/`sessions`/`stored_sessions`/`writers`。
- 查询：按 dsh `match.ts` 生成 trigram 表达式（每个 3 字符 gram 加引号并 `AND`，最多 24 个）；CJK 1–2 字用 `cjk_fts`；短查询（<3 码点）走扫描窗口；候选验证、评分、UTF-16 高亮区间在 Rust 侧按 dsh 算法实现（不依赖 FTS5 `highlight()`）。
- 流式 `session/searchStream`、6 字段、`fields` 参数、`openAt` 移除等按 review 文档 Phase 6 清单执行。

### 文档 / PRD

- PRD 19.2 登记：不采用 turso-db（取代 Q7/Q8/Q9/Q13/Q15/Q19/Q20/Q21/Q22/Q25 的 turso 预设）；SQLite 后端为 `backend: sqlite`；`zstd` 默认；session-search 用 SQLite FTS5；依赖基线增长理由。
- 更新 `doc/catalog/config-catalog.md`（`backend: zstd|sqlite` 配置）与相关 crate `AGENTS.md`（Phase 5/6 落地时）。

## 8. 风险与缓解

| 风险 | 缓解 |
| --- | --- |
| SQLite 单写者（无 MVCC） | 每会话单写者 + 批量事务 + `BEGIN IMMEDIATE` + `busy_timeout`（默认 5 s）+ 有界重试；spike 400 并发插入 443 ms 可接受 |
| `rusqlite` bundled C 编译（musl） | 已验证 `CC_x86_64_unknown_linux_musl=musl-gcc` + `musl-linker.sh` 构建通过，`NEEDED` 仅 `libc.so` |
| 依赖重复版本（`hashbrown`/`smallvec`） | 登记 `doc/dependency-baseline.json` 增长理由；后续评估 pin/升级 |
| FTS5 trigram 索引占用（36.5 MB / 25 MB 文本） | 独立可丢弃/重建 DB；按 dsh 的增量/重建语义；冷归档与索引分离 |
| 首次打开导入 JSONL 的成本 | 按 dsh 首次打开导入；源文件保留；显式导出/迁移命令；导入分批事务 |
| 冷归档/`VACUUM` 的磁盘占用 | 按 dsh `coldAfterDays: 30`、`recovery: replace|report`；`VACUUM` 显式触发；备份 DB + 冷归档目录 |
| 多进程写者竞争 | `busy_timeout` + 有界重试；每会话写租约（沿用 `SessionWriteLease` 语义）；错误可诊断 |

## 9. 证据与复现

- Spike 源码与原始结果：`spike/session-persistence/`（仅 `spike/turso-db-verify` 分支；不合入 `develop`）。
  - Turso 35 项检查：`results/turso-report.json`、`results/turso-run.log`、`results/turso-musl-run.log`
  - SQLite 13 项检查：`results/sqlite-report.json`、`results/sqlite-run.log`、`results/sqlite-musl-run.log`、`results/sqlite-musl-report.json`
- 关键版本：`turso 0.9.0-pre.10`、`rusqlite 0.43.0`、`libsqlite3-sys 0.40.0`（SQLite 3.54.1）、`rustc 1.99.1`。
- 依赖核对：`cargo tree --target x86_64-unknown-linux-musl -i openssl-sys` / `-i native-tls` 均无匹配；`readelf -d` 两个 musl 二进制 `NEEDED` 仅 `libc.so`。
- 官方文档依据（2026-12-28 查阅）：`tursodatabase/turso` 的 `docs/manual.md`（MVCC limitations、Journal Mode、Transactions）、`docs/fts.md`（FTS tokenizer/query/limitations）、`docs.turso.tech/sql-reference/functions/fts`。
- 本决策文档合入 `develop`；spike 分支在合入后归档/删除。
