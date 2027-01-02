# fr（crates/fr/）

Fly Rafter 宿主二进制：装配器 + 事件泵 + 入口分发；宿主对 agent 循环零感知。

## 形态与契约

- 形态：宿主 bin（`src/main.rs`）+ rlib（供集成测试驱动真实装配）。
- 装配链：`compile_stage`（内部：`fr-config::load_stack` → compose → manifest 合并 → `compile_to_loader_doc` → 入口 facts 烘焙）→ dougong loader reconcile。
- 入口分发：`headless` / `tui` / `acp` / `sdk` 四个入口插件，经真实 cdylib 工件装载；宿主不 provide 任何领域服务。

## 关键文件

- `src/main.rs` — CLI 根面：`dump-config` / `dump-config-schema` 与入口分发。
- `src/assembly.rs` — boot 装配面（层序、组合、facts 烘焙、编译）。
- `src/manifest.rs` — 第一方装载清单行 `{id, name, config}`；`source`/`isolate` 由 fr-config 编译期生成（第一方一律 dylib）。
- `src/pump.rs` — 事件泵：drain fr-session 的 outbound mirror lane 并重发为 `session/*` 内核事件；插件间投递由内核按 descriptor listen 表完成。
- `src/reconcile_bridge.rs` — 运行期装配 reconcile 桥（Phase 10.4）：in-process `fr-reconcile-bridge` 插件监听 waterfall `fr/assembly/reconcile`，在共享 `tokio::sync::Mutex<Reconciler>` 上按 profile patch 重编译（`compile_live_config`：同 boot compile_stage + 必需行审计/必需槽位存在性守卫）并 `replace` + `apply` 脏树，等待 inserted/updated 行有界 Active；成功回 `{inserted,updated,retired,unchanged}`，失败回错误文本（pluginManager 据此给 applied/failed）。shutdown 先 dispose 桥再 retire 树，防止关停期再挂载。
- `src/lane.rs` — current-thread runtime 上的阻塞内核交互必须走该 lane（禁止占住 runtime driver 线程）。
- `src/signals.rs` — 信号面：SIGINT→130、SIGTERM→0；handler 在 serve 首 poll 注册，boot 窗口走进程默认处置。
- `src/diagnostics.rs` — 启动诊断（PRD 18.1）：致命 boot 错误 stderr 单行摘要 + 完整报告落 `$FR_HOME/logs/`。
- `src/tui_redirect.rs` — TUI 早接管：插件激活前捕获原 stderr 渲染描述符并把 fd 2 重定向到 `$FR_HOME/logs/tui-*.log`（经 `FR_TUI_RENDER_FD` / `FR_TUI_DIAGNOSTICS_LOG` 交给入口插件），boot 返回时恢复 fd 2；`boot_status()` 以保留的终端描述符建单行启动状态（列宽经 TIOCGWINSZ，非 tty 回落 80），构建失败回 `Err(reason)` 由 main 在 fd 2（此时即 tui 日志）点名后静默继续。
- `src/boot_progress.rs` — join 观察面：`BootSnapshot`/`BootSlot`、`BootProgress` trait（`report`/`finish`）、`FinishOnDrop` 守卫（join 前致命与信号取消时 drop 即 `finish` 一次，`boot_observed` 在 join 运行器收尾后解除）与 TUI 的 `TerminalStatus<W>`（超 1.5 s 宽限后原位刷新一行、按保守显示列宽截断（非 ASCII 计 2 列）、未变不重写、finish 擦除；终端写失败点名一次且不缓存为已显示）。
- `src/exit_watcher.rs` — in-process 监听插件：听 `headless/exit`、`tui/exit`、`acp/exit`、`sdk/exit`（均为 `{code}`）并触发有界关停。
- `src/logging.rs` — 内核日志级别过滤（headless 默认只出 warning/error）。

## 数据流与状态机

- boot：解析 argv（`--profile`/`--patch` 先于首个非旗标 token）→ `compile_stage`（装载/组合/编译/facts 烘焙）→ loader 装载并 join 收敛（两阶段：必需行先各拿满 30 s deadline，非必需行再共享一个 2 s 绝对窗口终点；`observed_join` 每 500 ms 向观察者投递快照，结束 `finish` 一次；join 前致命或信号取消经 `FinishOnDrop` 守卫同样 `finish` 恰好一次）→ exit 守望 + 入口 facts 中继（入口插件开始执行）→ 事件泵 → serve。
- 退出：runner 经 `headless/exit {code}` emit 请求退出；`exit_watcher` 送入关停通道，`serve_until_shutdown` 在信号与退出通道之间 select。
- 运行期 reconcile：`LiveTree.reconciler` 为共享锁持有的 `Reconciler`（bridge 监听器与 shutdown 共用）；bridge 经 `FiberHandle::dispose` 在 retire 前摘除。
- 启动事实：app argv 快照与 model facts 烘进入口插件行 config，再由插件自 provide 的 startup 服务在 boot 窗中继回插件。launcher 在 layered env 装载后、runtime 创建前写 `FR_PROFILE` / `FR_PROFILE_DIR` 进程事实（settings/plugin-inventory/agent-preset 读取；`.env` 同名值被 launcher profile 覆盖）。
- 定向事件路由（Phase 10.7）：`session/event-projection` 的 `turn/end` data 保留 `reason`（goal-round-driver 消费）；`turn/start`/`turn/end`/`session/title` 追加 `session/event-auto-resume` 完整事件行（auto-resume 消费）；无消费面事件只走 `session/event-count`；缺 `event` 对象的畸形记录退化为 count 行且不 panic。

## 失败路径与不变量

- 致命 boot 错误：stderr 单行摘要 + `$FR_HOME/logs/startup-<时间>-<uuid>.log` 全量报告（警告头逐字）后 exit 1。
- 信号退出码固定：SIGINT 130、SIGTERM 0。
- 仅必需槽位（agent-loop 与当前入口）缺失/ABI 不匹配 fail-loud；其余槽位 stderr 警告后继续（PRD 6.3）。必需行 join 时非 Active 按 deadline fail-closed（`agent-loop: slot did not activate: <state>`），与非必需行的停泊无关（2026-12-27）。e2e 依赖先 `cargo build --workspace`。
- 宿主不得 provide、不得直接驱动 agent；所有跨插件行为经内核事件与服务面。

## 测试与合约

- `cargo test -p fr`（18 个集成测试文件：headless_run / subagent_send_e2e / host_boot / provider_wiring / tui_entry / acp_flow / sdk_flow / ptc_run / mcp_run 等）。
- e2e 前置：`cargo build --workspace`（真实 cdylib 工件）、`FR_DSH_SOURCE`（帮助与提示词抽取）。
- 主合约：`task-req-fr-headless-headless.spec.md`（宿主 boot 链）；其余入口契约见 tui/acp/sdk spec 的宿主边界行。
