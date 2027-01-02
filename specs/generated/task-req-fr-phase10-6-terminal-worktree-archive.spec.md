spec: task
name: "Phase 10.6：终端 / 工作树 / 归档运行时细节（terminal/watch 活体名单 + 自动开页 + 批删 + 归档祖先读 + 流式检查）"
tags: [requirements, web, terminal, worktree, storage, archive, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-WEB-API, REQ-FR-WEB-WORKSPACE, REQ-FR-WEB-SCHEDULE, REQ-FR-SUBAGENT]
---

## Intent

补齐 Phase 10.6 的终端、工作树与归档运行时偏差：`terminal/watch` 整名单活体流（`BrowserTerminals` watch 代际 + `terminals` 浏览器带 4013/4014 + Web 适配器 adapter-poll 尾）与 Web 侧栏 Agent 终端自动打开新标签页；侧栏低层 spawn 的 cwd 走 `working-directory` 可选能力并回落持久化会话头；`terminal-panel` opt-in 重复注册给出部署提示并补齐 runbook；`storage-domain` 新增 `deleteRecords` 批量删除（单 durable 写）供 schedule 归档停止使用；`workspace` 新增归档 id 专用读供 subagent 归档祖先门使用；worktree 归档清理的 Git 标准输出改为 raw pipe 流式读到 EOF（移除 64 MiB 固定采集上限）。

## Decisions

- `fr-wire` MUST 新增：`terminals_browser::METHOD_WATCH_OPEN = 4013`（`{sessionId}` → `{stream:{streamId, open: WebTerminalInfo[]}}`）与 `METHOD_WATCH_POLL = 4014`（`{streamId, cursor}` → `{frames, cursor, closed}`）；`storage_domain::METHOD_DELETE_RECORDS = 12`（`{domain, table, keys}` → `{deleted: u64}`）；`workspace::METHOD_ARCHIVED_SESSION_IDS = 21`（`{}` → `{archivedSessionIds}`）。
- `fr-shell` MUST：`BrowserTerminals` 维护 watch 代际（`watch_open` 以当前 `list(sessionId)` 为开场并记录最近名单/修订；`watch_poll` 在名单变化时发一帧完整 `Value::Array` 名单并推进修订，未变时静默；`dispose_all` 将活代际标记关闭使下一次 poll 答 `closed:true`），`serve_terminal_browser` 服务 4013/4014；descriptor 增 `optional:["working-directory"]`；`panel_working_directory` 优先经可选 `working-directory#get` 读取运行期提交目录，随后回落持久化会话头 `cwd`，最后回落进程当前目录。
- `fr-web-api` MUST：终端流端点表新增 `terminal/watch`（stream，参数 `sessionId`）并路由到 `terminal_watch_open`（开帧为开场 roster，尾为 `{kind:"adapter", streamId: <domain term-watch-…>, cursor: 0}`）；`stream_poll` 识别 `term-watch-` 前缀并转发 `METHOD_WATCH_POLL`；descriptor 表登记 `("terminal","watch")`。
- `fr-web` 客户端 MUST：`TerminalStreams.openTerminalWatch(sessionId, signal)` 打开 `terminal/watch` mux 流；`terminal-roster.ts` 提供纯归并（`isAgentRunning`/`agentControlledIds`/`newAgentTerminals`/`applyTerminalRoster`/焦点请求队列）；`TerminalPage` 订阅 watch、自动为新出现的运行中 Agent 终端打开标签页并按 dsh 规则关闭已离开名单的 Agent 受控终端标签；`useTerminalOpener` 在应用壳订阅选中会话名单，对每个新出现的运行中 Agent 终端请求聚焦并打开右栏终端页（`sidebar://terminal`）。
- `fr-terminal-panel` MUST：后端注册失败为重复注册时附带部署提示（关闭 `fr-shell` 的 `terminal-backend`）；`doc/web-serving-runbook.md` 记录 opt-in patch 示例；插件保持 opt-in（不进入 shipped bundle）。
- `fr-storage` MUST：unit 两种布局新增批量删除（single 布局一次原子发布并失败回滚全部被删条目；per-record 布局先校验全部 key 再暂存改名并清理，暂存失败回滚已移动文档）；domain 新增 `DeleteMany` 写链槽（按槽内存在性过滤、去重、单次 unit 调用、先更新内存再按序逐键发 `Deleted` 事件、返回移除计数）；service 方法 12 与描述表同步；`fr-schedule` 的 `WireScheduleSeams::delete_tasks` 改为单次 `deleteRecords` 调用并解析 `deleted` 计数。
- `fr-workspace` MUST 服务 `METHOD_ARCHIVED_SESSION_IDS`（只回 `archivedSessionIds`，不附带 items/environments）；`fr-subagent` 的 `WireSeams::archived_session_ids` 改用该专用读，dl 缺失/非激活依赖仍回落空集合并静默。
- `fr-worktree` MUST：归档检查 Git 以 `stdio.stdout = "pipe"` spawn，经 `subprocess#readStream` 有界切片循环读至 EOF（每切片检查 disposal 与截止时间），UTF-8 在完整字节缓冲后解码（跨块多字节不破损）；保留 `GitOutput.lossy` 字段仅测试替身使用，生产恒 false。
- 范围记录：`fr-worktree` 不监听 `working-directory/access`（同激活重入在 dougong 实例锁下自锁；保留二次 `unused` 检查缩窗）；worktree 无投影单元、冷会话过滤日志观察仍为已登记观察。

