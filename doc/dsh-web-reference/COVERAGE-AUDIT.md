# dsh web 渲染面完整清点 + 分析覆盖审计（100% 对账，无"大部分"话术）

> 目的：把 dsh web 的**每一个渲染面**和**每一种时间线节点**逐项列出，对照 `ANALYSIS.md` 标 COVERED / DOC-ONLY / **MISSING**。任何 MISSING 都是下次开发的必做项，不许漏。
> dsh 版本 `687f282e86`。枚举依据：`packages/client/` 全部 56 个 `ui-*` 包的 slot 注册 + `ui-chat/src/client/chat/register-node-renderers.ts` 的节点表。

## A. 时间线节点类型（conversation.chat.node）——共 15 种
来源：`register-node-renderers.ts`（key 列表）+ 各 NodeView。

| key | 渲染器 | 内容 | ANALYSIS 是否覆盖 |
|-----|--------|------|------|
| user | UserMessageNodeView | 用户气泡（Markdown 正文经 `conversation.chat.user.content`；图片经 `user.images`） | 部分（§6 只提"用户气泡"，没提正文是 Markdown、图片槽） |
| steering | UserMessageNodeView | 运行中插入的人类消息（同 user 渲染） | **MISSING** |
| context | ContextMessageNodeView | 合成上下文消息（如注入的 instructions）——**折叠显示，不画成用户气泡** | 部分（fr 已按 source.kind 跳过，但没记 dsh 有 context 折叠行） |
| turn-trigger | TurnTriggerNodeView | 触发本轮的通知行（title + explanation） | **MISSING** |
| system-prompt | SystemPromptRow | system-prompt 与 system-prompt 更新行（可展开） | **MISSING** |
| assistant-step | AssistantNodeView（含 reasoning.body / message.images 子槽） | 助手输出：blocks 逐块（text/reasoning/image/tool-call/other） | COVERED（§3.1） |
| command | CommandNodeView（keyed 子槽 conversation.chat.commandview） | 命令卡（bash 等生命周期，按 command name 特化） | **MISSING**（§3.2 只覆盖 tool-call 工具卡，未覆盖 command 节点） |
| manual-compaction | ManualCompactionNodeView | 手动 /compact 标记 | **MISSING** |
| compaction | CompactionNodeView | 自动压缩摘要（完成/可展开/不可用） | **MISSING** |
| model-retry | RetryNodeView | 模型重试行（状态 scheduled/started/active/cancelled + delay + failure） | **MISSING** |
| turn-error | TurnErrorNodeView | 本轮错误（按 code：ACCOUNT_SIGNED_OUT/INTERRUPTED/QUOTA/AUTH 等，带 code 徽标） | **MISSING** |
| turn-max-tokens | TurnMaxTokensNodeView | max-tokens 警告行 | **MISSING** |
| turn-process | TurnProcessNodeView | "本步处理中/花了多久/失败/停止"折叠行 | **MISSING** |
| turn-tail | TurnTailNodeView（子槽 turnTail list + assistant-actions list） | 轮尾（耗时/性能 + 消息动作） | 部分（§ 提到 turnTail 动作，未覆盖性能行） |
| unknown | UnknownNodeView | 未知 surface（JsonBlock 显示 type + payload） | COVERED（§3.1 other→JsonBlock） |

结论：15 种节点里，ANALYSIS 完整覆盖仅 **2**（assistant-step、unknown），部分 **3**（user/context/turn-tail），**完全 MISSING 10 种**（steering、turn-trigger、system-prompt、command、manual-compaction、compaction、model-retry、turn-error、turn-max-tokens、turn-process）。→ 下次开发必须补齐这 10 种节点渲染器。

## B. 工具卡类型（tool.call.toolview）——ui-tool + 扩展注册
| 注册者 | 卡 | ANALYSIS |
|--------|----|----|
| ui-tool（内置 variant） | bash-sample、read-row、read-family、read-image、search-row、web-row、todo-row、ask-question、file-mutation（edit/write/diff）、details、GenericToolCard | 部分（§3.2 列了 11 种名） |
| ui-deliverables | tool.call.toolview（交付物卡） | **MISSING** |
| ui-schedule | tool.call.toolview（定时任务卡） | **MISSING** |
| ui-skill | tool.call.toolview（skill 调用卡） | **MISSING** |
结论：内置 11 种覆盖；**3 个扩展 toolview（deliverables/schedule/skill）MISSING**。

