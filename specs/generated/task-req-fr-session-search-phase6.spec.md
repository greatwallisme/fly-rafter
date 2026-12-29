spec: task
name: "Session Search 服务与 SQLite FTS5 provider（Phase 6）"
tags: [requirements, session, search, fts5, sqlite, phase6]
satisfies: [REQ-FR-SESSION]
---

## Intent

按 dsh 0.4.0-rc.1 的 `session-search` / `session-search-sqlite` 契约实现 fr 的跨会话全文搜索：新增 `session-search` 服务面（`fr-wire` 契约 + `fr-session-search-sqlite` cdylib provider，独立可丢弃 SQLite FTS5 trigram 索引，读取 `session-persistence` 服务并监听 live 会话事件），提供 6 个语义字段（`title`/`prompt`/`response`/`thinking`/`tool-call`/`tool-result`）、折叠子串匹配（trigram/CJK bigram）、dsh 评分与 UTF-16 高亮摘录、流式 `matches`/`done` 帧与单会话 `searchSession`；`session_search`/`session_event_search` 工具改为消费该服务并使用 `fields` 参数（移除 `availability`/`event_types`/`event_surfaces`/`surfaces`）；Web 面以流式 `session/searchStream` 取代 unary `session/search`；`session-persistence` 暴露 store identity 与列表 revision 供索引键与增量读取。

## Decisions

