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
- 布局 MUST 为 band-stack 单列无侧栏：header(1)/分隔线/内容时间线（弹性）/docked 卡区/activity 行/输入上分隔线/输入编辑框/输入下分隔线/排队提示行（有队列才占位）/help 行/footer 统计行；输入框随 wrap 实测行数增长（clamp MAX_INPUT_ROWS）；手动滚动暂停 auto-follow，滚回底部自动恢复；极矮终端（<8 行）按序降级（排队行/help/activity/输入框）；渲染异常降级为 notice 不 panic；docked 卡不遮时间线，仅审批/问题 modal 为 overlay；footer 贪心打包占多行；max_scroll 每帧实测。 footer 的项目段只渲染当前项目的文件夹名（叶子目录名，`/` 根保留自身标签），完整 cwd 不进 footer——`@` mention 解析仍用 model.cwd 全路径（2026-11-29 用户请求）。
- 键位表 MUST 全项生效（PRD 18.2 表）：Enter 发送；Ctrl+Enter/Alt+Enter/Ctrl+J/行尾反斜杠+Enter 插入换行；readline 编辑语义；上下方向翻 prompt 历史（带 draft 保护）；Ctrl+C running 中断、idle 双击退出（3 秒窗口）；Esc 中断或关 modal；PageUp/PageDown 翻页 ±5 行 / 鼠标滚轮滚动；Shift+Tab 循环 permission mode；Ctrl+O/T/R 展开工具卡/任务面板/子代理视图；空输入时 ? 帮助 overlay；bracketed paste 整段粘贴；kitty keyboard protocol 探测 CSI u。
- 审批卡 MUST：浮动 modal（tool:/kind: 元信息 + 命令全文手动 wrap、尾部必须可见、超长省略标注）；三选项 Yes(y)/Yes-and-dont-ask-this-session(a)/No(n)；y/a/n 单键直判，Up/Down+Enter 导航；选中行 `>` 标记反色；modal 独占键盘，Esc/Ctrl+C 永远可退出。
- ask_user_question 渲染 MUST：全屏对话框；数字 1-9 直选、Space 多选切换、Enter 激活、Tab/Shift+Tab 翻问题页、Esc 拒绝、常驻 Other 自由输入行；单问题单选选中即提交，多问题结束进 review 页。
- 渲染 MUST：markdown 经 pulldown-cmark → styled Lines；仅 4 语义色 + bold/italic/underline；表格宽度自适应收缩 + 单元格内 wrap；流式 holdback（未闭合表格整段扣住）；标题去 #；行内 code 着色；无语法高亮；Palette accent/warn/error/add/remove/user_bg/ok/dim + 按工具族着色；ColorMode 协商 None/16/256/TrueColor，尊重 NO_COLOR/TERM=dumb/tmux；diff 渲染 unified（add/remove 色）；工具卡三态（queued 静态 / running 闪烁 / 终态显示耗时）；交互输出全走 stderr，stdout 留给数据。
- 终端生命周期 MUST：TerminalGuard RAII（raw mode + alternate screen + bracketed paste + kitty 探测）；信号处理；SSH/tmux/CI 降级。
- 四搬运模块 MUST 保留出处头注释：自 ~/project/shadow/crates/shadow-tui 拷入 src/render/markdown.rs（1440 行）、src/render/diff.rs（289 行）、src/complete.rs（725 行：fuzzy 补全与 @ mention 语法）、src/env/（1639 行：TermContext/TerminalGuard/kitty/信号）；其余按规格重写，禁止依赖 shadow-tui crate 本体。
- 斜杠与补全 MUST：`/` 命令补全与 `@` 文件补全，fuzzy 评分 + 120ms debounce；键位表逐项有 TestBackend 测试；tmux capture-pane 实机验证脚本入库。
- 入口与 CLI（2026-11-09 用户裁 Q1A/Q2A）：`fr tui` 等价 `--profile tui`；`EntryKind` 增 `Tui`（bundle `tui`，entry row `tui-entry`，entry service `tui-startup`，required rows `agent-loop`+`tui-entry`）；boot 与 dump 均由 profile 名选入口（`headless`→Headless、`tui`→Tui、其余→Headless）。CLI MUST 为 `fr tui [TASK] [--session-id <id>] [--help]`；TASK 原样作为首条 followup（trim 后空报错；不读 stdin、不解析命令）；`--help` 打印用法到 stdout 并 exit 0（不建会话、不进 raw mode）；`--session-id` 采纳持久会话（TUI 预检四拒 subagent-or-fork/missing-cwd/cwd-mismatch/not-found + live 拒 + 复查；preset 拒绝面已删——2026-11-29 用户裁 9f：五入口 bundle 携带注册表行后该拒绝守卫的旧事实不成立，dsh terminal 本就采纳带 preset 的会话，headless one-shot 的 `preset_mismatch` 拒绝保留（条 52(d)）；不存在回 `session "<id>" does not exist; omit --session-id to start a new Session`；文案以 `the TUI runner` 指代）。
- 采纳路由（2026-11-14 用户裁 Q1=a）：`--session-id` 的 agent `METHOD_RESUME`(11) 载荷 MUST 携带当前模型 facts 的 `provider`/`model`/`reasoning-effort`（与 headless runner 的 resume 载荷同形；dsh 语义=恢复方提供 route，driver 的 seed 只取 AgentOptions、不回退持久 header）。facts 缺键时省略该键：driver 按 dsh 失败文案 `agent "<id>" has no provider/model: …` 在首个请求发出前失败，且该失败经 agent/error 原样呈现——不得静默吞掉消息。
- 运行形态（同上）：fr-tui 为 cdylib 入口插件；provide `tui-startup` 与 `tui-interaction`；inject `agent,session-persistence,session-query,session-projections,subagents,approval,user-questions,permission-presets,commands,attachments`；listen `agent/status,agent/error,agent/assistant-stream,session/event,session/created,commands/change,command/executed`。setup MUST：复制 HostExports；`grant("approval","tui-interaction")` 与 `grant("user-questions","tui-interaction")`；require 两个 register-answerer（endpoint `{service:"tui-interaction",method:1|2}`）；teardown 反向 unregister 并 join UI 线程。
- answerer 契面（同上）：approval-ask 回 `{answer:"allowed-once"|"rejected"|"delegate"}`；question-ask 回 `{answers:[{id,selected,custom?}]}` 或 `{delegate:true}`，匿名问题 Esc 回 `{cancelled:true}`（映射 ASK_CANCELLED）。UI 线程为 current_thread tokio runtime；crossterm 轮询线程经 tokio mpsc；主循环 `tokio::select!`（键/事件/审批 ask/问题 ask/补全 debounce/重绘 ticker/shutdown watch）；answerer serve 端点 park 到 UI 线程取答案，不在 serve 内 require 自身。渲染目标 stderr，stdout 运行期零字节。
- 审批卡（2026-11-09 用户裁 Q3A）：浮动 modal 独占键盘；标题 `"{tool} ({kind})"`；`tool:`/`kind:` 元信息 + 命令全文手动 wrap、尾部必须可见、超长 `… +N more lines`；选项逐字 `Yes, proceed (y)` / `Yes, and don't ask again this session (a)` / `No, don't run it (n)`；选中 `> ` 前缀 + user_bg；Up/Down 循环 + Enter 确认；Esc=deny；Ctrl+C=cancel request（不中断 turn）。`a` MUST 把该 ask 对应工具调用的命令/操作文本（bash/pwsh 取 `command`，edit/write 取 `file_path`，缺失回退工具名）trim 后加入会话 allowlist；后续 ask 精确或「前缀+空格」命中即直接回 allowed-once 不弹卡；allowlist 仅内存，TUI 退出清除。
- 命令与提交（会话语义对齐 dsh，2026-11-18 修根因 B）：Enter 在 idle 时 `agent.followup`、running 时 `agent.steer`；队列行显示 `N queued · latest` 并在 admission/discard 后消减。`/` 开头行交 `commands.execute {agent, rawInput}`；命中即清草稿，**未命中回落为普通消息发送**（dsh 输入机 `machine.ts:174-176` 的 `outcome === undefined` 分支：未知 `/name` 是普通文本，经 `agent.followup`/`steer` 送出，使 agent-loop pre-step 的 `/name` gesture 能识别并注入 skill body），`command/executed` 仅作提交方 ack。本地命令（`/details` `/clear` `/export` `/exit`）仍为三值结算，绝不落到回落分支。`/help` 不注册，`?` 帮助由 TUI 本地渲染。
- 队列预览消减（2026-11-14 用户裁 Q2=b）：预览行携提交的 message id；Model 折叠有序的 `agent/inbox/spliced` session 事件并维护按 target 的 id 镜像（splice 的 removal 只给位置与计数，镜像把位置还原为 id）——`outcome:canceled`（丢弃）即时移除对应预览行，缺省 outcome（claim）把行标记 claimed；`user/message` 按 message id 消减（外来消息无对应行，不得按文本/位置猜测消减）；`turn/end` 移除仍 claimed 的行（claim 必在本 turn 内被 admission 消费或随 turn 终结）。bus `agent/inbox/discarded` 监听退役：无序 best-effort 事件由上述有序日志路径取代。
- 非 TTY 与退出（2026-11-09 用户裁 Q4A）：stdin/stdout 非 TTY、TERM unset/dumb 或 CI 时 MUST stderr 一行 `fr: tui requires an interactive terminal` + exit 1，绝不 enable raw mode/alternate screen；`--help` 在非 TTY 下仍正常打印。idle 3 秒内双击 Ctrl+C（或本地 `/quit`/`/exit`）→ TerminalGuard 恢复 → emit `tui/exit {code:0}`；宿主同时监听 `headless/exit` 与 `tui/exit`；错误退出 1。
- 结构说明：TUI 不提供附件输入（PRD 18.2 无附件面）；commands 服务的附件分支由服务级测试覆盖。answerer 作用域过滤在 M2 单 agent 结构下 N-A。
- 审批 ask DTO 的 subject（2026-11-09 用户裁 A）：answerer 的 serve 端点 park 期间持有 fr-tui 实例锁，该实例的入站事件派发（含 tool/call 会话事件）被冻结，命令文本不可能先于 ask 到达。因此 approval.request 与 answerer 端点载荷 MUST 携带 additive `subject`：fr-tools-builtin 以工具调用的求值文本填充（bash/pwsh 取 `command`，edit/write 取 `file_path`，无则缺省），fr-approval 原样透传，TUI 优先以 subject 作为审批卡命令全文与 `a` 的会话 allowlist 键；subject 缺省时回退折叠卡片，再回退工具名。
- 思考（reasoning）渲染（2026-11-12 用户裁 方案 2+Q-A=a）：落定 `assistant/message` 的 reasoning 块投影为 `Block::Reasoning`（全部 reasoning 块合一段、相邻位于 `Block::Assistant` 之前；纯 reasoning 消息也产块，dsh hasVisibleBody 对位）；流式缓冲与落定块统一暗灰斜体「Reasoning」小标题 + 暗灰斜体正文（dsh transcript.ts:210-213 形态；`… ` 行首前缀退役）；丢弃尝试（`assistant/attempt`）保持 fold 忽略、永不渲染。
- 思考显隐门控（同裁）：会话态 `show_reasoning` 渲染期过滤（切换即时影响已落定块与流式行，无需重建块）；初值 = TUI 行 config 键 `show-reasoning`（缺省回退 `true`，dsh `resolveTuiConfig ?? true` 对位），fr-schema `fr-tui` rail 声明该键（boolean 默认 true；dump-config-schema 面可见）。
- /details 本地命令（同裁 Q3a+Q-B=a）：fr-tui 输入路径本地拦截，不经 commands 服务往返；解析逐字对齐 dsh runDetails——`reasoning [on|off]`（裸 `reasoning` = 取反）、notice 逐字 `Reasoning blocks shown.`/`Reasoning blocks hidden.`；未知参数与可见性 token（collapsed/expanded/hidden）同按 `Unknown /details argument "X". Usage: /details [collapsed|expanded|hidden] [reasoning [on|off]]` 逐字报错（19.2 条 52）；无参降级为当前状态 notice（19.2 条 52）；命中清输入行+入 prompt 历史（对齐 commands 命中路径），错误 notice 保留草稿；补全列表合并静态 details 条目（name/description 逐字 dsh；hint 面由帮助 hint 行承载，fr 补全无 hint 列）。
- 帮助面板 hint 行（同裁 Q-C=b，19.2 条 52）：帮助面板增 `/details reasoning` 提示行（fr 自有文案）。
- Agent preset 选择面（2026-11-29 preset-mode 切片 Phase 9h，PRD 19.2 条 52）：`/preset` 本地命令（列名册 + `/preset <id>` 切换）、footer 的 `agent <id>` 段、新建会话经 `meta.agentPreset` 透传。名册与解析走 `agentPresets` 服务（descriptor 静态 inject；`METHOD_RESOLVE`=6 解析默认 `selected-default ?? default`，名 id 解析或逐字 `agent-preset/not-found` 拒绝）；select 走 `METHOD_SELECT`（blank 守卫与 durable 记录在注册表侧）。新建会话前解析默认 preset 并写入 `meta.agentPreset`（dsh `createAgent` meta 臂）；解析拒绝只出 stderr 诊断，会话仍以 plain native 起（不因 preset 面故障阻塞建会话）。投影 `agentPreset` 由 fr-subagent 的 fold 维护，改 fold 为 header-init（`init: header => header.agentPreset ?? null`）以便建会话携带的 preset 在无 `agent-preset/selected` 记录时仍可解析，驱动挂载据此恢复预设面。裸 `/preset` 名册 notice 是**多行**文本（每个 preset 一行）——notice 块 MUST 按 `text.lines()` 逐物理行渲染（每行一个 styled Line），不得整段塞进单 Line 被终端把换行折成空格（2026-11-29 名册塌行缺陷：四份 preset 挤成一行且 `cordis`+`Select` 粘连）。 注册表 home MUST 经 `fr_config::resolve_home` 链解析（`FR_HOME` > OS home 的 `.fly-rafter`），与宿主及各插件同一来源——普通 `fr tui`（未设 `FR_HOME`、会话落 `~/.fly-rafter`）必须加载到四份 preset 声明；只读裸 `FR_HOME`、缺席即空注册表会使 footer 无 `agent` 段、`/preset` 名册空、会话 plain native（2026-11-30 用户报障：`available: []` / `Unknown agent preset: standard`）。 **工具指引 section MUST 随会话 preset 的工具集过滤**（2026-11-30 用户实测逮出）：工具指引 prompt section 注册时声明其 `requiresTool`（bash/read/write/edit/glob/grep/job/create_goal/session_search/web_search/web_fetch/subagent 各对应），`fr-system-prompt` 的 assemble 按会话 `tools` provider 回包的 `availableNames`（继承全局层的 restriction allow 集、**坍缩前**；会话 overlay 的 scoped 项不计——scoped 注册是挂载面，不携带全局 section）过滤——不含该工具的会话不渲染其指引。关键语义对齐 dsh（section 住在工具插件 apply 内、preset 不挂载即无 section）：`ptc` 的 preset 仍挂载工具插件、只是经 run_code 呈现，故**保留**全部工具指引；`minimal` 只挂载持久 shell 包（该包不注入 section）→ 全部普通工具指引剔除。缺陷面：修复前 minimal 会话（wire tools 仅 read_image）的 system prompt 仍含 bash/read/write/edit/glob/grep/web/subagent/jobs/session/goal 的用法指引，standard 仍含被遮蔽的 web_search/web_fetch 指引。
- 会话恢复 boot 回填（2026-11-13 用户裁 Q1=a/Q2=a/Q3=c，PRD 18.2 会话恢复段）：`--session-id` 采纳后、TASK 提交与 live 消费前，经 `session-persistence` SESSION_READ（method 9，`{id, from:0}`）读全量日志并重放折入 Model；append-origin 全保留（被 compaction 遮蔽的消息仍可见）；替换面事件（surfaceOp=Replace）不渲染块——`Model::apply_event` 单一折叠门，live 与重放同语义（checkpoint 摘要卡退役，marker 仍由 `compaction/summary` 渲染）；重放专用边界纪律=孤儿 `tool/call`/`tool/result` 按 append-origin assistant 消息 tool-call 块 id 配对过滤（dsh `transcriptToolCallIds` 同构）；瞬时类维持忽略（settled-only）。
- 回填失败 fail-closed（同裁 Q2=a）：SESSION_READ require 失败（传输错误或 16MiB 容量帽超限）→ ui_loop 以 Err 返回，stderr 错误行 + `tui/exit {code:1}`，不进入事件循环；新会话（无 `--session-id`）不执行回填读；空日志（0 事件）合法，渲染空时间线。
- route 预检（同裁 Q3=c）：回填事件上 findLast `request/header` 取 `{provider, model}`，缺则回退最后 `assistant/message` source；路由存在且 llm `METHOD_LIST_PROVIDERS`(10) 注册表不含该 provider → 启动失败，文案逐字 `session is complete, but route is currently unavailable (provider/model)`（dsh resume.ts 同文）；无路由记录跳过检查。
- header 标题副标题（同裁 Q3=c）：boot 经 `session-title` METHOD_GET(1702) `{id}` 读快照；快照含 title → header 品牌行与 session id 行之间插 dim 副标题行（dsh HeaderComponent subtitle 形态）；空快照（`{}`）→ 维持现两行形态。descriptor inject 增 `session-title`、`llm`（提供方=tui bundle session-title 行 + 宿主 manifest llm 设施行，均已在装配）。
- goal 恢复 dormant 缝（同裁 Q3=c）：回填事件上严格折 goal-source `user/message` 源内嵌的 `goal/change` 变更记录（dsh `decodeGoalEvent` 语义：round 0 的 goal-source 消息在 `source.change` 携完整变更；版本/操作六种/相位四种/块原因/转换链严格解码，非法形状按 dsh 诊断拒绝=启动失败）；折出目标存在且 phase≠complete → notice 逐字 `Goal restored (phase) with automatic continuation disarmed. Human confirmation is required; send “继续” or run /goal resume.`；fr 无 goal 提供方 → 日志无 goal-source 消息，notice 不可达（dormant；goal 功能面属 19.2 条 45 M2+ backlog，同日志同行为即 1:1）。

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