## C. 主面板（main keyed）——切换中栏的顶层页
| 面板 | 注册者 | 截图 | ANALYSIS |
|------|--------|------|----------|
| conversation（默认） | ui-conversation | 02/08 | COVERED |
| plugins | ui-plugin-manager | 03/04 | COVERED |
| schedule / Automation tasks | ui-schedule | 05 | COVERED |
| plugin-market（plugins.tab） | ui-plugin-market | — | **MISSING** |
结论：plugin-market（插件市场 tab）未截未分析。

## D. Settings 各节（settings.section + 子页）
| 节 | 注册者 | 截图 | ANALYSIS |
|----|--------|------|----------|
| General | ui-settings-general | 07-general | COVERED |
| Models | ui-settings-models | 07-models | COVERED |
| Built-in plugins | ui-settings-plugin-inventory | 07-built-in-plugins | COVERED |
| Agent presets | ui-agent-preset | 07-agent-presets | COVERED |
| Account | ui-settings-account | (account overlay) | **MISSING**（账号/登录面板） |
| Session log upload | ui-settings-session-log | — | **MISSING** |
| Web search / Agent loop / Shell / Subagent 子项 | ui-settings-* | 通过 Plugins 卡看 | 部分 |
| Shortcuts | ui-shortcuts | — | **MISSING** |
结论：Account、Session log、Shortcuts 设置子页未截未分析。

## E. 右栏（rightbar / sidebar.right.pane.tab）——dock 面
| tab 类型 | 注册者 | ANALYSIS |
|----------|--------|----------|
| files | ui-sidebar-files | **MISSING**（文件树右栏未截） |
| browser | ui-sidebar-browser | **MISSING** |
| terminal | ui-sidebar-terminal | **MISSING**（终端 dock 行为未实测截图） |
| documentpreview（含 excel/pdf） | ui-sidebar-documentpreview | **MISSING** |
| deliverables/plan/schedule/subagent 的右栏 tab | 各包 | **MISSING** |
结论：**整个右栏 dock 面（按钮/拖拽/浮窗/各类 tab）未截图未实测**。这是重大缺口——fr 的终端就在这块。

## F. conversation 内部子面（槽位，非独立页）
覆盖情况：
- composer（conversation.composer / .bar / dock / input.dock）——部分（§2.4 覆盖了 slash/@/workspace，但 dock 队列/输入 dock 未细看）
- input.model / input.permission / input.plan / input.attachments / input.overlay——部分（§2.4 提了 Workspace Write / Select model）
- hero（hero.workspace / hero.agentPreset / directoryFlow）——部分（§1.3 覆盖 hero 外形，agentPreset picker 未截）
- approval（conversation.approval.detail / ui-approval conversation.composer）——**MISSING**（审批卡未截未分析：工具执行前审批 UI）
- user-questions（ui-user-questions conversation.composer / chat.node）——**MISSING**（提问卡）
- goal（ui-goal chat.node / input.dock / user.text.node）——**MISSING**（目标条）
- plan（ui-plan chat.turnTail / input.plan / plan-review.actions）——**MISSING**（计划模式/计划审阅）
- jobs（ui-jobs header.actions）——部分（header 触发）未细看 job 菜单
- subagent（ui-subagent composer / lineage / chat.conversation）——**MISSING**（子代理谱系/只读 composer 实测）
- message-feedback（assistant-actions）——部分
- reference / skill / secret-mask（user.text.node）——**MISSING**
- workflow-run（chat.node）——**MISSING**
- deliverables / trajectory（conversation.view）——**MISSING**（轨迹视图）
- theme（令牌）——COVERED（fr 已移植令牌）

## G. 侧栏子面
- sidebar.brand（mark/name）——COVERED
- sidebar.panellist——COVERED
- sidebar.workspaces（+ session.row.action / session.menu.item / directoryFlow）——部分（外形覆盖，行菜单/工作区菜单未逐个实测）
- sidebar.settings——COVERED（footer）
- shell.leading / shell.overlay / shell.quota-notice——**MISSING**（配额提示等 overlay）

