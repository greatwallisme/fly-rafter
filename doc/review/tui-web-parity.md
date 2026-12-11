# TUI ↔ Web 能力对齐清单

- 日期：2026-12-11
- 范围：`fr-tui`（PRD 18.2）与 Web 入口（PRD 18.5、web bundle、`fr-web-api`、`web/src`）的用户可见能力对照
- 性质：能力审计与优先级建议，不是实现承诺；量级为相对切片数（S/M/L/XL），不含具体工时
- 结论：**TUI 缺的不是几条命令，而是 Web 的整层客户端能力**。P0 的 `/model`、`/status`、`/resume` 与 schedule 服务面已于 2026-12-11 落地，P1 的会话切换/重命名/fork、队列编辑、图片与 `@session` 引用、权限 catalog、plan/goal 状态段也已落地。2026-12-11 的 P2 补足片新增 `/plugins`、`/mcp`、`/config` 只读管理面，`/key` 凭证录入、`/changes` 变更查看与 `/terminal` 单终端 attach；设置写表单、插件安装/启停、MCP 增删与多 tab/dock 仍不做。浏览器、文档预览、拖拽、分栏 dock 等终端结构性不适合的能力不做 1:1。

---

## 0. 摘要

### 0.1 三个数字

| 维度 | TUI | Web |
| --- | --- | --- |
| 默认 bundle 行数 | 31 | 39 |
| 入口注入 / RPC 面 | 27 个 inject | 26 个 RPC namespace / 109 个方法 |
| 会话模型 | 单会话（boot 创建或 `--session-id` 采纳） | 多会话（列表、切换、fork、pin/archive） |
| 界面骨架 | 单列 band-stack + overlay | 侧栏 + 主面板 + 右 dock + 设置页 |
| 固定斜杠命令 | 29 条（5 内置 + 24 本地）+ 动态 skills | 8 项斜杠菜单 + 各面板动作 |

### 0.2 最该先补的五项

1. `/model`：TUI 目前模型在 boot 期固定，用户无法切换。
2. `/status`：只有 footer 统计，没有会话诊断/工具/提示词视图。
3. `/resume`：只能启动时 `--session-id`，运行期不能列会话、切会话。
4. schedule 服务面：四个 `schedule_*` 工具在所有入口都注册，但 `fr-schedule` 只挂 web；TUI 调用必回 `internal_error`。
5. `/quit` 不补，`/exit` 已覆盖；但合同里的 `/quit` 字样要删。

### 0.3 不建议 1:1 的能力

浏览器、PDF/Office 页面预览、拖拽上传、图片灯箱、分栏 dock、账户/远程访问、插件市场。终端做不出等价物，也不符合 PRD 18.2 对 TUI 的定位。

### 0.4 2026-12-11 落地记录（P0 全批 + P1 主要项）

| 能力 | 落地面 | 状态 |
| --- | --- | --- |
| `/model` | `llm LIST_PROVIDERS/LIST_MODELS` 列目录；`agent SET_OPTIONS` 切换 + `model/selection` 追加 | ✅ |
| `/status` | `agent STATUS` + 投影诊断（route/usage/context/plan/goal/subagents） | ✅ |
| `/resume` | `PERSISTED_LIST` + live 批量探测 + cold 标题 projection-cache；`RESUME`/`DISPOSE` 切换 | ✅（命令面） |
| schedule | tui bundle 挂 `fr-schedule`；`/schedule list/catalog/history/delete` | ✅ |
| `/new` | `/clear` 本地别名 | ✅ |
| `/quit` | 合同删去，仅 `/exit` | ✅（合同） |
| 会话重命名 / fork | `session-title RENAME`；`SESSION_FORK_SEED` + `agent CREATE` + 视图切换 | ✅ |
| 队列编辑 | `/queue drop|edit|steer` picker（或显式 `<n>`）走 `agent INBOX_MUTATE`；edit 预填编辑行 | ✅ |
| 图片附件 | `@image` → `SAVE_IMAGE` image 块；`[image: name WxH]` 占位 | ✅（不内联图形） |
| `@` 会话引用 | `session-query OBSERVE` → 有界 `<session_reference>` 文本块 | ✅ |
| 权限选择器 | Shift+Tab 读 `permission-presets CATALOG` | ✅ |
| plan / goal 状态 | footer `plan on` / `goal <phase>`；`/plan show` + plan-review `Ctrl+P` 全屏只读 overlay | ✅ |
| pin / archive | tui bundle 挂 `fr-workspace`；`/pin` `/unpin` `/archive` `/unarchive` | ✅ |

P1 余项已清零（子代理 Enter/i/p、plan 文档 overlay、ctx split 均落地）。2026-12-11 P2 补足片：terminal 单终端 attach（`/terminal`）、changes/交付物（`/changes`）、设置只读面（`/config`）、凭证 UI（`/key`）、插件/MCP 只读面（`/plugins`、`/mcp`）均已落地；文件树仍只有命令/预览面（无 dock 树）。设置写表单、插件安装/启停、MCP 增删、多 tab/分栏/dock 仍不做。

**验证回执（2026-12-11，P2 补足片）**：`cargo test -p fr-tui` 254 + 81 全绿；`fr-changes` 33、`fr-mcp-resources` 26、`fr --test tui_entry` 3 全绿；`cargo fmt --all -- --check`、`cargo clippy -p fr-tui -p fr-changes -p fr-mcp-resources --all-targets -- -D warnings` 全绿。TUI 合同 lifecycle 194 场景：187 pass / 7 fail，7 项全部是宿主沙箱 tmux 族（`fork failed: Permission denied`），其余（含 20 个新 P2 场景）全绿；MCP 合同 lifecycle 26/26 quality 1.0。宿主 tmux 被沙箱拒绝，故在 Docker（`fr-smoke:local`，挂载宿主 workspace 与 glibc，容器内 tmux）重跑：`scripts/tui-smoke.sh`（含 `/plugins` `/config` `/mcp` `/key` `/changes` 探点）、`scripts/tui-terminal-smoke.sh`（danger-full-access 下的 `/terminal new` + 输入/输出）、`scripts/tui-skill-smoke.sh`、`scripts/tui-preset-smoke.sh`、`scripts/tui-preset-tools-smoke.sh` 均 `ok`（日志 `/tmp/fr-tui-docker-smokes-final2-p2.log`、`/tmp/fr-tui-terminal-docker-smoke.log`、`/tmp/fr-tui-other-smokes-p2.log`、`/tmp/fr-tui-preset-smoke-p2.log`、`/tmp/fr-tui-preset-tools-smoke-p2.log`）。`/terminal` 在默认 workspace-write 下会被沙箱拒绝 PTY 设备，这是既有 `terminal-bash` confinement 语义，终端页如实呈现失败 notice。`scripts/check.sh` 的 build/fmt/clippy 段全过；test 段卡在 `headless_run::a_real_tty_without_a_task_reports_the_usage_error` 的宿主 PTY 拒绝（`failed to create pseudo-terminal: Permission denied`），与上述 tmux/PTY 环境族同源。