Scenario: 多行 notice 逐行渲染
  Test: a_multi_line_notice_renders_one_line_per_row
  假设 一条 notice 文本含换行（如裸 `/preset` 的 preset 名册，每个 preset 一行）
  当 该 notice 块经时间线渲染
  那么 按 `text.lines()` 每个物理行渲染为一个 Line，换行不被终端折成空格；单行 notice 仍渲染一行，空 notice 渲染零行（名册塌行缺陷的钉测）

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

Scenario: Ctrl+C 撤回审批而非拒绝
  Test: ctrl_c_withdraws_the_ask_with_the_cancelled_word
  假设 审批 modal 打开且用户未做决定
  当 按下 Ctrl+C 时
  那么 answerer 回复 cancelled 而非 rejected，且不授予权限、不写入会话 allowlist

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
  那么 通过 TUI 预检（subagent-or-fork/missing-cwd/cwd-mismatch/live/not-found 五拒；preset 拒绝面已按 2026-11-29 裁决删除）后采纳；被拒时不进 raw mode 且 stderr 输出对应文案

Scenario: 采纳后 boot 回填渲染持久时间线
  Test: tmux_smoke_covers_approvals_questions_holdback_and_exit
  假设 已持久化含用户消息、assistant 思考与正文、tool call 与 result 的会话，且 workspace 构建新鲜（cdylib 判例）
  当 fr tui --session-id 采纳并进入首帧
  那么 历史用户行、Reasoning 块、正文块、工具卡（settle 态）按日志序渲染；tmux 冒烟以真装配链断言同一函数

