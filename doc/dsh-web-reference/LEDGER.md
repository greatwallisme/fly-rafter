# dsh web 渲染面 + 交互 逐项台账（唯一权威，1→N 全覆盖，不许漏）

> 真源：dsh `687f282e86`，真机 `pnpm dsh web`。证据在本目录 `shots/`（31 张真机截图）+ `dom/`（DOM 快照）。每条：**编号 / 面 / 证据(截图文件 或 源码路径) / 行为 / fr 结论**。
> 状态标记：✅有真机截图 · 📄仅源码级(未真机截，行为以源码为准) · ❌fr 缺失 · △fr 部分/需改。
> **口径（2026-12-22 更新）**：本台账是 dsh 渲染面/交互结构参照的唯一权威（1→N 全覆盖）；最后一列「fr」是 2026-12-01 首次审计的基线快照，**不代表当前实现状态**。当前 fr 实现与偏差以 `doc/prd.md` 18.5/§19.2 决策记录及 `specs/generated/` Web 合约、`web/` 代码与测试为准；新增/修改 Web 面仍须逐条对照本台账的 dsh 行为与证据。

---

## A. 左侧栏（sidebar）

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| A1 | 品牌标+版本chip | 02-landing-empty.png | logo + `DSH Local Build` + `0.2.1-rc.2-687f282…` 胶囊；右折叠钮 | △ fr 有品牌无版本 chip |
| A2 | New Session 按钮 | 02 | 居中灰底 + 图标 + ⌘N | △ 文案/快捷键对齐 |
| A3 | 面板列表 Plugins | 03-plugins-list.png | 图标+名，当前项高亮 | ❌ fr 无 Plugins 入口 |
| A4 | 面板列表 Automation tasks | 05 | 同上 | ❌ fr 无 |
| A5 | Workspaces 区头 | 02 | `Workspaces` + 搜索/视图/新建 3 图标 | △ fr 1 空搜索框 |
| A6 | 空会话态 | 02 | 居中信封 + `No sessions yet` | ❌ fr 无空态图标文案 |
| A7 | workspace→会话行 | 02/21 | 分组树，行含标题/时间/状态点/溢出菜单 | △ 有行，菜单/状态待对齐 |
| A8 | 会话行 5 项菜单 | 📄 sidebar.workspaces.session.menu.item + ui-workspace | pin/rename/fork/archive/删除 | △ fr 实现待对齐 |
| A9 | 底部 More 账号菜单 | 06-account-menu.png | 弹 Settings/Feedback/Sign in | ❌ fr 无 |
| A10 | 折叠 rail | 13-sidebar-collapsed.png | 折叠 56px 图标 rail | △ fr 有折叠，rail 形态待对齐 |

## B. 主面板（切换中栏的顶层页）

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| B1 | conversation（默认） | 08/24 | 对话主面板 | ✅ |
| B2 | Plugins 主面板列表 | 03-plugins-list.png | Built-in plugin settings 卡（Subagent/Web search/Agent loop/Shell）+ Experimental（Agent Teams/Voice/Auto Auth Review/Dev Tools，各带开关）+ Add plugin | ❌ fr 无 |
| B3 | Plugins 钻取配置表单 | 04-plugin-subagent.png / 04-plugin-shell.png / 04-plugin-agent-loop.png / 04-plugin-web-search.png | 表单页带 `‹ Plugins` 返回 + 字段 + Save（Subagent: depth/parallelism/model 开关；Shell: timeout/output-cap） | ❌ fr 无 |
| B4 | Automation tasks 主面板 | 05-automation-empty.png | All/Enabled/Inactive tab + 搜索 + New + 空态时钟 | ❌ fr 无 |
| B5 | Automation 新建表单 | 05b-automation-new.png | New 打开建任务表单 | ❌ fr 无 |
| B6 | plugin-market tab | 📄 ui-plugin-market plugins.tab | Plugins 页的市场子 tab（装第三方） | ❌ fr 无（PRD 19.2 已登记） |