- 服务面 MUST：`fr-wire::services::session_search` 声明 `SERVICE_NAME = "session-search"` 与选择子 `METHOD_DESCRIBE = 2100`、`METHOD_CAPABILITIES = 2101`、`METHOD_STREAM = 2102`、`METHOD_SEARCH = 2103`、`METHOD_SEARCH_SESSION = 2104`；`fr-wire::session_search` 承载 camelCase wire 形状（`SessionSearchQuery`/`SessionSearchWithinQuery`/`SessionSearchOptions`/`SessionSearchStreamFrame`/`SessionSearchResult`/`SessionSearchWithinResult`/`SessionSearchCapabilities`）与封闭错误码 `SESSION_SEARCH_*`；错误经动态通道以 `"<CODE>: <message>"` 文本前缀传递并由 `parse_wire_error` 还原。
- Provider MUST：`fr-session-search-sqlite` cdylib provide `session-search`、inject `session-persistence`、listen `session/created`/`session/event`/`session/disposed`；索引位于独立 SQLite 文件（默认 `<FR_HOME>/cache/session-search/<sha256([persistenceId, optionsKey])>.sqlite`，无 identity 时 `:memory:`；`index-path` 可覆盖）；schema 逐字采用 dsh `session-search-sqlite`（`search_meta`/`sessions`/`paths`/`docs`/`titles`/`docs_fts`/`cjk_fts`/`stored_sessions`/`writers`，`application_id = 0x44534853`，`user_version = 2`）；外来应用/非空未知表/未知表 MUST 以 `SESSION_SEARCH_INDEX_FAILED` 拒绝；store 或抽取选项变化时重建索引。
- 文本 MUST：存储文本为 NFC、NUL 替换为空格、空白折叠；匹配比较 NFKC + Unicode 全量大小写折叠后的形式（含 `ß→ss`、`Σ→σ`、`İ→i̇`、兼容形式与 Cherokee 折叠）；长文本按 `compress-doc-bytes`（默认 2048）zstd 压缩存储；CJK 连续段索引相邻二字 bigram 与末字；查询按空白分词、引号短语、未闭合引号到末尾；≥3 码点词构造至多 24 个 trigram 的 AND 表达式，纯 1–2 字 CJK 词走 `cjk_fts`，其余短词按时间倒序扫描。
- 评分/摘录 MUST：按 dsh `matchScore`（整串/整词/连续 run/最短覆盖跨度/出现次数/长度归一化）乘以字段权重（title 4、prompt 3、response 2、thinking 1、tool-call 1.5、tool-result 0.5）；摘录以最长 run（否则最短覆盖）为中心、至多 `snippet-chars` 码点、首尾省略号计入上限；高亮为 `snippet` 内的 UTF-16 半开区间 `[start, end)`，重叠/相邻区间合并。
- 抽取 MUST：仅 `session/title`、`user/message`（`source.kind == "user"`）、`assistant/message`（text 与可选 reasoning）、`tool/call`（name + arguments）、`tool/result`（可选，text + error code/reason）进入索引；`index-thinking` 默认 true、`index-tool-results` 默认 false；字节上限 `max-message-bytes`/`max-tool-call-bytes`/`max-tool-result-bytes` 按 UTF-8 码点边界截断。
- 查询 MUST：`query` 去空白后非空且不含 NUL（否则 `SESSION_SEARCH_INVALID_QUERY`）；`limit` 在 `1..=maxLimit`（否则 `SESSION_SEARCH_INVALID_LIMIT`）；`fields` 空数组拒绝（`SESSION_SEARCH_INVALID_FILTER`），未索引字段被忽略，仅请求未索引字段时匹配为空；`scope`/`requireCwd`/`includeSessionIds`/`excludeSessionIds`/`origins`/`parentSessions`/`createdAt`/`eventTime`/`eventSeq` 在排序与 limit 前生效；空 allowlist/空 origins/空 parentSessions/反向 createdAt 范围匹配为空。
- 流式 MUST：`stream` 返回 `matches` 批次（每批按分数降序、时间降序、session_key 升序）与一个终止 `done` 帧（`hasMore`/`complete`/可选 `progress`）；`search` 为 `stream` 的收集器；`searchSession` 先确保目标会话已索引，未存储时以 `SESSION_SEARCH_SESSION_NOT_FOUND` 拒绝，返回 `{sessionId, cwd?, items, hasMore, complete}`。
- 增量 MUST：按 `stored_sessions` 的 revision/前缀哈希/header 哈希复用已索引前缀；fork 仅在父前缀哈希匹配时共享父路径（`paths`），否则自行索引继承事件；live 事件经 `session/event` 缓冲并在查询/更新时落盘；`session/created` 与 `session/disposed` 触发点 `stat` 对账；列表按 revision 只重读变化会话；不可读会话记入 `failed` 并报告 `complete: false`。
- 工具 MUST：`session_search` 参数为 11 键（`query` 必填，含 `fields`，移除 `availability`/`event_types`/`event_surfaces`）；`session_event_search` 参数为 7 键（`query` 必填，含 `fields`，移除 `event_types`/`surfaces`）；两者消费 `session-search` 服务（`search`/`searchSession`），按 dsh 顺序做 caller workspace 门、过滤校验、parent 授权、命中授权与文本渲染；服务缺席/禁用答 `SESSION_SEARCH_DISABLED`，错误码按 dsh `SAFE_SESSION_SEARCH_FAILURES` 表净化。
- Web MUST：移除 unary `session/search` 描述符与处理臂；新增流式 `session/searchStream`（参数 `query` 必填、`archived`/`expanded`/`seen`/`continuation` 可选），校验 query（trim 非空、≤500 UTF-16 码元、无 NUL）与 `archived` 枚举；无可用 provider 时答 `{type:"done", hasMore:false, available:false, complete:true}`；有 provider 时映射 `matches`（`sessionId`/`title?`/`field`/`snippet`/`highlights`）与 `done`（`hasMore`/`available:true`/`complete`/`progress.state?`），并把 `archived`/`seen`/`expanded`/`continuation` 映射到查询（`origins:[null,"rewind"]`、`requireCwd:true`、`preferContentExcerpt:true`）；Web 客户端移除 `session/search` 并暴露 `searchStream`。
- 存储身份 MUST：`session-persistence` 新增 `METHOD_PERSISTED_IDENTITY = 1018`（`{}` → `{persistenceId}`，为 `[kind, root]` JSON 串）；`METHOD_PERSISTED_LIST` 每行附带 `revision`；provider 以 identity 键默认索引路径。
- 配置 MUST：`fr-schema` 新增 `fr-session-search-sqlite` 行（kebab-case 键与 dsh 默认值：`journal-mode` wal、`index-thinking` true、`index-tool-results` false、`default-limit` 20、`max-limit` 100、`snippet-chars` 160、`default-fields` 5 字段、权重 4/3/2/1/1.5/0.5 等）；五个 bundle 挂载 `session-search` 行；`doc/catalog/config-catalog.md` 与 `doc/catalog/tool-catalog.md` 再生成。
- 依赖 MUST：`fr-session-search-sqlite` 仅使用 workspace 既有依赖（`rusqlite` bundled、`zstd`、`sha2`、`unicode-normalization`、`fr-config`、`fr-host-link`、`fr-schema`、`fr-wire`、`dougong-abi`、`serde`/`serde_json`）；无 `openssl-sys`/`native-tls`；`check-deps.py` 无新增重复依赖族。

