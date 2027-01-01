spec: task
name: "Phase 10 切片 1b：workspaceFiles WorkspaceLocation wire（workspaceFileScopeId + {path, hostId?} + 绝对路径校验 + 客户端）"
tags: [requirements, web, workspace, rpc, phase10]
satisfies: [REQ-FR-WEB-WORKSPACE, REQ-FR-WEB]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 10 切片 1b 的 `workspaceFiles` wire 变更：五个已有 RPC（read/readBytes/stat/list/changes）改带 `workspaceFileScopeId` 与 `WorkspaceLocation`（`{path, hostId?}`），`location.path` 必须为绝对路径（POSIX/Windows 盘符/UNC，无 NUL），`hostId` 非空且 fr 无远程文件系统提供者时拒绝 `workspace-file/host-not-authorized`；`readBytes` 的 `baseFile` 为绝对锚点文件、`location.path` 必须为相对路径（dsh `relativePath`）；Web 客户端同步到新 wire 形状并导出 `WorkspaceLocation` 类型。

## Decisions

- 适配器 MUST：`workspaceFiles` 的 scope 取自 `workspaceFileScopeId`（非空字符串，缺失/空 → `gateway/bad-request` `workspaceFileScopeId must be a non-empty string`）；session-scoped 访问资源读取同字段；`officeKit/render` 的既有 `workspaceFileScope.sessionId` 形状保留（fr office 适配器自有字段）。
- 适配器 MUST：`location` 必须是带字符串 `path` 的对象；`hostId` 出现时必须为非空无 NUL 字符串（否则 `gateway/bad-request` `hostId must be a non-empty string when provided`），且因 fr 无远程 fs 提供者一律答 `workspace-file/host-not-authorized`（消息 `Execution host "<id>" is not authorized for this Session`，details `{host}`）。
- 适配器 MUST：`path` 必须是绝对路径（`/`、`\\` UNC 或 `[A-Za-z]:[/\\]`）且无 NUL，否则 `gateway/bad-request` `path must be an absolute path`；相对路径不再拼接 scope。`list`/`changes` 仍以 session scope 根做 `contains` 限定并答 `workspace-file/outside-workspace`；`readBytes` 带绝对 `options.baseFile` 时以其为锚点（必须为绝对路径且为普通文件，否则 `baseFile must be an absolute path` / `workspace-file/not-found` / `workspace-file/not-regular-file`），`location.path` 必须为相对路径（非空、无前导 `/`、无 scheme 前缀、无 NUL，否则 `gateway/bad-request` `path must be relative when baseFile is provided`），按 base 文件目录的词法语法解析（POSIX 或 Windows 盘符/UNC）。
- 描述符 MUST：`workspaceFiles/read` 参数为 `workspaceFileScopeId`、`location`、`range?`；`readBytes` 为 `workspaceFileScopeId`、`location`、`options?`；`stat`/`list` 与 `changes` 为 `workspaceFileScopeId`、`location`（均 session-scoped）。
- Web 客户端 MUST：`workspaceFileRead`/`workspaceFileReadBytes`/`workspaceFileList` 发送 `{workspaceFileScopeId, location: {path}}`；导出 `WorkspaceLocation`。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`（`workspaceFiles/search` 第六 RPC 与远程 host fs 留待后续）。

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- web/src/api/**
- web/tests/e2e/roster.spec.ts
- crates/fr-web-api/AGENTS.md
- specs/generated/task-req-fr-phase10-workspace-files-location.spec.md
- doc/size-baseline.json

### Forbidden
- Do not weaken or remove the source requirement clauses.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 `workspaceFiles/search`、archive admission/stop 等后续切片混入本切片
- 不得新增跨 crate 直接依赖或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: workspaceFiles/read 按 location 绝对路径读取并切页
  Test:
    Package: fr-web-api
    Filter: the_workspace_files_read_cuts_the_requested_line_window
  假设 请求带 workspaceFileScopeId 与 location.path 绝对路径和 range
  当 workspace_files_dispatch read 执行
  那么 返回请求的页偏移/文本/行数/eof 与绝对路径

Scenario: workspaceFiles 拒绝相对路径、未授权 host 与缺失 scope
  Test:
    Package: fr-web-api
    Filter: the_workspace_files_location_validates_absolute_paths_and_hosts
  假设 请求分别带相对 path、非空 hostId、空 hostId、缺失 workspaceFileScopeId、绝对 baseFile + 相对 location.path、绝对/相对 baseFile
  当 workspace_files_dispatch 执行
  那么 依次答 gateway/bad-request、workspace-file/host-not-authorized、gateway/bad-request、gateway/bad-request、按 baseFile 目录解析的相对读取、baseFile 路径校验拒绝

Scenario: workspaceFiles/list 以 scope 根限定并截断
  Test:
    Package: fr-web-api
    Filter: the_workspace_files_list_confines_and_truncates
  假设 location.path 在 scope 外或等于 scope 根
  当 workspace_files_dispatch list 执行
  那么 外部路径答 workspace-file/outside-workspace，根目录列出条目且 path 为空

Scenario: workspaceFiles/changes 以 location 绝对路径做 scope 限定后拒绝 watch
  Test:
    Package: fr-web-api
    Filter: the_changes_stream_refuses_with_watch_unsupported
  假设 请求带 workspaceFileScopeId 与绝对 location.path
  当 workspace_stream_dispatch workspaceFiles/changes 执行
  那么 答 workspace-file/watch-unsupported 且 details.path 为绝对路径

Scenario: workspaceFiles 描述符表为 0.4 wire 形状
  Test:
    Package: fr-web-api
    Filter: the_descriptor_table_covers_the_w4a_roster_rows
  假设 读取 descriptors()
  当 查找 workspaceFiles/read 与 workspaceFiles/changes
  那么 read 参数依次为 workspaceFileScopeId/location/range，changes 参数为 workspaceFileScopeId/location，均为 session-scoped
