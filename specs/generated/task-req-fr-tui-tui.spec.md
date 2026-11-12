spec: task
name: "TUI 入口"
tags: [requirements, generated-draft, tui, entry, ratatui]
satisfies: [REQ-FR-TUI]
---

## Intent

TUI 是主交互入口（M2）。为 ratatui 纯投影层：订阅会话事件 fold 进状态、只读渲染；band-stack 布局、单源键路由、modal 键盘词汇，范式承袭 shadow-tui。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- 技术栈 MUST：ratatui 0.29（unstable-rendered-line-info）+ crossterm 0.28 + pulldown-cmark 0.10 + unicode-width 0.2；fr-tui 为纯投影层：`Model::apply(event)` fold 进状态，`draw()` 只读渲染。
- 事件循环 MUST：spawn_blocking 轮询线程 → tokio mpsc → 主循环 `tokio::select!`（按键 rx / 事件 rx / 审批信号 / 问题信号 / 补全 debounce 120ms / 100ms 重绘 ticker / shutdown watch）；通信全走 channel。
- 布局 MUST 为 band-stack 单列无侧栏：header(1)/分隔线/内容时间线（弹性）/docked 卡区/activity 行/输入上分隔线/输入编辑框/输入下分隔线/排队提示行（有队列才占位）/help 行/footer 统计行；输入框随 wrap 实测行数增长（clamp MAX_INPUT_ROWS）；手动滚动暂停 auto-follow，滚回底部自动恢复；极矮终端（<8 行）按序降级（排队行/help/activity/输入框）；渲染异常降级为 notice 不 panic；docked 卡不遮时间线，仅审批/问题 modal 为 overlay；footer 贪心打包占多行；max_scroll 每帧实测。
- 键位表 MUST 全项生效（PRD 18.2 表）：Enter 发送；Ctrl+Enter/Alt+Enter/Ctrl+J/行尾反斜杠+Enter 插入换行；readline 编辑语义；上下方向翻 prompt 历史（带 draft 保护）；Ctrl+C running 中断、idle 双击退出（3 秒窗口）；Esc 中断或关 modal；PageUp/PageDown 翻页 ±5 行 / 鼠标滚轮滚动；Shift+Tab 循环 permission mode；Ctrl+O/T/R 展开工具卡/任务面板/子代理视图；空输入时 ? 帮助 overlay；bracketed paste 整段粘贴；kitty keyboard protocol 探测 CSI u。
- 审批卡 MUST：浮动 modal（tool:/kind: 元信息 + 命令全文手动 wrap、尾部必须可见、超长省略标注）；三选项 Yes(y)/Yes-and-dont-ask-this-session(a)/No(n)；y/a/n 单键直判，Up/Down+Enter 导航；选中行 `>` 标记反色；modal 独占键盘，Esc/Ctrl+C 永远可退出。
- ask_user_question 渲染 MUST：全屏对话框；数字 1-9 直选、Space 多选切换、Enter 激活、Tab/Shift+Tab 翻问题页、Esc 拒绝、常驻 Other 自由输入行；单问题单选选中即提交，多问题结束进 review 页。
- 渲染 MUST：markdown 经 pulldown-cmark → styled Lines；仅 4 语义色 + bold/italic/underline；表格宽度自适应收缩 + 单元格内 wrap；流式 holdback（未闭合表格整段扣住）；标题去 #；行内 code 着色；无语法高亮；Palette accent/warn/error/add/remove/user_bg/ok/dim + 按工具族着色；ColorMode 协商 None/16/256/TrueColor，尊重 NO_COLOR/TERM=dumb/tmux；diff 渲染 unified（add/remove 色）；工具卡三态（queued 静态 / running 闪烁 / 终态显示耗时）；交互输出全走 stderr，stdout 留给数据。
- 终端生命周期 MUST：TerminalGuard RAII（raw mode + alternate screen + bracketed paste + kitty 探测）；信号处理；SSH/tmux/CI 降级。
- 四搬运模块 MUST 保留出处头注释：自 ~/project/shadow/crates/shadow-tui 拷入 src/render/markdown.rs（1440 行）、src/render/diff.rs（289 行）、src/complete.rs（725 行：fuzzy 补全与 @ mention 语法）、src/env/（1639 行：TermContext/TerminalGuard/kitty/信号）；其余按规格重写，禁止依赖 shadow-tui crate 本体。
- 斜杠与补全 MUST：`/` 命令补全与 `@` 文件补全，fuzzy 评分 + 120ms debounce；键位表逐项有 TestBackend 测试；tmux capture-pane 实机验证脚本入库。
- 入口与 CLI（2026-11-09 用户裁 Q1A/Q2A）：`fr tui` 等价 `--profile tui`；`EntryKind` 增 `Tui`（bundle `tui`，entry row `tui-entry`，entry service `tui-startup`，required rows `agent-loop`+`tui-entry`）；boot 与 dump 均由 profile 名选入口（`headless`→Headless、`tui`→Tui、其余→Headless）。CLI MUST 为 `fr tui [TASK] [--session-id <id>] [--help]`；TASK 原样作为首条 followup（trim 后空报错；不读 stdin、不解析命令）；`--help` 打印用法到 stdout 并 exit 0（不建会话、不进 raw mode）；`--session-id` 采纳持久会话（TUI 预检四拒 preset/subagent-or-fork/missing-cwd/cwd-mismatch + live 拒 + 复查；不存在回 `session "<id>" does not exist; omit --session-id to start a new Session`；文案以 `the TUI runner` 指代）。
- 运行形态（同上）：fr-tui 为 cdylib 入口插件；provide `tui-startup` 与 `tui-interaction`；inject `agent,session-persistence,session-query,session-projections,subagents,approval,user-questions,permission-presets,commands,attachments`；listen `agent/status,agent/error,agent/assistant-stream,session/event,session/created,commands/change,command/executed`。setup MUST：复制 HostExports；`grant("approval","tui-interaction")` 与 `grant("user-questions","tui-interaction")`；require 两个 register-answerer（endpoint `{service:"tui-interaction",method:1|2}`）；teardown 反向 unregister 并 join UI 线程。
- answerer 契面（同上）：approval-ask 回 `{answer:"allowed-once"|"rejected"|"delegate"}`；question-ask 回 `{answers:[{id,selected,custom?}]}` 或 `{delegate:true}`，匿名问题 Esc 回 `{cancelled:true}`（映射 ASK_CANCELLED）。UI 线程为 current_thread tokio runtime；crossterm 轮询线程经 tokio mpsc；主循环 `tokio::select!`（键/事件/审批 ask/问题 ask/补全 debounce/重绘 ticker/shutdown watch）；answerer serve 端点 park 到 UI 线程取答案，不在 serve 内 require 自身。渲染目标 stderr，stdout 运行期零字节。
- 审批卡（2026-11-09 用户裁 Q3A）：浮动 modal 独占键盘；标题 `"{tool} ({kind})"`；`tool:`/`kind:` 元信息 + 命令全文手动 wrap、尾部必须可见、超长 `… +N more lines`；选项逐字 `Yes, proceed (y)` / `Yes, and don't ask again this session (a)` / `No, don't run it (n)`；选中 `> ` 前缀 + user_bg；Up/Down 循环 + Enter 确认；Esc=deny；Ctrl+C=cancel request（不中断 turn）。`a` MUST 把该 ask 对应工具调用的命令/操作文本（bash/pwsh 取 `command`，edit/write 取 `file_path`，缺失回退工具名）trim 后加入会话 allowlist；后续 ask 精确或「前缀+空格」命中即直接回 allowed-once 不弹卡；allowlist 仅内存，TUI 退出清除。
- 命令与提交（会话语义对齐 dsh）：Enter 在 idle 时 `agent.followup`、running 时 `agent.steer`；队列行显示 `N queued · latest` 并在 admission/discard 后消减。`/` 开头行交 `commands.execute {agent, rawInput}`；命中即清草稿，未命中局部渲染 `Unknown command: <line>` 且保留草稿；结果由 `command/done.text` 渲染（不重复渲染 execute 回包），`command/executed` 仅作提交方 ack。`/help` 不注册，`?` 帮助由 TUI 本地渲染。
- 非 TTY 与退出（2026-11-09 用户裁 Q4A）：stdin/stdout 非 TTY、TERM unset/dumb 或 CI 时 MUST stderr 一行 `fr: tui requires an interactive terminal` + exit 1，绝不 enable raw mode/alternate screen；`--help` 在非 TTY 下仍正常打印。idle 3 秒内双击 Ctrl+C（或本地 `/quit`/`/exit`）→ TerminalGuard 恢复 → emit `tui/exit {code:0}`；宿主同时监听 `headless/exit` 与 `tui/exit`；错误退出 1。
- 结构说明：TUI 不提供附件输入（PRD 18.2 无附件面）；commands 服务的附件分支由服务级测试覆盖。answerer 作用域过滤在 M2 单 agent 结构下 N-A。
- 审批 ask DTO 的 subject（2026-11-09 用户裁 A）：answerer 的 serve 端点 park 期间持有 fr-tui 实例锁，该实例的入站事件派发（含 tool/call 会话事件）被冻结，命令文本不可能先于 ask 到达。因此 approval.request 与 answerer 端点载荷 MUST 携带 additive `subject`：fr-tools-builtin 以工具调用的求值文本填充（bash/pwsh 取 `command`，edit/write 取 `file_path`，无则缺省），fr-approval 原样透传，TUI 优先以 subject 作为审批卡命令全文与 `a` 的会话 allowlist 键；subject 缺省时回退折叠卡片，再回退工具名。
- 思考（reasoning）渲染（2026-11-12 用户裁 方案 2+Q-A=a）：落定 `assistant/message` 的 reasoning 块投影为 `Block::Reasoning`（全部 reasoning 块合一段、相邻位于 `Block::Assistant` 之前；纯 reasoning 消息也产块，dsh hasVisibleBody 对位）；流式缓冲与落定块统一暗灰斜体「Reasoning」小标题 + 暗灰斜体正文（dsh transcript.ts:210-213 形态；`… ` 行首前缀退役）；丢弃尝试（`assistant/attempt`）保持 fold 忽略、永不渲染。
- 思考显隐门控（同裁）：会话态 `show_reasoning` 渲染期过滤（切换即时影响已落定块与流式行，无需重建块）；初值 = TUI 行 config 键 `show-reasoning`（缺省回退 `true`，dsh `resolveTuiConfig ?? true` 对位），fr-schema `fr-tui` rail 声明该键（boolean 默认 true；dump-config-schema 面可见）。
- /details 本地命令（同裁 Q3a+Q-B=a）：fr-tui 输入路径本地拦截，不经 commands 服务往返；解析逐字对齐 dsh runDetails——`reasoning [on|off]`（裸 `reasoning` = 取反）、notice 逐字 `Reasoning blocks shown.`/`Reasoning blocks hidden.`；未知参数与可见性 token（collapsed/expanded/hidden）同按 `Unknown /details argument "X". Usage: /details [collapsed|expanded|hidden] [reasoning [on|off]]` 逐字报错（19.2 条 52）；无参降级为当前状态 notice（19.2 条 52）；命中清输入行+入 prompt 历史（对齐 commands 命中路径），错误 notice 保留草稿；补全列表合并静态 details 条目（name/description 逐字 dsh；hint 面由帮助 hint 行承载，fr 补全无 hint 列）。
- 帮助面板 hint 行（同裁 Q-C=b，19.2 条 52）：帮助面板增 `/details reasoning` 提示行（fr 自有文案）。

