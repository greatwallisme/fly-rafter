# fr-tui 面板与状态显示缺口对账表（Panel Parity Audit）

- 审计日期：2026-12-19
- 审计对象：`crates/fr-tui` 当前工作树
- 对照基线：Claude Code TUI 官方文档、changelog 与公开实机/issue 观察（2026-12-19 检索）
- 用途：记录当前缺失和部分缺失的显示面、Claude Code 对应面板形态，以及**开发前冻结的目标界面设计（§1）**；后续开发完成后按本文 ID 逐项对账
- 状态：**审计 + 界面冻结稿 + 已按 §1 完成实现（2026-12-19，工作树待提交）**
- 实现约束：§1 冻结了每个面板的布局、文案、状态图标、按键、排序、退化尺寸与验收断言；开发时必须按此实现，不得只交“有数据但毛坯”的面板。如实现中发现设计不可行，先修订本文并记录裁决，再改代码。

状态图例：

- ✅：已具备（记录为对账基线）
- ◐：有入口/数据，但显示条件、实时性或呈现内容不完整
- ✗：TUI 没有对应持久显示面
- N/A：Claude Code 没有直接同名面板，或属于 fr 自有增强，不作为逐条 1:1 面板对标

---

## 0. 结论摘要

当前最核心的两个问题不是“没写面板代码”，而是面板没有接上自动显示/实时数据：

1. **Todo 清单**：`todo/write` 事件已经折进 `Model.todos`，渲染器也存在，但 `task_panel` 默认 `false`，只能按 `Ctrl+T` 手动切换；没有“有 todo 时提示/自动展开/进度计数”，也没有把展开状态持久化。因此运行中看起来就是“todo 项没有显示”。
2. **前台/后台 Job**：前台 bash 在 fr 里也是 job-backed 的（`fr-tools-builtin/src/tools.rs` 模块文档：foreground call 是一个由 body 等待的 job），`job/registered` / `job/settled` 也会写进 session log；但 TUI 完全忽略这两个事件，只在用户输入 `/jobs` 时通过 `jobs LIST` 手动拉一次快照并打开面板。面板不自动出现、不刷新，输出预览也只拉一次，不跟随运行中的 job。
3. **其他状态面**：`working-directory/change`、`goal/activation-changed`、`workflow/*`、`schedule` 变更、`sandbox/mode` / `approval/policy`、terminal 列表、workspace changes marker 等也没有在 TUI 中形成常驻显示；其中部分只有随命令打开的查看入口。

---

## 1. 目标界面设计（开发前冻结稿）

> 本节是**实现依据**，不是参考建议。所有目标面板的屏幕布局、精确文案、状态图标、排序规则、按键、宽度截断与退化行为都以此处为准。后续实现若需偏离，必须先更新本节并记录裁决。

### 1.0 全局版式、视觉与状态规范

#### 1.0.1 Band-stack 顺序（冻结）

自上而下固定为：

```text
┌ header (1 行) ─────────────────────────────────────────────────────┐
│ fly-rafter vX  项目叶子 (branch)  会话标题/首条 prompt               │
├────────────────────────────────────────────────────────────────────┤
│ ────────────────────────────────────────────────────────────────── │
│ transcript / timeline (弹性，保底 1 行)                             │
│ ...                                                                │
│ [P-05 Goal strip]            (0/1 行，无边框，非 complete 时)       │
│ [P-01 tasks compact strip] 或 [P-01 tasks 面板]                     │
│ [existing subagent 面板]     (沿用现状)                             │
│ [P-02 jobs compact strip] 或 [P-02 jobs 面板]                       │
│ ──────── composer top rule（现状：状态文字嵌在上边框） ──────────── │
│ > 输入框                                                           │
│ ──────── composer bottom rule（现状：toast/提示嵌在下边框） ─────── │
│ [existing delegation card]                                         │
│ [existing queued band]                                             │
│ [existing help overlay rows]                                       │
│ footer（多行贪心打包）                                              │
└────────────────────────────────────────────────────────────────────┘
```

- **不新增常驻 plan dock、workflow dock、schedule dock、terminal dock、changes dock**；这些使用 footer 段 + 既有 overlay/命令面（见各项设计）。
- compact strip 均为**单行无边框**，不使用 `┌┐└┘`；expanded 面板沿用 `Borders::ALL` + `BorderType::Plain`（直角），与现有 tasks/subagent/jobs 面板一致。
- 面板顺序固定为：`Goal strip → tasks dock → subagent 面板 → jobs dock → composer`。不要调换 subagent 与 jobs 的既有相对位置。

#### 1.0.2 状态图标（全 TUI 统一）

| 语义 | 图标 | 颜色/修饰 | 使用处 |
| --- | --- | --- | --- |
| pending / idle | `○` | `dim` | todo pending、workflow agent pending |
| in_progress / running | `●` | `accent` + BOLD（jobs 用 `ok` 色） | todo active、job running、workflow running |
| stopping | `◐` | `warn` | job stopping |
| completed / done | `✓` | `ok`（todo 行正文用 `dim`） | todo completed、job/workflow completed |
| failed / error | `✕` | `error` | job/workflow failed |
| killed / cancelled | `■` | `warn` | job killed、workflow cancelled |
| goal | `◆` | active=`accent`，paused/blocked=`warn` | goal strip |

- 选中行：前缀 `› `，整行 `accent` + BOLD；`ColorMode != None` 时叠 `palette.user_bg` 背景（与 subagent/settings 选中态一致）。
- 未选中行：正文 `footer` 或 `dim`；元数据/提示一律 `dim`。
- 边框 `dim`；标题 `accent` + BOLD；标题文案两侧保留一个空格，如 ` tasks · 2/5 done `。
- `ColorMode::None` 不画任何颜色/背景，只保留粗体/符号语义（沿用现有 `fg()` 约束）。

#### 1.0.3 Footer 左组段顺序（冻结）

在现有左组贪心打包基础上，新增段固定插在下列位置（右侧 route 段不变）：

1. `mode {preset}`（现有）
2. `sandbox {mode}`（P-11，known 时）
3. `approval {policy}`（P-11，known 时）
4. `agent {agent_preset}`（现有）
5. `plan on` / `plan pending`（P-06）
6. `goal {phase}`（P-05，仅非 complete 时；strip 隐藏时仍作为兜底）
7. `schedule {N}[ · next {t}]`（P-08）
8. `jobs {active}`（P-02）
9. `terminals {N}`（P-09）
10. `changes {N}`（P-10）
11. `ctx ...`、`↑... ↓...`、cache、cost、rate、hit（现有顺序）

`N=0` 时省略该段。任何段都不得截断其他段导致信息丢失：沿用现有贪心换行（整体段移动到下一行）。

#### 1.0.4 退化尺寸（冻结）

- `height < 8`（现有 `tight`）：隐藏所有新 strip 和 expanded dock；仅保留 header/分隔线/timeline(保底 1 行)/输入区/footer（以及现有 ladder 规则）。footer 仍显示 `jobs`/`schedule`/`changes` 等计数段（按宽度打包/截断）。
- `8 <= height < 12`：允许 compact strip 与用户显式打开的面板，但 expanded panel 正文最多 2 行 + overflow 行；如果仍超预算，按 `goal strip → todo strip → job strip` 顺序隐藏自动出现的 strip（用户显式打开的面板优先于自动 strip）。
- 任何宽度下：所有字符串用 `truncate_to_width` 截断并保留 `…`；标题先截断，行内容再按字段优先级截断（见各面板）；不得 panic、不得出现零宽/负宽计算。
- 所有新面板在 `width < 24` 时退化为仅图标/计数的单行（例如 `tasks 2/5`、`jobs 2`）；窄到放不下时省略文字保留图标+数字。

#### 1.0.5 全局冻结文案

| 场景 | 冻结文案 |
| --- | --- |
| todo 折叠条 | `{marker} {current}  ·  {done}/{total} tasks  ·  ctrl+t expand` |
| todo 面板标题 | ` tasks · {done}/{total} done[ · {active} in progress] ` |
| job 折叠条 | `{marker} {N} {running\|active} · {job1}[ · {job2}][ · +{hidden}] · /jobs manage` |
| job 面板标题 | ` jobs · {active} active · {total} total `（`active=0` 时 ` jobs · {total} total `） |
| job 面板 hint | `↑/↓ select · enter output · k kill · esc close` |
| job 输出标题 | ` Job · {label_or_id} · {status} {elapsed} `（live）；` Job · {label_or_id} · {status} `（settled） |
| job 输出 footer（live） | `{range} {pct}% · following live · ctrl+f find · esc close` |
| job 输出 footer（paused） | `{range} {pct}% · scrolled up (End to follow) · ctrl+f find · esc close` |
| job 输出 footer（ended） | `{range} {pct}% · live ended · {status} · esc close` |
| 任务完成通知（折叠 2 行） | `{marker} Task {completed\|failed\|killed} · {kind} {label} · {duration}[ · {detail}]` + 次行 `  ctrl+o expand · /jobs show {id}` |
| goal strip | `◆ Goal · {phase}[ · round {n}/{max}][ · disarmed] · {objective}`；blocked：`◆ Goal · blocked · {message} ({code}) · {objective}` |
| workflow 面板标题 | ` Workflows · {running} running · {total} total ` |
| workflow 详情标题 | ` Workflow · {name} · {status} ` |

---

### 1.1 P-01 Todo / Task checklist 目标界面

**裁决（冻结）**：fr 不做“默认完全隐藏且无提示”。默认行为改为：

- 收到第一个 `todo/write` 且用户本次会话尚未显式折叠时，**自动展开 tasks 面板**；
- 用户按 `Ctrl+T` 显式折叠后，本次进程内保持折叠状态并显示 compact strip；
- 首版不新增持久化存储（Claude Code 的跨 resume sticky 展开在 fr 记为后续可选，不在本轮范围）；`/status` 可查看 todo 数。
- 空清单（`todos.is_empty()`）：`Ctrl+T` 无可见变化，不渲染任何 todo 元素（与 Claude Code 一致）。

#### 1.1.1 折叠态（`task_panel == false` 且 `todos` 非空）

单行无边框，紧贴 timeline 底部、位于 subagent/jobs dock 之上：

```text
● Design job dock  ·  2/5 tasks  ·  ctrl+t expand
```

- `{marker} {current}`：当前项取第一条 `in_progress`；没有则取第一条 `pending`；全部 completed 时取 `✓` + `all tasks done`。
- `{done}/{total}`：completed 数 / 总数。
- 颜色：marker 按状态（`●` accent bold / `○` dim / `✓` ok）；`{current}` 用 `footer` 色（active 时 accent bold）；`{done}/{total} tasks` 与 `ctrl+t expand` 用 `dim`。
- 宽度不足：先截断 `{current}`，再省略 `tasks` 文案，最后保留 `{done}/{total} · ctrl+t`（最小 `2/5 · ^T` 可接受，但 `width<24` 时至少显示 `● 2/5`）。

#### 1.1.2 展开态（`task_panel == true` 且 `todos` 非空）

```text
┌ tasks · 2/5 done · 1 in progress ────────────────────────────────┐
│ ✓ Inspect TUI model                                              │
│ ✓ Check job events                                               │
│ ● Design job dock                                                │
│ ○ Implement live rows                                            │
│ ○ Add tests                                                      │
└──────────────────────────────────────────────────────────────────┘
```

- 标题：` tasks · {done}/{total} done`；`active > 0` 时追加 ` · {active} in progress`。宽度不足先去掉 `in progress`，再只留 ` tasks {done}/{total} `。
- 行：`{marker} {content}`；`completed` 行 `✓` 用 `ok`、正文 `dim`；`in_progress` 行 `●` 与正文用 `accent` + BOLD；`pending` 行 `○` 用 `dim`、正文用 `footer`。
- 最多显示 **5 行**（对齐 Claude Code）；超过时优先保证所有 `in_progress` 行可见，其余按原顺序填充，末行显示 `… +{hidden} more tasks`（`dim`）。
- 面板高 = 2 行边框 + 可见行数 + overflow 行；8–11 行终端最多 2 行正文。
- 本面板不接收焦点/滚动；`Ctrl+T` 开关，`Ctrl+O` 仍只展开工具/上下文卡（不吞掉 todo 面板）。

