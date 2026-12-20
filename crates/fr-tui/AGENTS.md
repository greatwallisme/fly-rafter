# fr-tui（crates/fr-tui/）

TUI 入口（M2）：ratatui 投影层、band-stack 渲染器、审批/提问模态、键路由与终端事件循环。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`tui-startup`（facts 中继）、`tui-interaction`（审批/提问 answerer 端点）。
- inject：`agent`, `session-persistence`, `session-query`, `session-projections`, `subagents`, `approval`, `user-questions`, `permission-presets`, `commands`, `attachments`, `session-title`, `llm`, `skills`（`/` 菜单的 skill 目录面，`METHOD_LIST`=1501）, `agentPresets`（`/preset` 名册/resolve/select 与会话建期的默认 preset 解析，`METHOD_RESOLVE`=6）, `schedule`（`/schedule` 与四个 schedule 工具的服务面）, `workspace`（`/pin` `/archive`）, `session-projection-cache`（`/resume` cold 行标题的零 I/O 读面）, `token-meter`（`/status` 的 contextBreakdown 读面）, `jobs`（`/jobs` 面板的 list/readAt/kill 面）, `fs`（只读 `/files` 的 resolve/listDir/readText 面）, `settings`（`/config` 只读 namespace 面）, `pluginInventory`（`/plugins` 只读装配行）, `mcp-resources`（`/mcp` 的 `LIST_SERVERS`=6）, `credentials`（`/key` 的 describe/set/unset）, `terminals`（`/terminal` 的 browser band）, `workspaceChanges`（`/changes` 的 summary/diff）。
- listen：`agent/assistant-stream`, `agent/error`, `agent/status`, `command/executed`, `commands/change`, `session/created`, `session/event`, `subagent/end`, `subagent/start`, `schedule/changed`, `goal/activation-changed`, `workflow/start|phase|log|agent-start|agent-end|end`。

## 关键文件

