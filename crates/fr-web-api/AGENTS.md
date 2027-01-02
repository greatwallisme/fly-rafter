# fr-web-api（crates/fr-web-api/）

Web RPC 适配器聚合：session/commands/goals/userQuestions/skills/fileReferences + exact routes（附录 v3 §8/§9.1 B 案第 4 行）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：webApi（marker）。
- inject（descriptor 静态边）：connection、typertGateway、fs、attachments、session-persistence、workspaceChanges，以及各 roster adapter 所用的服务（`webServer` 经 attach 的惰性 grant，不新增静态边）。`workspaceChanges` 是 exact `/api/changes.summary|diff` 的必要消费者边（2026-12-12 K7 真机判例）：fr-changes 的 grant 只完成授权，不能代替调用方 inject，缺边即 undeclared_dependency；fr-changes 不反向声明 webApi。
- optional（descriptor 可选能力，ABI v11 D38）：`auxiliaryModel`、`subprocess`；缺席时 `models/catalog` 省略 auxiliary 字段、`workspaceFiles/search` 答 `workspace-file/search-failed`（`Workspace file search requires a subprocess provider`），插件仍激活。
- listen：`web/api/attach`（`fr-web` 在全部行 committed 后 emit；收到后先 grant `webApi`→`webServer`/`typertGateway` 再注册 exact 路由）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor、dispatch（exact routes / body cursors / body frame / rpc-call 聚合入口）、attach 授权与路由注册。
- `src/services.rs` — 跨插件领域读 seam（`Services` trait：`fs_*`/`session_export_text`/`read_*_attachment` + 通用 `call(service, method, payload)`）。
- `src/routes.rs` — exact 路由字节语义（`/api/file` 状态族、deliverables 缺省应答）。
- `src/export.rs` — `/api/session.export` ZIP 构建与参数校验。
- `src/bodies.rs` — 大响应体游标表（dougong 单次回复 16 MiB 上限的分块拉取）。
- `src/session.rs` + `src/session/tests.rs` — `session` RPC 命名空间（W2-b：unary 方法组合既有 domain 服务；`session/list.rs` 为 list 读面，`session/create.rs` 为 create 写面，`session/tests_parity.rs` 为 Phase 10 列表/创建放置钉测）。
- `src/models.rs` + `src/models/tests.rs` — dsh 0.4 `models` Remote 命名空间（`catalog`/`initializeDefaultModel`；`config_batch::dispatch` 认领）。
- `src/mcp_manager.rs` + `src/mcp_manager/tests.rs` — dsh 0.4 `mcpManager` Remote 命名空间（`watch` adapter-poll 流 `mcp-watch`、`restart`/`probe` unary；inject `mcpManager`）。
- `src/session/search_stream.rs` — `session/searchStream` 流式搜索（dsh 0.4 取代 unary `session/search`；映射 `matches`/`done` 帧与 archived/seen/expanded/continuation 过滤）。
- `src/session/events.rs` + `src/session/tests_events.rs` — `session/events`（dsh 0.4 取代 `session/page`：回复 `{records, cursor, hasMore}`，省略 `throughSeq` 选观察日志末尾）与 `session.follow` 的 `activate`（dsh `session-follow-activation`：仅 `true` 时在开帧快照后恢复冷普通 Agent，失败受控，subagent 永不普通激活）。
- `session/fork`：普通 fork 的 meta 不带 `parentSession`（独立会话）。
- `src/roster/search.rs` + `src/roster/search_tests.rs` — dsh 0.4 `workspaceFiles/search`（ripgrep 名称/路径检索；经 `subprocess` 服务面 spawn/collect/wait/terminate/dispose，超条目上限重跑 `--sort=path`，按深度/UTF-16 路径排序并截断）。
- `src/wire_link.rs` — copied vtable 的 `require` 循环与 `grant`。

## 数据流与状态机

- 每 `/api` 请求：载体（`fr-web`，持 socket、已做 connection 准入）交来一份 `RouteRequest`（含已准入 `peer`）。
  - exact 路由（`/api/file`、`/api/session.export`、deliverables）→ `dispatch_route` 按 pathname 分派，大响应走 `bodyStream` 游标（载体逐块 `body-chunk`，释放走 `cancel-body`）。
  - 未命中 exact 的 `/api/<ns>/<method>` → 网关的 `/api` prefix 座位（`typertGateway#rpc-dispatch`）完成信封/schema/access 后调 `webApi#rpc-call` → `session::dispatch` 按命名空间派发。