#### 1.1.3 验收断言

- [ ] 首次 `todo/write` 后无需按键即可在 timeline 下方看到展开态面板和标题计数
- [ ] `Ctrl+T` 折叠后出现 compact strip，文案含 `ctrl+t expand` 与 `done/total`
- [ ] 超过 5 条时 active 行可见且末行 `… +N more tasks`
- [ ] 全部 completed 时折叠条为 `✓ all tasks done · N/N tasks · ctrl+t expand`
- [ ] 空 todo 时按 `Ctrl+T` 无任何新行/空面板
- [ ] 宽度 24/40/80 与高度 8/12/24 不 panic、不出现半截边框

---

### 1.2 P-02 前台 / 后台 Job 实时面板目标界面

**数据与行为裁决（冻结）**：

- 展示对象 = `jobs` 服务当前 caller 可见的 job（含 foreground bash、background bash、`workflow`、`pty-send`、后台 subagent 等）。
- 排序：`running`/`stopping` 在前（按 `startedAt` 升序），终态在后（按 `finishedAt` 降序，同毫秒按 `startedAt` 升序）。
- 刷新：UI 线程不做阻塞 `require`。用 `LIFECYCLE_SUBSCRIBE`+`ROWS`（或等价后台 worker）驱动列表，行刷新合并到 ≤250ms；tick 只每帧本地刷新 elapsed 秒数。`job/registered`/`job/settled` 同时 fold 进模型，保证回填/resume 有历史（settled）行，但不作为实时 progress 的唯一来源。
- 输出跟随：Enter 打开输出 overlay 时 `FOLLOW_OPEN`，随后每 100ms tick 调一次 `FOLLOW_POLL`（非阻塞/后台），收到 `closed: true` 后停止；不消费模型 cursor。
- **`Ctrl+B` 裁决**：本切片不改变 `Ctrl+B` 的 readline 光标左移语义；不实现“前台 job 转后台”手势（当前后端没有前景等待脱离接口）。这作为后续独立切片；届时可用 job 面板内 `b` 键并保留 keymap 可配，不贸然占用 `Ctrl+B`。

#### 1.2.1 自动运行的 compact strip

只要存在至少一个 `running`/`stopping` job 且 `job_panel == false` 且 `!tight`，在 jobs dock 位置渲染 1 行：

```text
● 2 running · bash cargo test --all 12s · workflow audit 1m · +1 · /jobs manage
```

- 格式：`{marker} {N} {word} · {job1}[ · {job2}][ · +{hidden}] · /jobs manage`
- `word`：全为 running 时 `running`；含 stopping 时 `active`；`marker` 全 running=`●`(ok)，含 stopping=`◐`(warn)。
- 最多展示 2 个 job；每个 job token = `{kind} {label_or_id} {elapsed}`（live elapsed 每 tick 更新；不含 progress，避免一条 strip 膨胀）。
- `+{hidden}` 仅在 live job 总数 > 2 时出现（`hidden = N - 2`）。
- 宽度不足时按优先级截断：先截 job2 → 再去掉 `+hidden` → 再截 job1 label → width<40 可去掉 `/jobs manage` 尾部（footer 仍有 `jobs N` 兜底）。
- 颜色：marker ok/warn；`kind` dim；`label` footer；`elapsed`、`+hidden`、`/jobs manage` dim。

#### 1.2.2 Footer 段

- `jobs {active}`，`active = running + stopping`；存在 running 用 `ok` + BOLD，只有 stopping 用 `warn`；`active=0` 省略。
- 位置按 §1.0.3 固定在 `goal`/`plan` 之后、`ctx` 之前。

#### 1.2.3 展开态 jobs 面板（`job_panel == true`，`/jobs` 打开）

```text
┌ jobs · 2 active · 4 total ─────────────────────────────────────────────┐
│ › ● bash      cargo test --all   · running 12s · progress 42% · out 1.2k│
│   ◐ workflow  audit              · stopping 3s · kill requested        │
│   ✓ bash      lint               · completed · 4s ago · exit 0         │
│   ✕ bash      deploy             · failed · 2m ago · exited 1          │
│   … +1 more jobs                                                       │
│ ↑/↓ select · enter output · k kill · esc close                         │
└────────────────────────────────────────────────────────────────────────┘
```

- 标题：` jobs · {active} active · {total} total `；`active=0` 时 ` jobs · {total} total `。宽度不足先省略 `active` 段，再截断标题。
- 行格式（字段顺序固定，窄宽度按此顺序截断）：
  1. `sel`：选中 `› `，未选中 `  `
  2. `marker`（§1.0.2 的 job 图标）
  3. `kind`：最多 10 显示列，左对齐补齐到 10 列（`workflow`/`bash`/`pty-send`/`subagent` 等原样）
  4. `label_or_id`：label 为空用 `id`；最小保留 12 列（宽 >=60），否则 8 列；`truncate_to_width` 加 `…`
  5. ` · ` + 状态字段：
     - live：`{status} {elapsed}`（`running 12s` / `stopping 3s`）
     - settled：`{status} · {duration} ago · {detail}`；`detail` 缺失时 fallback：completed=`done`、failed=`failed`、killed=`cancelled`
  6. 可选 ` · {progress}`（live 且 progress 非空时，放状态字段后）
  7. 可选 ` · out {format_bytes(output.total)}`（`output.total > 0` 时）
  8. `id` 仅在 `label` 为空或宽度 >=100 时作为末尾 dim 字段：` · {id}`
- 最多显示 **6 行**；窗口随选中行滚动（选中行始终可见）；超出显示 `… +{hidden} more jobs`。
- 选中行：前缀 `› ` + 整行 `accent` BOLD + `user_bg` 背景（`ColorMode != None`）。其他行 marker 按状态着色，正文 footer，元数据 dim。
- `jobs` 为空时 `/jobs` 也打开空态面板（高 5 行），避免“命令无反应”：

```text
┌ jobs · 0 total ─────────────────────────────────────────────────────────┐
│ No jobs for this session.                                               │
│ esc close                                                               │
└─────────────────────────────────────────────────────────────────────────┘
```

- 按键：`Esc` 关闭；`↑/↓` 选择；`Enter` 打开选中 job 输出；`k` kill 选中 job（同时接受 `x` 作为等价别名，hint 仍只展示 `k kill` 保持简短）。对 settled 行按 kill 不调用服务，只发 toast/notice：`Job {id} already finished ({status}).`；对 live 行发 KILL 后该行立即显示 `stopping`，等待 lifecycle/rows 收敛。
- 面板打开期间持续刷新；所有 job 结束后面板保留为历史列表（不会自动关闭），compact strip 消失。

#### 1.2.4 Job 输出 overlay（Enter，只读实时 follow）

沿用现有 preview card 几何（`preview_overlay_rect`、滚动条、`preview_footer_text`、搜索/复制），内容改为：

```text
┌ Job · cargo test --all · running 12s ───────────────────────────────────┐
│ running 12s · out 1.2k · follow live                                    │
│ [retained output lines...]                                              │
│                                                                         │
│ 120-140/140 100% · following live · ctrl+f find · esc close             │
└─────────────────────────────────────────────────────────────────────────┘
```

- 标题：live ` Job · {label_or_id} · {status} {elapsed} `；settled ` Job · {label_or_id} · {status} `。
- 正文：保留最后 5000 行逻辑行；若发生丢弃，首行固定显示 `… earlier output dropped`（dim）。
- 默认跟随最新输出（`follow`）；用户向上滚动后暂停跟随，新输出到达不移动视口；`End` / `Ctrl+End` 回到跟随；footer 切换为 paused 文案（见 §1.0.5）。
- `FOLLOW_POLL` 返回 `closed: true` 后保持内容可见并停止轮询，标题/footer 显示终态（`live ended · completed/failed/killed`）；`Esc` 只关闭 overlay，不 kill job。
- overlay 内不绑定 `k`（防止阅读时误杀）；kill 只在 jobs 面板执行。
- 既有 `Ctrl+F`/`/` 搜索、匹配高亮、`Ctrl+X` 复制、折行、滚动条全部保留。

#### 1.2.5 刷新失败/服务拒绝

- 刷新失败不弹反复 notice：在 job 面板标题右侧显示 ` (stale)` dim，并保留最后一份列表；恢复成功后自动清除。
- `/jobs` 手动打开失败按现有规则发 notice（点名错误）；面板不进入半开状态。
- kill 失败发 notice（点名 job id 与错误），行状态不改。

#### 1.2.6 验收断言

- [ ] foreground bash 运行中，无需按任何键：compact strip 出现且秒数每秒更新，footer 出现 `jobs 1`
- [ ] background bash + background workflow 同时运行时，strip 显示两条 token，超出显示 `+N`
- [ ] `/jobs` 面板行包含 kind、label、状态、耗时/detail、progress/output 信息，且随 settling/completed 实时变化
- [ ] Enter 打开运行中 job 输出后持续追加新输出；滚轮上滑暂停跟随，`End` 恢复；settled 后显示 `live ended`
- [ ] 空列表 `/jobs` 显示空态面板而非无反应
- [ ] `k` kill live 后显示 stopping 并收敛；settled 行 `k` 只出 notice 不发 KILL
- [ ] `width=80/120`、`height=12/24` 与 `tight (<8)` 退化符合 §1.0.4；无 panic
- [ ] 前台 job 结束后 settle 行在面板中保留并重排到终态组

---

### 1.3 P-03 Job 完成通知目标界面

`source.kind == "tool-jobs"` 且 `source.form == "notice"` 的 user/message 不再走通用 Context 折叠，渲染为 timeline 内的任务通知块（不再出现 `Context · tool-jobs`）。

**折叠态（默认，2 行）**：

```text
✓ Task completed · bash "cargo test --all" · 12s · exit 0
  ctrl+o expand · /jobs show bash-3f9a
```

失败 / 被杀：

```text
✕ Task failed · bash "deploy" · 4s · exited 1
  ctrl+o expand · /jobs show bash-abc
```

```text
■ Task killed · bash "dev server" · 1m · cancelled by user
  ctrl+o expand · /jobs show bash-def
```

- 第 1 行：`{marker} Task {word} · {kind} "{label}" · {duration}[ · {detail}]`；`word` = completed/failed/killed；marker 按状态（`✓` ok / `✕` error / `■` warn）；`Task {word}` 用状态色 + BOLD；`kind` dim；label 用 footer；duration/detail dim。
- 第 2 行：`  ctrl+o expand · /jobs show {id}`（dim）；若 source 没有可解析 id，则只显示 `  ctrl+o expand`。
- 展开态（`Ctrl+O`，沿用 tool/context 卡展开机制）：在 2 行下方追加完整 notice 文本，按 timeline 宽度折行、dim 正文；不丢原始文本。
- 通知不写成用户消息样式（不使用 `user_bg`/`›` gutter），不并入用户 prompt 历史/搜索误分类（搜索仍可扫到文本即可）。
- 解析字段：从 `source.summary` / 文本首行/`job` 信息可得到 kind/label/status/detail/id 时按上述格式；缺失字段优雅省略（例如没有 id 时不显示 `/jobs show`）。
- 排序：保持事件在 timeline 中的原始位置，不移到顶部/底部。

**验收断言**：

- [ ] 后台 job 完成通知不再显示 `Context · tool-jobs`
- [ ] completed/failed/killed 的 marker、颜色与文案按上表；展开显示完整文本
- [ ] 不出现 `› ` 用户消息前缀或整行 `user_bg`
- [ ] 缺失 id/label 时仍能渲染 2 行退化形态且不 panic

---

### 1.4 P-04 工作目录变更目标界面

**不新增面板**；只更新已有显示与解析基准。

- header 工作空间段从旧叶子/分支即时变为新 `cwd` 的叶子 + 分支（仓库变化时刷新分支；非 git 目录省略 branch）：