- `src/bus.rs` — 有界、可合并的事件队列（`BoundedQueue` + `Notify`）：生产端永不阻塞（FFI 事件通道持实例锁），超容量丢最旧并置 `lagged`，UI 侧据此从 durable log 重同步。
- `src/plugin_shell.rs` — dylib 壳与入口循环：facts 中继、answerer 端点注册（D31 grant `tui-interaction`）、crossterm 轮询线程、持有终端的 tokio select 循环；总线 `BUS_CAPACITY=256`，只合并同会话相邻流帧。交互通道容量：`ASK_CAPACITY=8`、`KEY_CAPACITY=256`、`COMMAND_CAPACITY=64`，满时 ask 回 fail-closed delegate、key/command 丢弃并诊断。
- `src/model.rs` — 投影模型入口/公共 re-export：`apply_event`/`apply_frames`/`apply_status` 分别折叠会话事件/流帧/agent 状态；折叠对未知事件保持全函数。`picker` 保存选择器，`info_panel` 保存只读管理面，`secret_prompt` 保存 masked 凭证输入，`terminal` 保存 attach overlay，`changes` 保存最近 `workspace/changes` 的 `{seq,turn}`。子模块：`model/state.rs`（Model 字段/核心状态与滚动/选择）、`model/timeline.rs`（事件/日志折叠、缓存与文本派生）、`model/jobs.rs`（job 行/输出预览）、`model/completion.rs`（补全查询与 debounce）、`model/pickers.rs`（picker/对话框/选择态）、`model/settings.rs`（设置项与主题）、`model/workflow.rs`（workflow run/overlay）、`model/subagents.rs`（子代理面板/进度）、`model/tests.rs`。
- `src/picker.rs` — 选择器纯状态（无 I/O）：`PickerKind`/`PickerRow`/`Picker`/`PickerChoice`。行携 `value`（opaque 载荷）与 `label`/`detail`（显示），键入对三者做 fuzzy 过滤，↑/↓ 循环跳过 disabled 行，Enter 返回 `PickerChoice` 并关闭覆盖层，Esc/Ctrl+C 取消，Ctrl+U 清空过滤；Resume 选择器 Ctrl+V 返回 `PickerPreview`（picker 保持打开）。行集在打开时快照，过滤不重读服务。P2 选择器：`Config`/`Changes`/`Terminal`/`Shell`。
- `src/ui.rs` — band-stack 渲染：header/timeline/任务面板/活动行/输入/queued 预览/help/footer + 选择器/审批/提问/信息面板/凭证/终端覆盖层；header 单行显示品牌 + 工作空间（分支）+ 会话身份（标题→首条 prompt，空会话不显示身份段，避免与工作空间重复）；选择器为居中两行/行列表（标题/过滤行/按键提示），退化尺寸不得 panic。输入绘制/折行/光标统一走 `src/input_layout.rs` 的视觉行布局（含输入区滚动跟随与焦点模型）；空输入显示 placeholder，`/command` 与 `@mention` 分段高亮；只读预览页脚统一显示滚动行范围与百分比；footer 左组贪心换行，左组在输入/输出 token 前显示 `ctx N%`（路由声明窗口时，`auto_compact` 时附 ` (auto)`）、provider·model·effort 右对齐（默认路由同样显示）；活动行 running 时显示当前工具与耗时。
- `src/keys.rs` — 单一键路由：模态优先级（plan preview → question → approval → secret prompt → picker → info panel → terminal → 全局键 → readline 编辑/历史）。选择器/终端独占键盘，未列键被吞掉，不泄漏到编辑器。主编辑器支持视觉行 ↑/↓（粘性列）、grapheme 边界移动/删除、词级移动/删除、kill-ring/yank/yank-pop、撤销/重做（Ctrl+-、Ctrl+Z）、Ctrl+] 字符跳转、Shift+Enter/Ctrl+J 换行与粘贴焦点路由；大段粘贴折叠为原子标记、提交展开、历史保存草稿光标与粘贴状态。帮助层为模态（Esc/?/q 关闭，Ctrl+C 仍穿透）；question/approval 支持 PageUp/PageDown 滚动，secret/subagent prompt 支持 caret 编辑；picker 过滤行支持光标编辑/粘贴/横向跟随；terminal attach 转发粘贴与普通/功能/Ctrl/Alt 按键，Shift+滚动键本地回滚。
- `src/paste.rs` — 粘贴规范化（CRLF/CR→LF、tab→4 空格、去 C0 控制字符）与大段粘贴标记（>10 行或 >1000 字符）：`[paste #N +L lines]` / `[paste #N C chars]`、标记扫描/原子边界判定、提交时按模型粘贴注册表展开。
- `src/mouse.rs` — 指针路由：滚轮按坐标命中当前覆盖层（picker/question/approval/info/预览/terminal/timeline），点击放置输入光标或激活覆盖层行（picker 行确认、question 选项/Other/Review 按钮、approval 选项）；点击通过合成 Enter 进同一键路由，不复制动作逻辑。`ui::draw` 把上一帧的交互矩形写入 `model.frame`。
- `src/terminal_view.rs` — `/terminal` 纯状态：retained 行解析、attach snapshot、poll output/state 折叠、连续输入 sequence（首值 1）、4000 行 scrollback 帽；`scroll` 为距底部回滚量（0 = 跟随最新输出）；带 ANSI CSI 输出时进入小型真屏幕缓冲（光标定位/移动、换行滚动、擦屏/擦行/擦字符、自动换行；忽略颜色）。
- `src/sync_output.rs` — CSI 2026 同步帧更新包装（`?2026h/?2026l`，出错仍写出结束标记）。
- `src/keymap.rs` — 可配置键位：TUI 配置 `keybindings` 动作名→键串映射（search/external-editor/copy-assistant/paste-image/undo/redo/newline/submit/help/task-panel/subagent-panel/toggle-card），解析修饰键与键名、未知动作/非法 chord 忽略、重复 chord 保留首个；主键路由在模态/补全消费后分派配置动作。
- `src/search.rs` — transcript 搜索：对文本块做大小写不敏感匹配（封顶 200 + truncated）、缓存 revision、按块偏移跳转时间线；`Ctrl+Shift+F` 打开覆层，查询行光标编辑/粘贴，↑/↓ 选择匹配，Enter 跳转关闭。
- `src/complete.rs` — 补全匹配与菜单状态（纯逻辑，无 I/O）：slash 命令、`@` mention 与普通路径 token（`./`、`../`、`~/`、相对/绝对含 `/`）；菜单支持 PageUp/PageDown 翻页、加载/空结果状态与宽度截断（宿主 `path_completion_items` 列目录）。
- `src/availability.rs` — 斜杠补全的 preset/patch 可用性门：按活动 Agent preset 的 `agentPresets#METHOD_COMPOSITIONS` 声明行与 `pluginInventory LIST` 的 disabled 模块过滤命令与 skill 行（minimal 不广告 goal/plan/jobs/schedule/workflows/skills，仍保留 compact/feedback/permission/terminal 与 TUI 核心命令）；无 preset 的 plain native 会话保持宽松。
- `src/details.rs` — 本地命令三值结算：`Applied` 清输入入历史、`Failed` 保留草稿（notice 已发）、`NotLocal` 才回落 commands 服务（`settle_command_line`）。命令面：`/details` `/preset`（裸命令打开名册选择器；有 id 返回 loop-owned `Preset`）、`/model`（裸命令打开模型选择器）、`/status`、`/resume`（裸命令打开会话语义选择器；Ctrl+V 预览候选会话尾部）、`/new`（`/clear` 别名）、`/rename`、`/fork`（裸命令打开 checkpoint 选择器；有 seq 直接 fork）、`/schedule`、`/queue`（裸 `drop|steer|edit` 打开队列选择器；`edit` 选中后预填编辑行）、`/attach`（裸命令打开文件浏览器；有参直接写入）、`/pin` `/unpin` `/archive` `/unarchive`、`/plan show`、`/jobs [kill|show] <id>`、`/files [<path>|read <path>]`、`/plugins`、`/mcp`、`/config [<ns>]`、`/key [<ref>|unset <ref>]`、`/changes [<index>]`、`/terminal [list|new [<shell>]|close <id>|rename <id> <title>|<id>]`；除 `/details` 外都返回 loop-owned `LocalEffect`，纯模块只做参数校验。`/plan` 的 `show` 子命令本地拦截，其余 `/plan` 仍走 commands 服务。
- `src/backfill.rs` — 采纳会话的 boot 期时间线回填（重放 durable timeline）。
- `src/export.rs` — `/export` 的归档布局与附件收集（纯逻辑）：`session.v4.jsonl` / `subagents/<id>/` / `media/<attachmentId>.<ext>` / `files/<prefix>/<digest>/<name>` 四类条目的路径派生，以及按事件载体（`user/message`、`tool/result`、`agent/inbox/spliced`、`compaction/summary`、`assistant/message` 的 settled `block-end`）逐条收集 `image`/`file` 引用并去重。
- `src/diagnostics.rs` — 终端归属：优先采纳宿主在插件激活前捕获的渲染描述符与诊断日志（`FR_TUI_RENDER_FD` / `FR_TUI_DIAGNOSTICS_LOG`），直接运行插件时回落到接管期 stderr 重定向；避免 foreign stderr 与 alternate screen 交错。
- `src/theme.rs` — 四语义色 + 粗/斜/下划线与工具族配色；`Theme`（dark/light/auto，配置键 `theme`，auto 按 `COLORFGBG` 探测）与 `Palette::light()`；TUI 配置另有 `alternate-screen`（默认 true）、`exit-transcript`（默认 false）与 `fullscreen-exit-output`（transcript|resume-hint，可选无默认；退出缺省不打印任何内容）。输入焦点每帧都把硬件光标定位到 caret（供 IME 锚定），`show-hardware-cursor=false` 时由 ui_loop 在帧末隐藏硬件光标并保持反显假光标。
- `src/render/` — markdown/diff 渲染（带 shadow-tui 出处头）；edit 卡 diff 增文件头、行号、tab 展开与词级高亮，tool 卡头部按工具提取参数摘要并在收起时提示 `ctrl+o expand`。

