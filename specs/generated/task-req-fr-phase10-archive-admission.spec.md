spec: task
name: "Phase 10 切片 1c：archive admission/stop（workspace/session-activity|stop|archived|unarchiving + archiveAllSessions + stopActivity）"
tags: [requirements, web, workspace, rpc, archive, phase10]
satisfies: [REQ-FR-WEB-WORKSPACE, REQ-FR-WEB]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 10 切片 1c 的 archive admission/stop 语义：`archiveSession` 接受 `stopActivity`，不带时先经 `workspace/session-activity` waterfall 询问活动并在非空时以结构化 `workspace/session-active` 拒绝且不写入，带时先写归档再派发 `workspace/session-stop`；每次持久归档后派发 `workspace/session-archived`；`unarchiveSession` 写入前派发 `workspace/session-unarchiving` 且拒绝时保留归档态；新增 `archiveAllSessions`（逐候选询问活动、任一活跃则以 `workspace/sessions-active` 拒绝且不写入、否则一次写入并派发 follow-up）；适配器与客户端同步。

## Decisions

- `fr-workspace` MUST：`ArchiveAdmission` seam（`activity`/`stop`/`archived`/`unarchiving`）由 plugin_shell 经复制 vtable 在插件自有 scoped 线程派发（`MODE_WATERFALL` 的 `workspace/session-activity`、`MODE_PARALLEL` 的 `workspace/session-stop`/`session-archived`/`session-unarchiving`）；未触及的 waterfall 链回显请求文档视为空活动列表。
- `fr-workspace` MUST：`archive_session(session_id, stop_activity)` —— 已归档 id 不询问不停止直接返回；未知 session 文案逐字；`!stop_activity` 时活动非空返回结构化错误 `{code:"workspace/session-active", message:"cannot archive session '<id>': the session is active (<kinds>)", details:{sessionId, activity}}` 且不写；写归档（同写清 pin）并发布 archived/pinned 帧；`stop_activity` 时写入后派发 stop（失败只记 stderr）；每次写入后派发 archived（失败只记 stderr）。
- `fr-workspace` MUST：`archive_all_sessions(workspace_id)` —— 未知 workspace 回 `None`；候选为过滤后的未归档成员；逐候选询问活动，任一活跃返回结构化 `workspace/sessions-active`（details `{workspaceId, sessions:[{sessionId, activity}]}`）且不写；否则一次写入追加归档并清 pin、发帧、逐候选派发 archived。
- `fr-workspace` MUST：`unarchive_session` 在写入前调用 `unarchiving`，拒绝原样上抛并保留归档态。
- `fr-web-api` MUST：`workspace/archiveSession` descriptor 增可选 `stopActivity` 并透传；新增 `workspace/archiveAllSessions {workspaceId}`（未知 workspace 映射 `workspace/not-found` 消息 `Workspace "<id>" not found`）；`registry_error` 解码结构化错误（对象或 JSON 字符串）为 `{code, message, details}`。
- Web 客户端 MUST：`workspaceArchiveSession` 支持可选 `stopActivity`；导出 `workspaceArchiveAllSessions`。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`（provider 监听器：agent/jobs/subagent/schedule 的 activity/stop 挂接留待后续切片）。

## Boundaries

### Allowed Changes
- crates/fr-workspace/**
- crates/fr-web-api/**
- crates/fr-wire/**
- web/src/api/**
- crates/*/AGENTS.md
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-archive-admission.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 provider 监听器（agent/jobs/subagent/schedule 的 activity/stop 实现）混入本切片
- 不得新增跨 crate 直接依赖或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: archiveSession 活动拒绝与 stopActivity 停止语义
  Test:
    Package: fr-workspace
    Filter: archive_activity_refuses_active_sessions_and_stop_activity_stops
  假设 会话报告 turn 活动
  当 archive_session 分别以 stop_activity=false/true 调用且再次调用已归档 id
  那么 首次返回结构化 workspace/session-active 且不写；stopActivity 先写后派发 stop 与 archived；再次调用不询问不停止

Scenario: unarchiveSession 拒绝保留归档态
  Test:
    Package: fr-workspace
    Filter: unarchiving_refusal_retains_the_archived_state
  假设 已归档会话且 unarchiving 派发失败
  当 unarchive_session 执行
  那么 失败上抛且归档集合不变；解除失败后移除归档并记录 unarchiving 派发

Scenario: archiveAllSessions 活跃拒绝与批量归档
  Test:
    Package: fr-workspace
    Filter: archive_all_sessions_refuses_active_and_archives_candidates
  假设 workspace 有两个未归档成员且其一活跃
  当 archive_all_sessions 执行
  那么 活跃时返回结构化 workspace/sessions-active 且不写；无活动时一次归档全部并回 newlyArchivedSessionIds；未知 workspace 回 None

Scenario: 适配器 archiveSession/archiveAllSessions 转发与错误映射
  Test:
    Package: fr-web-api
    Filter: the_archive_admission_rpcs_forward_and_map_active_errors
  假设 registry 分别返回归档成功、结构化 session-active、unknown workspace 的 {workspace:null} 与结构化 sessions-active
  当 workspace_dispatch 执行
  那么 成功原样回包；错误码/消息/details 映射为 workspace/session-active、workspace/not-found、workspace/sessions-active

Scenario: archive 描述符行
  Test:
    Package: fr-web-api
    Filter: the_descriptor_table_covers_the_w4a_roster_rows
  假设 读取 descriptors()
  当 查找 archiveSession 与 archiveAllSessions
  那么 archiveSession 参数为 sessionId/stopActivity，archiveAllSessions 参数为 workspaceId