---

## 1. 口径与量级

### 1.1 真源

- **TUI**：`doc/prd.md` 18.2（字段级）、`crates/fr-config/src/bundles/tui/fr.patch.yml`、`crates/fr-tui/src/*`、`specs/generated/task-req-fr-tui-tui.spec.md`。
- **Web**：`doc/prd.md` 18.5（能力级）+ `doc/appendix-web-v3.md`、`crates/fr-config/src/bundles/web/fr.patch.yml`、`crates/fr-web-api/src/descriptors.rs`、`web/src/*`。
- **dsh 历史 TUI**：commit `7248b5ec8f`（`packages/ui/tui`，已被 `10bb9cbf4a` 删除）；只作命令面参考，fr TUI 是 ratatui 重写而非代码移植。

### 1.2 状态标签

| 标签 | 含义 |
| --- | --- |
| ✅ | 已有且可用 |
| ◐ | 部分可用，或后端有 RPC 但客户端未接 |
| ✗ | 缺失 |
| N/A | 终端结构性不适合，不建议 1:1 |

### 1.3 优先级与量级

| 标签 | 含义 |
| --- | --- |
| P0 | 立即补，影响日常使用或存在断链 |
| P1 | 近期补，日常体验分水岭 |
| P2 | 中期补，面板/管理类能力 |
| P3 | 可选，平台型或终端不适合 |
| S | 1 个切片内 |
| M | 1–2 个切片 |
| L | 3–5 个切片 |
| XL | 5 个切片以上 |

---

## 2. 总览矩阵

### 2.1 会话与导航

| # | 能力 | Web | TUI | 状态 | 优先级 | 量级 |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 会话列表 | 左侧栏 `SessionList` + 工作区分组 | `/resume` 选择器（标题 · 相对时间 · id8 · fork 标记；键入过滤；Ctrl+V 预览尾部） | ✅ | P1 | M–L |
| 2 | 会话切换 | 点选即切换 | `/resume` 选择器 Enter（显式 `/resume <id>` 保留） | ✅ | P1 | M |
| 3 | 新建会话 | 侧栏 New / `session.create` | `/clear`，`/new` 别名 | ✅ | P0 | S |
| 4 | 会话重命名 | 行菜单 Rename / `session.rename` | `/rename <title>` | ✅ | P1 | S |
| 5 | 会话 pin / archive | 行菜单 + `workspace` 十法 | `/pin` `/unpin` `/archive` `/unarchive` | ✅ | P1 | M |
| 6 | 会话 fork | 行菜单 Fork / `session.fork` | 裸 `/fork` checkpoint 选择器（end + user prompt seq）或显式 `/fork <seq>` | ✅ | P1 | M |
| 7 | 会话搜索 | `session/search` RPC 有，侧栏 `onSearch` 未接 | 无 | ◐ | P1 | S–M |
| 8 | 会话标题 | `SessionHeader` + title 投影 | header 副标题行 | ✅ | — | — |
| 9 | 子代理血缘 | `SubagentLineage` + 子会话打开 | Ctrl+R 选择 + Enter 只读预览 + i 中断 + p 发消息 | ✅ | P1 | M |
| 10 | 轨迹视图 | `TrajectoryPane`（turn-aware ledger） | 无 | ✗ | P3 | L |
| 11 | 历史分页 | `session.page` + `session.follow` | boot 期全量回填，无分页 | ◐ | P2 | M |

### 2.2 输入与对话

| # | 能力 | Web | TUI | 状态 | 优先级 | 量级 |
| --- | --- | --- | --- | --- | --- | --- |
| 12 | 流式 markdown | ✅ | ✅（含未闭合表格 holdback） | ✅ | — | — |
| 13 | 工具卡 / 工具树 | `ToolCard` + `ToolCallTree` + inspector | 工具卡 + Ctrl+O 展开 | ◐ | P2 | M |
| 14 | reasoning 显示 | ✅ | ✅ `/details reasoning` 门控 | ✅ | — | — |
| 15 | diff 渲染 | ✅ | ✅ | ✅ | — | — |
| 16 | 审批 | `ApprovalPanel` / `ApprovalSeat` | 审批 modal（y/a/n） | ✅ | — | — |
| 17 | ask_user_question | `QuestionSeat` / `QuestionComposer` | 问题 modal（1–9、Space、review） | ✅ | — | — |
| 18 | plan-review intent | `PlanReviewPanel` | 问题 modal 支持 intent | ✅ | — | — |
| 19 | plan 文档预览 | 右 dock `PlanPreview` | `/plan show` 与 plan-review `Ctrl+P` 全屏 overlay | ✅ | P1 | M |
| 20 | plan 模式控件 | `PlanModeControl` + `PlanChip` | `/plan` + footer `plan on` | ◐ | P1 | M |
| 21 | goal 条 | `GoalBar` | `/goal` + footer `goal <phase>` | ◐ | P1 | M |
| 22 | 图片附件（上传/拖拽/粘贴） | `AttachmentRail` + 拖拽 + 灯箱 | `@image` → image 块 + `[image: name WxH]`；无拖拽/内联图形 | ◐ | P1 | M–L |
| 23 | `@` 文件引用 | ✅ | ✅（补全 + file block） | ✅ | — | — |
| 24 | `@` 会话引用 | `SessionReferenceResolver` + 引用菜单 | `@session:<id>` → 有界文本引用 | ✅ | P1 | M |
| 25 | 斜杠菜单 | 8 项（file/goal/plan/feedback/compact/permission/model/export） | 固定命令 + skills + model/status/resume/schedule/queue/attach/pin/archive | ✅ | P0 | S |
| 26 | 模型选择器 | `ModelSelect` + `session.selectModel` | `/model` 目录 + route 切换 | ✅ | P0 | S–M |
| 27 | 权限选择器 | `permissionPresets.catalog` + popup | Shift+Tab 读 catalog + `/permission` | ✅ | P1 | S–M |
| 28 | 队列编辑 | `session.updateQueue` | `/queue drop|edit|steer` picker（或显式 `<n>`） | ✅ | P1 | S |
| 29 | 统计 / 上下文 meter | Pills + `ContextMeter` + breakdown | footer usage/ctx/hit + `/status` 摘要（含 ctx split system/tools/messages） | ✅ | P1 | S–M |
| 30 | 消息级反馈 | `FeedbackActions` / `FeedbackDialog` | 只有 `/feedback` 会话级 | ◐ | P2 | M |
| 31 | 导出 | HTTP 下载 ZIP | 本地目录 `/export` | ✅/◐ | — | — |

