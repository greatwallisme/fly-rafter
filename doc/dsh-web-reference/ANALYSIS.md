# dsh web 真机参照 + fr 差距分析（下一次开发凭据）

> 来源：本机 dsh checkout `687f282e86`（README 官方 `pnpm install → pnpm run build → pnpm dsh web`，build 9/9 gates PASS），真机运行于 `http://127.0.0.1:3080`。
> 采集方法：真 Chromium（Playwright）1280×720，逐面点击驱动后截图 + 落 DOM（`shots/*.png`、`dom/*.html`）。
> 结论口径：fr 必须**以本目录的真机 dsh 为唯一结构/交互真源**，不得再用任何"静态样本页"（已于本次删除：`doc/appendix-web-sample/` 是我杜撰的非 dsh 界面，连同 `web/tests/sample-source.test.ts`、`crates/fr/tests/web_frontend_contract.rs` 的字节拷贝断言、`scripts/web-sample-probe.sh` 一并移除）。

## 0. 根因（必须记住，避免重犯）

- W0 阶段我**自己写了一份静态"样本页"**当组件真源，再 1:1 抄它、并用字节级测试锁死"必须和样本一模一样"。
- 但样本页 ≠ dsh 真身：样本侧栏是 `对话/轨迹/日志/设置`，真 dsh 是 `New Session / Plugins / Automation tasks / Workspaces / More`。
- 结果：五道门全绿 = "抄样本抄得准"，**没有一道门校验"样本 = dsh"**。1:1 对齐了一个不存在的界面。
- 教训：**真源必须是真机 dsh 截图/DOM/交互，不是任何人（含我）手画的样本。** 验收门必须"逐面 vs dsh 真机"。

## 1. dsh 真机总体结构（截图证据见括号）

- **三栏**：左 Sidebar | 中主面板 | （右栏按需：终端/文件等 dock，M5 fr 未达）
- **左栏（Sidebar）**（`02-landing-empty.png`）自上而下：
  1. Logo 行：品牌标 + `DSH Local Build` + **版本号 chip（0.2.1-rc.2-687f282…）**；右侧折叠按钮
  2. `New Session` 按钮（居中、灰底、带 ⌘ 键提示）
  3. 面板列表（plugin 贡献）：`Plugins`、`Automation tasks`（带图标，当前项高亮）
  4. `Workspaces` 区标题 + 搜索/视图选项/新建工作区 三图标
  5. 会话区：空态=居中信封图标 + `No sessions yet`；有 workspace 时列 workspace→会话行
  6. 底部：`More`（账号菜单）
- **底部账号菜单**（`06-account-menu.png`）：弹出 `Settings / Feedback / Sign in`
- **中栏空态 = hero**（`08-conversation-empty.png`）：居中 `🤖 Into the Unknown` + `Preview` 胶囊；下一行 `📁 Choose workspace ▾` `⚙ Standard mode ▾`；虚线圆角 composer 框（占位 `Choose a workspace to start`，左 `+`，右发送圆钮）
- **首次运行**（`00/01`）：Preview Notice 弹窗（Continue）→ Get started 弹窗（Sign in / Add API Key）

## 2. 逐面真机行为（fr 必须对齐）

### Plugins（`03-plugins-list.png`、`04-plugin-*.png`）
- 打开 = **整块主面板**（替换中栏，非浮层）：标题 `Plugins` + `Add plugin` 按钮（右上）。
- `Built-in plugin settings` 卡片列表：Subagent / Web search / Agent loop / Shell（每项图标+名+描述）。
- `Experimental plugins` 列表：Agent Teams / Voice input / Auto Authorization Review / Developer Tools …（各带 `Experimental` 标签 + 启用开关，右侧 `More`）。
- 点任一卡片 → **子树配置表单页**（`04-plugin-subagent.png` 有 `‹ Plugins` 返回；Subagent 表单：`Limits`（Maximum recursion depth=1、Subagent parallelism limit=8）+ `Model selection`（Allow agents to choose… 开关）+ `Save`；`04-plugin-shell.png`：Command timeout(ms)=60000、Output cap per stream(bytes)=64000 + Save）。
- **fr 现状：完全没有此面**（fr 把插件塞进设置里，只读）。