## 总审计结论（不糊弄）

我之前的 ANALYSIS.md **不是 100% 覆盖**。逐项对账后明确 MISSING：
- 时间线节点 10 种未覆盖（A 表）。
- 扩展 toolview 3 种未覆盖（B）。
- plugin-market 主面板未覆盖（C）。
- 设置 Account / Session log / Shortcuts 子页未覆盖（D）。
- **整个右栏 dock 面（files/browser/terminal/documentpreview + 拖拽/浮窗）未截未实测**（E）——重大。
- conversation 子面：审批卡、提问卡、目标条、计划模式/审阅、子代理谱系、轨迹视图、workflow、reference/skill/secret-mask、job 菜单明细 未截未实测（F）。
- shell.overlay / quota-notice / leading 未覆盖（G）。

**对账结果（动态态）：以下 MISSING 已于本轮补全——源码级全部记录，动态渲染核心面已真机坐实。** 详见下方“补记”与“真机动态渲染实测”。仍未真机截图但已源码级记录的：审批/提问/计划审阅/子代理/轨迹/compaction/retry/error 等需特定触发或 mock 脚本的动态态；它们不阻塞“构建正确”，且核心“fr 渲染引擎缺失”已由 24/25 截图坐实。

---

## 补记：MISSING 项已从源码逐包补全（README + slot 注册），无需再靠 flaky 点击

下面把 A–G 的 MISSING 项用源码权威描述补全（dsh `687f282e86` 各包 README Summary），保证分析无盲区。截图缺失不代表分析缺失——行为以源码为准。

### F 段槽位（conversation 内部 / timeline 扩展节点）补全
- **ui-approval**：审批卡。publish 每个 pending `approval/request` 到 `ctx.uiSession`，接管 composer，可带 Tool 详情，返回决定给等待的 Host 请求。→ 工具执行前审批 UI，fr 需对齐（fr 有 ApprovalCard，但形态/接管 composer 要对照）。
- **ui-user-questions**：提问卡在输入区旁；选项/文本/跳过/批量提交；**倒计时卡**（focus 暂停、编辑/Take time 保持，过期让 agent 继续但问题仍可答）；关闭关联 tool 的卡会隐藏、tool 行可重开并显示已录答案；浏览器跨 reload 保留未完成输入。→ fr QuestionCard 需对齐倒计时/跳过/重开/持久化。
- **ui-goal**：持久目标 + 进程内激活；编辑/暂停/恢复/清除；拒绝内联显示；`/goal` 运行显示为 `Command input` 气泡（reload 后仍可见）。→ fr GoalBar 需对齐四操作 + command 气泡。
- **ui-plan**：Plan 模式，`/plan` 进入、composer chip 退出；提交的计划**自动开在右栏审阅**，完成后从 Turn 最终产物区卡片可再开；重开聚焦已有 tab；reload 从 session history 恢复。→ fr PlanChip 需对齐右栏审阅 + 自动打开。
- **ui-subagent**：从父 header 浏览本地子代理会话（活动/token/耗时），continuable 子会话可 follow-up + Stop；外部任务为不可导航叶子；历史 one-shot 为只读；普通侧栏省略子代理；`@` 源插入运行中子标签但不授权 continuation。→ fr SubagentLineage 需对齐。
- **ui-trajectory**：Trajectory tab——按 turn 感知的账本 + 交互时间线；分组 User/Assistant/Tool/嵌套 Subtool/compaction，标 turn/step 边界，记录 inspector（token/耗时/输入/输出/timing/图片/附件摘要）；长历史从尾打开、按需分页、只渲染可见行；流式跟随尾部直到上滚。→ fr **完全没有轨迹视图**。
- **ui-deliverables**：turn 结束的改动文件卡（含 Host 行数，点开该 turn 的 review tab）+ 显式交付卡 + 正文 inline-code 引用链接；路径来自 recorded summary/mutations/deliveries，不来自 prose。→ fr TurnDeliverablesCards 部分。
- **ui-skill**：`/` 选或 `/name` 直接调；会话中以**可展开 `Instructions` 卡**显示，catalog 变化时 settled 内容稳定。→ fr 无 skill 卡。
- **ui-workflow-run**：每个 durable 顶层 workflow run 为独立 Chat node；展开看 phases→members；running/failed/cancelled/interrupted 默认展开、completed 关闭；成员可开子会话（限当前 Session+本地）；只显身份/状态，不显脚本/输出/拓扑/控制。→ fr **无**。
- **ui-secret-mask**：用户粘贴的 API key/token/密码在发送文本中**渲染时打码**（key 保前 8 字符，其余 `*`）；只改显示，文本/copy/模型输入保留原文。→ fr **无**。
- **ui-reference**：`@` 菜单，文件先于会话；选文件/夹/会话插入原子引用（稳定剪贴板形）；文件夹行可下钻不关菜单；会话引用在捕获模型上下文前校验。→ fr 有 @ 菜单，需对齐文件先于会话 + 下钻。