## 数据流与状态机

- 事件总线 → `UiCore::apply_bus` 分派 `apply_event`/`apply_frames`/`apply_status` → `ui.draw`；渲染不读取服务。`apply_bus` 对每个事件按 `sessionId` 过滤（`agent/assistant-stream` 批同样携带会话名），异会话帧（如 in-process 子代理）绝不折入父视图。
- 键输入 → `keys` 路由 → 本地状态变更（滚动/输入/模态/选择器）或服务调用（followup/steer/approval/command/cancel/preset）。本地命令效果由 `ui_loop` 执行：`/model` 裸命令经 `llm LIST_*` 建行并打开模型选择器，确认后经 `llm RESOLVE_MODEL_INFO` 决定是否进入 effort 选择器，最终走 `agent SET_OPTIONS`；`/status` 读 `agent STATUS`；`/resume` 裸命令经 `session-persistence PERSISTED_LIST` + `agent LIVE_SET` 建会话选择器，Ctrl+V 经 `session-persistence` 分页读（live→cold，直连持久化避免 tools-builtin 锁环）打开候选尾部只读预览，确认后先读日志重放再 `agent RESUME`/`DISPOSE`；`/fork` 裸命令经 `session-persistence` 分页读建 checkpoint 选择器（首行 end），有 boundary 走 `SESSION_FORK_SEED` + `agent CREATE`；`/schedule delete|history` 无 id 时打开提醒选择器，其余走 schedule 六法；`/queue drop|steer|edit` 无位置时打开队列选择器，确认回 durable message id 再由 host 解析当前位置（`edit` 把 `/queue edit <n> <text>` 预填到输入行）；`/pin` `/archive` 走 workspace 注册表；`/files` 与 `/attach` 裸命令打开 fs 浏览器（目录行重开、文件行 `READ_TEXT` 或写入 `@` 提及）；Shift+Tab 的权限循环读 `permission-presets CATALOG`。`/status` 的 `ctx split` 先读 `session-projections STATE_OF` 的 `contextBreakdown`，再经 `token-meter VIEW_CONTEXT_BREAKDOWN` 物化。
- 审批与提问：`tui-interaction` 端点挂在 UI 线程上 park，用户决定后回包；审批服务侧对缺席/失败的 answerer fail-closed。answerer 等待有界（PRD 19.2 条 58）：`stop` 闸（teardown/UI 退出）+ 200ms 切片 + 600s 预算兜底，任一非应答出口回 fail-closed delegate。`UiCore` 在 `turn/end`、`agent/error`、running→非 running、切会话、teardown 时向已 park 的 approval/question reply lane 回 `{"answer":"delegate"}` / `{"delegate":true}` 并清 modal/deferred；外部 `CANCEL` 会重入同一实例锁，故取消载体只能是 UI 线程的 reply lane。
- P2 管理面：`/plugins` 读 `pluginInventory LIST`；`/mcp` 读 `mcp-resources LIST_SERVERS`；`/config` 读 `settings LIST_NAMESPACES`（只读，secret redaction 由服务端负责）；`/key` 走 `credentials DESCRIBE/SET/UNSET`，masked prompt 的值不进 history/completion/transcript/notice；`/changes` 折叠 `workspace/changes` 的 durable seq 后读 `workspaceChanges SUMMARY/DIFF`；`/terminal` 走 `terminals` browser band（LIST/SHELLS/CREATE/ATTACH_OPEN/ATTACH_POLL/RENAME/CLOSE），overlay 只在打开时按 100ms tick 轮询，`Esc` detach，`Ctrl+C` 发送 `0x03`。
- 采纳会话：`--session-id` → backfill 重放 → 标题/目标/route 预检 → resume 携 route → followup 起 turn。
- Agent preset：新建会话前经 `agentPresets#RESOLVE` 解析默认（`selected-default ?? default`）并写 `meta.agentPreset`（解析拒绝只出 stderr，会话仍 plain native）；裸 `/preset` 打开名册选择器，确认后经 `agentPresets#SELECT` 落库（blank 守卫在注册表侧）；footer 的 `agent <id>` 段由 `agentPreset` 投影折入 model（fr-subagent 的 fold 为 header-init）。header 工作空间段只渲染叶子目录名（可带 git branch），完整 cwd 仅供 `@` mention 解析。boot 选择省略 `reasoningEffort` 时经 `llm RESOLVE_MODEL_INFO` 的 `reasoning.defaultEffort` 补入 `Model.reasoning_effort`（`/model` 省略 effort、`/clear`、`/resume`、`/fork` 同口径），使输入框边框颜色与 footer 的 `effort` 反映适配器实际默认值而不是 dim 的 None。
- 面板 parity（2026-12-19，`doc/pannel.md` §1 冻结稿）：`Model` 折 durable `working-directory/change`（header/cwd/`@` 基准）、`job/registered|settled`（排序后的 jobs 历史与 strip/面板）、`sandbox/mode`/`approval/policy`、`goal/change` 全字段与 `goal/activation-changed`、`workspace/changes` marker；Todo 首个非空 `todo/write` 自动展开，`Ctrl+T` 显式折叠后显示 compact strip 并抵抗 resync 重放；`tool-jobs` notice 折为 `TaskNotification` 2 行任务卡（Ctrl+O 展开全文）。`run_ui` 启动 `fr-tui:aux-worker` 线程：`LIFECYCLE_SUBSCRIBE`+`ROWS`（≤200ms）与 `LIST` 基线刷新 jobs 列表，`FOLLOW_OPEN`+100ms `FOLLOW_POLL` 跟随 job 输出（5000 行帽/follow_live/End 恢复），KILL 后刷新并把失败回滚，`schedule LIST`、`terminals LIST`、`workspaceChanges SUMMARY` 后台刷新 footer 段；UI 线程不阻塞 require。band-stack 增 Goal strip → tasks dock → subagent → jobs dock；footer 顺序为 mode/sandbox/approval/agent/plan/goal/schedule/jobs/terminals/changes/ctx…；`/workflows` 打开 Workflows 列表/详情 overlay，`/jobs` 面板支持空态/stale/k 或 x kill，Plan overlay/terminal attach 边框标题按冻结文案；tight(<8) 隐藏新 strip 但保留 footer 计数，8..11 正文最多 2 行，width<24 退化图标/计数单行。
- 总线滞后：`Pop::Lagged` → `UiCore::resync_from_log`（`Model::resync` 清日志派生态后重放全量 log，保留 UI 局部态与 bus 独有的子代理面板）。