Scenario: 采纳会话的 resume 载荷携带当前配置路由
  Test: adopt_session_resumes_with_the_configured_route
  假设 模型 facts 含 provider/model/reasoning-effort 且 --session-id 指向一个可采纳的已结束会话
  当 TUI 经 agent METHOD_RESUME(11) 恢复该会话时
  那么 resume 载荷携带该三项，driver 的首个请求以该 route seed 并正常发起；facts 缺键时该键省略（driver 按 dsh 文案在请求前失败并经 agent/error 呈现）

Scenario: 已认领预览行随 turn 终结消减
  Test: claimed_preview_rows_clear_when_the_turn_ends_without_admission
  假设 提交的 followup 已被 claim（有序 spliced 的 removedCount 大于插入数）且该 turn 未落 user/message 即结束
  当 Model 折叠 turn/end 时
  那么 该预览行移除且未认领行保留；canceled splice 即时移除对应行；外来 inbox 消息不按文本或位置误消减预览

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
  那么 /compact 经 commands.execute 执行并仅由 command/done.text 渲染结果；未命中的 /name 行按 dsh enter 决策表回落为普通消息发送（不渲染 Unknown command、草稿随提交清空），使 pre-step 的 /name gesture 能识别 skill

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

Scenario: tmux 实机验证 `/` skill 面
  Test: tmux_smoke_covers_the_slash_skill_face
  假设 真实 `<FR_HOME>/skills/<name>/SKILL.md` 与 mock SSE 模型、tmux 环境
  当 运行 scripts/tui-skill-smoke.sh
  那么 capture-pane 断言 `/` 列出该 skill、前缀模糊过滤命中、选中行与手敲 `/name` 各起一个 turn，且模型请求体携带 `<skill_content>` 注入；本地命令仍只走本地结算

