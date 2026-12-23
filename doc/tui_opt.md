# fr-tui 与 pi TUI 差距清单（opt.md）

- 审计日期：2026-12-17（含当日二次深挖：G-07）
- 审计对象：当前工作树 `crates/fr-tui`（提交 `d20ce02` 之后；原 45 项清单由 `1ce3f7e` 及后续提交大幅收敛）
- 对照基线：本机 `pi v1.10.0`（`/usr/local/bin/nodejs/bin/pi`），源码 `~/project/reference/agent/pi`
- 方法：
  1. 在 tmux 中实机启动 pi（`TERM=xterm-256color`，本地 mock OpenAI-compatible SSE 端点，mock 模型 `mock/mock-1`），逐项操作并 `tmux capture-pane -p -e` 留屏观察；
  2. 阅读 pi 源码 `packages/tui`、`packages/coding-agent` 与 `packages/coding-agent/docs`；
  3. 在 tmux 中实机启动 `target/debug/fr tui`（本地 mock DeepSeek Messages SSE 端点）对照当前画面；
  4. 逐项核对当前 `crates/fr-tui/src` 代码与测试。行号以当前工作树为准。
- 本轮只更新本文件，不修改 `crates/fr-tui` 代码或测试。

> **2026-12-22 状态更新（续）**：PRD §23 决策 149 又落地 LaTeX/Mermaid 渲染、OSC 7501 程序状态与终端 OSC 8 点击打开、VT 私有模式扩展、子代理 steer/follow-up 交付与交付状态、resume picker 会话删除（Ctrl+D 确认）；`regular` 主屏逐行 scrollback 文档模式、实时逐块 OSC 8/OSC 133 仍为后续，终端内联图片按决策 54 不做。决策 150 再补 G-08 `/tree` 标题编辑/过滤/折叠、G-09 question 居中自适应卡片、G-25 子代理中断二次确认；workflow 可视化仍为 `/workflows` 列表/详情 overlay（无 DAG 图）。
> **2026-12-23 状态更新**：PRD §23 决策 151 以插件化架构落地全屏 Workflow Studio：`fr-tui` 仅提供通用 `tui-view` surface host（无 workflow 代码），`fr-commands` 仅提供通用 endpoint-backed 动态命令，`fr-workflow-ptc` 保持纯引擎（方法 0–8 + obs 记录），新增 `fr-workflow-library`（脚本库与 `/<name>` 命令，五入口）与 `fr-workflow-studio`（TUI-only surface/折叠/控制/保存）；保留 Board/Timeline/Graph + Inspector、层级退出栈、冷回放、pause/resume/restart/stop/save 与 5Hz 帧上限/释放/CPU/RSS 门槛。
>
> **2026-12-22 状态更新**：本清单是 2026-12-17 的差距审计快照，亦为 `.planning/2026-12-17-tui-parity-opt/` 的输入。此后 PRD §23 决策 108–135 已批量落地大部分 G 项：G-01（选区/copy-on-select/Shift 选区）、G-02（Question Other 完整编辑器）、G-03/04（输入几何/外部编辑器）、G-05/06（滚动/内联搜索高亮）、G-07（运行中 steer/follow-up/队列取回）、G-08/09（resume/tree/picker/改动层交互）、G-10/11（旧卡可展开/专用工具渲染器）、G-12/13/14/15（预览/思考/Markdown/附件卡）、G-16/17（交互式 settings/theme/hotkeys/帮助）、G-18/19/20（footer/状态/toast/补全）、G-21/22/23（终端能力/模式/attach VT）、G-24（审批交互）、G-25（子代理面板/实时进度）均已实现并有钉测；剩余项以 PRD 决策记录与 `.planning/2026-12-17-tui-parity-opt/` 为准。下文「当前剩余差距」保留作原始审计依据，不再代表当前未完成清单。

---

## 0. 摘要

原 2026-12-14 的 45 项清单已经**不再是当前状态**：

- **12 项已修复**：输入共享折行布局、视觉行上下移动、grapheme 编辑、粘贴折叠/路由、Ctrl+C 草稿保护、滚轮坐标命中、审批卡片溢出、凭证输入框、子代理 composer、CSI 2026 同步输出等；
- **1 项未修复**：内联图片（仍为文本占位符）；
- **32 项部分修复**：原来的 P0 级光标错位、粘贴写错输入框、信息面板滚不到底已经关闭，但多数能力只做到“有入口”，交互深度、视觉层次、可发现性和会话/设置工作流仍明显落后 pi。

当前剩余差距归并为 **25 项**（**P0：0，P1：10，P2：15**）：

| 优先级 | 含义 | 代表问题 |
| --- | --- | --- |
| P1 | 高频交互或核心体验差距 | G-01 无选区/拖拽复制；G-02 Question Other 不是完整编辑器；G-05 transcript 滚动导航原始；G-06 搜索只跳块不悬浮高亮；G-07 运行中输入/队列/可修改性（steer/follow-up、Alt+Up 取回、中断回填）；G-10 旧工具卡无法展开；G-11 工具结果仍是通用纯文本；G-16 无交互式设置/主题；G-17 键位/帮助/启动信息弱；G-25 子代理 UI/交互简陋 |
| P2 | 视觉、发现性、终端能力与长尾体验 | G-03/04 输入视觉与外部编辑器缺陷；G-08/09 会话选择与覆盖层；G-12~G-15 预览/思考/Markdown/用户消息；G-18~G-23 页脚、状态、补全、终端能力、主屏模式、terminal attach；G-24 许可/审批窗口与 pi 不同构且交互细节不足 |

一句话结论：**fr-tui 已经补齐“键盘能操作、内容能显示”的基础骨架，但离 pi 的“可探索的界面系统”还差一层**：pi 的组件有统一焦点/鼠标/滚动/悬浮/选择/主题/设置抽象，fr-tui 大多仍是每个模态、每个面板各自手写一套，很多能力只在最新一项或某一种入口上成立。

---

## 1. 本轮 pi 实机观察记录（v1.10.0，tmux 110x34）

> 以下均为实机看到的行为；pi 源码细节另在各项中引用。