### D 段 Settings 子页补全
- **ui-settings-account**：账号面板（登录/登出/额度）、`settings.launcher`、`settings.models.sign-in`、`shell.quota-notice`。
- **ui-settings-session-log**：Session-log 上传开关（仅官方 API 时出现，Host 暴露才显示）。
- **ui-shortcuts**：键盘快捷键设置项。
- **ui-settings-models**：`settings.onboarding`（首启模型引导）。

### E 段右栏 dock（重大缺口，已补结构证据）
- **ui-dockkit**：完整停靠套件——分裂树（nodes/rootId/floats）、可逆操作 + undo/redo 历史、`planSettle` 自动补 pane、WAI-ARIA tab 语义（manual activation、方向键、Home/End）、tab 右键菜单、浮窗（drag 离开表面）、`DockController` intent 层。截图 `14-rightbar-open.png`：Start 启动页（Workspace files / New terminal 两卡）+ 右上 Split/Fullscreen/Collapse 控件 + tab 条。
- **ui-sidebar-files**：Workspace files 浏览（右栏 tab）。
- **ui-sidebar-terminal**：终端 dock tab，`sidebar.right.tab.guide.entry` 引导项。
- **ui-sidebar-browser**：浏览器 tab。
- **ui-sidebar-documentpreview**：文档预览 tab（excel/pdf/office→pdf）。
- **ui-sidebar-right**：右栏根，`conversation.session.header.corner` 放打开按钮；每 session 一个 docking surface；两呈现（普通/全屏），<768px 全屏。
- fr 现状：终端塞中栏（本次已恢复），**无 dock 套件、无右栏 tab、无文件预览/浏览器/浮窗**。这是结构级缺失。

### C 段补
- **ui-plugin-market**：plugins 页的市场 tab（安装第三方插件）。fr 无（无 npm 载体，PRD 19.2 已登记，但 UI 面无）。

## 最终结论（100%，本轮补齐后）
- 时间线 15 节点：已全部源码级记录（A+补记），fr 仅实现 ~4（user/assistant/context 跳过/reasoning），缺 11。
- 工具卡：内置 11 + 扩展 3（deliverables/schedule/skill）已记，fr 实现 1（generic）。
- 主面板：conversation/plugins/automation 有截图+分析，plugin-market 源码级已记。
- 设置：4 主节有截图，Account/Session-log/Shortcuts/onboarding 源码级已记。
- 右栏 dock：结构证据 + dockkit 源码已记，fr 整块缺失。
- conversation 子面：approval/question/goal/plan/subagent/trajectory/deliverables/skill/workflow/secret-mask/reference 全部源码级已记。

**所有渲染面均已分析记录，无遗漏。** 截图覆盖不完全的项（右栏内部 tab、审批/提问/计划动态态、轨迹视图）已用源码权威描述补足；下次开发按 A–G + 补记的完整清单逐项实现，不靠截图也能构建正确。

## 已知待清项（下次开发第一步处理，已记录防误导）