Scenario: tmux 实机验证 Agent preset 全链
  Test: tmux_smoke_covers_the_agent_preset_chain
  假设 mock SSE 模型与 tmux 环境，五入口 bundle 携带 fr-agent-preset 注册表行
  当 运行 scripts/tui-preset-smoke.sh
  那么 capture-pane 断言新会话 footer 携带 `agent standard`、裸 `/preset` 列出四份名册并标当前、`/preset minimal` 后 footer 切到 `agent minimal`、`/preset standard` 复原；全程 stdout 零字节且干净退出（boot 解析默认 preset → 驱动挂载 → footer 折入 → select 写链 → 重渲染的全链）；脚本不设 FR_HOME（走 OS-home 回退的真实用户路径）

Scenario: tmux 逐个 preset 验证真实 turn 的工具集
  Test: tmux_smoke_covers_each_preset_tool_set
  假设 provider 忠实端点（拒绝非法 tool schema、记录每次请求的模型可见工具名集）与 tmux 环境，未设 FR_HOME
  当 运行 scripts/tui-preset-tools-smoke.sh，对 standard 直接跑 turn、其余经 /clear 起空白会话后 /preset <id> 再跑 turn；minimal 会话随后以 `READ_IMAGE_PROBE` 触发一次真实 `read_image` 调用
  那么端点收到的每次工具集精确匹配预设真源：standard 含 bash/read/write/glob/subagent/todo_write 且不含 web_search/web_fetch/cordis 内省对/run_code；minimal 恰 {read_image, bash}（bash 为 dsh `tool-bash-persistent` 的持久变体，经会话 overlay 挂载并遮蔽全局普通 bash；restrict 的 allow 仍只列 read_image，普通 bash 指引不渲染）；ptc 恰 {run_code}；cordis 含 bash/read 且含 cordis_inspect_list/cordis_inspect_query、不含 web_search/run_code（四份预设各自的真实工具面，非仅 footer 切换）；`read_image` 的后续请求体 MUST 含 image 块（vision 模型 + attachments 读取 seam 均已接线，不得以 `UNSUPPORTED_CONTENT` 拒绝）