## Boundaries

### Allowed Changes
- crates/fr-tui/**（主 crate：投影层 + 入口循环 + 答案器端点 + 四模块搬运）
- Cargo.toml（workspace 成员与 ratatui 0.29/crossterm 0.28/pulldown-cmark 0.10/unicode-width 0.2 依赖）
- crates/fr-config/**（EntryKind::Tui、tui bundle、shipped profile names；Q1A 入口选择面）
- crates/fr/**（宿主入口选择/facts relay/exit watcher/usage 与 TUI e2e 测试；Q1A/Q2A）
- crates/fr-wire/**（user-questions register/unregister 选择子、goal 服务面、answerer 端点 DTO、event 常量）
- crates/fr-tools-builtin/**（user-questions 答案器链与 ask 派发、goal 服务面、plan-mode GET/SET 控制器、审批 subject 透传）
- crates/fr-session/**（interaction 事件词表：command/run、command/done、feedback/record 的读取面）
- crates/fr-approval/**（审批 ask DTO 的 subject 字段解析与 answerer 端点透传；2026-11-09 用户裁 A）
- crates/fr-schema/**（fr-tui rail：show-reasoning 键声明；2026-11-12 用户裁 方案 2）
- scripts/**（tmux capture-pane 实机脚本；M2 验收 4）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 事件 fold 进状态只读渲染
  Test: event_fold_renders_only_from_the_event_sequence
  假设 会话事件依次到达
  当 Model 逐事件 apply 且 draw 渲染时
  那么 渲染输出由事件序列唯一决定（TestBackend 断言）

Scenario: 多事件源单循环汇聚
  Test: ui_core_merges_every_source_through_the_loop_channels
  假设 按键、会话事件、审批、问题、补全 debounce、重绘 ticker 与 shutdown watch 多源并发
  当 任一源触发时
  那么 全部经主循环 select 处理且通信全走 channel

Scenario: 极矮终端按序降级
  Test: short_terminal_degrades_in_order_without_panicking
  假设 终端高度小于 8 行
  当 渲染时
  那么 按排队行、help、activity、输入框顺序降级且不 panic

Scenario: 手动滚动暂停与恢复 auto-follow
  Test: manual_scroll_pauses_and_resumes_auto_follow
  假设 用户滚动离开时间线底部后滚回
  当 新事件到达时
  那么 离开底部期间不跟随，回到底部后恢复自动跟随

Scenario: docked 卡不遮挡时间线
  Test: docked_cards_do_not_cover_the_timeline
  当 工具卡以 docked 形式展示时
  那么 时间线完整可见，仅审批与问题 modal 为 overlay

Scenario: footer 贪心打包
  Test: footer_packs_segments_greedily_into_rows
  假设 统计项较多
  当 渲染 footer 时
  那么 统计项贪心打包占多行

Scenario: Ctrl+C 中断运行中会话
  Test: ctrl_c_interrupts_while_running_and_double_tap_exits_idle
  假设 会话 running
  当 按下 Ctrl+C
  那么 发送中断且输入恢复可编辑

Scenario: idle 双击 Ctrl+C 退出
  Test: double_ctrl_c_within_the_window_exits_and_expiry_rearms
  假设 空闲状态且 3 秒内第二次 Ctrl+C
  当 第二次按下时
  那么 退出 TUI

Scenario: 多行输入与整段粘贴
  Test: multiline_keys_and_whole_paste
  假设 输入框有焦点
  当 Ctrl+J、行尾反斜杠加 Enter 或 bracketed paste 时
  那么 换行插入或整段粘贴生效

Scenario: Shift+Tab 循环权限模式
  Test: shift_tab_cycles_through_the_three_presets
  当 连续按 Shift+Tab 时
  那么 按 read-only、workspace-write、danger-full-access 循环切换

Scenario: 上下方向翻 prompt 历史带 draft 保护
  Test: up_and_down_browse_prompt_history
  假设 输入框有未发送草稿
  当 翻历史后再回到底部时
  那么 草稿内容恢复不丢失

Scenario: PageUp PageDown 与滚轮滚动
  Test: pageup_pagedown_page_by_five
  当 按 PageUp/PageDown 或滚动滚轮时
  那么 时间线翻页或滚动，翻页步长 5 行

Scenario: y a n 单键直判
  Test: approval_y_a_n_are_single_key_decisions
  假设 审批 modal 打开
  当 按下 y、a 或 n
  那么 立即结算对应审批选项且无需 Enter

Scenario: Esc 永远可退出审批 modal
  Test: esc_and_ctrl_c_always_close_the_approval_modal
  假设 审批 modal 打开
  当 按 Esc 或 Ctrl+C 时
  那么 modal 关闭且键盘焦点回归主循环

Scenario: 超长命令全文标注
  Test: long_approval_command_keeps_the_tail_visible
  假设 审批对象命令超过卡高
  当 渲染审批卡时
  那么 命令全文手动 wrap、尾部必须可见且超长部分带省略标注

Scenario: 数字直选与多选
  Test: question_pages_space_and_review
  假设 ask_user_question 对话框打开
  当 数字 1-9 直选、Space 多选切换、Enter 激活时
  那么 选择生效，Esc 拒绝，Tab 与 Shift+Tab 翻问题页，Other 自由输入行常驻

Scenario: 未闭合表格 holdback
  Test: unclosed_table_is_held_back_until_closed
  假设 流式输出中出现未闭合表格
  当 渲染时间线时
  那么 该表格整段扣住，闭合后一并输出

Scenario: NO_COLOR 降级
  Test: no_color_mode_renders_without_any_foreground
  假设 NO_COLOR 已设置
  当 渲染时
  那么 以无色彩模式输出

Scenario: 工具卡三态
  Test: tool_card_renders_queued_running_and_settled_states
  假设 工具卡经历 queued、running 与终态
  当 各状态渲染时
  那么 分别呈现静态、闪烁与耗时三种形态

Scenario: TerminalGuard RAII 恢复
  Test: terminal_guard_restores_every_mode_in_reverse_order
  假设 TUI 异常退出
  当 TerminalGuard drop 时
  那么 raw mode 与 alternate screen 恢复，bracketed paste 复位

Scenario: CI 环境降级
  Test: ci_and_non_tty_environments_degrade
  假设 运行在 CI 或非交互终端
  当 TUI 启动时
  那么 按降级路径运行或明确报错，不破坏终端

Scenario: 四搬运模块保留出处头注释
  Test: ported_modules_keep_their_provenance_headers
  当 检查 markdown.rs、diff.rs、complete.rs 与 env 目录文件头时
  那么 均保留 shadow-tui 出处注释且代码不依赖 shadow-tui crate 本体

Scenario: 命令与文件补全 debounce
  Test: completion_debounce_ranks_command_and_file_candidates
  假设 输入以 / 或 @ 开头
  当 补全 debounce 120ms 到期时
  那么 按 fuzzy 评分排序输出候选

Scenario: Enter 发送与 ? 帮助
  Test: enter_sends_and_question_mark_opens_help
  假设 输入框有内容或为空
  当 分别按 Enter 与 ? 时
  那么 有内容则发送，空输入时 ? 打开帮助 overlay

Scenario: Ctrl+O T R 面板
  Test: ctrl_o_t_r_toggle_the_three_panels
  当 分别按 Ctrl+O、Ctrl+T、Ctrl+R 时
  那么 展开最新工具卡、任务面板与子代理实时视图

Scenario: kitty 协议探测降级
  Test: kitty_probe_degrades_to_the_legacy_key_encoding
  假设 终端不支持 kitty keyboard protocol
  当 启动探测 CSI u 失败时
  那么 回退传统按键语义且 Ctrl+Enter 降级可用

Scenario: 不复刻 dsh pi-tui 交互形态
  Test: dsh_pi_tui_controls_are_not_fr_acceptance
  假设 以 dsh 最后版 TUI（packages/ui/tui，上游 commit 10bb9cbf4a 已删除）的键位与布局对照 fr TUI
  当 评审 TUI 行为时
  那么 对齐对象为 PRD 18.2 自有规格（ratatui band-stack、PRD 键位表、shadow-tui 范式）；dsh TUI 键位（如 Ctrl+L 重绘、Ctrl+O 三态循环）不构成 fr 验收依据，仅会话语义层（命令解析、审批、问题、steer/followup）与 dsh 对齐

Scenario: 键位 Enter
  Test: enter_submits_the_input
  假设 TUI 运行中
  当 按下 Enter
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+Enter
  Test: ctrl_enter_and_alt_enter_insert_newlines
  假设 TUI 运行中
  当 按下 Ctrl+Enter
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Alt+Enter
  Test: ctrl_enter_and_alt_enter_insert_newlines
  假设 TUI 运行中
  当 按下 Alt+Enter
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+J
  Test: ctrl_j_inserts_a_newline
  假设 TUI 运行中
  当 按下 Ctrl+J
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 行尾反斜杠加 Enter
  Test: trailing_backslash_enter_inserts_a_newline
  假设 TUI 运行中
  当 按下 行尾反斜杠加 Enter
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Backspace
  Test: backspace_and_delete_remove_characters
  假设 TUI 运行中
  当 按下 Backspace
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Delete
  Test: backspace_and_delete_remove_characters
  假设 TUI 运行中
  当 按下 Delete
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 左方向
  Test: left_and_right_move_the_caret
  假设 TUI 运行中
  当 按下 左方向
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 右方向
  Test: left_and_right_move_the_caret
  假设 TUI 运行中
  当 按下 右方向
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Home
  Test: home_and_end_move_within_the_line
  假设 TUI 运行中
  当 按下 Home
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 End
  Test: home_and_end_move_within_the_line
  假设 TUI 运行中
  当 按下 End
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+A
  Test: ctrl_a_and_e_move_the_caret
  假设 TUI 运行中
  当 按下 Ctrl+A
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+E
  Test: ctrl_a_and_e_move_the_caret
  假设 TUI 运行中
  当 按下 Ctrl+E
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+U
  Test: ctrl_u_clears_the_line
  假设 TUI 运行中
  当 按下 Ctrl+U
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 上方向
  Test: up_and_down_browse_prompt_history
  假设 TUI 运行中
  当 按下 上方向
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 下方向
  Test: up_and_down_browse_prompt_history
  假设 TUI 运行中
  当 按下 下方向
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+C
  Test: ctrl_c_interrupts_or_arms_exit
  假设 TUI 运行中
  当 按下 Ctrl+C
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Esc
  Test: esc_interrupts_a_running_turn
  假设 TUI 运行中
  当 按下 Esc
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 PageUp
  Test: pageup_pagedown_page_by_five
  假设 TUI 运行中
  当 按下 PageUp
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 PageDown
  Test: pageup_pagedown_page_by_five
  假设 TUI 运行中
  当 按下 PageDown
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Shift+Tab
  Test: shift_tab_signals_the_preset_cycle
  假设 TUI 运行中
  当 按下 Shift+Tab
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+O
  Test: ctrl_o_toggles_the_latest_tool
  假设 TUI 运行中
  当 按下 Ctrl+O
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+T
  Test: ctrl_t_toggles_the_task_panel
  假设 TUI 运行中
  当 按下 Ctrl+T
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 Ctrl+R
  Test: ctrl_r_toggles_the_subagent_panel
  假设 TUI 运行中
  当 按下 Ctrl+R
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 ?
  Test: question_mark_toggles_help_on_empty_input
  假设 TUI 运行中
  当 按下 ?
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 滚轮
  Test: wheel_scrolls_one_row
  假设 TUI 运行中
  当 按下 滚轮
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 审批 ask 携带 command subject
  Test: request_forwards_the_subject_to_the_answerer
  假设 审批 ask 由升级路径产生且 serve 端点的实例锁冻结了事件派发
  当 fr-tools-builtin 构造 approval.request 且 fr-approval 转发 answerer 端点时
  那么请求与端点载荷均携带 subject，TUI 以 subject 作为弹卡命令文本与 a 的 allowlist 键

Scenario: fr tui 启动 tui profile 并创建会话
  Test: tmux_smoke_covers_approvals_questions_holdback_and_exit
  假设 默认装配含 tui bundle 与 fr-tui 入口行
  当 运行 fr tui
  那么 宿主按 profile 名选择 EntryKind::Tui、装载 tui-entry 行并经 tui-startup 交付 app/model facts；TUI 以新 session-<uuid> 创建会话并渲染首帧

Scenario: fr tui --session-id 采纳持久会话
  Test: adopt_session_preflight_rejections
  假设 已持久化一个可采纳的根会话
  当 运行 fr tui --session-id <id>
  那么 通过 TUI 预检（preset/subagent-or-fork/missing-cwd/cwd-mismatch/live/not-found 六拒）后采纳并渲染历史；被拒时不进 raw mode 且 stderr 输出对应文案

Scenario: fr tui --help 不启动 UI
  Test: tui_help_prints_usage_and_exits_zero
  当 运行 fr tui --help
  那么 stdout 打印用法、exit 0，不创建会话、不进入 raw mode、stdout 其余为空

Scenario: 答案器端点注册与反注册
  Test: setup_registers_and_teardown_unregisters_the_answerers
  假设 fr-tui 激活且 approval/user-questions 已提交
  当 setup 完成
  那么 两条 grant 生效、两个 register-answerer 返回 token；teardown 时按 token 反注册并 join UI 线程

Scenario: 审批 ask 回 allowed-once 与 y/a/n 直判
  Test: approval_answers_ride_the_endpoint_replies
  假设 审批 ask 经 tui-interaction 到达
  当 按 y 或 a
  那么 端点返回 {answer:"allowed-once"} 且 modal 关闭；按 n 或 Esc 返回 {answer:"rejected"}；Up/Down+Enter 选中对应项

Scenario: a 的会话 allowlist 命中不再弹卡
  Test: approval_subject_resolves_without_the_tool_card
  假设 一次审批按 a 已把命令文本加入会话 allowlist
  当 同一命令（精确或前缀+空格）再次触发 ask
  那么 不渲染审批 modal，直接回 allowed-once；不同命令仍弹卡

Scenario: 问题 ask 回答案批与取消
  Test: question_answers_and_cancellation_ride_the_endpoint_replies
  假设 问题 ask 经 tui-interaction 到达
  当 用户完成作答
  那么 端点返回 {answers:[{id,selected,custom?}]}（单选即提交、多选切 Space、数字 1-9 直选、多题 review）；按 Esc 的匿名请求返回 {cancelled:true}（映射 ASK_CANCELLED）

Scenario: plan-review intent 的 Approve 与拒绝
  Test: plan_review_approve_and_reject
  假设 ask 携带 intent.kind=plan-review 且 detail 为计划全文
  当 选择 Approve 或 Request changes
  那么 Approve 返回 selected=[intent.approve]；拒绝返回 {cancelled:true}

Scenario: 命令执行经广播事件渲染
  Test: command_results_render_once_from_the_done_event
  假设 输入 /compact 或未知命令
  当 Enter 提交
  那么 /compact 经 commands.execute 执行并仅由 command/done.text 渲染结果；未知命令渲染 Unknown command: <line> 且草稿保留

Scenario: Enter 的 followup 与 steer 语义
  Test: submit_targets_followup_when_idle_and_steer_when_running
  假设 会话分别处于 idle 与 running
  当 Enter 提交普通文本
  那么 idle 发 agent.followup、running 发 agent.steer；队列行显示 N queued · latest 并在 admission/discard 后消减

Scenario: 非 TTY 明确报错
  Test: tui_without_a_tty_fails_closed
  假设 stdin/stdout 非 TTY 或 TERM=dumb
  当 启动 fr tui
  那么 stderr 输出 fr: tui requires an interactive terminal、exit 1；不启用 raw mode/alternate screen

Scenario: 双击 Ctrl+C 退出与终端恢复
  Test: tmux_smoke_covers_approvals_questions_holdback_and_exit
  假设 TUI 空闲且终端处于 raw/alternate 状态
  当 3 秒内双击 Ctrl+C
  那么 TerminalGuard 逆序恢复、emit tui/exit {code:0}，宿主以 0 退出；全程 stdout 零字节

Scenario: tmux 实机烟雾脚本
  Test: tmux_smoke_covers_approvals_questions_holdback_and_exit
  假设 mock SSE 模型与 tmux 环境
  当 运行 scripts/tui-smoke.sh
  那么 capture-pane 断言审批 y/a/n、问题数字直选、流式 markdown/holdback、退出后终端恢复全部通过

Scenario: 落定思考渲染为 Reasoning 块
  Test: settled_reasoning_renders_as_a_reasoning_block
  假设 一条含 reasoning 块与 text 块的 assistant/message 落定
  当 Model apply 该事件并渲染时
  那么 reasoning 投影为暗灰斜体 Reasoning 小标题块且位于正文块之前；仅 reasoning 无 text 的消息也产块

Scenario: 丢弃尝试永不渲染
  Test: discarded_attempts_never_render
  假设 一次中断或重试产生 assistant/attempt 事件
  当 Model apply 该事件时
  那么 不产生任何时间线块（含思考）

Scenario: show-reasoning 关闭隐藏落定与流式思考
  Test: show_reasoning_false_hides_settled_and_streamed_reasoning
  假设 行 config show-reasoning=false 或 /details reasoning off 已切会话态
  当 落定思考与流式思考渲染时
  那么 两者均不渲染；置回 true 即时恢复

Scenario: /details reasoning 切换与逐字 notice
  Test: details_reasoning_toggles_with_the_verbatim_notice
  假设 输入 /details reasoning off、/details reasoning on 或 /details reasoning（裸词）
  当 逐一提交时
  那么 off 隐藏且 notice 逐字 Reasoning blocks hidden.、on 恢复且 notice 逐字 Reasoning blocks shown.、裸词取反；命中行清空并入 prompt 历史

Scenario: /details 未知参数逐字报错
  Test: details_unknown_arguments_report_the_dsh_usage
  假设 输入 /details collapsed 或 /details bogus
  当 提交时
  那么 notice 逐字 Unknown /details argument "collapsed". Usage: /details [collapsed|expanded|hidden] [reasoning [on|off]]（bogus 同形）且草稿保留

Scenario: /details 无参报当前状态
  Test: bare_details_reports_the_current_reasoning_state
  假设 输入裸 /details
  当 提交时
  那么 notice 显示当前思考显隐状态（19.2 条 52 降级）

Scenario: details 入补全候选
  Test: details_ranks_in_the_slash_completion
  假设 输入 / 触发命令补全
  当 候选生成时
  那么 details 以 dsh 逐字 description 与 hint 入候选

Scenario: 帮助面板含 details 提示行
  Test: help_panel_carries_the_details_hint
  当 渲染帮助面板时
  那么 含 /details reasoning 提示行（fr 自有文案）

Scenario: fr-tui rail 声明 show-reasoning
  Test: tui_rail_declares_show_reasoning_default_true
  假设 fr-schema registry 查 fr-tui rail
  当 校验 {}、{"show-reasoning":true|false} 与 {"show-reasoning":"yes"} 时
  那么 缺省合法且缺省值 true、布尔两值合法、非布尔违规

## Questions

- Source trace: doc/prd.md#18.2: TUI 字段级规格（技术栈、布局、键位表、审批卡、问题对话框、渲染、终端生命周期、搬运清单、补全）, confidence: high（PRD 18.2 字段级）
- Replace pending test selectors with real test names before lifecycle verification.