```text
变更前: fly-rafter vX  project-a (main)   Fix auth
变更后: fly-rafter vX  project-b (dev)    Fix auth
```

- `/status`：

```text
  directory    /work/project-b
```

- `@` 文件补全/mention 解析立即以新 cwd 为基准；`workspace_label` 只显示叶子名，完整路径仍在 `/status` 和 `@` 解析中使用。
- `working-directory/change` 在 live 事件与 backfill/resync 重放中都要 fold（取最后一条 `cwd`）。
- 若 cwd 变化时无法读取 git branch，则清空旧 branch 而不是显示错误分支。

**验收断言**：

- [ ] apply `working-directory/change` 后 header 叶子名即时变化；`/status directory` 为最新值
- [ ] resync 重放后保留最后一条 cwd
- [ ] 非 git 目录/branch 读取失败时不显示旧 branch
- [ ] `@` 文件补全/mention 以新 cwd 解析（测试用临时目录可证）

---

### 1.5 P-05 Goal 详情栏目标界面

1 行无边框 strip，位于 timeline 之下、tasks dock 之上；仅当存在 goal 且 `phase != "complete"` 时显示：

```text
◆ Goal · active · round 2/5 · disarmed · Ship TUI panel parity work
```

```text
◆ Goal · paused · round 2/5 · Ship TUI panel parity work
```

```text
◆ Goal · blocked · stuck waiting on approval (model-reported) · Ship TUI panel parity work
```

- 格式：
  - 普通：`◆ Goal · {phase}[ · round {roundsStarted}/{maxGoalRounds}][ · disarmed] · {objective}`
  - blocked：`◆ Goal · blocked · {blockedReason.message} ({blockedReason.code}) · {objective}`
- 颜色：`◆` 与 `Goal · {phase}` 用 `accent`（active）或 `warn`（paused/blocked）+ BOLD；round/objective 用 `footer`；`disarmed` 用 `warn`。
- `objective` 按剩余宽度 `truncate_to_width` 截断；blocked 时优先保留 blocked message/code，再截 objective。宽度 <40 时只显示 `◆ Goal · {phase}[ · round n/m]`。
- `phase == complete`：strip 隐藏；footer 的 `goal complete` 也隐藏（模型仍保留 phase，`/status` 可查看 `goal complete`）；回填后同样隐藏。
- 不提供内联编辑/暂停按钮（仍通过 `/goal` 命令面操作）；strip 无焦点，不吞键。
- `goal/activation-changed` 如已接入：active + disarmed 时显示 `· disarmed`；armed 不额外显示。

**验收断言**：

- [ ] active/paused/blocked 三种 strip 文案与颜色符合线框；blocked 显示 message+code
- [ ] rounds 与 `disarmed` 只在有值时出现；objective 超宽截断不破坏左边优先级
- [ ] complete 后 strip 与 footer goal 段均隐藏，`/status` 仍显示 goal
- [ ] height <8 时 strip 隐藏，footer `goal <phase>` 作为兜底（非 complete）

---

### 1.6 P-06 Plan 模式 / Plan 文档目标界面

**裁决（冻结）**：不新增常驻 Plan dock，不改变现有 `/plan show` 与 plan-review `Ctrl+P` overlay 的入口；本轮不引入 plan projection 的 `pending` 额外读取（需要额外 projection 查询面，列为后续可选）。目标是把现有形态冻结为清晰规格：

- Footer 段：`plan on`（`accent` 或 footer 色，延续现有测试 `footer_shows_plan_and_goal_state`）；plan 非 active 时不显示。
- Plan 只读 overlay（`/plan show`、plan-review 内 `Ctrl+P`）沿用现有 `preview_overlay_rect` 几何，标题/正文/footer 冻结：

```text
┌ Plan · <title> ─────────────────────────────────────────────────────────┐
│ # <title>                                                               │
│ ... markdown（GFM 表格/代码块/标题）...                                  │
│                                                                         │
│ 1-24/24 100% · ctrl+f find · ctrl+x copy · esc close                     │
└─────────────────────────────────────────────────────────────────────────┘
```

- 标题 ` Plan · {title} `（accent BOLD）；正文 `render_markdown_with` 渲染，保底滚动条；footer 走 `preview_footer_text`（行范围/百分比、`find:` 状态含匹配计数、`esc close`）。
- `Esc`/`q` 关闭；`Ctrl+F`/`/` 搜索、`n/N` 跳匹配、`Ctrl+X` 复制 Markdown 保持不变。
- Plan review 问题 modal 不变；其 `Ctrl+P` 打开同一 overlay。
- Help 行已含 `/plan show`；无需新增状态条。

**验收断言**：

- [ ] plan active 时 footer 显示 `plan on`；inactive 不显示
- [ ] `/plan show` 与 plan-review `Ctrl+P` 都打开同一标题/渲染/footer 规格的 overlay
- [ ] 搜索/复制/滚动不回归
- [ ] 不出现额外常驻 plan dock（避免窄终端挤压）

---

### 1.7 P-07 Workflow 运行态目标界面

**裁决（冻结）**：不新增长驻 workflow strip；采用 **`/workflows` 命令面 + overlay**（对标 Claude Code），后台 workflow 同时作为 `kind=workflow` job 出现在 P-02 jobs 面板与 footer `jobs N` 中。

- `/workflows` 打开居中 overlay 列表（沿用预览 overlay 尺寸 clamp；`Esc`/`q` 关闭）：

```text
┌ Workflows · 1 running · 3 total ────────────────────────────────────────┐
│ › ● audit          running · 42s · phase 2/4: Review · 3/8 agents       │
│   ✓ summarize      completed · 12s ago · phase 2/2 · 4/4 agents         │
│   ✕ reconcile      failed · 8s ago · model error · 2/3 agents           │
│   ■ old flow       cancelled · 1m ago                                   │
│                                                                         │
│ ↑/↓ select · enter details · esc close                                  │
└─────────────────────────────────────────────────────────────────────────┘
```

- 列表排序：running 在前（按 start 顺序），终态在后（结束时间倒序）。行格式：
  `{sel}{marker} {name} · {status} · {duration_or_ago} · phase {i}/{n}: {title} · {done}/{started} agents[ · {error}]`
  缺失 phase/total 时省略对应段；name 超宽先截断。
- `Enter` 打开选中 run 详情 overlay（只读、可滚动）：

```text
┌ Workflow · audit · running ─────────────────────────────────────────────┐
│ run wf-… · started 42s ago · phase 2/4: Review                          │
│ agents: 3 running · 5 done · 0 failed · total 8 started                 │
│ ── log ──────────────────────────────────────────────────────────────── │
│ ▸ Analyze                                                               │
│ agent #1 research started                                               │
│ agent #1 completed                                                      │
│ ...                                                                     │
│ 1-24/24 100% · esc close                                                │
└─────────────────────────────────────────────────────────────────────────┘
```

- 详情保留最近 500 行 log；`workflow/log` 文本按行追加，`workflow/phase` 更新当前 phase，`workflow/agent-start/end` 更新 agent 计数/状态，`workflow/end` 写入 status（completed/cancelled/error）与 error 文案。
- 后台 workflow 同时在 jobs 面板显示为 `kind=workflow` 行（含 label/status/elapsed、Enter follow job 输出）；两处都可见不视为重复缺陷。
- 无运行/历史时 `/workflows` 显示空态：`No workflow runs in this session.` + `esc close`。
- 若本轮暂不接 kernel workflow 事件，则 `/workflows` 至少列出后台 workflow job 行（来自 jobs 服务），但前台 workflow 仅在 `/workflows` 无数据时显示空态；对账时按是否接事件分别标记。

**验收断言**：

- [ ] 运行 foreground workflow 后 `/workflows` 出现行，phase/agent 计数随事件更新；结束后保留终态行
- [ ] 后台 workflow 同时出现在 jobs 面板（kind=workflow）与 `/workflows` 列表
- [ ] 详情 overlay 可滚动、显示 log 与 error；`Esc` 逐级关闭（详情→列表→关闭）
- [ ] 空态/窄终端/长 name 截断不 panic

---

### 1.8 P-08 Schedule / 提醒目标界面

**裁决（冻结）**：不新增长驻 dock；使用 footer 段 + 既有 `/schedule` 命令面（列表/目录/历史/删除选择器保持现有文案与行为）。

- Footer 段：存在活跃提醒（active > 0）时显示 `schedule {N}`；若缓存到最近一条 `scheduledAt` 且距触发 ≤ 5 分钟，追加 ` · next {relative}`（如 `next 3m`、`next 45s`）；样式：普通 `footer`，临近触发（≤5m）用 `warn`。
- `relative` 复用现有相对时间风格：`<60s` 用 `Ns`，`<60m` 用 `Nm`，`<24h` 用 `Nh`，否则 `Nd`；每次 tick 用缓存的时间戳重算，不重新请求服务。
- 数据刷新：监听 `schedule/changed` 后、以及本地 `/schedule` create/update/delete 成功后，后台刷新一次 `schedule LIST` 计数与最近时间；刷新失败保留旧值并在下次变化重试（不刷 notice 风暴）。
- `/schedule list` 结果仍以 info notice 文本呈现（保持现有行为），删除/历史仍走 picker；不改成常驻 dock。
- 计数 0 时 footer 段省略；宽度不足按整段换行/截断，不挤掉右侧 route 段。

```text
mode standard · agent full · schedule 2 · next 3m · ctx 42% · ↑1.2k ↓340 ...
```

**验收断言**：

- [ ] 创建/删除提醒后 footer 计数即时刷新（事件驱动，无需重跑 `/schedule list`）
- [ ] 最近提醒 ≤5m 时显示 `next …` 并使用 warn 色；过时标签随 tick 更新
- [ ] 无提醒时不出现 footer 段；`/schedule list/catalog/delete/history` 不回归
- [ ] 服务失败不会让 footer 永远显示过期的 “next 0s”（stale 处理明确）

---

### 1.9 P-09 Terminal 会话目标界面

**裁决（冻结）**：不新增常驻终端 dock/多 tab；保留 `/terminal` 命令面与现有关闭/重命名/attach 行为。

- Footer 段：保留终端数量 >0 时显示 `terminals {N}`（`accent`/`footer`；无保留时省略）。
- `/terminal list` 选择器沿用现有 picker 行（shell/title/id）。
- Attach overlay 保持全屏终端视图；补全边框标题（当前 `draw_terminal` 仅 body），冻结为：

```text
┌ Terminal · bash · dev server · term-a1b2 ──────────────────────────────┐
│ ... terminal screen ...                                                 │
└─────────────────────────────────────────────────────────────────────────┘
```

- 标题组成：` Terminal · {shell_or_program_title} · {title} · {short_id}`（缺任一段省略）；宽度足够（≥50 列）在标题右侧追加 ` · esc detach`（dim）；不占用终端正文行。
- 后台 terminal send job（kind `pty-send`）在 P-02 jobs 面板正常显示与 follow；footer `jobs N` 同样计数。
- `Esc` 仍只 detach 不 kill；`Ctrl+C` 仍发送 `0x03`；scrollback/搜索/复制/粘贴转发不回归。

**验收断言**：

- [ ] 有保留终端时 footer 出现 `terminals N`，关闭后消失
- [ ] attach overlay 标题按规格显示且不遮正文；窄宽不 panic
- [ ] `/terminal` list/new/attach/close/rename 与原行为一致
- [ ] 后台 `pty-send` job 出现在 jobs 面板并可 follow/kill

---

### 1.10 P-10 Workspace changes 标记目标界面

**裁决（冻结）**：新增轻量 footer 段，不新增常驻面板；`/changes` 既有 info panel + 文件 picker + diff overlay 保持不变。