Scenario: minimal preset 的持久 shell 挂载面
  Test: minimal_mounts_the_persistent_bash
  假设 装配文档的 minimal preset 行含 persistent-bash（非 Windows 平台）
  当 agent-preset 执行器编译该 preset 的 plugins 清单
  那么 ToolPlan.mounts 恰为 ["bash"]，allow 仍为 ["read_image"]——持久 shell 走会话 overlay（scoped 注册遮蔽全局普通 bash），不进入全局 allow 集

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

Scenario: 失败 /details 不进入 commands 分支
  Test: failed_details_stay_local
  假设 输入 /details bogus 或 /details collapsed
  当 命令在 TUI 输入路径分派时
  那么 分派为本地结算（notice 恰好一次、草稿保留），commands 服务桥不被调用；仅非本地行才进入 commands 分支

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

Scenario: `/` 菜单超出视口时可滚动到全部候选
  Test: the_slash_menu_scrolls_past_its_first_page
  假设 候选为 8 条内置命令加若干 skill（真实组合目录的常态）
  当 视口只有 8 行且选择下移到最后一项时
  那么 窗口随选择滚动、末项可见（首屏项滚出），且 Tab 应用的是滚动到的那一行——固定首屏会让第 8 行之后的候选永久不可达且无任何提示

Scenario: `/` 菜单列出可调用的 skill 并按模糊前缀排序
  Test: skills_rank_in_the_slash_completion_through_the_fuzzy_gate
  假设 skills 服务答出 rust-guidelines/rust-concurrency/demo 三条 user-invocable 行
  当 输入 `/` 或部分前缀 `/ru` 触发补全时
  那么 空查询列出全部 skill 行（与命令行同列），`ru` 只保留名字模糊命中的两条——skill 与命令共用同一个前导斜杠目录

Scenario: skill 目录取不到时可见而非静默
  Test: a_refused_skill_catalog_is_reported_not_swallowed
  假设 skills 服务的 1501 拒绝
  当 计算 `/` 候选时
  那么 返回一条含 `skill catalog` 的诊断交由 UI 提示，且命令行仍然保留（一个坏的选择子不清空整个菜单）

Scenario: `@` 目录级查询列出该目录的直接子文件
  Test: a_directory_query_lists_its_direct_children
  假设 项目树某目录下同时存在子目录与文件，且全树路径总量远超候选索引预算
  当 输入 `@<目录>/` 触发文件补全时
  那么 候选包含该目录的全部直接子目录与直接子文件——目录级查询按 dsh file-reference-local 走实时目录列表，不得经全局候选索引截断（2026-11-22 用户报障 `@doc/` 只见文件夹不见文件的根修钉）

Scenario: `@` 裸词查询的候选索引不被目录项挤占
  Test: deep_files_survive_the_candidate_universe_budget
  假设 项目树深层目录含可模糊命中的文件，且全树路径总量超过候选索引预算
  当 输入 `@<裸词>` 触发文件补全时
  那么 候选索引按广度优先收录目录与文件且预算内深层文件不被浅层目录项挤掉，构建输出与版本控制目录按排除清单不收录

Scenario: 键入期间菜单保持且 band 布局不跳
  Test: typing_keeps_the_menu_and_the_band_layout_stable
  假设 文件补全菜单已打开且操作者继续键入查询字符
  当 每次键入使查询变化时
  那么 菜单保持显示既有候选（标陈旧、不闪没）、输入行与 footer 的行位不变（菜单为输入行上方覆盖层、不占 band-stack chrome），陈旧菜单上的 Tab 不应用候选，新候选就绪后菜单恢复可应用

Scenario: 帮助面板含本地命令提示行
  Test: help_panel_carries_the_local_command_hints
  当 渲染帮助面板时
  那么 帮助行同时点名 /details、/clear、/export、/exit、/preset 本地命令（fr 自有文案；菜单广告到的命令必须在帮助行可见，否则操作者无法从面板发现它们）

