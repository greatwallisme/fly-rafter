spec: task
name: "Phase 10：workspaceFiles/search 第六 RPC（ripgrep 名称/路径检索）"
tags: [requirements, web, workspace, rpc, search, phase10]
satisfies: [REQ-FR-WEB-WORKSPACE, REQ-FR-WEB]
---

## Intent

补齐 dsh 0.4 `workspaceFiles` 第六个 RPC `search`：在 Session scope 授权的目录内，经 `subprocess` 服务面调用 ripgrep 列举文件，按名称（无 `/` 查询）或相对路径（含 `/` 查询）做大小写不敏感子串匹配，推断匹配文件的祖先目录，按深度再路径排序并截断到结果上限；超条目上限时重跑 `--sort=path` 列举并报告 `incomplete`。适配器同时注册 session-scoped 描述符、静态注入 `subprocess` 服务，并在 Web 客户端导出 `workspaceFileSearch` 调用面。

## Decisions

- 适配器 MUST：`workspaceFiles/search` 描述符为 session-scoped unary，参数依次为 `workspaceFileScopeId`（必填 string）、`location`（必填 any）、`request`（必填 any）；`fr-web-api` 以 optional 声明 `subprocess`（fr-shell 的 subprocess 面；缺席按 Phase 10.3 降级）。
- 适配器 MUST：`request` 校验 `query` 为字符串、`excludedPaths` 为字符串数组、`includeHidden`/`respectGitignore` 为布尔；缺失或类型错误答 `gateway/bad-request`；`query` 按 ECMAScript trim（含 BOM）裁剪后为空答 `gateway/bad-request` `query must not be blank`。
- 适配器 MUST：沿用 `resolve_scope` + `resolve_location_path` + `fs` `contains` 限定：未知 `workspaceFileScopeId` 答 `gateway/lookup-not-found`（`field: workspaceFileScopeId`，不再回落到默认目录），scope 与目标均经 `fs#resolve` 后比较；外部路径答 `workspace-file/outside-workspace`；未授权 `hostId` 答 `workspace-file/host-not-authorized`；目标缺失答 `workspace-file/not-found`，非目录答 `workspace-file/not-directory`（details 带 `kind`）；以上拒绝都不得 spawn ripgrep。
- 适配器 MUST：ripgrep 命令行以 `--no-config` 开头，随后依次为 `--files`、可选 `--sort=path`、`--null`、`--path-separator=/`、可选 `--hidden`（`includeHidden`）、可选 `--no-ignore`（`!respectGitignore`）、VCS 元数据名（`.git`/`.svn`/`.hg`/`.bzr`/`.jj`/`.sl`）与 `excludedPaths` 的 `--glob=!` 转义项（含 `/` 的排除项加 `/` 前缀，glob 元字符 `\*?[]{}!` 字面转义）；ripgrep 路径按非空 `FR_RIPGREP`（空白或非 Unicode 即失败）否则 `rg` 解析；在 `target_key` 目录下运行。
- 适配器 MUST：以 `subprocess` 的 raw pipe 流式读取 NUL 分隔路径（Phase 10.5：spawn `stdout: "pipe"`，经 `METHOD_READ_STREAM` 的 64 KiB 背压块循环读取；跨块保留残片、EOF 收尾无 NUL 尾记录、每条记录 lossy 解码 UTF-8）；每次读取循环先查客户端取消（`Services::call_cancelled()` 经 `webServer#call-cancelled`，由 `/api/rpc-cancel` 记录）与超时，取消答 `gateway/cancelled`（`Remote invocation "workspaceFiles/search" was aborted`）并终止/dispose 进程；条目超过 `search.maxEntries`（默认 100000）时终止首次列举并以 `--sort=path` 重跑；结果按 `/` 段数升序再按 UTF-16 路径序排序，截断到 `search.maxResults`（默认 512）并置 `truncated`；`incomplete` 为最后一次列举被提前终止或 ripgrep 退出码为 2。
- 适配器 MUST：匹配为大小写不敏感子串：`query` 不含 `/` 时只匹配条目 basename，含 `/` 时匹配相对路径；匹配文件的祖先目录按目录去重加入；空目录不出现；文件类型标 `file`、推断祖先标 `directory`。
- 适配器 MUST：spawn/读取/等待失败答 `workspace-file/search-failed` 并带 `Could not launch or read workspace file search: <cause>; the subprocess provider must be able to execute the packaged ripgrep binary`；退出码不在 {0,1,2} 或带 signal 时答 `Workspace file search exited with code <code> and signal <signal>; check the subprocess provider[: <stderr>]`（缺失值写 `null`）；超过 `search.timeoutMs`（默认 30000）答 `Workspace file search timed out; narrow the workspace or increase search.timeoutMs`；失败/超时/提前终止路径 MUST 终止、等待并 dispose 进程句柄。
- Web 客户端 MUST：导出 `workspaceFileSearch(rpc, sessionId, location, request)`，发送 `{workspaceFileScopeId, location, request}` 并返回 `{matches, truncated, incomplete}`，错误按 `ApiError` 透传。
- 已知偏差（记录）：客户端取消经显式 `/api/rpc-cancel` 宣告（而非 socket 断连观测），只覆盖携带 `rpcId` 的聚合 unary 调用；取消登记表条目 300s TTL；`subprocess` 为 optional 声明；Web 右栏搜索框 UI 于 Phase 10.5 交付（`task-req-fr-phase10-5-web-client-ui`）。