### 2.3 面板与管理

| # | 能力 | Web | TUI | 状态 | 优先级 | 量级 |
| --- | --- | --- | --- | --- | --- | --- |
| 32 | 定时任务面板 | `AutomationPanel` + `ScheduleCatalog` + 5 RPC | `/schedule` 命令面；服务已挂，无面板 | ◐ | P0 | S–M |
| 33 | Job 菜单 | `JobMenu`（list/follow/kill） | `/jobs` docked 面板 + 输出 overlay + k kill | ✅ | P2 | M |
| 34 | Terminal 页 | `TerminalPage`（create/rename/close/attach） | `/terminal` 单终端 list/new/attach/rename/close；无多 tab/dock | ◐ | P2 | L |
| 35 | 工作区管理 | 创建/重命名/删除/排序/pin/archive | 无 | ✗ | P2 | L |
| 36 | 文件树 / 文件预览 | 右 dock Files | `/files [path]` 列目录 + `/files read` 只读文本 overlay；无 dock 文件树 | ◐ | P2 | L |
| 37 | 文档预览（PDF/Office） | 右 dock Document | 无 | N/A | P3 | — |
| 38 | 浏览器 | 右 dock Browser | 无 | N/A | P3 | — |
| 39 | 变更 / 交付物 | `DeliverablesCard` + `workspaceChanges` | `/changes` 最近 turn 摘要 + 文件 diff overlay | ✅ | P2 | M–L |
| 40 | 设置页 | 12 节（Web/模型/preset/审批/沙箱/压缩/agent loop/shell/子代理/工具/外观/插件） | `/config` 只读 namespace/value/revision；无写表单 | ◐ | P2 | L–XL |
| 41 | 凭证 / API key / onboarding | 模型设置 + GetStarted | `/key` 内置 refs 状态 + masked SET/UNSET | ✅ | P2 | M |
| 42 | 插件清单 / 管理器 | `PluginsMainPanel`（install/enable/disable/remove） | `/plugins` 只读装配行；无安装/启停 | ◐ | P2 | L |
| 43 | MCP 管理 | 无管理面（配置行） | `/mcp` 只读 active server 列表；无增删 | ◐ | P2 | M–XL |
| 44 | 账户 / 远程访问 / Web 服务 | `AccountMenu` + remote-access + web-entry | 无 | N/A | P3 | — |
| 45 | 首次运行 / 欢迎 | `WelcomeNotice` + `GetStarted` | 无 | N/A | P3 | — |

### 2.4 平台与外观

| # | 能力 | Web | TUI | 状态 | 优先级 | 量级 |
| --- | --- | --- | --- | --- | --- | --- |
| 46 | 主题 / 外观 | Appearance 设置 | 固定 palette | ◐ | P3 | S–M |
| 47 | 拖拽 / 图片灯箱 / 分栏 dock | 浏览器能力 | 无 | N/A | P3 | — |
| 48 | 插件市场 | PRD 19.1 排除 | 无 | N/A | — | — |
| 49 | 桌面打开（reveal/open） | 桌面探针 + 409 降级 | 无 | N/A | P3 | — |
| 50 | 会话 host-wide 控制流 | `session.control` | 无 | ✗ | P3 | M–L |

---

## 3. P0 详表

### 3.1 `/model`

**现状**

- Web：`ModelSelect` 读 `session.modelCatalog`，提交 `session.selectModel`；reasoning effort 随选。
- TUI：模型来自 `agent-default-model` 的 boot 期解析，footer 只显示；无切换入口。
- TUI 已注入 `llm` 与 `agent`，wire 面已齐：
  - `llm LIST_PROVIDERS`(10) → `{providers:[{id,name}]}`
  - `llm LIST_MODELS`(11) → `{models:[{id,name,description?}]}`
  - `agent SET_OPTIONS`(14) → `{sessionId, provider?, model?, reasoningEffort?}`

**建议**

- 本地命令 `/model`：无参打开可过滤模型选择器（当前路由选中并标 `*`）；`/model <provider>/<model> [effort]` 直接切换作为熟练用户快捷路径；选中声明 efforts 的模型后进入第二级 effort 选择器。
- 切换后更新 `Model.provider/model` 与 footer；提示“从下一次请求生效”（`SET_OPTIONS` 对已 pin 的 turn 不回溯）。
- 失败面：未知 provider/model、无适配器、turn 运行中——给出明确 notice，不静默。

**验收**

- `/model` 选择器包含当前路由并标记（detail 携带当前 effort）；键入过滤后 Enter 返回 provider/model，操作者无需拼写完整 route；
- 切换后下一次 `request/header` 的 `config.provider/model` 改变；
- 运行中切换不破坏当前 turn，下一 turn 生效；
- 无适配器时文案与 ACP/SDK 同族。

### 3.2 `/status`