- `session::dispatch`（`Some(RpcResult)` = 认领，`None` = 交后续适配器）：16 unary 方法经 `Services::call` 组合 `agent`/`session-persistence`/`session-projections`/`session-projection-cache`/`session-title`/`llm`/`attachments`；写前对冷会话先 `agent#resume`（`ensure_live`）；图片部件经 `attachments#save-images` 提升为持久引用；队列变更经 `agent#inbox-mutate` 落 loop 侧 durable splice。`follow/control`（stream）与 `attachment`（multipart）归 W2-c。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 域失败答 dsh 错误码（`session/*`、`gateway/*`）；域服务不可达答 `gateway/internal`；绝不伪造业务值（`openWorkspacePath` 不伪造 `opened`、`searchStream` 无 provider 答 `available:false` 的 done 帧、`projections` 缺失答 `session/projections-unavailable`）。`ensure_live` 的冷会话 resume 失败映射：not found → `session/not-found`；`session/writer-held` token（`coded_error_detail`）→ `session/writer-held`（message 为 detail、details `{sessionId}`）；其他 → `gateway/internal`。
- 服务名常量 owner 侧以测试钉住（附录 v3 §9.1 行表）。
- descriptor 静态 inject 与附录行表逐字一致；provider 契约卡钉无环。
- 体游标表在 `teardown` 前清空；无自有线程。

## 测试与合约

- `cargo test -p fr-web-api`。
- 合约：W0 装配 `task-req-fr-web-w0-assembly.spec.md`（`REQ-FR-WEB-ASSEMBLY`）、W1-d exact routes `task-req-fr-web-w1d-api.spec.md`（`REQ-FR-WEB-API`）、W2-a 派发桥 `task-req-fr-web-w2a-rpc-bridge.spec.md`（`REQ-FR-WEB-RPC`）、W2-b session 命名空间 `task-req-fr-web-w2b-session.spec.md`（`REQ-FR-WEB-SESSION`）。
- 单元/集成：`src/*` 内联测试 + `src/session/tests.rs`（脚本化 `Services` 假逐方法钉转发与错误映射）。

## 0.4 对齐（Phase 9 切片 2）
- `session/attachment` 端点接受 `{sessionId, attachment: ImageAttachmentRef}`（完整引用），不读 Session 日志、不检查 membership/Session 存在；旧 `{sessionId, attachmentId}` 形状与不完整引用以 `gateway/bad-request` 拒绝；附件错误映射为 `session/attachment-invalid`（message/reason）。

## 0.4 对齐（Phase 10 切片 1）
- `workspace/updateEnvironment` 转发 `environments.setResources`（未知环境 → `workspace/environment-not-found`，消息 `environment "<id>" not found`；资源校验失败 → `workspace/environment-resources-invalid`，details 带请求 `resources`）；`workspace/checkResources` 转发 `environments.unavailable` 回 `{unavailable}`；`workspace/baseline` 与 follow 帧透传 `environments`/`environment`/`environmentRemoved`。
- `workspaceFiles` 五 RPC 改带 `workspaceFileScopeId` + `WorkspaceLocation`（`{path, hostId?}`）：`path` 必须为绝对路径（POSIX/盘符/UNC，无 NUL）否则 `gateway/bad-request`；`hostId` 非空无 NUL 且 fr 无远程 fs 提供者一律 `workspace-file/host-not-authorized`；`list`/`changes` 仍以 session scope 根 `contains` 限定；`readBytes` 带绝对 `options.baseFile` 时以其为普通文件锚点，`location.path` 必须为相对路径（否则 `gateway/bad-request` `path must be relative when baseFile is provided`）并按 base 文件目录词法解析（POSIX/win32；dsh `relativePath`，两侧均不限定 workspace）。`workspaceFiles/search` 第六 RPC 由 Phase 10 workspace-search 切片补齐（见下）。
- `workspace/archiveSession` 透传可选 `stopActivity`；新增 `workspace/archiveAllSessions`（未知 workspace → `workspace/not-found`）；`registry_error` 解码结构化错误（对象或 JSON 字符串）为 `{code, message, details}`，使 `workspace/session-active`/`workspace/sessions-active` 原样上抛。