## C. 设置（Settings 浮层）

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| C1 | 浮层形态 | 07-settings-general.png | 盖中栏弹层 + `Open configuration file` + × | ❌ fr 是整页，非浮层 |
| C2 | 左导航 4 节 | 07-* | General/Models/Built-in plugins/Agent presets | △ fr 12 横 tab，导航形态不同 |
| C3 | General 表单 | 07-settings-general.png | Permission/Language/Appearance(Light/Dark/System 卡)/Font size/Work details/Collapse/Show coding view | △ fr 有外观等，控件形态待对齐 |
| C4 | Models 表单 | 07-settings-models.png | DeepSeek deepseek-official + API key（留空用 env）+ Customized settings + Apply + Add model provider | △ fr 模型节存在，形态待对齐 |
| C5 | Built-in plugins 子页 | 07-settings-built-in-plugins.png | Session plugins 分组卡（persona/agent-instructions/time-context/tool-bash/…，各带 Disabled 标）+ Standard mode 下拉 | ❌ fr 无此子页 |
| C6 | Agent presets 子页 | 07-settings-agent-presets.png | preset 列表/编辑 | △ fr AgentPresetSection 部分 |
| C7 | Account 面板 | 📄 ui-settings-account | 登录/登出/额度 + shell.quota-notice | ❌ fr 无 account |
| C8 | Session-log 上传开关 | 📄 ui-settings-session-log | 仅官方 API 时出现的上传开关 | ❌ fr 无上传域 |
| C9 | Shortcuts 设置 | 📄 ui-shortcuts | 键盘快捷键设置项 | ❌ fr 无 |
| C10 | Models onboarding | 📄 ui-settings-models settings.onboarding | 首启模型引导 | ❌ fr 无 |

## D. 对话空态 hero（无会话时）

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| D1 | hero 外形 | 08-conversation-empty.png | 居中 logo + `Into the Unknown` + `Preview` 胶囊 + Choose workspace/Standard mode 行 + 虚线 composer | ❌ fr 空白 + composer 贴底 |
| D2 | workspace 未选门 | 08 | composer 占位 `Choose a workspace to start`，必须先选 workspace | ❌ fr 无此约束 |
| D3 | 目录选择弹窗 | 09-choose-workspace.png / 10-workspace-chosen.png | Select Workspace Directory：面包屑 + 目录树 + New folder/Show hidden + Cancel/Open | △ fr 有目录选择，形态待对齐 |
| D4 | Standard mode 下拉 | 10-standard-mode.png | 选 permission mode（Read Only/Workspace Write/…） | △ fr 有审批/沙箱设置，无 composer 底座下拉 |

## E. 对话时间线（conversation.chat.node）——15 种节点

| # | 节点 | 证据 | 行为 | fr |
|---|------|------|------|-----|
| E1 | user | 24-turn-settled.png | 右对齐气泡 + 时间 + 复制 | ✅ |
| E2 | steering | 📄 UserMessageNodeView key=steering | 运行中插入的人类消息（同 user） | ❌ fr 无 |
| E3 | context | 📄 ContextMessageNodeView | 合成上下文折叠行（不画成气泡） | △ fr 按 source.kind 跳过，不折叠 |
| E4 | turn-trigger | 📄 TurnTriggerNodeView | 触发本轮通知（title+explanation） | ❌ fr 无 |
| E5 | system-prompt | 📄 SystemPromptRow | system-prompt 及更新行（可展开） | ❌ fr 无 |
| E6 | assistant-step | 24/25 | assistant 输出：Markdown + 代码块高亮 + 动作行 + usage | ❌ fr 纯文本（见 F） |
| E7 | command | 📄 CommandNodeView + conversation.chat.commandview | 命令卡按 command name 特化 | ❌ fr 无 |
| E8 | manual-compaction | 📄 ManualCompactionNodeView | 手动 /compact 标记 | ❌ fr 无 |
| E9 | compaction | 📄 CompactionNodeView | 自动压缩摘要卡 | ❌ fr 无 |
| E10 | model-retry | 📄 RetryNodeView | 重试行（scheduled/started/active/cancelled + delay + failure） | ❌ fr 无 |
| E11 | turn-error | 📄 TurnErrorNodeView | 本轮错误（按 code：SIGNED_OUT/INTERRUPTED/QUOTA/AUTH… + code 徽标） | ❌ fr 无 |
| E12 | turn-max-tokens | 📄 TurnMaxTokensNodeView | max-tokens 警告行 | ❌ fr 无 |
| E13 | turn-process | 25-tool-and-reasoning.png + dom(25) `turn-process`×14 | `Completed in 1s ⌄` 折叠行——**推理+工具卡默认折进这行** | ❌ fr 无 |
| E14 | turn-tail | 24 | 轮尾动作行（copy/👍/👎/branch/Usage）+ 性能 | △ fr 有部分动作，无 usage/性能 |
| E15 | unknown | 📄 UnknownNodeView | 未知 surface（JsonBlock） | △ fr other 跳过 |

