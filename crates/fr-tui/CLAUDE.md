# fr-tui（crates/fr-tui/）

TUI 入口（M2）：ratatui 投影层、band-stack 渲染器、审批/提问模态、键路由与终端事件循环。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`tui-startup`（facts 中继）、`tui-interaction`（审批/提问 answerer 端点）。
- inject：`agent`, `session-persistence`, `session-query`, `session-projections`, `subagents`, `approval`, `user-questions`, `permission-presets`, `commands`, `attachments`, `session-title`, `llm`, `skills`（`/` 菜单的 skill 目录面，`METHOD_LIST`=1501）, `agentPresets`（`/preset` 名册/resolve/select 与会话建期的默认 preset 解析，`METHOD_RESOLVE`=6）。
- listen：`agent/assistant-stream`, `agent/error`, `agent/status`, `command/executed`, `commands/change`, `session/created`, `session/event`, `subagent/end`, `subagent/start`。

## 关键文件

- `src/bus.rs` — 有界、可合并的事件队列（`BoundedQueue` + `Notify`）：生产端永不阻塞（FFI 事件通道持实例锁），超容量丢最旧并置 `lagged`，UI 侧据此从 durable log 重同步。
- `src/plugin_shell.rs` — dylib 壳与入口循环：facts 中继、answerer 端点注册（D31 grant `tui-interaction`）、crossterm 轮询线程、持有终端的 tokio select 循环；总线 `BUS_CAPACITY=256`，只合并同会话相邻流帧。
- `src/model.rs` — 投影模型：`apply_event`/`apply_frames`/`apply_status` 分别折叠会话事件/流帧/agent 状态；折叠对未知事件保持全函数。
- `src/ui.rs` — band-stack 渲染：header/timeline/任务面板/活动行/输入/queued 预览/help/footer + 审批与提问覆盖层；退化尺寸不得 panic。
- `src/keys.rs` — 单一键路由：模态优先级（question → approval → 全局键 → readline 编辑/历史）。
- `src/complete.rs` — 补全匹配与菜单状态（纯逻辑，无 I/O）。
- `src/details.rs` — `/details` `/preset` 本地命令三值结算：`Applied` 清输入入历史、`Failed` 保留草稿（notice 已发）、`NotLocal` 才回落 commands 服务（`settle_command_line`）；`/preset` 无 id 经注入的 `PresetLister` 列名册（标当前），`/preset <id>` 返回 loop-owned `LocalEffect::Preset`。
- `src/backfill.rs` — 采纳会话的 boot 期时间线回填（重放 durable timeline）。
- `src/export.rs` — `/export` 的归档布局与附件收集（纯逻辑）：`session.v4.jsonl` / `subagents/<id>/` / `media/<attachmentId>.<ext>` / `files/<prefix>/<digest>/<name>` 四类条目的路径派生，以及按事件载体（`user/message`、`tool/result`、`agent/inbox/spliced`、`compaction/summary`、`assistant/message` 的 settled `block-end`）逐条收集 `image`/`file` 引用并去重。
- `src/diagnostics.rs` — 终端归属：foreign stderr 写入重定向，避免与 alternate screen 交错。
- `src/theme.rs` — 四语义色 + 粗/斜/下划线与工具族配色。
- `src/render/` — markdown/diff 渲染（带 shadow-tui 出处头）。

## 数据流与状态机

- 事件总线 → `UiCore::apply_bus` 分派 `apply_event`/`apply_frames`/`apply_status` → `ui.draw`；渲染不读取服务。`apply_bus` 对每个事件按 `sessionId` 过滤（`agent/assistant-stream` 批同样携带会话名），异会话帧（如 in-process 子代理）绝不折入父视图。
- 键输入 → `keys` 路由 → 本地状态变更（滚动/输入/模态）或服务调用（followup/steer/approval/command/cancel/preset）。
- 审批与提问：`tui-interaction` 端点挂在 UI 线程上 park，用户决定后回包；审批服务侧对缺席/失败的 answerer fail-closed。answerer 等待有界（PRD 19.2 条 58）：`stop` 闸（teardown/UI 退出）+ 200ms 切片 + 600s 预算兜底，任一非应答出口回 fail-closed delegate。
- 采纳会话：`--session-id` → backfill 重放 → 标题/目标/route 预检 → resume 携 route → followup 起 turn。
- Agent preset：新建会话前经 `agentPresets#RESOLVE` 解析默认（`selected-default ?? default`）并写 `meta.agentPreset`（解析拒绝只出 stderr，会话仍 plain native）；`/preset <id>` 经 `agentPresets#SELECT` 落库（blank 守卫在注册表侧）；footer 的 `agent <id>` 段由 `agentPreset` 投影折入 model（fr-subagent 的 fold 为 header-init）。footer 项目段只渲染叶子目录名，完整 cwd 仅供 `@` mention 解析。
- 总线滞后：`Pop::Lagged` → `UiCore::resync_from_log`（`Model::resync` 清日志派生态后重放全量 log，保留 UI 局部态与 bus 独有的子代理面板）。

## 失败路径与不变量

- 模态优先级固定：question 高于 approval，高于全局键；不得让审批覆盖未答问题。
- `draw` 对退化尺寸/空模型必须安全；渲染缓存失效不得导致状态漂移。
- `/details` 与 `/preset` 三值结算：`Failed` 与 `Applied` 都不触 commands 桥，仅 `NotLocal` 发 EXECUTE（spec 36 的“不经 commands 服务往返”）。
- 终端所有权：TUI 运行期间 foreign stderr（插件告警）不得直接写屏。
- 采纳会话的 resume 必须携带 route；followup 必须真正起 turn（Phase 38 判例）。
- `/export` 是目录而非 ZIP（PRD 19.2 既定裁决）：条目路径逐条对齐 dsh ZIP 内路径，便于人工比对；根日志经 `PERSISTED_EXPORT_TEXT`(1010) 取回，子代理经 `subagents::LIST_DESCENDANTS`(6) 按血缘枚举后逐个冷读，图片/文件经 `attachments::READ_IMAGE`(6)/`READ_FILE`(8) 读取；任一条目不可读都整体失败（点名到具体子代理或附件），绝不写出缺条目的归档。
- 导出路径全部由净化后的段拼出：会话 id 走 `safeSessionIdSegment` 等价规则，文件名走 `fileEntryPath` 等价清洗，恶意 id/文件名不能加深条目路径。

## 测试与合约

- `cargo test -p fr-tui`（model/ui/keys/scenarios 单测）。
- e2e：`cargo test -p fr --test tui_entry`；tmux 冒烟 `cargo test -p fr --test tui_smoke`。
- 主合约：`task-req-fr-tui-tui.spec.md`（REQ-FR-TUI）。