## Boundaries

### Allowed Changes
- crates/fr-wire/**
- crates/fr-session-search-sqlite/**
- crates/fr-session-store/**
- crates/fr-session-data-persisted/**
- crates/fr-tools-builtin/**
- crates/fr-web-api/**
- crates/fr-schema/**
- crates/fr-config/**
- web/src/api/**
- Cargo.toml
- Cargo.lock
- doc/catalog/**
- doc/size-baseline.json
- doc/unwrap-baseline.json
- doc/dependency-baseline.json
- AGENTS.md
- crates/*/AGENTS.md
- specs/generated/task-req-fr-session-search-phase6.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目或 turso-db 依赖
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得把搜索索引并入会话持久化数据库；索引必须是独立可丢弃文件
- 不得保留 unary `session/search` 端点或旧 `availability`/`event_types`/`event_surfaces`/`surfaces` 工具参数

## Completion Criteria

Scenario: 跨会话搜索命中 6 个语义字段并给出 UTF-16 高亮
  Test:
    Package: fr-session-search-sqlite
    Filter: finds_titles_prompts_responses_thinking_and_tool_calls
  假设 一个含标题、用户提示、助手回复、思考、工具调用与工具结果的会话
  当 以默认字段搜索 sqlite/pelican/walrus/otter/zebra 并请求未索引的 tool-result
  那么 每个词命中对应字段；标题命中带 `{start:0,end:6}` 高亮；tool-result 默认不命中；仅请求 response 字段时 zebra 不命中

Scenario: CJK 子串与引号短语匹配
  Test:
    Package: fr-session-search-sqlite
    Filter: matches_cjk_substrings_and_quoted_phrases
  假设 一个含“会话搜索核心指标 uses foo.bar now”的会话
  当 搜索“核心”“搜”“"foo.bar"”“foo.bar 指标”“核指”
  那么 前四者命中且“核心”高亮切片等于“核心”；“核指”不命中

Scenario: 思考与工具结果按配置索引
  Test:
    Package: fr-session-search-sqlite
    Filter: indexes_reasoning_and_tool_results_only_when_configured
  假设 一个含 reasoning 与 tool/result 文本的会话
  当 分别以 `index-thinking:false`、`index-tool-results:true` 与 `max-tool-result-bytes` 截断配置挂载
  那么 关闭思考时 indexedFields 不含 thinking 且 secretthought 不命中；开启工具结果后 narwhal 仅在 tool-result 字段命中；截断到 20 字节时 narwhal 不命中

Scenario: 过滤条件在排序与 limit 前生效
  Test:
    Package: fr-session-search-sqlite
    Filter: applies_workspace_archive_creation_and_event_filters
  假设 三个不同 cwd/createdAt 的会话与一个无 cwd 会话
  当 应用 requireCwd、workspace scope、include/exclude、createdAt、eventTime、eventSeq、origins、parentSessions 与 fields 过滤
  那么 各过滤返回预期会话集合；空 allowlist/空 origins/空 parentSessions/反向 createdAt 返回空；仅请求未索引字段返回空