### Automation tasks（`05-automation-empty.png`）
- 整块主面板：标题 + `New` 按钮；筛选 tab `All / Enabled / Inactive`；搜索框；空态=时钟图标 + `No tasks yet. Tasks created in your sessions appear here.` + `New automation task` 按钮。
- **fr 现状：无此面**（fr 的 schedule 是另一套入口/形态）。

### Settings（`07-settings-*.png`）
- 形态 = **浮层弹窗**（盖中栏，右侧留边），非整页。
- 顶部：`Settings` 标题 + `Open configuration file` 按钮 + `×` 关闭。
- 左侧导航：`General / Models / Built-in plugins / Agent presets`（带图标）。
- General 表单（右）：`Permission`（Workspace Write ▾）、`Language`（English ▾）、`Appearance`（Light/Dark/System 三张卡片，选中 System 高亮）、`Font size`（14 px ▾）、`Work details`（Detailed ▾）、`When to Collapse Work Details`（On completion ▾）、`Show coding view`（开关）。
- **fr 现状：整页 + 12 个横排 tab（Web服务/模型/Agent preset/审批/沙箱/压缩/Agent 循环/Shell/子代理/Web 工具/外观/插件）——形态、导航、节清单全不同。**

### 对话 composer（`11-composer-slash.png`、`12-composer-at.png`）
- **前置规则：composer 需先选 workspace**（未选时占位 `Choose a workspace to start`，`Choose workspace` 打开目录选择弹窗 `Select Workspace Directory`：Home/目录树 + New folder/Show hidden files + Cancel/Open）。
- composer 底座：`+`（附件/指令）| `Workspace Write ▾`（权限/沙箱模式）| 右侧 `Select model ▾` | 发送圆钮。
- `/` 斜杠菜单（`11`）：分 **Add**（File/Goal/Plan/Feedback）与 **Commands**（Compact/Permission）两组，每项右侧描述。
- `@` 引用菜单（`12`）。
- **fr 现状：composer 无需选 workspace 即可发；斜杠菜单分组/文案不同；无 Workspace Write / Select model 这两个底座控件。**

### 折叠态（`13-sidebar-collapsed.png`）
- 折叠成图标 rail（宽 ~56px），图标列居中，顶部折叠钮变化。

## 3. fr 与 dsh 差异总表（开发待办）

| # | 面 | dsh 真机 | fr 现状 | 待办 |
|---|---|---|---|---|
| 1 | 侧栏入口 | New Session / Plugins / Automation tasks / Workspaces / More | 只剩 New Session / 工作区 / 设置（已删 对话·终端·preset） | 补 Plugins、Automation tasks 面板入口 |
| 2 | Plugins 主面板 | 卡片列表 + 钻取配置表单（真实可编辑+Save）+ Add plugin | **无** | 新建 Plugins 主面板 + 配置表单 |
| 3 | Automation tasks 主面板 | 列表 + 筛选 + New + 空态 | **无**（schedule 另套） | 新建 Automation tasks 面板 |
| 4 | Settings | 浮层 + 4 左导航 + 功能型 General | 整页 + 12 横 tab | 改浮层形态 + 导航/节对齐 |
| 5 | 账号菜单 | More → Settings/Feedback/Sign in | 无 | 加底部 More 菜单 |
| 6 | 对话空态 | 居中 hero（logo/title/Preview/workspace/mode/虚线 composer） | 空白，composer 贴底 | 实现 hero 空态 |
| 7 | composer workspace 前置 | 必须选 workspace 才能发 | 无此约束 | 加 workspace 选择门 |
| 8 | composer 底座控件 | Workspace Write ▾ / Select model ▾ | 无（模型选择散在别处） | 加两底座下拉 |
| 9 | 斜杠菜单 | Add(File/Goal/Plan/Feedback)+Commands(Compact/Permission)，带描述 | 分组/文案不同 | 对齐分组与文案 |
| 10 | @ 引用菜单 | 有 | 有（需对齐形态） | 对照 `12` 调 |
| 11 | 版本 chip | Logo 下 `0.2.1-rc…` | 无 | 加版本显示 |
| 12 | 首次引导 | Preview Notice + Get started | 无 | 视需要加 |
| 13 | 终端/右栏 dock | 右栏 dockkit 面 | 之前放中栏（已删入口，现不可达） | 按 dsh 右栏 dock 重建 |
| 14 | 中栏 tab 条 | 无 | 已删 | ✓ |
| 15 | 侧栏 preset chips | 无 | 已删 | ✓ |
| 16 | 侧栏 对话/终端 行 | 无 | 已删 | ✓ |