Scenario: /preset <id> 请求会话级 preset 选择
  Test: preset_with_an_id_requests_the_loop_select
  假设 输入 /preset minimal
  当 输入路径本地结算时
  那么 返回 loop-owned 的 Preset(minimal) 效果（本地模块不执行注册表写），命令绝不进入 commands 服务；/preset a b 以 Usage 错误保留草稿

Scenario: 裸 /preset 列名册并标注当前 preset
  Test: bare_preset_lists_the_roster_and_marks_the_current
  假设 名册服务答出 standard/ptc，当前会话投影为 ptc
  当 输入裸 /preset
  那么 notice 逐行列出 id — name，当前行带 * 标注，并以 /preset <id> 收尾

Scenario: 未设 FR_HOME 的激活仍解析到四份 preset 声明
  Test: shell_state_new_resolves_the_registry_without_fr_home
  假设 进程未设 FR_HOME（普通 fr tui，会话落 OS home 的 ~/.fly-rafter）
  当 fr-agent-preset 激活（ShellState::new）
  那么 注册表经 fr_config::resolve_home 链加载到 standard/ptc/minimal/cordis 四份声明，resolve 默认答 standard（而非空注册表 available:[]）；另 unset/blank FR_HOME 一律折到 OS home 的 ~/.fly-rafter（the_home_resolution_folds_unset_fr_home_to_the_os_home）

Scenario: 裸 /preset 的名册拒绝或缺失如实上报
  Test: bare_preset_reports_a_refused_or_absent_lister
  假设 名册 lister 拒绝，或构建未组合 agentPresets 面
  当 输入裸 /preset
  那么 notice 含拒绝文本或「roster is unavailable」，绝不静默吞掉

Scenario: /preset 始终本地，绝不转发 commands
  Test: preset_stays_local_and_never_forwards
  假设 输入 /preset ptc
  当 settle 分派时
  那么 分派为 Consumed 且 effect 为 Preset(ptc)，commands 服务桥不被调用

Scenario: 新建 TUI 会话携带解析到的默认 preset
  Test: create_session_carries_the_resolved_default_preset
  假设 agentPresets 的 resolve 答出 standard（缺省令牌名无 id）
  当 新建会话创建时
  那么 create 载荷的 meta.agentPreset 为 standard、meta.cwd 为工作目录；resolve 以空对象载荷读取默认

Scenario: 解析失败的新会话保持 plain native
  Test: create_session_without_a_preset_omits_the_meta_key
  假设 agentPresets 的 resolve 拒绝
  当 新建会话创建时
  那么 create 载荷的 meta 不含 agentPreset 键，会话以 plain native 起

Scenario: /clear 新会话同样携带默认 preset
  Test: clear_session_carries_the_resolved_default_preset
  假设 agentPresets 的 resolve 答出 standard
  当 /clear 以 plain-normal 参数建新会话时
  那么 create 载荷的 meta.agentPreset 为 standard，model 的 agent_preset 被设为 standard，会话 id 刷新

Scenario: /preset 选择走注册表写链并回已提交 id
  Test: select_agent_preset_forwards_the_request_and_returns_the_committed_id
  假设 agentPresets select 答 {agentPreset: minimal}
  当 /preset minimal 由 loop 执行时
  那么 SELECT 载荷为 {agentId, agentPreset}，返回已提交 id；拒绝时错误文本逐字上浮

Scenario: 名册读面渲染 id/name 行
  Test: preset_roster_renders_id_and_label_rows
  假设 roster 答 standard(name) 与 ptc(无 name)
  当 loop 读名册时
  那么 行为 [(standard, Standard), (ptc, ptc)]，缺 name 回退 id

Scenario: agentPreset 选择折叠进 footer 且与权限 preset 独立
  Test: agent_preset_selection_folds_and_moves_the_footer_segment
  假设 agent-preset/selected 事件依次携带 standard、ptc
  当 折叠进 Model 时
  那么 agent_preset 末次胜为 ptc，permission preset 不受影响

Scenario: footer 只显示项目文件夹名
  Test: footer_shows_only_the_project_folder_name
  假设 会话 cwd 为 /home/me/projects/fly-rafter/（或根 /）
  当 渲染 footer 时
  那么 项目段只显示 fly-rafter（根显示 /），完整路径不出现

Scenario: fr-tui rail 声明 show-reasoning
  Test: tui_rail_declares_show_reasoning_default_true
  假设 fr-schema registry 查 fr-tui rail
  当 校验 {}、{"show-reasoning":true|false} 与 {"show-reasoning":"yes"} 时
  那么 缺省合法且缺省值 true、布尔两值合法、非布尔违规

Scenario: 替换面事件不渲染块且 live 重放同门
  Test:
    Package: fr-tui
    Filter: shadowed_messages_stay_in_the_timeline
  假设 surfaceOp=Replace 的 checkpoint user/message 与 system 重写分别经 apply_event 到达（live）或随回填重放
  当 两条路径折叠时
  那么 均不产生时间线块；Compacted marker 仍由 compaction/summary 渲染

Scenario: 被 compaction 遮蔽的消息仍可见
  Test: shadowed_messages_stay_in_the_timeline
  假设 回填日志含被 checkpoint Replace 遮蔽区间的 append-origin 消息
  当 重放折入时间线时
  那么 被遮蔽消息照常渲染（dsh session.events 快照语义）

