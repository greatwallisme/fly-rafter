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
- 布局 MUST 为 band-stack 单列无侧栏：header(1)/分隔线/内容时间线（弹性）/docked 卡区/activity 行/输入上分隔线/输入编辑框/输入下分隔线/排队提示行（有队列才占位）/help 行/footer 统计行；输入框随 wrap 实测行数增长（上限 max(5, floor(rows*0.3))，见 2026-12-17 输入区视觉决策）；手动滚动暂停 auto-follow，滚回底部自动恢复；极矮终端（<8 行）按序降级（排队行/help/activity/输入框）；渲染异常降级为 notice 不 panic；docked 卡不遮时间线，仅审批/问题 modal 为 overlay；footer 贪心打包占多行；max_scroll 每帧实测。 header 显示品牌、工作空间（项目叶子目录名，可带 git branch）与会话身份；footer 左组从 `perm <小写权限名>` 开始（权限预设名用小写；沙箱段仅在沙箱偏离内置预设或未知/自定义预设时显示 `sandbox <小写沙箱名>`），左组在输入/输出 token 前显示 `ctx N%`（路由声明窗口时），右对齐 provider·model·effort，默认路由与其他路由一视同仁；完整 cwd 仅供 `@` mention 解析（2026-11-29 叶子名请求；2026-12-19 工作空间移至 header）。
- 键位表 MUST 全项生效（PRD 18.2 表，2026-12-17 G-07 键位覆盖见新决策）：Enter 发送（running 为 steer）；Ctrl+Enter/Shift+Enter/Ctrl+J/行尾反斜杠+Enter 插入换行；Alt+Enter running 为 follow-up（idle 等同 Enter）；Alt+Up 取回队列、Ctrl+Up/Down 切换用户提示；readline 编辑语义；上下方向翻 prompt 历史（带 draft 保护）；Ctrl+C running 中断、idle 双击退出（3 秒窗口）；Esc 中断或关 modal；PageUp/PageDown 按 viewport 高度减 4 行重叠翻页 / 鼠标滚轮滚动 / Ctrl+Home 顶 / Ctrl+End 底；Shift+Tab 循环 permission mode；Ctrl+O 全局展开/收起 Tool/Context 卡片（无卡片时切换最新 Reasoning，见 2026-12-17 G-10 决策）/ Ctrl+T 任务面板 / Ctrl+R 子代理视图；空输入时 ? 帮助 overlay；bracketed paste 整段粘贴；kitty keyboard protocol 探测 CSI u。
- 审批卡 MUST：浮动 modal（tool:/kind: 元信息 + 命令全文手动 wrap、尾部必须可见、超长省略标注）；三选项 Yes(y)/Yes-and-dont-ask-this-session(a)/No(n)；y/a/n 单键直判，Up/Down+Enter 导航；选中行 `>` 标记反色；modal 独占键盘，Esc/Ctrl+C 永远可退出。
- ask_user_question 渲染 MUST：全屏对话框；数字 1-9 直选、Space 多选切换、Enter 激活、Tab/Shift+Tab 翻问题页、Esc 拒绝、常驻 Other 自由输入行；单问题单选选中即提交，多问题结束进 review 页。
- 渲染 MUST：markdown 经 pulldown-cmark → styled Lines；仅 4 语义色 + bold/italic/underline；表格宽度自适应收缩 + 单元格内 wrap；流式 holdback（未闭合表格整段扣住）；标题去 #；行内 code 着色；代码块按语言族做基础语法高亮（关键词/字符串/注释/数字，2026-12-14 fr 扩展见决策 101；语言族注释见 2026-12-17 G-14 决策）；链接文本后显示 `(url)`（OSC 8 超链接受 ratatui 缓冲限制未输出转义）；Palette accent/warn/error/add/remove/user_bg/ok/dim + 按工具族着色；ColorMode 协商 None/16/256/TrueColor，尊重 NO_COLOR/TERM=dumb/tmux；diff 渲染 unified（add/remove 色）；工具卡三态（queued 静态 / running 闪烁 / 终态显示耗时）；交互输出全走 stderr，stdout 留给数据。
- 终端生命周期 MUST：TerminalGuard RAII（raw mode + alternate screen + bracketed paste + kitty 探测）；信号处理；SSH/tmux/CI 降级。
- 四搬运模块 MUST 保留出处头注释：自 ~/project/shadow/crates/shadow-tui 拷入 src/render/markdown.rs（1440 行）、src/render/diff.rs（289 行）、src/complete.rs（725 行：fuzzy 补全与 @ mention 语法）、src/env/（1639 行：TermContext/TerminalGuard/kitty/信号）；其余按规格重写，禁止依赖 shadow-tui crate 本体。
- 斜杠与补全 MUST：`/` 命令补全与 `@` 文件补全，fuzzy 评分 + 120ms debounce；键位表逐项有 TestBackend 测试；tmux capture-pane 实机验证脚本入库。
- 入口与 CLI（2026-11-09 用户裁 Q1A/Q2A）：`fr tui` 等价 `--profile tui`；`EntryKind` 增 `Tui`（bundle `tui`，entry row `tui-entry`，entry service `tui-startup`，required rows `agent-loop`+`tui-entry`）；boot 与 dump 均由 profile 名选入口（`headless`→Headless、`tui`→Tui、其余→Headless）。CLI MUST 为 `fr tui [TASK] [--session-id <id>] [--help]`；TASK 原样作为首条 followup（trim 后空报错；不读 stdin、不解析命令）；`--help` 打印用法到 stdout 并 exit 0（不建会话、不进 raw mode）；`--session-id` 采纳持久会话（TUI 预检四拒 subagent-origin/missing-cwd/cwd-mismatch/not-found + live 拒 + 复查；forked（parentSession 且非 subagent origin）会话可采纳；preset 拒绝面已删——2026-11-29 用户裁 9f：五入口 bundle 携带注册表行后该拒绝守卫的旧事实不成立，dsh terminal 本就采纳带 preset 的会话，headless one-shot 的 `preset_mismatch` 拒绝保留（条 52(d)）；不存在回 `session "<id>" does not exist; omit --session-id to start a new Session`；文案以 `the TUI runner` 指代）。
- 采纳路由（2026-11-14 用户裁 Q1=a）：`--session-id` 的 agent `METHOD_RESUME`(11) 载荷 MUST 携带当前模型 facts 的 `provider`/`model`/`reasoning-effort`（与 headless runner 的 resume 载荷同形；dsh 语义=恢复方提供 route，driver 的 seed 只取 AgentOptions、不回退持久 header）。facts 缺键时省略该键：driver 按 dsh 失败文案 `agent "<id>" has no provider/model: …` 在首个请求发出前失败，且该失败经 agent/error 原样呈现——不得静默吞掉消息。
- 运行形态（同上）：fr-tui 为 cdylib 入口插件；provide `tui-startup` 与 `tui-interaction`；inject `agent,session-persistence,session-query,session-projections,subagents,approval,user-questions,permission-presets,commands,attachments,session-title,llm,skills,agent-default-model,agentPresets,schedule,workspace,session-projection-cache`；listen `agent/status,agent/error,agent/assistant-stream,session/event,session/created,commands/change,command/executed`。setup MUST：复制 HostExports；`grant("approval","tui-interaction")` 与 `grant("user-questions","tui-interaction")`；require 两个 register-answerer（endpoint `{service:"tui-interaction",method:1|2}`）；teardown 反向 unregister 并 join UI 线程。
- answerer 契面（同上）：approval-ask 回 `{answer:"allowed-once"|"rejected"|"delegate"}`；question-ask 回 `{answers:[{id,selected,custom?}]}` 或 `{delegate:true}`，匿名问题 Esc 回 `{cancelled:true}`（映射 ASK_CANCELLED）。UI 线程为 current_thread tokio runtime；crossterm 轮询线程经 tokio mpsc；主循环 `tokio::select!`（键/事件/审批 ask/问题 ask/补全 debounce/重绘 ticker/shutdown watch）；answerer serve 端点 park 到 UI 线程取答案，不在 serve 内 require 自身。渲染目标 stderr，stdout 运行期零字节。
- 审批卡（2026-11-09 用户裁 Q3A）：浮动 modal 独占键盘；标题 `"{tool} ({kind})"`；`tool:`/`kind:` 元信息 + 命令全文手动 wrap、尾部必须可见、超长 `… +N more lines`；选项逐字 `Yes, proceed (y)` / `Yes, and don't ask again this session (a)` / `No, don't run it (n)`；选中 `> ` 前缀 + user_bg；Up/Down 循环 + Enter 确认；Esc=deny；Ctrl+C=cancel request（不中断 turn）。`a` MUST 把该 ask 对应工具调用的命令/操作文本（bash/pwsh 取 `command`，edit/write 取 `file_path`，缺失回退工具名）trim 后加入会话 allowlist；后续 ask 精确或「前缀+空格」命中即直接回 allowed-once 不弹卡；allowlist 仅内存，TUI 退出清除。
- 命令与提交（会话语义对齐 dsh，2026-11-18 修根因 B）：Enter 在 idle 时 `agent.followup`、running 时 `agent.steer`；running Alt+Enter 发送 `agent.followup`（2026-12-17 G-07）；队列区逐项显示 `Steering:` / `Follow-up:` 全文预览、overflow 与 `↳ Alt+Up to edit all queued messages` 提示，并在 admission/discard 后消减。`/` 开头行交 `commands.execute {agent, rawInput}`；命中即清草稿，**未命中回落为普通消息发送**（dsh 输入机 `machine.ts:174-176` 的 `outcome === undefined` 分支：未知 `/name` 是普通文本，经 `agent.followup`/`steer` 送出，使 agent-loop pre-step 的 `/name` gesture 能识别并注入 skill body），`command/executed` 仅作提交方 ack。本地命令（`/details` `/clear` `/export` `/exit`）仍为三值结算，绝不落到回落分支。`/help` 不注册，`?` 帮助由 TUI 本地渲染。
- 队列预览消减（2026-11-14 用户裁 Q2=b）：预览行携提交的 message id；Model 折叠有序的 `agent/inbox/spliced` session 事件并维护按 target 的 id 镜像（splice 的 removal 只给位置与计数，镜像把位置还原为 id）——`outcome:canceled`（丢弃）即时移除对应预览行，缺省 outcome（claim）把行标记 claimed；`user/message` 按 message id 消减（外来消息无对应行，不得按文本/位置猜测消减）；`turn/end` 移除仍 claimed 的行（claim 必在本 turn 内被 admission 消费或随 turn 终结）。bus `agent/inbox/discarded` 监听退役：无序 best-effort 事件由上述有序日志路径取代。
- 非 TTY 与退出（2026-11-09 用户裁 Q4A）：stdin/stdout 非 TTY、TERM unset/dumb 或 CI 时 MUST stderr 一行 `fr: tui requires an interactive terminal` + exit 1，绝不 enable raw mode/alternate screen；`--help` 在非 TTY 下仍正常打印。idle 3 秒内双击 Ctrl+C（或本地 `/exit`；用户已裁定不注册 `/quit`）→ TerminalGuard 恢复 → emit `tui/exit {code:0}`；宿主同时监听 `headless/exit` 与 `tui/exit`；错误退出 1。
- 结构说明：TUI 的附件输入走 `@path` 提及（`/attach <path>` 把提及写入草稿）；图片扩展名（png/jpg/jpeg/webp/gif）经 `attachments SAVE_IMAGE` 进 `image` 块，其余文件经 `SAVE_FILE` 进 `file` 块；`@session:<id>` 经 `session-persistence` 分页读（live→cold）投影为有界 `<session_reference>` 文本块。commands 服务的附件分支由服务级测试覆盖。answerer 作用域过滤在 M2 单 agent 结构下 N-A。
- 审批 ask DTO 的 subject（2026-11-09 用户裁 A）：answerer 的 serve 端点 park 期间持有 fr-tui 实例锁，该实例的入站事件派发（含 tool/call 会话事件）被冻结，命令文本不可能先于 ask 到达。因此 approval.request 与 answerer 端点载荷 MUST 携带 additive `subject`：fr-tools-builtin 以工具调用的求值文本填充（bash/pwsh 取 `command`，edit/write 取 `file_path`，无则缺省），fr-approval 原样透传，TUI 优先以 subject 作为审批卡命令全文与 `a` 的会话 allowlist 键；subject 缺省时回退折叠卡片，再回退工具名。
- 思考（reasoning）渲染（2026-11-12 用户裁 方案 2+Q-A=a）：落定 `assistant/message` 的 reasoning 块投影为 `Block::Reasoning`（全部 reasoning 块合一段、相邻位于 `Block::Assistant` 之前；纯 reasoning 消息也产块，dsh hasVisibleBody 对位）；落定块 Markdown 渲染 + 暗灰斜体「Reasoning」小标题/正文（流式缓存保持逐行暗灰斜体增量渲染，隐藏时显示可点击 `Thinking...` 标签）（dsh transcript.ts:210-213 形态；`… ` 行首前缀退役）；丢弃尝试（`assistant/attempt`）保持 fold 忽略、永不渲染。
- 思考显隐门控（同裁）：会话态 `show_reasoning` 渲染期过滤（切换即时影响已落定块与流式行，无需重建块）；初值 = TUI 行 config 键 `show-reasoning`（缺省回退 `true`，dsh `resolveTuiConfig ?? true` 对位），fr-schema `fr-tui` rail 声明该键（boolean 默认 true；dump-config-schema 面可见）。
- /details 本地命令（同裁 Q3a+Q-B=a）：fr-tui 输入路径本地拦截，不经 commands 服务往返；解析逐字对齐 dsh runDetails——`reasoning [on|off]`（裸 `reasoning` = 取反）、notice 逐字 `Reasoning blocks shown.`/`Reasoning blocks hidden.`；未知参数与可见性 token（collapsed/expanded/hidden）同按 `Unknown /details argument "X". Usage: /details [collapsed|expanded|hidden] [reasoning [on|off]]` 逐字报错（19.2 条 52）；无参降级为当前状态 notice（19.2 条 52）；命中清输入行+入 prompt 历史（对齐 commands 命中路径），错误 notice 保留草稿；补全列表合并静态 details 条目（name/description 逐字 dsh；hint 面由帮助 hint 行承载，fr 补全无 hint 列）。
- 帮助面板 hint 行（同裁 Q-C=b，19.2 条 52）：帮助面板增 `/details reasoning` 提示行（fr 自有文案）。
- Agent preset 选择面（2026-11-29 preset-mode 切片 Phase 9h，PRD 19.2 条 52）：`/preset` 本地命令（列名册 + `/preset <id>` 切换）、footer 的 `preset <id>` 段、新建会话经 `meta.agentPreset` 透传。名册与解析走 `agentPresets` 服务（descriptor 静态 inject；`METHOD_RESOLVE`=6 解析默认 `selected-default ?? default`，名 id 解析或逐字 `agent-preset/not-found` 拒绝）；select 走 `METHOD_SELECT`（blank 守卫与 durable 记录在注册表侧）。新建会话前解析默认 preset 并写入 `meta.agentPreset`（dsh `createAgent` meta 臂）；解析拒绝只出 stderr 诊断，会话仍以 plain native 起（不因 preset 面故障阻塞建会话）。投影 `agentPreset` 由 fr-subagent 的 fold 维护，改 fold 为 header-init（`init: header => header.agentPreset ?? null`）以便建会话携带的 preset 在无 `agent-preset/selected` 记录时仍可解析，驱动挂载据此恢复预设面。裸 `/preset` 名册 notice 是**多行**文本（每个 preset 一行）——notice 块 MUST 按 `text.lines()` 逐物理行渲染（每行一个 styled Line），不得整段塞进单 Line 被终端把换行折成空格（2026-11-29 名册塌行缺陷：四份 preset 挤成一行且 `cordis`+`Select` 粘连）。 注册表 home MUST 经 `fr_config::resolve_home` 链解析（`FR_HOME` > OS home 的 `.fly-rafter`），与宿主及各插件同一来源——普通 `fr tui`（未设 `FR_HOME`、会话落 `~/.fly-rafter`）必须加载到四份 preset 声明；只读裸 `FR_HOME`、缺席即空注册表会使 footer 无 `preset` 段、`/preset` 名册空、会话 plain native（2026-11-30 用户报障：`available: []` / `Unknown agent preset: standard`）。 **工具指引 section MUST 随会话 preset 的工具集过滤**（2026-11-30 用户实测逮出）：工具指引 prompt section 注册时声明其 `requiresTool`（bash/read/write/edit/glob/grep/job/create_goal/session_search/web_search/web_fetch/subagent 各对应），`fr-system-prompt` 的 assemble 按会话 `tools` provider 回包的 `availableNames`（继承全局层的 restriction allow 集、**坍缩前**；会话 overlay 的 scoped 项不计——scoped 注册是挂载面，不携带全局 section）过滤——不含该工具的会话不渲染其指引。关键语义对齐 dsh（section 住在工具插件 apply 内、preset 不挂载即无 section）：`ptc` 的 preset 仍挂载工具插件、只是经 run_code 呈现，故**保留**全部工具指引；`minimal` 只挂载持久 shell 包（该包不注入 section）→ 全部普通工具指引剔除。缺陷面：修复前 minimal 会话（wire tools 仅 read_image）的 system prompt 仍含 bash/read/write/edit/glob/grep/web/subagent/jobs/session/goal 的用法指引，standard 仍含被遮蔽的 web_search/web_fetch 指引。
- 会话恢复 boot 回填（2026-11-13 用户裁 Q1=a/Q2=a/Q3=c，PRD 18.2 会话恢复段；2026-12-16 分页补遗）：`--session-id` 采纳后、TASK 提交与 live 消费前，经 `session-persistence` 分页读全量日志并重放折入 Model——live 先以 `SESSION_READ`（method 9）`{id, includeEvents:false, includeSurface:false}` 探 total，再按 `{id, from, to, includeSurface:false}` 读页；`is not live in this store` 时回退 `PERSISTED_COLD_READ`（method 1003）同形探 total/分页（`includeEvents:false` + `{id, from, to}`），单页触发 16MiB ABI ceiling 时按实际跨度减半重试，旧无 total 全量回复仍兼容。append-origin 全保留（被 compaction 遮蔽的消息仍可见）；替换面事件（surfaceOp=Replace）不渲染块——`Model::apply_event` 单一折叠门，live 与重放同语义（checkpoint 摘要卡退役，marker 仍由 `compaction/summary` 渲染）；重放专用边界纪律=孤儿 `tool/call`/`tool/result` 按 append-origin assistant 消息 tool-call 块 id 配对过滤（dsh `transcriptToolCallIds` 同构）；瞬时类维持忽略（settled-only）。
- 回填失败 fail-closed（同裁 Q2=a；2026-12-16 分页补遗）：SESSION_READ / PERSISTED_COLD_READ 的传输、解码、非存活以外的失败，或分页范围/页完整性拒绝 → ui_loop 以 Err 返回，stderr 错误行 + `tui/exit {code:1}`，不进入事件循环；超长日志由分页与超限减半消化，不再以 16MiB 单回复超限作为失败条件；新会话（无 `--session-id`）不执行回填读；空日志（0 事件）合法，渲染空时间线。
- 展示面会话观察直连持久化（2026-12-16 缺陷修复）：`/fork` 选择器、`/resume` Ctrl+V 预览、子代理预览、`--session-id` 预检与 `@session:<id>` 引用的观察面 MUST 直接经 `session-persistence` 分页读 `SESSION_READ`（live）→ `PERSISTED_COLD_READ`（cold），不得在 TUI UI 线程同步 require `session-query` 服务。理由：`session-query` 位于 `fr-tools-builtin`，该实例锁可能在内置工具等待 TUI 审批/提问 answerer 时被持有，UI 线程再同步查询会自锁到交互预算耗尽；持久化是纯日志面无出站回调，不会闭合该锁环。
- route 预检（同裁 Q3=c）：回填事件上 findLast `request/header` 取 `{provider, model}`，缺则回退最后 `assistant/message` source；路由存在且 llm `METHOD_LIST_PROVIDERS`(10) 注册表不含该 provider → 启动失败，文案逐字 `session is complete, but route is currently unavailable (provider/model)`（dsh resume.ts 同文）；无路由记录跳过检查。
- header 身份与标题（2026-12-17 用户裁决，2026-12-19 调整，替换 2026-11-13 Q3=c 的两行副标题形态）：header 单行且不显示 opaque session id；从左到右为品牌 + 工作空间（`项目叶子 (branch)`，空分支仅叶子）+ 会话身份，身份按「会话标题 → 首条 user prompt（折叠空白、截断 40 显示列）」取值，空会话没有身份段（避免再次重复工作空间 label）；运行/compaction/plan/goal 不进入 header。boot 仍经 `session-title` METHOD_GET(1702) `{id}` 读快照，且 `Model::apply_event` 折叠 live `session/title`（last wins）使自动标题与 `/rename` 即时更新 header；完整 session id 留在 `/status`、`/resume` 与退出提示；footer 不再重复标题段。descriptor inject 增 `session-title`、`llm`（提供方=tui bundle session-title 行 + 宿主 manifest llm 设施行，均已在装配）。
- goal 恢复 dormant 缝（同裁 Q3=c）：回填事件上严格折 goal-source `user/message` 源内嵌的 `goal/change` 变更记录（dsh `decodeGoalEvent` 语义：round 0 的 goal-source 消息在 `source.change` 携完整变更；版本/操作六种/相位四种/块原因/转换链严格解码，非法形状按 dsh 诊断拒绝=启动失败）；折出目标存在且 phase≠complete → notice 逐字 `Goal restored (phase) with automatic continuation disarmed. Human confirmation is required; send “继续” or run /goal resume.`；fr 无 goal 提供方 → 日志无 goal-source 消息，notice 不可达（dormant；goal 功能面属 19.2 条 45 M2+ backlog，同日志同行为即 1:1）。