- Footer 段：当 `workspace/changes` marker 存在且 summary 成功返回 `total > 0` 时显示 `changes {total}`（`changes 3`，dim/footer 色）。无 marker、summary 无文件或服务失败时不显示（不显示 `0`）。
- Summary 读取在 marker 事件之后/后台 worker 中完成，不阻塞 UI；turn 更新/新 marker 时刷新；失败静默省略并在下次 marker 重试。
- `/changes` 现有行为保持：打开 `Workspace changes` info panel（标题/汇总行/文件列表）并可选择文件查看 diff；无 marker 仍提示 `No workspace changes recorded in this session.`。
- 不把摘要文件列表塞进 footer；宽度不足整段换行/截断。

**验收断言**：

- [ ] 有 marker 且 summary total>0 时 footer 出现 `changes N`，新 turn/无变化时更新/清空
- [ ] 服务失败不显示伪造计数；`/changes` 空态/摘要/diff 不回归
- [ ] 窄终端 footer 打包不挤压 route

---

### 1.11 P-11 Sandbox / 审批策略状态目标界面

- 数据 fold：`sandbox/mode {mode}`、`approval/policy {policy}` 与现有 `permission/preset {preset}` 一起记录：`preset`（现有）、`sandbox_mode: Option<String>`、`approval_policy: Option<String>`；live 与 backfill/resync 同口径，取最后一条。
- Footer 左组固定新增两段（在 `mode {preset}` 之后、`agent` 之前）：
  - `sandbox {mode}`：`read-only` / `workspace-write` / `danger-full-access`；`accent` 或 footer 色。
  - `approval {policy}`：`ask` / `never`；`ask` 用 footer，`never` 用 `warn`（提示自动放行风险）。
- 未收到对应事件时省略该段（不猜默认值）；`/status` 同步：

```text
  permissions  standard
  sandbox      workspace-write
  approval     ask
```

（`/status` 仍保留 permissions preset 行；新行在值缺失时显示 `(default)`，若后续接服务查询可替换。）

- `Shift+Tab` 切换 preset 后，若 preset 写入事件落地，footer 段同步变化；若 preset 名与 sandbox/approval 组合不一致，仍分别显示真实值（不以 preset 名推断）。
- Footer 示例：

```text
perm workspace write · approval ask · preset full · ctx 42% ...
```

**验收断言**：

- [ ] fold `sandbox/mode`/`approval/policy`；live 与重放一致
- [ ] footer 按固定位置/文案/颜色显示；缺省时省略不显示 `None`
- [ ] Shift+Tab 后实际值更新；`/status` 同步
- [ ] resync 后 last-wins

---

### 1.12 P-12 Subagent 面板（基线，不改版式）

保持现有形态，作为 P-02 的关系约束：

- 运行中固定 card（输入下方）：`● subagents · {N} running` + 每行 `● {name} · {activity} · {elapsed}` + overflow `… +N more running` + 右上 `ctrl+r expand`（现有 `render_delegation_card` 即此形态，冻结为验收基线，不得回退）。
- `Ctrl+R` 面板沿用现有两行树形行/选择高亮/`↑/↓ select · enter transcript · p message · i interrupt · x clear · esc close`（现有 `render_subagent_panel`）。
- P-02 jobs 面板中后台 subagent/agent 以 `kind=subagent`（或服务返回 kind）行出现，label/status/elapsed 不缺失；footer `jobs N` 计数覆盖后台 agent job。若 subagent 同时出现在 Ctrl+R 与 jobs 面板，二者视角不同（详情/管理 vs 任务计数），允许并存，不视为重复。

---

### 1.13 布局与视觉回归验收（防“毛坯房”）

每个实现切片必须新增/更新 TestBackend 断言，至少覆盖：

1. **精确文案与图标**：上表冻结字符串（标题、hint、footer 段、通知、goal strip）逐字断言，至少一条正例 + 空态/溢出例。
2. **宽度矩阵**：`width ∈ {120, 80, 60, 40, 24}` 与 `height ∈ {30, 24, 12, 8, 6}` 下 draw 不 panic、无半截边框、关键优先级信息保留（例如 job 面板的状态/时长、todo active 行）。
3. **状态转换**：todo 首次写入自动展开 → Ctrl+T 折叠出现 strip；job registered → running strip → stopping → settled + output follow closed；goal active→blocked→complete；sandbox/approval preset switch；schedule count/next 更新；changes marker 更新。
4. **颜色模式**：`ColorMode::TrueColor` 与 `ColorMode::None` 各跑关键画面，None 下不依赖颜色辨识（图标/文案仍在）。
5. **resync/backfill**：上述状态经 durable log 重放后与 live 一致（cwd、goal、sandbox/approval、todo、settled jobs 历史、changes marker）。
6. **tmux capture-pane 冒烟**（条件允许时）：真实前台 bash 运行中能看到 jobs strip；运行 `/jobs` 看到面板；后台任务完成通知不再是 `Context · tool-jobs`。

---

### 1.14 开发顺序（冻结设计后的实现切片建议）

1. **Slice A（状态与轻量显示）**：P-04 cwd fold + P-01 todo（自动展开/strip/计数/图标）+ P-11 sandbox/approval + P-03 任务通知卡。
2. **Slice B（核心 Job）**：P-02 jobs strip/panel/footer + 生命周期刷新 + 实时 follow + kill/空态/退化；同时覆盖 P-09 footer/后台 `pty-send` 行与 P-12 后台 agent 行。
3. **Slice C（辅助状态）**：P-05 goal strip、P-06 plan overlay 规格、P-08 schedule/footer、P-10 changes/footer。
4. **Slice D（增强）**：P-07 `/workflows` overlay + workflow 事件 fold；后续再评估 Ctrl+B 后台化与 todo sticky 持久化。

每个切片完成后：在 §2 对账总表更新状态，在 §7 记录提交/测试/冒烟/对账结果；偏离 §1 的设计必须先改本节并写明裁决。

---

## 2. 对账总表

| ID | 显示项 | 当前状态 | fr-tui 现状摘要 | Claude Code 对应面板 | 后续目标 |
| --- | --- | --- | --- | --- | --- |
| P-01 | Todo / task checklist | ✅ 已实现 | 数据已折入；`task_panel` 默认隐藏；仅 `Ctrl+T` 切换；无动态提示/计数/持久展开 | `Ctrl+T` 在状态区切换 checklist；当前任务行给出 `ctrl+t` 提示；最多 5 条；展开状态 sticky | 按 §1.1：首次 `todo/write` 自动展开；`Ctrl+T` 折叠后显示 compact strip；5 行+溢出；状态图标/计数 |
| P-02 | 前台/后台 Job 实时面板 | ✅ 已实现 | 仅 `/jobs` 手动 `LIST`；忽略 `job/registered`/`job/settled`；无自动刷新；输出预览不跟随 | footer 后台任务计数/pills；`/tasks` 面板；`Ctrl+B` 后台化；超时自动转后台；完成通知 | 按 §1.2：自动 jobs strip + footer `jobs N` + `/jobs` 面板 + `FOLLOW_OPEN/POLL` 实时输出；`Ctrl+B` 首版不动 |
| P-03 | Job 完成通知 | ✅ 已实现 | 变成默认折叠的 `Context · tool-jobs` 卡片，需 `Ctrl+O` 展开 | 注入 `<task-notification>`，以任务通知卡/摘要呈现 | 按 §1.3：2 行任务通知卡（`✓ Task completed · kind "label" · 12s · exit 0` + 展开/查看行），不用 Context 样式 |
| P-04 | 工作目录变更 | ✅ 已实现 | 不处理 `working-directory/change`；`model.cwd` 启动后不变，header/`/status` 可能显示旧目录 | 无独立同名面板；cwd 属于会话状态（工具/终态提示可见） | 按 §1.4：fold 更新 header 叶子/分支、`/status`、`@` 解析基准；无新面板 |
| P-05 | Goal 详情栏 | ✅ 已实现 | 只 fold `phase`，footer 显示 `goal <phase>`；丢 objective/blockedReason/rounds；不监听 activation；complete 仍显示 | 无 goal 面板（Claude Code 规划走 todo/task list）；fr 内部目标是保留当前 goal 状态 | 按 §1.5：`◆ Goal · phase · round n/m · objective` 1 行 strip；blocked 显示 message/code；complete 隐藏 |
| P-06 | Plan 模式/文档 | ✅ 已冻结并验收 | footer 只有 `plan on`；文档需手动 `/plan show` 或 plan-review `Ctrl+P` overlay | Claude Code 的计划以对话/审批流程呈现，Ctrl+T 不管理计划文档；无独立常驻文档 dock 的直接对标 | 按 §1.6：不新增常驻 dock；保留 `plan on` + 冻结现有 `/plan show`/`Ctrl+P` overlay 规格；pending 本批不做 |
| P-07 | Workflow 运行态 | ✅ 已实现 | `workflow/start\|phase\|agent-start\|agent-end\|end` 不 fold/不渲染；仅外层 workflow 工具卡；后台 workflow 也进不了 job 面板 | `/workflows` 列出运行/完成的运行、phase、已完成 agent 数；后台任务纳入 `/tasks`/footer 计数 | 按 §1.7：新增 `/workflows` overlay 列表+详情 log；后台 workflow 同时出现在 P-02 jobs 面板 |
| P-08 | Schedule / 提醒 | ✅ 已实现 | 只有 `/schedule` 命令输出/选择器；无活跃提醒常驻显示；descriptor 不监听 `schedule/changed` | 定时/计划任务纳入后台任务视图计数；`/tasks` 可按类型管理 | 按 §1.8：footer `schedule N[ · next t]`；监听 `schedule/changed` 刷新；不新增长驻 dock |
| P-09 | Terminal 会话 | ✅ 已实现 | 只有按需 `/terminal` attach overlay；没有常驻终端列表/计数；后台 terminal job 会落入 P-02 缺口 | 后台 shell 在 footer 计数 + `/tasks` 中显示并可查看输出/停止；`!` shell mode 显示实时输出 | 按 §1.9：footer `terminals N`；attach overlay 边框标题；后台 `pty-send` 走 P-02；不做多 tab/dock |
| P-10 | Workspace changes 标记 | ✅ 已实现 | 仅保存 `workspace/changes` 的 seq/turn；只有 `/changes` 命令时可见；时间线/页脚无提示 | Claude Code 无同名常驻 changes 面板（文件改动主要随工具卡/transcript 呈现） | 按 §1.10：footer `changes N`（summary total>0 时）；保留 `/changes` 既有面板 |
| P-11 | Sandbox / 审批策略状态 | ✅ 已实现 | footer 只显示 `mode <preset>`；不 fold `sandbox/mode`、`approval/policy`；具体运行时策略不可见 | Claude Code 在 TUI 中显示权限模式并通过 `Shift+Tab` 循环；权限提示/状态属于核心可见状态 | 按 §1.11：footer 固定 `sandbox {mode}` / `approval {policy}`；`/status` 同步 |
| P-12 | Subagent 面板 | ✅ 基线保持 + jobs 覆盖 | 已有运行中固定 card + `Ctrl+R` 面板 + 预览/中断/发消息 | Claude Code subagent/background agents 在 `/tasks` 与 footer 计数中可见；无完全同构的 `Ctrl+R` 面板 | 按 §1.12：保持既有形态；P-02 jobs 面板覆盖后台 agent 行 |

---

## 3. 逐项详细记录

### P-01 Todo / Task checklist（◐ 部分缺失）

#### fr-tui 当前事实

- 数据 fold：
  - `crates/fr-tui/src/model.rs:1905`：`"todo/write" => self.apply_todos(data)`
  - `crates/fr-tui/src/model.rs:1985` 起：读取 `data.todos[].content/status` 覆盖 `Model.todos`
- 面板默认关闭：
  - `crates/fr-tui/src/model.rs:1414`：`task_panel: false`
  - `crates/fr-tui/src/keys.rs:579-582`：只有 `Ctrl+T` 翻转 `model.task_panel`
  - `crates/fr-tui/src/keys.rs:174`：keymap `task-panel` 动作同样只做翻转