**现状**

- Web：`StatsPills` + `ContextMeter` + 设置页诊断；dsh 历史 TUI 的 `/status` 还展示系统提示词与已注册工具。
- TUI：footer 只有 `↑ ↓ / tokens/s / ctx % / hit %`；`agent STATUS`(6) 未被 `/status` 使用。
- TUI model 已有：session id、cwd、provider、model、title、preset、agent preset、running、turn、usage in/out/cache、ctx used/window、queue、todos、subagents。

**建议**

- 本地命令 `/status`（或 `Ctrl+G` overlay）输出：
  - session id / cwd / title / agent preset
  - provider / model / reasoning effort / permission preset
  - status（idle/running/maintenance）/ turn / queue 深度
  - token usage / context 百分比 / cache hit
  - 计划态、goal 态、子代理数
- 若要对齐 dsh 的“系统提示词 + 工具列表”，再补 `system-prompt` 与 `tools` 读取；先做基础版。

**验收**

- 运行中/空闲都能打开；数据与 footer/事件投影一致；
- 不触发任何模型请求；不改变会话状态。

### 3.3 `/resume`

**现状**

- Web：`SessionList` + `session/list`，点选即切换；`session.create` 新建。
- TUI：只有 boot 期 `--session-id` 采纳；`adopt_session` + `backfill` 已实现“读日志 → 重放 → resume 携 route”。
- wire：
  - `session-persistence PERSISTED_LIST`(1002) 列持久会话
  - `agent RESUME`(11) 采纳并 spawn driver
  - `agent DISPOSE`(15) 处置旧会话
  - `session-persistence SESSION_READ`(9) 回填

**建议**

- `/resume` 无参：打开可恢复会话选择器（标题、相对时间、id8、fork 标记；键入过滤，↑/↓，Enter 采纳，Esc 取消；Ctrl+V 经 `session-query OBSERVE` 预览候选尾部，Esc 回选择器），过滤子代理、无 cwd、当前/活跃会话；seeded fork 保留（可采纳）。
- `/resume <id>`：显式 id 仍处置当前会话 → `RESUME` 新会话（携 provider/model/reasoningEffort）→ 重放日志 → 清 UI 局部态 → 换 session id。
- 运行中拒绝或先 cancel；失败 fail-closed，保留当前会话。
- 与 `/new` 的边界：`/new` 新建，`/resume` 采纳已有。

**验收**

- 列表不含不可采纳项；错误文案点名原因；
- 切换后 header/footer/时间线/队列/审批全部归属新会话；
- 旧会话被正确 flush/dispose，不泄漏 driver；
- 采纳后的首个 turn 能正常发出请求（Phase 38 判例）。

### 3.4 `/new`

- TUI 的 `/clear` 已创建新会话并清 UI；`/new` 可作为别名，避免用户从 Web 迁移时找不到。
- 若要严格对齐 Web 的“新建但不一定清空输入”，需先定义草稿保留语义；否则保持 `/clear` 即可。

### 3.5 `/quit` 合同修正（2026-12-11 已落地）

- 合同已删去 `/quit`，只保留 `/exit`；实现不注册 `/quit`（用户裁定）。

### 3.6 schedule 服务面（2026-12-11 已落地：TUI 挂载 `fr-schedule` + `/schedule` 命令）

**断链事实**

- `fr-tools-builtin` 在所有入口注册 `schedule_create/list/delete/update`（`crates/fr-tools-builtin/src/plugin_shell.rs:1792-1803`）。
- 工具执行转发 `schedule` 服务（`crates/fr-tools-builtin/src/schedule_forward.rs`）；服务缺席时回 `{"code":"internal_error","message":"The schedule operation failed."}`（`:29,:51`）。
- `fr-schedule` 只挂 web bundle（`crates/fr-config/src/bundles/web/fr.patch.yml:167-168`）；TUI/headless/acp/sdk 都没有。
- dsh 的 `tool-schedule` 也只出现在 web-app preset（`packages/bundle/web-app/presets/*.patch.yml`），但 fr 把工具注册放在公共 `fr-tools-builtin`，造成非 web 入口“工具可见、服务不可用”。

**建议（二选一）**

1. **TUI 补挂 `fr-schedule`**：依赖 `storage-domain/agent/session-persistence` TUI 都有；模型工具恢复可用。TUI 仍是“模型可创建、用户可 `/schedule` 查看”的最小面。
2. **按入口门控工具注册**：把四个 schedule 工具从 `fr-tools-builtin` 的公共注册循环里移到 web-only 面；非 web 入口不再暴露必失败的工具。

推荐先做 1（恢复能力），再做 2 的入口门控（消除误导）。两者都要补合同场景。

---

## 4. P1 详表

### 4.1 会话列表 / 切换 / 重命名 / pin / archive / fork / 搜索

| 能力 | 依赖 | 设计要点 |
| --- | --- | --- |
| 列表 | `PERSISTED_LIST`(1002) | 过滤 subagent/无 cwd/当前或 live；fork 保留并标 `[fork]`；显示 title/createdAt |
| 切换 | `agent RESUME/DISPOSE` | 与 `/resume` 共用切换器 |
| 重命名 | `session-title RENAME`(1703) | 输入框或 `/rename <title>` |
| pin/archive | `fr-workspace` 十法 | 已挂 workspace；`/pin` `/unpin` `/archive` `/unarchive` |
| fork | `session-fork`(5) + `agent CREATE`(10) | fork 后是否自动切换，需要产品裁决 |
| 搜索 | `session/search` | Web 侧栏都未接 UI；TUI 可后置 |

### 4.2 子代理血缘

- Web：`SubagentLineage` 可打开子会话（只读），并显示父子关系。
- TUI：Ctrl+R 选择行；Enter 只读预览（末 80 行 message）、`i` 中断、`p` 发消息；固定卡片仍显示运行中委派。
- 依赖：`subagents` 服务已有 `LIST_DESCENDANTS`、`PROMPT`、`INTERRUPT`。
- 已按建议落地：Enter 只读 overlay（不切父会话），`i` 用 user/parent authority 中断，`p` 走 `subagents SEND`。

