spec: task
name: "Phase 10.5：Web 客户端 UI 补齐（搜索流式/取消 + 右栏文件树搜索 + fuzzysort + i18n 席位）"
tags: [requirements, web, workspace, search, i18n, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-WEB-WORKSPACE]
---

## Intent

补齐 Phase 10 的 Web 客户端 UI 偏差：`workspaceFiles/search` 的 rg stdout 改为 `subprocess` 的 raw pipe 流式读取（`readStream`，64 KiB 背压块），并传播 Web 客户端 `AbortSignal` 的 per-call 取消（浏览器在 `/api/rpc-cancel` 宣告 `rpcId`，宿主经 `webServer#call-cancelled` 轮询并终止搜索，答 `gateway/cancelled`）；右栏文件树新增 dsh `ui-sidebar-files` 搜索框 UI（搜索条、隐藏项开关、排除规则设置面板、工作区级持久化偏好、合成结果树与高亮、空结果提示/截断/不完整/失败重试）；共享搜索过滤改为 dsh 的 `fuzzysort@4.0.2` 精确评分（引入 npm 依赖并移植 `text-search.ts`）；`session-auto-resume` 恢复卡片词典迁入 Web locale 席位（dsh 八语字典注册，默认 zh）。`mcpManager` Connectors/OAuth 管理页保持记录（account/OAuth 在既有排除面，不实现）。

## Decisions