## 0.4 对齐（Phase 10 切片 2b）
- `sessionStatus`（dsh `ui-session-status` 宿主半）：`src/session_status.rs` 进程内 `SessionStatusState`（`completedTurn`/`failed`/`readTurn`/`manualUnread`、有界变更 feed）；`on_event` 的 `session/event` 仅 `turn/end` 更新（`reason.kind == "error"` → failed）；`sessionStatus/mark`（unread/read/acknowledge 合同，live 或持久化元数据存在性校验，`session-status/not-found`/`unavailable`）；`sessionStatus/follow` 为 baseline + `session-status-<uuid>` adapter-poll 流；teardown 调 `close()` 清空。descriptor：`mark` session-scoped unary、`follow` global stream。
- `session/list` 仍只回 `running`/投影事实；阅读状态独立走 `sessionStatus/follow`，不写入日志/存储。
- `mcpManager`（dsh 0.4 Remote 面）：`src/mcp_manager.rs` 转发 `restart`/`probe`（服务拒绝解包为 `gateway/internal` 消息）与 `watch`（`mcpManager#watch-open` 快照 + `mcp-watch` adapter-poll 尾，poll 走 `mcpManager#watch-poll` 版本游标）。descriptor：`watch` global stream、`restart`/`probe` global unary（`name` 必填）；`fr-web-api` 静态 inject `mcpManager`。`mcp-manager/status` 不在 dsh 0.4 转发白名单。

## 0.4 对齐（Phase 10 切片 2a）
- `models` 命名空间：`models/catalog` 回 `{auxiliarySlots?,auxiliaryAutomatic?,default,routableProviders,groups,failures}`（`default` 来自 `agent-default-model#currentSelection`，模型带 listing `badge`；`auxiliarySlots` 来自 `auxiliaryModel#list`，`auxiliaryAutomatic` 来自 `auxiliaryModel#preview-automatic`，服务不可用时省略两字段）；`models/initializeDefaultModel` 对齐 dsh：先经 `llm#listConfigurableProviders` + `settings#listNamespaces` + `credentials#describe` 检查已配置 API key（跳过 `deepseek-account`；settings 不可用答 `models/provider-credentials-unavailable`，credentials 读取失败保留原消息）并返回 void；否则读 `deepseek-account` 组首模型（缺失答 `models/provider-models-unavailable`，消息 `provider "deepseek-account" has no available models`）；已保存默认属于该组时返回 void；需要改写默认时因无 `saveSelection` fail-closed 答 `gateway/internal`（偏差）；`session` 不再导出 `modelCatalog`/`initializeDefaultModel`。
- `session/list` 每行带 `projections` 摘要（live `session-projections#checkpoint`+`view` → `sequenced`；cold `session-projection-cache#getProjectionsFromCache` → `cached`，标题回落保留）；`blank` 取自 `sessionListMetadata.blank`（缺省 false）；`updatedAt = max(createdAt, sessionListMetadata.lastPromptAt)`。
- `session/create` 命名会话：不存在 → 按命名 id 创建；已存在 → 仅未归档、属于请求 Workspace（如给出）、空白（live `turnBoundary` 未开始或 cold 缓存 `sessionListMetadata.blank=true`）时复用，否则铸造新 id 且不改原会话。

## 0.4 对齐（Phase 10 workspaceFiles/search）
- `workspaceFiles/search`（第六 RPC；`src/roster/search.rs`）：session-scoped unary，参数 `workspaceFileScopeId`/`location`/`request`。`request` 校验 `query`/`excludedPaths`/`includeHidden`/`respectGitignore`，query 经 JS trim 后为空答 `gateway/bad-request` `query must not be blank`；`resolve_scope` 要求持久化会话存在（未知 scope 答 `gateway/lookup-not-found`，不再回落默认目录），scope 与 location 均经 `fs#resolve` 后 `fs.contains` 限定，目标 stat 目录校验（outside-workspace / host-not-authorized / not-found / not-directory）。
- 经 `subprocess` 面（descriptor optional `subprocess`，ABI v11 D38；缺席答 `workspace-file/search-failed` `Workspace file search requires a subprocess provider`）解析 `FR_RIPGREP` 否则 `rg`，argv 以 `--no-config` 开头，`--files` + 可选 `--sort=path` + `--null` + `--path-separator=/` + `--hidden`/`--no-ignore` + VCS 与 `excludedPaths` 的 `--glob=!`（含 `/` 前缀 + 元字符字面转义）；stdout 以 collect 流切片读取 NUL 记录（`waitOutput` 512 KiB `max_bytes` 分页 + `wait_from` 等待游标，单条回复保持在宿主 16 MiB 回复上限内；`sealed` 且切片满时继续分页），超 `search.maxEntries`（100000）终止并以 `--sort=path` 重跑；结果按深度再 UTF-16 路径排序、截断 `search.maxResults`（512），`incomplete` = 末次列举被终止或退出码 2。
- 失败映射：spawn/读取/等待失败、退出码非 {0,1,2} 或带 signal、超时（`timeoutMs` 30000）均答 `workspace-file/search-failed` 并带 dsh 文案；所有失败/提前终止路径 terminate + wait（未确认 settle 时保留句柄行并 stderr 诊断，不对可能存活进程 dispose）+ dispose。偏差：collect 无 pipe 流（stdout 保留窗 64 MiB；512 KiB 分页防 16 MiB 回复上限）、无 per-call abort signal、Web 右栏文件树暂无搜索框 UI（客户端仅导出 `workspaceFileSearch`）。