### 4.3 图片附件

- Web：上传/拖拽/粘贴、缩略图、灯箱、图片消息渲染。
- TUI：`@` 文件引用可把文件存进 attachment store；图片消息只显示 `[image]`。
- 终端内联图片受终端协议限制；建议先做：
  - `/attach <path>` 或 `@image.png` 自动识别图片；
  - 时间线显示 `[image: name]` 与尺寸；
  - 可选：kitty/iTerm2 图形协议渲染缩略图（非 1:1）。
- 依赖：`attachments SAVE_FILE`、`READ_IMAGE` 已有。

### 4.4 `@` 会话引用

- Web：`SessionReferenceResolver` + 引用菜单，可把另一个会话作为上下文。
- TUI：只有文件 mention；`session-query OBSERVE` 可读会话。
- 建议：`@session:<id>` 或菜单中的“会话”分组；引用时注入摘要/事件切片，而不是整份日志。

### 4.5 模型 / 权限选择器

- 模型：见 P0 `/model`。
- 权限：TUI 的 Shift+Tab 硬编码 `read-only → workspace-write → danger-full-access`；Web 读 `permissionPresets.catalog`，支持自定义 preset。
- 建议：选择器读 catalog；Shift+Tab 仍可快速循环，但循环集合来自 catalog。

### 4.6 队列编辑

- Web：`session.updateQueue` 可改/删排队消息。
- TUI：只有 `N queued · latest` 预览；`agent INBOX_MUTATE`(19) 已存在。
- 建议：Up/Down 选中队列行，`e` 编辑、`d` 删除、Enter 立即发送（需定义与 steer 的关系）。

### 4.7 plan / goal 面板

- plan：Web 有 PlanChip、PlanCards、PlanModeControl、PlanPreview；TUI 有 `/plan`、footer `plan on`、`/plan show` 与 plan-review `Ctrl+P` 全屏 overlay。
- goal：Web 有 GoalBar；TUI 只有 `/goal` 文本块。
- 已落地 footer 状态段与 plan overlay；富卡片/PlanChip 仍属右 dock，不在终端复刻。

### 4.8 plan review 文档

- TUI 问题 modal 已识别 `plan-review` intent，但没有 plan 文档的富预览。
- 建议：问题 modal 旁开只读 overlay，渲染 plan markdown；不做右 dock。

### 4.9 统计 / 上下文分解

- TUI footer 已有 usage/ctx/hit；Web 有 Pills、ContextMeter、breakdown。
- 建议：`/status` 里给出 breakdown（system/tools/messages）；数据来自 token-meter 投影或事件 usage。

---

## 5. P2 详表

### 5.1 定时任务面板 / 命令

- 服务：`schedule` 六法（`list/catalog/history/delete/update/create`，`fr-wire/src/services.rs:2653-2686`）。
- Web：`AutomationPanel`（catalog + filter/search + New）+ `ScheduleCatalog`（header 菜单）+ `schedule/changed` 订阅；创建没有表单，New 只是开新会话让模型调用 `schedule_create`。
- TUI：已挂 `fr-schedule` 并有 `/schedule list|catalog|history|delete`；无面板/表单（创建仍走 `schedule_create` 工具）。
- 建议：
  - 先挂 `fr-schedule`；
  - `/schedule` 无参列出当前会话任务，`/schedule all` 列 catalog；
  - `/schedule delete <id>`、`/schedule pause <id>`（update）、`/schedule history <id>`；
  - 创建仍走自然语言 + `schedule_create` 工具，不做表单。
- 注意：dsh 没有 `/schedule` 命令，这是 fr 扩展，需要 PRD 19.2 登记。

### 5.2 Job 菜单

- Web：`JobMenu` 列后台 job、follow 输出、kill。
- TUI：`job_list/job_output/job_kill` 工具可用，但人没有面板。
- 建议：Ctrl+J 打开 job 面板；数据走 `job` 三法；kill 需确认。

### 5.3 Terminal 页

- Web：`TerminalPage`，create/rename/close/attach/retain，字节流走 mux。
- TUI：`/terminal` 单终端 list/new/attach/rename/close，overlay 100ms poll；无多 tab/dock。
- 注意：默认 workspace-write 的 terminal-bash confinement 会拒绝 PTY 设备；需 danger-full-access（smoke 以该模式验证）。

### 5.4 工作区 / 文件

- Web：`workspace` 十法（create/rename/delete/insertBefore/archive/pin/baseline/follow）+ `workspaceFiles` 四读 + changes 流；侧栏工作区分组、右 dock 文件树。
- TUI：`/files` / `/attach` 浏览器 + 只读文本预览；`@` 文件补全；无工作区概念、无 dock 文件树。
- 建议：工作区管理与 dock 文件树后置。

### 5.5 变更 / 交付物

- Web：`fr-changes` 捕获 before/after，`DeliverablesCard` 展示 diff/summary。
- TUI：tui bundle 已挂 `fr-changes`；`/changes` 读最近 `workspace/changes` seq 的 summary/diff。
- 差异：只显示最近一次有记录的 turn，不提供历史 turn 浏览。

### 5.6 设置页

- Web：12 节 schema 驱动表单：Web 服务、模型、Agent preset、审批、沙箱、压缩、Agent 循环、Shell、子代理、Web 工具、外观、插件。
- TUI：`/config` 只读 namespace/value/base/user/revision；无写表单。
- 建议：设置写仍走 profile patch；TUI 只做只读面，全量表单留 Web。

### 5.7 凭证 / API key / onboarding

- Web：模型设置里 `credentials.describe/set/unset`；首次运行 GetStarted。
- TUI：`/key` 内置 refs 状态 + masked SET/UNSET，写 credentials store。
- 差异：不提供完整 onboarding 页面。

### 5.8 插件清单 / 管理器

- Web：`pluginInventory.list` + `pluginManager` 12 法（install/enable/disable/remove/registries/inspect）。
- TUI：`/plugins` 只读当前 profile 的 patch 行；无安装/启停。
- 差异：安装/启停涉及 loader 重载，不做。

### 5.9 MCP 管理

