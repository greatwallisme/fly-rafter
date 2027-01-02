# fr-session-auto-resume（crates/fr-session-auto-resume/）

会话自动续跑插件（dsh `@deepseek-ai/dsh-session-auto-resume` Host 半 1:1）：给运行中 Turn 的普通会话写 running 标记，Host 重启后恢复并续跑被中断的会话（上一次进程未 settle 时先经恢复卡片询问），保存每次运行的成功/失败报告。

## 形态与契约

- 形态：cdylib 插件（ABI v11，可选行：web bundle `id: session-auto-resume` `disabled: true`）。
- provide：`sessionAutoResume`（`session_auto_resume` wire 模块：describe 0 / fold 1 / watch-open 2 / watch-poll 3 / decide 4）。
- inject（静态边）：`storage-domain`、`session-projections`、`session-persistence`、`agent`、`session-title`。
- listen：`session/event-auto-resume`（Phase 10.7 定向面：只承载 `turn/start`、`turn/end`、`session/title` 完整事件行；序列监听回显原载荷；不再订阅全量 `session/event`）。
- grant：setup 先 `grant("session-projections","sessionAutoResume")`（投影 relay 调 fold）；再尝试 `grant("webApi","sessionAutoResume")`（`STATUS_INACTIVE` 视为 webApi 尚未提交，转后台重试线程按 10ms→250ms 退避持续重试直到授予或 teardown 停止；其它拒绝拒绝激活）。`fr-web-api` 不静态 inject 本服务，可选性靠该 grant 与 `gateway/internal` 降级。
- 配置（kebab 键，fr-schema 同源，缺省取自 dsh Config）：`policy=resume`、`unsettled-policy=ask`、`settle-ms=60000`、`concurrency=2`（≥1）、`selection-limit=10`（≥0）。

## 关键文件

- `src/domain.rs` — 持久形状（`RunningMarker`/`RunReport`/`ReportItem` 严格严格解码）、`session_auto_resume` 域常量、`CONTINUATION_TEXT`/`UNFLUSHED_CODE` 逐字常量、`TurnState` 投影与 `apply_turn_event`/`fold_turn_events`/`was_interrupted`、`Config::from_value`（kebab 键）。
- `src/driver.rs` — 核心状态机：`Seams` trait；`Core::start`（写 startup `settled:false` → 载入 runs → 扫描 markers 应用策略：live running 跳过、awaitingDecision+resume 改 ask、off 删标记、ask 置 awaitingDecision）与 `Core::shutdown`；`observe` 快路径（仅改内存并入队 marker 写；`turn/start` 移出 awaiting/queued 或记 continued、`turn/end` 除 aborted+disposed 外删标记、`session/title` 更新缓存）；`decide`（resume/dismiss/acknowledge 状态门与写入队列）；协调线程（最多 concurrency 个恢复线程 + settle 截止时间）；`restore_worker` 结果映射（skipped/finished/unarmed/delivered/unsaved/not-found/failed）；`watch_open/watch_poll` 整视图与版本游标；`fold_turn_state_payload` 投影 fold 端点。
- `src/outbound.rs` — `WireSeams`：storage-domain 两阶段 open 快照解码（`decode_domain_snapshot`，严格校验行、非法即 REFUSE）、marker/run/settled 写、agent live/status/resume（persisted-list 存在性 + origin 检查 + persisted-request-header 路由 + not found 映射 + `session/writer-held` 归类为 `ResolveError::Coded`；`classify_resume_refusal`）、本地日志折叠 `turn_state`（`read_live_log_filtered` → 非 live 回退 `read_cold_log_filtered`，不走 projection relay 避免回调自身）、`session-title#get`、`session-read` 头部 origin、`followup`、`flush`（`participated` → ack 布尔）、`decode_config`（fr-schema 复验）。
- `src/plugin_shell.rs` — C-ABI 壳：descriptor、setup 装配（配置、grant、投影注册 `sessionAutoResumeTurn` stateVersion 1 host-only fold、domain open/commit、Core::start；失败时 REFUSE/CLOSE 并拒绝激活）、call 分发（describe/fold/watch-open/watch-poll/decide）、`session/event-auto-resume` 监听（解析后交 Core.observe，回显原载荷）、teardown（Core 关停 join 全部线程后 CLOSE domain）。
- `src/plugin_shell/tests.rs`、`src/driver_tests.rs`、`src/domain_tests.rs` — 脚本化 vtable/Seams 测试（22 项）。

## 数据流与状态机

- 线程纪律：事件监听器与 inbound call 不持锁跨 require；跨插件调用只发生在 setup、plugin-owned 的 writer/coordinator/restoration 线程。writer 线程独占 marker/run/settled 写（FIFO，失败仅 warn，stopping 后拒绝新入队并排空已入队）；coordinator 在 stopping 时停止补位并等待 active==0；teardown 依次 join coordinator/workers/writer 后关闭 domain。
- settle：启动写 `settled:false`（失败拒绝激活）；`armSettle` 在需要时先写 false 再把 deadline 推到 now+settle-ms；到期由协调线程写 true；`arm_lock` 串行化 arm/fire。
- 恢复：queued→resuming→resolve agent→superseded 检查（stopping/continued/status=running）→读 turn 投影（`open`/`interrupted` 才续跑；`none`/`ended` finish 并忘标记）→armSettle（失败 unarmed）→followup `{role:user,id:uuid,content:[text],source:{kind:'session-auto-resume'}}`→flush（`participated:true` delivered；false/错误 unsaved + `SESSION_AUTO_RESUME_UNFLUSHED` 且标记保留）；失败除 `session/writer-held` 外删标记；`session/not-found` 忘标记无报告；成功/失败项落 `runs`（无终态项删除本 run 行）。
- watch 整视图 `{previousRun, selectionLimit, items, earlierRuns}`；poll 仅在版本大于游标时返回最新视图并推进游标；stopping 后 `closed:true` 且 watch-open 拒绝。

## 失败路径与不变量

- 存储域记录 schema 严格（marker 仅 `title?: string` 与 `awaitingDecision?: true`；run report `{startedAt:integer, items:[...]}`，未知键拒绝）；非法快照先 REFUSE 再拒绝激活。
- `header.origin=="subagent"` 的会话不写任何标记（origin 由 `session-read` 头查询并缓存；查不到时跳过 marker 写而不误写）。
- 恢复线程不得调用 `session-projections#state-of`（relay 会回折本服务 fold 端点，构成 reentrancy）；turn 状态一律本地折叠 `session/title`+`turn/start`+`turn/end`。
- 失败路径的 marker 删除/报告写经 FIFO writer；teardown 后据实关闭 domain（拒绝仅 stderr 告警）。
- 已知偏差见 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`（无运行期 loader 热重载/实验插件商店；Web 固定 zh 词典；Host 本地折叠替代进程内投影物化；启动扫描 marker 写同步/ watch-poll 整视图合并）。
- 跨进程写占用：`fr-session` 持久化层的 `SessionWriteLease`（flock）拒绝另一写者；`session-persistence#session-resume` 以 `session/writer-held: ` 前缀带出该拒绝，本插件归类为 `ResolveError::Coded { code: "session/writer-held" }`，保留 marker 并落 coded 失败报告。

## 测试与合约

- `cargo test -p fr-session-auto-resume`（22 项：domain 3、driver 13、shell 6；含 `session/writer-held` 归类与定向监听钉测）。
- 合约：`specs/generated/task-req-fr-phase10-session-auto-resume.spec.md`、`specs/generated/task-req-fr-phase10-7-goal-auto-resume-alignment.spec.md`。