## 失败路径与不变量

- 模态优先级固定：plan preview（问题内打开）→ question → approval → secret prompt → picker → info panel → terminal → 全局键；不得让审批覆盖未答问题，也不得让选择器/终端截走审批/提问的按键。
- `draw` 对退化尺寸/空模型必须安全；渲染缓存失效不得导致状态漂移。
- 本地命令三值结算：`Failed` 与 `Applied` 都不触 commands 桥，仅 `NotLocal` 发 EXECUTE（spec 36 的“不经 commands 服务往返”）。
- 选择器不要求操作者输入 opaque id：`/resume` 的行是“标题 + 相对时间 + id8 + [fork]”且**只列当前 cwd**（`header.cwd == model.cwd`，不跨项目），`/model` 的行是 provider/model 目录，`/preset` 是名册，`/schedule` 是提醒标题，`/queue` 是提示文本，`/fork` 是 end + 本会话 user prompt seq，`/files` 是目录项，`/attach` 是目录项（文件行写入 `@` 提及）；显式 id/route/位置参数仅为脚本与熟练用户的快捷路径。空结果渲染 `No matches.`，确认只关闭覆盖层并返回 `PickerChoice`，host 失败时发 notice。
- `/resume <id>` 先读目标日志并重放成功后才 RESUME/处置旧会话；运行中或目标不可读时保留当前会话（裸 `/resume` 在运行中直接拒绝打开选择器）。forked 会话（`parentSession` 且非 subagent origin）可采纳，subagent origin 仍拒绝。
- `@image` 提及经 `SAVE_IMAGE` 进 `image` 块（拒绝时回退 file 块）；`@session:<id>` 经 `session-persistence` 分页读只注入末尾至多 12 条、总 4000 字节的文本引用；两种引用都不改变提示词正文。
- Plan overlay：`/plan show` 从最近一张 `exit_plan_mode` 工具卡的 `arguments.plan` 提取一级标题与完整 Markdown；plan-review 问题内 `Ctrl+P` 用 `detail` 打开同一 overlay。overlay 只读、可滚动、Esc/q 关闭，绝不修改会话。
- 子代理面板（Ctrl+R）：↑/↓ 选择；Enter 经 `session-persistence` 分页读打开只读预览（末 80 行 message，不切父会话）；`i` 经 `subagents INTERRUPT`（user/parent authority）中断；`p` 打开 composer，Enter 经 `subagents SEND` 发送。
- Job 面板（`/jobs`）：LIST 填充并打开 docked 面板；Enter 经 `jobs READ_AT` 打开只读输出 overlay（不消费模型 cursor）；`k` 经 `jobs KILL` 后刷新；`/jobs show|kill <id>` 为命令等价面。
- 文件面（`/files` / `/attach`）：裸命令打开可导航浏览器（`fs RESOLVE` + `LIST_DIR`；条目按真实 `FsDirEntry` 形解析——`name` + `target.display_path` + `kind=Directory|File`；in-band `{error}` 必须上报，绝不渲染为空目录；目录行重开选择器、`../` 父目录行、文件行 `READ_TEXT` 打开最多 2000 行只读 overlay，或 `/attach` 时把 `@path` 写入草稿；超过 500 条截断并给 disabled 说明）；`/files <path>` 仍列目录、`/files read <path>` 仍直接预览、`/attach <path>` 仍直接写入。无写面/文件树 dock。
- P2 不变量：`/config`/`/plugins`/`/mcp` 只读；`/key` 的 masked buffer 在提交/取消后立即清空且绝不进 history；`/changes` 无 marker 或服务空答复只出 notice，不伪造空 summary；`/terminal` 的 attach 流关闭后不再发送输入，`Esc` 只 detach 不 kill 终端；所有服务缺席/拒绝都点名 notice。
- 终端所有权：TUI 运行期间 foreign stderr（插件告警）不得直接写屏。
- 采纳会话的 resume 必须携带 route；followup 必须真正起 turn（Phase 38 判例）。
- `/export` 是目录而非 ZIP（PRD 19.2 既定裁决）：条目路径逐条对齐 dsh ZIP 内路径，便于人工比对；根日志经 `PERSISTED_EXPORT_TEXT`(1010) 取回，子代理经 `subagents::LIST_DESCENDANTS`(6) 按血缘枚举后逐个冷读，图片/文件经 `attachments::READ_IMAGE`(6)/`READ_FILE`(8) 读取；任一条目不可读都整体失败（点名到具体子代理或附件），绝不写出缺条目的归档。
- 导出路径全部由净化后的段拼出：会话 id 走 `safeSessionIdSegment` 等价规则，文件名走 `fileEntryPath` 等价清洗，恶意 id/文件名不能加深条目路径。

## 测试与合约

- `cargo test -p fr-tui`（model/ui/keys/scenarios 单测；新命令面在 `details.rs` 与 `plugin_shell.rs::tests` 各有一组钉测）。
- e2e：`cargo test -p fr --test tui_entry`；tmux 冒烟 `cargo test -p fr --test tui_smoke`。
- `scripts/tui-terminal-smoke.sh`：`/terminal new` + 输入/输出链（danger-full-access；workspace-write 的 PTY 设备会被沙箱拒绝）。
- 主合约：`task-req-fr-tui-tui.spec.md`（REQ-FR-TUI）。