- 事实：dsh 与 fr 都没有 `/mcp` 管理面；MCP 是 loader 行配置（每个 server 一行 `fr-mcp`）。
- 默认 bundle 都只挂 `fr-mcp-resources`；ACP 额外挂 `fr-mcp-mount`（`session/new` 的动态 servers）。
- TUI 默认挂 `fr-mcp-resources`；`/mcp` 经新增 `METHOD_LIST_SERVERS`(6) 列当前会话 active server 名（global + scoped）。
- 不做：完整增删/重载需要 config editor + loader reload，fr 没有这套架构。

### 5.10 消息级反馈

- Web：`messageFeedback` 三法 + `sessionFeedback.record`；`FeedbackActions` / `FeedbackDialog`。
- TUI：`/feedback <text>` 只写 `feedback/record`。
- 建议：先支持 `/feedback <messageId> <rating>`；UI 后置。

---

## 6. P3 / N/A 详表

| 能力 | 结论 |
| --- | --- |
| 轨迹视图 | Web 已有 turn-aware ledger；TUI 需要独立 trajectory projection，L 级；P3 |
| 主题 / 外观 | TUI 固定 palette；可做 `/theme`，S–M；P3 |
| 首次运行 / 欢迎 | 终端可省略；N/A |
| 拖拽 / 图片灯箱 / 分栏 dock | 浏览器能力；N/A |
| 浏览器 | 终端不适合；N/A |
| PDF/Office 预览 | 终端不适合；最多转文本/外链；N/A |
| 插件市场 | PRD 19.1 排除；N/A |
| 桌面打开 | 终端无桌面；N/A |
| 账户 / 远程访问 / Web 服务 | 终端入口不需要；N/A |
| host-wide control 流 | 多会话实时控制；TUI 单会话用不上；P3 |

---

## 7. 命令面专项

### 7.1 TUI 当前固定命令

| 命令 | 类型 | 实现 | 状态 |
| --- | --- | --- | --- |
| `/goal` | commands 服务内置 | `fr-commands/src/builtins/goal.rs` | ✅ |
| `/compact` | commands 服务内置 | `compact.rs` | ✅ |
| `/feedback` | commands 服务内置 | `feedback.rs` | ✅ |
| `/permission` | commands 服务内置 | `permission.rs` | ✅ |
| `/plan` | commands 服务内置 | `plan.rs` | ✅ |
| `/clear` | TUI 本地 | `fr-tui/src/details.rs:188` | ✅ |
| `/details` | TUI 本地 | `details.rs` | ✅（仅 reasoning 臂） |
| `/exit` | TUI 本地 | `details.rs` | ✅ |
| `/export` | TUI 本地 | `details.rs` + `export.rs` | ✅（本地目录） |
| `/preset` | TUI 本地 | `details.rs` | ✅ |
| `/<skill-name>` | pre-step gesture | `fr-tools-builtin/src/skill_tools.rs` | ✅ |

### 7.2 dsh 历史 TUI 命令对照

| 命令 | dsh TUI（7248b5ec8f） | fr TUI | 说明 |
| --- | --- | --- | --- |
| `/help` | ✅ 帮助面板 | ✗（`?` overlay） | 合同明确 `/help` 不注册 |
| `/model` | ✅ 模型选择器 | ✗ | P0 |
| `/clear` | ✅ 清屏（会话不变） | ✅ 开新会话 | 语义不同，fr 按 PRD |
| `/details` | ✅ 三态 + reasoning | ◐ 仅 reasoning | 19.2 条 52 既定偏差 |
| `/palette` | ✅ 调色板 | ✗ | 未要求 |
| `/reload` | ✅ 重读 loader 配置 | ✗ | 未要求 |
| `/resume` | ✅ 会话列表 | ✗ | P0 |
| `/status` | ✅ 诊断/提示词/工具 | ✗ | P0 |
| `/exit` | ✅ | ✅ | — |
| `/quit` | ✅ | ✗ | 用户裁定不需要 |
| `/skill:<name>` | ✅ | ◐ 裸 `/<name>` | 语法不同，功能等价 |

### 7.3 未命中行为

- TUI 对未知 `/name` 不报错，按 dsh enter 决策表回落为普通消息（`crates/fr-tui/src/plugin_shell.rs:2363-2368`）。
- 因此缺失命令看起来像“没反应/被模型吃掉”；这是设计，不是 bug。
- 若要提升可发现性，可在帮助 overlay 列出全部本地命令，或在 `/` 菜单中标注“未实现”。

---

## 8. 依赖与 wire 对照

| 能力 | 服务 | 方法 | TUI 已 inject | 备注 |
| --- | --- | --- | --- | --- |
| `/model` | `llm` | `LIST_PROVIDERS`(10), `LIST_MODELS`(11) | ✅ | — |
| `/model` 切换 | `agent` | `SET_OPTIONS`(14) | ✅ | 对后续 turn 生效 |
| `/status` | `agent` | `STATUS`(6) | ✅ | status/provider/model |
| `/resume` 列表 | `session-persistence` | `PERSISTED_LIST`(1002) | ✅ | — |
| `/resume` 采纳 | `agent` | `RESUME`(11) | ✅ | 需携 route |
| `/resume` 处置 | `agent` | `DISPOSE`(15) | ✅ | — |
| 回填 | `session-persistence` | `SESSION_READ`(9) | ✅ | 16 MiB 帽 |
| 重命名 | `session-title` | `RENAME`(1703) | ✅ | — |
| fork | `session-persistence` / `agent` | `SESSION_FORK`(5) / `CREATE`(10) | ✅ | seed + inheritedEventCount |
| 队列编辑 | `agent` | `INBOX_MUTATE`(19) | ✅ | — |
| 权限 catalog | `permission-presets` | `COMMAND` / catalog | ✅ | — |
| 图片附件 | `attachments` | `SAVE_FILE` / `READ_IMAGE` | ✅ | — |
| 会话引用 | `session-query` | `OBSERVE`(1400) | ✅ | — |
| 子代理 | `subagents` | `LIST_DESCENDANTS` / `PROMPT` / `INTERRUPT` | ✅ | — |
| schedule | `schedule` | `LIST/CATALOG/HISTORY/DELETE/UPDATE/CREATE` | ✗ | 需挂 `fr-schedule` |
| 设置 | `settings` | `describe/update/replace/mutate/openSettingsDocument` | ◐ | `/config` 只读 LIST_NAMESPACES；无写表单 |
| 凭证 | `credentials` | `describe/set/unset` | ✅ | `/key` masked SET/UNSET |
| 工作区 | `workspace` | 12 法 | ✗ | web-only |
| 文件 | `workspaceFiles` | 4 读 + changes | ◐ | `/files` 命令/预览；无 dock 树 |
| job | `job` | `list/follow/kill` | ✗ | 工具面可用，无 UI |
| terminal | `terminals` | 8 法 | ◐ | `/terminal` 单终端 attach；PTY 受 sandbox 限制 |
| 插件 | `pluginInventory` / `pluginManager` | 1 + 12 法 | ◐ | `/plugins` 只读 LIST；无管理 |
| MCP | `mcp-resources` | `LIST_SERVERS`(6) | ◐ | `/mcp` 只读 active server 名；无增删 |