- 本地命令面补缺（2026-12-11 用户裁「实现 TUI 功能缺口」）：`/model [<provider>/<model> [effort]]`（无参打开可过滤模型选择器并标当前路由；选中声明 efforts 的模型后进入第二级 effort 选择器，Enter 应用；有参经 `agent SET_OPTIONS` 切当前路由，并 best-effort 追加 `model/selection`；`/model` 的 route 语法在本地校验）、`/status`（只读诊断：session/cwd/title/route/effort/permission/agent preset/status/turn/queue/tokens/context/plan/goal/subagents；`agent STATUS` 为权威 status 源，不发模型请求）、`/resume [<id>]`（无参打开可过滤会话选择器：默认仅当前 cwd（2026-12-11 用户明确不跨项目；2026-12-17 G-08 起 Tab 可切换 All 显示其它 cwd，标题显示 Current Folder/All）；按 createdAt 降序，过滤 subagent origin 与 current/live 会话，保留 seeded fork 并标 [fork]；Ctrl+V 经 `session-persistence` 分页读（live→cold）打开候选会话尾部只读预览（标题 `Session · <title>`），Esc 关预览回到同一选择器；有参先读目标日志并重放，再 RESUME + dispose 旧会话，失败保留当前会话）、`/new`（`/clear` 别名）、`/rename [<title>]`（`session-title RENAME`，无参报当前标题）、`/fork [<seq>]`（无参打开 checkpoint 选择器：首行 `Fork at the end` 保持旧行为，其余为本会话真实 user prompt 的 durable seq、最新在前；有参直接走 `session-persistence SESSION_FORK_SEED` + `agent CREATE` 建 seeded 子会话并切换视图）、`/schedule [list|catalog|history [<id>] [limit]|delete [<id>]]`（无 id 的 history/delete 打开提醒选择器）、`/queue [list|drop [<n>]|edit [<n>]|steer [<n>]]`（`agent INBOX_MUTATE`，1-based 位置；无 position 的 drop/steer/edit 打开队列选择器；`/queue edit <n>` 与 QueueEdit 选择器把完整文本取回并置于当前草稿之前，不再用首行覆盖草稿或接受行内替换文本；接受后同步预览行）、`/attach [<path>]`（无参打开可导航文件浏览器，文件行把 `@path` 提及写入草稿；有参直接写入）、`/pin`/`/unpin`/`/archive`/`/unarchive`（workspace 注册表）、`/files [<path>|read <path>]`（无参打开可导航文件浏览器：目录行进入、文件行打开只读预览；显式路径仍列目录/预览）。所有命令都经本地 settle 面消费，绝不回落为普通消息；参数错误以 notice 保留草稿。
- 选择器交互（2026-12-11 用户裁「交互反思」，替代“把 id 复制回输入行”的旧形态）：凡目标是不可记忆的 opaque id（会话 UUID、provider/model 路由、preset id、reminder id、队列位置、文件路径）的本地命令，裸命令打开可过滤选择器，绝不要求操作者从 notice 复制 id 再输入。选择器纯状态在 `picker.rs`：行携 `value`（opaque 载荷）与 `label`/`detail`（显示），键入对 label/detail/value 做 fuzzy 过滤，↑/↓ 循环且跳过 disabled 行，PageUp/PageDown 步进 5，Home/End 首尾，Enter 确认（关闭覆盖层并交 host 执行），Esc/Ctrl+C 取消，Ctrl+U 清空过滤；Resume 选择器的 Ctrl+V 打开候选会话尾部只读预览（picker 保持打开，预览 Esc 关闭后回来）。覆盖层渲染标题、过滤行、每行 label + detail、当前 `*` 标记与按键提示（按 kind 点名动作：confirm/open/attach/apply/show/delete/drop/steer/edit/fork）；选择器打开时隐藏输入光标；审批/问题 modal 仍优先于选择器。空结果渲染 `No matches.`；文件浏览器超过 500 条截断并给出 disabled 行说明；任何退化尺寸不得 panic。显式参数形式保留给脚本/熟练用户。
- TUI 服务装配（同裁）：tui bundle 增 `workspace` 与 `schedule` 行（`workspace` 的 `fs` 来自 tools-builtin、`storage-domain` 来自宿主 manifest；`schedule` 恢复四个 `schedule_*` 工具的服务面，消除非 web 入口的 `internal_error` 断链）；descriptor 静态 inject 增 `schedule`、`workspace`、`session-projection-cache`（会话列表的零 I/O 标题来源）、`token-meter`（`/status` 的 contextBreakdown 读面）。forked 会话（`parentSession` 且 `origin` 非 subagent）可被 `--session-id` 采纳；subagent origin 仍拒绝。
- 会话列表与标题（同裁）：`/resume` 选择器按 `createdAt` 降序，标题来源按 dsh `projectionsFor` 分裂——live 行读 `session-title GET`，cold 行读 `session-projection-cache` 的 `cached-snapshot {header, keys:["title"]}`，绝不为了标题折叠整份冷日志；cache 缺失只让该行无标题，不失败整个列表。选择器行 detail 为 `相对时间 · id8 · [fork]`，操作者按标题与年龄选择，UUID 只作为 payload 不要求输入。
- 图片附件与会话引用（同裁）：`@image` 提及按扩展名选 `SAVE_IMAGE`，时间线占位渲染 `[image: name WxH]`；`@session:<id>` 经 `session-persistence` 分页读（live→cold）取最多 12 条 message 文本（单条 400 字符、总 4000 字节帽），包在 `<session_reference id cwd>` 文本块中，不注入整份日志。
- 权限循环目录化（同裁）：Shift+Tab 的循环集合来自 `permission-presets CATALOG` 的 `options[].value`（按声明序），catalog 缺席时回退内置三档；`/permission` 命令面不变。
- plan/goal 状态段（同裁）：footer 在 `plan_active` 时增 `plan on`，在回填折出目标时增 `goal <phase>`；帮助面板列出 `/model` `/status` `/resume` `/rename` `/schedule` `/queue` `/attach` `/pin` `/archive` 的发现入口。

- `/status` 上下文分解（2026-12-11 P1 续片）：`session-projections STATE_OF {id, key:"contextBreakdown"}` 取当前会话的投影状态，再经 `token-meter VIEW_CONTEXT_BREAKDOWN {state}` 物化为 `{systemTokens, toolsTokens, messageTokens}`；notice 增 `ctx split` 行。单元未发布（或任一面拒绝）时省略该行，不以 0 伪造。TUI descriptor inject 增 `token-meter`（宿主 manifest 设施行）。
- Plan 文档预览（同裁）：`/plan show` 为本地命令（仅 `show` 子命令拦截，`/plan`/`/plan off` 仍走 commands 服务），从时间线最近一张 `exit_plan_mode` 工具卡的 `arguments.plan` 提取一级标题与完整 Markdown，打开全屏只读 overlay（↑/↓/PageUp/PageDown/Home/End 滚动，Esc/q 关闭）。plan-review 问题 modal 内 `Ctrl+P` 用问题的 `detail`（同一 plan Markdown）打开同一 overlay；modal 底部提示该键。overlay 用 markdown 渲染器，不修改会话状态。
- 子代理血缘动作（同裁，2026-12-17 G-25 增强见新决策）：Ctrl+R 面板获得选中行（↑/↓/PageUp/PageDown/Home/End 移动）。`Enter` 经 `session-persistence` 分页读（live→cold）打开子会话只读 overlay（user/assistant/thinking/tool/result/compaction 行，Markdown 折行渲染，↑/↓/PageUp/PageDown/Home/End 滚动，每 500ms 刷新且保留滚动，Esc/q 关闭；不切换父会话 id）；`i` 仅 running 子代理经 `subagents INTERRUPT {targetSessionId, authority:{kind:"user", parentSessionId}}` 中断（否则 notice）；`p` 打开消息编辑器（Enter 经 `subagents SEND {sender, targetId, content:[TextBlock]}` 发送，Esc 保草稿可重新 p 恢复）。服务拒绝以 notice 点名失败，绝不静默。

- 后台 Job 面板（2026-12-11 P2 首片）：TUI descriptor inject 增 `jobs`；`/jobs` 无参经 `jobs LIST {caller}` 填充并打开 docked 面板（↑/↓ 选择，Enter 经 `jobs READ_AT {id, caller, from:0}` 打开只读输出 overlay，`k` 经 `jobs KILL {id, caller, reason:"cancelled by the user"}` 后刷新，Esc 关闭）；`/jobs show <id>`/`/jobs kill <id>` 为命令等价面。输出只读、可滚动，不消费模型 cursor（READ_AT 非 READ）。服务拒绝以 notice 点名失败。

- 只读文件面板（2026-12-11 P2 续片）：TUI descriptor inject 增 `fs`；`/files [<path>]` 经 `fs RESOLVE {path,cwd}` + `fs LIST_DIR {target}` 列目录（d/ 目录、f 文件）；`/files read <path>` 经 `fs READ_TEXT {target}` 打开只读文本 overlay（最多 2000 行，↑/↓/PageUp/PageDown/Home/End 滚动，Esc/q 关闭）。不提供写面、工作区管理或文件树 dock。

- P2 管理面（2026-12-11 用户裁“先残余、再补 P2”）：descriptor inject 再增 `settings`、`pluginInventory`、`mcp-resources`、`credentials`、`terminals`、`workspaceChanges`。`/plugins` 只读 `pluginInventory LIST`(20)，info overlay 显示 `entryId · moduleName · enabled/disabled`；`/mcp` 只读 `mcp-resources LIST_SERVERS`(6) `{sessionId}`，显示当前会话 active server 名；`/config` 只读 `settings LIST_NAMESPACES`(1)，namespace 选择器 + info overlay（value/base/user/revision，服务端 secret redaction 原样）；`/key [<ref>|unset <ref>]` 经 `credentials DESCRIBE`(1)/`SET`(2)/`UNSET`(3)，masked prompt 的值不进 history/completion/transcript/notice；`/changes [<index>]` 折叠 durable `workspace/changes` 事件的 `seq` 后经 `workspaceChanges SUMMARY`(1)/`DIFF`(2) 查看最近 turn 的变更文件与 diff；`/terminal [list|new [<shell>]|close <id>|rename <id> <title>|<id>]` 经 `terminals` 浏览器面 LIST(4002)/SHELLS(4001)/CREATE(4003)/ATTACH_OPEN(4006)/ATTACH_POLL(4007)/RENAME(4008)/CLOSE(4009)，overlay 只轮询当前 attach 流，`Esc` detach，`Ctrl+C` 作为 `0x03` 发送给 shell。所有服务缺席/空表/拒绝点名 notice；列表有界；overlay 退化尺寸不 panic。设置写面、插件安装/启停、MCP 增删、桌面打开、多 tab/分栏/dock 均不实现。
- 残余取消（2026-12-11）：`UiCore` 在 `turn/end`、`agent/error`、running→非 running、切会话、teardown 时向已 park 的 approval/question reply lane 回 `{"answer":"delegate"}` / `{"delegate":true}` 并清 modal/deferred；`ask_tx`/`key_tx`/`cmd_tx` 全部有界，满时 fail-closed（ask 回 delegate，key/command 丢弃并诊断），不再无界堆积。

- TUI 编辑器/鼠标/覆盖层修复（2026-12-14，fr 自有 UX 增强）：输入绘制、行数测量、光标定位与鼠标命中共用 `src/input_layout.rs` 的视觉行布局（按显示宽度贪心折行，宽度预留 1 列给光标；CJK/组合字符/宽字符安全；超过 `MAX_INPUT_ROWS` 时输入区跟随光标滚动）；引入 `unicode-segmentation`（=1.13.3），移动/删除按字素簇；主编辑器支持视觉行 ↑/↓（粘性列）、词级移动/删除、kill-ring/yank/yank-pop、撤销/重做（Ctrl+-、Ctrl+Z，重做 Ctrl+Shift+Z）、Ctrl+] 字符跳转、Shift+Enter/Ctrl+J 换行（统一反斜杠续行语义）；粘贴按当前焦点路由并规范化 CRLF/CR；焦点模型隐藏覆盖层下的主输入光标，并在 picker 过滤行/question Other/secret/subagent prompt 按 show-hardware-cursor 放置硬件光标或绘制反显假光标；question/approval 支持 PageUp/PageDown 与滚轮滚动、长 detail/命令可达且 approval 固定选项可见；帮助层模态化（Esc/?/q 关闭，Ctrl+C 穿透）；鼠标滚轮按坐标命中覆盖层或时间线，点击输入放置光标、点击 picker/question/approval 行合成 Enter 走同一键路由；时间线上滚暂停跟随时活动行显示提示。可观察差异相对 dsh：这些键位/鼠标/滚动属于 fr 对 pi 参照的 TUI 交互补齐，不改变会话日志、协议 wire 或服务语义（PRD 19.2 条 90）。

- Question Other 完整编辑器与外部编辑器模式一致性（2026-12-17 fr-tui parity G-02/G-04）：question Other 以字节 caret 编辑（Left/Right/Home/End/Delete/Backspace、Ctrl/Alt 词移动与词删、Ctrl+U/K/A/E、Ctrl+Z 撤销与 Ctrl+Shift+Z 重做、粘贴在 caret 处插入），绘制光标与 `input_layout` 同一折行结果；`$VISUAL/$EDITOR` 退出时按当前 `alternate-screen` 配置对称恢复模式，主屏模式绝不切换 alternate screen。

- 输入区视觉与显示配置（2026-12-17 fr-tui parity G-03）：输入可见行上限随终端高度动态取 `max(5, floor(rows*0.3))`（折行计数、光标与滚动共用 `input_layout`），窗口保持滚动偏移并在上下边框嵌入 `↑ N more` / `↓ N more` 隐藏行提示；边框颜色按 reasoning effort 分级（off/none=dim，low=读蓝，medium=accent 青，high=编辑洋红，xhigh/max=warn）；boot/`/model` 选择未显式给 effort 时经 `llm RESOLVE_MODEL_INFO` 的 `reasoning.defaultEffort` 解析出实际默认 effort（2026-12-19：避免默认模型因 `None` 显示 dim 灰白、切换模型后才变色）。新增 fr-tui rail 键 `editor-padding-x`（整数 0..=3 默认 0，输入内容左右缩进并减少布局宽度）、`output-pad`（整数 0..=1 默认 1，时间线内容左右留白）、`show-hardware-cursor`（布尔默认 false：默认绘制反显块假光标，true 时定位硬件光标）；三键经 entryConfig 读取并进入 config-catalog。

- 时间线滚动与导航（2026-12-17 fr-tui parity G-05）：PageUp/PageDown 以渲染 viewport 高度减 4 行重叠（pi `PAGE_SCROLL_OVERLAP`）翻页，fallback 最小 1 行；Ctrl+Home/Ctrl+End 滚动到顶/底（全屏模式下覆盖编辑器 buffer 首尾，对齐 pi `tui.altScreen.top/bottom`）；溢出时时间线右缘绘制 1 列滚动条（`│` 轨道、`█` thumb），点击轨道跳转、按住拖动跟随、左键松开结束；离开底部时时间线底部居中绘制可点击 `↓ Jump to latest message · Ctrl+End` 浮层，点击回底并恢复 auto-follow；keybindings 新增可配置动作 `scroll-half-page-up`/`scroll-half-page-down`/`scroll-line-up`/`scroll-line-down`/`scroll-top`/`scroll-bottom`（无默认 chord）。

- 工具卡展开与点击到达性（2026-12-17 fr-tui parity G-10）：时间线每帧记录可见块的屏幕矩形（`block_hits`），左键点击任意 Tool/Context/Reasoning 块切换展开/显隐（搜索覆盖层打开时不穿透时间线）；Ctrl+O 为全局展开/收起：存在任一折叠的 Tool/Context 卡片时全部展开，否则全部收起；没有卡片时回退切换最新 Reasoning 块（保留逐块语义）。

- 思考隐藏占位与逐块点击（2026-12-17 fr-tui parity G-13）：隐藏 reasoning 块不再返回空行，渲染可点击 `Thinking...` 斜体标签；点击任意 reasoning 块经 `block_hits` 切换该块 override；落定 reasoning 正文经 markdown 渲染器并以 thinking 的 dim/italic 语义着色（流式草稿保持既有的逐行增量渲染）。

- 工具专用渲染器与状态背景（2026-12-17 fr-tui parity G-11）：bash 展开显示 `$ command` 与输出（错误行用 error 色、截断提示用 warn 色），收起保留末尾 5 行并提示 `... (N earlier lines, ctrl+o to expand)`；read 解析 `<content>` 的编号行并用共享 `code_line_spans` 按路径扩展名高亮，收起显示 10 行预览 + `… +N more lines · ctrl+o expand`，展开 400 行封顶；write 渲染 `file <path>` 与 `+ N │` 新增行（含高亮），收起 5 行预览；edit 支持 `edits` 数组多段替换（单一 `file` 头与 `edit k` 分节），单段仍生成行号+词级反显 diff；工具卡按状态应用背景色（toolPendingBg/toolSuccessBg/toolErrorBg，ColorMode::None 不画背景），通用工具错误结果用 error 色。

- 只读预览统一框架（2026-12-17 fr-tui parity G-12）：job/file/subagent 预览共享 `draw_preview_card`（边框标题、滚动条、位置/百分比状态行、esc 关闭提示）；内容按卡片内宽折行（长行不再直接裁剪），file 预览增加随行数自适应宽度的行号 gutter 并按路径扩展名复用 `code_line_spans` 语法高亮；滚动偏移以折行后的视觉行为单位。

- Markdown 高亮与用户消息（2026-12-17 fr-tui parity G-14/G-15）：Markdown 解析启用 GFM `ENABLE_TABLES | ENABLE_STRIKETHROUGH | ENABLE_TASKLISTS`，删除线文本以 `CROSSED_OUT` 呈现、任务项显示 `[x]`/`[ ]`；代码高亮按语言族（Rust/Python/JS-TS/Bash/通用）选择关键字表，并按语言选择注释前缀（`//`、`#`、`--`、`<!--`）；用户消息改走 markdown 渲染器并保留 `› ` 首行 gutter、`user_bg` 整宽背景与 padding、附件占位符继续装饰为 `▣` 卡片行。LaTeX/Mermaid/内联图片/OSC 8 原始转义不在本片实现，待 PRD/用户范围裁决。

- 搜索内联高亮与 next/prev（2026-12-17 fr-tui parity G-06）：搜索匹配渲染后的时间线缓存行（冷缓存回退原始块行）与流式尾部（reasoning/text 缓存或原始文本），大小写折叠使用 Unicode `to_lowercase` 并映射回原行字节范围；匹配记录 `(block_index 或 stream, reasoning, line_index, start, end)`，时间线渲染切分 span 着色（当前匹配 `REVERSED/BOLD` 或黑字黄底，其他匹配 `UNDERLINED+BOLD`），`reveal_selected` 按块内行索引的折行高度精确定位；搜索面板内 Enter/Ctrl+G/F3 为下一个、Shift+Enter/Ctrl+Shift+G/Shift+F3 为上一个（保持面板打开），Esc/Ctrl+C 关闭并记住最后查询/选中项；关闭后 F3/Shift+F3 及 keymap 动作 `search-next`/`search-previous` 重开并继续跳转。

