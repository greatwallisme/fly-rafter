spec: task
name: "Phase 10 切片 2b（session-status-package）：completionUnread/completionFailed 与会话阅读状态"
tags: [requirements, web, session, status, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-WEB-WORKSPACE]
---

## Intent

实现 dsh 0.4.0-rc.1 `session-status-package`：Host 进程内维护每会话阅读记录（`completedTurn`/`failed`/`readTurn`/`manualUnread`），在 `session/event` 的 `turn/end` 时更新；暴露 `sessionStatus/mark`（unary）与 `sessionStatus/follow`（baseline + changed 流，adapter-poll 尾）；Web 客户端消费 follow 流建立 ready 门控的阅读表、从 `api-session/status` 更新 running、派生 `completionUnread`/`completionFailed` 并在侧栏点/菜单呈现、自动确认已进入会话的完成轮次。不引入持久化（重启/重连基线重置）。

## Decisions

- `fr-web-api` MUST：新增进程内 `SessionStatusState`（`Mutex` 表 + 有界变更 feed）；`on_event` 的 `session/event` 只对 `turn/end` 更新 `completedTurn = data.turn` 与 `failed = reason.kind == "error"`（保留 `readTurn`/`manualUnread`）；teardown 清空并拒绝后续 `session-status/unavailable`。
- `sessionStatus/mark` MUST：接受 `{type:'unread'}` 或 `{type:'read'|'acknowledge', throughTurn}`（`throughTurn` 非负安全整数，否则 `gateway/bad-request`）；`unread` 置 `manualUnread=true` 且不改 `readTurn`；`read` 清 `manualUnread` 并把 `readTurn` 推进到 `max(old,min(throughTurn,completedTurn))`；`acknowledge` 只推进 `readTurn`；会话既不在 live 集也无持久化元数据时答 `session-status/not-found`（消息 `Session no longer exists`，details `{sessionId}`）；元数据读取失败答 `session-status/unavailable`。
- `sessionStatus/follow` MUST：打开帧 `[{type:'baseline',items:[...全部记录...]}]`，尾为 `{kind:'adapter',streamId:'session-status-<uuid>',cursor}`；poll 返回 cursor 之后的 `{type:'changed',state}` 帧、新 watermark、`closed:false`；旧 cursor 被丢弃时以当前全量记录重同步。
- 适配器 descriptor MUST：`sessionStatus/mark` 为 session-scoped unary（参数 `sessionId`、`action`），`sessionStatus/follow` 为 global stream（无参数）；`AUX_NAMESPACES`/`aux_descriptors` 与派发表钉测同步。
- Web 客户端 MUST：`session-status.ts` 提供 types、`parseSessionReadFrame`、`sessionStatusMark`、`createSessionStatusApi`；`WebClient.sessionStatus` 暴露 mark/follow；`AppStore` 持 `reading{items,ready}` 与 `running`，`replaceReading` 整表替换、`acceptReading` 接受单条、`disconnectReading` 置 `ready:false`、`setRunningStatus` 更新 map 与匹配行；`api-session/status` 只更新运行态不触发整表刷新。
- Web 呈现 MUST：`completionOf` 按 dsh 公式（`manualUnread || (id !== viewing && completedTurn > readTurn)`，`failed = unread && record.failed`）；`rowStateOf` 优先级 running > failed > unread > idle；`dotFailed` 样式与未读/失败 title；已归档行隐藏未读；行菜单 order 250 提供「标为已读/标为未读」（未 ready 禁用，失败 toast）；进入会话后若内容已到达则自动 mark（进入用 `read` 清手动未读，否则 `acknowledge`，同一状态去重，失败 toast）。
- 已知近似（记录为偏差）：fr 以选中会话作为 viewing（无 dsh 的主视图 focus/openState 模型）；快捷键 `session.toggleRead` 未纳入本切片；subagent 行不参与阅读状态。

## Boundaries

### Allowed Changes
- crates/fr-web-api/src/lib.rs
- crates/fr-web-api/src/session_status.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/aux_rpc.rs
- web/src/api/session-status.ts
- web/src/api/connection.ts
- web/src/api/session-row-menu.tsx
- web/src/state/app-store.ts
- web/src/app/use-session-stream.ts
- web/src/app/use-session-rows.ts
- web/src/components/presentation.ts
- web/src/components/SessionList.tsx
- web/src/components/WorkspaceGroups.tsx
- web/src/components/Sidebar.tsx
- web/src/components/session-actions/rows.tsx
- web/src/styles/sidebar.css
- web/tests/components/session-status.test.ts
- crates/fr/tests/web_components_contract.rs
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase10-session-status.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把阅读状态持久化到会话日志/存储
- 不得把 auxiliary-model/mcpManager/terminal 等 2b 其他切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: turn/end 更新完成轮、失败标志与 mark 公式
  Test:
    Package: fr-web-api
    Filter: turn_end_completion_tracks_failure_and_mark_formulas
  假设 记录经 turn/end completed 与 error 更新
  当 执行 acknowledge/read/unread 并再次 turn/end
  那么 completedTurn/failed 更新，read 推进夹到 completedTurn，manualUnread 仅被 explicit read/unread 修改，后续成功清除 failed 且保留 manualUnread

Scenario: follow 基线、增量与关闭错误
  Test:
    Package: fr-web-api
    Filter: follow_poll_returns_changes_after_the_cursor_and_resyncs_closed_cursors
  假设 空表打开 follow，随后 turn/end，再 close
  当 poll cursor 0/1 与 close 后 open
  那么 首帧 baseline items=[]；poll 返回 changed 帧与新 cursor；无新变化为空；close 后 open 返回 session-status/unavailable

Scenario: mark 校验与 not-found/unavailable 映射
  Test:
    Package: fr-web-api
    Filter: mark_checks_session_existence_and_maps_not_found_unavailable
  假设 live 会话、仅持久化会话、缺失会话、元数据服务不可用
  当 sessionStatus/mark 执行
  那么 live/持久化存在返回 void；缺失答 session-status/not-found {sessionId}；服务不可用答 session-status/unavailable；非本命名空间返回 None

Scenario: 非法 action 被拒绝
  Test:
    Package: fr-web-api
    Filter: action_parser_rejects_bad_shapes_and_accepts_safe_integers
  假设 action 缺少类型、负/浮点/超安全整数 throughTurn、unread 附带字段
  当 parse_action 执行
  那么 全部返回 gateway/bad-request；合法 unread/read/acknowledge 被接受

Scenario: Web API 的 follow 流打开与轮询
  Test:
    Package: fr-web-api
    Filter: session_status_follow_opens_a_baseline_and_polls_changes
  假设 无 host 链接的 ShellState 收到 sessionStatus/follow 与后续 session/event
  当 stream-open 与 stream-poll 执行
  那么 打开 baseline + adapter 尾；turn/end 后 poll 返回 changed 且 failed=true

Scenario: Web 客户端 session-status 装配与状态派生
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_session_status_face
  假设 读取 session-status/connection/use-session-stream/app-store/presentation/rows/css 源码
  当 检查命名空间、follow 消费、reading 表、completionOf、dotFailed 与菜单项
  那么 各接线存在且一致