---

## 9. 建议路线图

### P0（2026-12-11 全部落地）

1. `/model` ✅
2. `/status` ✅
3. `/resume` ✅（命令面；无侧栏）
4. schedule 服务面 ✅（TUI 挂 `fr-schedule` + `/schedule`）
5. `/quit` 合同修正 ✅

### P1（日常体验，2026-12-11 主要项已落地）

1. 会话列表/切换 ✅（`/resume` 命令面；无侧栏）
2. 重命名 / fork / pin / archive ✅
3. 图片附件与预览占位 ✅（image 块 + `[image: name WxH]`；无内联图形）
4. `@` 会话引用 ✅
5. 模型/权限选择器 ✅（`/model`；Shift+Tab 读 catalog）
6. 队列编辑 ✅（`/queue drop|edit|steer` picker；edit 预填 `/queue edit <n> <text>`）
7. plan/goal 状态条 ✅（footer 状态段 + plan overlay）
8. `/status` 的上下文分解 ✅（ctx split）
9. 子代理血缘跳转/prompt/interrupt ✅（Enter/i/p）

### P2（面板/管理）

1. schedule 面板或 `/schedule` 命令 ◐（命令面已落地，无面板）
2. job 面板 ✅（`/jobs`）
3. 工作区/文件树 ◐（`/files` 命令面）
4. changes/交付物 ✅（`/changes`）
5. 设置页 ◐（只读 `/config`）
6. 凭证/API key ✅（`/key`）
7. 插件只读列表 ✅（`/plugins`）
8. MCP 只读状态 ✅（`/mcp`）
9. terminal 单终端 attach ✅（`/terminal`；无多 tab/dock）

### P3（可选）

1. 轨迹视图
2. 主题切换
3. terminal 多 tab/分栏/dock
4. host-wide control

每一项都要走七步合约流：合同场景（正常 + 异常）→ lint → lifecycle → guard → 验收；TUI 侧至少补 `fr-tui` 单测与 tmux 冒烟探点。

---

## 10. 证据索引

| 事实 | 证据 |
| --- | --- |
| TUI bundle 28 行 | `crates/fr-config/src/bundles/tui/fr.patch.yml` |
| Web bundle 39 行 | `crates/fr-config/src/bundles/web/fr.patch.yml` |
| TUI inject 21 项 | `crates/fr-tui/src/plugin_shell.rs:87-97` |
| TUI 本地命令 5 条 | `crates/fr-tui/src/plugin_shell.rs:1917`、`details.rs:188` |
| 未知斜杠回落消息 | `crates/fr-tui/src/plugin_shell.rs:2363-2368` |
| TUI 帮助行 | `crates/fr-tui/src/ui.rs:27-38` |
| schedule 工具无条件注册 | `crates/fr-tools-builtin/src/plugin_shell.rs:1792-1803` |
| schedule 服务缺席错误 | `crates/fr-tools-builtin/src/schedule_forward.rs:29,51` |
| schedule 六法 | `crates/fr-wire/src/services.rs:2653-2686` |
| schedule 只挂 web | `crates/fr-config/src/bundles/web/fr.patch.yml:167-168` |
| Web RPC 26 namespace / 109 方法 | `crates/fr-web-api/src/descriptors.rs` |
| Web 设置 12 节 | `web/src/components/settings/SettingsPage.tsx:72-83` |
| Web 侧栏搜索未接 | `web/src/App.tsx` 的 `onSearch={undefined}` |
| dsh 历史 TUI 命令 | `7248b5ec8f:packages/ui/tui/src/index.ts:1357-1415` |
| dsh tool-schedule 只挂 web preset | `packages/bundle/web-app/presets/*.patch.yml` |
| `/model`/`/status`/`/resume`/`/fork` 落地面 | `fr-tui/src/plugin_shell.rs`（`model_picker`/`effort_picker`/`select_model`/`status_notice`/`resume_picker`/`open_session_preview`/`switch_session`/`fork_picker`/`fork_session`）、`fr-tui/src/picker.rs`（选择器纯状态）与 `fr-tui/src/details.rs` |
| schedule/workspace TUI 挂载 | `fr-config/src/bundles/tui/fr.patch.yml`（`workspace`/`schedule` 行）与 `fr-config/src/stack.rs` 的 bundle 断言 |
| 图片/`@session` 内容块 | `fr-tui/src/plugin_shell.rs`（`user_content_blocks`/`image_media_type`/`session_reference_text`）与 `image_mentions_and_session_references_enter_the_user_content` |
| pin/archive | `set_session_pin`/`set_session_archive` 与 `pin_and_archive_call_the_workspace_registry` |

---

## 附录 A：Web RPC 面（26 namespace / 109 方法）

### A.1 `session`（19）

`list`, `search`, `page`, `projections`, `modelCatalog`, `create`, `rename`, `fork`, `prompt`, `cancel`, `attachment`, `updateQueue`, `selectModel`, `initializeDefaultModel`, `canOpenWorkspacePath`, `workspacePathApplications`, `openWorkspacePath`, `follow`, `control`

### A.2 辅助 namespace（90）