- 队列生命周期对齐 pi（2026-12-17 fr-tui parity G-07）：`QueuedPrompt` 携 `id`/首行预览/完整 `full_text`/`mode(Steer|FollowUp)`/`claimed`。运行中 Enter 发 `agent.steer`，Alt+Enter 发 `agent.followup`（idle Alt+Enter 等同 Enter；换行保留 Shift/Ctrl+Enter 与 Ctrl+J）。Alt+Up 取回全部未 claimed 队列：先经 `session-projections STATE_OF` 的 `inbox` key 与 durable 投影对账（`next-step` 为 Steering、`next-turn` 为 Follow-up），按 Steering 后 Follow-up 顺序以空行 `\n\n` 连接并放在当前草稿之前；通过 `INBOX_MUTATE remove` 逐项清理，清空对应预览行、caret 置末尾、清 completion，提示 `Restored N queued message(s) to editor`（单数 message）或 `No queued messages to restore`；宿主拒绝/失败时不丢本地文本，给出 warn 并重算剩余队列；claimed 行不取回。中断（Esc/Ctrl+C running）先按上式恢复队列再发 `agent.cancel`，payload 显式 `keepInbox:false` 清掉宿主剩余 inbox，恢复文本不自动重发。pending 区逐项显示 `Steering:` / `Follow-up:`（最多 4 项 + `… +N more queued`）与 `↳ Alt+Up to edit all queued messages`。`/queue edit <n>` 与 QueueEdit 选择器改为取回完整文本到编辑器（不覆盖草案、保留多行）；带 `<text>` 的 `/queue edit n <text>` 被拒绝并提示改用取回编辑。原 Alt+Up/Alt+Down 用户提示跳转迁移到 Ctrl+Up/Ctrl+Down（含 Shift 组合）。

- Footer 信息段（2026-12-17 fr-tui parity G-18）：左段新增会话标题（截断 32 列）、缓存累计 `R{cache-read} W{cache-write}`（任一非零时显示）、`$x.xxx` 费用（`Model.usage_cost` 为 Some 时）、`ctx ... (auto)`（`auto_compact` 为 true 时）；维持贪心分段换行与右对齐 route。上游 `TokenUsage` 暂无 cost 字段、compaction 自动开关未接入 TUI 时分别为省略/false，待数据源到位后可直接填充模型字段。
- 补全菜单与索引（2026-12-17 fr-tui parity G-20）：新增 fr-tui rail 键 `autocomplete-max-visible`（整数 3..=20 默认 5）控制可见候选行与 PageUp/PageDown 页步长（clamp ≥3）；菜单渲染候选行 + 底部 `(selected/total)` 计数、fuzzy 子序列匹配字符高亮、searching/No matches 状态；命令项描述追加当前值（`/model — provider/model (effort)`、`/details — reasoning on/off`、`/preset — <id>`、`/permission — <preset>`）；file/path 候选 description 携带完整路径、菜单显示 basename + path 双列（应用值仍为完整路径）；裸 `@` 路径索引优先 `git ls-files --cached --others --exclude-standard` 尊重 `.gitignore`（失败或空结果降级 bounded 内存遍历）。

- 状态并入输入上边框与瞬时 toast（2026-12-17 fr-tui parity G-19）：活动行 band 退役（高度 0），状态文本嵌入输入上边框（隐藏行提示优先）：`llm/retry` 记录 attempt/max/delayMs 并在 `llm/retry-started` 或 turn 边界清除，显示 braille spinner `Retrying (attempt/max) in Ns... (esc to cancel)`；compaction 显示 `compacting · [reason · ]elapsed`；running 显示 spinner + `running · elapsed · tool · tool_elapsed`；idle/exit 文案保留（`· idle` / `· idle · press Ctrl+C again to exit`），scrolled-up 与 reasoning-hidden 提示同边框；tight 终端（<8 行）只画纯规则线。`Model.toast` 提供 2.5 秒瞬时通道（过期在 draw 清除），Ctrl+O 全卡切换在下边框显示 `Tool output: expanded|collapsed`。

- 审批卡交互细节（2026-12-17 fr-tui parity G-24 借鉴，不改变 fr/dsh fail-closed 语义）：审批卡保留三选项、y/a/n 直选、Esc reject、Ctrl+C cancelled 与队列深度；提示拆为操作行、`esc deny · ctrl+c cancel request · waiting for decision` 行与 `a = this TUI session only (not persisted, not shared with other clients)` 行；长命令区溢出时绘制滚动条并显示 `… +N more lines · offset/total` 位置；鼠标 Moved 命中审批选项行记录 hover（`›` 标记 + 下划线），点击仍合成 Enter。wire 仍只回 `allowed-once`/`rejected`/`cancelled`/`delegate`，a 仅本 TUI 会话内存前缀允许，不持久化/不跨客户端；pi 的项目信任不混入审批窗口。

- 会话选择器范围/排序/精确搜索（2026-12-17 fr-tui parity G-08 部分）：resume 选择器改为内容自适应高度；host 收集所有 cwd 候选并带 cwd 标记，默认 `Current Folder` 范围（保持 2026-12-11 默认不跨项目），Tab 切换 `All`；Ctrl+S 切换 `Sort: Threaded/Name`，Ctrl+N 隐藏 untitled，Ctrl+P 在 detail 追加 cwd 路径，Ctrl+V 预览保留；过滤语法支持 `re:<pattern>`（大小写不敏感正则）、`"phrase"`（精确子串），其余保持 fuzzy/id 子串；标题渲染 `Resume Session (<scope>) · Sort: ...`。
- 会话树与 resume 重命名（2026-12-17 fr-tui parity G-08 续）：`/tree` 本地命令打开只读 Session tree picker：按当前 cwd/当前会话收集 persisted headers，按 `parentSession` 建父子树并递归输出 `├─`/`└─` 缩进、标题、relative age、id8、`[fork]`/`[subagent]`、当前 `*` 标记；current/live 行 disabled 不可确认但保留显示；Enter 复用 switch_session，Ctrl+V 复用预览；Resume picker `Ctrl+R` 打开内联重命名 prompt（编辑 title，Enter 返回 `RenameSession`，经 `session-title RENAME` 目标 id 重命名并更新 picker 行；Esc 取消保留 picker）；`Ctrl+D` 显示 session-persistence 不支持删除存储会话的 notice（host 无 delete 面，记录限制）。
- 覆盖层/列表层（2026-12-17 fr-tui parity G-09）：新增 `adaptive_overlay_rect` 内容自适应居中卡片；picker 高度随可见行数自适应（最多 10 行/24 高，不再固定 24 行），picker 与 question 绘制滚动条，鼠标 Moved 命中记录 `picker_hover`/`question_hover` 并以 `›` + 下划线显示 hover；审批卡 hover/滚动条见 G-24；焦点优先级继续由 `input_focus` 统一。

- 屏幕选区与复制（2026-12-17 fr-tui parity G-01 部分）：新增 `Selection { anchor, focus, dragging }` 与 `selection_armed`；无模态/覆盖层时在时间线或输入区按下并拖拽创建屏幕选区（拖到时间线上下边缘自动滚动），draw 在基础层对选区委派 `REVERSED` 高亮并保存最后一帧 cell symbols 供 `selected_text` 精确提取（逐行 trim_end）；鼠标释放 copy-on-select 返回 `CopySelection` 经既有 `copy_text` 写剪贴板（含 OSC 52）；Ctrl+X 优先 `CopySelection`，无选区回退最后 assistant `CopyText`；点击区域外/滚动（非拖拽中）清空选区；输入框内 Shift+Left/Right/Up/Down/Home/End 从 caret 屏幕位置建立/扩展屏幕选区（`input_caret_point` 复用共享布局），普通编辑/移动键清空选区。

- 键位注册表/帮助/挂起（2026-12-17 fr-tui parity G-17）：keymap 改为 `ActionSpec` 注册表（id/category/defaults/description，25 项），用户 `keybindings` 覆盖默认；`parse_config_with_diagnostics` 报告未知动作、非法 chord、冲突（保留首个）并在 setup 写 stderr 诊断；`/hotkeys` 本地命令以分类表格列出当前有效键位（自定义 `(custom)`、未绑定 `(unbound)`）；Ctrl+Z 改为 suspend（SIGTSTP 前后恢复终端模式并清屏重绘），撤销改 Ctrl+-/Ctrl+_、重做 Ctrl+Shift+Z；帮助行与头部版本号（`fly-rafter vX`）更新；keymap 可配置动作覆盖 submit/newline/undo/redo/follow-up/restore-queue/external-editor/paste-image/copy-assistant/search/search-next/search-previous/toggle-card/task-panel/subagent-panel/help/suspend/scroll-* 与 prompt 跳转。2026-12-17 续：注册表增至 28 项（新增 approval-confirm/approval-allow-session/approval-deny）；`env::tmux_extended_keys_warning` 在 tmux 且 CSI-u 探测失败时生成启动 Warn notice（提示 `tmux set -g extended-keys on`）。
- 设置/主题叠加层（2026-12-17 fr-tui parity G-16）：Model 增 `theme`/`settings`；`/settings` 打开可搜索内容自适应卡片（Theme/Show reasoning/Editor padding/Output padding/Hardware cursor/Completion rows），键入过滤、↑↓ 选择、Enter/Space 切换/循环、Esc 取消；Theme 行打开 auto/dark/light 子选择器（`system` 别名 auto），运行时更新 palette 并以 `settings MUTATE` ns `tui-entry` 持久化（失败仅 warn，会话内已生效）；`/theme [auto|dark|light|system]` 直达切换，裸 `/theme` 打开主题子选择器。OSC 4/10/11/2031 终端颜色查询未接入，auto 仍用 COLORFGBG 探测。

- 子代理面板/卡片/预览交互（2026-12-17 fr-tui parity G-25 部分，保留 fr/dsh 服务语义）：Ctrl+R 空面板显示 `No subagents — use the subagent tool to delegate.`；目录行改为 label 优先 + mode + 运行/idle 状态（`● running · elapsed` / `○ idle`）+ 短 id 后缀，标题显示 `(selected/total)`，最多 5 行加 `… +N more subagents` 与提示，支持 PageUp/PageDown/Home/End；`i` 仅对 running 子代理发送中断，否则 Info notice；`p` 的 Esc 保留非空草稿并在重新打开同一子代理时恢复；Delegation card 显示 braille spinner、name/task/elapsed 与 overflow；预览提取扩展包含 user/assistant/thinking/tool call/tool result/compaction 行，子代理预览经 Markdown 渲染并折行（会话候选预览保持纯文本），每 500ms 从 persistence 刷新并保留滚动。父工具卡实时进度/并行链编排/发送 steer-followup 模式与送达状态未实现（子代理服务面仍是单一 SEND）。

- /terminal attach VT 增强（2026-12-17 fr-tui parity G-23）：`AnsiScreen` 从纯字符改为带 `TerminalStyle`（fg/bg `Named/Indexed/Rgb`、bold/dim/italic/underline/reverse）的 cell；解析 SGR（0/1/2/3/4/7/22/23/24/27/30-37/39/40-47/49/90-97/100-107 与 38;5/38;2/48;5/48;2）、DECSTBM `CSI r` 滚动区域、IL/DL（L/M）、ICH/DCH（@/P）、SU/SD（S/T）；`TerminalView::styled_lines` 暴露带样式单元，`draw_terminal` 映射为 ratatui Style（Color::Indexed/Rgb + modifiers）；新增 `terminal-scrollback` 配置（500..=50000，默认 4000），attach 时应用 `set_scrollback_limit` 并同步截断文本缓冲。OSC 序列仍忽略（不做终端标题/超链接解析）。

- 终端能力（2026-12-17 fr-tui parity G-21 部分）：`env/capabilities` 提供 OSC 8 `link`/`linkify`（退出 transcript 对裸 http(s) URL 包 OSC8）、OSC 133 常量与 `osc133_transition`、OSC 9;4 `progress_sequence`/`progress_percent_sequence`、`COLOR_QUERY`（OSC 10/11/4;0..15/2031）与 `parse_color_responses`/`theme_from_colors`；run_ui 在 auto 主题下 raw mode 启动时以 120ms 非阻塞 stdin 探测解析 dark/light；ui_loop 启动写 OSC133 A/B 与 progress clear，在 running 切换时写 C 或 D+A+B，在 running||compacting 切换时写 OSC9;4 indeterminate/clear。实时 ratatui 画面内逐块 OSC133 标记与 OSC8 可点击单元格仍未注入（受 cell buffer 限制；exit transcript 已带 OSC8/133），内联图片/LaTeX/Mermaid 仍按 PRD 19.1/待用户范围裁决未实现。
- TUI 模式/退出输出（2026-12-17 fr-tui parity G-22 部分）：schema 增 `tui-mode`（fullscreen|regular，默认 fullscreen）与 `fullscreen-exit-output`（transcript|resume-hint，可选无默认）；`resolve_alternate_screen` 优先 tui-mode，regular 不进 alternate screen 且禁用鼠标捕获；`resolve_exit_output` 优先显式 fullscreen-exit-output，其次 exit-transcript bool，缺省 None（退出回到干净 shell，不打印对话记录），ui_loop 退出按 Transcript 输出 plain_transcript（含 OSC8/133）、ResumeHint 输出 `fr tui --session-id <id>` 提示、None 空；`/tui-mode [fullscreen|regular]` 本地命令与 `/settings` 的 TUI mode 行运行中切换 alternate screen/mouse capture 并 settings MUTATE 持久化。regular 模式仍是 ratatui 固定视口，未实现 pi TuiMainScreen 的逐行 scrollback 文档追加（记为偏差）。

- 审批卡 keymap hints/等待时钟（2026-12-17 fr-tui parity G-24 续）：keymap 新增 `approval-confirm`（默认 enter/y）、`approval-allow-session`（默认 a）、`approval-deny`（默认 n）动作，`handle_approval_key` 优先匹配用户自定义 chord；审批卡 hint 由 `keymap::approval_hints` 派生（无自定义保持 `enter confirm · up/down select · y/a/n decide`，有自定义显示自定义 chord 与 allow/deny），第二行显示 `waiting for decision · waiting Ns`（`Model.approval_opened_ms` 记录打开时间，ticker 在 approval 打开时每秒重绘）；Esc=rejected、Ctrl+C=cancelled、a=session-only 语义保持不变。

- 子代理实时进度（2026-12-17 fr-tui parity G-25 续）：UI core 把已知子会话（目录或运行 delegation）的 `session/event` 折入独立 progress 侧通道，不污染父 transcript；记录最新 activity（tool call 摘要、assistant 文本、turn/compaction 状态）、turn 数、累计 input/output/cacheRead/cacheWrite token；未知/外会话事件忽略，`subagent/end` 保留 finished/<stopReason> 供目录面板显示；子代理面板行与固定 delegation card 追加 activity 与 `↑/↓`、`R/W` 用量段。发送模式/并行编排仍以既有 `subagents SEND/INTERRUPT` 服务面为准。

- 子代理工具卡实时进度（2026-12-17 fr-tui parity G-25 续）：subagent/subagent_fork 工具卡的 activation 结果（`started subagent <id>` 文本或 `{kind:"activation", subagentId}` / `{value:{subagentId}}` JSON）关联同子会话的 progress 侧通道；卡片在头部下追加 `↳ · <activity> · <usage>` 实时行，沿用面板/卡片显示口径，不修改父 transcript 块集或服务 wire。

- 只读预览搜索与复制（2026-12-17 fr-tui parity G-12）：`Model.preview_search` 维护查询/caret/选中项/匹配行/viewport；file/job/subagent/plan/info 预览支持 `Ctrl+F` 或 `/` 进入查询编辑（左右/Home/End/Backspace/Delete/Ctrl+U/字符插入），Enter 结束编辑，`n`/Enter 下一项、`N`/Shift+Enter 上一项并滚动到匹配行；Esc 先关闭搜索、再关闭预览；渲染对每个渲染行做大小写折叠匹配并按既有搜索样式高亮全部匹配与当前匹配；`Ctrl+X` 返回 `CopyPreview` 复制当前预览全文（file/job/subagent/info 行文本、plan Markdown），预览 footer 显示 `find: <query> (current/total)`。

- 动态可滚动帮助面板与启动上下文（2026-12-17 fr-tui parity G-17 续）：`?` 帮助改为 `ui::help_lines(&Model)` 动态生成，首行保留原 `HELP_ROWS[0]` 键位提示，包含 keymap 注册表 `/hotkeys` 实际绑定（自定义 `(custom)`/未绑定）、静态命令提示、当前 session/cwd/mode/theme/tui-mode 以及 provider/model/effort/agent preset/ctx 摘要；`Model.help_scroll` 支持 ↑/↓/PageUp/PageDown/Home/End 滚动，可见行数随终端高度 clamp 4..12，帮助模态仍优先吞键、Esc/?/q 关闭。

- `/terminal` OSC 标题与超链接（2026-12-17 fr-tui parity G-23 续）：`AnsiScreen` 的转义解析器识别 OSC 0/2 窗口标题与 OSC 8 超链接（BEL 或 ST 终止），不再把 OSC 载荷泄漏为普通字符；超链接按 URI 去重存表并给对应单元格加下划线，关闭序列恢复无链接；`TerminalView::osc_title`/`link_at` 暴露标题与 cell 链接，`draw_terminal` 标题栏在信息标题不同名时追加 `(<osc-title>)`。仍不做终端内点击打开链接或完整 VT 私有模式兼容。

- grep/glob/web/read_image 专用工具渲染器（2026-12-17 fr-tui parity G-11 续）：`grep` 结果按文件头 + 行号 gutter 渲染，使用参数 pattern（regex 优先、失败回退折叠字面量）高亮命中并支持展开/收起行数上限；`glob` 结果以 bullet 分目录/文件名显示；`web_search` 区分外部内容声明、来源列表、提示与警告；`web_fetch` 高亮 Fetched 头、外部内容/截断提示与正文；`read_image` 将 image 占位渲染为 `▣` 强调行；五类渲染器均遵守展开/收起 hidden 行提示，错误结果仍走 error 文本路径。

- 附件卡片元数据（2026-12-17 fr-tui parity G-15 续）：`message_text` 对 image 块追加媒体类型与字节大小（named PNG/JPEG/WebP/GIF 映射 `image/*`）并在 file 块追加字节大小；`decorate_attachment_lines` 将占位标签 `▣ [image: ...]` / `▣ [file: ...]` 与后随 metadata 分段着色（标签用 accent/dim+BOLD、元数据用 dim），保留用户消息 Markdown/背景/gutter；不实现图片内联图形（G-21 延后）。

- `/tree`/resume 节点复制（2026-12-17 fr-tui parity G-08 续）：picker 在任意列表（含 Session tree / Resume）按 `Ctrl+Y` 返回 `CopyPicker(selected.value)` 复制当前选中节点的 opaque 值；picker footer 提示追加 `^Y copy`；禁用行仍不可选，当前/live 行可复制但不可确认。

- 审批超时倒计时（2026-12-17 fr-tui parity G-24 续）：`Model.interaction_timeout_ms` 由 `ShellState` 的 answerer wait budget 经 `run_ui`/`ui_loop` 注入（默认 600000ms，测试注入短预算）；审批卡在 `waiting for decision · waiting Ns` 行后追加 `auto-delegate in Rs if unanswered` 行，`R = timeout_secs - elapsed_secs` 随 ticker 重绘递减；Esc=rejected、Ctrl+C=cancelled、wire delegate 语义不变。OSC 7501 blocked program-status 仍作为终端集成后续项，不伪造。