Scenario: 流式批次与 done 帧报告 hasMore
  Test:
    Package: fr-session-search-sqlite
    Filter: streams_ranked_batches_and_reports_more_matches
  假设 五个含不同次数 beacon 的会话
  当 以 limit 3 流式搜索并收集帧，再以 limit 5 收集全部
  那么 帧类型为 matches 后 done 且 done.hasMore 为 true、complete 为 true；全部结果按出现次数降序为 s4/s3/s2/s0/s1；空 origins 只返回 done 帧

Scenario: fork 继承前缀且不包含 fork 点之后的事件
  Test:
    Package: fr-session-search-sqlite
    Filter: returns_each_event_in_every_fork_and_nothing_after_the_fork_point
  假设 父会话含 shared lighthouse，随后追加 later lighthouse，并创建继承 3 个事件的 rewind 子会话
  当 搜索 lighthouse/later/lantern 并按 origins/parentSessions 过滤
  那么 lighthouse 同时命中父子；子会话 match.seq 为 2 且 title 继承父标题；later 只命中父、lantern 只命中子；origins:[null] 只命中父

Scenario: 单会话搜索与未找到拒绝
  Test:
    Package: fr-session-search-sqlite
    Filter: searches_within_one_session_and_reports_not_found
  假设 一个含两条回复的会话
  当 调用 searchSession 搜索 x，再对不存在的会话调用
  那么 命中按 seq 2、3 排序且带 cwd；不存在的会话以 SESSION_SEARCH_SESSION_NOT_FOUND 拒绝

Scenario: live 事件与持久化追加增量索引
  Test:
    Package: fr-session-search-sqlite
    Filter: indexes_live_events_and_reindexes_changed_sessions_incrementally
  假设 一个已索引会话收到 live assistant/message 事件，另一个冷会话随后追加持久化事件
  当 分别搜索 freshly 与 durable
  那么 live 事件立即可搜；revision 变化的冷会话被重读并可搜

Scenario: 非法查询与 limit 被拒绝
  Test:
    Package: fr-session-search-sqlite
    Filter: rejects_invalid_queries_and_limits
  假设 一个空存储
  当 以空白 query 与 limit 0 调用 search
  那么 分别以 SESSION_SEARCH_INVALID_QUERY 与 SESSION_SEARCH_INVALID_LIMIT 拒绝

Scenario: provider 配置解析默认值并拒绝不一致组合
  Test:
    Package: fr-session-search-sqlite
    Filter: config_resolves_defaults_and_refuses_inconsistent_rows
  假设 空配置与非法配置
  当 解析配置
  那么 默认 default-limit 20、max-limit 100、snippet-chars 160、6 个 indexedFields、5 个 defaultFields；defaultLimit>maxLimit、defaultFields 无索引字段、candidateLimit>candidateDepth 均以 SESSION_SEARCH_INVALID_CONFIG 拒绝；关闭 thinking 时 indexedFields 不含 thinking

Scenario: 索引 schema 初始化并拒绝外来数据库
  Test:
    Package: fr-session-search-sqlite
    Filter: open_creates_the_schema_and_rejects_foreign_databases
  假设 一个内存索引
  当 打开索引并读取 application_id/user_version/表集合
  那么 application_id 为 0x44534853、user_version 为 2，且 9 张表存在

Scenario: 文本折叠与 dsh 用例一致
  Test:
    Package: fr-session-search-sqlite
    Filter: folding_matches_the_dsh_cases
  假设 含 ß/ẞ/Σ/兼容形式/İ/Cherokee/emoji 的文本
  当 折叠文本
  那么 输出与 dsh `match.spec.ts` 的折叠用例逐字一致

Scenario: 摘录高亮使用 UTF-16 区间
  Test:
    Package: fr-session-search-sqlite
    Filter: excerpts_highlight_every_occurrence_in_utf16_offsets
  假设 含 Straße/İstanbul/重叠词与 emoji 的文本
  当 构建摘录
  那么 高亮区间按 UTF-16 码元切片得到原词；重叠/相邻区间合并；超长文本按码点上限截断并带省略号

