# M5 Web 样本页（静态原型，v2）

`doc/appendix-web-v3.md` 的可视化附件（v2 已归档，不再作为真源）：以 dsh（deepseek-harness `apps/web` +
`packages/client/ui-*`）的真实实现为基底移植的静态原型。零依赖、零构建——浏览器直接打开 `index.html` 即可。

## 移植原则（2026-11-22 用户裁定）

**直接复制 dsh 源码，不在其上重新发明。**

- `tokens.css` = `ui-theme/src/styles/design-platform.css` 逐字副本
- `dsh-base.css` / `dsh-elevation-font.css` / `dsh-scrollbar.css` /
  `dsh-corner-shape.css` / `dsh-focus.css` = `ui-theme/src/styles/` 对应文件逐字副本
- `theme.css` = `ui-web/src/base.css` 壳层职责（html/body 高度、字体栈、深色开关映射）
- 组件几何（AppFrame 列解算、SidebarRoot 折叠、ConversationRoot 76px header、
  InputBar 卡片、ToolRow、TerminalBlock / DiffBlock / SearchBlock / ReadBlock /
  JsonTree、QuestionComposer 审批卡、TodoPanel dock、PluginManagerPage、
  FilesBody、TrajectoryTable 族）全部按已读源码逐值转写，CSS Modules 类名
  映射为语义类名；数值、圆角、时长、z-index 层级不做任何"近似"

## 与 dsh 的偏差（仅两处，均为用户裁定）

1. 品牌 = Fly Rafter（自有标识占据 dsh 鲸鱼 logo 位；品牌名替代
   "DeepSeek Harness"）
2. 文案 = fr 自有措辞，不逐字使用 dsh 的 zh 字符串（语义与 dsh 对齐：
   placeholder、审批 fail-closed、运行状态、错误行等）

## 打开方式

```bash
xdg-open doc/appendix-web-sample/index.html   # 本机直接开
python3 -m http.server 4173 --directory doc/appendix-web-sample  # 或静态服务 :4173
```

## 覆盖面（PRD 18.5 能力清单对照）

| 能力 | 在样本哪里 |
|---|---|
| 1 会话列表与续用 | 侧栏工作区浏览器（搜索胶囊、会话行、水印 Show more）；点行切换会话 |
| 2 对话时间线 | 用户气泡、思考披露行、工具行（read/edit/bash 卡、IN-OUT 卡、diff 卡、终端卡）、turn 折叠头、深度求索中 shimmer |
| 3 审批界面 | composer 位 takeover 卡（QuestionComposer 几何）；允许一次 = `'allowed-once'`，拒绝/缺席 = `'unavailable'`（fail-closed 契约演示） |
| 4 任务 dock | TodoPanel（menu-surface 玻璃卡 + 进度摘要 + 折叠） |
| 5 输入卡 | InputBar（panel 圆角卡、attach 圆钮、mode chip、上下文水位环、统计 pill、34px 发送圆钮） |
| 6 对话宽度 | 输入卡两侧 10px col-resize 手柄（`--dsh-chat-user-width` 轴，680–920 clamp） |
| 7 右栏面板 | 文件树页签（dockkit 38px strip；拖拽手柄 300px–70% viewport；全屏态） |
| 8 轨迹视图 | TrajectoryToolbar（sticky 30px）+ TurnHeader（sticky 44px，880px 车道）+ 38px step cell（index/tag/text/time） |
| 9 会话日志浏览 | 全局面板「日志」：原始 v4 JSONL 行视图（行号 + 类型 + 载荷）、类型过滤 chip、全文搜索（命中高亮）、Pretty JSON 展开、下载 .jsonl（dsh 对位 = 会话日志下载面；fr 侧候选 `log/read` + `log/download`） |
| 10 设置面 | PluginManagerPage 形状的卡片页 + 深色模式 switch（即刻生效） |

另演示：三栏框架拖拽（264/280/420、右栏 300–70%、1024px 自动收起）、
侧栏 rail 折叠（slide + crossfade + rail-in）、quietBars 滚动条跟随指针、
亮/暗双主题（tokens 深色分支逐字来自 dsh）。

## 文件清单

```
index.html              结构（三栏框架 + 四个中心视图 + composer seat）
tokens.css              dsh design-platform.css 逐字副本（令牌表）
theme.css               壳层装配（html/body/深色开关映射）
dsh-base.css            dsh base.css 逐字副本
dsh-elevation-font.css  dsh gradient-shadow-text.css 逐字副本（elevation + 字体阶梯）
dsh-scrollbar.css       dsh scrollbar.css 逐字副本
dsh-corner-shape.css    dsh corner-shape.css 逐字副本
dsh-focus.css           dsh focus.css 逐字副本
layout.css              AppFrame.module.css + columns.ts 移植
sidebar.css             SidebarRoot + WorkspaceBrowser + Rows 移植
conversation.css        ConversationRoot + HeroShell + InputBar + StatsPills/ContextMeter + TodoPanel 移植
chat.css                ChatView + MessageItem + DisclosureRow + TextShimmer + ReasoningRow + TurnProcess + AssistantMarkdown 移植
composer.css            占位（composer 几何在 conversation.css / modals.css）
tool.css                ToolRow + ExitCodeBadge + ToolDetails 移植
blocks.css              CodeBlock + TerminalBlock + DiffBlock + SearchBlock + ReadBlock + JsonTree 移植
logview.css             日志浏览面 + Trajectory* 移植
modals.css              右栏面板 + QuestionComposer + Button + pmPage + FilesBody + Toast 移植
app.js                  静态样本逻辑（列解算逐值、折叠、quietBars、审批、日志、轨迹）
```

## v3 待补（2026-11-22 附录 v3 裁决）

按 `doc/appendix-web-v3.md` §10，W1-e 前样本必须补：plan 面板、goal 面板、fork 入口、附件上传/拖拽/粘贴/草稿预览、斜杠命令菜单；roster 面（terminal/jobs/workspace/files/schedule/subagents/settings/pluginManager/deliverables）按 W4–W5 逐步补。当前 v2 样本不含这些面，不能作为对应切片的组件真源。