Scenario: 孤儿工具流量重放过滤
  Test:
    Package: fr-tui
    Filter: orphan_tool_traffic_is_filtered_on_replay
  假设 回填日志含 call id 不被任何 append-origin assistant 消息 tool-call 块引用的 tool/call 与对应 tool/result
  当 重放折入时
  那么 两者均不产生块（无孤儿卡、无 Tool result for unknown call 警示）；live 路径无此过滤

Scenario: 回填读失败启动失败
  Test:
    Package: fr-tui
    Filter: backfill_read_failure_fails_the_launch
  假设 SESSION_READ require 失败（传输错误或回复超 16MiB 容量帽）
  当 fr tui --session-id 启动时
  那么 ui_loop 以 Err 返回：stderr 输出错误行、tui/exit code 1，不进入事件循环

Scenario: 新会话不执行回填读
  Test:
    Package: fr-tui
    Filter: fresh_session_boot_skips_the_backfill_read
  假设 无 --session-id 启动
  当 boot 序执行时
  那么 对 session-persistence 无 SESSION_READ require，时间线从空开始

Scenario: route 预检拒绝未注册 provider
  Test:
    Package: fr-tui
    Filter: route_preflight_rejects_unknown_provider
  假设 回填事件含 request/header 记录 provider=ghost-official，且 llm 注册表不含该 provider
  当 启动时
  那么 启动失败且文案逐字 session is complete, but route is currently unavailable (ghost-official/<model>)

Scenario: 无路由记录跳过 route 预检
  Test:
    Package: fr-tui
    Filter: route_preflight_skips_without_a_recorded_route
  假设 回填日志无 request/header 且 assistant 消息无 source 路由
  当 启动时
  那么 不执行 provider 在册检查，正常进入 UI

Scenario: header 有 title 插副标题行
  Test:
    Package: fr-tui
    Filter: header_shows_the_title_when_present
  假设 session-title GET 返回含 title 的快照
  当 渲染 header 时
  那么 品牌行与 session id 行之间出现 dim 副标题行，文本为该 title

Scenario: header 无 title 维持两行
  Test:
    Package: fr-tui
    Filter: header_stays_two_lines_without_a_title
  假设 session-title GET 返回空对象
  当 渲染 header 时
  那么 header 仅品牌行与 session id 行（现两行形态）

Scenario: goal 恢复活跃目标出 notice
  Test: goal_restore_notice_for_an_active_goal
  假设 回填日志含 round 0 的 goal-source user/message，其 source.change 为合法 create（phase=active）
  当 重放折入时
  那么 notice 逐字 Goal restored (active) with automatic continuation disarmed. Human confirmation is required; send “继续” or run /goal resume.

Scenario: goal complete 相位静默
  Test: goal_complete_phase_stays_silent
  假设 回填日志含 goal-source 消息变更链且折出 phase=complete
  当 重放折入时
  那么 不产生 notice

Scenario: goal 变更非法形状拒绝
  Test:
    Package: fr-tui
    Filter: malformed_goal_change_fails_loudly
  假设 回填日志含 goal-source 消息但 source.change 形状非法（缺字段、相位越界或转换链断裂）
  当 重放折入时
  那么 按 dsh 诊断语义启动失败（不静默吞）

Scenario: 空日志采纳渲染空时间线
  Test:
    Package: fr-tui
    Filter: empty_adopted_log_boots_an_empty_timeline
  假设 --session-id 采纳的会话日志为 0 事件
  当 boot 回填执行时
  那么 无错误且时间线为空，后续 live 事件正常折入

Scenario: footer 展示已落定 token 速率与缓存命中率
  Test:
    Package: fr-tui
    Filter: footer_shows_the_settled_token_rate_and_cache_hit
  假设 一轮 10 秒 turn 产出 100 output tokens 且 usage 含 900 cached-read 与 100 uncached input
  当 turn/end 落定后渲染 footer
  那么 显示 `10 tokens/s` 且显示 `hit 90.0%`

Scenario: footer 运行中展示实时 token 速率
  Test:
    Package: fr-tui
    Filter: footer_shows_the_live_token_rate_while_running
  假设 一轮 turn 已开始且流内 usage 累计 100 output tokens
  当 turn 运行至 2.5 秒时渲染 footer
  那么 显示按 turn 耗时实时计算的 `40 tokens/s`

Scenario: ctx 百分比只对照路由声明窗口
  Test:
    Package: fr-tui
    Filter: footer_hides_context_percent_without_a_declared_window
  假设 会话已产生 usage（ctx_used>0）但路由未声明 context window
  当 渲染 footer 时
  那么 ctx 段隐藏（禁用任何编造的默认窗口值）

Scenario: 固定 subagent 卡片随运行代理出现与退役
  Test:
    Package: fr-tui
    Filter: the_fixed_subagent_card_shows_running_delegations
  假设 输入栏上方固定卡片区存在
  当 父会话发起的子代理收到 subagent/start 生命周期边时
  那么 卡片逐行显示名字（catalog label）· 任务（同 label 的工具调用 prompt）· 运行时长（childCreatedAt 起算）；subagent/end 到达后该行退役
  并且 无运行子代理时卡片整体隐藏（工具调用在途不产生卡片；孙代生命周期边不上海报）

Scenario: 卡片四角锐角渲染
  Test:
    Package: fr-tui
    Filter: cards_render_sharp_corners_not_rounded
  假设 审批卡与 docked 卡渲染中
  当 检查四角字符时
  那么 渲染 ┌ ┐ └ ┘ 平角且不出现 ╭ ╮ ╰ ╯ 圆角（2026-11-13 视觉裁决）