| 场景 | 实机观察 |
| --- | --- |
| 启动 | 顶部 logo + `v1.10.0` + 一行键位提示（`escape interrupt · ctrl+c/ctrl+d clear/exit · / commands · ! bash · ctrl+o more`）；提示 `Press ctrl+o to show full startup help and loaded resources.`；显示环境警告（No models / tmux extended-keys off）；底部两行页脚：`/tmp/pi-demo` 与右侧 `mock-1 • medium`，下一行 `↑1.0k ↓321 R200 CH16.2% $0.002 1.2%/128k (auto)` |
| Ctrl+O 启动帮助 | 在顶部展开完整启动帮助，逐行列出 `escape to interrupt` / `ctrl+c to clear` / `ctrl+c twice to exit` / `ctrl+d to exit (empty)` / `ctrl+z to suspend` / `ctrl+k to delete to end` / `shift+tab to cycle thinking level` / `ctrl+p` 模型循环 / `ctrl+l` 模型选择 / `ctrl+o` 展开工具 / `ctrl+t` 思考 / `ctrl+g` 外部编辑器 / `alt+enter` 排队 follow-up / `alt+up` 编辑队列 / `ctrl+v` 粘贴图片等 |
| `/` 命令菜单 | 输入行上方弹出 5 行菜单，带 `(1/26)` 计数；每项有命令名与说明，当前值以 `<level> — ...` 或 `<provider/model> — ...` 动态显示；选中项洋红箭头 + `→` |
| `@` 文件菜单 | 输入 `@` 后列出 `→ README.md    README.md`，路径搜索是递归文件搜索（源码用 `fd` 并尊重 `.gitignore`） |
| `/settings` | 在 transcript 下方内联显示 32 项设置（`(1/32)`），每项名称 + 当前值（`true/false/0/...`），底部选中项说明：`Automatically compact context when it gets too large`；提示 `Type to search · enter/space to change · escape/ctrl+c to cancel`；输入 `theme` 可过滤到 Theme / Default thinking level per model |
| 主题选择 | 内联列表：`system`（带 ✓，说明 `Theme created from your terminal's colors`）、`automatic`（`Use separate themes for light and dark terminal appearance`）、`dark`、`light`；提示 `enter to select · escape/ctrl+c to go back` |
| `/hotkeys` | 在 transcript 中以带边框的表格按分类列出所有当前绑定：`Movement`、`Editing`、`Other`、`Application` 等；键位从当前 keybindings 生成；长列表可滚动，右侧有滚动条 |
| 对话流 | 用户消息 `hello` 带背景块；assistant 先显示思考文本，再显示 Markdown（粗体/斜体/`inline code`/链接 + `(url)`/有序列表/引用竖条/```rust 代码块/带框表格）；流式时编辑器上边框嵌入 `── ⠙ Working ───`；结束页脚累积更新 token/cache/cost/context |
| Ctrl+T | 切换 thinking 区块可见性；隐藏后不是消失，而是显示 `Thinking...` 标签（源码 `hiddenThinkingLabel`，并支持鼠标点击单块切换） |
| `tool` 工具调用 | transcript 显示 `read README.md`；Ctrl+O 切换全部工具输出展开/折叠，并在底部出现瞬时提示 `Tool output: expanded`；收起后只留 `read README.md`；展开后显示 README 内容 |
| 队列/中断 | 运行中按 Enter 输入第二条消息：编辑器上方显示 `Steering: queued followup` 与 `↳ Alt+Up to edit all queued messages`，上边框继续显示 spinner；按 Escape 中断后显示 `Operation aborted`，被排队的消息回到编辑器输入框 |
| `!` bash | `!echo hi && printf "a\nb\n"` 渲染为 `$ echo hi && printf "a\nb\n"`，下方缩进显示输出 |
| `/resume` | 在 transcript 下方内联打开（不是居中弹窗）：`Resume Session (Current Folder)`，右侧 `◉ Current Folder | ○ All  Name: All  Sort: Threaded`；搜索提示 `tab scope · re:<pattern> regex · "phrase" exact`；快捷键 `ctrl+s sort · ctrl+n named · ctrl+d delete · ctrl+p path · ctrl+r rename`；列表项带消息预览 `› hello`、条数 `10` 与时间 `4m` |
| `/tree` | 内联 `Session Tree`：`↑/↓ move · ←/→ page · ctrl+←/→ branch · ctrl+x copy · shift+l label · shift+t label time`，`filters ctrl+d/t/u/l/a · cycle ctrl+o/shift+ctrl+o`，带搜索输入；每行显示 `• [system] / • user: hello / • assistant: ...`，底部 `(10/10)` |
| 滚动/搜索 | 右侧 1 列滚动条（`│` 轨道 + `┃` thumb）；离开底部时底部居中显示 `↓ Jump to latest message · Ctrl+End`；搜索面板/滚动条/点击链接等由 `TuiAltScreen` 统一提供（`packages/tui/README.md`） |
| 主题与样式 | 编辑器上边框按 thinking level 着色（实机 medium 为青色）；假光标是反显块（`ESC[7m`），硬件光标默认隐藏；设置项选中行洋红，非选中值 dim |
| 项目信任（有 `.pi/settings.json` 等受保护资源时） | 启动显示全宽上下边界的 `Project trust` 选择器：标题 `Trust project folder?`、cwd、说明文案；选项 `→ Trust` / `Trust parent folder (...)` / `Trust (this session only)` / `Do not trust` / `Do not trust (this session only)`；底部 `↑↓ navigate  enter select  escape/ctrl+c cancel`；保存后提示需重启生效（`trust-selector.ts` / `/trust`） |
| 子代理（core/扩展边界） | pi core 未内置 subagent tool/面板；安装包 `examples/extensions/subagent/` 提供官方示例扩展（单/并行/链、流式工具卡、usage、展开折叠、abort 传播），需启用扩展；`packages/durable/test/examples/22-subagent-background.ts` 进一步演示持久后台 subagent 的 spawn/send/stop/status 与重启存活 |
| 鼠标 | `TuiAltScreen` 命中组件/覆盖层，滚轮按指针位置滚动最近 ScrollView 并可链式滚动，主键拖拽选择文本并默认 copy-on-select（OSC 52），OSC 8 链接点击打开，滚动条可悬停/拖 thumb/点轨道（README Mouse Input / TuiAltScreen 章节） |

---

## 2. 当前剩余差距（按影响面分组）

### A. 输入编辑器与焦点

#### G-01【P1】没有文本选区模型：拖拽选择、copy-on-select、选区复制/剪切缺失

- **现状**：
  - `crates/fr-tui/src/mouse.rs:35` `handle_mouse_outcome` 只处理 `ScrollUp/ScrollDown`、`Down(Left)`、`Moved`；`Drag`/`Up`/右键/中键全部走 `_ => MouseOutcome::None`（`mouse.rs:52-79`）。
  - `Model` 没有 selection/锚点状态；`crates/fr-tui/src/keys.rs:312` 的 `Ctrl+X` 固定复制“最后一个 Assistant 块”，不能复制用户选中的代码/工具输出/输入草稿。
  - 输入编辑器只能点击定位 caret，不能用鼠标或键盘（Shift+方向）扩展选区；终端原生选择又被 mouse capture 抢占，需要用户按 Shift。
  - `Ctrl+C` 的高优先级是“中断/清空/退出”，没有 pi 的“有选区时复制选区”的编辑器语义（pi 由 `tui.input.copy` + 屏幕级选择共同承担）。
- **对照 pi**：
  - `packages/tui/README.md` Mouse Input：主键拖拽选择文本，默认 `copyOnSelect` 通过 OSC 52 复制，选区可跨滚动区域、拖到视口边缘自动滚动扩展；
  - `packages/tui/src/components/editor.ts:711` 明确 let press/drag/release 留给屏幕级选择，`app.message.copy`（`core/keybindings.ts:64`）的说明就是 `Copy selection or last assistant message`；
  - 实机中 Ctrl+X 同时服务“复制选区或最后一条 assistant 消息”。
- **影响**：无法精确复制工具输出/错误堆栈/代码片段，是日常高频操作；当前只能选中最后一条回答或依赖终端 Shift 选择。
- **方向**：先做屏幕级选区模型（覆盖 timeline 渲染行与输入区行，维护锚点/焦点与滚动偏移），再接拖拽、copy-on-select、OSC 52、`Ctrl+X` 优先级；点击仍落到现有 caret/选项路由。

#### G-02【P1】Question 的 Other 输入仍是 append/pop，不是完整文本编辑器

- **现状**：
  - `crates/fr-tui/src/keys.rs:1915` `handle_question_key` 中 `editing_other` 分支只处理字符 `push` 与 `Backspace pop`（`keys.rs:2029-2036`），没有 Left/Right/Home/End/Delete、词级删除、undo、选区；
  - `crates/fr-tui/src/keys.rs:567` `handle_paste` 对 question Other 直接 `other.push_str(&text)`，不能插入 caret 位置，也不能折叠大段粘贴；
  - `QuestionDialog`（`model.rs:271`）没有 caret 字段；`draw_question` 只把光标画在末尾（`ui.rs:3709` 起），长回答无法改中间字符；
  - 与之相对，secret prompt、subagent prompt、picker filter、search query 都已有 caret。也就是说同一个 TUI 里存在四种文本输入实现。
- **对照 pi**：统一 `Input`/`Editor` 组件，任何对话框内嵌输入都继承完整编辑器与 `Focusable` 焦点/IME 光标标记（README Focusable 章节）；不存在“某个输入只能追加”的特例。
- **影响**：自由文本回答较长或需要修正时只能删到末尾重打；粘贴会落到末尾且无法检查插入点。
- **方向**：抽出可复用的单/多行输入状态（文本+caret+undo+paste 折叠）或至少让 Other 接入现有 `input_layout` caret 模型；把 `handle_paste` 改为按 caret 插入。

#### G-03【P2】输入区几何/视觉仍是固定 5 行、无假光标、无编辑器 padding/思考等级边框

- **现状**：
  - `MAX_INPUT_ROWS = 5`（`ui.rs:29`），高度始终 `layout(...).rows.len().clamp(1, MAX_INPUT_ROWS)`（`ui.rs:310-319`）；不随终端高度增长。输入超过 5 行时 `scroll` 只靠 caret 行计算（`ui.rs:583-620`），没有 pi 的上/下边框 `↑ N more` / `↓ N more` 隐藏行提示。
  - 输入区直接渲染行文本（`ui.rs:97` `input_row_spans`，高亮 `/command` 与 `@mention`），没有输入 padding 配置、没有当前行高亮、没有反显假光标；依赖硬件光标，默认直接显示终端原生光标。
  - 编辑器上下分隔线固定 dim（`ui.rs:573` 附近），没有 thinking level 颜色提示；footer 才有 `effort`。
- **对照 pi**：
  - `packages/tui/src/components/editor.ts:589-611` 按 `max(5, floor(terminalRows * 0.3))` 动态决定可见行；`renderTopBorder/renderBottomBorder`（`editor.ts:563-571`）用 `↑ N more`/`↓ N more` 显示隐藏行；
  - `editorPaddingX`、`outputPad` 可配置（`docs/settings.md`；实机 settings 列表）；`renderFakeCursor` + `CURSOR_MARKER`，默认隐藏硬件光标、显示反显块假光标（README Focusable / settings `showHardwareCursor`）；
  - 编辑器边框颜色用于 thinking level（实机 medium 为青色边框），`custom-editor.ts` 把状态指示嵌入上边框。
- **影响**：大终端下输入区仍只有 5 行；长草稿滚动时无隐藏行提示；光标样式/边框不提供模式反馈，视觉上像“文本塞进两条线之间”。
- **方向**：输入高度按终端高度动态上限（保留小终端降级）；在上下边框渲染隐藏行提示；引入可选假光标/硬件光标配置；把 thinking level 颜色接进 rule 渲染；提供 `editor-padding-x`/`output-pad` 配置。

#### G-04【P2】外部编辑器返回时强制进入 alternate screen，无视 `alternate-screen: false`

- **现状**：`crates/fr-tui/src/plugin_shell.rs:3514` `run_external_editor` 保存/恢复终端时无条件执行 `LeaveAlternateScreen` 和返回后的 `EnterAlternateScreen`（`plugin_shell.rs:3530-3548`），不读取 `alternate_screen` 配置。若用户配置 `alternate-screen: false`（main screen 模式），按 `Ctrl+G` 编辑一次后会被强行切进 alternate screen。
- **对照 pi**：`external-editor.ts` / TUI stop/start 对称恢复原渲染器模式；实机键位文档将 `app.editor.external` 作为正常应用动作描述，不应破坏当前 tuiMode。
- **影响**：确定性模式缺陷，且会丢失 main-screen 下的滚动上下文。
- **方向**：把 `alternate_screen`（以及后续可能的 tui mode）传进 `run_external_editor`，按协商结果对称 leave/enter；补一个 `alternate-screen=false` 的返回模式测试。

---

### B. 交互、鼠标、滚动、搜索与会话导航

#### G-05【P1】transcript 滚动/导航仍偏原始：PageUp/PageDown 只走 5 行、无 timeline 滚动条、无点击跳底

- **现状**：
  - 全局 `PageUp`/`PageDown` 固定 `scroll_by(±5)`（`keys.rs:355-362`），在 34 行终端上一页只动 5 行；没有半页、逐行滚动绑定，也没有 `Ctrl+Home/End` 跳顶/跳底（`Home/End` 属于输入编辑器）。
  - timeline 没有滚动条（`render_scrollbar` 只在 job/file/info/terminal/subagent/plan 预览中调用，`ui.rs:2671/2725/2780/2928/2988/3615`）；`render_timeline`（`ui.rs:1365`）本身不画滚动条。
  - 离开底部后只有活动行文本 `scrolled up · PageDown to follow`（`ui.rs:551-559`），没有 pi 底部居中、可点击的 `↓ Jump to latest message · Ctrl+End`。
  - 预览面板有滚动条和 `first-last/total %` 状态行，但滚动条只是装饰，不能拖 thumb/点轨道/悬停；没有 ScrollView 的链式滚动。
- **对照 pi**：
  - `TuiAltScreen` 的 `ScrollView` 支持 `follow: "end"`、`overscroll: "chain"`、滚动条 hover/thumb drag/track click（`packages/tui/README.md:143-163,755-760`）；
  - keybindings：`tui.altScreen.pageUp/pageDown`、可选 `halfPageUp/halfPageDown/lineUp/lineDown`、`top`（Ctrl+Home）、`bottom`（Ctrl+End）；实机离开底部时底部居中显示可点击跳底条；
  - 实机 `PageUp` 按整页移动，右侧滚动条显示 thumb；`↓ Jump to latest` 与滚动条都在 transcript 右侧。
- **影响**：长对话回看速度慢且没有位置感；用户无法判断离底部多远。
- **方向**：把 PageUp/PageDown 改为按 viewport 高度翻页并增加可选半页/行滚动/顶底键；timeline 接入统一滚动条组件（至少可显示 thumb + 点击轨道跳转 + hover）；增加可点击的“回到底部”浮层提示。

#### G-06【P1】搜索是“块列表弹窗”，不是渲染后 transcript 的内联高亮搜索

- **现状**：
  - `Ctrl+Shift+F` 打开居中 `Search` 卡片（`ui.rs:3486` `draw_search_panel`），列出匹配摘要行，`Enter` 跳转并关闭覆盖层（`keys.rs:1738-1828`）。
  - `search.rs:64` 只扫描 `Model::blocks` 的原始行文本：工具参数/结果按原始串，reasoning 受 `show_reasoning` 影响，**流式中的 `stream` 不被搜索**；
  - 匹配大小写折叠用 `to_ascii_lowercase()`（`search.rs:104`），非 ASCII 大小写不匹配；
  - `reveal_selected` 只把视口滚到匹配 block 的起始高度（`search.rs:139`），不定位到匹配在渲染行中的精确位置，也不在 transcript 内绘制当前匹配/其他匹配的高亮；
  - 关闭搜索后没有“下一个/上一个匹配”的全局快捷键（需要重新打开），不能用 `Enter/Ctrl+G` 在面板内循环跳转；
  - 搜索命中数封顶 200（`search.rs:11`），超过后只有 `(truncated)` 标记。
- **对照 pi**：
  - 搜索针对渲染后的 transcript（`packages/tui/src/alt-screen-search.ts` / TUI README search 章节），面板显示可点击上/下箭头与快捷键说明，匹配在当前 transcript 中高亮，当前匹配与其它匹配样式不同；
  - 默认 `Enter`/`Ctrl+G` 下一个、`Shift+Enter`/`Ctrl+Shift+G` 上一个、`Esc` 关闭；搜索在滚动视口内跟随当前匹配；
  - 搜索面板不是居中模态，不遮挡整段对话。
- **影响**：搜索只能“定位到大概某段回复”，不能快速定位工具日志中的具体错误行，长输出排查效率低。
- **方向**：搜索对象改成渲染后的可视行/逻辑行映射（至少包含工具结果与流式尾部），保存匹配的 `(block, wrapped_row, column)`；在 timeline 渲染时对匹配区段反向/强调着色；增加 next/prev 键位并支持关闭后继续跳；修正非 ASCII 折叠。

#### G-07【P1·重点深挖】运行中的用户输入、队列与可修改性

> 2026-12-17 二次审计：用 pi v1.10.0 + 本地慢流 mock 模型在 tmux 中逐项实机验证，并同时追踪 pi 的 `interactive-mode.ts` / `agent-session.ts` / `agent-loop.ts` 与 fr-tui / fr-agent-loop 两侧源码。上一版只记了“队列 UI 只有一行、缺 Alt+Enter/Alt+Up”，没有下沉到输入提交、队列归属、取回、编辑、中断清理的完整状态机；本节把这部分补齐。

**A. pi v1.10.0 的精确行为（实机 + 源码）**

| 场景 | pi 行为 | 可见反馈 / 可修改性 | 证据 |
| --- | --- | --- | --- |
| 运行中继续在编辑器打字、移动光标、编辑，但未提交 | 编辑器保持活跃，不锁定输入；提交前不会进入队列 | 可自由修改；运行中 `Escape` 中止时当前未提交草稿也保留（作为 `currentText` 与队列一起合并回填；非运行状态且未提交文本时，`Escape` 不清空草稿文本，空编辑器双击才触发 tree/fork 动作） | 实机；`interactive-mode.ts:4845` 附近 `handleDequeue` 与 `5084` 附近 `restoreQueuedMessagesToEditor` 使用 `editor.getText()` 读取当前草案 |
| 运行中按 `Enter` | 以 **steering** 提交：`session.prompt(text, { streamingBehavior: "steer" })`；消息加入 steering 队列并清空编辑器 | pending 区显示 `Steering: <文本>`（只读摘要）；在“当前 assistant 响应及其工具调用结束之后、下一次模型响应之前”进入对话，用于中途引导当前任务；不是立即中断 | `interactive-mode.ts:3627-3639`；`agent-session.ts:2442-2490`；`agent-loop.ts:185-330`；`docs/usage.md:35-40` |
| 运行中按 `Alt+Enter` | 以 **follow-up** 提交：`session.prompt(text, { streamingBehavior: "followUp" })`；加入 follow-up 队列 | 显示 `Follow-up: <文本>`；等当前 run 的待办工作（工具调用、steering 等）全部结束后才继续，适合“这个任务做完再做下一件事”；非 streaming 时 `Alt+Enter` 等同普通 Enter | 实机；`interactive-mode.ts:4814-4843`（`handleFollowUp`）；`custom-editor.ts:148-156` |
| 压缩（compaction）期间提交普通消息 | 非扩展命令进入 compaction 队列（`queueCompactionMessage(text, "steer" / "followUp")`），压缩结束后按模式送达；扩展命令在压缩中可直接执行 | 同样进入 pending 显示（`Steering:` / `Follow-up:`）；`Alt+Up` 也会清空并取回 compaction 队列 | `interactive-mode.ts:3627-3634, 4818-4828, 5043-5062, 5105-5109` |
| 运行中按 `Alt+Up`（`app.message.dequeue`） | 调用 `restoreQueuedMessagesToEditor()`：清空**全部**队列（steering 先、follow-up 后，外加 compaction 队列）；将消息按数组顺序用空行 `\n\n` 连接，放在当前编辑器内容**前面**；编辑后可以重新提交 | 实机已复现：两条 Steering + 当前草案 `draft in editor` 合并为 `first steer\n\nsecond steer\n\ndraft in editor`；提示 `Restored 2 queued messages to editor`，队列清空，编辑器可继续编辑；无队列时提示 `No queued messages to restore` | 实机；`interactive-mode.ts:4845-4852, 5084-5103`；`docs/usage.md`、`core/keybindings.ts` |
| 队列项在 pending 区能否原地编辑 | **不能**：pending 区每一项是 `TruncatedText` 只读摘要（`Steering: ...` / `Follow-up: ...` + `↳ Alt+Up to edit all queued messages`），不接收编辑键 | 要修改只能：`Alt+Up` 取回全部到编辑器，或 `Escape` 中止并回填；队列内部保存完整消息文本，取回时用完整文本（不是 pending 的截断显示） | `interactive-mode.ts:5063-5082`（`updatePendingMessagesDisplay`） |
| 运行中按 `Escape` | 若正在 streaming：先调用 `restoreQueuedMessagesToEditor({ abort: true })`（清空队列并把 steering、follow-up 与当前编辑器文本合并回编辑器），再 `session.abort()` 中断当前 run | 实机已验证：运行中排队的 `queued to restore` 在 `Operation aborted` 后出现在编辑器里，不会随取消丢失，也不会自动重发，用户可改完再按 Enter | 实机；`interactive-mode.ts:3319-3321, 5084-5101`；扩展侧 abortHandler 同样走这个入口（`2206, 2517`） |
| 已被 agent loop 取走/进入历史的用户消息 | 队伍在 `message_start` 时出队（steering 先查、follow-up 后查），成为会话历史 user message | 不再是 queued，无法在 transcript 中原地修改；只能接受它已进入当前会话，或用 `/tree` / `/fork` 回到之前分支 | `agent-session.ts:1208-1226` |
| 多条队列的次序与投递模式 | 展示时先 `Steering:` 后 `Follow-up:`；恢复时也是 steering 列表 + follow-up 列表依次合并；`steeringMode` / `followUpMode` 默认 `one-at-a-time`，可设 `all` 一次投递多条 | 每次只送达一条 steering/follow-up，避免多条同时打断；设置可在 `/settings` 的 Steering mode / Follow-up mode 调整 | `docs/settings.md`；`agent.ts:255-340`；`agent-loop.ts` 每轮 poll 逻辑 |

**B. 当前 fr-tui 的对应行为（代码逐路径核对）**

1. **运行中草稿编辑**：编辑器本身没有 running 锁定，用户仍能打字、移动光标、编辑（与 pi 相同）；`Enter` 走 `submit()`（`keys.rs:387`）→ `submit_prompt`（`plugin_shell.rs:7058`），提交成功后清空输入并加入本地队列预览。**这部分没有问题，问题在提交后的队列语义。**
2. **只支持一种运行中提交，且固定为 steer**：`submit_prompt` 只在 `!running` 时调用 `METHOD_FOLLOWUP`，`running` 时一律调用 `METHOD_STEER`（`plugin_shell.rs:7067-7070`）。没有运行中 follow-up 手势；`Alt+Enter` 当前是换行（`keys.rs:379`，由 `is_newline_enter` 统管），`Alt+Up` 当前是 transcript 用户消息跳转（`keys.rs:531-538`），不是队列取回。宿主侧其实已有 `METHOD_FOLLOWUP` → `InboxTarget::NextTurn`（`fr-agent-loop/src/plugin_shell.rs:1029-1056`）与 `CancelRequest.keep_inbox`（`plugin_shell.rs:917-922`），缺的是 TUI 端的交互与状态机。
3. **队列预览是单行、无模式/无提示，且本地只存首行**：
   - `QueuedPrompt` 只有 `{ id, text, claimed }`（`model.rs:199-208`），没有 `steer`/`followUp`/compaction 模式字段；
   - `Model::enqueue` 只写入 `text.lines().next()`（`model.rs:1968-1974`），本地预览无法看全多行内容；
   - UI 只渲染 `"{N} queued · {latest}"`（`ui.rs:722-733`），没有 pi 的逐项 `Steering:` / `Follow-up:` 标签，也没有 `↳ Alt+Up to edit all queued messages`（或等价动作提示）；用户不知道队列项是否可编辑、怎么取回、是哪一种提交。
4. **`/queue edit` 不是“取回编辑”，而且会用首行覆盖原内容并覆盖当前草稿**：
   - picker 选中后 `queue_edit_draft` 把整段编辑器内容替换为 `/queue edit <n> <queued.text>`（`plugin_shell.rs:4012-4024`），`queued.text` 只有第一行；当前未提交草稿被直接覆盖且无保存/恢复；
   - 提交后 `queue_notice` 发送 `INBOX_MUTATE` 的 `{kind:"edit", content:[{type:"text", text:<args>}]}`（`plugin_shell.rs:4095-4110, 4130-4160`），替换内容仍是单行/纯文本，**多行原始内容、附件块无法无损保留**；`claimed` 行在 picker 中被禁用；
   - 这只是逐条改 durable inbox，不是 pi 的“取回到编辑器、保留完整文本和当前草稿”的交互。
5. **中断路径会丢弃排队消息，而不是回填编辑器**：
   - `KeyAction::Interrupt` 只调用 `cancel_turn`（`plugin_shell.rs:5854-5856`），payload 仅有 `{ sessionId, cause }`（`plugin_shell.rs:7110-7119`），未设置 `keepInbox` → 宿主 `CancelRequest.keep_inbox` 默认 `false`（`fr-agent-loop/src/plugin_shell.rs:917-922`）；
   - `driver.cancel` 在 `!keep_inbox` 时调用 `self.inbox.clear()`（`fr-agent-loop/src/driver.rs:1245-1260`），`LoopInbox::clear` 依次 splice 清空 `NextStep` 与 `NextTurn` 两个队列（`fr-agent-loop/src/loop_inbox.rs:219-225`），产生 `outcome:"canceled"` 的丢弃动作；fr-tui 的 `apply_inbox_splice` 收到 canceled 后直接从 `model.queue` 删除这些行（`model.rs:1610-1660`）；
   - 因此 fr 里 `Esc` / `Ctrl+C` 中断会**清掉尚未消费的排队 prompt**，UI 不保留文本也不回填编辑器；已 admitted 的 user message 留在 transcript，未 admitted 的排队消息文本随之消失（除非用户事先记住）。这与 pi 的“Escape 先取回队列再 abort”正好相反，是当前最严重的行为缺口之一。
6. **缺失的测试**：fr 只有 `submit_targets_followup_when_idle_and_steer_when_running`（`plugin_shell.rs:7954-7972`）验证 idle/running 方法选择，以及 `/queue` 的 drop/edit/steer 单测；没有覆盖：运行中 follow-up、Alt+Up 取回顺序与当前草稿合并、多行/附件保留、`Esc` 中断回填、claimed 行跳过、队列为空提示、队列录入后立即取消的竞态。旧版 opt.md 没发现这一块，正是因为只看了“队列预览一行”与键位表，没有跟踪 `cancel_turn → driver.cancel → inbox.clear → 前端队列删除` 这条链。

**C. 影响**

- 运行中的输入虽然有入口，但**不能安全地修改、取回和取消**：想在执行中改主意只能靠 `/queue edit`（破坏首行外内容且覆盖草稿）或记住原文重打；按 Esc 中断更会把排队内容直接丢掉。对于长 prompt、多行指令、带附件提交的场景，这是数据丢失级别的体验问题。
- 与 pi 的差距不是“少一个快捷键”，而是**缺少完整的队列生命周期模型**：草稿（可编辑）→ 运行中提交（steer / follow-up 两种语义）→ pending（只读摘要 + 可发现入口）→ 取回（合并到编辑器、可改、可重发）→ 中断（回填后 abort）→ 已消费（进入历史不可改）。

**D. 修复方向（键位已按用户 2026-12-17 裁决照 pi 覆盖）**

1. **补齐队列数据模型**：`QueuedPrompt` 增加 `mode`（steer/followUp/compaction 或等价枚举）与完整内容/完整文本索引；本地发送时保存完整展开文本，冷会话/外部提交通过 `agent VIEW_INBOX`（`METHOD_VIEW_INBOX` 已存在，`fr-agent-loop/src/agent_service.rs:130`）或等价投影读取，不能只依赖 `text.lines().next()`。预览显示可截断，但取回必须使用完整内容。
2. **区分两种运行中提交（键位照 pi 覆盖）**：运行中 `Enter` 保持 steer；`Alt+Enter` 改为 follow-up（触发 `METHOD_FOLLOWUP`），不再作为换行；换行保留 `Shift+Enter` / `Ctrl+J`。`Alt+Up` 改为取回全部队列；原 transcript 用户提示跳转迁移到 pi 的 `Ctrl+Up`/`Ctrl+Down`（及 `Ctrl+Shift+Up`/`Ctrl+Shift+Down`）默认键。配置动作的默认 chord 同步与 pi 对齐，用户显式覆盖仍以配置为准；评估 `steeringMode`/`followUpMode`（one-at-a-time/all）是否跟随设置面。
3. **实现 `Alt+Up`（照 pi 默认，可配置覆盖）队列取回**：
   - 取全部未 claimed 的 pending 项（先 steering 后 follow-up，compaction 队列一并纳入），通过 `INBOX_MUTATE remove` 或宿主原子接口清理；
   - 按 pi 语义将取回文本按 `\n\n` 连接，**放在当前编辑器文本前面**，保留当前草稿；保留多行与完整文本；
   - 设置 caret 到末尾/合理位置、清 completion、入历史按既有规则；提示 `Restored N queued message(s) to editor` / `No queued messages to restore`；
   - 处理宿主拒绝（item 已 claimed/已消费）时不要丢本地消息，给出明确 notice 并重算剩余队列。
4. **修复中断路径**：`Esc`/`Ctrl+C` 运行中中断前，先按上式取回未消费队列到编辑器，再发 `CANCEL`；发送 `CANCEL` 时显式设计 `keepInbox` 与清理顺序（或增加宿主“cancel-with-restore”原子接口，避免取回与取消之间被 loop 消费/丢失）。最低验收：排队消息在 `Operation aborted` 后仍在编辑器，且不会被自动重发。
5. **重做 `/queue edit`**：不再把 `/queue edit n <首行>` 塞进主编辑器覆盖草稿；应取回完整内容到独立编辑/当前编辑器并保存原草稿（或提供“编辑此项”模态），保存时保留多行与附件块语义；`/queue drop|steer` 保留为管理面；`claimed` 行明示不可编辑。
6. **UI 与可发现性**：pending 区逐项显示 `Steering: ...` / `Follow-up: ...`（长文本截断但可看出条目数），加入 `↳ <key> to edit all queued messages` 提示；队列行数/模式颜色与活动行一致；多行/附件有指示。
7. **测试钉住完整生命周期**：单元/集成/tmux 慢流探针覆盖：运行中 Enter 只 steer、Alt+Enter follow-up、Alt+Up 取回全部并合并当前草稿、取回后改文重发、Esc 中断回填且不重发、多行/附件保留、claimed 项不取回、队列为空提示、与 compaction 队列共存；并补一条“取消路径绝不丢队列文本”的不变量断言。键位冲突已按用户 2026-12-17 裁决以 pi 覆盖；是否新增 wire/宿主原子取回接口在实施前单独评估。

#### G-08【P2】`/resume` 选择器与 `/tree` 会话导航能力落后

- **现状**：
  - `/resume` 是居中 Picker（`ui.rs:3296`），行两步信息：标题 + 相对时间 + id8 + `[fork]` 标记，仅列出当前 cwd 会话，`Ctrl+V` 可预览尾部（`plugin_shell.rs` resume picker 构建）；没有“当前目录/全部目录”范围切换、没有名称/正则/短语过滤模式、没有排序切换、没有 named-only 过滤、没有重命名/删除入口、没有路径显示切换。
  - 没有 `/tree` 会话树导航（分支、节点、标签、标签时间、折叠/展开、按工具/user/labeled 过滤、复制节点）；只有 `/fork` 的 checkpoint picker。
  - 选择器固定 `height = clamp(1, 24)` 居中卡片（`ui.rs:180-188`），2 行数据时也占 24 行并留大块空白；没有滚动条；无 hover/点击反馈（`mouse.rs` click picker 能确认但无 hover 样式）。
- **对照 pi**（实机 + 源码）：
  - 实机 `/resume` 内联显示：`Current Folder / All` 范围、`Name / Sort: Threaded`、`tab scope · re:<pattern> regex · "phrase" exact`、`ctrl+s sort · ctrl+n named · ctrl+d delete · ctrl+p path · ctrl+r rename`；列表项带消息预览、条数、时间，底部不是大块空白；
  - 实机 `/tree` 内联显示树节点、过滤器提示、搜索行、`(10/10)` 位置计数；
  - `packages/coding-agent/src/modes/interactive/components/session-selector.ts`、`tree-selector.ts`、`session-selector-search.ts`。
- **影响**：会话多了以后只能按标题模糊过滤当前目录；无法可视化分叉/回溯会话结构。
- **方向**：picker 改为按内容自适应高度的内联可滚动列表（至少不用固定 24 行）；给 resume 增加范围/排序/精确搜索/重命名/删除与消息预览；评估引入只读 session tree（dr 的 fork 语义仍需映射到 fr 的 `SESSION_FORK_SEED`）。

#### G-09【P2】覆盖层交互细节不统一：固定尺寸、缺少 hover/滚动条/通用 focus 栈

- **现状**：
  - `approval_overlay_rect`、`picker_overlay_rect`、`preview_overlay_rect` 等各自硬编码尺寸上限与居中（`ui.rs:180-219`）：picker 最高 24 行、approval 20 行、preview 28 行；question 仍是全屏 `Clear`（`ui.rs:3709`）。
  - `picker`/`question`/`approval` 没有滚动条；只有 preview 系列调用 `render_scrollbar`；
  - 鼠标只有 completion 行有 `Moved` 选中，picker/question/approval 行只有点击没有 hover/pressed 视觉状态；没有通用 `OverlayHandle`（show/hide/focus/unfocus/bounds/visible 回调），关闭与焦点恢复是各 handler 手写 if 链（`input_focus` 只是只读优先级表，`ui.rs:855`）。
  - 每个模态的滚动/提示/关闭逻辑分散，造成“有的面板有状态行/滚动条，有的没有”的不一致（`ui.rs` 中各 `draw_*` 实现可为例证）。
- **对照 pi**：
  - `packages/tui/README.md` Overlays：统一 `showOverlay(component, { width/height/minWidth/maxWidth/maxHeight/anchor/margin/visible })` 返回 handle，支持 hide/show/focus/unfocus/getBounds；百分比/anchor/响应式 visible；
  - 实机 settings/theme/resume/tree 都是内联组件，列表项有 hover/选中视觉、滚动条、计数与上下文快捷键；
  - `TuiAltScreen` 统一按坐标做组件/覆盖层命中与 mouse capture 焦点路由。
- **影响**：视觉上像不同年代拼出来的面板；小终端下固定高度/全屏清屏丢上下文；新增面板必须重写滚动/hover/点击/关闭逻辑。
- **方向**：引入通用覆盖层/列表组件层（几何、视口、滚动条、hover/selected、footer hint、focus 栈）；question 改为非全屏卡片或至少保留可滚动外层；为 picker/question/approval 加统一滚动条/位置提示；把关闭清理统一到焦点栈。

---

### C. 工具、消息与覆盖层内容渲染

#### G-10【P1】工具卡展开/折叠不可达：Ctrl+O 只切“最新一个”，旧卡无法展开，点击不生效

- **现状**：
  - `toggle_latest_tool`（`keys.rs:1167`）从后往前找到第一个可展开块（Tool/Context/Reasoning）就切换并返回；连续按 `Ctrl+O` 永远只切换同一个最新卡片，**旧工具卡/旧 Context 卡无法展开**（`/details collapsed|expanded|hidden` 在 `details.rs:463` 还被显式降级为 unknown，没有全局/按卡开关）。
  - `ToolCard::expanded` 注释写“Ctrl+O / click”（`model.rs:105`），但 `mouse.rs:216` `click_at` 只命中 completion、输入框、picker、question、approval、secret/subagent prompt，没有任何 timeline block 命中测试；**点击工具卡不会展开**。
  - 工具卡收起时只显示 `… N lines · ctrl+o expand` 摘要（`ui.rs:2065-2078`）；`Ctrl+O` 不是 pi 的“切换所有工具输出”，也不是“按当前选中卡展开”。
- **对照 pi**：
  - `tool-execution.ts`：每个 result 包在 `MouseRegion` 中，左键点击 `setExpanded(!expanded)`；`app.tools.expand`（默认 `Ctrl+O`）全局切换工具输出展开/收起；实机 Ctrl+O 后底部出现瞬态 `Tool output: expanded` 并展开/收起所有工具输出；
  - 实机工具卡收起时保留 `read README.md` 一行，展开后显示 README；`bash.ts` 收起保留末尾 5 行并提示 `... (N earlier lines, ctrl+o to expand)`。
- **影响**：回顾较早的工具输出必须依赖 `/export` 或滚回并且卡住；无法逐个检查和对比多次工具调用。
- **方向**：给 timeline 增加 block 行区间命中测试（把每块渲染矩形写入 frame geometry），支持点击 card header/body 切换；把 `Ctrl+O` 改为全局展开/收起开关（或至少可到达所有卡），并保留单卡切换；补收起态“N earlier/more lines”提示。

#### G-11【P1】工具渲染仍是通用纯文本，缺少 pi 的按工具 renderer/状态背景/高亮/图片

- **现状**：
  - `tool_argument_summary`（`ui.rs:1987`）仅对 bash/read/write/edit/grep/glob/web 提取首个字符串参数，其余取 JSON 第一个 string 值；未知工具直接显示 raw JSON 首行。
  - `tool_lines`（`ui.rs:2016`）只有 `marker + name + summary + elapsed` 一行头；结果展开是 `result_body`（`ui.rs:2232`）把结果按行截到 200 行、统一 dim 色、每行加两空格；没有工具专用布局，没有行号，没有语法高亮，没有错误/成功的背景块，没有 bash 输出保留末尾几行的收起预览，没有截断警告/完整输出文件路径，没有图片渲染。
  - `edit_diff_lines`（`ui.rs:2108`）只解析 `old_string`/`new_string`（不支持 edit 工具的 `edits` 数组多编辑），没有 write 的 diff、apply_patch/多文件 patch；行级 diff 外加简单公共前后缀反显，没有语法高亮。
  - 运行中工具仅在头部显示闪烁 marker + 耗时；没有 pi 的 pending/success/error 背景状态块（`toolPendingBg`/`toolSuccessBg`/`toolErrorBg`）。
- **对照 pi**：
  - `packages/coding-agent/src/core/tools/renderers/{bash,read,edit,write,grep,find,ls}.ts`：每个工具独立 `renderCall`/`renderResult`；
  - `read.ts`：按路径语言调用 `highlightCode`，展开显示完整高亮行、收起最多 10 行并给剩余行 + `ctrl+o to expand`；`write.ts` 对写入内容高亮；`edit.ts` 通过 `computeEditsDiff` 生成真实 diff 再走 `diff.ts` 的 `renderDiff`（行号、红绿、词级 `diffWords` 反显）；`bash.ts` 显示 `$ command`/工具标题、输出、截断信息、完整输出路径、图片；`tool-execution.ts` 用 `Box` + 状态背景色包裹内容；
  - 实机 `read README.md` 卡片的展开/收起和整体背景边框清晰。
- **影响**：工具结果是 fr-tui 最常看的区域之一，但现在错误、代码、日志都挤成同一种 dim 纯文本，难以扫读和定位。
- **方向**：为常用工具实现专用 renderer（至少要 read 行号+语法高亮、bash 命令/尾部预览/截断提示、edit 多编辑 diff、write diff）；工具卡加状态背景/边框；错误输出使用 error 色与原样错误文本；为图片结果预留组件边界（见 G-21）。

#### G-12【P2】只读预览面板仍偏原始：长行裁剪、无语法高亮/搜索

- **现状**：
  - `/files`/`/jobs`/子代理预览（`ui.rs:2671` `draw_job_output`、`ui.rs:2725` `draw_file_preview`、`ui.rs:2988` `draw_subagent_preview`）把原始 `lines` 直接 `skip/take` 后按 dim 文本绘制，没有 `wrap`，也没有水平滚动/截断省略号；超过宽度的日志、JSON、长路径直接不可见。
  - info panel（`ui.rs:2780`）已改为先 `wrap_lines` 再分页并画滚动条，但 file/job/subagent 没有同等折行治理；四者标题/footer 各自手写，文件预览没有行号/语法高亮/搜索/复制。
  - plan preview 有 markdown 渲染和滚动条（`ui.rs:3615`），但不支持搜索/折叠/代码高亮，与 pi 的 transcript 搜索体验不一致。
- **对照 pi**：
  - pi 的 transcript/工具结果本身支持滚动视口、搜索与匹配高亮；markdown/代码高亮在工具 renderer 中完成；滚动条/状态统一由布局组件提供。pi 没有 fr 这组 `/files` 面板，但“长行不丢、可滚动、可搜索”是其组件契约。
- **影响**：查看日志/文件尾部时关键字段被截断且无任何提示；无法搜索定位。
- **方向**：所有只读文本面板统一折行或提供横向滚动/截断省略号；接入行号、语法高亮（复用 G-14 的高亮器）、搜索；统一 preview 框架（标题/状态/滚动条/footer/关闭键）。

#### G-13【P2】Reasoning 隐藏后完全消失，无 `Thinking...` 标签，无逐块点击展开

- **现状**：
  - `block_lines` 对 `TimelineBlock::Reasoning` 在 `show_reasoning == false` 时直接返回空 vector（`ui.rs:1490-1496`），用户看不出这里曾经有思考内容；
  - 显示时 `reasoning_lines`（`ui.rs:1975`）只有一行 `Reasoning` + 每行 dim/italic 纯文本，不按 markdown 渲染；
  - 逐块切换只能通过 `toggle_latest_tool` 覆盖最新一个 Reasoning 块（`keys.rs:1180-1191`），无法点击旧块；`/details reasoning on|off` 仅全局开关。
- **对照 pi**：
  - `assistant-message.ts`：hidden 时渲染 `hiddenThinkingLabel`（默认 `Thinking...`）的斜体标签；每个 thinking run 包在 `MouseRegion` 中，左键点击切换该 run 的 override；显示的 thinking 用 `Markdown` + thinking 主题（italic）渲染；`Ctrl+T`（`app.thinking.toggle`）全局切换并支持扩展 transformer。
- **影响**：隐藏思考模式下一片空白；回看旧回复中的思考必须反复全局切换或只能看最新块。
- **方向**：隐藏时渲染可点击的 `Thinking...` 摘要行；timeline 加入块级鼠标命中；thinking 使用 markdown 渲染与专门样式。

#### G-14【P2】Markdown/diff 能力仍有限：词法高亮、无 LaTeX/Mermaid/OSC 8、diff 只覆盖简单 edit

- **现状**：
  - `render/markdown.rs:846` `code_line_spans` 是内置关键字表 + 简单字符串/数字/注释扫描，不是语言感知的语法高亮；没有 LaTeX 渲染、没有 Mermaid 渲染、没有 strikethrough 等 GFM 选项（`Options` 只启 `ENABLE_TABLES`）；
  - 链接在文本后追 `(url)`（`markdown.rs:534`），没有 OSC 8 超链接/点击打开；`Tag::Image` 被忽略（`markdown.rs:429,579`）；
  - diff 只支持 `edit` 的 `old_string/new_string` 行级 diff + 公共前后缀反显；没有 `edits` 多段、write 内容 diff、apply_patch/多文件；diff 内没有语法高亮/折叠/跳转；
  - 用户消息不走 markdown：`user_lines`（`ui.rs:1759`）按纯文本折行加 `› ` 前缀与背景色，不能渲染用户输入的列表/代码块/链接。
- **对照 pi**：
  - `packages/tui/src/components/markdown.ts` 支持 `highlightCode` 钩子（coding-agent 的 `theme.highlightCode` 调用真实语法高亮库）、`renderLatex`、Mermaid 模式（off/final/streaming）、`codeBlockIndent`、表格单元格 wrap、`hyperlink()` OSC 8、链接目标打印、`markdownTransformers` 扩展钩子；
  - `user-message.ts` 用 Markdown 渲染用户消息（带 `userMessageBg` 背景与 `preserveOrderedListMarkers` 等选项）；
  - `diff.ts` 的 `renderIntraLineDiff` 用 `diffWords` 对单个修改行做词级反显，工具 renderer 提供完整 diff 文本与路径。
- **影响**：代码片段/链接/数学/图表可读性低；diff 对 write/多段 edit 无效；用户长提示中的结构丢失。
- **方向**：接入语言感知高亮库（或至少扩展语言表）；markdown 链接输出 OSC 8 并提供点击打开；用户消息复用 markdown；edit/write renderer 生成完整 diff 并支持多段编辑；LaTeX/Mermaid 评估 PRD 范围后再定（见第 5 节）。

#### G-15【P2】用户消息与附件呈现仍粗糙

- **现状**：
  - `user_lines` 用整行背景色 + `› ` 前缀，续行只加两个空格，不支持用户输入 markdown（见 G-14）；没有消息时间戳/扩展 transform；
  - 附件在 `decorate_attachment_lines`（`ui.rs:1828`）只是把 `[image: ...]`/`[file: ...]` 改成 `▣` 高亮文本；没有附件卡片、尺寸/类型图标、预览入口；
  - 图片仍只作为 `ContentBlock::Known(Image)` 文本占位（`model.rs:2270`），没有内联预览。
- **对照 pi**：
  - 实机用户消息 `hello` 呈现为带背景的块；`user-message.ts` 用 Markdown + `outputPad`；图片/附件走 `Image` 组件与 Kitty/iTerm2 协议，模型不支持图片时显示警告占位；`markdownTransformers` 可注入消息 ID/时间戳。
- **影响**：用户长提示、代码块和附件在 transcript 里与纯文本相同，信息层级弱。
- **方向**：复用 markdown 渲染用户消息；附件做独立卡片（名称/大小/类型/状态/打开预览）；图片渲染按 G-21 的 PRD 裁定推进。

---

### D. 设置、主题、键位与帮助

#### G-16【P1】没有交互式设置/主题系统：`/config` 只读，主题只有两套固定调色板

- **现状**：
  - `/config` 是只读 info panel（`settings LIST_NAMESPACES`，`plugin_shell.rs` P2 管理面），没有 `/settings` 这样的可搜索、可修改列表；
  - 主题只有 `Theme::Dark`/`Light`/`Auto` 三态与两份固定 `Palette`（`theme.rs:10-104`）；`Auto` 只读 `COLORFGBG` 判断亮暗，不查询终端实际颜色，也没有自定义主题文件/主题选择器/运行中切换；
  - 所有颜色通过 `fg(palette_color, mode)` 降级，但没有 pi 的语义 token 表（user/tool/toolDiff/thinking/footer/status/...）与混色/OKLCH 能力。
- **对照 pi**：
  - 实机 `/settings`：内联 32 项搜索列表、每项当前值 + 说明、`enter/space to change`、子菜单（Theme 内联 selector：`system` / `automatic` / `dark` / `light`）；
  - `docs/themes.md`、`theme.ts`：生成式 system theme（查询终端颜色 + 亮暗）、自定义主题 JSON、大量语义 token、OKLCH/混色/真彩/256 降级；`theme-selector.ts` 提供实时预览/切换；
  - `/settings` 与 `/hotkeys` 都是普通可搜索组件，说明与当前值实时来自配置。
- **影响**：用户不能在不改配置文件/重启的情况下调主题、显示密度、自动压缩、图像行为、键位等；亮暗主题与终端配色不匹配时只能接受固定 RGB。
- **方向**：先建立语义 token 主题结构（不直接照搬 pi 的全部 token），提供 `/theme` 或 `/settings` 内联选择与运行中切换；接入终端颜色查询（OSC 4/10/11/2031）实现 system/auto 主题；随后补齐可写设置面（至少 TUI 相关键）。

#### G-17【P1】键位系统/帮助/启动信息可发现性弱

- **现状**：
  - 只有 12 个动作可通过配置重绑（`keymap.rs:15-30`：search/external-editor/copy-assistant/paste-image/undo/redo/newline/submit/help/task-panel/subagent-panel/toggle-card），其余全部硬编码在 `keys.rs`；没有动作描述、用户覆盖校验提示、冲突报告（`parse_config` 冲突时静默保留第一个，`keymap.rs:98`）；没有 `/hotkeys` 命令；
  - 帮助仍是 `HELP_ROWS` 固定 11 行（`ui.rs:34-46`），不随焦点/覆盖层变化，不列出所有实际绑定，也不能滚动；`?` 仅在输入为空时打开（`keys.rs:375`）；
  - 启动头部只有 `fly-rafter <session-id>`（`ui.rs:433` 附近）；没有版本、键位提示、已加载资源、环境警告（如 tmux `extended-keys off` 时 Shift+Enter 可能失效）、无模型提示；pi 的启动帮助与 `/hotkeys` 表在 fr 没有对应物；
  - 缺少 `Ctrl+Z` suspend（fr 当前把 Ctrl+Z 绑定为 undo，无法挂起进程；pi `app.suspend` 默认 ctrl+z，undo 用 Ctrl+-）。
- **对照 pi**：
  - `core/keybindings.ts` 定义约 70 个动作（editor/input/select/altScreen/app/session/tree/thinking/model），`packages/tui/src/keybindings.ts` 提供默认键、描述与冲突类型；`/hotkeys` 从当前绑定生成带边框的分类表（实机）；
  - 启动头部显示版本、键位摘要、资源/警告；`Ctrl+O` 展示完整启动帮助与 loaded resources（实机）；
  - 文档 `docs/keybindings.md` 将每个动作的默认键、说明、key 语法、用户配置和 `/reload` 讲清。
- **影响**：用户不知道有哪些快捷键、当前配置是否生效、为什么 Shift+Enter/tmux 行为不同；帮助覆盖不全，容易形成“看不到的隐藏功能”。
- **方向**：把键位定义提升为带 `id/default/description` 的注册表（分层 TUI/editor/app），用户配置覆盖 + 冲突诊断；实现 `/hotkeys` 表；帮助/启动头部由注册表派生；启动警告（tmux/终端能力）接到顶部或 notice；补 Ctrl+Z suspend 与终止/挂起恢复语义。

#### G-18【P2】Footer 信息仍缺 cost/cache 读写/自动压缩标记/会话名等

- **现状**：`footer_lines`（`ui.rs:2356`）左侧为 project(+git branch) · mode · agent · plan · goal · ↑in ↓out · tok/s · ctx used/window · hit%；右侧为 model·provider·effort；没有：
  - `R` cache-read / `W` cache-write 累计；
  - `$` 累计 cost 与订阅标记；
  - `(auto)` 自动压缩开关状态；
  - session name/标题（fr 标题只在 header 中，footer 不显示）；
  - 多 provider 时 provider 的括号降级规则；
  - 版本/扩展状态等其它段。
- **对照 pi**：实机页脚 `↑1.0k ↓321 R200 CH16.2% $0.002 1.2%/128k (auto)` 与 `mock-1 • medium`；`footer.ts` 计算 usage totals（含 cacheRead/cacheWrite/cost）、latest cache hit、context percent 阈值色、`autoCompactEnabled` 的 ` (auto)`、session name `cwd • session`、路径 `~` 缩写与右侧 model/provider/thinking 自适应。
- **影响**：成本/缓存/自动压缩状态不可见；长会话的会话名只能从 header 的标题猜测。
- **方向**：在现有左右布局上补 R/W/cost/auto/session 段，保持窄终端分段换行；确认 token meter 服务提供 cost/cache 累计字段后接入。

#### G-19【P2】工作状态/瞬时反馈仍不完整；idle 行常驻占高度

- **现状**：
  - 活动行永远渲染 1 行（`ui.rs:490-566`），idle 显示 `· idle`；运行中显示 `●/◉ running · 耗时 · 工具名`，compacting 显示 `● compacting · 耗时`；比 pi 少 retry 倒计时、压缩原因/取消提示、branch summary。
  - `llm/retry` 事件只往 timeline 追加一条 `Block::Notice`（`model.rs:1525-1536`），没有状态行/覆盖层显示重试 attempt/max、倒计时与 `Esc to cancel`；错误/中断/状态提示不会自动过期（没有 toast/transient notice 层）。
  - 没有 pi 的 editor 上边框状态嵌入（`custom-editor.ts` + `status-indicator.ts`），也没有 `Working/Retry/Compaction` 的 spinner 帧动画（fr 只是 500ms 翻转 `●/◉`）。
- **对照 pi**：
  - `status-indicator.ts` 有四类状态（working/retry/compaction/branchSummary），`RetryStatusIndicator` 显示 `Retrying (attempt/max) in Ns... (esc to cancel)` 并每秒倒计时，`CompactionStatusIndicator` 显示 manual/threshold/overflow 原因与取消提示，`BranchSummaryStatusIndicator`；
  - `custom-editor.ts` 将状态嵌入编辑器上边框（实机 `── ⠙ Working ───`），空闲时不显示常驻 `· idle` 文案，状态只在上边框出现；
  - 瞬时反馈出现在底部（实机 `Tool output: expanded`）。
- **影响**：运行/重试/压缩时用户不知道当前阶段、能否取消；idle 行浪费一行垂直空间。
- **方向**：把活动状态并入输入区上边框或做成可折叠一行；补 retry 倒计时与取消提示、压缩原因、branch summary、瞬时 toast 通道（带超时/覆盖最新）。

#### G-20【P2】补全菜单仍缺 pi 的计数/当前值提示/真实文件搜索

- **现状**：
  - 菜单最多 8 行（`ui.rs:642` `max_rows = 8`），没有当前项/总数 `(1/26)`；没有 `description` 在选中/未选中态的差异（全部一行 label+desc）；没有当前配置值的动态提示（如 pi 的 `<provider/model> — ...`、`<level> — ...`）；
  - 没有可配置可见数；文件候选只有单列 label（`file_completion_items` 把 `description` 设为空），没有 pi 文件菜单的“basename + 路径”双列/描述列；
  - `file_completion_items`（`plugin_shell.rs:4970`）对无 `/` 的 `@` 查询调用 `collect_project_paths`（`plugin_shell.rs:5145`）：进程内 BFS 整个项目树、只排除固定目录名、不读 `.gitignore`，每次补全重走并截断 1000 项；`path_completion_items` 只列当前目录；没有 pi 的 `fd`/gitignore 感知/递归模糊搜索；
  - 有 loading / stale / empty / 分页 / 鼠标 hover/click（`ui.rs:635-712`），这部分已优于旧版。
- **对照 pi**：
  - 实机 `/` 菜单显示 `(1/26)`、5 行可见、描述含当前值；`@` 文件搜索通过 `fd` 递归并尊重 `.gitignore`（`packages/tui/src/autocomplete.ts:159-205,790-860`），文件候选 `label` 为 basename、`description` 为显示路径（实机 `README.md    README.md` 两列）；
  - `autocompleteMaxVisible` 配置（默认 5，范围 3-20）；`SelectList` 支持页导航/鼠标/滚动信息 `(selected/total)`；slash 命令项支持动态描述。
- **影响**：大项目 `@` 补全慢且包含 ignored 文件；命令菜单没有当前位置感，用户不知道还有多少项。
- **方向**：菜单右侧/底部加 `(selected/total)` 与可配置可见数；为命令项提供当前值动态描述；接入忽略规则感知的增量索引或外部 `fd`（失败时降级到内存遍历）；匹配字符高亮。

---

### E. 终端能力与屏幕模式

#### G-21【P2】终端能力补齐：无 OSC 8 超链接/内联图片/进度/通知/终端颜色查询，OSC 133 仅退出转储

- **现状**：
  - 已具备：CSI 2026 同步输出（`sync_output.rs`）、bracketed paste（`env/lifecycle.rs`）、mouse capture、kitty CSI-u 探测（`env/keyboard.rs`）、OSC 52 剪贴板回退（`plugin_shell.rs:3452+`）、`exit-transcript` 中的 OSC 133 标记（`model.rs:1106` 附近）。
  - 缺少：
    - OSC 8 超链接与点击打开（markdown/链接地方只打 `(url)`，无 `\x1b]8;;`）；
    - 内联图片协议（Kitty/iTerm2 与 fallback 文本占位）——`model.rs:2270` 仅输出 `[image: ...]`；
    - OSC 9;4 终端标签进度；系统通知/桌面提醒；终端颜色查询（OSC 4/10/11/2031）以生成 system 主题；
    - 实时 transcript 的 OSC 133 语义标记：当前只在退出转储里生成，屏幕上/timeline 渲染不写 OSC133（pi `assistant-message.ts`/`user-message.ts` 渲染行首尾写入 133;A/B/C，用于提示符跳转/终端集成）；
    - `showHardwareCursor` 级别的焦点/IME 光标策略（已有硬件光标定位，但无 Focusable/CURSOR_MARKER 抽象，所有输入各自 set_cursor_position）。
- **对照 pi**：
  - `packages/tui/README.md`：同步输出、bracketed paste、synchronized output、Focusable/CURSOR_MARKER、OSC 8 hyperlink、Kitty/iTerm2 Image、滚动条/搜索、alt-screen 语义提示跳转；
  - `docs/settings.md`：`terminal.showImages`、`terminal.imageWidthCells`、`terminal.showTerminalProgress`、`terminal.hyperlinks`、`terminal.trueColor`、`terminal.colorScheme` 查询相关设置；
  - `markdown.ts` 与 `assistant-message.ts`/`user-message.ts` 中的 OSC133/OSC8 输出。
- **影响**：链接不可点击、图片完全不可见、终端集成能力弱；主屏终端用户无法用 OSC133 提示符导航。
- **方向**：先补 OSC 8（链接可点击）、OSC133 实时渲染（配 Alt+Up/Down 语义跳转）、OSC 9;4 进度与终端颜色查询；内联图片/LaTeX/Mermaid 需按 PRD 19.1 范围裁定后再做（见第 5 节）。

#### G-22【P2】主屏模式/退出转储不是 pi 的真正 main-screen 文档模式

- **现状**：
  - `alternate_screen` 配置只决定是否 `EnterAlternateScreen`（`plugin_shell.rs:1346`、`4779`）；`alternate-screen: false` 下仍是用 ratatui 固定视口重绘的界面，不是 pi `TuiMainScreen` 那种把文档行追加到终端 scrollback 的原生滚动模式；
  - 退出转储 `exit_transcript` 默认 false（`plugin_shell.rs:4787`），内容由 `Model::plain_transcript()` 生成（`model.rs:1103`），与屏幕上实际渲染样式/折叠状态不完全一致；没有 pi 的 `fullscreenExitOutput: "transcript" | "resume-hint"` 选择，也没有运行中 `tuiMode` 切换；
  - `--tui-mode`/`tuiMode` 等价 CLI/配置不存在（fr 仅有 `alternate-screen` 布尔）。
- **对照 pi**：
  - `TuiMainScreen` 保持终端 scrollback、不捕获鼠标（README TUI interface 章节）；`TuiAltScreen` 停止时把完整最终文档打印回主屏；
  - `settings.md`：`tuiMode` (`regular`/`fullscreen`，默认 fullscreen)、`fullscreenExitOutput` (`transcript`/`resume-hint`)、`fullscreenScrollbar`、`fullscreenCopyOnSelect` 等；
  - 实机启动默认为 fullscreen（alt screen），设置菜单里可见主题/显示等选项。
- **影响**：用户无法选择保留 scrollback 的常规模式；退出后默认看不到会话摘要；配置项语义与 pi 不同。
- **方向**：引入明确的 `tui-mode`（fullscreen/main-screen 或沿用 dsh 命名需与 PRD 对齐），main-screen 用行追加/scrollback 实现而不是固定视口；补齐 exit output 模式与运行中切换/配置读取；先修 G-04 的模式一致性。

#### G-23【P2】`/terminal` attach 仍是简化 VT：忽略颜色、CSI 覆盖有限

- **现状**：
  - `terminal_view.rs:48` `AnsiScreen` 明确“ANSI colours are intentionally ignored”，只解析光标定位/移动/H/V、擦屏/擦行/擦字符等少数字段（`terminal_view.rs:130` 起），不处理 SGR 颜色/样式、滚动区域、插入/删除行、OSC/标题等；`draw_terminal`（`ui.rs:2928`）用同一 fg 样式绘制；
  - 保留行数上限 4000（`terminal_view.rs:14`）；有 attach/resize/鼠标/按键转发与本地 Shift+滚动回滚，已较旧版大幅改善，但真实 vim/htop 类界面仍会丢颜色/布局细节。
- **对照说明**：pi 本机版本没有内置 `/terminal` attach 对标组件；这一项是 fr-tui 自身能力面的残留缺口，列在这里避免“已修 opt.md”被误读为终端能力已与 pi 对等。
- **影响**：终端程序基本能用但颜色/部分控制序列丢失；长会话输出截断。
- **方向**：给 `AnsiScreen` 增加单元格样式（SGR 颜色/粗斜体/下划线/反显）并映射到 ratatui Style；补 CSI 滚动区/插入删除行；把 4000 行做成可配置滚动缓冲；若 PRD 不需要完整终端模拟器，至少在 footer/文档注明降级语义。

---

### F. 许可窗口与子代理

#### G-24【P2】“获取用户许可”的窗口与 pi 的对应关系：不是同一种机制，交互细节也有差距

- **先给结论**：有差别，而且是**机制层面的差别**，不只是窗口样式。fr 有运行中逐工具的**审批卡**（approval ask）；pi core **没有内置的逐工具审批窗口**，它的“许可”是**项目信任（Project trust）选择器**，加上**扩展可选的权限门（`tool_call` + `ctx.ui.confirm/select`）**。不能把 pi 的“无审批”直接照搬进 fr 的安全语义。
- **fr 当前审批卡**（`crates/fr-tui`）：
  - 触发：工具升级/审批服务 ask 通过 `tui-interaction` 进入 UI；`draw_approval`（`ui.rs:3114`），几何 `approval_overlay_rect`（`ui.rs:190-198`，居中、最大 90x20、`Clear` 覆盖底层）。
  - 内容：标题 `{tool} ({kind})` + 队列深度 `· 1/N`；`tool:` / `kind:` 两行；命令/操作文本折行并支持 `PgUp/PgDn` 滚动、溢出提示；选项固定三行：`Yes, proceed (y)`、`Yes, and don't ask again this session (a)`、`No, don't run it (n)`；底部硬编码英文提示 `enter confirm · up/down select · y/a/n decide · esc deny · ctrl+c cancel request`。
  - 交互：`y`/`a`/`n` 字母直选，`Up/Down` + `Enter`，鼠标点击选项（`approval_hits`，无 hover/pressed）；`Esc` → `rejected`；`Ctrl+C` → 撤回 `cancelled`；`a` 同时在 `model.allow_session` 里加入内存前缀允许列表（`keys.rs:1898-1906`；`plugin_shell.rs:7204-7212` 做 `entry` 或 `entry + " "` 前缀匹配），但 wire 仍回 `allowed-once`，不持久化、不跨客户端共享；无 `n` 之外的错误重试/原因补充；没有滚动条、倒计时、终端 blocked 状态；answerer 有隐藏的等待预算（失败按 fail-closed delegate，PRD 19.2 条 58）。
  - 与之分离的还有 `AskUserQuestion` 全屏对话框、`/key` 掩码凭证输入框、`Shift+Tab` 权限预设循环；这些都不是 pi 的同名内置窗口。
- **pi 当前对应物**（实时观察 + 源码）：
  - **core 不逐工具询问**：`docs/security.md` 明确写着 Pi “does not ask for approval before every tool call”，工具直接以启动 Pi 的操作系统用户权限运行；project trust 不是工具访问的安全边界。因此 pi 没有 fr 审批卡的同构能力。
  - **项目信任窗口**：启动时若发现受保护项目资源，走 `core/project-trust.ts` 的 `ctx.ui.select`（`blockedKind: "permission"`，实机显示全宽上下边框，标题 `Trust project folder?` + cwd + 说明“加载 .pi settings/resources、安装包、执行项目 extensions”，选项 `→ Trust` / `Trust parent folder (...)` / `Trust (this session only)` / `Do not trust` / `Do not trust (this session only)`，底部 `↑↓ navigate  enter select  escape/ctrl+c cancel`）；`/trust` 可再打开 `components/trust-selector.ts` 的 `Project trust` 选择器（cwd、saved decision/current session、`✓` 当前保存决策等）。保存写入 `~/.pi/agent/trust.json`（最近的父目录决定也生效，`trust-manager.ts`），CLI 有 `--approve/--no-approve`，`defaultProjectTrust: ask|always|never`；session-only 不落盘；`/trust` 保存后提示需重启生效；它只控制加载受保护项目资源，不限制工具调用。
  - **扩展权限门**：扩展在 `tool_call` 里用 `ctx.ui.confirm/select` 自定义（`docs/extensions.md`，示例 `examples/extensions/permission-gate.ts`）；`showExtensionConfirm` 使用 `ExtensionSelectorComponent`（编辑器槽位、DynamicBorder、标题/消息、`Yes`/`No` 选项、可配置 timeout 倒计时、`↑↓/enter/esc` 提示），并在支持终端上报 program-status `blocked`（`blockedKind: "permission"`）；多个扩展对话按后进弹出，最后显示的作为 blocked 状态；扩展可基于 MCP tool annotations（`readOnlyHint`/`destructiveHint` 等）决定是否确认。
- **主要差异**：

| 维度 | fr-tui 审批卡 | pi core / 扩展 |
| --- | --- | --- |
| 是否存在逐工具许可 | 有；工具升级 ask 由 approval 服务进入 UI | core 无；需扩展自行实现权限门 |
| 许可对象/作用域 | 单次 allow（wire `allowed-once`）、session 内存前缀允许、拒绝/撤回/不可用 | 项目信任控制加载资源（非工具权限）；扩展 confirm 由扩展决定，无统一枚举/协议 |
| 选项与快捷键 | 三选项 y/a/n + 方向/Enter/点击 | trust 五选项 `↑↓/Enter/Esc`；扩展 Yes/No 或自定义 select |
| 持久化 | `a` 仅 TUI 内存，重启丢失；wire 不持久 | trust.json 持久化（路径/父目录/session-only），CLI 覆盖/config 默认 |
| 布局 | 居中 bordered overlay，`Clear` 清底、阻断全部背景交互 | trust/extension selector 在编辑器槽位（全宽上下边框），不遮 transcript；overlay 仅扩展自定义使用 |
| 取消语义 | Esc=显式 `rejected`；Ctrl+C=显式 `cancelled` | trust Esc/Ctrl+C 不保存；扩展 confirm Esc 等同未确认 |
| 等待反馈 | 无倒计时/无 blocked 状态；隐藏超时 fail-closed | 扩展 dialog 可 timeout 倒计时；program-status 上报 blocked kind `permission/question/auth` |
| 提示/可发现性 | 硬编码英文 hint；无 hover/pressed/滚动条 | hint 由 keybinding 生成（`keyHint`/`rawKeyHint`）；selector 有 `(selected/total)` 滚动信息（扩展选择器） |
| 已知情状态 | 标题 `1/N`，无当前/已保存标记 | trust 用 `✓` 标记当前保存决策、展示 saved decision/current session/父路径 |

- **判断/可借鉴**：
  - 不应为了“像 pi”而删除 fr 的审批链：fr 的 dsh 协议要求 fail-closed、`allowed-once`/`rejected`/`cancelled`/`unavailable` 语义（PRD 1:1 对标），pi 的安全模型明确不是同一层；可以在审批卡上借鉴 pi 的交互质量（由 keymap 派生 key hints、hover/按下态、滚动条/位置、blocked 状态/超时可视化、选项当前/结果状态），并显式展示“a 仅本 TUI 会话有效、不持久化/不跨客户端”。
  - 若要在 fr 引入 pi 式项目信任，需要作为独立配置/启动能力评估，不要和工具审批混成一个窗口。
  - 记录为 **G-24**（P2）；核心安全语义不因 UI 向 pi 对齐而改变。

#### G-25【P1】子代理 UI/交互：fr 有内建面板，但呈现/实时性/操作深度远弱于 pi 的 subagent 扩展

- **pi 到底有没有 subagent**：
  - **pi core 没有内置 subagent tool/面板/快捷键**；它通过扩展体系提供。官方安装包与仓库都带有示例扩展 `packages/coding-agent/examples/extensions/subagent/`（已安装包 `examples/extensions/subagent` 也在），需要启用扩展；另有 `packages/durable/test/examples/22-subagent-background.ts` 演示持久后台 subagent（harness 级，支持 spawn/send/stop/status、steer/follow-up、重启后继续），以及 `apps/p2` 的 Web subagent UI（非 TUI）。所以“pi 有没有 subagent”的准确回答是：**core 不内建，但官方随包示例扩展提供功能完整的 subagent，且有持久后台 subagent 的 harness 示例**。
  - **pi subagent 示例扩展的模型/编排**（README + `index.ts`）：用独立 `pi` 子进程做到隔离 context；单任务 `{agent, task}`、并行 `{tasks}`（最多 8 个、4 并发）、链式 `{chain}`（`{previous}` 替换上一段输出，遇失败停止）；agent 定义来自 `~/.pi/agent/agents/*.md` 与 `.pi/agents/*.md`（frontmatter `name/description/tools/model` + system prompt，scope `user/project/both`，项目 agent 需 `ctx.ui.confirm` 确认/项目信任）；每任务可换 `cwd`，模型/思考级别默认继承父会话；子进程输出按 JSON 事件流回传 `onUpdate`。
  - **pi 示例扩展的 UI/交互**（`index.ts` renderCall/renderResult + README）：
    - `renderCall`：单任务显示 `subagent <agent> [scope]` + task 预览；parallel 显示 `subagent parallel (N tasks) [scope]` + 前 3 个任务摘要 + `... +N more`；chain 显示 `subagent chain (N steps) [scope]` + 前 3 步摘要 + 更多提示；
    - `renderResult` 实时流式（`onUpdate` 每个 `message_end` 更新）：状态图标 `⏳ / ✓ / ✗`，`[pending]`/`[running]`/`[failed]/[aborted]`；单任务收起态显示最后 10 条 item（文本前 3 行、格式化工具调用 `$ cmd`/`read path`/`grep /pat/ in path` 等）、`... N earlier items`、usage（`turns ↑ ↓ R W $ ctx model`）和 `(Ctrl+O to expand)`；展开态显示完整 Task、错误/stderr/signal、所有工具调用、最终 Markdown 输出、usage；
    - parallel：运行中显示 `N done, R running, P pending` 及每个任务的 pending/running/失败摘要；完成/展开后每任务 Task/错误/工具调用/Markdown 输出/usage + `Total` 汇总；chain 每步输出 + 总 usage；失败保留 stderr/错误/部分输出；
    - `Ctrl+O`（以及 pi 工具卡点击）展开/收起；中止时向子进程 SIGTERM、5 秒后 SIGKILL，保留部分 details/usage 并标记 aborted；模型输出有 50KB/2000 行上限（并行每任务独立预算），完整结果保留在 details；子代理 usage 显示在 details 但默认不计入父会话总 usage（README Limitations）。
- **fr 当前子代理 UI/交互**（`crates/fr-tui` + `fr-subagent`）：
  - **数据面窄**：`SubagentRow` 只有 `{ id, label, mode, created_at }`（`model.rs:368-377`），无状态（pending/running/idle/done/failed/aborted）、任务文案、模型、usage/cost、最后活动、深度/父子关系；只从 `subagent/catalog` 事件 upsert；面板在 `subagents.is_empty()` 时高度为 0（`ui.rs:327-331`），**按 Ctrl+R 无子代理时界面毫无反应**，没有空状态提示。
  - **目录面板 `render_subagent_panel`**（`ui.rs:2558-2600`）：
    - 行格式 `format!("{marker}{} · {} {label}", row.id, row.mode)`：**先显示完整 UUID**，再显示 mode 和 label；没有状态、耗时、任务摘要、模型、更新时间、选中详情；
    - 最多显示 6 行（`subagents.len().min(6)+3`），但**没有 `+N more` 溢出提示**；`start = selected.saturating_sub(5)` 无滚动条/位置计数；没有 `PageUp/PageDown/Home/End`，无过滤/搜索；
    - 面板是 docked band，不是焦点模态：鼠标无命中（`click_at` 不处理 subagent_panel）；无可点击行/hover；快捷键提示硬编码 `↑/↓ select · enter open · i interrupt · p message · esc close`；
    - 操作：Enter 打开只读预览；`i` 立即发 `SUBAGENTS INTERRUPT`，无确认/无已完成/运行中状态区分；`p` 打开底部消息 composer；没有“升级/切换子会话”、重命名、查看定义/模型、复制等。
  - **Delegation card**（`render_delegation_card`，`ui.rs:2469-2508`）：运行中固定在输入上方，最多 6 行 `name · task(截断 60 列) · elapsed`，全部 dim，无每行状态图标/spinner/进度、无模型/usage/工具调用、无 `+N` 溢出、不可点击/展开/中断；task 通过最后一张 tool card 的 `description` 与 label 匹配（`model.rs:2155-2175`），若 `fr-subagent` 配置了非默认 `tool-name` 或没有 label，task 为空，卡片只剩 `subagent`/耗时；只显示当前直接子会话（parent 过滤），无历史/完成态。
  - **预览 `open_subagent_preview`**（`plugin_shell.rs:3710-3733`）：通过 session persistence 读取一次快照，`message_preview_lines`（`plugin_shell.rs:3687-3708`）**只取 UserMessage/AssistantMessage 的文本**（每条最多 40 行、总计最后 80 行），完全不含工具调用/工具结果/reasoning/compaction；`draw_subagent_preview`（`ui.rs:2988`）按 dim 纯文本逐行绘制，不折行、无 Markdown/代码高亮/搜索/复制；打开后不刷新、不跟随流，子会话仍在跑时看不到新内容；标题只有 label 或 id，没有状态/任务/usage。
  - **Composer**（`handle_subagent_prompt_key`，`keys.rs:1544-1617`；`draw_subagent_prompt`，`ui.rs:3042`）：支持多行、caret、左右/Home/End/Backspace/Delete/Ctrl+U/Ctrl+W 和粘贴（粘贴路由已修），但无 steer/follow-up 发送模式区分（只发 `SUBAGENTS SEND` 一个 `text` block），无发送队列/pending/claimed/送达状态，Esc 取消不保留草稿；只显示 `Message queued for <id>.` notice。
  - **父 transcript 工具卡**：subagent 调用走通用 `tool_lines` 摘要与结果（activation 文本），不显示子代理运行中工具调用/文本/Markdown/usage；子会话事件按 sessionId 过滤（父视图只接收父会话事件），无 `onUpdate` 式子进度流。
  - **测试**：`subagent_actions_open_preview_interrupt_and_send`（`plugin_shell.rs:10775` 附近）覆盖预览/中断/发送调用；`keys.rs` 覆盖 panel/prompt/preview 按键；没有覆盖空面板、行格式/溢出/滚动、实时进度、工具/reasoning 预览、发送模式、撤销草稿、配置工具名 join 等。
- **差距总结（fr vs pi subagent 示例）**：
  1. **实时可观测性**：pi 流式展示子会话每条 message、工具调用、状态与 usage；fr 卡片只有名字/任务/耗时，目录无状态，预览是 80 行静态纯文本快照，父工具卡无子进度。
  2. **信息层级**：pi 有模式/agent/scope/task preview、状态图标、usage（turns/tokens/cache/cost/ctx/model）、错误/stderr/signal、Markdown 结果、Total 汇总、并行/链逐步状态；fr 面板是裸 UUID/mode/label，卡片 dim 一行，预览无工具/reasoning/Markdown。
  3. **展开/折叠/详情**：pi `Ctrl+O`/点击在收起（最后 10/5 条 item）与展开（完整任务/输出/usage/错误）间切换；fr 没有子代理级展开/折叠，`Ctrl+O` 不能到达旧卡片/代理详情，点击目录/卡片无反应。
  4. **操作闭环**：fr 虽内建了目录/预览/中断/消息（这是 fr 相对 pi 示例的额外管理面），但缺鼠标/滚动/过滤/空状态/溢出、中断确认与状态禁用、消息 steer/follow-up 模式与送达状态、预览实时跟随与搜索/复制；pi 示例虽没有持久面板，但工具调用内聚了模式、状态、错误、usage、Markdown 与 abort 传播。
  5. **编排/定义可视化**：pi 示例支持 agent `.md` 定义（tools/model/system prompt）、scope、项目信任确认、单/并行/链（8 任务/4 并发）与 `{previous}`；fr 子代理工具是内建单任务模式与配置 provider/model，TUI 不显示 agent 定义/模型/并发进度；若 fr 要支持类似编排，需要先确认 dsh 子代理协议面，不能直接照搬多进程扩展实现。
- **修复方向**（保留 fr/dsh 的子代理服务语义，不照搬 pi 的子进程架构）：
  1. **数据/事件**：扩展 `SubagentRow` 或引入子代理进度投影：状态、任务/描述、模型、耗时/最后活动、使用量、深度/父子、错误；订阅子会话事件或进度流（不污染父 transcript），支持 live update 和断线重同步；面板空时显示 `No subagents — use the subagent tool...` 并允许 Ctrl+R 打开空面板。
  2. **目录面板**：标题/描述优先于 UUID（id 缩成短尾），行副标题显示状态/耗时/模型/usage；显示 `selected/total`、`+N more`、滚动条；支持 PageUp/PageDown/Home/End、filter/search、鼠标点击/hover、选中详情；`i` 加确认/状态感知，`p` 明确 steer/follow-up；提供空状态/加载/失败提示。
  3. **Delegation card / 工具卡**：每行状态图标（⏳/✓/✗/aborted）、agent/任务、当前工具或最后活动、耗时、usage、`+N more`、点击展开/中断；修复 task join（按 id/工具名配置而非仅 `description`），把子代理运行进度接入工具卡或固定卡片；最终输出支持 Markdown。
  4. **预览**：实时刷新/跟随最新（可暂停/回底），包含工具调用/结果/reasoning/compaction 与 Markdown，支持折行、搜索、复制、滚动条/位置、状态栏、错误/usage；保留快照作为断线/终态回退。
  5. **Composer/发送**：消息支持 steer vs follow-up（与队列键盘语义一致），显示 pending/claimed/送达/失败状态，Esc 保留或明确丢弃草稿，支持历史/粘贴折叠。
  6. **测试**：覆盖空状态、行渲染/溢出/滚动/鼠标、实时进度、工具/思考/错误预览、task join（默认/自定义 tool-name）、interrupt 确认、send 模式/状态、完整 tmux 慢流冒烟。
- **诚实结论**：fr 在子代理“内建管理面”（目录/预览/发消息/中断）方面比 pi 示例扩展多，但**这些面的 UI/交互明显更简陋**；pi 示例在实时流式反馈、状态/usage/错误/展开折叠、并行/链编排与文档化交互上远超 fr。两边都不应互相照搬架构（pi 是扩展+独立进程，fr 是 dsh 子代理服务/会话），但 pi 的呈现与交互模式（状态/流式更新/折叠/格式化/Markdown/usage）可以直接作为 G-25 的设计参考。

---

## 3. 与 pi 的对照索引（当前版本）

| 主题 | pi 参考文件（`~/project/reference/agent/pi/`） | 当前可借鉴要点 |
| --- | --- | --- |
| 多行编辑器/光标/历史 | `packages/tui/src/components/editor.ts` | 动态可见行、`↑/↓ N more` 边框、假光标/CURSOR_MARKER、padding、点击/拖选交给屏幕选择、history 保存整份 state |
| 单行输入/编辑器可复用性 | `packages/tui/src/components/input.ts`、`editor.ts`、`custom-editor.ts` | 所有覆盖层输入统一复用；`Focusable` 传播焦点/IME；编辑动作与应用动作分层 |
| 键位体系 | `packages/tui/src/keybindings.ts`、`packages/coding-agent/src/core/keybindings.ts`、`docs/keybindings.md` | 动作注册表、默认键/描述/冲突、用户覆盖、`/hotkeys`、`/reload` |
| 自动补全 | `packages/tui/src/autocomplete.ts`、`src/fuzzy.ts`、`editor.ts` | `fd` + `.gitignore` 递归搜索、可配置可见数、计数/动态描述/页导航/鼠标 |
| 全屏视口/滚动/选择 | `packages/tui/src/tui-alt-screen.ts`、`scroll-view.ts`、`wheel-scroll.ts`、`alt-screen-search.ts`、`README.md` | ScrollView 链式滚动、滚动条 hover/drag/track、Jump-to-latest、拖拽选择 copy-on-select、OSC 8/OSC 133、搜索面板 |
| 选择列表/设置列表 | `packages/tui/src/components/select-list.ts`、`settings-list.ts` | 自适应高度内联列表、过滤/描述、PageUp/PageDown、滚动信息、鼠标 hover/click |
| 主题/颜色 | `packages/coding-agent/src/modes/interactive/theme/theme.ts`、`src/colors.ts`、`src/oklab.ts`、`docs/themes.md` | 语义 token、system 主题（终端颜色查询）、自定义主题、真彩/256 降级、运行中选主题 |
| 覆盖层 | `packages/tui/README.md` Overlays、`tui.ts` | 统一 showOverlay/handle、尺寸/anchor/margin/visible、focus 栈、hide/show |
| 工具渲染 | `packages/coding-agent/src/core/tools/renderers/*.ts`、`modes/interactive/components/tool-execution.ts`、`diff.ts` | 按工具 renderCall/renderResult、状态背景、语法高亮、真实 diff/词级反显、点击展开、截断/完整输出提示、图片 |
| Markdown/TeX/图 | `packages/tui/src/components/markdown.ts`、`latex.ts`、`docs/settings.md` | highlightCode 钩子、OSC 8 链接、codeBlockIndent、latex/mermaid 模式、transformers、表格 wrap |
| 助手/思考/用户消息 | `packages/coding-agent/src/modes/interactive/components/assistant-message.ts`、`user-message.ts` | 隐藏思考 `Thinking...` 标签、逐块点击、OSC133 区块、用户消息 Markdown+背景 |
| 页脚/状态 | `components/footer.ts`、`status-indicator.ts`、`custom-editor.ts` | R/W/cost/auto-compact/session 名、context 阈值色、working/retry/compaction 状态嵌入上边框、倒计时与取消提示 |
| 会话选择/树 | `components/session-selector.ts`、`tree-selector.ts`、`session-selector-search.ts` | 内联会话选择（范围/排序/精确搜索/重命名/删除/预览）、树导航与标签过滤 |
| 主题/设置/热键 UI | `components/settings-selector.ts`、`theme-selector.ts`、`interactive-mode.ts` | `/settings` 搜索列表、当前值+说明、子菜单、`/hotkeys` 表格、启动帮助/资源清单 |
| 终端能力/图片 | `packages/tui/src/terminal-image.ts`、`components/image.ts`、`docs/terminal-setup.md` | Kitty/iTerm2 图片、fallback、OSC 8、OSC 9;4、颜色查询、硬件光标选项、tmux extended-keys 警告 |
| 项目信任/扩展许可门 | `components/trust-selector.ts`、`components/extension-selector.ts`、`docs/security.md`、`examples/extensions/permission-gate.ts` | 项目信任五选项/持久化/父目录继承/session-only；扩展 confirm/select + blockedKind `permission`；fr 审批卡安全语义不同，不能照搬无审批 |
| 子代理 | `examples/extensions/subagent/*`、`docs/extensions.md`、`packages/durable/test/examples/22-subagent-background.ts` | 单/并行/链、`onUpdate` 流式工具卡、状态/usage/错误/展开折叠/abort；持久后台 subagent 的 spawn/send/stop/status、steer/follow-up 示例 |

---

## 4. 原 45 项清单核对（2026-12-14 → 2026-12-17）

状态说明：`已修复` = 当前代码中旧症状/能力已闭环；`部分修复` = 主症状已有入口但仍有残留，归入上面的 G-xx；`未修复` = 维持旧状。旧编号仅用于追溯，不再逐条展开。

| 旧 ID | 状态 | 说明 / 归入 |
| --- | --- | --- |
| IN-01 | 已修复 | `input_layout.rs` 统一逻辑行→视觉行布局，caret/measure/鼠标命中共享；有折行/宽字符/边界测试 |
| IN-02 | 部分修复 | 输入区可跟随 caret 滚动；仍固定 5 行、无隐藏行提示、无动态高度 → G-03 |
| IN-03 | 部分修复 | `input_focus` 统一焦点，picker/search/secret/subagent 有光标；Question Other 仍是 append/pop → G-02；无假光标/padding → G-03 |
| IN-04 | 已修复 | 视觉行 Up/Down、粘性列 `preferred_visual_col`、`move_vertical`；测试固化视觉行导航 |
| IN-05 | 已修复 | `previous_boundary`/`next_boundary` 用 grapheme，paste marker 原子边界 |
| IN-06 | 部分修复 | 词移动/删除、Ctrl+K/U/Y/Alt+Y、kill-ring、undo/redo、Ctrl+]/Ctrl+Alt+] 已实现；无选区编辑 → G-01 |
| IN-07 | 已修复 | `is_newline_enter` 含 SHIFT，Ctrl+J，反斜杠续行按 caret 前字符；HELP_ROWS 已更新 |
| IN-08 | 已修复 | `paste.rs` 规范化/折叠（>10 行或 >1000 字符）、提交展开、所有模态路由；Other 插入位置残留在 G-02 |
| IN-09 | 基本修复 | draft 保存 input/caret/pastes；历史项光标总在末尾（pi 按方向上/下区分 start/end），差异极小，不单列 |
| IN-10 | 已修复 | undo/redo、kill-ring、Ctrl+G 外部编辑器、Ctrl+X 复制最后 assistant、Ctrl+V 剪贴板图片均存在；选区复制见 G-01 |
| IN-11 | 部分修复 | 有草稿时首次 Ctrl+C 清空、Ctrl+D 空输入退出、Esc 清空；Ctrl+Z suspend 仍缺 → G-17 |
| IN-12 | 部分修复 | 补全支持加载态/空结果/分页/点击/截断、普通路径；缺计数/动态值/文件双列描述/fd/gitignore → G-20 |
| IN-13 | 部分修复 | 有 placeholder、`/command` 与 `@mention` 分段高亮、caret 横向跟随；缺假光标/padding/当前行/thinking 边框 → G-03 |
| IX-01 | 部分修复 | 滚轮按坐标命中、点击定位/选行/确认、completion hover；缺拖选/copy-on-select/链接/右键/滚动条拖拽 → G-01/G-05/G-09 |
| IX-02 | 已修复 | `scroll_at` 按 frame 坐标命中各覆盖层与 timeline，picker 打开时点外不滚底层 |
| IX-03 | 部分修复 | 预览有滚动条/状态/百分比；timeline 仍 ±5 行、无滚动条/跳底/顶底/半页 → G-05 |
| IX-04 | 部分修复 | Ctrl+Shift+F 搜索 + Alt+Up/Down 提示跳转；搜索不扫渲染行/流式、不悬浮高亮、无 next/prev → G-06 |
| IX-05 | 部分修复 | 按键/鼠标/粘贴/resize 转发、ANSI 光标屏幕缓冲；颜色忽略/VT 子集 → G-23 |
| IX-06 | 部分修复 | picker filter 支持 caret/左右/Home/End/Delete/粘贴/横向跟随，detail 高亮、截断、计数；仍固定 24 高模态无滚动条 → G-08/G-09 |
| IX-07 | 部分修复 | keymap 支持 12 个动作配置；无 `/hotkeys`/描述/冲突提示，帮助静态 → G-16/G-17 |
| IX-08 | 部分修复 | 审批/提问/picker 支持鼠标点击、滚动、选中态；无 hover/pressed 统一反馈 → G-09 |
| IX-09 | 部分修复 | 退出 armed 时有 `press Ctrl+C again to exit` 活动行提示；notice 永久进 timeline，无 toast/retry 倒计时 → G-19 |
| OV-01 | 部分修复 | 预览/审批/凭证/picker 为浮动卡片；question 仍全屏、picker 固定 24、无通用 overlay 抽象 → G-09 |
| OV-02 | 部分修复 | info panel 已按 wrap 后行数滚动；file/job/subagent 预览仍未 wrap/横向滚动 → G-12 |
| OV-03 | 部分修复 | question 支持滚动与 Other 光标显示；Other 仅 append/pop、全屏仍清上下文 → G-02/G-09 |
| OV-04 | 已修复 | 审批先保留 top/options/hint 再给命令区高度，支持溢出标号与滚动 |
| OV-05 | 已修复 | 凭证框宽度 `.min(area.width)`，支持 caret/Left/Right/Home/End/Delete/词删/Ctrl+U/粘贴/Ctrl+R reveal/长度显示 |
| OV-06 | 部分修复 | picker 截断/选中 detail 高亮/位置计数；无滚动条、固定高度、任务面板无选中滚动 → G-08/G-09/G-12 |
| OV-07 | 已修复 | subagent prompt 多行 wraps、caret 编辑、粘贴、最多 5 行滚动 |
| OV-08 | 部分修复 | help 已是模态（Esc/?/q 关闭，Ctrl+C 穿透）；仍固定 11 行、不可滚动/不随上下文/非绑定生成 → G-17 |
| OV-09 | 部分修复 | 预览统一状态/滚动条/footer；文件/日志内容仍 dim 纯文本无高亮/行号 → G-12 |
| OV-10 | 部分修复 | `input_focus` 优先级统一；覆盖层仍各自 if 链与手写清理，无通用 handle/焦点栈 → G-09 |
| UI-01 | 部分修复 | `display_width`/`truncate_to_width` 统一，header/footer/CJK 有治理；只读预览长行仍直接裁剪 → G-12/G-15 |
| UI-02 | 部分修复 | footer 已有分支、左右对齐、ctx used/window、阈值色、hit%；缺 R/W/cost/auto/session → G-18 |
| UI-03 | 部分修复 | 活动行显示 running 工具+耗时、compacting、滚动/隐藏 reasoning 提示；无 retry 倒计时/压缩原因/branch summary，idle 行常驻 → G-19 |
| UI-04 | 部分修复 | 工具摘要参数、edit diff 文件头/行号/词级高亮、收起提示；旧卡不可展开/无点击/无专用 renderer/背景/图片 → G-10/G-11 |
| UI-05 | 部分修复 | edit diff 有路径、行号、tab 展开、词级反显；仅 old/new、无多段/write/patch/语法高亮 → G-14 |
| UI-06 | 部分修复 | 基础 markdown + 关键字高亮 + 链接 URL + 表格 wrap/holdback；无真实语法高亮/LaTeX/Mermaid/OSC8 → G-14 |
| UI-07 | 部分修复 | 有逐块 override 与 `/details reasoning`；隐藏后消失无 `Thinking...`、无点击逐块、无 markdown thinking → G-13 |
| UI-08 | 部分修复 | 用户块整宽背景 + 续行缩进；仍纯文本非 markdown、附件仅占位、无内联卡片/时间戳 → G-15 |
| UI-09 | 部分修复 | dark/light/auto 三态；固定 palette、无自定义主题/系统颜色查询/运行中选择 → G-16 |
| UI-10 | 已修复 | `sync_output.rs` 包装 `?2026h/?2026l`，错误路径也写结束帧 |
| UI-11 | 部分修复 | 有 `alternate-screen` 与 `exit-transcript` 配置，退出转储含 OSC133；非真实 main-screen、无运行中模式切换、默认不打印 → G-22 |
| UI-12 | 未修复 | 图片仍只有 `[image: name WxH]` 占位，无 Kitty/iTerm2/附件卡 → G-21 |
| UI-13 | 部分修复 | footer 分段、queued 行、活动行已分；缺 toast/OSC 进度/通知/图标层级/队列可操作提示 → G-19/G-21 |

合计：**已修复 12（含基本修复 1）、未修复 1、部分修复 32**。部分修复项映射到第 2 节的当前差距；G-24（许可窗口）与 G-25（子代理 UI）是二次深挖新增的当前差距。

---

## 5. 建议优先级（后续实施时）

1. **P1-1 选择与复制闭环（G-01）**：屏幕级选区 + 拖拽 + copy-on-select + Ctrl+X 选区优先；这是 pi 与 fr 最直观的交互差距，也会顺带补上 G-09 的鼠标路由基础。
2. **P1-2 工具卡交互与渲染（G-10/G-11）**：timeline block 命中矩形 + 点击展开 + Ctrl+O 全局/按卡切换；按工具渲染（read/bash/edit/write 优先）+ 状态背景。
3. **P1-3 滚动/搜索/队列（G-05/G-06/G-07）**：整页滚动 + timeline 滚动条/跳底 + 内联搜索高亮 + Alt+Enter follow-up/Alt+Up 取回队列/中断回填。
4. **P1-4 设置/主题/键位/帮助（G-16/G-17）**：可搜索可修改的 TUI settings 面、主题切换与自定义主题、动作注册表 `/hotkeys`、启动帮助/警告；同时补 G-02（Other 编辑器）和 G-03（输入区视觉/几何）。
5. **P1-5 子代理 UI/交互（G-25）**：子代理进度数据/live 更新、目录面板状态/滚动/搜索/鼠标、delegation card 进度/usage/展开、实时预览（工具/思考/Markdown）、composer 发送模式与状态；保留 fr/dsh 子代理服务语义。
6. **P2**：预览换行/高亮（G-12）、Reasoning（G-13）、Markdown/diff（G-14）、用户消息/附件（G-15）、页脚/状态/补全/主屏/terminal attach（G-18~G-23）、许可窗口交互细节（G-24）；G-04 外部编辑器模式缺陷可随 G-22 一起修。

---

## 6. 范围与备注

- 本轮仅更新 `opt.md`，未改 `crates/fr-tui` 代码或测试。
- 用户裁决（2026-12-17）：**键位冲突按 pi 默认覆盖**。G-07 相关：运行中 `Alt+Enter` = follow-up、`Alt+Up` = 取回全部队列；换行保留 `Shift+Enter`/`Ctrl+J`；原 `Alt+Up/Alt+Down` 用户提示跳转迁移到 pi 的 `Ctrl+Up/Down`（及 `Ctrl+Shift+Up/Down`）。其余键位冲突在实施时同样以 pi 默认键为准（除非 dsh 协议/PRD 有明确相反要求，届时单独列出）。
- 和 pi 的对照以 TUI 交互/渲染为主；fr 特有且 pi 没有内置的面（`/terminal` attach、`/jobs`、审批/提问协议、子代理面板）也按“fr 自身交互仍粗糙”的标准记录（如 G-23~G-25），不把它们混同为 pi 已有功能。pi core 不内置审批卡和 subagent；其项目信任、扩展权限门、示例 subagent 扩展分别已在 G-24/G-25 说明。
- 原 `opt.md` 备注的 PRD 19.1 范围红线仍适用：内联图片、LaTeX/Mermaid、扩展主题/transformer 等能力是否纳入需先与 PRD 19.2/用户确认，不能直接照搬 pi；G-12~G-25 中标为终端能力/扩展形态/安全模型的项先做路径设计，再决定落地范围。
- 确定性缺陷优先于风格项：G-04（外部编辑器切错屏）、G-02（Other 不能中间编辑）、G-10（旧卡不可展开）属于可直接复现的交互缺陷；G-01/G-05/G-06/G-07 属于高频能力缺口。