- `fr-wire` MUST 新增：`subprocess`/`subprocess-ssh` 的 `METHOD_READ_STREAM = 11`（`{handle, stream, timeout_ms}` → `{data: base64, eof}`）；`web_server` 的 `METHOD_CALL_CANCELLED = 24`（`{rpcId}` → `{cancelled: bool}`）与 `RPC_CANCEL_PATH = "/api/rpc-cancel"`；`web_rpc::CODE_CANCELLED = "gateway/cancelled"`。
- `fr-shell` MUST 接受 stdio 输出模式 `"pipe"`（`WireOutputPlain::Pipe` → `OutputMode::Pipe`），子进程 stdout/stderr 的 raw pipe 经 `PipeChannel`（单块 64 KiB 背压，消费取走才读下一块）暴露给 `readStream`；未以 pipe 模式 spawn 的流答 `handle <h> has no streamed <stream> stream`；远程（`subprocess-ssh`）委托透传 method 11。
- `fr-subprocess-ssh` MUST 支持 `OutputKind::Pipe`（stdio `"pipe"`），把 SSH helper 的 raw 输出流转入同一 `PipeChannel` 并实现 `METHOD_READ_STREAM`；`dispose` 关闭通道。
- `fr-web` MUST 维护每-RPC 取消登记表（`CallCancellation`，300s TTL）：`/api/rpc-cancel`（POST `{rpcId}`，经 `/api` 鉴权，绕过网关以免被目标调用的实例锁阻塞）记录取消；`webServer#METHOD_CALL_CANCELLED` 读取同一登记表；无 listener/空 id 答 false；畸形请求答 400/405。
- `fr-web-api` MUST：`WireServices` 携带当前 `rpc-call` 的 `rpcId`，`Services::call_cancelled()` 经 `webServer#call-cancelled` 探测（默认 false）；`workspaceFiles/search` 以 `stdout: "pipe"` spawn rg，经 `METHOD_READ_STREAM` 循环读取 raw 块，按 NUL 切分记录（跨块保留残片，EOF 收尾尾记录，无效 UTF-8 逐记录 lossy 解码），每次循环先查取消/超时；取消答 `gateway/cancelled`（消息 `Remote invocation "workspaceFiles/search" was aborted`）并终止/dispose 进程；其余错误文案与既有 dsh 对齐保持不变。
- Web transport MUST 在带 `AbortSignal` 的 unary RPC abort 时向 `api/rpc-cancel` POST `{rpcId}`（尽力而为），并保持原 fetch 的 signal 传递；`workspaceFileSearch(rpc, sessionId, location, request, signal?)` 把 signal 传给 `rpc.call`。
- 右栏 FilesBody MUST 提供搜索：头部搜索开关；搜索条含设置钮、查询框（Escape 清空）、显示隐藏项开关（`includeHidden`）与清空钮；每个查询/偏好变化以 AbortController 取消上一搜索并调用 `workspaceFiles/search`（`excludedPaths`=启用规则序、`respectGitignore`），结果合成全展开树并按查询忽略大小写高亮名称；显示结果数、pending、空结果过滤器提示、truncated/incomplete 说明与失败重试；设置面板编辑草稿规则（默认 22 项、校验/去重/置顶、启用开关、删除、还原默认）与 `.gitignore` 开关（即时生效），关闭时保存差异；偏好按 `searchWorkspaceKey(cwd)` 持久化于 localStorage `dsh.sidebar-files.workspace-search.v1`（仅存与默认不同的字段，全默认删除条目）。
- Web 共享搜索 MUST 引入 `fuzzysort@4.0.2` 并逐字移植 dsh `util/text-search`（fuzzy 尾目标 `fuzzysort.prepare`/`single` 评分与 word-start 约束、fuzzy 前缀/子串/子序列/子串键四级、每词必中、稳定排序、update 复用预备键）。
- Web locale 席位 MUST 提供命名空间字典注册、active 切换、active → en → zh → key 回退、占位符替换与 React `useTranslate`/`useLocale`；`session-auto-resume` 注册 dsh zh/en/ja/es/fr/de/ru/pt 八语字典、卡片与 `autoResumeT` 经席位解析（默认 zh），日期格式跟随 active locale；Connectors/OAuth 管理页不实现（排除面，记录于 task_plan）。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`：locale 偏好未接 Host settings（默认 zh，无语言切换 UI）；取消仅覆盖带 `rpcId` 的 unary 聚合调用（搜索为唯一长调用消费者）。

## Boundaries

### Allowed Changes
- crates/fr-wire/src/services/session.rs
- crates/fr-wire/src/services/misc.rs
- crates/fr-wire/src/services/web.rs
- crates/fr-wire/src/web_rpc.rs
- crates/fr-shell/src/lib.rs
- crates/fr-shell/src/output.rs
- crates/fr-shell/src/subprocess.rs
- crates/fr-shell/src/service.rs
- crates/fr-shell/src/service/service_subprocess.rs
- crates/fr-shell/src/service/tests.rs
- crates/fr-shell/src/service/pipe_tests.rs
- crates/fr-subprocess-ssh/src/service.rs
- crates/fr-web/src/cancel.rs
- crates/fr-web/src/lib.rs
- crates/fr-web/src/http/listener.rs
- crates/fr-web/src/plugin_shell.rs
- crates/fr-web/src/plugin_shell/control.rs
- crates/fr-web-api/src/services.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/plugin_shell/rpc_dispatch.rs
- crates/fr-web-api/src/session/promote.rs
- crates/fr-web-api/src/roster/search.rs
- crates/fr-web-api/src/roster/search_tests.rs
- crates/fr/tests/web_components_phase10.rs
- crates/fr/tests/workspace_search_entry.rs
- web/src/transport/rpc.ts
- web/src/api/workspace.ts
- web/src/components/rightdock/files-body.tsx
- web/src/components/rightdock/files-search.ts
- web/src/components/rightdock/files-search-panel.tsx
- web/src/components/rightdock/dock-labels.ts
- web/src/components/ui-primitives/text-search.ts
- web/src/i18n/locale.ts
- web/src/components/session-auto-resume/locales.ts
- web/src/components/session-auto-resume/RecoveryCard.tsx
- web/src/styles/shell.css
- web/package.json
- web/package-lock.json
- web/tests/transport/rpc.test.ts
- web/tests/api/workspace.test.ts
- web/tests/components/files-search.test.ts
- web/tests/components/text-search.test.ts
- web/tests/components/locale-seat.test.ts
- web/tests/components/session-auto-resume.test.ts
- crates/*/AGENTS.md
- web/AGENTS.md
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-5-web-client-ui.spec.md
- specs/generated/task-req-fr-phase10-workspace-search.spec.md
- specs/generated/task-req-fr-phase10-web-client-parity-a.spec.md
- specs/generated/task-req-fr-phase10-session-auto-resume.spec.md
- .planning/**

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长
- 不得实现 Connectors/OAuth/account 面（排除清单）
- 不得把账号/OAuth、Host 语言设置、其他入口 UI 混入本切片

## Completion Criteria

Scenario: workspaceFiles/search 以 raw pipe spawn 并流式读取 rg stdout
  Test:
    Package: fr-web-api
    Filter: search_dispatch_matches_names_paths_and_sorts_shallow_first
  假设 伪造 subprocess 脚本化 sealed rg 进程
  当 执行 search
  那么 spawn 的 stdio.stdout 为 "pipe"，结果按 dsh 匹配/排序，spawn 携带规范目录与预算

Scenario: 跨块记录收集、结果截断与 EOF 尾记录
  Test:
    Package: fr-web-api
    Filter: search_dispatch_streams_records_caps_results_and_reports_trailing_data
  假设 伪造 subprocess 按多段边界返回 raw stdout 块（含跨块多字节与末尾无 NUL 记录、大列表）
  当 执行 search
  那么 完整记录被收集，超出 maxResults 截断并置 truncated，EOF 收尾尾记录

Scenario: 客户端 abort 时搜索答 gateway/cancelled 并终止进程
  Test:
    Package: fr-web-api
    Filter: search_dispatch_stops_and_reports_gateway_cancelled_when_the_call_is_aborted
  假设 取消在扫描前或流读取中途记录
  当 执行 search
  那么 扫描前不 spawn；中途取消立刻停止读取、终止并 dispose 进程，答 gateway/cancelled 与 dsh 消息

Scenario: 超时清理与无效 UTF-8 记录 lossy 收集
  Test:
    Package: fr-web-api
    Filter: search_dispatch_fails_on_timeout_and_collects_invalid_utf8_records
  假设 进程不产出且超时，或 stdout 含无效 UTF-8 字节并正常 EOF
  当 执行 search
  那么 超时答 workspace-file/search-failed 并 terminate/dispose；无效字节按记录 lossy 解码收集

Scenario: fr-shell readStream 排空 raw pipe 并拒绝非 pipe 流
  Test:
    Package: fr-shell
    Filter: subprocess_read_stream_drains_a_raw_pipe_until_eof
  假设 以 stdout "pipe" spawn 真实 /bin/sh printf 输出
  当 反复调用 readStream 直至 eof，并读取 collect 面与对 collect 句柄调用 readStream
  那么 读出完整 raw 字节且 eof 置位；collect 面为空；非 pipe 句柄与非法超时被拒绝

Scenario: 载体 /api/rpc-cancel 路由记录 rpcId 并校验请求
  Test:
    Package: fr-web
    Filter: the_rpc_cancel_route_records_one_posted_rpc_id
  假设 构造 POST/GET/空 id/非 JSON 的取消请求
  当 调用 rpc_cancel_response
  那么 POST 记录该 rpcId 并答 200；GET 答 405；空 id 与非 JSON 答 400

Scenario: webServer#call-cancelled 探测同一取消登记表
  Test:
    Package: fr-web
    Filter: the_call_cancelled_probe_reads_the_carrier_registry
  假设 空登记表与记录一个 rpcId 后
  当 向 webServer#call-cancelled 发送三个 rpcId 与空 id
  那么 仅被记录的 id 答 cancelled=true，其余与空 id 答 false

Scenario: Web 源合约钉住 Phase 10.5 客户端面
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_phase_10_5_web_surfaces
  假设 读取 web 源码
  当 检查 transport 取消宣告、搜索 API signal、右栏搜索 UI/面板/规则树偏好、fuzzysort 依赖与移植、locale 席位与恢复卡片接线
  那么 各锚点存在

Scenario: 真实 Web 装配经 fr-shell 运行真实 ripgrep
  Test:
    Package: fr
    Filter: web_assembly_serves_workspace_files_search_over_real_ripgrep
  假设 真实 cdylib 装配启动 web profile
  当 经网关调用 workspaceFiles/search
  那么 返回排序匹配与推断目录、隐藏项受控/排除生效、空白 bad-request、scope 外 outside-workspace