## 4. 交互驱动方式（下次自动化照此）

- 起：`pnpm install; pnpm run build; pnpm dsh web --no-open`（官方三连，约 85s build）。
- 关闭首次弹窗：`[role=dialog] [aria-label*="Close"]` 或 Continue。
- 面板导航：`button[aria-label="Plugins"|"Automation tasks"|"Account menu"|"New session"|"Collapse sidebar"]`。
- 钻取配置：面板内点击卡片文案（Subagent/Web search/Agent loop/Shell）→ 表单页有 `‹ Plugins` 返回。
- composer 前置：先 `Choose workspace` → 选目录 → `Open`，再 `/`、`@`。
- 抓取：每面 `screenshot` + `#root.outerHTML` 落 `shots/` 与 `dom/`。

## 5. 证据清单（本目录）

`shots/`：00-firstrun-notice, 01-firstrun-getstarted, 02-landing-empty, 03-plugins-list, 04-plugin-{subagent,web-search,agent-loop,shell}, 05-automation-empty, 06-account-menu, 07-settings-{general,models,built-in-plugins,agent-presets}, 08-conversation-empty, 09-choose-workspace, 10-workspace-chosen, 10-standard-mode, 11-composer-slash, 12-composer-at, 13-sidebar-collapsed。
`dom/`：同名 `.html`（`#root` 结构快照，用于逐节点比对）。
`dsh-web.log`：启动日志（含 URL/token，token 每次重启变化）。

## 6. 内容渲染对比（源码对源码）——fr 的致命短板

dsh 渲染层（`ui-chat/src/client/chat/`）：
- `AssistantMarkdown.tsx`：assistant 正文按 **blocks 数组逐块**渲染：
  - `text` → `<MarkdownText text streaming fileMentions pathImages labels>`（完整 Markdown：标题/列表/粗体/行内码/```代码块```/链接/图片/表格；文件提及可点；路径图片解析；流式增量）
  - `reasoning` → `ProcessReasoning` + `ReasoningRow` + `ReasoningContent`（`<MarkdownText variant=compact>`，独立可展开 disclosure，有 `conversation.chat.reasoning.body` 可替换槽位）
  - `image` → 连续 image 块合成 gallery（`renderSlot('conversation.chat.message.images')`）
  - `tool-call` → 交 tool 行分组（ChatView 分组）
  - 未知块 → `<JsonBlock>`（带 truncated 标签）
  - 中断 → `message.stopped` 标记；流式 `data-streaming`
- `ReasoningContent.tsx`：推理内容走 `MarkdownText variant=compact`。