## F. assistant 内容渲染（E6 展开；fr 核心短板）

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| F1 | Markdown 正文 | 24 | 标题/粗体/列表/链接/表格经 MarkdownText（micromark+shiki） | ❌ 纯文本 |
| F2 | 代码块 | 24 | 语言标签 + 复制 + 展开 + 高亮 | ❌ 无 |
| F3 | reasoning 块 | 25+dom | MarkdownText variant=compact，独立 disclosure，槽可替换 | ❌ 纯文本 |
| F4 | 图文块/gallery | 📄 AssistantMarkdown image + conversation.chat.message.images | 连续 image 合 gallery | ❌ 丢弃 |
| F5 | 文件提及/路径图片 | 📄 MarkdownText fileMentions/pathImages | inline-code 引用可点、路径图片解析 | ❌ 无 |
| F6 | 流式/中断态 | 📄 streaming / message.stopped | 流式渲染 + 中断 stopped 标记 | ❌ 无 |
| F7 | 动作行 | 24 | copy/👍/👎/branch/Usage+t 时间 | △ 部分 |

## G. 工具卡（tool.call.toolview / command）

| # | 卡 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| G1 | ToolCallTree | 📄 ui-tool ToolCallTree.tsx | 根/子树，按 tool name 分派，phase preparing/start/result | ❌ fr 一行 |
| G2 | bash-sample | 📄 toolviews/bash-sample | 终端样 + 输出 | ❌ |
| G3 | file-mutation(edit/write/diff) | 📄 toolviews/file-mutation-row | diff/变更 | ❌ |
| G4 | read / read-family / read-image | 📄 toolviews/read-* | 带行号/图像 | ❌ |
| G5 | search | 📄 toolviews/search-row | 命中列表 | ❌ |
| G6 | web | 📄 toolviews/web-row | 网页搜索卡 | ❌ |
| G7 | todo | 📄 toolviews/todo-row | 清单 | ❌ |
| G8 | ask-question | 📄 toolviews/ask-question-row | 提问卡 | ❌ |
| G9 | details | 📄 toolviews/details-row + ToolDetails | 通用详情展开 | ❌ |
| G10 | GenericToolCard | 📄 GenericToolCard | 兜底 | △ fr 仅此形态 |
| G11 | 扩展 toolview：deliverables | 📄 ui-deliverables tool.call.toolview | 交付物卡 | ❌ |
| G12 | 扩展 toolview：schedule | 📄 ui-schedule tool.call.toolview | 定时任务卡 | ❌ |
| G13 | 扩展 toolview：skill | 📄 ui-skill tool.call.toolview | skill Instructions 卡 | ❌ |

## H. composer（输入区）

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| H1 | 底座控件 | 24/25 | `+` | `Workspace Write ▾`（权限）| `DeepSeek-V4.1-Flash 1017 High ▾`（模型+推理档）| 发送钮 | ❌ fr 无权限/模型底座下拉 |
| H2 | 斜杠菜单 | 11-composer-slash.png | Add(File/Goal/Plan/Feedback) + Commands(Compact/Permission)，带描述 | △ 分组/文案待对齐 |
| H3 | @ 引用菜单 | 12-composer-at.png | 文件先于会话 + 下钻 | △ 待对齐 |
| H4 | 附件/图片 | 📄 conversation.input.attachments | 上传/预览/rail | △ 有 rail |
| H5 | 队列 dock | 📄 conversation-queue-dock | 排队消息 dock | ❌ |
| H6 | todo dock | 📄 conversation-todo-dock | 运行时 todo 清单 dock | ❌ |
| H7 | 状态栏 | 24 | `N turns N steps · tok/s` | `tok` | `Cache hit %` | `%` | ❌ fr 无 |

