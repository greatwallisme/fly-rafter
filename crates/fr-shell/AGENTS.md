# fr-shell（crates/fr-shell/）

shell 执行 seam、受管范围 subprocess 服务与后台 job 注册表（dsh shell/bash-local/bash-sandbox/pwsh/subprocess/jobs 等一 crate）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）；支持 `plugin` feature（默认开）隔离 DSO 导出符号。
- provide：`shell`, `subprocess`, `jobs`, `terminals`（一个导出表，四分带：subprocess 低带、jobs 1000+、shell 2000+、terminals 3000+）。`terminals` 的 3011/3012 是侧栏 Agent 终端后端注册/注销（`terminal-panel` 插件经此把配置落到同 crate 后端），4000+ 浏览器带含 4012 `handBack` 与 4013/4014 整名单 watch（`watchOpen`/`watchPoll`，dsh `terminal/watch`）。
- inject：`session-persistence`, `sandbox`, `sandbox-policy`, `tools`；optional（ABI v11）：`working-directory`（侧栏低层 spawn cwd 的当前提交目录读取，缺席回落持久化头）。
- listen：`session/disposed`（按 owner 清理 PTY/浏览器终端）、`workspace/session-activity`/`workspace/session-stop`（job family archive admission：owned running/stopping 作业报告与按 `session stopped` 停止）。

## 关键文件

- `src/plugin_shell.rs` — 激活：声明两个 durable job 生命周期事件、装配 registry 与 executor；任一拒绝 fail-closed。激活行三组键（jobs-local / `bash-local` / 终端后端）经 `RowConfig` 落到对应结构，键缺席回落烘焙值。
- `src/service.rs` — wire 服务入口与 DTO/ShellService 状态；四分带实现位于 `src/service/{service_shell,service_jobs,service_subprocess,service_terminals}.rs`，有界等待门 `ms_checked` 在 `src/service/wait.rs`，测试在 `src/service/tests.rs`；jobs 1014–1017 为外部生产者面（register-external/append/progress/settle，供 workflow 后台运行，PRD 19.2 条 140）。
- `src/executors.rs` — 四种 dsh executor 变体合一执行模型。
- `src/subprocess.rs` — 进程 plumbing：完整 spawn（含 Pipe 原始流）、per-stream stdio、tail-keep 与私有 spill 文件、ManagedProcess/OutputSource trait。
- `src/remote.rs` — 行键 `execution-backend: ssh` 的远程桥：subprocess spawn、collect 输出镜像与 bounded wait 轮询；`execution-backend: ssh` 且 terminal-backend 挂载时以 `RemoteTerminalBackend` 经 `subprocess-ssh` terminal 100–109 驱动远端 PTY（PRD 19.2 条 141(g)/145）。
- `src/jobs_local.rs` / `src/jobs_types.rs` — 内存 job 注册表与 client-safe 视图。
- `src/jobs_archive.rs` — workspace archive admission 的 job family 读写（精确 owner 过滤、producer 拒绝继续、waterfall 前置）；测试在 `src/jobs_archive_tests.rs`。
- `src/ring.rs` / `src/pump.rs` — 有界输出环与 registry 拉取泵。
- `src/shell_types.rs` — 执行请求/结果与首因分类。
- `src/terminal*.rs` — PTY 原语、持久 shell 后端、有界滚动缓冲、控制序列清洗、终端注册表与会话状态机；`LocalPtySession` 经 `TerminalSessionHandle` 统一本地 `TerminalHandle` 与 `RemoteTerminalHandle`（远端 monitor 轮询 done/read、reader 喂 pump、write/resize/inspect/signal/terminate 透传）。`terminal_browser` 直接持有 `LocalPtySession` 承载用户与 Agent 侧栏终端（`origin`/`control`/`agentReleased`/`sandboxMode`、typed 首键接管、handBack、closeOrRelease 语义），`terminal_browser/agent.rs` 是 `AgentTerminal` 句柄；`terminal_panel`（`config.rs`/`backend.rs`/`session.rs`）是 `terminal-panel` 注册的侧栏后端（配置校验、shell/沙箱/HISTFILE、startup/send 阈值、策略变化 `POLICY_CHANGED` 拒绝），后端状态由 `terminals` 3011/3012 注册；`TerminalBackendSession::control()` 透传到 3000 带快照。
- `src/inspect.rs` — Linux `/proc` 进程检查。