fr 渲染层（`web/src/components/ChatFlow.tsx`）：
- assistant 正文：`<div className="assistantBody">{text}</div>` —— **纯文本直插，零 Markdown**。
- reasoning：`ReasoningRow` 标题「思考」+ `firstLineOf(text)` 摘要 + `<div className="thinkBody">{text}</div>` —— **纯文本**。
- `messageTextOf`：只拼 `type==='text'` 块成**一个字符串**；`reasoningTextOfEvent` 只拼 reasoning —— **拍平，丢 block 结构**。
- **image 块、未知块被丢弃**（不渲染）。
- 无流式渲染标志、无中断 stopped 标记。
- **package.json 无任何 markdown 依赖**（remark/marked/rehype 全无）。

差距结论：
1. fr 不渲染 Markdown（粗体/代码块/列表/链接/图片/表格 全废）。
2. fr 推理块不渲染 Markdown。
3. fr 丢弃 image/未知块（dsh 用 gallery / JsonBlock）。
4. fr 无流式态/中断态标记。
5. fr 把多块拍平成字符串，丢失 block 模型。

这是**内容渲染引擎没实现**，不是样式微差。下一次开发的硬指标：移植 dsh 的 block 模型 + MarkdownText（代码块高亮/文件提及/路径图片）+ image gallery + JsonBlock + 流式/中断态 + reasoning 槽位。

## 7. 工具调用渲染对比（源码对源码）——fr 只有一行

dsh（`ui-tool/src/client/tool/`）：
- `ToolCallTree.tsx`：根调用/子调用**组合成树**，按 tool name **键控分派**到专用卡；phase 三态 `preparing / start / result`；结果块可再带子调用。
- 专用 tool 视图（`toolviews/`，11 种）：`bash-sample`、`file-mutation-row`（edit/write/diff）、`read-row` / `read-family-row` / `read-image-row`、`search-row`（grep/glob）、`web-row`、`todo-row`、`ask-question-row`、`plan-summary`、`details-row`、`GenericToolCard`。
- 能力：每个工具按类型渲染专属 UI（bash 终端样、文件变更 diff、读取带行号、搜索命中列表、todo 清单…），可展开详情（`ToolDetails`）、可打开文件（`openFile`）、图像加载（`loadImage`）、可 inspect 调用。

fr（`web/src/components/ChatFlow.tsx` `type==='tool/call'`）：
- 单一通用行：`disclosureRow` = 无图标占位 + 工具名 + **summary 文本**（`messageTextOf`），**无展开体**、**无结果渲染**、**无按工具类型区分**、**无分组/树状**、**无 diff/图像/文件打开**。
- `tool/result` 事件完全不渲染（只有 `tool/call` 分支）。

差距：dsh 是有类型、可分派、可展开、连结果、分树的工具渲染系统；fr 是"工具名 + 一行摘要"。下一次开发硬指标：移植 ToolCallTree（分派 + phase + 子树）+ 各 toolview（至少 bash/file-mutation/read/search/web/todo/generic）+ ToolDetails 展开 + 结果块 + openFile/loadImage。

## 8. 差异总览（下一次开发凭据，按严重度）

严重（渲染引擎缺失，非样式）：
1. Markdown 渲染全缺（正文 + 推理）——§6
2. block 模型缺失（image/未知块丢弃、多块拍平）——§6
3. 工具调用卡体系缺失（11 类 toolview + 树 + 结果）——§7
4. 流式态/中断态标记缺失——§6

结构（壳模型不同）：
5. 无 Plugins 主面板（卡片 + 配置表单 + Add plugin）
6. 无 Automation tasks 主面板
7. Settings 形态错（整页 vs 浮层 + 左导航）
8. 无账号 More 菜单
9. 对话空态无 hero（logo/Preview/workspace/mode/虚线 composer）
10. composer 无 workspace 前置门、无 Workspace Write / Select model 底座控件
11. 侧栏缺 Plugins/Automation 入口；终端无右栏 dock（当前不可达）
12. 版本 chip / 首次引导缺

已对齐（本次删对了）：
- 删自造 preset chips、中栏 tab 条、侧栏对话/终端行
- 修 系统注入消息泄漏、终端 create 空 memo bug、布局塌陷、PRD 串