- 渲染条件：
  - `crates/fr-tui/src/ui.rs:723-727`：`short || !model.task_panel || model.todos.is_empty()` 时高度为 0
  - `crates/fr-tui/src/ui.rs:931-934`：仅高度 > 0 时调用 `render_task_panel`
  - `crates/fr-tui/src/ui.rs:4687-4731`：标题 ` tasks (N) `，最多 6 行；超过 6 行时显示前 5 行 + `… +N more tasks`
- 当前缺失/不足：
  1. 收到 `todo/write` 后不会自动显示，也没有 `Ctrl+T to show todos` 的动态提示；
  2. 折叠时没有当前任务/进度摘要（例如 `N/M`）；
  3. 面板内没有 pending / in_progress / completed 计数，所有行统一 dim 色；
  4. 展开状态不持久化（`task_panel` 只是内存 bool）；
  5. 空清单按 `Ctrl+T` 无可见效果（这点与 Claude Code 一致，不算缺陷，但应和“有数据却看不到”区分）；
  6. help 行只有 `Ctrl+O/T/R card/task/subagent`，没有动态发现入口。

#### Claude Code TUI 对应行为

- `Ctrl+T` 切换 **Claude 的 to-do checklist**，显示在状态区；一次最多显示 5 条任务；没有 todo 时切换无可见变化。
- 任务清单与后台任务视图是两件事：`Ctrl+T` 只看 checklist，运行中的 shell/subagent 用 `/tasks` 看。
- 做任务期间当前任务行带提示，旧版实机样式如：
  ```text
  ✢ Adding Matrix rain animation effect… (esc to interrupt · ctrl+t to show todos)
  ```
  按 `Ctrl+T` 后清单出现在当前任务行下方，项前用 `☐` / `☒` 等指示 pending/completed（新版图标可能变化）。
- 展开状态是 sticky 的：保持展开后，下次 `--resume` / `--continue` 进入仍有任务的会话会恢复展开；空清单默认折叠。
- 任务跨越 compaction 保留。
- 数据来自 task-tracking tools（`TodoWrite` 或 `TaskCreate` / `TaskUpdate` / `TaskList`）；任务状态生命周期为 pending → in_progress → completed（删除通过 TaskUpdate 的 deleted）。
- 注意：较新模型上 Claude Code 默认可能不提供 todo 工具，此时列表为空是工具可用性原因，不是 UI 缺失。