## 数据流与状态机

- dougong 实例锁覆盖整次 wire 调用：任何 handler 都不得无界阻塞；spawn 立即返回，等待由消费方按有界 slice 调用驱动。
- `shell` start 把命令注册为 job 并绑定进程输出源；pump 以有界节奏把流抄入 ring，producer 结算后再 drain 一次。
- ring 以绝对字节偏移存 chunk；head eviction 不移动已分配偏移；从任意偏移可非消费读取。
- PTY：就绪需三证据状态机；控制序列清洗带跨 chunk carry。
- `terminals` 的 `sendWait` 完成应答显式 `settled:true`，超时的有界切片为 `settled:false`；`sendRead` 经 registry 的当前 active 读取 settled 快照，下一次 start 替换引用，保证 persistent shell 跨调用连续执行。

## 失败路径与不变量

- 禁止在 handler 内无界等待；所有等待必须有界、可取消。
- job 输出环必须保留 producer 结算后的全部字节（bounds 内），不得丢尾。
- 终端会话语义：写/读/清洗/滚动缓冲均按 owner 隔离。
- teardown join run/pump 线程；watcher/PTY 线程经 settle/close 栅栏等待退出（未逐一线程 join）。confinement 经 `'sandbox'`，默认策略经 `'sandbox-policy'`。
- spill 文件的生命期是「要么被消费者读走，要么被删除」：`discard_spill` 关闭并 `unlink`（不只清字段，否则留下至多 `max-spill-bytes` 的孤儿文件），私有 spill 目录经 `host_exit::register_cleanup` 在进程退出 `rmdir`（dsh `process.once('exit')` 同形）。

## 测试与合约

- `cargo test -p fr-shell`（executors/ring/jobs_local/service/terminal 单测；subprocess/pump 无独立单测，经执行链间接覆盖）。
- `tests/spill_cleanup.rs`：spill 生命期两条（超帽丢弃不留孤儿 / 上限内保留可读文件），按私有目录文件普查断言而非只看 `spill_path`。
- 集成：`cargo test -p fr-shell` 的 `config_defaults` / `residue`。
- 主合约：`task-req-fr-builtin-tools-requirement.spec.md`（shell 工具/PTY 面）；subagent 相关面见 subagent 合约。

## Phase 10.6 终端运行时细节

- `BrowserTerminals` watch 代际：`watch_open` 以当前 `list(sessionId)` 为开场并记录名单/修订（流 id `term-watch-<uuid>`）；`watch_poll` 在名单变化时发一帧完整 `WebTerminalInfo[]` 并推进修订，未变静默；`dispose_all` 将活代际标 closed，下一次 poll 答 `closed:true` 后移除；未知代际报 not open。
- `panel_working_directory`：优先经可选 `working-directory#get` 读运行期提交目录，失败回落 `session-persistence#persisted-list` 头 `cwd`，最后回落进程当前目录；descriptor 增 `"optional":["working-directory"]`。

## Phase 10.5 流式管道

- wire stdio 输出模式新增 `"pipe"`（`WireOutputPlain::Pipe` → `OutputMode::Pipe`），spawn 后 raw child pipe 由 `output::PipeChannel`（`src/output.rs`，与 `OutputCollector` 同模块；单块 64 KiB、消费取走才读下一块的有界背压）承接；`retire_subprocess`/`dispose` 关闭通道以唤醒等待中的读线程。
- `subprocess` 面新增 method 11 `readStream`（`{handle, stream, timeout_ms}` → `{data: base64, eof}`）：首次调用取走 raw pipe 并启动读线程，等待至下一块/eof/超时；未以 pipe 模式 spawn 的流答 `handle <h> has no streamed <stream> stream`；`execution-backend: ssh` 时经 `serve_remote_subprocess` 透传 method 11 给 `subprocess-ssh`。