## Boundaries

### Allowed Changes
- crates/fr-web-api/src/roster/**
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/AGENTS.md
- crates/fr-shell/src/subprocess.rs
- crates/fr-shell/src/service/service_subprocess.rs
- crates/fr-shell/src/service/tests.rs
- crates/fr-subprocess-ssh/src/service.rs
- crates/fr-wire/src/services/session.rs
- crates/fr-wire/src/services/misc.rs
- crates/fr-wire/src/services/web.rs
- crates/fr-wire/src/web_rpc.rs
- crates/fr-web/src/**
- crates/fr-subprocess-ssh/src/service.rs
- crates/fr/tests/workspace_search_entry.rs
- web/src/api/workspace.ts
- web/src/components/rightdock/**
- web/src/transport/rpc.ts
- web/src/api/index.ts
- web/tests/api/workspace.test.ts
- specs/generated/task-req-fr-phase10-workspace-search.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 archive admission、archive-worktrees、goal-round-driver、session-auto-resume 或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得改动 read/readBytes/stat/list/changes 的既有行为或工具目录/模型工具面

## Completion Criteria

Scenario: ripgrep 命令行按 dsh 顺序构造
  Test:
    Package: fr-web-api
    Filter: search_argv_builds_the_dsh_ripgrep_arguments
  假设 构造含 hidden/ignore 开关、VCS 名称与字面排除项的搜索规格
  当 分别生成未排序与 --sort=path 的 argv
  那么 参数顺序、VCS 排除、`--glob=!` 名称/路径前缀与 glob 元字符转义均与 dsh 一致

Scenario: 名称与相对路径匹配并按深度/路径排序
  Test:
    Package: fr-web-api
    Filter: search_dispatch_matches_names_paths_and_sorts_shallow_first
  假设 ripgrep 列举含 Button.tsx、button-group 子文件与 src/app 路径的文件
  当 分别以 `button` 与 `SRC/APP` 查询执行 search
  那么 结果包含匹配文件与推断祖先目录并按深度再 UTF-16 路径排序，spawn 携带 `--no-config`、规范目录与预算

Scenario: 流式记录跨切片收集、结果截断与末尾无 NUL 记录
  Test:
    Package: fr-web-api
    Filter: search_dispatch_streams_records_caps_results_and_reports_trailing_data
  假设 伪造 subprocess 按多段可见长度返回 NUL 分隔 stdout（含末尾无分隔符记录）
  当 执行 search
  那么 所有完整记录被收集，超出 maxResults 时截断并置 truncated

Scenario: 空白 query 与畸形 request 被拒绝
  Test:
    Package: fr-web-api
    Filter: search_dispatch_rejects_a_blank_query_and_malformed_requests
  假设 请求的 query 仅含空白/BOM，或缺失 request 字段、query 非字符串
  当 执行 search
  那么 答 gateway/bad-request 且不调用 subprocess

Scenario: 未知会话 scope 在 spawn 前被拒绝
  Test:
    Package: fr-web-api
    Filter: search_dispatch_refuses_an_unknown_session_scope
  假设 workspaceFileScopeId 不在持久化会话列表中
  当 执行 search
  那么 答 gateway/lookup-not-found（details.field=workspaceFileScopeId）且不调用 subprocess

Scenario: scope 外目录与未授权 host 在 spawn 前被拒绝
  Test:
    Package: fr-web-api
    Filter: search_dispatch_refuses_an_outside_directory_and_unauthorized_host_before_spawning
  假设 contains 判定为外部或 location 带未授权 hostId
  当 执行 search
  那么 分别答 workspace-file/outside-workspace 与 workspace-file/host-not-authorized 且不 spawn

Scenario: 缺失目标与非目录目标映射 dsh 错误码
  Test:
    Package: fr-web-api
    Filter: search_dispatch_maps_missing_and_non_directory_targets
  假设 fs stat 答 FS_NOT_FOUND 或 file
  当 执行 search
  那么 分别答 workspace-file/not-found 与 workspace-file/not-directory（details.kind=file）且不 spawn

Scenario: 超过条目上限后按路径排序重跑并报告 incomplete
  Test:
    Package: fr-web-api
    Filter: search_dispatch_relists_path_sorted_after_hitting_the_entry_cap
  假设 未排序列举超过 maxEntries 条目，排序重跑落在上限内/仍超限
  当 执行 search
  那么 第二次 spawn 带 --sort=path，首轮被终止并 dispose，落在上限内时 incomplete=false、仍超限时 incomplete=true

Scenario: 退出码分类与启动/读取失败文案
  Test:
    Package: fr-web-api
    Filter: search_dispatch_classifies_exit_codes_and_launch_failures
  假设 ripgrep 退出 2/3、被信号终止、spawn 失败或读取失败
  当 执行 search
  那么 退出 2 保留结果并置 incomplete；退出 3/信号/spawn/读取失败答 workspace-file/search-failed 且消息逐字 dsh（含 stderr 尾）

Scenario: 超时清理与无效 UTF-8 记录 lossy 收集
  Test:
    Package: fr-web-api
    Filter: search_dispatch_fails_on_timeout_and_collects_invalid_utf8_records
  假设 subprocess 不产出且超过 timeoutMs，或 raw stdout 含无效 UTF-8 字节并正常 EOF
  当 执行 search
  那么 超时答 workspace-file/search-failed 并 terminate/dispose；无效字节按记录 lossy 解码收集

Scenario: 描述符注册第六 RPC 且命名空间认领该方法
  Test:
    Package: fr-web-api
    Filter: search_descriptor_registers_the_sixth_rpc_as_session_scoped
  假设 读取 descriptors() 并调用 workspace_files_dispatch("search")
  当 检查描述符与归属
  那么 search 为 session-scoped unary、参数为 workspaceFileScopeId/location/request，且命名空间认领方法

Scenario: 真实 Web 装配经 fr-shell subprocess 运行真实 ripgrep
  Test:
    Package: fr
    Filter: web_assembly_serves_workspace_files_search_over_real_ripgrep
  假设 真实 cdylib 装配启动 web profile 并创建记录工作目录的会话，目录含 Button.tsx/button-group、隐藏目录与 node_modules
  当 经网关调用 workspaceFiles/search（名称查询、隐藏+排除、空白 query、scope 外目录）
  那么 返回排序匹配与推断目录、隐藏项受控/排除生效、空白答 bad-request、scope 外答 outside-workspace