## I. 右栏 dock（rightbar / sidebar.right）—— fr 整块缺失

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| I1 | 打开钮 | 📄 conversation.session.header.corner + 24 `···` | header 角打开右栏 | ❌ |
| I2 | Dock 套件 | 14-rightbar-open.png + 📄 ui-dockkit | 分裂树/多 tab/拖拽/浮窗/undo/Fast-WAI-ARIA | ❌ |
| I3 | Start 启动页 | 14 | Workspace files / New terminal 两卡 | ❌ |
| I4 | Split/Fullscreen/Collapse | 14 | 右上三控件 | ❌ |
| I5 | Workspace files tab | 15-rightbar-terminal.png(seats)+📄 ui-sidebar-files | 文件树浏览 | ❌ |
| I6 | terminal tab | 📄 ui-sidebar-terminal | 终端 dock tab（fr 塞中栏） | ❌ |
| I7 | browser tab | 📄 ui-sidebar-browser | 浏览器 tab | ❌ |
| I8 | documentpreview tab | 📄 ui-sidebar-documentpreview | excel/pdf/office 预览 | ❌ |
| I9 | 右栏呈现 | 📄 ui-sidebar-right | 普通/全屏，<768 全屏 | ❌ |

## J. 会话 header

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| J1 | auto title | 24 (`# Answer`) | session-title 生成 | ❌ fr 无自动标题 |
| J2 | Standard mode 标 | 24 | 权限模式显示 | ❌ |
| J3 | Chat/Trajectory tab | 24 | 视图切换 | ❌ fr 无轨迹 |
| J4 | `···`+折叠 | 24 | 更多菜单+折叠 | △ |
| J5 | 子代理谱系 | 📄 ui-subagent header.lineage | 子会话面包屑 | △ 有 SubagentLineage |

## K. conversation 子面 / 动态态（需特定触发；源码级）

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| K1 | 审批卡 | 28/29(Read Only 未弹，auto-deny)+📄 ui-approval | 工具 ask 时接管 composer，允许/拒绝 waterfall | △ fr 有 ApprovalCard，形态待对齐 |
| K2 | 提问卡 | 📄 ui-user-questions | 倒计时/选项/跳过/重开/持久化 | △ 有 QuestionCard，缺倒计时/持久化 |
| K3 | 目标条 | 📄 ui-goal | 编辑/暂停/恢复/清除 + /goal command 气泡 | △ 有 GoalBar，待对齐 |
| K4 | 计划模式+右栏审阅 | 📄 ui-plan | /plan 进入、提交自动开右栏、card 可重开 | ❌ fr 无右栏审阅 |
| K5 | 子代理活动流 | 📄 ui-subagent | 活动/token/耗时 + follow-up/Stop | ❌ |
| K6 | 轨迹 Trajectory | 📄 ui-trajectory | turn-aware 账本 + inspector + 虚拟化 | ❌ fr 无 |
| K7 | 交付物卡 | 📄 ui-deliverables (E/G11) | 改动文件卡 + inline 引用链接 | △ |
| K8 | skill 卡 | 📄 ui-skill | `/name` 调 + Instructions 卡 | ❌ |
| K9 | workflow run 节点 | 📄 ui-workflow-run | phases/members 树 | ✅ fr 已实现（2026-12-24：`web/src/components/workflow/`；`tool-workflow/*` 折叠 + 状态折叠 + live 子会话导航） |
| K10 | secret-mask | 📄 ui-secret-mask | 粘贴 key 渲染时打码 | ❌ |
| K11 | reference | 📄 ui-reference | @ 原子引用 | △ |

## L. 全局

