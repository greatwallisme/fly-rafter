# fr-session-search-sqlite（crates/fr-session-search-sqlite/）

会话全文搜索 provider 插件：提供 `session-search` 服务，维护独立可丢弃的 SQLite FTS5 trigram 索引（dsh `@deepseek-ai/dsh-session-search-sqlite` 1:1）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`session-search`（选择子 2100–2104：describe / capabilities / stream / search / searchSession）。
- inject：`session-persistence`（唯一静态边；读取 `PERSISTED_LIST`/`PERSISTED_COLD_READ`/`PERSISTED_IDENTITY`）。
- listen：`session/created`、`session/event`、`session/disposed`（live 事件缓冲与生命周期对账）。
- 服务面常量单点在 `fr_wire::services::session_search`；wire 形状与封闭错误码在 `fr_wire::session_search`；错误以 `"<CODE>: <message>"` 文本前缀跨动态通道。
- 配置行 `fr-session-search-sqlite`（kebab-case，dsh 默认值）；五个 bundle 均挂 `session-search` 行。

## 关键文件

- `src/text.rs` — 文本归一化（NFC/空白折叠）、NFKC + 全量大小写折叠（`casefold.rs` 生成表）、CJK bigram、zstd 存储编解码。
- `src/extract.rs` — 6 语义字段抽取（title/prompt/response/thinking/tool-call/tool-result）与字节上限。
- `src/matcher.rs` — 查询分词/引号短语、trigram 表达式（≤24）、精确验证、dsh `matchScore`、UTF-16 高亮摘录。
- `src/query_plan.rs` — 请求校验与 `sessions` SQL 谓词编译。
- `src/database.rs` — 索引打开/校验（`application_id = 0x44534853`、`user_version = 2`）、schema、事务、回收、重建。
- `src/writer.rs` — 会话/路径/doc/标题写入与 fork 共享复制。
- `src/searcher.rs` — 跨会话与单会话排序读取（postings/短词扫描/摘录）。
- `src/source.rs` — 持久化 wire 读取、live 缓冲、revision/前缀哈希增量、build slice、`ensure`。
- `src/index.rs` — provider 服务（capabilities/stream/search/searchSession/background_slice/close）与配置解析。
- `src/warmup.rs` — 插件自有 warmup 线程：`warmup-delay-ms` 后按 slice 时长×`warmup-cooldown-multiplier` 缩放、受 `background-pause-ms` 下限与 `max-warmup-pause-ms` 上限约束，idle/关闭即停，teardown 先 join 再关闭 provider。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup、serve、on_event、导出表。
- `src/sql.rs` + `resources/sql/schema.sql` — dsh SQL 语句与 schema 逐字。

## 数据流与状态机

- 查询 → `stream`/`search`/`searchSession` → 打开/复用索引 → `update`（flush live、点 stat、按 revision 列表、build slice）→ 搜索器排序/摘录 → 帧/结果。
- 激活期 `warmup: true` 时启动 paced warmup 线程：到期后循环 `background_slice`（`update(false)`），无查询也会后台建索引。
- 索引按 `[persistenceId, optionsKey]` 哈希命名于 `<FR_HOME>/cache/session-search/`；store 或抽取选项变化时重建。
- fork 仅在父前缀哈希匹配时共享父路径；live 事件按 seq 缓冲，缺口回退持久化读取。

## 失败路径与不变量

- 外来应用/未知表/版本不符以 `SESSION_SEARCH_INDEX_FAILED` 拒绝；配置不一致以 `SESSION_SEARCH_INVALID_CONFIG` 拒绝。
- 不可读会话记入 `failed` 并报告 `complete: false`；关闭后查询以 `SESSION_SEARCH_CLOSED` 拒绝。
- 索引是独立可丢弃文件，不与会话持久化数据库合并；不引入系统库依赖（rusqlite bundled / zstd / sha2 / unicode-normalization）。

## 测试与合约

- `cargo test -p fr-session-search-sqlite`（单元测试在 `src/<module>/tests.rs`，集成测试 `tests/provider.rs`）。
- 合约：`specs/generated/task-req-fr-session-search-phase6.spec.md`。