来源：
- [Claude Code Interactive mode](https://code.claude.com/docs/en/interactive-mode)
- [Track todos - Claude Code Docs](https://code.claude.com/docs/en/agent-sdk/todo-tracking)
- [Issue #6654（Ctrl+T 行为与实机示例）](https://github.com/anthropics/claude-code/issues/6654)

#### 后续目标与对账检查项

- [ ] `todo/write` 落地后有可见提示（至少当前任务或 `tasks N/M` / `ctrl+t` 提示）
- [ ] `Ctrl+T` 可开关 todo dock
- [ ] 面板显示状态标记与进度计数，不再所有行同一 dim 色
- [ ] 展开状态：首版按 §1.1 裁决不做跨 `--resume` sticky（默认自动展开、本次进程内可折叠）；若后续改裁决另立
- [ ] 超 6 条时有溢出摘要且不 panic/不撑爆退化终端
- [ ] 空清单切换保持无可见副作用（与 Claude Code 一致）
- [ ] 对应测试：`cargo test -p fr-tui` 单测 + 至少一个 tmux/capture 冒烟探点

---

### P-02 前台/后台 Job 实时面板（◐ 有面板入口但没有自动/实时行为）

#### fr-tui 当前事实

- 面板与按键存在：
  - `crates/fr-tui/src/ui.rs:734-738`：`job_height` 需要 `model.job_panel && !model.jobs.is_empty()`
  - `crates/fr-tui/src/ui.rs:941-944`：调用 `render_job_panel`
  - `crates/fr-tui/src/ui.rs:4965-5014`：渲染 ` jobs (N) `，每行 `id · status · label progress`，最多 6 行，hint 为 `↑/↓ select · enter output · k kill · esc close`
  - `crates/fr-tui/src/keys.rs:1441-1465`：面板内 Esc / ↑ / ↓ / Enter（JobShow）/ `k`（JobKill）
- 打开与刷新路径：
  - `crates/fr-tui/src/model.rs:1426`：`job_panel: false`
  - `crates/fr-tui/src/plugin_shell.rs:2847-2889`：`fetch_jobs` 只调用一次 `jobs LIST {caller: session_id}`
  - `crates/fr-tui/src/plugin_shell.rs:2943-2966`：`/jobs` 命令才 `fetch_jobs` 并置 `job_panel = true`；`/jobs kill <id>` 后刷新
  - `crates/fr-tui/src/plugin_shell.rs:7172-7186`：Enter 打开 `fetch_job_output`；`k` 发 `jobs KILL` 后 `fetch_jobs`
  - 没有定时器/事件驱动的 `fetch_jobs`；tick 只推进时钟和模型动画（`plugin_shell.rs:5384` 附近）
- 事件未被消费：
  - TUI descriptor 只 listen `agent/status`、`agent/error`、`agent/assistant-stream`、`session/event`、`session/created`、`commands/change`、`command/executed`、`subagent/start`、`subagent/end`（`crates/fr-tui/src/plugin_shell.rs:111-114`）
  - `crates/fr-tui/src/model.rs:1867-1905` 的 unknown event fold 没有 `job/registered` / `job/settled`
  - 但日志里会写：
    - `job/registered`：`crates/fr-shell/src/jobs_local.rs:1382`
    - `job/settled`：`crates/fr-shell/src/jobs_local.rs:1326`
    - 数据结构：`crates/fr-shell/src/jobs_types.rs:244-297`
- 前台与后台都应是 job：
  - `crates/fr-tools-builtin/src/tools.rs` 模块文档说明：每个 bash 调用在开始时注册为 job；foreground call 是 job body 通过 bounded wait 等待的 job
  - 因此前台 bash 运行期间 `jobs LIST` 本来就能列出对应 job，只是 TUI 不拉取、不展示
- 输出预览是静态快照：
  - `crates/fr-tui/src/plugin_shell.rs:2892-2926`：`READ_AT {id, caller, from: 0}` 拉一次，合并 chunks 后只保留最后 2000 行
  - 打开后不轮询、不订阅输出
- 面板没有显示：
  - `JobRow` 解析了 `kind`（`plugin_shell.rs:2864-2868`）但 `render_job_panel` 没有渲染 `kind`
  - 后端返回的 `startedAt` / `finishedAt` / `output.total` / `output.spillPaths` 没被 TUI 解析或显示
  - 没有 footer 运行中 job 数量、没有自动 dock 的 running job 条
  - 前台运行时只有 composer 上边框的 `running · 耗时 · 工具名`（`ui.rs:527-570`），没有 job id、命令输出、可展开行
  - `Ctrl+B` 当前是 readline 光标左移（`keys.rs:632-635`），不是把前台 job 转入后台；TUI 没有 backgrounding 手势
- 后端已经有可用的实时接口但 TUI 未使用：
  - `jobs` wire：`crates/fr-wire/src/services.rs:1320-1360`
    - `METHOD_LIFECYCLE_SUBSCRIBE`(1009) + `METHOD_ROWS`(1010)：订阅会话可见 job 生命周期并拉整集
    - `METHOD_FOLLOW_OPEN`(1011) + `METHOD_FOLLOW_POLL`(1012)：跟随单个 job 的实时输出与状态帧
    - `METHOD_KILL`(1005) / `METHOD_READ_AT`(1004) / `METHOD_WEB_KILL`(1013)
- 完成通知（另见 P-03）：
  - `fr-tools-builtin/src/job_tools.rs:990-1005`：后台 job 完成生成 `user/message`，`source.kind = "tool-jobs"`、`form = "notice"`
  - TUI 的 `split_user_message` 会把它归为 Context，渲染为 `Context · tool-jobs`，默认折叠（`ui.rs:2910-2926`）

#### Claude Code TUI 对应行为

- **Footer 常驻状态**：
  - 运行中的后台 shell 在 footer 显示数量，如 `· 1 shell`、`2 shells`，并出现 `↓ to manage` 类提示；
  - 较新版本 changelog 说明 footer 的后台计数合并成一个数字，覆盖 shells、monitors、MCP calls、agents、workflows、scheduled tasks；
  - footer 还有 agent/task pills 形式：主 agent pill、各 teammate/agent pill、多个非 teammate 任务的 summary pill，宽度不够时横向滚动。
- **`/tasks` 面板（别名 `/bashes`）**：
  - 查看/管理当前会话的后台工作，包括已经结束的 subagents；
  - 行显示任务名称/状态/耗时等，按键：`↑/↓` 导航、`x` 停止、`Enter` 查看输出、`Esc` 关闭；
  - 新版有 `System tasks` 分组行（按 Enter 展开），以及 `Earlier in this session` 行（可重新打开已结束的任务）；
  - 后台 MCP task、monitors、workflows、scheduled tasks 也归入这一后台任务体系。
- **`Ctrl+B` 后台化**：
  - 正在运行的 Bash 命令或 agent 可按 `Ctrl+B` 转入后台；tmux 用户按两次（tmux 前缀会吃掉第一次）；
  - 前台命令达到 timeout 时可由 Claude Code 自动转入后台，结果明确写出超时、已转入后台、任务 ID 和输出文件路径；
  - 后台输出写入文件，Claude 可用 Read 工具读取；退出/清理语义由 Claude Code 管理。
- **前台运行显示**：
  - 普通 Bash 工具卡在运行中显示 spinner + 耗时；`!` shell mode 显示实时进度和输出；
  - 较新版本 changelog 提到运行中命令可展开查看 live output 与 timer（例如 fullscreen/VSCode 场景在 2.1.334 修过展开后无输出/无计时器的问题）。
- **完成通知**：
  - 后台任务/agent 完成时会在对话流中注入 `<task-notification>` 合成消息（包含 task-id、status、summary、result、usage 等），作为任务通知而非普通用户输入处理。

来源：
- [Claude Code Interactive mode](https://code.claude.com/docs/en/interactive-mode)
- [Claude Code Tools reference](https://code.claude.com/docs/en/tools-reference)
- [Claude Code Commands（/tasks、/bashes、/workflows）](https://code.claude.com/docs/en/commands)
- [Claude Code changelog（后台计数统一、运行中输出修复）](https://code.claude.com/docs/en/changelog)
- [Issue #69306（footer `· N shell` 与 OSC 标题观察）](https://github.com/anthropics/claude-code/issues/69306)
- [Background tasks guide（footer 计数、/tasks 按键）](https://omniscio.com/guides/claude-code-background-tasks)
- [DeepWiki Background Task UI（footer pills）](https://deepwiki.com/rshu/claude-code/6.3-background-task-ui-and-navigation)
- [task-line mod（说明终端只在 footer 计数和 /tasks 显示后台任务）](https://github.com/muellerei/task-line)
- [Issue: `<task-notification>` 呈现](https://github.com/simonw/claude-code-transcripts/issues/99)

#### 后续目标与对账检查项

- [ ] 前台 bash / 后台 bash / 后台 subagent / workflow / terminal 等 job 在运行中自动可见
- [ ] 自动 dock 的 jobs 区域展示至少：kind（或清晰分类）、label、status、elapsed、progress
- [ ] footer 显示运行中 job 数量（可点击/提示 `/jobs` 或对应键）
- [ ] 通过 `jobs` 生命周期订阅/rows 或 fold `job/registered` + `job/settled` 驱动刷新，**不是只靠 `/jobs` 手动拉取**
- [ ] `/jobs` 面板打开期间状态会随 job 完成/进度更新
- [ ] Enter 打开的 job 输出为实时 follow（`FOLLOW_OPEN`/`FOLLOW_POLL`），不再是 offset 0 的静态快照
- [ ] `k` kill 后列表自动刷新；权限/拒绝有明确 notice
- [ ] 前台 job 与后台 job 区分清楚（或至少保留 kind/label 可识别）
- [ ] 按 §1.2 裁决：本切片保持 `Ctrl+B` 为 readline 光标左移，不做前台转后台手势；后续若实现另行裁决
- [ ] 测试：事件 fold 单测、fake jobs 服务/real setup 钉测、tmux 实机探点（前台运行 + 后台运行 + kill + 输出跟随）

---

### P-03 Job 完成通知（◐ 显示但形态不清晰）

#### fr-tui 当前事实

- `job_tools::notice_message` 生成 `user/message`，content 为文本，source：
  ```json
  { "kind": "tool-jobs", "form": "notice", "summary": "..." }
  ```
  见 `crates/fr-tools-builtin/src/job_tools.rs:990-1005`。
- `split_user_message`（`model.rs:3606` 起）对非 user source 走 Context 分支，label 取 `kind`（这里是 `tool-jobs`）。
- `context_lines`（`ui.rs:2910-2926`）渲染为 `Context · tool-jobs`，`expanded == false` 时不显示正文，需要 `Ctrl+O` 展开。

#### Claude Code TUI 对应行为

- 后台 Bash / agent / monitor 完成会注入 `<task-notification>` 合成 user 消息：
  - 含 `<task-id>`、`<tool-use-id>`、`<status>`、`<summary>`、`<result>`、`<usage>`、`<output-file>` 等；
  - 终端/转写器应把它识别为任务通知卡，而不是普通用户输入；
  - 新版还会把结果回填到对应异步 Task 工具结果位置（spawn-fold）。

#### 后续目标与对账检查项

- [ ] `tool-jobs` notice 不再以默认折叠的通用 `Context` 卡片呈现
- [ ] 独立任务通知卡：显示 job id/kind/label、status、summary/detail，结果全文可按需展开
- [ ] 失败/被杀/超时与正常完成有不同语义样式或文案
- [ ] 不把通知误归类为人类 prompt（不进入用户消息样式/不触发“用户刚输入”的误解）
- [ ] 对应测试：notice source 折叠、卡片渲染、Ctrl+O/展开行为

---

### P-04 工作目录变更（✗ 未显示）

#### fr-tui 当前事实

- 事件生产：`working-directory/change`，数据 `{ cwd }`
  - `crates/fr-working-directory/src/wire.rs:15`
  - `crates/fr-working-directory/src/outbound.rs:202-213`（append 到 session persistence）
- TUI 不处理该事件：`model.rs:1867-1905` 的 unknown fold 没有 `working-directory/change`。
- `model.cwd` 只在构造时写入（`model.rs:1028,1336`），之后不更新。
- header 工作空间段由 `workspace_label` 读取 `model.cwd`（`ui.rs:4228-4237`），所以 agent 改变工作目录后 header 仍显示旧目录；`/status` 的 `directory` 也读 `model.cwd`；`@` 文件 mention 解析基准可能同样受影响。

#### Claude Code TUI 对应行为

- Claude Code 没有名为 “working directory” 的独立面板；cwd 属于会话/工具执行上下文，`/cd` 等目录变化由会话状态承载，并通过提示/状态行/后续工具调用体现。
- 此项不是 Claude Code 面板 1:1 对标，而是 fr 内部状态显示一致性缺口：底层的持久事件已经存在，TUI 没消费。

#### 后续目标与对账检查项

- [ ] fold `working-directory/change` 更新 `Model.cwd`
- [ ] header 工作空间段即时刷新
- [ ] `/status` 的 directory 显示最新值
- [ ] `@` 文件补全/mention 解析使用最新 cwd
- [ ] 回填/resync 重放同样恢复最新 cwd
- [ ] 测试：事件 fold、header/状态渲染、`@` 解析基准

---

### P-05 Goal 详情栏（◐ 只显示 phase）

#### fr-tui 当前事实

- fold：`model.rs:1883-1901` 只读取 `operation` 与 `data.goal.phase`，存入 `goal_phase`。
- 显示：`ui.rs:4331` footer 只追加 `goal <phase>`；complete 也不隐藏。
- 实际 payload（`fr-tools-builtin/src/goal.rs:302-430`, `goal_service.rs:799-816`）还包含：
  - `goal.objective`
  - `goal.phase`
  - `goal.blockedReason`（blocked 时）
  - `roundsStarted`、`createdAt`、`updatedAt`、`maxGoalRounds`
- 进程本地 `goal/activation-changed`（armed/disarmed）由 `fr-tools-builtin/src/goal_service.rs:712` 发出，但 TUI 未监听。
- 没有 goal 编辑/暂停/恢复/清除面板；这些通过 `/goal` 命令/工具面完成。

#### Claude Code TUI 对应行为

- Claude Code 没有独立 goal 面板；其多步任务规划/展示由 todo/task checklist 与普通对话承担。
- 此项的富状态展示可参照 dsh web 的 `GoalBar`（显示 goal glyph、phase、截断 objective，complete 不渲染，active/paused/blocked 有状态文案与操作），但这是 dsh/fr 自有的 goal 能力，不能伪称 Claude Code TUI 已有同名 panel。

#### 后续目标与对账检查项

- [ ] footer 或 dock 显示 goal objective（截断）+ phase
- [ ] blocked 时显示 blockedReason；有 rounds 时显示进度（如 `round N/M`）
- [ ] 按 §1.5 裁决：complete 后 strip 与 footer goal 段隐藏，`/status` 保留查看
- [ ] 如引入 activation，消费 `goal/activation-changed` 并区分 armed/disarmed
- [ ] 若做操作入口，至少支持与现有 `/goal` 对等的 pause/resume/edit/clear 或明确不做
- [ ] 测试：真实 goal payload fold、footer/dock 渲染、complete/blocked 状态

---

### P-06 Plan 模式/文档（◐ 只有 footer 标志与手动 overlay）

#### fr-tui 当前事实

- `plan/mode` 只取 `active`：`model.rs:1867-1869`。
- footer 只显示 `plan on`：`ui.rs:4328`。
- Plan 文档查看：
  - `/plan show` 从最新 `exit_plan_mode` 工具卡提取 Markdown，打开只读 overlay（`model.rs:2348-2390`、`ui.rs:6783` 附近）
  - plan-review 问题内 `Ctrl+P` 打开同一 overlay
- 没有常驻 plan 文档条/状态区；`plan` 投影中的 `pending` 也不显示（`fr-tools-builtin/src/plan_mode.rs:87-96` 的 wire view 有 `{active, pending}`）。

#### Claude Code TUI 对应行为

- 本次检索未发现 Claude Code TUI 有独立常驻的 “Plan panel/dock”；计划内容通过对话消息与审批交互呈现，`Ctrl+T` 只管理 todo checklist，plan mode 本身由权限/模式状态控制。
- 因此此项定位为“fr 已有 overlay 的发现性/状态完整性”问题，不是 Claude Code 同名面板缺口。

#### 后续目标与对账检查项

- [ ] plan 模式切换有清晰、持续的状态显示（至少 footer `plan on` 保留）
- [ ] 按 §1.6 裁决：本轮不引入 pending projection 读取；footer 保持 `plan on` + 既有 overlay 规格
- [ ] `/plan show` / `Ctrl+P` overlay 的发现性提示（help/状态区）
- [ ] 不把 plan 文档做成不必要的常驻大 dock（除非单独裁决）

---

### P-07 Workflow 运行态（✗ 事件未消费）

#### fr-tui 当前事实

- 事件发射：
  - `workflow/start`：`crates/fr-workflow-ptc/src/engine.rs:514`
  - `workflow/phase`：`engine.rs:874`
  - `workflow/agent-start`：`engine.rs:893`
  - `workflow/agent-end`：`engine.rs:922`, `1374`
  - `workflow/end`：`engine.rs:1385`
  - 常量定义：`crates/fr-wire/src/services.rs:3254-3264`
- TUI 的 `Model` 对 `workflow/*` 没有任何 fold/渲染；运行中只能看到外层 `workflow` 工具卡（通用 tool card 摘要与终态结果）。
- 后台 workflow 会登记为 owned job（kind `workflow`），但因为 P-02 的 job 面板不自动显示，后台 workflow 同样不可见。

#### Claude Code TUI 对应行为

- Claude Code 有 `/workflows` 入口：列出运行中和已完成的 dynamic workflow runs、当前 phase、已完成 agent 数量等；
- 后台 workflow 也计入 `/tasks` 与 footer 统一后台任务计数。

来源：
- [Claude Code Commands](https://code.claude.com/docs/en/commands)
- [Claude Code agents/parallel 文档（Running work / workflows）](https://code.claude.com/docs/en/agents)
- [Claude Code changelog（footer 统一计数覆盖 workflows）](https://code.claude.com/docs/en/changelog)

#### 后续目标与对账检查项

- [ ] 至少后台 workflow 在 P-02 job 面板可见并显示 kind=workflow
- [ ] 按 §1.7 裁决：实现 `/workflows` overlay（run 名称/状态/phase/agent 计数 + 详情 log），不新增常驻 strip
- [ ] workflow 结束后保留可查看的终态摘要（成功/失败/取消与原因）
- [ ] 测试：workflow 事件 fold、面板渲染、后台 job 行

---

### P-08 Schedule / 提醒（◐ 只有命令面）

#### fr-tui 当前事实

- 命令面已有：`/schedule [list|catalog|history|delete]`（`plugin_shell.rs:4267` `schedule_notice`；无 id 的 delete/history 打开选择器，`plugin_shell.rs:4219` 附近）。
- 没有任何常驻 UI：
  - 没有活跃提醒数量/摘要/即将触发时间；
  - descriptor 不监听 `schedule/changed`（`plugin_shell.rs:111-114`）；
  - `Model` 没有 schedule 列表字段。
- `fr-schedule/src/plugin_shell.rs:218` 会 emit `schedule/changed` 供客户端刷新，TUI 未接。

#### Claude Code TUI 对应行为

- Claude Code 的定时/计划任务（scheduled tasks）纳入后台任务计数体系，footer 统一计数覆盖 scheduled tasks；
- `/tasks` 用于查看/管理当前后台工作，包含相应条目（不同版本措辞/分组有差异，如 System tasks）。
- Claude Code 没有与 fr `/schedule` 完全同名的常驻 Automation 面板；fr 可把“活跃提醒可见性”作为自有面板增强。

来源：
- [Claude Code Commands](https://code.claude.com/docs/en/commands)
- [Claude Code changelog](https://code.claude.com/docs/en/changelog)

#### 后续目标与对账检查项

- [ ] 按 §1.8 裁决：footer 显示 `schedule N[ · next t]`，不新增长驻 dock；既有 `/schedule` 命令面保持
- [ ] 监听 `schedule/changed` 后刷新（无需重新 `/schedule list`）
- [ ] 临近触发/已触发/失败状态可辨识
- [ ] 保持 `/schedule` 命令面不回归
- [ ] 测试：事件驱动刷新、空列表、>N 条溢出、delete 后更新

---

### P-09 Terminal 会话（◐ 仅按需 overlay）

#### fr-tui 当前事实

- 只有 `/terminal [list|new|close|rename|<id>]` 命令面（`plugin_shell.rs:3396` 起）。
- attach 后以全屏 overlay 形式显示（`model.terminal` + `ui.rs:5603` `draw_terminal`），按需 100ms 轮询 attach 流。
- 没有：
  - 保留终端数量/列表指标；
  - 后台 terminal job 的自动面板（会落入 P-02）；
  - 多 tab/dock（PRD 既定不做的结构性能力，需与“显示缺失”区分）。

#### Claude Code TUI 对应行为

- Claude Code 的后台 shell 任务在 footer 计数，并在 `/tasks` 中列出、可 Enter 查看输出、`x` 停止；
- `!` shell mode 在前台/后台显示实时进度和输出，并支持 `Ctrl+B` 后台化；
- Claude Code 终端 TUI 没有 fr 这样的多终端 attach dock 概念；对应面板就是后台任务视图 `/tasks` + shell 输出。

#### 后续目标与对账检查项

- [ ] 后台/保留终端 job 进入 P-02 job 面板
- [ ] 按 §1.9 裁决：footer 显示 `terminals N`，attach overlay 补边框标题；不新增多 tab/dock
- [ ] 多 tab/分栏/dock 仍按 PRD 不做，不列入本轮缺口
- [ ] 测试：terminal job 事件/列表、attach overlay 不回归

---

### P-10 Workspace changes 标记（◐ 仅命令可见）

#### fr-tui 当前事实

- `workspace/changes` 事件只被折成 `ChangeMarker { seq, turn }`：`model.rs:1655-1663`。
- 只有 `/changes` 命令触发 `workspaceChanges SUMMARY/DIFF` 并打开 info panel/picker（`plugin_shell.rs:3235-3315`）。
- 时间线、header、footer 没有“最近 turn 修改了 N 个文件”的常驻标记。

#### Claude Code TUI 对应行为

- Claude Code 没有完全同名的常驻 changes panel；文件修改主要通过工具卡 diff / transcript 呈现（部分版本提供 diff 交互视图）。
- 此项是 fr 自有 `/changes` 能力的发现性增强，不是 Claude Code 同名 panel 的直接对标。

#### 后续目标与对账检查项

- [ ] 按 §1.10 裁决：footer 显示 `changes N`（summary total>0 时），不新增常驻面板
- [ ] `/changes` 仍能查看 summary/diff
- [ ] 无 marker 时不伪造空摘要（现有不变量保持）
- [ ] 测试：marker 出现/清除、无 changes 提示

---

### P-11 Sandbox / 审批策略状态（◐/✗）

#### fr-tui 当前事实

- footer 显示 `mode <preset>`（`ui.rs:4323`），fold 的来源是 `permission/preset`（`model.rs:1908-1912`）。
- TUI 不 fold：
  - `sandbox/mode`（`fr-sandbox/src/policy.rs:27` 定义，durable log-only）
  - `approval/policy`
- 因此当实际生效的 sandbox mode / approval policy 与 preset 名不能一一对应，或运行期发生了 override 时，用户无法从 TUI 确认实际策略。

#### Claude Code TUI 对应行为

- Claude Code TUI 把权限模式作为核心可见状态：`Shift+Tab` 循环切换权限模式，界面/状态提示当前模式；审批权限提示本身也是 modal 流程的一部分。
- 具体文案与展示位置随版本变化，但对账基线应是：**当前生效的权限/沙箱策略在界面上可辨认，而不只是一个可能过时的 preset 名**。

来源：
- [Claude Code Interactive mode](https://code.claude.com/docs/en/interactive-mode)

#### 后续目标与对账检查项

- [ ] fold `sandbox/mode`、`approval/policy`（至少与 preset 不同的 override 时提示）
- [ ] 按 §1.11 裁决：footer 固定显示 `sandbox {mode}` / `approval {policy}`，`/status` 同步
- [ ] `/status` 同步显示
- [ ] Shift+Tab 切换 preset 后与实际策略一致
- [ ] 测试：事件 fold、footer/状态渲染、resume 回填

---

### P-12 Subagent 面板（✅ 已具备，作为 P-02 参照）

#### fr-tui 当前事实

- 运行中子代理固定 card：`ui.rs:4618-4685`（`render_delegation_card`，最多 4 行 + overflow，title `● subagents · N running`，hint `ctrl+r expand`）
- 完整面板：`ui.rs:4779-4962`（`Ctrl+R`，树形行、状态、耗时、usage、overflow、选择高亮、Enter 预览、i 中断、p 发消息）
- 数据来源：`subagent/start` / `subagent/end` bus 事件 + durable `subagent/catalog`（`model.rs:2594-2800` 附近）
- 当前不足（既有 `doc/tui_opt.md` G-25 记录）：预览不跟随实时、进度字段较窄等；但“是否存在面板”这一项为 ✅，不应重复算作本轮缺失。

#### Claude Code TUI 对应行为

- Claude Code 的后台 agent 在 footer 计数与 `/tasks` 列表中呈现，行含状态/摘要/耗时，可查看输出、停止、重新打开；
- Claude Code 没有与 fr `Ctrl+R` 完全同构的子代理树面板；fr 可保留自己更丰富的面板作为增强，但 **P-02 的 job 列表不应漏掉 background subagent/agent job**。

#### 后续目标与对账检查项

- [ ] P-02 的 job 面板显式覆盖后台 subagent/agent，至少显示 label/status/elapsed
- [ ] 子代理与普通 job 的交叉展示关系写清（例如在 job 面板显示 agent 行，或 footer 计数合并）
- [ ] 现有 Ctrl+R 面板不回归

---

## 4. 已核对、当前不属于缺失的显示面

为避免后续对账误报，以下内容已确认当前 TUI 有实现：

- **队列 pending 区**：已有最多 4 行、`Steering:` / `Follow-up:` 标签、完整文本预览、claimed 标记、overflow、`↳ Alt+Up to edit all queued messages` 提示（`ui.rs:443-499`、`model.rs:196-216`）；此前 `doc/tui_opt.md` G-07 的“单行预览”已不是当前状态。
- **Subagent**：运行中固定 card + `Ctrl+R` 面板（见 P-12）。
- **Compaction / Retry**：在 composer 上边框显示（`ui.rs:514-570`）。
- **审批 / 提问**：modal overlay（`ui.rs:6164` / `6888` 附近）。
- **Plan preview**：`/plan show` 与 plan-review `Ctrl+P` 只读 overlay（`ui/model` 已有）。
- **Footer 统计**：perm/(偏离或未知预设时)sandbox/approval/preset/plan/goal/ctx/↑↓/cache/cost/t/s/hit + route（`ui.rs:4493-4643`）。
- **Header**：品牌 + 工作空间（分支）+ 标题/首条 prompt 身份（`ui.rs:839-860`）。
- **Subagent panel 空态**：有 `No subagents — use the subagent tool to delegate.` 空态（`ui.rs:4791-4795`）。
- **Session title / model selection / agent preset**：均有 live fold 并进入 header/footer。

---

## 5. Claude Code 面板参考汇总

### 5.1 Todo / Task list（Checklist）

- 开关：`Ctrl+T`（也可通过 keybindings 的 `app:toggleTodos` 配置）。
- 位置：状态区（status area）；旧版实机表现为当前任务行下方列出 checklist。
- 量：一次最多 5 条；超出需用户询问 “show me all tasks” 或清空 “clear all tasks”。
- 状态：pending / in_progress / completed（TaskUpdate 另有 deleted）。
- 发现性：当前任务行带 `(esc to interrupt · ctrl+t to show todos)` 类提示。
- 持久性：展开状态 sticky；`--resume`/`--continue` 回到仍有任务的会话时恢复展开；任务跨 compaction 保留。
- 与后台任务分离：`Ctrl+T` 只切换 checklist；运行中的 shell/subagent 用 `/tasks`。

### 5.2 Background tasks（Footer + `/tasks`）

- 入口：
  - 模型主动 `run_in_background: true`
  - 用户对运行中 Bash/agent 按 `Ctrl+B`（tmux 连按两次）
  - 前台命令超时自动转入后台
- Footer：
  - 显示运行中后台数量（如 `1 shell` / `2 shells`）与 `↓ to manage` 类提示；
  - agent/task pills 在主会话 footer 持久显示；多非 teammate task 折叠成 summary pill，可横向滚动；
  - 新版统一计数覆盖 shells/monitors/MCP/agents/workflows/scheduled tasks。
- `/tasks`（别名 `/bashes`）：
  - 列出当前会话后台工作与已结束 subagents；
  - `↑/↓` 选择、`x` 停止、`Enter` 查看输出、`Esc` 关闭；
  - 新版包含 `System tasks` 分组、`Earlier in this session`；
  - MCP 后台任务、monitors、workflows、scheduled tasks 归入此体系。
- 输出：
  - 后台输出写文件，Claude 可读；`/tasks` 可查看；
  - `!` shell mode 前台显示实时进度和输出；
  - 较新版本支持运行中命令展开看 live output/timer。
- 完成通知：
  - 注入 `<task-notification>` 合成消息（task-id/tool-use-id/status/summary/result/usage/output-file 等），应作为任务通知卡呈现。

### 5.3 Workflows

- `/workflows` 列出运行中和已完成的 dynamic workflow runs、当前 phase、已完成的 agent 数等；
- 后台 workflow 计入统一后台任务计数/`/tasks`。

### 5.4 权限/模式

- `Shift+Tab` 循环权限模式，当前模式在 TUI 中可见；审批/权限请求以 modal 流程呈现。

---

## 6. fr 侧可用数据/接口备忘（供后续实现选型）

| 能力 | 可用接口/事件 | 现有 TUI 使用情况 |
| --- | --- | --- |
| Todo | durable `todo/write` 事件；`todos` 投影（`fr-tools-builtin` 注册 `todos` projection，view = state） | `todo/write` 已 fold；投影未直接读取 |
| Job 列表/生命周期 | `jobs LIST`(1001)；`LIFECYCLE_SUBSCRIBE`(1009)+`ROWS`(1010)；durable `job/registered`/`job/settled` | 仅 `/jobs` 调一次 `LIST`；事件未 fold；无订阅 |
| Job 输出 | `READ_AT`(1004)；`FOLLOW_OPEN`(1011)+`FOLLOW_POLL`(1012)；`KILL`(1005)/`WEB_KILL`(1013) | 仅 `READ_AT from:0` 一次；无 follow/poll |
| Job 元数据 | `JobView` 含 `kind`/`label`/`status`/`progress`/`detail`/`startedAt`/`finishedAt`/`output.{total,earliest,spillPaths}` | TUI 只解析 id/kind/label/status/progress/detail，且 render 不显示 kind/耗时/输出量 |
| Working directory | durable `working-directory/change {cwd}` | 未 fold |
| Goal | durable `goal/change`（objective/phase/blockedReason/rounds 等）；`goal/activation-changed` | 仅 phase；未监听 activation |
| Plan | durable `plan/mode {active}`；plan 投影 wire view `{active,pending}`；`exit_plan_mode` 工具卡 Markdown | 仅 active footer + 手动 overlay |
| Workflow | `workflow/start|phase|agent-start|agent-end|end`；后台 workflow 同时是 `kind=workflow` job | 均未 fold/显示 |
| Schedule | `schedule` 六法；`schedule/changed` 事件 | 仅命令面；未监听刷新 |
| Terminal | `terminals` browser 面；`terminal_send(run_in_background)` 落 job | 仅 `/terminal` overlay；后台 terminal job 走 P-02 |
| Changes | durable `workspace/changes {turn}`；`workspaceChanges SUMMARY/DIFF` | marker 已存，仅 `/changes` 时显示 |
| Sandbox/审批 | durable `sandbox/mode`、`approval/policy` | 未 fold；footer 仅 preset 名 |

---

## 7. 开发对账记录表

> 2026-12-19 已按 §1 完成实现并在本表填入单测/冒烟证据；状态用 `待办 / 进行中 / 已完成 / 裁决不做`。

| ID | 状态 | 实现提交 | 单测/合约证据 | 实机/冒烟证据 | 对账人/日期 | 备注 |
| --- | --- | --- | --- | --- | --- | --- |
| P-01 Todo checklist | 已完成 | 工作树待提交 | `fr-tui/tests/panel_parity.rs`：`todo_first_write_auto_expands_and_ctrl_t_collapses_to_strip`、`todo_panel_keeps_active_rows_visible_and_summarizes_overflow`、`narrow_todo_strip_keeps_counts_and_toggle_hint`、`todo_collapsed_choice_survives_resync_replay` | TestBackend 矩阵；tmux 探针受沙箱 fork Permission denied 阻塞 | agent / 2026-12-19 | 按 §1.1 自动展开/Ctrl+T strip/5 行+溢出/resync |
| P-02 Job 实时面板 | 已完成 | 工作树待提交 | `panel_parity`：`job_events_drive_strip_footer_sorting_and_settled_history`、`jobs_strip_shows_two_live_tokens_and_hidden_overflow`、`jobs_panel_supports_empty_stale_and_kill_alias`、`job_output_overlay_follows_pauses_and_reports_live_end`、`job_output_keeps_the_newest_5000_lines_and_marks_drops`、`resync_replays_settled_jobs_and_new_changes_marker_clears_footer_total`；`plugin_shell::tests`：`panel_worker_replies_update_jobs_follow_schedule_terminals_and_changes`、`panel_worker_helpers_fetch_job_follow_schedule_terminal_and_changes` | 后台 aux-worker（LIFECYCLE_SUBSCRIBE/ROWS、FOLLOW_OPEN/POLL、KILL）；tmux 受沙箱阻塞 | agent / 2026-12-19 | 排序、strip、footer、空态、stale、k/x、5000 行帽；Ctrl+B 未改（按裁决） |
| P-03 Job 完成通知 | 已完成 | 工作树待提交 | `panel_parity`：`job_completion_notice_renders_as_task_card_not_context` | TestBackend 断言 `Context · tool-jobs` 不再出现 | agent / 2026-12-19 | 2 行任务卡 + Ctrl+O 展开全文 + 缺 id/失败/killed 退化 |
| P-04 工作目录变更 | 已完成 | 工作树待提交 | `panel_parity`：`working_directory_change_updates_header_and_resync_keeps_last_cwd`；`plugin_shell::tests`：`ui_core_folds_working_directory_change_and_clears_stale_branch`、`working_directory_change_drives_file_completion_from_new_cwd` | 非 git 目录临时目录测试；`@` 完成读取 `core.model.cwd` | agent / 2026-12-19 | header/branch/status/mention 基准与 resync 一致 |
| P-05 Goal 详情栏 | 已完成 | 工作树待提交 | `panel_parity`：`goal_strip_shows_rounds_blocker_activation_and_hides_on_complete` | TestBackend 文案/隐藏断言 | agent / 2026-12-19 | active/paused/blocked/disarmed/complete；footer 兜底 |
| P-06 Plan 模式/文档 | 已冻结并验收 | 工作树待提交 | `panel_parity`：`plan_overlay_uses_the_frozen_title_and_footer`；既有 plan overlay 场景 | TestBackend | agent / 2026-12-19 | 不新增 dock；`Plan · title` 与冻结 footer |
| P-07 Workflow 运行态 | 已完成 | 工作树待提交 | `panel_parity`：`workflow_events_fill_list_detail_and_final_status`；`plugin_shell::tests`：`descriptor_listens_to_schedule_goal_and_workflow_events` | TestBackend overlay 列表/详情/空态/终态 | agent / 2026-12-19 | `/workflows` overlay + workflow 事件 fold；后台 workflow 走 jobs |
| P-08 Schedule / 提醒 | 已完成 | 工作树待提交 | `panel_parity`：`schedule_terminal_changes_and_sandbox_footer_segments`；`plugin_shell::tests`：`utc_instant_parser_matches_canonical_schedule_timestamps`、`panel_worker_helpers_fetch_job_follow_schedule_terminal_and_changes` | aux-worker 刷新；`schedule/changed` 监听 | agent / 2026-12-19 | footer `schedule N · next t`，≤5m warn，0 隐藏 |
| P-09 Terminal 会话 | 已完成 | 工作树待提交 | `panel_parity`：`terminal_attach_title_has_shell_name_short_id_and_detach_hint`、`schedule_terminal_changes_and_sandbox_footer_segments`；worker terminal count 测试 | 既有 terminal 单测全绿；后台 pty-send 走 P-02 | agent / 2026-12-19 | 冻结边框标题 + width≥50 detach hint + footer terminals N |
| P-10 Workspace changes 标记 | 已完成 | 工作树待提交 | `panel_parity`：`schedule_terminal_changes_and_sandbox_footer_segments`；worker changes SUMMARY 测试；既有 `/changes` 单测全绿 | TestBackend + 既有文件/picker/diff 测试 | agent / 2026-12-19 | marker 驱动后台 SUMMARY，仅 total>0 显示 footer |
| P-11 Sandbox / 审批策略状态 | 已完成 | 工作树待提交 | `panel_parity`：`sandbox_and_approval_events_fold_live_and_resync_last_wins`；`plugin_shell::tests`：`status_notice_shows_sandbox_approval_and_complete_goal` | TestBackend 顺序/颜色模式断言 | agent / 2026-12-19 | footer 固定顺序 + `/status` 同步 + last-wins |
| P-12 Subagent 面板（基线） | 基线保持 + jobs 覆盖 | 工作树待提交 | `panel_parity`：`background_subagent_job_row_is_covered_by_the_jobs_panel`；既有 `the_fixed_subagent_card_shows_running_delegations`、`subagent_*` 测试全绿 | TestBackend | agent / 2026-12-19 | Ctrl+R/card 版式未回退；后台 subagent job 行进入 jobs 面板 |

**实现回执（2026-12-19）**

- 代码：`crates/fr-tui/src/{model,ui,keys,plugin_shell,details,search,terminal_view}.rs`，新增 `crates/fr-tui/tests/panel_parity.rs`；合约 `specs/generated/task-req-fr-tui-tui.spec.md` 增补冻结决策与 27 个新场景。
- 测试：`cargo test -p fr-tui` 全绿（454 lib + 21 panel_parity + 85 scenarios）；`cargo clippy -p fr-tui --all-targets -- -D warnings` 通过；`cargo fmt --all -- --check` 通过。
- 合约：`agent-spec lint` 通过；`agent-spec lifecycle` 379 场景中 372 passed / 7 failed（7 个均为既有 tmux smoke 家族，本机 `tmux new-session` fork Permission denied 的沙箱阻塞，非本切片回归），回执 `/tmp/tui-lifecycle2.json`。
- 全量门：`FR_DSH_SOURCE=... ./scripts/check.sh` 的 `cargo build --workspace`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings` 通过；`cargo test --workspace` 停在既有 `headless_run::a_real_tty_without_a_task_reports_the_usage_error`（`failed to create pseudo-terminal: Permission denied`，沙箱 PTY 阻塞，隔离复跑同因）；`RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`、`cargo test -p fr --test tui_entry`（4 passed）与知识三门（lint-knowledge / requirements graph / plan）均单独通过。
- 实机冒烟：本机 `tmux new-session` 返回 `create window failed: fork failed: Permission denied`（沙箱限制），按 §1.13“条件允许时”记录为阻塞；TestBackend 宽度×高度×ColorMode 矩阵已覆盖 `120/80/60/40/24` × `30/24/12/8/6` 与 tight 退化。

---

## 8. 证据索引（代码）

> 本节保留审计当日的代码行号基线；实现后的文件位置与测试证据以 §7 为准。

### TUI

- `crates/fr-tui/src/model.rs`
  - `1028` / `1336`：`cwd` 字段与初始化
  - `1414` / `1426`：`task_panel` / `job_panel` 默认 false
  - `1655-1663`：`workspace/changes` marker
  - `1867-1869`：`plan/mode`
  - `1883-1901`：`goal/change` 只取 phase
  - `1905`：`todo/write`
  - `1908-1912`：`permission/preset`
  - `1985`：`apply_todos`
  - `2348-2390`：`latest_plan`
  - `3606` 起：`split_user_message`
  - `2594-2800` 附近：subagent bus/catalog fold
- `crates/fr-tui/src/ui.rs`
  - `443-499`：queue band（Steering/Follow-up/Alt+Up）
  - `527-570`：`activity_base_text`（运行中仅显示工具名/耗时）
  - `723-727`：task panel 渲染条件
  - `734-738`：job panel 渲染条件
  - `931-944`：docked 面板调用
  - `2910-2926`：`context_lines`（Context 默认折叠）
  - `4228-4237`：`workspace_label` 取 `model.cwd`
  - `4315-4440`：`footer_lines`
  - `4618-4685`：running delegation card
  - `4687-4731`：`render_task_panel`
  - `4779-4962`：`render_subagent_panel`
  - `4965-5014`：`render_job_panel`
- `crates/fr-tui/src/keys.rs`
  - `579-582`：Ctrl+T 切换 task panel
  - `632-635`：Ctrl+B 为光标左移
  - `1441-1465`：job 面板按键
- `crates/fr-tui/src/plugin_shell.rs`
  - `111-114`：descriptor listen 集合
  - `2847-2889`：`fetch_jobs` 一次性 LIST
  - `2892-2926`：`fetch_job_output` 一次性 READ_AT
  - `2943-2966`：`/jobs` 命令
  - `3235-3315`：`/changes` 命令
  - `3396` 起：`/terminal` 命令
  - `4219` 附近 / `4267`：`/schedule` 命令面
  - `7172-7186`：JobShow / JobKill 处理

### 领域/服务侧

- `crates/fr-tools-builtin/src/tools.rs`：模块文档说明 foreground call 也是 job-backed
- `crates/fr-tools-builtin/src/job_tools.rs:990-1005`：`tool-jobs` 完成通知消息
- `crates/fr-shell/src/jobs_local.rs:1326,1382`：`job/settled`、`job/registered` append
- `crates/fr-shell/src/jobs_types.rs:244-297`：job 事件数据结构
- `crates/fr-wire/src/services.rs:1296-1365`：`jobs` 服务方法与生命周期/输出跟随接口
- `crates/fr-working-directory/src/wire.rs:15`、`outbound.rs:202-213`：`working-directory/change`
- `crates/fr-tools-builtin/src/goal.rs:302-430`、`goal_service.rs:712`：goal change/activation
- `crates/fr-workflow-ptc/src/engine.rs:514,874,893,922,1374,1385`：workflow 事件
- `crates/fr-wire/src/services.rs:3254-3264`：workflow 事件常量
- `crates/fr-schedule/src/plugin_shell.rs:218`：`schedule/changed`
- `crates/fr-sandbox/src/policy.rs:27`：`sandbox/mode`
- `crates/fr-tools-builtin/src/plan_mode.rs:87-96`：plan wire view `{active,pending}`

---

## 9. 参考链接（Claude Code，2026-12-19 检索）

- [Claude Code Interactive mode](https://code.claude.com/docs/en/interactive-mode) — Ctrl+T/Ctrl+B、task list、background Bash、shell mode
- [Claude Code Tools reference](https://code.claude.com/docs/en/tools-reference) — Bash timeout / background commands / result wording
- [Claude Code Commands](https://code.claude.com/docs/en/commands) — `/tasks`（`/bashes`）、`/workflows`、并行工作说明
- [Claude Code changelog](https://code.claude.com/docs/en/changelog) — footer 后台统一计数、运行中输出相关修复、System tasks/任务提及
- [Track todos - Claude Code Docs](https://code.claude.com/docs/en/agent-sdk/todo-tracking) — Todo/Task 工具生命周期与模型可用性说明
- [Claude Code agents/parallel](https://code.claude.com/docs/en/agents) — 后台任务/agent view/workflows 检查入口
- [GitHub issue #6654](https://github.com/anthropics/claude-code/issues/6654) — Ctrl+T checklist 实机示例、sticky 展开行为
- [GitHub issue #69306](https://github.com/anthropics/claude-code/issues/69306) — footer `· N shell` 与后台 shell 状态观察
- [muellerei/task-line](https://github.com/muellerei/task-line) — 社区 mod，记录 Claude Code 终端只在 footer 计数和 `/tasks` 显示后台任务，以及 todo 行样式
- [DeepWiki Background Task UI](https://deepwiki.com/rshu/claude-code/6.3-background-task-ui-and-navigation) — footer pills / BackgroundTaskStatus 组件观察
- [simonw/claude-code-transcripts issue #99](https://github.com/simonw/claude-code-transcripts/issues/99) — `<task-notification>` 后台完成消息形态
- [Omniscio: Claude Code background tasks](https://omniscio.com/guides/claude-code-background-tasks) — footer 计数与 `/tasks` 按键实机观察

> 备注：Claude Code 版本迭代很快，具体图标、文案、footer 分组和模型是否默认启用 todo 工具会变化；后续对账时以当时官方文档 + 实机版本为准，本文记录的是 2026-12-19 的检索基线。