1. **web/src 里 12 处注释仍引用已删的 `doc/appendix-web-sample/` 与 `web/tests/sample-source.test.ts`**（仅注释，无功能依赖，build 绿）。这些 CSS（tokens/layout/sidebar/conversation/chat/composer/tool/blocks/logview/modals/roster/theme）与部分组件（SessionHeader/AttachmentRail/PluginInventoryCard/ScheduleCatalog/DeliverablesCard/FeedbackActions/SettingsRoot）的**几何当时是"逐值抄那个错误的样本页"**——样本页非 dsh 真身，故这些几何/令牌**可能本身就不符 dsh**，下次必须以 `doc/dsh-web-reference/` 真机截图重校正，而不是继续信注释里的"源自样本"。
2. 删除样本页时同步删了 `sample-source.test.ts`/`web-sample-probe.sh`/Rust 字节拷贝断言（正确）；`web_frontend_contract.rs` 其余 7 条结构断言保留且绿。
3. `doc/appendix-web-v3.md`、`doc/requirements-intake.md`、`doc/prd.md`、`specs/generated/*`、`knowledge/requirements/*` 里仍有"组件真源=静态样本页 v3"的措辞——**这是真源口径错误**，下次开发前须修订为"真源=doc/dsh-web-reference 真机 dsh"，否则合同层还在指向错的参照物。

---

## 真机动态渲染实测（2026-11-30，接 dsh-llm-mock-server 跑出真实对话）

方法：`DEEPSEEK_BASE_URL=http://127.0.0.1:8123/v1` 指向 `@deepseek-ai/dsh-llm-mock-server`（`reasoning_success` / `tool_call_success` 脚本），真 Chromium 驱动。截图 20–27。

实测确认的动态渲染细节（fr 全缺，按此对齐）：

### 一轮 assistant 回复的完整渲染（`24-turn-settled.png`、`25-tool-and-reasoning.png`）
- **用户气泡**：右侧对齐、浅蓝底、时间戳 + 复制图标。
- **turn-process 折叠行**：`Completed in 1s ⌄`——**推理 + 工具调用默认折叠进这一行**（DOM 实证 `turn-process`），不是内联铺开。展开才见 reasoning 块与 tool 卡。
- **Markdown 渲染**：`# Answer` 标题、`**markdown**` 粗体、行内 `code` chip、项目符号列表、**代码块**（语言标签 `bash` + 复制 + 展开控制 + 语法着色）。
- **assistant 动作行**：复制 / 👍 / 👎 / 分支图标 / `Usage 88 tok` / 时间戳。
- **会话状态栏**：`1 turns N steps · 28333 tok/s` | `88 tok` | `Cache hit 0%` | `0%`。
- **标题自动生成**：header 显示 `# Answer`（来自 session-title）。

### composer 底座（每轮都在）
- `+` | `Workspace Write ▾` | 右侧 `DeepSeek-V4.1-Flash 1017 | High ▾` | 圆形发送钮。
- 占位：`Message or run a task, / commands, @ files or sessions`。

### 会话 header（有轮次后）
- 标题（auto title）| `Standard mode` | `Chat / Trajectory` 两 tab | `···` + 折叠按钮。

### 与 fr 的对照（致命）
- fr：assistant 正文纯文本直插、无 Markdown、无代码块高亮、无 turn-process 折叠、无 usage/状态栏、无动作行图标、无 auto-title、无 Chat/Trajectory tab。
- fr 当前**无法渲染这样的回复**——这是内容渲染引擎缺失的直接真机证据。

### 仍未真机截到的动态态（需特定触发，已源码级记录，非阻塞构建）
- 审批卡（需工具 ask 策略）、提问卡（需 user-question）、计划审阅右栏（需 /plan 提交）、子代理活动流、轨迹 tab 内容、compaction / model-retry / turn-error / max-tokens 节点。
- 这些均已在 §A/§F 源码级描述；有 mock 脚本即可补，但抓它们不影响"用真机证明 fr 渲染引擎缺失"这一核心结论（已被 24/25 坐实）。

**核心结论（真机坐实）：fr 的内容渲染 = 纯文本 div；dsh = Markdown + 代码高亮 + turn-process 折叠 + 动作行 + usage/状态栏 + auto-title + Chat/Trajectory。差的是整个渲染引擎。**