Scenario: 活动行空闲与运行标记不被边框带遮蔽
  Test:
    Package: fr-tui
    Filter: the_activity_row_renders_the_idle_marker
  假设 空闲会话与运行中会话各渲染一帧
  当 检查活动行时
  那么 空闲帧显示 `· idle` 且运行帧显示 `● running`（新增卡片区不得挤占/覆盖活动行——2026-11-13 tmux 冒烟超时根修的回归钉）

Scenario: 子代理流帧不串入父会话视图
  Test:
    Package: fr-tui
    Filter: frames_from_a_foreign_session_never_reach_the_parent_view
  假设 同进程存在父会话与子代理会话，两条 agent/assistant-stream 批分别携带各自 sessionId
  当 UiCore 折叠两个批时
  那么 只有与当前会话同名的那一批进入流式缓冲；异会话批（含其 Start）绝不打开或追加父缓冲

Scenario: /export 写出的文件是后端可读回的合法会话日志
  Test:
    Package: fr-tui
    Filter: export_writes_the_canonical_log_the_persistence_owner_renders
  假设 会话可被持久化面冷读
  当 执行 /export
  那么 TUI 经 session-persistence 的 canonical-text 选择子（1010）取回完整 JSONL 文本（物理 header 行由写侧 to_header_line 重建：含 type/version/delegationDepth），原样写入导出目录的 session.v4.jsonl 并保留尾换行

Scenario: /export 的目标目录名不随会话 id 逃出临时目录
  Test:
    Package: fr-tui
    Filter: export_lands_under_the_sanitized_segment
  假设 当前会话 id 含 ../ 等非 [A-Za-z0-9_-] 字符
  当 执行 /export
  那么 目录名段被逐字符净化后落盘（fr-session-<净化段>/），任何路径穿越形态都不会写到临时目录之外

Scenario: /export 按血缘导出每个子代理的日志
  Test:
    Package: fr-tui
    Filter: export_writes_descendant_logs_under_their_own_directories
  假设 根会话有 direct-child 目录项，且 lineage 查询同时回答 child 与 diagnostic 两类行
  当 执行 /export
  那么 每个 child 行的日志经 canonical-text 选择子取回并写到 subagents/<净化 id>/session.v4.jsonl（dsh sessionLogZipEntries 的 subagents 布局）；diagnostic 行不是会话，不产生日志条目

Scenario: /export 导出被日志引用的图片与文件
  Test:
    Package: fr-tui
    Filter: export_writes_referenced_images_and_files
  假设 会话日志的 user/message content 引用了 image 与 file 两类块
  当 执行 /export
  那么 图片写到 media/<attachmentId>.<ext>（扩展名按 mediaType 四档），文件写到 files/<digest 前两位>/<digest>/<cleaned name>；两者都经 attachments 面读取（readImage / readFile，后者带完整性校验），内容寻址去重

Scenario: /export 遇到不可读的子代理日志就失败
  Test:
    Package: fr-tui
    Filter: export_refuses_when_a_descendant_log_is_unreadable
  假设 lineage 回答了一个 child 行，但该会话的 canonical-text 选择子回答空（无日志）
  当 执行 /export
  那么 导出整体失败并在提示里点名该子代理，绝不写出缺一条日志的归档

Scenario: /export 遇到不可读的附件就失败
  Test:
    Package: fr-tui
    Filter: export_refuses_when_a_referenced_attachment_is_unreadable
  假设 日志引用了 attachments 面读不到的引用
  当 执行 /export
  那么 导出整体失败并点名该附件（带完整性校验的读只回答真字节，绝不导出伪造或空字节）

Scenario: 退化尺寸不 panic
  Test:
    Package: fr-tui
    Filter: draw_survives_degenerate_frames
  假设 终端被缩到 0x0、1x1、1x20、60x1、2x2 等退化尺寸
  当 执行一次 draw 时
  那么 帧照常完成渲染（行数等于帧高）且不 unwind：模块文档声明「draw 在退化帧上永不 panic」，而绘制跑在 UI 线程上，该线程 panic 会终止会话

Scenario: 总线有界并在丢事件时报告滞后
  Test:
    Package: fr-tui
    Filter: exceeding_the_bound_drops_oldest_and_reports_lagged
  假设 有界总线容量为 N 且 UI 线程落后，入队条目超过 N
  当 生产者继续入队时
  那么 丢弃最旧条目、置 lagged、并在下一次弹出时先给出 Lagged 标记（生产者永不阻塞，因为它跑在持实例锁的 FFI 事件通道上）

Scenario: 相邻同会话流帧合并
  Test:
    Package: fr-tui
    Filter: coalesce_merges_only_adjacent_same_session_frames
  假设 连续的 agent/assistant-stream 批携带同一 sessionId
  当 入队时与队尾合并
  那么 同会话相邻批合并为一个条目且保持顺序；异会话批与任何非流帧事件绝不与队尾合并（避免推迟 settlement 而保留已应丢弃的 chunk）

Scenario: 总线滞后后从日志重同步而不双计
  Test:
    Package: fr-tui
    Filter: resync_rebuilds_the_transcript_without_double_counting
  假设 本地视图已折叠部分事件，其后总线报告 Lagged
  当 以全量 durable 日志重同步时
  那么 时间线与 token 计数由日志整体重建（不重复累加/追加），而输入、历史、滚动等 UI 局部态保留

## Questions

- Source trace: doc/prd.md#18.2: TUI 字段级规格（技术栈、布局、键位表、审批卡、问题对话框、渲染、终端生命周期、搬运清单、补全）, confidence: high（PRD 18.2 字段级）
- Replace pending test selectors with real test names before lifecycle verification.