- 面板与状态显示 parity（2026-12-19 用户裁「开始实现目标」，实现依据 PRD 19.2 条 88 / `crates/fr-tui/tests/panel_parity.rs` 冻结范围）：band-stack 固定为 Goal strip → tasks dock → subagent → jobs dock → composer；新增单行无边框 compact strip（Todo 折叠条、Job 运行条、Goal 条）与既有 plain 边框 dock。P-01 Todo：首个非空 `todo/write` 自动展开，`Ctrl+T` 在同一进程内记忆显式折叠并显示 `{marker} {current}  ·  {done}/{total} tasks  ·  ctrl+t expand` 折叠条；展开面板标题 ` tasks · done/total done[ · active in progress] `、最多 5 行、活动行优先、溢出 `… +N more tasks`；空清单不显示任何 todo 元素。P-02 Job：UI 线程不阻塞 require，由后台 `fr-tui:aux-worker` 线程以 `LIFECYCLE_SUBSCRIBE`(1009)+`ROWS`(1010) 驱动列表（≤200ms 轮询）、`jobs LIST` 基线、`FOLLOW_OPEN`(1011)+`FOLLOW_POLL`(1012) 每 100ms 跟随输出、`KILL`(1005) 后刷新；模型同时 fold durable `job/registered`/`job/settled` 供回填与历史；列表排序 live 先按 start 升序、终态按 finished 降序；运行中自动 jobs strip、footer `jobs N`、`/jobs` 展开面板（无 sort 字段顺序、空态、stale 标记、k/x kill、所选行保持可见）、Enter 输出 overlay（5000 行帽、dropped 标记、follow/paused/live ended footer、搜索/复制保留）；settled 行 kill 只发 notice；kill 失败回滚乐观 stopping 状态；`Ctrl+B` 维持 readline 左移不改。P-03 `tool-jobs` notice 折为 2 行任务通知卡（`{marker} Task completed/failed/killed · kind "label" · duration · detail` + `ctrl+o expand · /jobs show id`），Ctrl+O/点击展开全文，不走 `Context · tool-jobs`。P-04 fold `working-directory/change` 更新 cwd、header 叶子/分支（非 git 清分支）、`/status`、`@` 补全/mention；切换/clear/fork 使用当前 cwd。P-05 Goal 条显示 phase/round/disarmed/objective，blocked 显示 message(code），complete 隐藏 strip 与 footer goal；`goal/activation-changed` 进程边更新 disarmed。P-06 不新增 Plan dock，冻结 `/plan show`/Ctrl+P overlay 标题与 footer。P-07 `/workflows` 本地命令打开 Workflows 列表/详情 modal，监听 `workflow/start|phase|log|agent-start|agent-end|end` 折 run 状态/phase/agent 计数/500 行 log/error，后台 workflow 仍由 jobs 面显示。P-08 footer `schedule N[ · next t]`（≤5m warn，past 不显示过时 next），监听 `schedule/changed` 与本地命令后后台刷新。P-09 footer `terminals N`，attach 边框标题 `Terminal · shell · title · short-id`（width≥50 附 `esc detach`），后台 pty-send 走 jobs。P-10 marker 经后台 SUMMARY 刷新 footer `changes N`（total>0）。P-11 fold `sandbox/mode`/`approval/policy`，footer 固定 `perm → (sandbox 仅偏离/未知预设时) → approval → preset → plan → goal → schedule → jobs → terminals → changes → ctx...`，`/status` 增 sandbox/approval 行（缺失 `(default)`）。P-12 保留 subagent card/Ctrl+R 基线且 jobs 面板覆盖后台 subagent job 行。全局：`ColorMode::None` 保留图标/文案；tight(<8) 隐藏新 strip/dock 但 footer 计数兜底；8..11 正文最多 2 行、超预算按 goal→todo→job 隐藏自动 strip；width<24 退化为图标/计数单行；所有截断保留 `…` 不 panic。

- TUI 启动期单行状态（2026-12-27 用户裁决 P3，PRD 19.2 条 56）：boot 超过 1.5 s 宽限后，宿主 MUST 经 TUI 早接管保留的原始终端描述符**原位刷新一行**状态（`\r` + 整行擦除 + 文本，按终端列宽截断加 `…`——列宽按保守显示列计，非 ASCII 字符（`·`/`…`）计 2 列，CJK 终端亦不折行——绝不逐行追加、绝不换行）：`fr: starting (<s>s) · waiting for <必需行 状态>… · N plugin(s) still starting (至多 3 个名字)`，停泊的非必需行（PRD 6.3）不上行；文本未变不重写；join 结束（成功或致命）或 boot 被 Ctrl+C 取消时擦除该行恰好一次，快速启动零字节输出。fd 2 仍重定向到 tui-*.log，插件诊断与状态行互不交错；状态面构建失败（描述符克隆失败）与终端写失败各在 fd 2 点名一次，失败的写不被当作已显示。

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
- crates/fr-changes/**（P2 `/changes`：webApi grant 改为可选探针，TUI 挂载 workspace-changes 行）
- crates/fr-mcp-resources/**（P2 `/mcp`：新增只读 LIST_SERVERS 选择子）
- crates/fr-plugin-inventory/**（P2 `/plugins` 的只读服务面；仅消费现有 LIST，无代码改动时仍允许边界）
- crates/fr-settings/**（P2 `/config` 的只读服务面；仅消费现有 LIST_NAMESPACES）
- doc/prd.md（18.2 P2 管理面与 19.2 条 58/88 登记）
- PRD 19.2 条 54/88（TUI/Web 能力对齐审计结论与回执）
- doc/catalog/config-catalog.md（tui bundle 行增量的生成物）
- crates/fr/tests/**（TUI 真实装配 e2e 与 boot 事实测试）
- scripts/**（tmux capture-pane 实机脚本；M2 验收 4 与 P2 探点）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 启动状态原位刷新且收尾擦除
  Test:
    Package: fr
    Filter: the_line_refreshes_in_place_and_clears_at_finish
  层级: unit
  替身: 共享缓冲 sink（逐字节断言）
  假设 boot 已超宽限，快照含 Loading 的 agent-loop、Pending 的 tui-entry、两个 Loading 与一个 Pending 的非必需行
  当 投递未变快照、再投递变化快照、再 finish 两次时
  那么 首行逐字 `\r\x1b[2Kfr: starting (2s) · waiting for agent-loop Loading, tui-entry Pending · 2 plugins still starting (mcp-webmcp, lsp-stdio)`，未变不重写，变化以擦除序列前缀原位刷新且全程无换行，finish 擦除一次且幂等

Scenario: 快速启动零输出
  Test:
    Package: fr
    Filter: a_fast_boot_writes_nothing
  层级: unit
  替身: 共享缓冲 sink
  假设 boot 未超 1.5 s 宽限
  当 投递快照并 finish 时
  那么 终端零字节

Scenario: 长行按终端列宽截断
  Test:
    Package: fr
    Filter: a_long_line_truncates_to_the_terminal_width
  层级: unit
  替身: 共享缓冲 sink（40 列）
  假设 渲染文本超过列宽
  当 写出该行时
  那么 字符数不超过列宽且以 … 结尾（绝不折行）

Scenario: 宽字符终端不折行
  Test:
    Package: fr
    Filter: a_long_line_never_wraps_on_an_ambiguous_width_terminal
  层级: unit
  替身: 共享缓冲 sink（40 列）
  假设 行含 `·` 与 `…`（东亚宽字符歧义：CJK 终端各计 2 列）
  当 写出该行时
  那么 保守显示列宽（非 ASCII 计 2）不超过 40 且仍以 … 结尾

Scenario: 终端写失败不缓存且点名一次
  Test:
    Package: fr
    Filter: a_failed_write_is_not_cached_as_displayed_and_is_named_once
  层级: unit
  替身: 首次写返回 EIO 的 sink
  假设 首次写出失败
  当 再次投递同一快照并 finish 时
  那么 失败被点名一次，同文本不被视为未变而重写落地，finish 擦除落地的那一行

Scenario: finish 守卫 drop 时收尾一次
  Test:
    Package: fr
    Filter: the_finish_guard_finishes_once_on_drop_and_not_when_disarmed
  层级: unit
  替身: 计数型观察者
  假设 守卫分别以 armed 与 disarmed 状态 drop
  当 守卫 drop 时
  那么 armed 的 finish 一次，disarmed 的零次（收尾留给 join 的运行器）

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
  假设 统计项较多且工作空间已移至 header
  当 渲染 footer 时
  那么 统计项贪心打包占多行且 header 显示项目叶子名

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
  Test: pageup_pagedown_page_by_viewport
  当 按 PageUp/PageDown 或滚动滚轮时
  那么 时间线按 viewport 高度减 4 行重叠翻页，滚轮滚动 1 行，Ctrl+Home/End 跳顶/底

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
  Test: ctrl_enter_inserts_a_newline_and_alt_enter_queues_follow_up_while_running
  假设 TUI 运行中
  当 按下 Ctrl+Enter
  那么 插入换行（与 Shift+Enter/Ctrl+J 同义）

Scenario: 键位 Alt+Enter
  Test: ctrl_enter_inserts_a_newline_and_alt_enter_queues_follow_up_while_running
  假设 TUI 分别在 idle 与 running
  当 按下 Alt+Enter
  那么 running 返回 FollowUp 动作、idle 等同 Enter 的 Submit 动作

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
  Test: pageup_pagedown_page_by_viewport
  假设 TUI 运行中
  当 按下 PageUp
  那么 行为与 PRD 18.2 键位表一致且有 TestBackend 断言

Scenario: 键位 PageDown
  Test: pageup_pagedown_page_by_viewport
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
  那么 通过 TUI 预检（subagent-origin/missing-cwd/cwd-mismatch/live/not-found 五拒；preset 拒绝面已按 2026-11-29 裁决删除；seeded fork 可采纳）后采纳；被拒时不进 raw mode 且 stderr 输出对应文案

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
  那么 idle 发 agent.followup、running 发 agent.steer；队列区按 Steering/Follow-up 逐项预览并在 admission/discard 后消减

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
  Test: tmux_smoke_covers_each_preset_tool_set
  假设 mock SSE 模型与 tmux 环境，五入口 bundle 携带 fr-agent-preset 注册表行
  当 运行 scripts/e2e/tui-preset-tools-smoke.sh
  那么 capture-pane 断言新会话 footer 携带 `preset standard`、裸 `/preset` 列出名册并标当前、`/preset <id>` 后 footer 切到该 preset 且其声明的工具集在真实 turn 上生效（模型请求体只携该 preset 的工具）、`/preset standard` 复原；全程 stdout 零字节且干净退出（boot 解析默认 preset → 驱动挂载 → footer 折入 → select 写链 → 重渲染的全链）；脚本不设 FR_HOME（走 OS-home 回退的真实用户路径）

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

Scenario: 裸 /preset 打开名册选择器并选中当前 preset
  Test: bare_preset_opens_the_roster_picker_on_the_current_row
  假设 名册服务答出 standard/ptc，当前会话投影为 ptc
  当 输入裸 /preset
  那么 Model.picker 为 Preset 选择器（kind=Preset），行携带 id/name，当前 preset 行带 current 标记并被选中，Enter 确认值为当前 id；拒绝或缺失名册只发 notice，不打开空选择器

Scenario: 未设 FR_HOME 的激活仍解析到四份 preset 声明
  Test: shell_state_new_resolves_the_registry_without_fr_home
  假设 进程未设 FR_HOME（普通 fr tui，会话落 OS home 的 ~/.fly-rafter）
  当 fr-agent-preset 激活（ShellState::new）
  那么 注册表经 fr_config::resolve_home 链加载到 standard/chat/ptc/minimal/cordis 五份声明，resolve 默认答 standard（而非空注册表 available:[]）；另 unset/blank FR_HOME 一律折到 OS home 的 ~/.fly-rafter（the_home_resolution_folds_unset_fr_home_to_the_os_home）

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

Scenario: header 工作空间只显示项目文件夹名
  Test: footer_shows_only_the_project_folder_name
  假设 会话 cwd 为 /home/me/projects/fly-rafter/（或根 /）
  当 渲染界面时
  那么 header 工作空间只显示 fly-rafter（根显示 /），完整路径不出现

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
  假设 SESSION_READ / PERSISTED_COLD_READ require 失败（传输错误、非存活以外的解码/分页拒绝）
  当 fr tui --session-id 启动时
  那么 ui_loop 以 Err 返回：stderr 输出错误行、tui/exit code 1，不进入事件循环

Scenario: 回填按分页读完长会话
  Test:
    Package: fr-tui
    Filter: backfill_pages_a_long_live_log
  假设 当前 live 会话日志超过单页宽度，SESSION_READ 首个 probe 只回 header 与 total，随后按 from/to 分页返回事件
  当 boot 回填读取该会话时
  那么 首次请求携带 includeEvents=false/includeSurface=false 探 total，后续请求携带 from/to 分页并将其事件全部重放；不因单回复超限中止启动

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

Scenario: header 有 title 显示会话身份
  Test:
    Package: fr-tui
    Filter: header_shows_the_title_when_present
  假设 session-title GET 返回含 title 的快照且 model 带 git_branch
  当 渲染 header 时
  那么 品牌后显示工作空间（分支）与该 title，不显示 opaque session id 或状态徽标

Scenario: header 无 title 回退首条 user prompt
  Test:
    Package: fr-tui
    Filter: header_falls_back_to_the_first_prompt_without_a_title
  假设 会话没有 title 且首条 user prompt 为 Fix the header display
  当 渲染 header 时
  那么 品牌与工作空间后显示首条 prompt 摘要，不显示 session id

Scenario: header 启动无对话时只显示工作空间不重复身份
  Test:
    Package: fr-tui
    Filter: header_shows_workspace_without_identity_before_conversation
  假设 会话没有 title 且时间线为空
  当 渲染 header 时
  那么 品牌后只显示一次工作空间 label，不再以项目 label 回退身份，不显示 session id

Scenario: live session/title 事件即时更新 header
  Test:
    Package: fr-tui
    Filter: live_session_title_event_updates_the_header
  假设 会话已提交首条 user prompt 且尚未有 title
  当 收到 session/title 事件 title=Header fix
  那么 Model.title 更新且 header 改为显示 Header fix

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
  那么 显示 `10 t/s` 且显示 `hit 90.0%`

Scenario: footer 运行中展示实时 token 速率
  Test:
    Package: fr-tui
    Filter: footer_shows_the_live_token_rate_while_running
  假设 一轮 turn 已开始且流内 usage 累计 100 output tokens
  当 turn 运行至 2.5 秒时渲染 footer
  那么 显示按 turn 耗时实时计算的 `40 t/s`

Scenario: ctx 百分比只对照路由声明窗口
  Test:
    Package: fr-tui
    Filter: footer_hides_context_percent_without_a_declared_window
  假设 会话已产生 usage（ctx_used>0）但路由未声明 context window
  当 渲染 footer 时
  那么 ctx 段隐藏（禁用任何编造的默认窗口值）

Scenario: 默认模型仍显示 provider 与 ctx 段
  Test:
    Package: fr-tui
    Filter: footer_shows_the_default_model_provider_and_context
  假设 当前 provider/model 为默认 route，effort=high 且 ctx 有已声明窗口
  当 渲染 footer 时
  那么 显示 ctx 段和 provider·model·effort；切换到其他 model 后仍显示 ctx 与 provider·model·effort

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

Scenario: 裸 /model 打开可过滤模型选择器并标当前路由
  Test: model_picker_offers_every_route_and_selects_the_current_one
  假设 llm LIST_PROVIDERS 答 deepseek-official，LIST_MODELS 答 flash/pro，当前路由为 deepseek-official/deepseek-flash
  当 输入裸 /model
  那么 picker 行覆盖每个 provider/model（当前行带 current 并被选中），键入 “pro” 只留匹配行，Enter 确认的 payload 为 deepseek-official/deepseek-pro——操作者不需要拼写完整 route；未读出的 provider 以 disabled 行点名原因而不是静默缺失

Scenario: /model <route> 切换当前模型路由
  Test: select_model_applies_the_live_options_and_durable_pick
  假设 agent SET_OPTIONS 接受新 route，llm RESOLVE_MODEL_INFO 答 contextWindow
  当 输入 /model deepseek-official/deepseek-pro max
  那么 SET_OPTIONS 载荷携 provider/model/reasoningEffort，Model 的 provider/model/effort 与 ctx_window 更新，`model/selection` best-effort 追加；运行中提示下一 turn 生效

Scenario: /model <route> 不带 effort 时 footer 跟随 pick 而非残留旧 effort
  Test: select_model_without_an_effort_drops_the_previous_effort
  假设 此前 pick 过 effort max，用户 /model 切到另一模型且不带 effort
  当 select_model 应用 SET_OPTIONS 后解析新路由声明
  那么 Model.reasoning_effort 变为新路由的声明默认 effort（路由无声明则为 None、footer 隐藏 effort 段），notice 不再显示旧的 max——与 agent 侧「不带 effort 的 pick 即 provider 默认」（dsh pick 规则）一致，footer/边框颜色不与实际请求的 effort 撕裂

Scenario: /status 输出只读诊断摘要
  Test: status_notice_reports_the_authoritative_status_and_usage
  假设 会话有 title/route/usage/context/plan/goal，agent STATUS 答 idle
  当 输入 /status
  那么 notice 含 session/title/directory/route/permission/agent preset/status/turn/queue/tokens/context/plan/goal/subagents；contextBreakdown 可读时增 ctx split（system/tools/messages），且不触发模型请求

Scenario: 裸 /resume 打开可过滤会话选择器
  Test: resume_picker_filters_subagents_and_titles_cold_rows_from_the_cache
  假设 存储列表含当前会话、seeded fork、subagent 子会话与另一 cwd 的会话
  当 输入裸 /resume
  那么 picker 按 createdAt 降序且在默认 Current Folder 范围只含当前 cwd、非 subagent 且非 live/当前会话的可采纳行，行 label=标题、detail=相对时间 · id8 · [fork]；cold 行标题读 projection-cache，cache miss 只留无标题行；键入 id 前缀或标题片段可过滤，Enter 交回完整 session id

Scenario: /resume <id> 切换并处置旧会话
  Test: switch_session_replays_the_target_before_disposing_the_current_one
  假设 目标会话可读且非 live，当前 turn 空闲
  当 输入 /resume <id>
  那么 先读目标日志并重放，再 RESUME（携当前 provider/model/effort）并 dispose 旧会话；失败（busy/日志坏/route 拒）保留当前会话与时间线

Scenario: /resume 选择器 Ctrl+V 预览候选会话
  Test: session_preview_renders_the_selected_session_tail
  假设 /resume 选择器已选中一行，session-persistence 分页读答该会话事件且 session-title 答标题
  当 按 Ctrl+V
  那么 host 打开只读预览 overlay（标题 `Session · <title>`，末 80 行 user/assistant 文本），picker 保持打开；Esc 关预览回到同一选择器，不切换当前会话

Scenario: 裸 /fork 打开 checkpoint 选择器
  Test: fork_picker_offers_the_end_and_each_user_prompt
  假设 当前会话有两个真实 user prompt（seq 1/3）
  当 输入裸 /fork
  那么 picker 首行 `Fork at the end`（选中，保持旧裸 /fork 行为），其余为最新在前的 user prompt 行（value=durable seq）；Enter 在 end 行等价于旧行为，选中 prompt 行则以该 seq 为 boundary；`/fork <seq>` 显式形式不变

Scenario: 选择器用键入过滤与 Enter 确认，无需输入 id
  Test: a_picker_filters_and_confirms_without_typing_an_id
  假设 /resume 选择器已打开且含两行会话
  当 键入标题片段 “docs” 后按 Enter
  那么 只保留匹配行，返回 PickerConfirm {kind:Resume, value:<完整 session id>}，覆盖层随即关闭——操作者从未输入 UUID

Scenario: Esc 取消选择器且保留草稿
  Test: esc_cancels_the_picker_and_keeps_the_draft
  假设 选择器已打开且输入行仍有一份草稿
  当 按 Esc
  那么 选择器关闭、草稿与光标原样保留，不触发任何 host 动作

Scenario: 选择器覆盖层渲染标题、行、过滤行与按键提示
  Test: the_picker_overlay_renders_rows_filter_and_hint
  假设 选择器含标题、两行会话与当前标记
  当 draw 渲染 80x24 帧时
  那么 帧内含选择器标题、label + detail（当前行带 *）、过滤行占位与 “enter confirm” 提示；键入 “docs” 后未匹配行消失且过滤行显示 “1 of 2” 匹配计数；2x2 退化帧不 panic

Scenario: /model 选中声明 efforts 的模型后进入第二级 effort 选择器
  Test: effort_picker_offers_declared_efforts_with_the_default_current
  假设 llm RESOLVE_MODEL_INFO 答 reasoning.efforts=[high,max] 与 defaultEffort=high
  当 在模型选择器确认一个 model 行
  那么 host 打开 Effort 选择器（target=provider/model，default 行标 current），确认后 SET_OPTIONS 载荷携该 effort；Esc 取消则模型不切换

Scenario: /schedule 无 id 的 delete/history 打开提醒选择器
  Test: schedule_picker_offers_titles_instead_of_ids
  假设 schedule LIST 答两条 active reminders
  当 输入 /schedule delete 或 /schedule history（不带 id）
  那么 打开 kind 对应的选择器，行 label=title、detail=kind · scheduledAt · id；确认值回服务调用，操作者不需要复制 reminder id

Scenario: /queue 无位置的 drop/steer 打开队列选择器
  Test: queue_picker_carries_the_message_id_and_position
  假设 预览队列有两行
  当 输入 /queue drop 或 /queue steer（不带位置）
  那么 打开 kind 对应的选择器，行 detail 带 #位置 与 message id；确认回 durable id（host 再解析当前位置），队列变化时不会误删别的行

Scenario: /queue edit 取回完整文本到编辑器
  Test: queue_edit_restores_full_text_in_front_of_the_draft
  假设 预览队列有一项含多行文本且编辑器已有草稿
  当 调用 QueueEdit 取回该项
  那么 完整文本以空行连接置于当前草稿之前、caret 置末尾并清空该队列行；缺失或 claimed 项拒绝且不改草稿

Scenario: 裸 /attach 打开文件浏览器并把选中文件写入草稿
  Test: attach_picker_uses_the_attach_kind_and_title
  假设 fs LIST_DIR 答目录项与文件项
  当 输入裸 /attach
  那么 打开 kind=Attach 的浏览器（标题 `Attach a file · <dir>`），目录行重进、文件行把 `@path` 提及写入草稿；有参 `/attach <path>` 仍直接写入

Scenario: 裸 /files 打开可导航文件浏览器
  Test: files_picker_browses_directories_and_opens_a_file_preview
  假设 fs RESOLVE/LIST_DIR 答目录项与文件项
  当 输入裸 /files，随后确认目录行与文件行
  那么 目录行重开选择器到该目录（含 ../ 父目录行），文件行打开只读预览；超过 500 条时追加 disabled 截断说明；条目按真实 `FsDirEntry` 形解析（`name` + `target.display_path` + `kind=Directory|File`），in-band `{error}` 上报为失败 notice 而不是渲染为空目录

Scenario: /new 是 /clear 的本地别名
  Test: session_commands_are_local_effects
  假设 输入 /new
  当 本地 settle 时
  那么 返回 Clear 效果并消费输入行，绝不进入 commands 服务

Scenario: /rename <title> 重命名会话
  Test: rename_updates_the_header_title
  假设 session-title RENAME 接受标题
  当 输入 /rename New title
  那么 RENAME 载荷为 {id,title}，Model.title 与 header 身份更新；无参只报当前标题

Scenario: /fork 建立 seeded 子会话并切换
  Test: fork_creates_a_seeded_child_and_switches_to_it
  假设 SESSION_FORK_SEED 答 seed/inheritedEventCount/cwd/agentPreset
  当 输入 /fork 7
  那么 生成新 session id，CREATE 载荷携 seed/inheritedEventCount/meta.parentSession/isSeeded 与当前 route，视图切到子会话并 dispose 旧会话

Scenario: 裸 /fork 打开 checkpoint 选择器
  Test: fork_picker_offers_the_end_and_each_user_prompt
  假设 当前会话有两个真实 user prompt（seq 1/3）
  当 输入裸 /fork
  那么 picker 首行 `Fork at the end`（选中，保持旧裸 /fork 行为），其余为最新在前的 user prompt 行（value=durable seq）；Enter 在 end 行等价于旧行为，选中 prompt 行则以该 seq 为 boundary；`/fork <seq>` 显式形式不变

Scenario: 采纳预检允许 seeded fork、拒绝 subagent
  Test: adopt_session_preflight_rejections
  假设 持久会话 header 分别带 parentSession+isSeeded 与 origin=subagent
  当 --session-id 预检
  那么 seeded fork 通过并 RESUME；subagent origin 拒绝且 stderr 说 subagent session 不能直接驱动

Scenario: TUI 挂载 schedule 后 /schedule 管理提醒
  Test: schedule_notice_lists_and_deletes_reminders
  假设 tui bundle 已挂 fr-schedule，schedule LIST/CATALOG/DELETE 答记录
  当 输入 /schedule、/schedule catalog、/schedule delete <id>
  那么 四个 schedule_* 工具不再回 internal_error；列表/目录/删除结果按 id/title/kind/scheduledAt 渲染，未知子命令给 Usage

Scenario: /queue 按位置删除、取回或 steer 排队消息
  Test: queue_notice_drops_restores_and_steers_by_position
  假设 预览队列有两项且 agent INBOX_MUTATE 接受
  当 输入 /queue edit 1、/queue edit 1 lossy 与 /queue steer 1
  那么 edit 取回完整文本到草稿前并移除队列行（action.kind=remove），带替换文本被拒绝且不改草稿，steer 标 claimed；MUTATE 的 itemId 为对应 message id

Scenario: @图片提及进入 image 内容块
  Test: image_mentions_and_session_references_enter_the_user_content
  假设 提示含 @pic.png，attachments SAVE_IMAGE 接受
  当 提交该提示时
  那么 user/message 的 content 含 {type:"image", attachment}，时间线占位显示 name 与 WxH；图片准入拒绝时回退 verbatim file 块

Scenario: @session 引用注入有界上下文
  Test: image_mentions_and_session_references_enter_the_user_content
  假设 提示含 @session:<id>，session-persistence 分页读答 header/events
  当 提交该提示时
  那么 content 追加一个 `<session_reference id cwd>` 文本块，只含末尾至多 12 条 message 文本（单条 400 字符、总 4000 字节），不注入整份日志

Scenario: /pin 与 /archive 走 workspace 注册表
  Test: pin_and_archive_call_the_workspace_registry
  假设 tui bundle 已挂 fr-workspace
  当 输入 /pin、/unpin、/archive、/unarchive
  那么 分别调用 workspace PIN/UNPIN/ARCHIVE/UNARCHIVE 且载荷携当前 sessionId；服务拒绝时 notice 点名失败

Scenario: Shift+Tab 的权限循环读取 catalog
  Test: permission_catalog_values_drive_the_shift_tab_cycle
  假设 permission-presets CATALOG 答 [custom, read-only]
  当 当前 preset 为 custom 并按 Shift+Tab
  那么 下一档为 read-only（按 catalog 声明序），COMMAND 载荷携 read-only；catalog 缺席时回退内置三档

Scenario: footer 呈现 plan 与 goal 状态
  Test: footer_shows_plan_and_goal_state
  假设 plan_active 为真且回填折出 goal phase=active
  当 渲染 footer 时
  那么 footer 出现 `plan on` 与 `goal active` 两段

Scenario: /plan show 打开最近提交的计划
  Test: the_latest_submitted_plan_wins_and_malformed_cards_are_ignored
  假设 时间线含多张 exit_plan_mode 工具卡，最后一张带一级标题与完整 plan Markdown
  当 输入 /plan show
  那么 打开全屏只读 overlay，标题取一级标题、正文为完整 Markdown；畸形/无标题的更新卡被忽略，仍显示最后一张有效计划；无计划时 notice 说明

Scenario: plan-review 问题内 Ctrl+P 打开完整计划
  Test: a_plan_review_question_opens_and_scrolls_the_full_plan_overlay
  假设 plan-review 问题打开且 detail 携完整 plan Markdown
  当 按 Ctrl+P
  那么 打开同一 plan overlay，标题取问题 header；↑/↓ 滚动；Esc 关闭后问题 modal 仍在

Scenario: plan overlay 渲染 Markdown 且退化帧不 panic
  Test: plan_overlay_renders_markdown_and_scrolls
  假设 模型有 plan_preview
  当 以正常与 1x1 尺寸渲染
  那么 标题、正文与滚动提示可见，退化帧不 unwind

Scenario: Ctrl+R 子代理面板的打开/中断/发消息
  Test: the_subagent_panel_opens_interrupts_and_composes_messages
  假设 面板有两行子代理
  当 ↑/↓ 选择、Enter、i、p 后键入并 Enter
  那么 Enter 返回 SubagentOpen(target)，i 返回 SubagentInterrupt(target)，p 打开 composer，Enter 返回 SubagentSend{target,text}，Esc 关闭面板

Scenario: 子代理只读预览滚动且不切父会话
  Test: a_child_preview_closes_and_scrolls_without_changing_the_session
  假设 子代理预览打开且行数超过视口
  当 ↓/PageDown 后 Esc
  那么 scroll 增加、Esc 关闭，model.session_id 保持不变

Scenario: 子代理动作走真实服务面
  Test: subagent_actions_open_preview_interrupt_and_send
  假设 session-persistence 分页读答子会话消息（不经 session-query）、subagents 服务接受
  当 打开预览、中断并发送消息
  那么 INTERRUPT 载荷携 targetSessionId 与 user/parentSessionId authority；SEND 载荷携 sender/targetId/TextBlock；预览保留 user/assistant 消息并可由预览渲染

Scenario: 子代理预览与消息编辑器渲染
  Test: subagent_preview_and_message_overlays_render
  假设 subagent_preview/subagent_prompt 存在
  当 渲染正常与退化帧
  那么 标题、消息行、编辑器文本与提示可见且不 panic

Scenario: /jobs 列出、预览并 kill 后台任务
  Test: the_jobs_command_lists_previews_and_kills
  假设 jobs LIST 答 bash-1 running、READ_AT 答 chunks、KILL 答 requested
  当 输入 /jobs、/jobs show bash-1、/jobs kill bash-1
  那么 面板填充并打开；输出 overlay 拼接 chunks；KILL 载荷携 id/caller/reason 并刷新列表

Scenario: /jobs 移除并清理终态任务
  Test: the_jobs_command_removes_and_clears_settled_jobs
  假设 jobs 面板有两条终态任务，REMOVE 成功、LIST 回复为空
  当 输入 /jobs remove bash-1 与 /jobs clear
  那么 分别调用 jobs REMOVE（携 id/caller）并清空面板；clear 移除全部终态行

Scenario: jobs 面板的 Enter、k 与 d 键
  Test: the_jobs_panel_opens_output_and_kills_without_the_input_line
  假设 面板有两行且选中第二行
  当 Enter、k、d、Esc，再打开 output 并 PageDown/Esc
  那么 Enter 返回 JobShow(bash-2)、k 返回 JobKill(bash-2)、d 返回 JobRemove(bash-2)、Esc 关面板；output scroll 增加后 Esc 关闭

Scenario: jobs 面板与输出 overlay 渲染
  Test: the_jobs_panel_and_output_preview_render
  假设 jobs 两行、job_output 有内容
  当 渲染正常与 1x1 帧
  那么 面板标题/选中行/提示与输出标题/内容可见，退化帧不 panic

Scenario: /files 列目录并预览文本
  Test: the_files_command_lists_and_previews_text
  假设 fs RESOLVE/LIST_DIR/READ_TEXT 答目录条目与文本
  当 输入 /files、/files read src/main.rs
  那么 notice 列出 d//f 行；read 打开 overlay，路径与文本行正确，RESOLVE 载荷携 path/cwd

Scenario: 文件预览滚动与关闭
  Test: a_file_preview_scrolls_and_closes
  假设 file_preview 有 30 行
  当 PageDown 后 Esc
  那么 scroll 增加 10，Esc 关闭

Scenario: 文件预览渲染与退化帧
  Test: the_file_preview_renders_text_and_clips_degenerate_frames
  假设 file_preview 有文本
  当 渲染正常与 1x1 帧
  那么 标题/正文/提示可见且不 panic

Scenario: turn 结束取消 pending 审批
  Test: turn_end_cancels_pending_approval
  假设 审批 reply lane 已 park
  当 当前 turn 的 turn/end 到达
  那么 审批 lane 收到 delegate、modal 清除

Scenario: turn 结束取消 pending 提问
  Test: turn_end_cancels_pending_question
  假设 提问 reply lane 已 park
  当 当前 turn 的 turn/end 到达
  那么 提问 lane 收到 delegate、modal 清除

Scenario: agent error 取消 pending 交互
  Test: agent_error_cancels_pending_interactions
  假设 审批/提问已 park
  当 当前会话收到 agent/error
  那么 两个 lane 都 fail-closed、deferred 清空

Scenario: 切会话取消 pending 交互
  Test: session_switch_cancels_pending_interactions
  假设 审批/提问已 park
  当 /clear 或 /resume 切换会话
  那么 旧会话 lane 收到 delegate，新会话不受影响

Scenario: ask lane 满时 fail-closed
  Test: a_full_ask_lane_answers_the_fail_closed_delegate
  假设 ask 通道容量已满
  当 answerer 端点收到审批/提问
  那么 立即回 delegate，不阻塞调用方线程

Scenario: /plugins 列出 profile 行
  Test: plugins_picker_lists_the_profile_rows
  假设 pluginInventory LIST 返回两行
  当 输入 /plugins
  那么 info overlay 显示 entryId/moduleName/enabled，空表与拒绝出点名 notice

Scenario: /mcp 列出当前会话 active server
  Test: mcp_lists_active_servers_for_the_session
  假设 mcp-resources LIST_SERVERS 返回两个 server
  当 输入 /mcp
  那么 overlay 显示两个名字；空表显示 no active servers；请求携当前 sessionId

Scenario: /config 列出 namespace 且不泄密
  Test: config_picker_renders_namespaces_without_secrets
  假设 settings LIST_NAMESPACES 返回含 secret 槽的 namespace
  当 输入 /config 并选择 namespace
  那么 overlay 显示 value/base/user/revision，secret 值不出现

Scenario: /key 掩码并写入 credential store
  Test: key_prompt_masks_the_secret_and_writes_the_store
  假设 credentials DESCRIBE/SET 可用
  当 输入 /key DEEPSEEK_API_KEY 并键入秘密
  那么 屏幕只显示掩码，SET 携 ref/value，提交后 buffer 清空

Scenario: /key unset 删除引用
  Test: key_unset_removes_the_reference
  假设 credentials UNSET 可用
  当 输入 /key unset DEEPSEEK_API_KEY
  那么 发 UNSET，notice 点名 ref

Scenario: /key 秘密不进历史
  Test: key_never_records_the_secret
  假设 masked prompt 已提交
  当 检查 history/notice/transcript
  那么 秘密字符串均不出现

Scenario: /changes 打开最近 turn 摘要
  Test: changes_summary_opens_the_latest_turn
  假设 会话已折叠 workspace/changes 事件且 SUMMARY 有文件
  当 输入 /changes
  那么 overlay 显示 total/added/deleted 与文件行

Scenario: /changes diff 查看选中文件
  Test: changes_diff_opens_the_selected_file
  假设 SUMMARY 列出两个文件
  当 选择索引 1
  那么 DIFF 携 seq/index=1，diff overlay 渲染该文件

Scenario: /changes 无记录提示
  Test: changes_without_a_marker_reports_no_changes
  假设 会话没有 workspace/changes 事件
  当 输入 /changes
  那么 notice 显示 No workspace changes recorded

Scenario: /terminal 列出 retained 会话
  Test: terminal_picker_lists_retained_sessions
  假设 terminals LIST 返回两个终端
  当 输入 /terminal
  那么 picker 显示 title/state/id，请求携 sessionId

Scenario: /terminal new 发送 create 文档
  Test: terminal_new_sends_the_create_document
  假设 SHELLS/CREATE 可用
  当 输入 /terminal new
  那么 CREATE 携 sessionId/cwd/id/cols/rows/shellPath，成功后 attach

Scenario: /terminal attach 折叠 snapshot
  Test: terminal_attach_folds_the_snapshot
  假设 ATTACH_OPEN 返回 snapshot screen
  当 确认终端行
  那么 TerminalView 保存 streamId 与 screen 行

Scenario: /terminal poll 追加输出与状态
  Test: terminal_poll_appends_output_and_updates_state
  假设 attach 流已打开
  当 轮询返回 output 与 state 帧
  那么 输出追加、writable/state/closed 更新

Scenario: /terminal 输入序列连续
  Test: terminal_input_sequence_is_contiguous
  假设 TerminalView 已 attach
  当 发送两次输入
  那么 deposit sequence 从 1 递增且无缺口

Scenario: /terminal overlay 独占按键与 Esc detach
  Test: terminal_overlay_owns_keys_and_esc_detaches
  假设 TerminalView 打开
  当 输入字符后按 Esc
  那么 字符作为 write deposit 发送，Esc 关闭 overlay 且不泄漏到编辑器

Scenario: 输入布局与光标共享折行规则
  Test: rows_and_caret_share_one_wrapping_rule
  假设 输入超过一行且宽度预留光标列
  当 按显示宽度折行并定位 caret
  那么 视觉行与 caret 坐标一致且不越出末列

Scenario: 硬换行与空行占行
  Test: hard_newlines_and_empty_lines_occupy_rows
  假设 输入包含硬换行与空行
  当 计算视觉行布局
  那么 每个逻辑行至少占一视觉行，caret 落在正确行/列

Scenario: 宽字符与组合字符按显示宽度折行
  Test: wide_and_combining_characters_wrap_by_display_width
  假设 输入含 CJK 宽字符与组合字符
  当 按显示宽度折行
  那么 宽字符与组合簇按显示列数折断，不拆分组合簇

Scenario: 视觉行目标列映射到字素边界
  Test: caret_for_row_lands_on_grapheme_boundaries
  假设 目标视觉行含宽字符或组合字符
  当 按目标显示列求 caret 字节偏移
  那么 caret 落在不超过目标列的最近字素边界

Scenario: 退化宽度不越界
  Test: degenerate_widths_stay_in_bounds
  假设 终端宽度为 0 或小于单个字符宽度
  当 布局与折行输入
  那么 仍产生合法行且 caret 列不越界

Scenario: 输入渲染行与光标位置一致
  Test: input_rows_and_caret_agree_with_the_rendered_buffer
  假设 输入包含折行
  当 绘制测试终端并读取光标位置
  那么 光标所在行与渲染出的视觉行内容一致

Scenario: 输入窗口跟随光标越过最大行数
  Test: the_input_window_follows_the_caret_past_max_rows
  假设 输入超过 MAX_INPUT_ROWS 且 caret 在末尾
  当 绘制输入区
  那么 可见窗口滚动到 caret 所在行；caret 回到首行时窗口回顶

Scenario: 覆盖层抑制主输入光标并聚焦自身输入
  Test: overlays_suppress_the_editor_caret_and_focus_their_own_input
  假设 打开只读覆盖层、secret prompt 或 picker
  当 绘制并查询焦点与光标位置
  那么 底层编辑器光标隐藏，覆盖层自己的输入获得光标位置

Scenario: question Other 编辑显示光标
  Test: question_other_editing_draws_its_caret
  假设 question 对话框处于 Other 编辑态
  当 绘制对话框
  那么 光标定位在 Other 文本末尾而不是底层输入

Scenario: 信息面板滚动可达折行尾部
  Test: info_panel_scroll_reaches_the_wrapped_tail
  假设 信息面板含超宽长行
  当 滚动到最大偏移并绘制
  那么 折行后的末尾内容可见

Scenario: 粘贴路由到焦点输入并规范化换行
  Test: paste_routes_to_the_focused_input_and_normalizes_newlines
  假设 subagent prompt、secret prompt 或 question Other 获得焦点
  当 粘贴含 CRLF/CR 的文本
  那么 文本写入焦点输入且换行规范化为 LF；只读覆盖层不污染底层编辑器

Scenario: Shift+Enter 插入换行
  Test: shift_enter_inserts_a_newline_instead_of_submitting
  假设 主输入框有文本
  当 按 Shift+Enter
  那么 插入换行而不是提交

Scenario: 视觉行上下移动保持粘性列
  Test: vertical_moves_track_visual_rows_with_a_sticky_column
  假设 折行输入跨越多个视觉行
  当 按 Down/Up 穿越短行
  那么 caret 按粘性显示列移动，越过短行截断后下一行恢复原列

Scenario: 上下方向仅视觉边界切历史
  Test: up_and_down_only_switch_history_at_the_visual_edges
  假设 输入有多视觉行且有历史
  当 在中间视觉行按上下，再在首行向上
  那么 中间行只移动 caret，首行才切换历史

Scenario: Home End 使用视觉行
  Test: home_and_end_use_the_visual_row
  假设 输入在宽度处自动折行
  当 按 Home/End 与 Ctrl+A/E
  那么 caret 定位到当前视觉行首尾；Ctrl+Home/End 定位文档首尾

Scenario: 左右与删除按字素边界
  Test: left_right_and_delete_use_grapheme_boundaries
  假设 输入含组合音标与国旗 emoji
  当 移动 caret 与 Backspace/Delete
  那么 以字素簇为单位移动和删除，不拆散簇

Scenario: 词移动 kill yank 与 yank-pop
  Test: word_moves_kills_yank_and_yank_pop
  假设 输入含多个词
  当 按词移动、Ctrl+W kill、Ctrl+Y yank、Alt+Y yank-pop
  那么 词边界正确，kill ring 累计并按轮换顺序替换 yank 文本

Scenario: 撤销按词合并与重做
  Test: undo_coalesces_words_and_redo_restores_them
  假设 连续输入词、空白与删除
  当 按 Ctrl+- 撤销、Ctrl+Shift+Z 重做
  那么 连续词字符合并为一个撤销单元，删除可撤销，重做恢复

Scenario: Ctrl+] 字符跳转
  Test: ctrl_plus_bracket_jumps_to_the_typed_character
  假设 主输入框有重复字符
  当 按 Ctrl+] 后再按目标字符
  那么 caret 跳到下一个匹配字符，支持 Ctrl+Alt+] 向后跳

Scenario: secret prompt 光标编辑与提交清理
  Test: secret_prompt_edits_at_its_caret_and_clears_on_submit
  假设 secret prompt 有值
  当 在 caret 处插入、删除、移到首尾后提交
  那么 编辑按 caret 生效，提交后清空 prompt 与 caret 状态

Scenario: subagent prompt 光标编辑与多行输入
  Test: subagent_prompt_edits_at_its_caret_with_multiline_input
  假设 subagent message 编辑器有值
  当 按 Home/End/Shift+Enter/Delete 后按 Enter
  那么 多行编辑按 caret 生效，Enter 发送当前文本

Scenario: approval PageUp/PageDown 滚动命令预览
  Test: approval_page_keys_scroll_the_command_preview
  假设 审批卡命令超过可见高度
  当 按 PageUp 再按 PageDown
  那么 滚动偏移增减且不会下溢到负值

Scenario: 滚轮按指针命中覆盖层
  Test: mouse_wheel_scrolls_the_overlay_under_the_pointer
  假设 info panel 或 picker 打开
  当 在覆盖层内或外滚动滚轮
  那么 指针在覆盖层内滚动其内容/选中项，在外不误动 picker 或隐藏时间线

Scenario: 点击 picker 行经键路由确认
  Test: clicking_a_picker_row_confirms_through_the_key_router
  假设 picker 列出多行
  当 点击第二行
  那么 选中行更新并经合成 Enter 返回 PickerConfirm 且关闭选择器

Scenario: 点击 question 选项激活
  Test: clicking_a_question_option_activates_it
  假设 question 对话框含选项
  当 点击第二个选项
  那么 选项被选中并提交答案批

Scenario: 点击 approval 选项作答
  Test: clicking_an_approval_option_answers_it
  假设 审批卡含三个选项
  当 点击 No 行
  那么 选中 No 并返回 Rejected 审批动作

Scenario: 点击输入放置光标
  Test: clicking_the_input_places_the_caret
  假设 主输入框含文本
  当 点击输入区某列
  那么 caret 移动到该显示位置的最近字素边界

Scenario: question 滚动到长 detail 且翻页键移动
  Test: question_scroll_reaches_long_detail_and_page_keys_move_it
  假设 question detail 超过一屏
  当 连续按 PageDown
  那么 滚动偏移增加并最终显示 detail 末尾

Scenario: 短终端 approval 保留选项可见
  Test: short_approval_keeps_its_options_visible
  假设 终端高度 12 行且审批命令很长
  当 绘制审批卡
  那么 选项行仍可见且不被命令内容挤出

Scenario: 帮助覆盖层模态吞编辑键
  Test: help_overlay_swallows_editing_keys_until_closed
  假设 帮助覆盖层打开
  当 按普通字符键再按 Esc
  那么 普通字符不进入输入框，Esc 关闭帮助

Scenario: approval 滚动到命令头并标注尾部
  Test: approval_scroll_reaches_the_command_head_and_labels_the_tail
  假设 审批命令超长且已显示尾部
  当 按多次 PageUp 后重绘
  那么 命令头可见并显示省略标注，选项保持可见

Scenario: 上滚活动行显示跟随提示
  Test: scrolled_up_activity_row_shows_the_follow_hint
  假设 时间线内容超过视口，用户向上滚动暂停跟随
  当 绘制活动行
  那么 活动行显示 scrolled up 与回到底部提示


Scenario: CJK 安全截断与窄 header/footer
  Test: cjk_safe_truncation_and_narrow_header_footer_stay_in_bounds
  假设 终端较窄且标题/model 含 CJK 长文本
  当 绘制 header/footer 并计算各行显示宽度
  那么 截断按显示列宽产生省略号，header/footer 行不越界，ctx≥90% 使用 error 色
Scenario: 窄停靠面板与子代理卡片按显示宽度裁剪
  Test: narrow_docked_panels_and_delegation_card_clip_by_display_width
  假设 任务面板或子代理卡片含 CJK 长文本
  当 在窄终端绘制
  那么 行内容按内框显示宽度截断且不溢出

Scenario: 同步输出包围帧更新
  Test: frame_update_is_bracketed_by_the_sync_markers
  假设 终端支持 CSI 2026 同步输出
  当 绘制一帧
  那么 帧操作被 ?2026h/?2026l 包围且出错也写出结束标记

Scenario: 大段粘贴折叠为原子标记并在提交展开
  Test: large_paste_folds_into_an_atomic_marker_and_expands_on_submit
  假设 粘贴超过 10 行或 1000 字符
  当 在主输入框粘贴并提交
  那么 输入框只显示原子标记且在提交时展开为原文；短粘贴保持内联

Scenario: 粘贴标记原子移动删除与撤销恢复
  Test: paste_marker_moves_and_deletes_as_one_atom
  假设 主输入框含粘贴标记
  当 左右移动并删除该标记后撤销
  那么 光标整段跳过标记，删除整段移除，撤销恢复标记与粘贴注册表

Scenario: 粘贴标记按完整单元折行与点击吸附
  Test: paste_markers_stay_atomic_when_they_fit_and_snap_clicks
  假设 输入含可容纳的粘贴标记
  当 布局折行并点击标记内部
  那么 标记在可容纳时保持单行，点击吸附到标记起点；窄行可视觉拆分

Scenario: picker 过滤行按光标编辑并接受粘贴
  Test: picker_filter_edits_at_the_caret_and_accepts_paste
  假设 picker 过滤行已有文本
  当 移动光标、插入、删除并粘贴
  那么 过滤文本按光标编辑并即时重过滤，底层编辑器不变

Scenario: 窄 picker 过滤光标保持可见
  Test: picker_filter_caret_stays_visible_in_a_narrow_overlay
  假设 picker 过滤文本长于弹窗可用宽度
  当 在窄终端绘制覆盖层
  那么 过滤窗口横向滚动使光标与尾部文本保持可见

Scenario: 历史导航恢复草稿光标与粘贴状态
  Test: history_navigation_restores_draft_caret_and_paste_state
  假设 草稿含粘贴标记且光标在中间
  当 上翻历史再下翻回草稿
  那么 草稿文本、光标与粘贴注册表恢复；历史切换可撤销

Scenario: 预览覆盖层显示滚动范围与百分比
  Test: preview_overlays_show_scroll_range_and_percent
  假设 只读预览内容超过一屏
  当 在顶部与底部绘制覆盖层
  那么 页脚显示当前行范围、总数与 0%/100% 位置提示

Scenario: 终端覆盖层转发粘贴与按键且 Shift 滚动
  Test: terminal_overlay_forwards_paste_and_keys_while_shift_scrolls
  假设 可写终端 attach 覆盖层打开
  当 粘贴文本、按方向键/PageUp、Shift+Up 或 Ctrl 组合键
  那么 普通按键与粘贴发往 PTY，Shift+滚动键调整本地历史视图且不污染编辑器

Scenario: 终端输出默认跟随底部且回滚查看历史
  Test: terminal_output_follows_the_bottom_and_scroll_back_shows_history
  假设 终端输出超过一屏
  当 以默认偏移绘制再设置回滚偏移绘制
  那么 默认显示最新输出，回滚后显示更早历史行

Scenario: 普通路径 token 识别与排除 slash 命令
  Test: path_tokens_cover_dot_tilde_and_plain_slash_paths
  假设 主输入框含 ./、../、~/ 或命令后的路径参数
  当 在光标处提取补全 token
  那么 返回路径 token 及替换范围；首 token 的 slash 命令与普通词不触发

Scenario: 普通路径补全列出点相对目录
  Test: path_completion_lists_dot_relative_directories
  假设 工作区含 ./src/ 与文件
  当 对 ./ 与 ./src/ 构建补全候选
  那么 返回保留前缀的目录行（尾斜杠）与文件行

Scenario: 补全菜单翻页与普通路径应用
  Test: completion_pages_navigate_and_path_tokens_apply
  假设 补全菜单超过一页或输入为普通路径 token
  当 按 PageDown/PageUp 或 Tab 应用候选
  那么 选中项按 `autocomplete-max-visible`（默认 5，可在 3..=20 配置）翻页；目录保留尾斜杠，文件追加空格

Scenario: 补全覆盖层显示加载/空结果并截断长行
  Test: completion_overlay_shows_status_and_truncates_long_rows
  假设 补全查询等待结果、返回空结果或返回超宽候选
  当 绘制补全覆盖层
  那么 显示 searching/No matches. 状态与 `(selected/total)` 计数，长候选按宽度截断带省略号且不溢出

Scenario: 行中反斜杠续行
  Test: backslash_enter_continues_at_the_caret_in_the_middle_of_a_line
  假设 光标前一个字符是反斜杠且光标位于行中
  当 按 Enter
  那么 消耗反斜杠并在光标处插入换行

Scenario: 空输入占位符与 token 高亮
  Test: empty_input_shows_a_placeholder_and_highlights_tokens
  假设 输入为空或包含 / 命令与 @ mention
  当 绘制输入区
  那么 空输入显示占位提示，命令与 mention 使用区分样式

Scenario: footer 右对齐模型并显示 context 总量
  Test: footer_right_aligns_model_and_shows_context_totals
  假设 footer 宽度充足且有模型/context 信息
  当 生成页脚行
  那么 provider·model 右对齐在末行，ctx 段显示 `ctx N%` 且位于输入/输出 token 段左侧

Scenario: 状态（输入上边框）显示运行中工具与耗时
  Test: activity_row_names_the_running_tool_and_elapsed_time
  假设 有运行中的工具卡
  当 绘制界面
  那么 上边框状态显示 spinner + running 以及当前工具名与耗时

Scenario: 工具卡提取参数摘要并显示展开提示
  Test: tool_cards_summarize_arguments_and_show_expand_hints
  假设 tool 卡参数是 JSON 且结果有多行
  当 tool 卡收起或展开绘制
  那么 头部显示按工具提取的摘要而非原始 JSON；bash 收起保留末尾 5 行并提示 `(N earlier lines, ctrl+o to expand)`，展开显示 `$ command` 与全部输出

Scenario: edit diff 显示文件头、行号与词级高亮
  Test: edit_diff_shows_file_header_line_numbers_and_word_highlight
  假设 edit 卡有 path 与 old/new 文本
  当 渲染 diff 行
  那么 显示 file 头与新旧行号，改动词使用反色高亮

Scenario: 用户消息折行缩进与背景行
  Test: user_message_wraps_with_indented_background_rows
  假设 用户消息超过显示宽度
  当 绘制用户消息
  那么 消息走 markdown 渲染，首行以 `› ` 起、续行以两空格缩进、保留 user_bg 背景且每行不超过宽度

Scenario: 双击退出等待态显示提示
  Test: armed_exit_shows_a_second_ctrl_c_hint
  假设 空闲时已按一次 Ctrl+C 进入退出等待
  当 绘制活动行
  那么 显示 press Ctrl+C again to exit 提示

Scenario: 空闲 Ctrl+C/Esc 清草稿与空输入 Ctrl+D 退出
  Test: idle_ctrl_c_and_esc_clear_a_draft_and_ctrl_d_exits_when_empty
  假设 空闲且输入框有草稿或为空
  当 按 Ctrl+C、Esc 或空输入 Ctrl+D
  那么 非空草稿先被清空且不退出，空输入 Ctrl+C 进入双击退出窗口，空输入 Ctrl+D 直接退出

Scenario: secret prompt Ctrl+R 显隐与提交重置
  Test: secret_prompt_reveal_toggles_and_resets_on_submit
  假设 凭证输入覆盖层打开
  当 按 Ctrl+R 切换并提交
  那么 显隐状态切换，提交后重置为隐藏

Scenario: reasoning 隐藏提示与 secret 提示渲染
  Test: reasoning_hidden_hint_and_secret_prompt_reveal
  假设 reasoning 被隐藏或 secret prompt 打开
  当 绘制界面并切换 reveal
  那么 reasoning 内容不显示但活动行提示隐藏状态；secret 默认掩码、reveal 时显示原文与字符数

Scenario: transcript 搜索大小写不敏感且有界
  Test: search_matches_blocks_case_insensitively_and_caps_results
  假设 时间线多个块包含同一词
  当 用不同大小写查询或匹配超过上限
  那么 返回所有匹配块的行内偏移，结果数封顶并标记 truncated

Scenario: 搜索覆盖层编辑查询并选择匹配
  Test: search_overlay_edits_query_and_selects_matches
  假设 按 Ctrl+Shift+F 打开搜索
  当 输入查询、Down、Backspace、粘贴并 Enter/Shift+Enter/Ctrl+G/Esc/F3
  那么 匹配数/选中项实时更新，Enter/Ctrl+G 下一个、Shift+Enter 上一个且面板保持打开，Esc 关闭并记住查询与选中项，F3/Shift+F3 关闭后重开并继续跳转

Scenario: 搜索覆盖层渲染匹配并跳转时间线
  Test: search_overlay_renders_matches_and_reveals_timeline
  假设 长 transcript 中某块含查询词
  当 绘制搜索覆盖层并按 Enter 再 Esc
  那么 面板显示 Search/匹配计数/高亮片段，Enter 跳到匹配行且面板保持打开，Esc 关闭

Scenario: 预览覆盖层居中卡片与滚动条
  Test: preview_overlays_are_centered_cards_with_scrollbars
  假设 只读预览内容超过一屏
  当 在终端绘制预览覆盖层
  那么 覆盖层为居中浮动卡片（header 仍可见），右侧绘制滚动条轨道与滑块

Scenario: 主题解析与亮色调色板可读性
  Test: themes_parse_and_light_palette_is_readable
  假设 配置主题为 dark/light/auto
  当 解析 Theme 并构造调色板
  那么 light 使用浅背景深色语义色且次要文本亮度足够低

Scenario: theme 配置解析默认与非法值
  Test: theme_config_resolves_defaults_and_rejects_unknown_spellings
  假设 激活配置缺失或携带 theme
  当 解析 theme 配置键
  那么 缺省 auto，light/dark/auto 正确解析，未知拼写回退 auto

Scenario: setup 从 entryConfig 读取 theme
  Test: setup_reads_theme_from_entry_config_section
  假设 激活 facts 的 entryConfig 声明 theme=light
  当 setup 装配 TUI 插件
  那么 ShellState 的 theme 初始化为 Light

Scenario: 外部编辑器与复制最新 assistant 动作
  Test: external_editor_and_copy_assistant_actions
  假设 主编辑器有草稿且时间线有 assistant 消息
  当 按 Ctrl+G 或 Ctrl+X
  那么 Ctrl+G 返回展开草稿的外部编辑动作；Ctrl+X 返回最后一条 assistant 文本复制动作，无消息时无动作

Scenario: 剪贴板 OSC 52 base64 编码
  Test: base64_clipboard_encoding_matches_rfc4648
  假设 需要编码剪贴板文本
  当 使用 base64 编码器
  那么 输出符合 RFC4648 标准编码

Scenario: 任务面板显示计数与溢出摘要
  Test: task_panel_shows_count_and_overflow_row
  假设 待办任务超过六条
  当 绘制停靠任务面板
  那么 标题显示 tasks (N)，显示前五条并追加 … +N more tasks 摘要，不溢出

Scenario: 终端鼠标转发 SGR 与补全菜单点击选择
  Test: terminal_mouse_forwards_sgr_and_completion_rows_click_select
  假设 terminal attach 可写或补全菜单打开
  当 点击终端或点击/悬停补全行
  那么 终端点击编码为 SGR 1006 鼠标报告发往 PTY；补全行点击选中并经合成 Tab 应用，悬停仅更新选中项

Scenario: Markdown 代码块高亮与链接 URL 展示
  Test: markdown_highlights_code_and_shows_link_urls
  假设 Markdown 含 fenced rust 代码块和链接
  当 渲染文档
  那么 关键词/字符串/注释分 span 着色，链接文本后显示 URL

Scenario: 主屏与退出转录配置解析
  Test: screen_and_exit_transcript_config_resolve_with_defaults
  假设 TUI 配置缺失或显式设置 alternate-screen/exit-transcript
  当 解析配置
  那么 alternate-screen 默认 true、exit-transcript 默认 false，布尔值按配置生效

Scenario: 纯文本退出转录包含对话块
  Test: plain_transcript_contains_conversation_blocks
  假设 时间线有用户与 assistant 块
  当 生成退出转录
  那么 输出包含 › 用户消息与 assistant 正文

Scenario: Ctrl 上下跳转用户提示
  Test: ctrl_up_down_jump_between_user_prompts
  假设 长 transcript 有多个用户 prompt 且视口在底部
  当 按 Ctrl+Up / Ctrl+Down（或 Alt+Up）
  那么 视口跳到上一个/下一个用户 prompt 块，Alt+Up 返回 RestoreQueue

Scenario: header 显示 git 分支与附件占位卡片
  Test: footer_shows_git_branch_and_attachment_placeholders_become_cards
  假设 model 有 git_branch 与用户消息含 [image: ...] 占位
  当 绘制界面
  那么 header 显示 `项目 (分支)` 且 footer 不再重复，占位行显示为 `▣ [image: ...]` 卡片样式

Scenario: 终端 ANSI 光标定位与擦除渲染真屏幕
  Test: ansi_cursor_positioning_and_erase_render_a_true_screen
  假设 终端输出含 CSI 光标定位/擦除序列
  当 折叠 attach 输出并取行
  那么 按光标坐标写入并擦除屏幕单元，而不是把转义序列写入原始文本行

Scenario: Ctrl+V 请求剪贴板图片粘贴
  Test: ctrl_v_requests_clipboard_image_paste
  假设 主编辑器空闲
  当 按 Ctrl+V
  那么 返回 PasteClipboardImage 动作

Scenario: 剪贴板临时图片插入绝对路径 mention
  Test: clipboard_temp_image_inserts_an_absolute_mention
  假设 剪贴板图片写入临时文件
  当 作为 @路径 mention 插入输入
  那么 输入包含绝对路径 mention 且路径可被 mention 解析

Scenario: 键位配置解析与冲突保留首个
  Test: keymap_parses_chords_and_keeps_first_on_conflict
  假设 配置 keybindings 映射动作到键串
  当 解析 chord 与配置
  那么 支持 ctrl/shift/alt 组合与键名，未知动作/非法 chord 忽略，重复 chord 保留首个动作

Scenario: 配置键位触发搜索与外部编辑器
  Test: configured_keybinding_triggers_search_and_external_editor
  假设 Model 配置了 search/external-editor 键位
  当 按配置的 Ctrl+S / Ctrl+E
  那么 分别打开搜索覆层与返回外部编辑动作

Scenario: 终端 resize 命令随尺寸变化递增序列
  Test: resize_command_changes_dimensions_and_advances_sequence
  假设 终端 attach 视图记录上次 cols/rows
  当 调用 resize_command 为新尺寸
  那么 尺寸不变返回 None；变化时返回 type=resize/sequence/cols/rows 并推进输入序列

Scenario: Ctrl+O 切换逐块 reasoning 可见性
  Test: ctrl_o_toggles_per_block_reasoning_visibility
  假设 reasoning 块全局隐藏
  当 按 Ctrl+O
  那么 当前块显示 reasoning 正文；再按一次恢复隐藏

Scenario: Question Other 完整文本编辑
  Test: question_other_editor_supports_caret_movement_delete_undo_and_paste
  假设 question 的 Other 字段处于编辑态且已有文本
  当 使用词删除、输入、撤销/重做、Home/End/方向键、粘贴与 Delete 编辑
  那么 文本按 caret 位置修改并可撤销重做，粘贴插入 caret 处；Esc 退出编辑而不取消问题

Scenario: Question Other 光标按存储偏移绘制
  Test: question_other_caret_tracks_mid_text_position
  假设 question Other 正在编辑且 caret 位于文本中间
  当 渲染问题对话框
  那么 终端光标落在对应折行行的 caret 列

Scenario: 外部编辑器保持主屏模式
  Test: external_editor_preserves_main_screen_mode
  假设 TUI 以 alternate-screen=false 主屏模式运行
  当 打开并退出外部编辑器
  那么 挂起/恢复序列不包含 alternate screen 切换，只恢复 paste/mouse 模式；alternate-screen=true 时对称 leave/enter


Scenario: 输入区高度随终端增长并显示隐藏行提示
  Test: input_height_grows_with_the_terminal_and_borders_show_hidden_rows
  假设 终端高度 60 行且输入有 30 个视觉行
  当 绘制输入区
  那么 可见 18 行并显示 `↑ 12 more` 隐藏行提示

Scenario: 输入窗口跟随光标滚动并保留提示
  Test: the_input_window_follows_the_caret_past_max_rows
  假设 终端高度 20 行（最多 6 行输入）且输入为 8 行
  当 光标在末尾或移动到开头
  那么 窗口分别显示后 6 行/前 6 行并更新 `↑ 2 more` / `↓ 2 more`

Scenario: 输入 padding 与假光标默认关闭硬件光标
  Test: editor_padding_indents_the_composer_and_fake_cursor_is_the_default
  假设 editor-padding-x=2 且 show-hardware-cursor 默认为 false
  当 绘制输入框并切换 show-hardware-cursor=true
  那么 输入区左右缩进 2 列；默认 caret 单元反显且不设置硬件光标，显式开启后设置硬件光标且不画假光标

Scenario: 显示配置解析默认与钳制
  Test: display_config_resolves_padding_output_pad_and_hardware_cursor
  假设 激活配置缺失或携带 editor-padding-x/output-pad/show-hardware-cursor/autocomplete-max-visible
  当 解析显示配置
  那么 padding 默认 0 并钳制到 3，output-pad 默认 1 并钳制到 1，show-hardware-cursor 默认 false，autocomplete-max-visible 默认 5 并钳制到 3..=20

Scenario: schema 声明显示配置键
  Test:
    Package: fr-schema
    Filter: tui_rail_declares_display_padding_and_cursor_keys
  假设 fr-schema 的 fr-tui rail
  当 校验 schema
  那么 声明 editor-padding-x(0..3,0)/output-pad(0..1,1)/show-hardware-cursor(false)/autocomplete-max-visible(3..20,5) 且越界值拒绝


Scenario: 时间线滚动条与跳底浮层可交互
  Test: timeline_scrollbar_and_jump_pill_are_interactive
  假设 长 transcript 溢出且用户向上翻页
  当 绘制时间线并点击跳底浮层、点击滚动条轨道、拖动滚动条
  那么 滚动条在右缘绘制轨道/thumb，跳底浮层显示且点击恢复 follow，轨道点击与拖动映射到滚动范围

Scenario: viewport 翻页与可选滚动键位
  Test: viewport_paging_ctrl_home_end_and_optional_scroll_bindings
  假设 时间线有可滚动内容且 keybindings 绑定半页/行/顶底动作
  当 按 PageUp/PageDown、Ctrl+Home/End 与配置动作
  那么 翻页步长为 viewport-4、Ctrl+Home/End 到顶/底并更新 follow，可选动作按半页/1 行/顶底生效


Scenario: Ctrl+O 全卡展开与旧卡点击
  Test: ctrl_o_toggles_all_cards_and_clicks_expand_old_blocks
  假设 时间线有旧/新两张工具卡与 Context 卡且都折叠
  当 点击旧卡、点击新卡并按 Ctrl+O
  那么 点击只切换被点卡片；Ctrl+O 在存在折叠卡时全展开、全展开时全收起，旧卡结果可再次看到


Scenario: 隐藏 Reasoning 显示 Thinking 标签并可点击展开
  Test: hidden_reasoning_label_expands_on_click_and_renders_markdown
  假设 reasoning 块被隐藏且正文含 Markdown
  当 绘制时间线并点击该块的 Thinking 标签
  那么 隐藏时只显示 Thinking... 标签；点击后显示 Reasoning 标题与 markdown 渲染正文（去掉 ** 标记），再次点击恢复隐藏


Scenario: 工具专用渲染器（read/bash/write/edit 多段）
  Test: tool_renderers_show_read_numbers_bash_tail_write_diff_and_multi_edit
  假设 时间线工具卡分别为 read/bash/write/edit（含 edits 数组）且带成功/错误结果
  当 渲染展开与收起内容
  那么 read 显示行号与关键字高亮并限制预览，bash 显示命令/尾行预览/错误色，write 显示新增行与文件头，edit 渲染多段 diff，错误卡带错误背景

Scenario: 只读预览折行、文件行号与高亮
  Test: preview_panels_wrap_long_lines_and_file_preview_highlights
  假设 job/file/subagent 预览含超过卡片宽度的长行且 file 路径为 .rs
  当 渲染预览卡片
  那么 长行按卡片宽度折行且尾部可见（不裁剪），file 预览显示行号并对关键字着色，行宽不超过卡片宽度


Scenario: Markdown 删除线、任务列表与语言族高亮
  Test: markdown_renders_strikethrough_task_lists_and_language_comments
  假设 Markdown 含 ~~删除线~~、任务列表和带语言的代码块
  当 渲染 Markdown
  那么 删除线带 CROSSED_OUT、任务项显示 [x]/[ ]，Rust/Python/Bash/TypeScript 关键字与注释按语言族区分

Scenario: 用户消息 Markdown 渲染与附件卡片
  Test: user_messages_render_markdown_and_keep_attachment_cards
  假设 用户消息含粗体、列表和 [image: ...] 占位符
  当 渲染用户消息行
  那么 粗体/列表按 markdown 呈现且不出现原始 ** 标记，占位符变为 ▣ 卡片行，常规行保留 user_bg 背景且不超宽


Scenario: 搜索非 ASCII 大小写折叠与原始字节范围
  Test: search_folds_non_ascii_case_and_maps_original_byte_ranges
  假设 行文本含 Ärger/ÄRGER 且查询为 ärger
  当 刷新搜索匹配
  那么 两个大小写变体都被命中，匹配字节范围切回原始行文本

Scenario: 搜索在时间线与流式尾部高亮并区分当前匹配
  Test: search_highlights_rendered_matches_and_stream_tail
  假设 时间线与流式尾部均含查询词
  当 绘制带搜索覆盖层的时间线并移动选中项
  那么 匹配包含 stream 尾部，当前匹配使用反显样式、其他匹配使用下划线样式，选中项计数随移动更新


Scenario: 运行中 Alt+Enter 发 FollowUp 而 idle 等同 Enter
  Test: running_alt_enter_queues_follow_up_and_idle_alt_enter_submits
  假设 输入框有文本，会话分别在 idle 与 running
  当 按 Alt+Enter、Enter、Shift+Enter 与 Alt+Up
  那么 idle Alt+Enter=Submit，running Enter=Submit(steer)、Alt+Enter=FollowUp，Shift+Enter 仍换行，Alt+Up 返回 RestoreQueue

Scenario: 队列取回顺序与当前草稿合并
  Test: restore_queue_orders_steer_before_follow_up_and_keeps_the_draft
  假设 队列混有 Steering/Follow-up 项且编辑器有草稿
  当 Alt+Up 取回
  那么 按 Steering 后 Follow-up 以空行连接置于草稿前、INBOX_MUTATE remove 每项、队列清空并提示 Restored 3 queued messages；空队列提示 No queued messages to restore

Scenario: 宿主拒绝队列移除时仍保留本地文本
  Test: restore_queue_keeps_text_when_the_host_refuses_removal
  假设 INBOX_MUTATE 回 accepted:false/found:false
  当 取回队列
  那么 本地文本仍进入编辑器、队列重算清空并以 Warn 提示无法确认移除

Scenario: 队列取回与 inbox 投影对账
  Test: restore_queue_recovers_external_items_from_the_inbox_projection
  假设 session-projections STATE_OF inbox 回答 next-step/next-turn 外部排队消息
  当 取回队列
  那么 外部条目重建完整文本并按 Steering 后 Follow-up 顺序合并到草稿前，INBOX_MUTATE 逐项 remove

Scenario: 中断先回填队列再取消且不重发
  Test: interrupt_restores_queue_before_cancel_and_does_not_resend
  假设 running 时有排队消息与草稿
  当 触发中断
  那么 INBOX_MUTATE remove 先于 CANCEL、CANCEL 显式 keepInbox:false，排队文本留在编辑器且不发送 STEER/FOLLOWUP

Scenario: 队列预览逐项显示模式与恢复提示
  Test: queue_preview_shows_the_count_and_latest_text
  假设 队列有 Steering 与 Follow-up 项且含多行文本
  当 绘制 pending 区
  那么 显示 Steering:/Follow-up: 标签、多行以 | 连接、Alt+Up 恢复提示与计数/溢出摘要


Scenario: Footer 显示缓存/费用/自动压缩
  Test: footer_shows_cache_cost_and_auto_compact
  假设 cache 读写、cost、auto_compact 与 route 均有值且 Model 带 title
  当 生成 footer 行
  那么 左段含 R200 W50、$0.002 与 ctx ... (auto) 且不含重复的标题，右对齐 provider·model

Scenario: 补全菜单计数、路径双列与匹配高亮
  Test: completion_menu_shows_count_path_columns_and_match_highlight
  假设 补全菜单有 8 项命令或一个 file/path 候选
  当 绘制菜单并按 PageDown
  那么 显示 (1/8)/(6/8) 计数与 fuzzy 匹配字符高亮，默认 5 行可见、翻页后第 6 项可见；路径候选显示 basename + 完整路径两列

Scenario: 命令补全描述携带当前值
  Test: command_completion_descriptions_carry_live_values
  假设 model 有 route/effort、show_reasoning、agent preset 与 permission preset
  当 为 /model、/details、/preset、/permission 补全项追加动态描述
  那么 描述以 ` — <当前值>` 后缀显示对应 route/reasoning 状态/preset，其他命令不变

Scenario: 文件补全尊重 .gitignore 并给出路径描述列
  Test: file_completion_honors_gitignore_and_exposes_the_path_column
  假设 临时 Git 仓库含 .gitignore 忽略文件与可见文件
  当 计算 file 补全项
  那么 候选 description 等于完整路径，git 可用时 ignored 文件不进入候选


Scenario: retry 倒计时、压缩原因与 toast 在边框渲染
  Test: retry_compaction_and_toast_render_in_the_composer_border
  假设 model 处于 retry/compaction 状态并设置瞬时 toast
  当 在不同时间点绘制界面
  那么 上边框显示 `Retrying (2/5) in 4s... (esc to cancel)` 与倒计时秒数、重试清除后显示 compaction reason，toast 在下边框显示并在过期后消失

Scenario: retry 与 compaction 事件驱动状态而非时间线 notice
  Test: retry_and_compaction_events_feed_the_status_border
  假设 会话日志含 llm/retry、llm/retry-started 与带 reason 的 compaction/start/end
  当 Model 折叠这些事件
  那么 retry 状态记录 attempt/max/到期时间且不追加 transcript notice，started/compaction end 清除对应状态


Scenario: 审批卡 hover、滚动条与会话级 a 提示
  Test: approval_card_shows_hover_scrollbar_and_session_only_note
  假设 审批卡命令超过可视区且鼠标移到第三个选项
  当 绘制审批卡并发送 Mouse Moved 与点击事件
  那么 卡片显示 session-only 说明、waiting for decision、滚动条与 more lines 位置；悬停行显示 › 标记与下划线，点击选中并合成 Enter

Scenario: Resume 选择器范围/排序/精确搜索
  Test: resume_picker_scope_sort_filters_and_exact_search
  假设 候选含当前目录与其它 cwd 的会话、untitled 行
  当 切换 scope/named/sort/path 并使用 "phrase"/re: 过滤
  那么 默认 Current Folder 只显示当前目录，All 显示全部，named 隐藏 untitled，按标题排序，精确短语/正则过滤生效，非法正则无结果

Scenario: Resume 选择器控制键
  Test: resume_picker_keys_toggle_scope_sort_named_and_path
  假设 Resume picker 打开
  当 按 Tab、Ctrl+S、Ctrl+N、Ctrl+P
  那么 分别切换 resume_scope_all/resume_sort_name/resume_named_only/resume_show_path

Scenario: 覆盖层卡片内容自适应、hover 与滚动条
  Test: overlay_cards_are_content_adaptive_with_hover_and_scrollbar
  假设 picker 有两行/多行，question 有超长 detail
  当 绘制覆盖层并用鼠标 hover
  那么 两行 picker 卡片高度为 8，多行 picker 与 question 绘制滚动条 thumb，Moved 设置 picker_hover/question_hover 并显示 › 标记

Scenario: 拖拽屏幕选区并 copy-on-select / Ctrl+X 优先
  Test: drag_selection_copies_screen_text_and_ctrl_x_prefers_selection
  假设 时间线有用户消息与 assistant 消息且无覆盖层
  当 在用户消息上按下拖拽到词尾并释放，再按 Ctrl+X 与点击外部
  那么 释放返回 CopySelection("hello world")、选区高亮反显；Ctrl+X 优先返回选区文本，清空选区后回退 CopyText 最后 assistant

Scenario: 输入区拖拽选区复制草稿片段
  Test: drag_selection_inside_the_composer_copies_the_draft_slice
  假设 输入框内容为 draft text
  当 在输入区拖拽选中 draft 并释放
  那么 copy-on-select 返回 CopySelection("draft")


Scenario: 键位注册表诊断与 hotkeys 表格
  Test: keymap_registry_reports_diagnostics_and_builds_hotkeys
  假设 keybindings 含未知动作、非法 chord 与冲突 chord
  当 解析配置并生成 /hotkeys 行
  那么 诊断报告未知/非法/冲突并保留首个动作；表格按分类列出默认/自定义/未绑定 chord 与描述

Scenario: /hotkeys /settings /theme /tui-mode /tree 为本地命令
  Test: hotkeys_settings_theme_and_tui_mode_are_local_effects
  假设 输入 /hotkeys、/settings、/theme dark、/theme、/theme neon、/tui-mode regular、/tui-mode split、/tree
  当 走本地命令分派
  那么 有效命令返回对应 LocalEffect，非法主题/模式参数按用法错误拒绝

Scenario: Ctrl+Z 挂起、Ctrl+- 撤销与 Ctrl+Shift+Z 重做
  Test: ctrl_z_suspends_and_ctrl_minus_undoes_with_redo
  假设 编辑器输入过文本
  当 按 Ctrl+-、Ctrl+Shift+Z 与 Ctrl+Z
  那么 Ctrl+- 撤销、Ctrl+Shift+Z 重做，Ctrl+Z 返回 Suspend 动作

Scenario: /settings 切换值并打开主题子菜单
  Test: settings_overlay_cycles_values_and_theme_menu_switches_theme
  假设 /settings 叠加层打开
  当 输入 theme 过滤、Enter 打开主题菜单、Down+Enter 选 dark，再过滤 reasoning 与 tui-mode 分别按 Enter
  那么 主题菜单切到 Dark 并返回 SettingChanged(theme,dark)，show-reasoning 切换为 false，tui-mode 切换为 regular 并返回 SettingChanged

Scenario: TUI 设置写回 settings 服务的 tui-entry 命名空间
  Test: persist_tui_setting_writes_the_tui_entry_namespace_patch
  假设 settings MUTATE 接受写入
  当 持久化 theme=dark
  那么 请求 ns=tui-entry、ops[0] 为 set [theme] dark


Scenario: 子代理面板空态、状态、溢出与 Markdown 预览
  Test: subagent_panel_empty_state_status_overflow_and_preview_markdown
  假设 subagent_panel 打开且目录为空，随后有 8 个子代理并运行第一个
  当 绘制面板与子代理预览
  那么 空态显示 No subagents 文案；标题显示 (1/8)、行显示 label + running 状态、溢出显示 … +3 more subagents，预览 Markdown 粗体渲染

Scenario: 子代理草稿保留与仅运行中可中断
  Test: subagent_panel_keeps_draft_and_interrupt_requires_running
  假设 面板有子代理且 composer 输入 hello 后 Esc
  当 重新按 p 并在空闲/运行状态按 i
  那么 composer 恢复 hello；空闲 i 返回 None 并 notice not running，运行中 i 返回 SubagentInterrupt；End/Home 移动选择

Scenario: 子代理预览包含工具调用、结果与压缩行
  Test: subagent_preview_includes_tool_calls_results_and_compaction
  假设 子会话日志含 tool/call、tool/result 与 compaction/summary
  当 提取预览行
  那么 输出 tool:/result:/compacted: 行

Scenario: /terminal ANSI 样式与滚动区域
  Test: ansi_screen_styles_sgr_and_scroll_regions
  假设 AnsiScreen 接收 SGR 颜色/样式与 DECSTBM/IL/DL/DCH/ICH 序列
  当 解析输出并读取 styled_lines
  那么 文本保留 Named/Indexed/Rgb 颜色与 bold/underline 样式，滚动区域插入/删除行与字符操作符合预期

Scenario: /terminal 滚动缓冲可配置
  Test: scrollback_limit_is_configurable
  假设 TerminalView 设置 scrollback 上限 120
  当 追加 300 行输出
  那么 仅保留最后 120 行且末行为 line-299

Scenario: OSC8 与终端能力辅助序列
  Test: osc8_helpers_wrap_links_and_live_markers_are_stable
  假设 文本含 http(s) URL
  当 调用 osc8_linkify 与 OSC133/OSC9;4 辅助函数
  那么 裸 URL 被 OSC8 包裹、标点保留；running/idle 切换返回对应 OSC133，progress 序列符合 9;4 编码

Scenario: 终端颜色查询解析 OSC 10/11/4/2031
  Test: terminal_color_query_parses_osc_10_11_4_2031
  假设 收到 10/11/4/2031 查询响应字节
  当 parse_color_responses 与 theme_from_colors 解析
  那么 fg/bg/palette/dark 被正确解析，暗/亮背景解析为 Dark/Light 主题，COLOR_QUERY 包含四类查询

Scenario: 退出 transcript 携带 OSC8 与 OSC133
  Test: plain_transcript_contains_conversation_blocks
  假设 用户消息含 URL、assistant 文本存在
  当 调用 plain_transcript
  那么 输出含 OSC133 A/D 标记且 URL 被 OSC8 包裹

Scenario: TUI 模式与退出输出配置解析
  Test: screen_and_exit_transcript_config_resolve_with_defaults
  假设 配置不同组合 tui-mode/alternate-screen/exit-transcript/fullscreen-exit-output
  当 resolve_alternate_screen/resolve_exit_output/resolve_exit_transcript 解析
  那么 tui-mode 优先、缺省 None、显式 false 为 None、resume-hint 为 ResumeHint

Scenario: 运行中切换 TUI 模式并持久化
  Test: tui_mode_switch_writes_alt_screen_sequences_and_persists
  假设 当前 fullscreen 模式且 settings 服务接受写入
  当 切到 regular 再切回 fullscreen
  那么 写出 Leave/EnterAlternateScreen 序列、更新 model.tui_mode 并以 tui-entry ns set tui-mode 持久化

Scenario: Resume picker Ctrl+R 内联重命名
  Test: resume_picker_ctrl_r_edits_and_submits_rename
  假设 Resume picker 选中一行标题 Old title
  当 Ctrl+R 后追加 ! 并按 Enter；随后按 Ctrl+D；再 Ctrl+R 后 Esc；最后提交空白标题
  那么 Enter 返回 RenameSession{target,Old title!}、Esc 保留 picker、Ctrl+D 产生不支持删除 notice、空白标题被拒绝

Scenario: /tree 构造会话父子谱系并禁用当前会话
  Test: tree_picker_builds_parent_child_lineage_with_current_disabled
  假设 persisted list 含当前会话、其 fork 子会话与其它 cwd 会话
  当 调用 tree_picker
  那么 仅当前 cwd 行进入树，当前行带 * 且 disabled，子行缩进 └─ 并标 [fork] 可确认

Scenario: Resume picker 行重命名保留过滤
  Test: rename_value_updates_the_row_and_preserves_the_filter
  假设 Resume picker 过滤匹配 s1
  当 rename_value 更新 s1 标签
  那么 当前过滤不再匹配，清空过滤后显示新标签

Scenario: 重命名非当前会话不触碰当前标题
  Test: rename_session_for_targets_other_session_without_touching_current_title
  假设 当前 model.title 为 Current 且 session-title 接受目标 id 重命名
  当 rename_session_for 重命名 child-1
  那么 请求 id=child-1、返回新标题且 model.title 保持 Current

Scenario: 审批卡 keymap hints 与等待计时
  Test: approval_card_uses_keymap_hints_and_waiting_clock
  假设 approval 打开于 1000ms、关键帧在 4500ms 绘制，随后自定义 approval-confirm=ctrl+y
  当 分别绘制审批卡
  那么 显示 waiting 3s 与 auto-delegate in 7s；自定义后显示 ctrl+y confirm 与 a/n decide

Scenario: 审批自定义 chord 直选
  Test: approval_custom_keymap_chord_decides
  假设 approval-allow-session 重绑为 ctrl+l
  当 按 ctrl+l
  那么 返回 AnswerApproval(AllowedSession)、关闭 approval 并清零 approval_opened_ms

Scenario: 审批 hints 跟随自定义绑定
  Test: approval_hints_follow_custom_bindings
  假设 bindings 为空与自定义 approval-confirm=ctrl+y
  当 调用 approval_hints
  那么 默认 enter/a/n 且 custom=false；自定义后 confirm=ctrl+y 且 custom=true

Scenario: tmux extended-keys 启动告警
  Test: tmux_extended_keys_warning_triggers_only_in_tmux_without_enhancement
  假设 tmux 中 CSI-u 探测成功/失败与不在 tmux
  当 调用 tmux_extended_keys_warning
  那么 仅 tmux 且未探测到增强键盘时返回含 `extended-keys on` 的告警

Scenario: 输入框 Shift+方向选区与 Ctrl+X 复制
  Test: shift_arrows_select_composer_text_and_ctrl_x_copies_it
  假设 输入框内容 hello、caret 在末尾
  当 Shift+Left 两次后按 Ctrl+X，再输入普通字符
  那么 选区建立且 Ctrl+X 返回 CopySelection("lo")，普通编辑清空选区


Scenario: 子代理事件侧通道更新实时进度
  Test: ui_core_routes_child_session_events_into_subagent_progress
  假设 父会话目录含 child-1 且 subagent/start 正在运行
  当 父会话 bus 收到 child-1 的 tool/call 事件和非子会话事件
  那么 child-1 progress 记录最新 activity 与事件时间，非子会话事件被忽略

Scenario: 子代理面板与卡片显示实时活动和用量
  Test: subagent_progress_renders_on_panel_and_delegation_card
  假设 child-1 已运行且收到 tool/call 与带 usage 的 assistant/message
  当 打开子代理面板并绘制界面
  那么 面板行和固定 delegation card 显示 activity 与 `↑120 ↓30 R40 W7` 用量段

Scenario: 子代理工具卡关联 activation 并显示实时进度
  Test: subagent_progress_for_card_joins_text_and_json_activation_results
  假设 subagent 工具卡结果分别携带文本与 JSON 形式的子会话 id
  当 子会话 progress 已收到 tool/call 事件
  那么 工具卡解析到子会话进度，非 subagent 工具或缺失结果返回 None

Scenario: 父工具卡渲染子代理活动行
  Test: subagent_tool_card_shows_live_child_progress
  假设 父时间线含已 settle 的 subagent 工具卡且子会话收到 bash 工具事件
  当 绘制父界面
  那么 工具卡头部下显示 `↳ · bash: cargo test` 实时活动行

Scenario: 只读预览搜索高亮与下一项定位
  Test: preview_search_filters_highlights_and_navigates
  假设 文件预览含多行且两处命中 needle，第二处在首屏之外
  当 Ctrl+F 输入 needle、绘制、Enter 结束编辑并按 n
  那么 footer 显示 find: needle▏ (1/2) 与 find: needle (2/2)，匹配行数 2，选中项切到 1 并滚动到第二处；Esc 先关搜索再关预览

Scenario: 只读预览 Ctrl+X 复制全文
  Test: preview_copy_ctrl_x_copies_active_preview_text
  假设 文件/计划/信息面板预览分别打开
  当 按 Ctrl+X
  那么 返回 CopyPreview 携对应行文本或 Markdown 全文

Scenario: 动态帮助面板显示实际绑定并支持滚动
  Test: help_panel_is_dynamic_scrollable_and_lists_bindings
  假设 submit 自定义为 ctrl+s 且路由为 p/deepseek-flash (high)
  当 打开帮助并绘制、按 PageDown、再按 End、再按 Esc
  那么 帮助初始显示 /details 提示，PageDown 后显示 ctrl+s (custom) 与键位表，End 将 help_scroll 滚到底并显示 Route 摘要，Esc 关闭帮助

Scenario: OSC 标题与超链接解析不泄漏文本
  Test: osc_title_and_hyperlinks_parse_without_leaching_text
  假设 终端输出含 OSC 0 标题、OSC 8 超链接及其关闭序列
  当 解析后读取屏幕文本、样式和 link_at
  那么 标题被捕获、OSC 载荷不进入文本，链接字符带下划线且 link_at 返回 URI，普通字符无链接

Scenario: 终端覆盖层显示程序 OSC 标题
  Test: terminal_overlay_shows_osc_program_title
  假设 /terminal 打开标题为 bash 的终端并收到 OSC 2 Build shell
  当 绘制终端覆盖层
  那么 标题栏显示 Terminal · bash · Build shell · term-1

Scenario: grep/glob/web/read_image 专用工具渲染
  Test: dedicated_grep_glob_web_and_image_renderers
  假设 工具卡分别携带 grep/glob/web_search/web_fetch/read_image 结果
  当 以收起和展开状态渲染工具卡
  那么 grep 显示文件头/行号并高亮 pattern，glob 显示目录与文件名及溢出提示，web_search/web_fetch 显示其头部与正文，read_image 显示 ▣ 图片占位

Scenario: read_image 真实结果渲染元数据卡片
  Test:
    Package: fr-tui
    Filter: read_image_result_renders_only_the_metadata_card
  假设 工具卡携真实 read_image 信封与附件占位
  当 以收起和展开状态渲染
  那么 只显示 ▣ 元数据卡片行，不显示 `<path>`/`<content>` 原始信封；展开附路径与缩放提示

Scenario: read_image 信封无占位时合成卡片
  Test:
    Package: fr-tui
    Filter: read_image_envelope_without_placeholder_synthesizes_card
  假设 工具卡只有 `<path>`/`<type>`/`<content>` 信封
  当 以收起状态渲染
  那么 合成 `▣ [image: shot.png 360x240] image/png · 1536 bytes` 卡片行且不显示原始信封

Scenario: 附件元数据卡片显示媒体类型与大小
  Test: attachment_cards_include_media_type_and_size_metadata
  假设 用户消息包含 PNG 图片与文件附件引用
  当 调用 message_text 并渲染用户消息
  那么 文本含 `[image: shot.png 360x240] image/png · 1.5KB` 与 `[file: spec.md] 20.0KB`，UI 显示 ▣ 卡片及分段元数据

Scenario: Session tree picker Ctrl+Y 复制节点值
  Test: picker_ctrl_y_copies_the_selected_row_value
  假设 Session tree picker 有 parent 与 child 两行
  当 按 Ctrl+Y 后移到 child 再按 Ctrl+Y
  那么 分别返回 CopyPicker("s-parent") 与 CopyPicker("s-child")

Scenario: Todo 首次写入自动展开与折叠条
  Test:
    Package: fr-tui
    Filter: todo_first_write_auto_expands_and_ctrl_t_collapses_to_strip
  假设 会话收到首个非空 todo/write；用户随后按 Ctrl+T 折叠；再收到全 completed 清单；另有空清单按 Ctrl+T
  当 分别绘制面板/折叠条并检查模型状态
  那么 首次自动展开并显示 `tasks · 1/3 done · 1 in progress`；折叠后显示 `● Design job dock  ·  1/3 tasks  ·  ctrl+t expand`；全完成后 `✓ all tasks done  ·  3/3 tasks  ·  ctrl+t expand`；空清单无任何 todo 元素且 Ctrl+T 不改变状态

Scenario: Todo 面板活动行优先与溢出行
  Test:
    Package: fr-tui
    Filter: todo_panel_keeps_active_rows_visible_and_summarizes_overflow
  假设 8 条 todo 中第 7 条为 in_progress 且面板展开
  当 绘制展开面板
  那么 活动行可见、标题显示计数且末行 `… +3 more tasks`

Scenario: Todo 显式折叠抵抗 resync 重放
  Test:
    Package: fr-tui
    Filter: todo_collapsed_choice_survives_resync_replay
  假设 首次 todo/write 自动展开后用户 Ctrl+T 折叠
  当 Model::resync 重放同一 todo 事件
  那么 仍保持折叠，不被自动展开覆盖

Scenario: Todo 窄条保留计数与快捷键
  Test:
    Package: fr-tui
    Filter: narrow_todo_strip_keeps_counts_and_toggle_hint
  假设 todo 折叠条在 40/30/24/20/14 列终端绘制
  当 检查渲染结果
  那么 至少保留 `1/3`；宽度 ≥24 时保留 `ctrl+t`/`^T`；不 panic

Scenario: Job 事件驱动折叠条与终态历史
  Test:
    Package: fr-tui
    Filter: job_events_drive_strip_footer_sorting_and_settled_history
  假设 收到 job/registered 与 job/settled durable 事件，随后展开 /jobs 面板，并构造乱序 live/settled 行
  当 绘制 strip/面板并检查排序
  那么 运行中显示 `● 1 running · bash cargo test 12s · /jobs manage` 与 footer `jobs 1`；settled 行保留并显示 `completed · 4s ago · exit 0`；live 按 start 升序、终态按 finished 降序

Scenario: Job 折叠条双 token 与溢出
  Test:
    Package: fr-tui
    Filter: jobs_strip_shows_two_live_tokens_and_hidden_overflow
  假设 同时存在 bash/workflow/pty-send 三个 live job
  当 以 140 列绘制
  那么 strip 显示两条 token、`+1` 与 `/jobs manage`，footer 为 `jobs 3`

Scenario: Job 面板空态陈旧标记与 kill 别名
  Test:
    Package: fr-tui
    Filter: jobs_panel_supports_empty_stale_and_kill_alias
  假设 /jobs 面板为空、随后有 live 行且刷新失败、再按 x；另一 settled 行按 k
  当 绘制并按键
  那么 空态显示 `No jobs for this session.`/`esc close`；stale 标题含 `(stale)`；live 行 x 返回 JobKill；settled 行 k 只写入 `Job bash-2 already finished (completed).` notice

Scenario: Job 输出 overlay 跟随、暂停与结束
  Test:
    Package: fr-tui
    Filter: job_output_overlay_follows_pauses_and_reports_live_end
  假设 running job 的 follow 输出 overlay 已打开并追加输出
  当 绘制、按 Up 暂停、按 End 恢复，再把 follow_closed 置真并绘制
  那么 标题/正文显示 running/out/follow 状态；暂停 footer 为 `scrolled up (End to follow)`；End 后恢复 `following live`；结束后标题 `Job · build · completed`、footer `live ended · completed · esc close`

Scenario: Job 输出 5000 行帽与 dropped 标记
  Test:
    Package: fr-tui
    Filter: job_output_keeps_the_newest_5000_lines_and_marks_drops
  假设 向 follow preview 追加 5010 行
  当 检查预览行
  那么 仅保留最新 5000 行、dropped=true、首尾为 line 10/line 5009

Scenario: Job/Schedule/Terminal/Changes 后台 worker 读面
  Test:
    Package: fr-tui
    Filter: panel_worker_helpers_fetch_job_follow_schedule_terminal_and_changes
  假设 FakeLink 脚本化 jobs LIST/生命周期订阅+ROWS/follow open+poll/kill、schedule LIST、terminals LIST、workspaceChanges SUMMARY
  当 调用后台 worker helper
  那么 正确解析 snake/camelCase job 行与 output.total、follow 帧/cursor/closed/status job、kill、schedule 计数+最近时刻、terminal 计数与 changes total（0 隐藏）

Scenario: Job 终态历史重放与新 changes marker 清旧摘要
  Test:
    Package: fr-tui
    Filter: resync_replays_settled_jobs_and_new_changes_marker_clears_footer_total
  假设 会话日志含 job/registered+job/settled；随后 workspace/changes 从 seq 5/turn 1 更新为 seq 6/turn 2
  当 Model::resync 重放并应用新 marker
  那么 终态 job 行按 label/status/finishedAt 恢复；新 marker 立即清空 changes_total，等待 worker 重新 SUMMARY

Scenario: Worker 回复折叠进模型
  Test:
    Package: fr-tui
    Filter: panel_worker_replies_update_jobs_follow_schedule_terminals_and_changes
  假设 UI 收到 Jobs/Failed/FollowFrames/Schedule/Terminals/Changes 回复
  当 apply_worker_reply
  那么 列表/stale、follow 文本+output total+closed+终态、schedule/terminal/changes 字段按协议更新且旧 marker seq 不污染

Scenario: Job 完成通知渲染为任务卡
  Test:
    Package: fr-tui
    Filter: job_completion_notice_renders_as_task_card_not_context
  假设 后台 job 的 tool-jobs notice（含 id/label/status/detail 与缺失 id 的 failed 变体）折入时间线
  当 绘制并 Ctrl+O 展开
  那么 不显示 `Context · tool-jobs`，显示 `✓ Task completed · bash "cargo test --all" · 12s · exit 0` 与 `/jobs show bash-3f9a`，展开显示完整文本；失败变体显示 `✕ Task failed · bash "deploy"` 且缺 id 时省略 `/jobs show`

Scenario: 工作目录变更更新 header 与重放
  Test:
    Package: fr-tui
    Filter: working_directory_change_updates_header_and_resync_keeps_last_cwd
  假设 会话 cwd 为 /work/project-a，收到 working-directory/change cwd=/work/project-b 并重放
  当 绘制 header 与 resync
  那么 header 立即显示 project-b 且无 project-a；重放保留最后一条 cwd

Scenario: 工作目录变更清除旧非 git 分支
  Test:
    Package: fr-tui
    Filter: ui_core_folds_working_directory_change_and_clears_stale_branch
  假设 UiCore 当前带 git_branch=main，收到指向非 git 临时目录的 working-directory/change
  当 apply_bus
  那么 cwd 更新且 git_branch 清空，不保留旧分支

Scenario: Goal 条显示 rounds/blocker/disarmed 并在 complete 隐藏
  Test:
    Package: fr-tui
    Filter: goal_strip_shows_rounds_blocker_activation_and_hides_on_complete
  假设 goal 经历 active(round 2/5)→disarmed→blocked(message+code)→complete
  当 绘制并应用 activation 事件
  那么 active/blocked 文案与 footer 段符合冻结稿、disarmed 段出现；complete 后 strip 与 footer goal 均隐藏而模型仍保留 complete

Scenario: Plan overlay 冻结标题与 footer
  Test:
    Package: fr-tui
    Filter: plan_overlay_uses_the_frozen_title_and_footer
  假设 Model.plan_preview 打开
  当 绘制 overlay
  那么 显示 `Plan · Ship it` 与 `ctrl+f find · ctrl+x copy · esc close`，不新增常驻 dock

Scenario: Schedule/Terminal/Changes/Sandbox footer 段
  Test:
    Package: fr-tui
    Filter: schedule_terminal_changes_and_sandbox_footer_segments
  假设 Model 带 sandbox/approval/schedule(next 3m)/terminals/changes
  当 绘制 footer 并依次清空/超出 next 窗口
  那么 段按冻结顺序显示；next 仅 ≤5m 出现；计数为 0/None 时隐藏

Scenario: Sandbox/审批事件 live 与 resync last-wins
  Test:
    Package: fr-tui
    Filter: sandbox_and_approval_events_fold_live_and_resync_last_wins
  假设 permission/preset、sandbox/mode、approval/policy 事件 live 到达，随后重放多个覆盖事件
  当 应用并 resync
  那么 footer/模型按最后一条记录，事件缺失不伪造默认值

Scenario: 后台 worker 监听 schedule/goal 事件（workflow/* 不监听）
  Test:
    Package: fr-tui
    Filter: descriptor_provides_the_generic_view_seam_and_no_workflow_events
  假设 检查 TUI descriptor 与 decode_event
  当 读取 listen 表并解码 schedule/changed（11）、goal/activation-changed（12）
  那么 两者映射为对应 BusEvent；descriptor 不登记任何 workflow/* 监听（workflow 面由 fr-workflow-studio 独立插件承载，TUI 不含 workflow 代码——1b50957 起的设计，2026-12-27 用户裁定合约跟上）；sidebar 帮助行不再列出 `/workflows`

Scenario: UTC schedule 时刻解析
  Test:
    Package: fr-tui
    Filter: utc_instant_parser_matches_canonical_schedule_timestamps
  假设 canonical scheduledAt 字符串（含非法输入）
  当 parse_utc_instant_ms
  那么 1970/2000 基准时刻换算正确，非法字符串返回 None

Scenario: `/status` 显示 sandbox/approval 与 complete goal
  Test:
    Package: fr-tui
    Filter: status_notice_shows_sandbox_approval_and_complete_goal
  假设 Model 带 sandbox workspace-write、approval ask、goal complete
  当 status_notice
  那么 输出 permissions/sandbox/approval 行及 `goal complete`（complete 仍可在 /status 查看）

Scenario: Terminal attach 冻结边框标题
  Test:
    Package: fr-tui
    Filter: terminal_attach_title_has_shell_name_short_id_and_detach_hint
  假设 attach 打开的 info 含 shell.name=bash、title=dev server、id=term-a1b2
  当 80 列与 40 列绘制终端 overlay
  那么 80 列显示 `Terminal · bash · dev server · term-a1b2` 与 `esc detach`；40 列仍显示标题前缀且不 panic

Scenario: 后台 subagent job 行进入 jobs 面板
  Test:
    Package: fr-tui
    Filter: background_subagent_job_row_is_covered_by_the_jobs_panel
  假设 jobs 快照含 kind=subagent、label=research 的 running 行
  当 展开 /jobs 面板
  那么 行显示 kind/label/running 6s 且 footer `jobs 1`，与 Ctrl+R 基线并存

Scenario: 极矮终端隐藏新 strip 但 footer 保留计数
  Test:
    Package: fr-tui
    Filter: tight_terminal_hides_new_strips_but_keeps_footer_fallback
  假设 6 行终端同时有 goal/todo/live job
  当 绘制
  那么 不显示 Goal/Todo strip/Job strip 文案，但 footer 显示 `goal active` 与 `jobs 1`

Scenario: 面板宽度/高度矩阵与退化不 panic
  Test:
    Package: fr-tui
    Filter: page_matrix_keeps_the_new_panels_safe_and_readable
  假设 宽度 120/80/60/40/24 × 高度 30/24/12/8/6 × TrueColor/None，并含 goal/todo/jobs/footer 新段；另有 job overlay 矩阵
  当 逐帧绘制
  那么 均不 panic；tight 隐藏 strip；宽屏高屏保留关键文案与 footer 计数

## Questions

- Source trace: doc/prd.md#18.2: TUI 字段级规格（技术栈、布局、键位表、审批卡、问题对话框、渲染、终端生命周期、搬运清单、补全）, confidence: high（PRD 18.2 字段级）
- Replace pending test selectors with real test names before lifecycle verification.