Scenario: 评分偏好整串、整词、出现次数与短文本
  Test:
    Package: fr-session-search-sqlite
    Filter: ranking_prefers_whole_matches_words_occurrences_and_shorter_text
  假设 多组候选文本
  当 计算 matchScore
  那么 整串高于部分匹配、整词高于词内、多次出现高于单次、短文本高于长文本、相邻短语高于分散词

Scenario: session_search 工具消费搜索服务并渲染命中
  Test:
    Package: fr-tools-builtin
    Filter: session_search_walks_the_filters_then_queries_the_search_service
  假设 一个带 workspace 的 caller 与脚本化搜索服务
  当 调用 session_search（无 workspace、空白 query、未授权 parent、禁用服务、启用服务、仅请求未索引字段）
  那么 依次得到 workspace 拒绝、query 拒绝、空结果文本、SESSION_SEARCH_DISABLED、含命中行与摘录的文本、SESSION_SEARCH_INVALID_FILTER（列出已索引字段）

Scenario: session_event_search 对当前会话施加 step 上界
  Test:
    Package: fr-tools-builtin
    Filter: event_search_caps_the_current_session_step
  假设 当前会话缺少 step boundary 或 boundary 为 null
  当 调用 session_event_search
  那么 前者以 SESSION_QUERY_TOOL_NO_CURRENT_STEP 拒绝；后者以 sequence upper bound 非负安全整数拒绝

Scenario: 工具 schema 与注册表对齐 0.4.0 字段参数
  Test:
    Package: fr-tools-builtin
    Filter: session_query_pins_the_catalog_tables
  假设 生成的工具 schema
  当 读取 session_search 与 session_event_search 参数表
  那么 session_search 为 11 键且含 fields 枚举 6 字段、无 availability/event_types/event_surfaces；session_event_search 为 7 键且含 fields、无 surfaces/event_types

Scenario: 工具注册描述与参数表匹配冻结常量
  Test:
    Package: fr-tools-builtin
    Filter: session_query_registrations_match_the_frozen_catalog
  假设 五个 session-query 工具注册
  当 比较描述与参数表
  那么 两个搜索工具使用 0.4.0 描述与参数表；trace/read 保持既有冻结常量；搜索工具保持 timeoutMs 与 exclusive

Scenario: Web session/searchStream 取代 unary session/search
  Test:
    Package: fr-web-api
    Filter: search_stream_answers_the_provider_absent_done_frame_and_maps_frames
  假设 无 provider 与启用 provider 两种脚本化服务
  当 打开 session/searchStream 并传入 query/archived/expanded/seen/continuation
  那么 无 provider 返回 available:false 的 done 帧；启用 provider 映射 matches/done 帧并把 archived/seen/limit/origins/options 传入搜索服务；空白 query 与非法 archived 返回 gateway/bad-request

Scenario: Web 描述符表移除 search 并导出 searchStream
  Test:
    Package: fr-web-api
    Filter: the_descriptor_table_covers_every_exported_method
  假设 session 命名空间描述符表
  当 枚举导出方法
  那么 不含 unary search；流方法集合为 control/follow/searchStream

Scenario: 存储身份与列表 revision 供索引键与增量读取
  Test:
    Package: fr-session-store
    Filter: persisted_identity_and_list_revision_answer_the_store_identity
  假设 一个 zstd 后端存储根
  当 调用 METHOD_PERSISTED_IDENTITY 与 METHOD_PERSISTED_LIST
  那么 identity 为 `["zstd", root]` JSON 串；列表行携带非空 revision

Scenario: session-search 配置行默认值与边界
  Test:
    Package: fr-schema
    Filter: session_search_config_pins_the_index_defaults
  假设 fr-session-search-sqlite schema 行
  当 读取默认值并校验合法/非法配置
  那么 journal-mode wal、index-thinking true、index-tool-results false、default-limit 20、max-limit 100、snippet-chars 160、default-fields 5 字段；非法 journal-mode/max-limit/snippet-chars/负权重被拒绝