| namespace | 方法 |
| --- | --- |
| `commands` (2) | `list`, `execute` |
| `goals` (7) | `get`, `edit`, `pause`, `resume`, `complete`, `clear`, `remoteExportCreate` |
| `userQuestions` (2) | `answer`, `attachWait` |
| `permissionPresets` (1) | `catalog` |
| `skills` (1) | `list` |
| `fileReferences` (1) | `list` |
| `fileUploads` (2) | `upload`, `limits` |
| `settings` (5) | `describe`, `update`, `replace`, `mutate`, `openSettingsDocument` |
| `credentials` (3) | `describe`, `set`, `unset` |
| `llm` (3) | `listProviders`, `listConfigurableProviders`, `remoteDiscoverModels` |
| `agentPresets` (4) | `remoteExportList`, `compositionInventory`, `readDocument`, `select` |
| `workspace` (12) | `create`, `initializeDefault`, `rename`, `delete`, `insertBefore`, `insertSessionBefore`, `archiveSession`, `unarchiveSession`, `pinSession`, `unpinSession`, `baseline`, `follow` |
| `workspaceFiles` (5) | `changes`, `read`, `readBytes`, `stat`, `list` |
| `schedule` (5) | `list`, `catalog`, `history`, `delete`, `update` |
| `terminal` (8) | `environment`, `shells`, `list`, `create`, `rename`, `close`, `retain`, `attach` |
| `job` (3) | `list`, `follow`, `kill` |
| `messageFeedback` (3) | `list`, `put`, `delete` |
| `sessionFeedback` (1) | `record` |
| `subagents` (2) | `prompt`, `interruptByParent` |
| `directoryPicker` (3) | `pick`, `list`, `createDirectory` |
| `sessionReferenceResolver` (1) | `remoteExportCandidates` |
| `officeToPdf` (2) | `render`, `getGeneration` |
| `pluginInventory` (1) | `list` |
| `pluginManager` (12) | `listVersionExemptions`, `setVersionExemption`, `listPlugins`, `listBundles`, `registries`, `inspect`, `setPluginEnabled`, `setBundleEnabled`, `installBundle`, `waitForInstall`, `cancelInstall`, `removeBundle` |
| `pluginRegistryProbe` (1) | `fastest` |

---

## 附录 B：bundle 行对照

### B.1 TUI（26）

`llm-primary`, `agent-default-model`, `llm-openai`, `llm-anthropic`, `approval-policy`, `sandbox`, `permission-presets`, `session-persistence`, `session-projections`, `session-projection-cache`, `session-title`, `session-title-llm`, `session-stats`, `agent-loop`, `agent-preset-registry`, `system-prompt`, `tools`, `tools-builtin`, `shell`, `compaction`, `mcp-resources`, `ptc`, `time-context`, `subagent`, `commands`, `credentials-local`, `tui-entry`

### B.2 Web（39）

`llm-primary`, `agent-default-model`, `llm-openai`, `llm-anthropic`, `approval-policy`, `sandbox`, `permission-presets`, `session-persistence`, `session-projections`, `session-projection-cache`, `session-title`, `session-title-llm`, `session-stats`, `agent-loop`, `system-prompt`, `tools`, `tools-builtin`, `shell`, `compaction`, `mcp-resources`, `ptc`, `time-context`, `subagent`, `commands`, `credentials-local`, `web-connection`, `web-gateway`, `web-api`, `web-answerer`, `remote-access`, `settings`, `workspace`, `schedule`, `agent-preset-registry`, `feedback`, `office-to-pdf`, `workspace-changes`, `plugin-inventory`, `web-entry`

### B.3 差集（Web 独有 12 行）

`web-connection`, `web-gateway`, `web-api`, `web-answerer`, `remote-access`, `settings`, `workspace`, `schedule`, `feedback`, `office-to-pdf`, `workspace-changes`, `plugin-inventory`

---

## 附录 C：dsh 历史 TUI 命令（commit `7248b5ec8f`）

| 命令 | 描述 | fr 现状 |
| --- | --- | --- |
| `/help` | Show keyboard shortcuts and commands | `?` overlay，不注册 `/help` |
| `/model` | Show or switch this session's model | 缺失，P0 |
| `/clear` | Clear the transcript view (session history unchanged) | `/clear` 开新会话（语义不同） |
| `/details` | Select tool-card visibility and reasoning display | 仅 reasoning 臂（19.2 条 52） |
| `/palette` | Show every color and attribute role | 缺失，P3 |
| `/reload` | EXPERIMENTAL (dev): re-read loader config | 缺失，P3 |
| `/resume` | List this workspace's resumable sessions | 缺失，P0 |
| `/status` | Show session diagnostics, system prompt, registered tools | 缺失，P0 |
| `/exit` | Exit after the active turn reaches idle | `/exit` |
| `/quit` | Exit after the active turn reaches idle | 用户裁定不需要 |
| `/skill:<name>` | 技能调用 | 裸 `/<name>` gesture |

---

## 附录 D：TUI 已有能力（避免清单一边倒）

- 渲染：流式 markdown、未闭合表格 holdback、diff、4 语义色、tool 族配色、退化尺寸降级。
- 工具卡：queued/running/终态耗时、Ctrl+O 展开最新卡、任务面板 Ctrl+T、子代理面板 Ctrl+R。
- 思考：reasoning 块 + `/details reasoning [on|off]`。
- 审批：y/a/n 单键、Up/Down、Esc、会话 allowlist。
- 提问：1–9 直选、Space 多选、Tab 翻页、Other 输入、review 页、plan-review intent。
- 输入：多行、readline 编辑、历史、bracketed paste、kitty 探测、`@` 文件补全、`/` 命令/skill 补全。
- 会话：boot 创建/`--session-id` 采纳、日志回填、route 预检、标题副标题、goal 恢复、子代理实时面板。
- 命令：`/goal` `/compact` `/feedback` `/permission` `/plan` `/clear` `/details` `/exit` `/export` `/preset`。
- 统计：footer 的 usage、tokens/s、ctx %、cache hit。
- 生命周期：TerminalGuard、信号、退出码、stderr 重定向。