| # | 项 | 证据 | 行为 | fr |
|---|----|------|------|-----|
| L1 | 首次 Preview Notice | 00-firstrun-notice.png | Continue | ❌ |
| L2 | 首次 Get started | 01-firstrun-getstarted.png | Sign in / Add API Key | ❌ |
| L3 | shell.overlay/quota-notice | 📄 | 配额提示等 overlay | ❌ |
| L4 | 主题令牌 | 📄 ui-theme | 调色板/字号/font 变量 | ✅ fr 移植令牌 |
| L5 | 授权/沙箱模式 | 28-readonly-mode.png | Read Only / Workspace Write /danger-full-access | △ |

---

## 统计（对账，逐项实数）
- 总条目 **102**：A10 B6 C10 D4 E15 F7 G13 H7 I9 J5 K11 L5。
- ✅真机截图覆盖：A1-2/A5-7/A10, B1-5, C1-6, D1-4, E1, E6, E13-14, F1-3, F7, J1-4, L1-2, L5 等（约 28 条）。
- 📄仅源码级：E2-5/E7-12/E15, G1-13, H4-7, I1-9, C7-10, B6, K1-11 等（约 55 条）。
- ❌fr 缺失/未实现：约 70 条；△fr 部分/需改：约 20 条；✅fr 已对：约 12 条。
- **下次开发以本 102 条为 checklist，每条须有对应实现 + 测试。**

## 已知未真机截图（源码级已记录，触发代价高，不阻塞构建）
审批卡实弹、提问卡实弹、计划审阅右栏、子代理活动、轨迹内容、compaction/retry/error/maxtokens 节点、右栏内部各 tab、从 web 经 onboarding 的 account/session-log/shortcuts。这些行为已由上表源码路径锁定；实现时以源码为准，真机复验留到该面开发时。

## 附录：真机采集方法与真源教训（合并自原 ANALYSIS.md）

### 真源规矩（根因教训，必须保留）

- 曾自画静态「样本页」当组件真源并写字节级测试锁死，五道门全绿却对齐了一个不存在的界面。
- **真源必须是真机 dsh 截图/DOM/交互或 dsh 源码，不是任何人手画的样本页。** 本目录 `shots/` + `dom/` + `LEDGER.md` 是唯一结构/交互真源；样本页及其断言已在 2026-12-01 删除，不得复活。

### 真机采集方法（复现步骤）

1. 起 dsh：`pnpm install; pnpm run build; pnpm dsh web --no-open`（官方三连，约 85s build），服务默认 `http://127.0.0.1:3080`。
2. 用真 Chromium（Playwright）1280×720，逐面点击驱动后截图 + 抓 `#root.outerHTML`，分别落 `shots/` 与 `dom/`。
3. 首次弹窗关闭：`[role=dialog] [aria-label*="Close"]` 或 Continue；面板导航用 `button[aria-label="Plugins"|"Automation tasks"|"Account menu"|"New session"|"Collapse sidebar"]`。
4. 钻取配置：点击插件卡（Subagent/Web search/Agent loop/Shell）→ 表单页（带 `‹ Plugins` 返回）。
5. composer 前置：先 `Choose workspace` → 选目录 → `Open`，再 `/`、`@`。
6. 证据清单：`shots/` 31 张真机截图 + `dom/` 同名 `#root` DOM 快照（00/01 首启、02 landing、03/04 Plugins、05/05b Automation、06 账号菜单、07 settings 四节、08/09/10 空态与工作区、11/12 slash/@、13 折叠、14–16 rightbar、20–29 流式/工具/审批/只读、30–33 轨迹/统计）。

### fr 实现现状入口（替代原 ANALYSIS 的差异总表）

原 `ANALYSIS.md`/`COVERAGE-AUDIT.md` 中的「fr 现状/差距」表已过时并删除：Web 前端已补齐 Markdown 块模型（`web/src/components/AssistantMarkdown.tsx` + `ui-primitives/markdown/`）、工具调用树（`web/src/components/tool/ToolCallTree.tsx`）、Plugins/Automation 主面板（`plugins/PluginsMainPanel.tsx`、`automation/AutomationPanel.tsx`）、Settings 与右栏 dock 等。当前差距、结构差异与验收以 `doc/prd.md` §18.5/§19.2、`specs/generated/` 的 Web 合约及 `web/src`/`web/tests` 为准；下表 dsh 行为描述与证据仍为逐面对照基准。