## Boundaries

### Allowed Changes
- crates/fr-wire/src/services/session.rs
- crates/fr-wire/src/services/web.rs
- crates/fr-wire/AGENTS.md
- crates/fr-shell/src/terminal_browser.rs
- crates/fr-shell/src/terminal_browser/tests.rs
- crates/fr-shell/src/plugin_shell.rs
- crates/fr-shell/src/service/service_shell.rs
- crates/fr-shell/src/service/service_terminals.rs
- crates/fr-shell/src/service/tests.rs
- crates/fr-shell/src/service/watch_tests.rs
- crates/fr-shell/src/service.rs
- crates/fr-shell/AGENTS.md
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/plugin_shell/streams.rs
- crates/fr-web-api/src/plugin_shell/w4c_stream_poll_tests.rs
- crates/fr-web-api/src/aux_rpc/tests.rs
- crates/fr-web-api/src/roster/terminal_jobs.rs
- crates/fr-web-api/src/roster/tests.rs
- crates/fr-web-api/AGENTS.md
- crates/fr-terminal-panel/src/plugin_shell.rs
- crates/fr-terminal-panel/src/plugin_shell/tests.rs
- crates/fr-terminal-panel/AGENTS.md
- crates/fr-storage/src/unit.rs
- crates/fr-storage/src/domain.rs
- crates/fr-storage/src/service.rs
- crates/fr-storage/AGENTS.md
- crates/fr-schedule/src/plugin_shell.rs
- crates/fr-schedule/AGENTS.md
- crates/fr-workspace/src/plugin_shell.rs
- crates/fr-workspace/AGENTS.md
- crates/fr-subagent/src/outbound.rs
- crates/fr-subagent/AGENTS.md
- crates/fr-worktree/src/archive_host.rs
- crates/fr-worktree/src/archive_tests.rs
- crates/fr-worktree/src/outbound.rs
- crates/fr-worktree/AGENTS.md
- web/src/api/terminal.ts
- web/src/app/use-session-stream.ts
- web/src/app/use-terminal-opener.ts
- web/src/app/AppView.tsx
- web/src/components/terminal-roster.ts
- web/src/components/TerminalPage.tsx
- web/tests/components/terminal-roster.test.ts
- web/AGENTS.md
- crates/fr/tests/web_components_phase10.rs
- doc/web-serving-runbook.md
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-6-terminal-worktree-archive.spec.md
- specs/generated/task-req-fr-phase10-terminal-panel.spec.md
- .planning/**

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: watch 开帧为当前名单且无变化 poll 保持游标
  Test:
    Package: fr-shell
    Filter: browser_watch_stream_opens_polls_and_closes_on_teardown
  假设 空会话打开 terminal/watch（4013）
  当 用 cursor 0 轮询 4014
  那么 开帧为空名单，poll 返回空 frames、cursor 保持 1、closed=false

Scenario: 名单快照变化时 watch poll 发出完整新名单并推进修订
  Test:
    Package: fr-shell
    Filter: watch_poll_emits_a_fresh_whole_roster_when_the_snapshot_moved
  假设 打开 watch 后名单已变化
  当 轮询 watch
  那么 返回一帧完整名单数组、cursor 递增、下一轮同状态静默

Scenario: watch 域处置后干净关闭且未知流拒绝
  Test:
    Package: fr-shell
    Filter: watch_stream_opens_with_the_roster_and_closes_on_dispose
  假设 打开 watch 后触发 dispose_all
  当 再次轮询该流并用未知 streamId 轮询
  那么 返回 closed=true 后移除代际，未知流轮询报 not open 错误

Scenario: Web 适配器转发 watch 开帧与 adapter-poll 尾
  Test:
    Package: fr-web-api
    Filter: terminal_watch_open_answers_the_roster_and_the_adapter_tail
  假设 脚本化 terminals 服务返回 watch 开场名单与流 id
  当 调用 terminal_job_stream_dispatch 打开 terminal/watch
  那么 开帧为名单数组、尾为 adapter 且 streamId 为 term-watch 域流 id、cursor 0

Scenario: adapter-poll 按 term-watch 前缀路由到 watch poll
  Test:
    Package: fr-web-api
    Filter: stream_poll_routes_by_prefix
  假设 脚本化 vtable 记录各域 poll 方法
  当 对 term-watch-3 调用 stream_poll
  那么 路由到 terminals METHOD_WATCH_POLL 并透传 frames/cursor/closed

Scenario: 侧栏低层 spawn 优先读运行期提交目录并回落会话头
  Test:
    Package: fr-shell
    Filter: panel_working_directory_prefers_the_committed_directory_then_the_header
  假设 fake vtable 一个回答 working-directory#get 与持久化列表，另一个拒绝 working-directory（可选能力缺席）
  当 解析低层 spawn 的 cwd
  那么 有服务时取运行期提交目录，缺席时回落持久化会话头 cwd

Scenario: terminal-panel 重复后端注册拒绝并带 opt-in 提示
  Test:
    Package: fr-terminal-panel
    Filter: duplicate_backend_registration_carries_the_opt_in_hint
  假设 注册返回 already registered 或其他错误
  当 格式化后端注册失败
  那么 重复注册附带 terminal-backend false 提示，其他错误保持原文

Scenario: storage-domain deleteMany 在单写槽移除存在键并逐键发事件
  Test:
    Package: fr-storage
    Filter: delete_many_removes_present_keys_in_one_event_batch
  假设 表中有 a/b/c 三个记录
  当 批量删除含重复与缺失键的 [a,missing,a,c]
  那么 返回 2、仅剩 b、事件按 a 后 c 发出，全缺批次返回 0

Scenario: 两种 unit 布局批删原子完成且非法 key 先拒绝
  Test:
    Package: fr-storage
    Filter: delete_records_batches_both_layouts_and_rejects_unsafe_keys_first
  假设 single 与 per-record 布局各有 a/b/c 记录
  当 批量删除（per-record 含越界 key）
  那么 非法 key 在移动前被拒绝，合法批次移除存在键、保留缺失与剩余记录

Scenario: wire delete_records 返回计数并拒绝畸形 keys
  Test:
    Package: fr-storage
    Filter: the_wire_delete_records_removes_a_batch_in_one_call
  假设 已提交调度域并写入 a/b/c
  当 调用方法 12 删除 [a,missing,c,a] 与畸形 [ok,1]
  那么 首次返回 deleted=2 且仅剩 b，畸形 keys 报 non-string entry 错误

Scenario: schedule 归档停止走 storage-domain 批删方法
  Test:
    Package: fr-schedule
    Filter: wire_delete_tasks_uses_the_storage_domain_batch_delete
  假设 脚本化 host 记录 require 调用并返回 deleted=2
  当 WireScheduleSeams::delete_tasks 删除两条任务
  那么 只发一次 storage-domain METHOD_DELETE_RECORDS 且 payload keys 为给定列表

Scenario: schedule 批删应答缺计数时拒绝
  Test:
    Package: fr-schedule
    Filter: wire_delete_tasks_rejects_a_malformed_batch_reply
  假设 脚本化 host 返回缺 deleted 字段的应答
  当 WireScheduleSeams::delete_tasks 删除任务
  那么 返回带 deleted count 文案的错误

Scenario: workspace 归档 id 专用读只返回归档集合
  Test:
    Package: fr-workspace
    Filter: archived_session_ids_method_reads_only_the_archived_set
  假设 会话 s1 已归档
  当 分派 METHOD_ARCHIVED_SESSION_IDS
  那么 应答只有 archivedSessionIds: [s1]，不含 items/environments

Scenario: subagent 归档祖先门调用 workspace 专用归档读
  Test:
    Package: fr-subagent
    Filter: archived_session_ids_reads_the_dedicated_workspace_method
  假设 脚本化 host 对 archived ids 方法返回 [s1,s2]
  当 WireSeams::archived_session_ids 读取归档集合
  那么 只调用一次 workspace METHOD_ARCHIVED_SESSION_IDS 并返回该集合

Scenario: worktree 归档检查 Git stdout 以 pipe 流式读至 EOF
  Test:
    Package: fr-worktree
    Filter: unconfined_git_streams_stdout_until_eof_across_chunks
  假设 fake subprocess 经 readStream 分块返回跨块 UTF-8 字节并最终 EOF
  当 UnconfinedGit 运行 git status
  那么 spawn stdio.stdout 为 pipe、三次 readStream 后 stdout 完整解码且 lossy=false

Scenario: worktree 归档检查在服务处置时拒绝执行
  Test:
    Package: fr-worktree
    Filter: unconfined_git_refuses_when_the_service_is_disposed
  假设 stopped 标志已置位
  当 UnconfinedGit 运行任意 Git 命令
  那么 返回 disposed 错误且不 spawn 进程

Scenario: Web 源合约钉住 terminal watch 与自动开页面
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_terminal_watch_and_opener
  假设 读取 web 源码
  当 检查 watch helper、纯归并、opener hook、应用壳接线与终端页消费
  那么 各锚点存在