## 0.4 对齐（Phase 10 schedule 垫片删除）
- `schedule` 命名空间（`src/roster/mod.rs`、`src/descriptors.rs`）：删除 pre-0.4 兼容垫片——`schedule/list {sessionId}` 旧 `{records}` 过滤与 `schedule/delete` 垫片退役（`delete` 不再认领，删除走 `schedule/edit {id, action:'delete'}`）；descriptor 去掉 `delete` 行以及 `list`/`history` 的 `sessionId` 字段（`list` 参数为 `active`/`limit`/`offset`，`history` 为 `id`/`limit`/`before`）。`schedule/catalog` 把服务 wire 的 `{entries}` 投影为裸 `ScheduleCatalogEntry[]`（dsh 0.4 `@Remote` 契约；服务缺 `entries` 答 `gateway/internal`）。

## 0.4 对齐（Phase 10 session-auto-resume）
- `sessionAutoResume`（dsh 0.4 可选实验包 `@deepseek-ai/dsh-session-auto-resume` 的 Remote 面）：`src/session_auto_resume.rs` 转发 `decide`（校验 `decision` 对象：仅 `resume`/`dismiss`/`acknowledge` 键，`resume`/`dismiss` 必需字符串数组、`acknowledge` 可选字符串数组，非法答 `gateway/bad-request`；服务拒绝/传输失败解包为 `gateway/internal`）与 `watch`（服务 `watch-open` 快照 + `session-auto-resume-<uuid>` adapter-poll 尾，poll 前缀路由到服务 `watch-poll` 透传 `frames`/`cursor`/`closed`）。descriptor：`watch` global stream、`decide` global unary（`decision` 必填 any）。
- `fr-web-api` **不**静态 inject `sessionAutoResume`：`fr-session-auto-resume` 行默认在 web bundle 关闭（`disabled: true`），启用后插件 setup 以 `grant("webApi","sessionAutoResume")` 授权本 row 调用；插件缺席时 `decide`/watch-open 答 `gateway/internal`，浏览器卡片隐藏并经退避重开流。

## 0.4 对齐（Phase 10.3 可选依赖）
- descriptor `optional`（ABI v11 D38）：`auxiliaryModel`、`subprocess` 从静态 inject 迁出；`models/catalog` 在 `auxiliaryModel` 缺席（`inactive_dependency`）时静默省略 `auxiliarySlots`/`auxiliaryAutomatic`，`workspaceFiles/search` 在 `subprocess` 缺席时答 `workspace-file/search-failed` `Workspace file search requires a subprocess provider`。

## 0.4 对齐（Phase 10.6 terminal watch）

- `terminal` 命名空间新增 `watch` stream 行（参数 `sessionId`）：`terminal_jobs::terminal_watch_open` 经 terminals `METHOD_WATCH_OPEN`（4013）取开场 roster 作首帧，尾 `{kind:"adapter", streamId:"term-watch-…", cursor:0}`；`plugin_shell/streams.rs` 的 `stream_poll` 按 `term-watch-` 前缀转发 `METHOD_WATCH_POLL`（4014）透传 `frames`/`cursor`/`closed`。

## 0.4 对齐（Phase 10.5 workspace search 流式与取消）

- `workspaceFiles/search` 以 `stdout: "pipe"` spawn ripgrep，经 `subprocess#METHOD_READ_STREAM`（11）循环读取 raw 块（64 KiB 背压块，跨块保留残片、EOF 收尾无 NUL 记录、每条记录 lossy 解码）；不再使用 `waitOutput` 512 KiB 分页与 64 MiB 保留窗。
- per-call 取消：`rpc-call` 把当前 `rpcId` 带入 `WireServices.rpc_id`；`Services::call_cancelled()`（默认 false）经 `webServer#call-cancelled` 探测；搜索每轮先查取消/超时，取消答 `gateway/cancelled`（`Remote invocation "workspaceFiles/search" was aborted`）并终止/dispose 进程；`fr-web` 的 `/api/rpc-cancel` 记录该 rpcId。
- 客户端：`workspaceFileSearch(..., signal?)` 透传 `AbortSignal`；右栏 FilesBody 搜索 UI 以 AbortController 取消上一搜索（`web/src/components/rightdock/files-body.tsx` / `files-search.ts` / `files-search-panel.tsx`）。
