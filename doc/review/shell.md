# Shell 执行与进程管理子系统代码质量审核（fr-shell）

- 审核对象：`crates/fr-shell`（16 056 行：`service.rs` 2639 / `executors.rs` 2128 / `terminal_registry.rs` 1975 / `jobs_local.rs` 1812 / `terminal_session.rs` 1651 / `subprocess.rs` 1278 / `inspect.rs` 954 / `terminal.rs` 901 / `terminal_bash.rs` 873 / `plugin_shell.rs` 495 / `terminal_sanitize.rs` 335 / `jobs_types.rs` 297 / `ring.rs` 213 / `terminal_buffer.rs` 195 / `pump.rs` 111 / `shell_types.rs` 62 / 其余）
- 审核方式：**内联单遍全文阅读**（无 subagent，理由同 M06-M11）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/subprocess/subprocess-local/src/{spawn,output,index,process-inspector}.ts`、`packages/subprocess/subprocess/src/index.ts`、`packages/jobs/jobs-local/src/{index,ring,pump}.ts`、`packages/jobs/tool-jobs/src/index.ts`、`packages/shell/bash-local/src/index.ts`、`packages/terminal/terminal/src/index.ts`、`packages/terminal/terminal-bash/src/session.ts`、`packages/bundle/base/cordis.patch.yml`）+ 跨 crate 调用链（`fr-tools/src/service.rs`、`fr-tools-builtin/src/{search_core,terminal_tools,job_tools,plugin_shell}.rs`、`fr-lsp-stdio/src/plugin_shell.rs`、`fr-tools-builtin/src/terminal_tools.rs`、`fr/src/assembly.rs`、`fr-wire/src/services.rs`、`fr-schema/src/registry.rs`、`~/project/dougong/crates/dougong-abi/src/lib.rs`、`~/project/dougong/crates/dougong-dylib/src/lib.rs`）+ 三个可执行探针（`/tmp/fr-review/m12/pgrp_probe.rs`；`crates/fr-shell/tests/m12_{probe,chain}.rs` 临时集成测试，验证后删除；`m12_config_probe.rs` 的 FFI 探针，验证后删除）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍）
- 结论：**P0 一条，P1 五条，P2 六条，P3 三条**

  行为库的移植保真度在这一模块呈现两极。`ring.rs` 与 dsh `jobs-local/src/ring.ts` **逐行同构**（绝对字节偏移、head 逐出不动已分配偏移、`utf8_tail` 的续字节回退、`lossy = from < earliest`、`gapBefore` 只在整块被截时才置位）；`terminal_sanitize.rs` 的跨块 carry 状态机（`DiscardMode` 四态，含 `OscEscape` 的「反斜杠落在下一块」分支）是完整实现；`terminal_session.rs` 的 readiness 三证据状态机与 dsh `session.ts` 的 poller 臂序一致（deadline → prompt → probe → idle，中断栅栏在 cancel 后暂停一切 readiness 判定）；`subprocess.rs` 的 `OutputCollector`（spill 惰性开户、首溢补写全部已有 chunk、`total > spillMax` 即弃、失败降级只留内存尾巴）与 `output.ts` 的 `push`/`spillAll`/`readFrom`/`seal` 逐条对齐，连「spill 路径只在 open 成功后发布，故失败时 discard 不会 unlink 别人创建的文件」这条论证都保住了；`service.rs` 的四分带（subprocess 低带 / jobs 1000+ / shell 2000+ / terminals 3000+）与 `shell.start` 吸收 dsh bash 工具的 `startJob` 是同一条判例的正确落点（进程输出源闭包无法过 wire）。

  P0 是**一条被注释掩盖的符号反转**，已用两个独立探针实证；P1 五条覆盖一处安全方向的错误分类、一处与 M03 同族的「宿主机退出钩子零接线」、一处 owner 生命周期删除面零接线、一处 spill 文件全生命周期零清理，以及一处配置行整体丢弃（与 M10/M11 的 P0 同源，但本 crate 的失效面窄于那五个）。

> **修复状态（2026-11-19 复核）**：P0（`linux_group_has_live_members` 符号反转）已修（Phase 2）；
> P1-2 `terminate_for_host_exit` 与 P1-3 `dispose_owned` 已接线（Phase 7c/7d）；P1-5 行配置已接 `RowConfig`（Phase 4d）。
> **仍未修**：
> - ~~**P1-4 spill 文件零清理**~~ **已修（Phase 17b，2026-11-19）**：`discard_spill` 补 `unlink`，私有目录经
>   `host_exit::register_cleanup` 在进程退出 `rmdir`；集成测试 `crates/fr-shell/tests/spill_cleanup.rs` 两条。
> - **P1-1 `classify_runner_failure` 误分类**经复核仍成立（与 `permissions-sandbox.md` P1-5 同一缺陷，方向为安全），
>   尚未纳入 phase，待用户裁决「与 dsh 一致」还是修。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 一个工件 provide 四个服务（`shell`/`subprocess`/`jobs`/`terminals`）用一个导出表、按 artifact-unique 号段分带，是 PRD 4.5「单 crate 对位多 dsh 包」的正确形态；`service`（wire 面）/`executors`（执行模型）/`jobs_local`（注册表）/`terminal*`（PTY 五件套）职责不重叠；dsh 的四种 executor 变体（bash/pwsh × local/sandbox）折成「一种执行模型 + kind 选择器 + 沙箱包装」是正确的 Rust 化，比四个并行实现更短且不失语义 |
| 2 错误处理与鲁棒性 | 2 | `SpawnFailure` 的 `Invalid`/`Io` 二分保住了 dsh `isRunnerSpawnFailure` 依赖的错误形状（否则沙箱不得不用正则猜）；`GuardedSource` 用 `catch_unwind` 把 pull 源 panic 折成「源耗尽」；`recover()` 统一接管锁中毒。扣分于 P0：`range_alive`/`wait_for_exit`/`terminate` 整条链因符号反转而静默失效，且注释逐条论证了**反向**的语义 |
| 3 并发与资源 | 2 | `jobs_local` 的 condvar 等待（`settle` 的 `notify_all` 与每次状态变更配对）、`join_pump` 的「latch 先置位再 unpark」顺序、`ControllerGuard` 的 `Drop` 都是对的；`pump.rs` 的 `park_timeout` 循环在 release 后立刻做最后一次 drain。扣分于 P1-3（`dispose_owned` 零调用者 → PTY 会话随 owner 消失而泄漏到进程退出）与 P1-4（spill 文件零清理，见下） |
| 4 协议/序列化正确性 | 3 | `WireStdin` 的三臂 untagged（`"ignore"` / `{"data":…}` / `{"stream":true}`）、`TrueOnly` 对 `stream:false` 的拒绝、`js_number` 的 JS `JSON.stringify` 数值对齐都正确；`terminal_sanitize` 的 OSC/CSI 跨块 carry 完整。P2-1 经复核证伪（`dispose_all` 的终结语义与 dsh 一致，见下） |
| 5 API 与类型建模 | 3 | `SpawnSpec` 的「无默认值、每个处置与上限都显式」是 dsh `SubprocessSpawnSpec` 的精确投影；`OutputMode` 只在 wire 面接受 `inherit`/collect（`'pipe'` 是 dsh 的进程内能力，M1 无消费者）——这个「拒绝而非静默降级」的判断正确。扣分于 `SendSlot` 类型别名定义后未被使用（P3-1） |
| 6 可测试性 | 2 | 93 条单测覆盖 ring/pump/jobs/executors/service/terminal 六面，PTY 三件真机测试（echo roundtrip、TERM 阶梯清树、SIGKILL 前后台栅栏）质量高。**但 P0 所在的三条 liveness 路径零覆盖**：`linux_group_has_live_members` 的两个调用点都在 `#[cfg]` 分支里，而现有测试全部只走「直接子进程已结算」这一条 happy path |
| 7 文档与一致性 | 1 | 扣分最重的一维。`subprocess.rs:555-559` 的文档说「whether any live process still belongs to the POSIX process group」，实现却拿 `-group_pid` 去比 `/proc` 的正值 pgrp；`:760-768` 与 `:1206-1213` 的注释逐条论证了「直接子进程结算后观测 range 退出」的正确性，而这两处恰恰永远得到 `false`。**注释与实现相反，且注释写得比实现可信**——这是本轮唯一一处「读注释会让人放过缺陷」的地方 |

## P0（已实证）：进程组存活探针的符号反转，使整个受管范围（managed range）的终止阶梯失效

**位置**：`crates/fr-shell/src/subprocess.rs:559`（探针定义）、`:766`（`range_alive` 调用）、`:1209`（waiter 线程调用）

`linux_group_has_live_members(process_group_id: i32)` 遍历 `/proc/*/stat`，取第 5 字段（`pgrp`）与参数比较：

```rust
let Some(rest) = stat.rsplit_once(')').map(|(_, rest)| rest) else { continue };
let fields: Vec<&str> = rest.split_whitespace().collect();
// fields[0] = state (field 3), fields[2] = pgrp (field 5).
if let Some(pgrp) = fields.get(2)
    && let Ok(pgrp) = pgrp.parse::<i32>()
    && pgrp == process_group_id
{
    return true;
}
```

`/proc/<pid>/stat` 的 `pgrp` 永远是**正**的进程组 id。但两个调用点传的是 `-group_pid`：

- `:766` — `!linux_group_has_live_members(-self.state.group_pid)`
- `:1209` — `!linux_group_has_live_members(-wait_state.group_pid)`

负值永远不会等于任何正 `pgrp`，所以该函数**恒返回 `false`**，即「该组已无存活成员」。

**探针一**（`/tmp/fr-review/m12/pgrp_probe.rs`，裸 rustc）：起一个 `process_group(0)` 的 leader，同组内留一个 `sleep`：

```
leader pid=3750555 state=S ppid=3750554 pgrp=3750555
as written  (-3750555) -> false
positive     (3750555) -> true
kill(-3750555,0) == 0
```

同一进程组、同一时刻：正号探针答 `true`（组内有活成员），负号探针答 `false`。

**探针二**（`crates/fr-shell/tests/m12_chain.rs`，真实 `subprocess::spawn`，两条断言均 FAIL）：

```
terminate_must_reap_a_survivor_that_outlives_the_direct_child ... FAILED
  terminate() must reap survivor 3753691 even though the direct child already exited
wait_for_exit_reports_settled_while_a_survivor_holds_the_group ... FAILED
  the managed range still holds survivor 3753692, so wait_for_exit must not answer settled
```

后果链（三条互相加固）：

1. `spawn_waiter`（`:1209`）在直接子进程结算后观测「range 已退出」，于是 `range_gone.store(true)`。
2. `range_alive()`（`:766`）在同样的误判下返回 `false`，于是 `wait_for_exit()` 立刻答「已结算」，即使组内有活成员。
3. `terminate()`（`:701-705`）首行就是 `if self.state.range_gone.load(...) || termination_started.swap(...) { return; }`——`range_gone` 已置位，**阶梯线程根本不会启动**，存活的后代连 SIGTERM 都收不到。

dsh 的对应实现（`packages/subprocess/subprocess-local/src/process-inspector.ts:207`）返回三态 `boolean | undefined`：

```ts
export function linuxProcessGroupHasLiveMembers(processGroupId: number, ...): boolean | undefined {
  let entries: string[]
  try { entries = internals.readDir('/proc') } catch { return undefined }
  let matched = false
  for (const entry of entries) {
    if (!/^\d+$/.test(entry)) continue
    const stat = readLinuxStat(internals, Number(entry))
    if (stat?.pgrp !== processGroupId) continue
    matched = true
    if (!/^[ZXx]$/.test(stat.state)) return true
  }
  return matched ? false : undefined
}
```

调用处（`spawn.ts:228`）传的是**正**的 `pid`：

```ts
if (directSettled && platform === 'linux' && linuxGroupHasLiveMembers(pid) === false) return false
```

即 fr 多了一个取负，且把 dsh 的三态塌成两态（`undefined`「无法证明」在 dsh 里不等于 `false`，见 `fallbackOwner.alive` 的 `=== false` 严格比较）。

**为什么是 P0 而非 P1**：失效方向是**逃逸**而非误拒。`terminate()` 是 `subprocess` 面唯一的终止动词（`wire` method 4、`shell` 执行器的 kill 腿、`jobs` 的 `killByToolCall` 载体、`dispose()` 的关机腿全部经它），所以：

- 命令起了后台子进程后前台退出（`cmd & exit`，模型极常用）→ 后台进程永久逃逸，成为孤儿；
- `Dispose` 时 `handle.terminate(); handle.wait_for_exit(None)` 两者都是 no-op，**`dispose()` 的 `for handle in handles` 循环空转**，插件 teardown 声称「kills live subprocess ranges」而实际什么都没杀；
- 反过来 `wait_for_exit(Some(deadline))` 会在**第一次** 15 ms 轮询就返回 `true`（「range 已空」），于是 `subprocess wait` 的 wire 语义（`{"settled": true}`）在直接子进程退出后立即为真——这与 dsh 的 `waitForExit` 契约（等到整个 managed range 消失）相反。

**修法**：两处调用去掉负号（`linux_group_has_live_members(self.state.group_pid)`），并把返回类型改回 dsh 的三态（`Option<bool>`），调用点按 `== Some(false)` 判断。同时补一条「leader 先退出、组内留存活后代」的集成测试——本轮两个探针即为该测试的骨架。

## P1 五条

### P1-1 `classify_runner_failure` 的非门控签名把「命令自己打印 bwrap 字样」升级为 `sandbox_unavailable`

**位置**：`crates/fr-shell/src/executors.rs:1160-1170`（`stamp_sandbox` 的 runner 臂）与 `:952-965`（`result()` 的 fail-closed 拒绝）

```rust
let runner_failed = if self.inner.provider.lock()... .is_some() { ... } else {
    let line = classify_runner_failure(exit_code, &stderr_text, &facts.runner_failure_rules);
    if let Some(line) = line { *lock_runner_failure(inner) = Some(line); }
    lock_runner_failure(inner).is_some()
};
```

`classify_runner_failure`（`fr-sandbox/src/diagnostics.rs`）对 bwrap/seatbelt 用**签名-only**规则：stderr 里出现特定串即判定 runner 失败。这条规则本身与 dsh 一致（dsh `classifyRunnerFailure` 也是签名匹配），但 fr 把它用在了**所有**非零退出码上，且没有任何「该串必须出现在输出开头 / 必须伴随特定 exit code」的门。

后果：`bash -c 'grep -q bwrap: docs.txt'`、`echo 'bwrap: No permissions' >&2; exit 1` 这类命令会被判成 `sandbox_unavailable`，而该文案的补救建议（`fr_sandbox::seam::sandbox_unavailable_text`）是「放宽到 danger-full-access」——**误分类方向在安全上是坏的**：它把一个普通的命令失败包装成「沙箱坏了，请关掉沙箱」。

`result()` 的处置更硬：runner 失败时直接 `return Err(sandbox_unavailable_text(...))`，即把「命令退出码 1」变成「基础设施失败」。这与 M09 记入的 `fr-sandbox` 同族问题（非门控签名）是同一根因在 shell 执行器的第二次落点；建议同批修：给 `classify_runner_failure` 增加一个「runner 程序名必须出现在 argv[0] 或其路径」的前置条件，或在 fr-shell 这一侧要求 `facts.runner_program` 与 spawn 的实际 `argv[0]` 一致（该字段已存在且已填充，见 `SandboxFacts.runner_program`）。

### P1-2 `terminate_for_host_exit` 零生产调用者（与 M03 的 `final_drain` 同族）

**位置**：`crates/fr-shell/src/subprocess.rs:720`、`crates/fr-shell/src/terminal.rs:533`

dsh 的对应接线是**插件构造期注册的进程退出钩子**（`packages/subprocess/subprocess-local/src/index.ts:92-99`）：

```ts
ctx.effect(() => {
  const onHostExit = (): void => { this.terminateForHostExit() }
  process.prependListener('exit', onHostExit)
  return async () => {
    await this.disposeManagedProcesses()
    process.off('exit', onHostExit)
  }
}, 'local subprocess teardown')
```

即：正常 teardown 走 `disposeManagedProcesses`（等待 whole range 退出），而 `process 'exit'` 是那条**同步、无法 await** 的最后一跳，专门用来在事件循环已经关不上定时器时做 SIGKILL。

fr 的等价面是 `crates/fr/src/assembly.rs:790-799` 的关机看门狗：

```rust
let _watchdog = std::thread::Builder::new()
    .name("fr-shutdown-watchdog".to_owned())
    .spawn(move || {
        std::thread::sleep(SHUTDOWN_GRACE);
        std::process::exit(code.cast_signed());
    })
    .expect("the shutdown watchdog spawns");
let _ = shutdown_tree(live, code).await;
std::process::exit(code.cast_signed());
```

`shutdown_tree` 给 retire 的 grace 是 `SHUTDOWN_GRACE = 5s`（`:106`），超时后看门狗直接 `process::exit`。`ShellService::dispose`（`service.rs:614-628`）确实会 `handle.terminate(); handle.wait_for_exit(None)`，但它跑在 retire 任务里，**受 5 秒 grace 约束**；一旦超时，`process::exit` 发生，而此时 `terminate_for_host_exit` 从未被调用——被 TERM 阶梯（3 s grace，`ExecutorConfig.grace_ms`）挡住的后代就随进程退出成为孤儿。

`rg terminate_for_host_exit -g '*.rs' crates/` 只命中两处定义，零调用点。这与 M03 记入的 `pump::final_drain` 完全同形：**兜底机制写了、注释论证了它为什么必须在，但没有任何路径调用它**。

修法：在 `shutdown_tree` 的看门狗线程里、`process::exit` 之前调用 `shell` 服务的 host-exit 面（需要 wire 上新增一条方法，或在 `fr` 侧持有 `std::process::exit` 前的最后一个强制面）。注意 `terminals.dispose_all` 的正确性没有这条依赖（PTY 的 `terminate` 不走 `range_gone`），所以本条只影响 `subprocess` 面的后代。

### P1-3 `TerminalRegistry::dispose_owned` 零生产调用者：PTY 会话不随 owner 消失而关闭

**位置**：`crates/fr-shell/src/terminal_registry.rs:877`（定义）、`:1822`/`:1839`（仅两个测试调用者）

文档明确写了接线义务（`terminal_registry.rs:22-24`）：

> The dsh per-owner cleanup effects run inside `disposeAll`. The fr owner teardown calls [`TerminalRegistry::dispose_owned`] through the agent service wiring (Phase 16e batch 3)…

但 `rg dispose_owned -g '*.rs' crates/` 在 `terminal_registry.rs` 之外**零命中**，`fr-agent-loop` 里也搜不到任何 `terminals` 字样。dsh 的接线是 `owner.ctx.effect(...)` 的 per-owner 清理（`packages/jobs/jobs-local/src/index.ts:644-652` 是 jobs 侧的同构模板，terminal 侧的 `disposeOwned` 同形）。

后果：`disposed_owners` 集合永远为空（只有 `dispose_owned` 写它，`:878`），于是 `owner_is_live`（`:453`）退化成 `(self.owner_live)(owner)`，而生产装配传的闭包是**恒 `true`**（`plugin_shell.rs:319`，注释也自认「M1 agent face materializes any session id… cannot distinguish a disposed owner」）。合起来：一个已销毁会话的 PTY 会话会一直活到整个服务 dispose，`list`/`has_owner_activity` 也会把死 owner 的会话算作活跃（后者是 `terminal_bash.rs:327` 的沙箱模式栅栏判据，所以模式切换会一直被拒）。

这与 M04 的 P0（`SessionStore::detach` / `SessionService::teardown` 零生产调用者）是**同一机制的第三次出现**：dsh 靠 scope/effect 自动回收，fr 需要显式接线，而接线点只落在测试里。

### P1-4 spill 文件与私有目录全生命周期零清理

**位置**：`crates/fr-shell/src/subprocess.rs:167`（`private_spill_dir`）、`:293-300`（`spill_all` 开户）

`rg remove_file crates/fr-shell/src/subprocess.rs` 零命中；`private_spill_dir` 是一个 `OnceLock<String>`，进程内只创建一次、从不删除。dsh 的对应物有两条清理腿：

```ts
// output.ts:52-56 — 进程退出时删除「不含已完成 spill 文件」的目录
process.once('exit', () => {
  if (defaultSpillDir === undefined) return
  try { rmdirSync(defaultSpillDir) } catch { /* best-effort */ }
})

// output.ts:216-227 — discardSpill 同时 close + unlink 那个文件
if (file !== undefined) {
  try { unlinkSync(file) } catch { /* 最多留 maxSpillBytes */ }
}
```

fr 的 `discard_spill`（`:311-315`）只做 `spill_fd = None; spill_file = None; spill_disabled = true`——**既不 close 也不 unlink**。`File` 随 `Option` 被置 `None` 而 drop（等价 close），但文件名只存在于被清空的 `spill_file` 里，之后没有任何代码知道它存在。

后果：每一次「输出超过 `max-spill-bytes`（默认 64 MiB）上限」都会留下一个**至多 64 MiB 的孤儿文件**在 `/tmp/fr-subprocess-*/`，直到外部临时文件清理器介入。而 `Execute` 默认 `max_output_bytes = 64 000`、`max_spill_bytes = 64 MiB`（`executors.rs:269-270`）——只要一条命令输出超过 64 KiB 且低于 64 MiB（极常见，如 `cargo build` 全量日志），就会产生一个完整日志副本，且模型的 `bash` 结果会**告知**这个路径（`render.rs:17-23` 的 `stream_text` 把 `spill_path` 拼进可见文本），所以这不是隐形残留。若命令本身处理敏感内容，这就是一次未经请求的磁盘落盘。

修法：`discard_spill` 补 `unlink`；进程退出腿补 `rmdir`（需要一个新的 host-exit 钩子，与 P1-2 同一切片）。

### P1-5 行配置整体丢弃（与 M10/M11 的 P0 同源，本 crate 失效面较窄）

**位置**：`crates/fr-shell/src/plugin_shell.rs:374-386`

```rust
if !host.is_null() {
    let config_bytes: &[u8] = ...;
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else { return std::ptr::null_mut() };
    if fr_schema::validate_plugin_config("fr-shell", &config_value).is_err() { return std::ptr::null_mut() }
}
// → ShellState::try_new(link)，config_value 之后不再被使用
```

`ShellState::try_new` 只收 `link`，执行器配置来自 `ExecutorConfigs::bundle()`（写死 `bash.timeout_ms = 60_000`），`LocalJobRegistry` 来自 `RegistryConfig::default()`，PTY 后端来自 `RawBackendConfig::default()`。于是 schema 里 `fr-shell` 声明的 **26 个键全部无效**：`max-concurrent-jobs-per-owner`、`retain-bytes`、`settled-retain-bytes`、`pump-poll-ms`、`backend-type`、`shell-dialect`、`shell-path`、`shell-args`、`rows`、`cols`、`scrollback-lines`、`scrollback-max-bytes`、`max-read-bytes`、`poll-interval-ms`、`exact-probe-after-ms`、`idle-silence-ms`、`handoff-grace-ms`、`prompt-tail-grace-ms`、`timeout-ms`、`dispose-grace-ms`、`bash-local.*` 四键等（`fr-schema/src/registry.rs:49-207`）。

**探针**（`crates/fr-shell/tests/m12_config_probe.rs`，真实 `DOUGONG_PLUGIN_EXPORTS.setup` + `call(METHOD 2002)`；vtable 只应答 `sandbox-policy`，其余要求由 `fr_wire::vtable::inert_host_exports()` 填）：

```
config {"bash-local":{"timeout-ms":1234}} → validate=Ok(()) → resolved timeout=60000 (baseline 60000)
```

即行配置通过 schema 校验、被 `setup` 读取、然后被丢弃；生效值永远是 bundle 的 60 s。这与 M10（sandbox/approval/permission-presets）与 M11（system-prompt/attachment）的 P0 是**同一处结构性缺口**，现为六个 crate。

**为什么本 crate 定 P1 而非 P0**：失效方向是「配置不生效」而非「安全设置被忽略」——`fr-shell` 的行里没有沙箱模式或审批策略这类 fail-closed 语义的键；最坏后果是用户把 `max-concurrent-jobs-per-owner` 从 10 调到 2 或把 `scrollback-max-bytes` 调小以省内存，实际未生效（资源消耗高于预期，但不越权）。同时四份 bundle（headless/tui/acp/sdk）的 `fr-shell` 行**都没有 `config:` 段**（`crates/fr-config/src/bundles/*/fr.patch.yml` 只写 `- id: shell / name: fr-shell`），所以今天没有任何生产配置实际受影响；风险面是「用户 patch 写了但不生效」。修法与 M10/M11 同批：`RowConfig::parse` 模式（`fr-session`/`fr-subagent` 的现成先例），并把 `RegistryConfig`/`ExecutorConfigs`/`RawBackendConfig` 的 serde 从 camelCase 改到 schema 的 kebab-case（M11 已记同一必做项）。

## P2 六条

1. ~~**`dispose_all` 清空 `backends` 后无重建路径**~~ **已证伪（2026-11-20 Phase 16，用户裁定「证伪并标注」）**。审核漏掉了 dsh 自身的终结语义：`disposeAll` 把 `disposing = true` **且永不复位**、`finally` 清空 backends（`packages/terminal/terminal/src/index.ts:435-455`，注释明写「one stuck session cannot orphan backends」）；fr `dispose_all`（`terminal_registry.rs:914-930`）如实移植同一终态，而 `prepare_spawn` **先** `assert_active()`（`:591`，disposing 即 `SERVICE_DISPOSING`）**再**查 backend 表，所以已 dispose 的 registry 上「服务在但无 backend」不可观察（既有钉测 `spawn_service_disposing_mid_flight` 的尾部两断言即此）。唯一复位 `disposing` 的路径是「新 registry + 新 `setup`」，而 `setup` 同时 `register_backend`（`service.rs:403-412`）；dsh 侧 `registerBackend` 同样不查 `disposing`。审核给出的 fix_hint（保留 backends / 惰性重建）会破坏 dsh 的终结语义，属新状态迁移，故不修。`BAKED_TERMINAL_BACKEND=false` 的旧路径是「从不注册」，与本条无关。
2. **`SearchCaps.timeout_ms` 与 `grace_ms` 的语义分工只在注册行**：`search_core.rs:86` 的 `timeout_ms` 被 `fr-tools-builtin/src/plugin_shell.rs:1421`/`:1434` 写进工具注册行的 `timeoutMs`，由 `fr-guard-timeout` 施加（`fr-guard-timeout/src/lib.rs:67-95`）；`search_core.rs` 自己的等待循环（`:337-349`）只按 200 ms 切片轮询、不读 `caps.timeout_ms`。这与 dsh 一致（`grep.ts:293` 的 `timeoutMs: caps.timeoutMs` 也是注册行字段），但 `grace_ms` 被用作 `RipgrepSpec` 的**终止阶梯**参数，而 `timeout_ms` 是**工具预算**——两个名字相近、作用相反，建议在模块文档写明。**不是缺陷**，是易误读点。
3. **`backends` 的顺序语义在 `unregister_backend` 后不稳**：`list_backends` 声称「registration order」（`terminal_registry.rs:543`），但 `register_backend` 允许同一 type 覆盖（`insert`），覆盖后位置保持在原处（`Vec<(String, Arc<…>)>` 的 `iter().position` + 赋值）。dsh 的 `Map` 同样保插入序，故等价；但重注册不刷新顺序这一点没有测试钉住。
4. **`terminal_session.rs` 的 53 处 `.expect("… lock")` 全在 `extern "C"` 可达栈上** **已修（2026-11-20 Phase 16）**：45 处锁点与两处 `wait_timeout` 全部改走 `recover()`（`PoisonError::into_inner`），钉测 `a_poisoned_session_lock_still_answers` 用真中毒跨越断言；原 dictum 摘要：：dougong 的 `catch_unwind`（`dougong-dylib/src/lib.rs:1238` 等）会把 panic 折成 `STATUS_HOST_ERROR`，所以不会 abort 宿主——但一次锁中毒会让该 PTY 会话的**所有**后续调用都返回 host error 且无法自愈。这与 M05/M09 记入的「FFI 栈内 `expect` 应换 `recover`」同族；本 crate 已有 `recover()` 助手，只是 terminal 面没统一采用。
5. **`SendSlot` 类型别名定义后未使用**（`service.rs:37`）：`type SendSlot = Arc<Mutex<Option<Arc<SendOperation>>>>`，而实际字段是 `sends: Mutex<HashMap<(String, String), Arc<SendOperation>>>`。死代码，建议删除或改正。
6. **`js_number` 与 `ms`/`ms_u64` 三份数值转换** **已修（2026-11-20 Phase 16）**：新增单点 `ms_checked(f64, &str)`，三条 wire 臂统一走它，钉测覆盖 NaN/±Inf/0/负值与精确错误文本；原 dictum 摘要：：`service.rs:66` 的 `js_number`（诊断文本用，JS `JSON.stringify` 字形）、`:1522` 的 `ms`（裸 `as u64`）、`jobs_local.rs:344` 的 `ms_u64`（带 clippy expect 与理由）。三者的边界检查分散在调用点（如 `:1050-1056` 手动查 `is_finite && > 0.0` 后才调 `ms`），而 `ms` 自身 `max(0.0) as u64` 会把 NaN 变 0。建议把「正有限」校验并进 `ms`，消除调用点重复。

## P3 三条

1. **`ContainmentTier` 只有一个变体**（`subprocess.rs:693-707`）：`select_containment_tier()` 恒返回 `ProcessGroup`，`debug_assert_eq!` 在 `spawn_detailed` 里自我确认。模块文档说「the scope and Job arms join the same selector within this slice」——本切片未落地，属已知欠债，不是缺陷。
2. **`scrubbed_parent_env` 的敏感词匹配用 `contains`**（`subprocess.rs:425-427`）：`SENSITIVE_KEY_WORDS = ["KEY","PASSWORD","SECRET","TOKEN"]` 对 uppercase 后 `contains`，与 dsh `SENSITIVE_ENV_PATTERN = /KEY|PASSWORD|SECRET|TOKEN/i` 等价（dsh 也是子串匹配）。**忠实移植**，但会把 `MONKEY`、`KEYBOARD` 这类无害名一并剥掉——记录为「与 dsh 同形」而非偏差。
3. **`inspect.rs::linux_group_has_live_members` 与 `subprocess.rs` 同名不同义**：`inspect.rs:433` 的 `is_stdin_waiting` 用 `process.pgrp != pgid` 正确比较正值，`subprocess.rs:559` 的同名函数被负号调用。两者常被混读，建议 P0 修复时把 `subprocess` 那侧改名（如 `group_has_live_members`）以避免再次误用。

## 主动撤回的初读误判（四条）

1. **`wait_for_exit` 的 15 ms 轮询浪费 CPU**——不是缺陷。dsh `sleepTick()` 也是 15 ms（`spawn.ts:88-90`），注释解释了「timer 保持 ref'd，await 的 teardown 必须让事件循环活到树真的退出」。fr 用线程睡眠表达同一语义，正确。
2. **`reader_idle` 的「5 ms 窗口无增长即视为读完」会漏尾部**——不是缺陷。dsh 用的是 `outputStreamsClosed`（`Promise.all([stdout, stderr])` 的 `end`/`close`/`error` 三事件 settle，`spawn.ts:305-309`），fr 在同步端口里没有事件循环，用「两次采样 offset 相同」作为 EOF 的**代理**，且在 `grace_ms` 的总预算内轮询（`subprocess.rs:1185-1198`），超预算即 seal。语义等价于「最多等 grace 那么久」，与 dsh 的 `pipeDrainTimer`（`spawn.ts:414`，`setTimeout(settle, graceMs)`）同构。
3. **`OutputCollector::push` 在持有锁时调 `spill_all` 做同步 IO**——不是缺陷。dsh 的 `push` 同样在 `'data'` 监听器里同步 `writeSync`（`output.ts:170-190`），且注释明确论证「spill 是恢复辅助，不是采集前提」。fr 的 `state.chunks.push` 在 `spill_all` 之后，与 dsh 的顺序一致（先 spill 已收集的，再 push 本块）。
4. **`jobs_local::dispose_all` 用 30 秒硬编码 deadline**——不是缺陷。dsh `disposeAll` 是 `await Promise.all(all.map(job => job.settled))`，无超时；fr 的同步端口必须有界（dougong 实例锁贯穿整次 wire 调用，`CLAUDE.md` 的「禁止 handler 内无界等待」纪律），30 s 是 borrow 自 `SHUTDOWN_GRACE` 量级的合理上界，且注释解释了「contained failure leaves the join bounded by the wait deadline」。

## 覆盖声明（如实）

- **全文通读**：`plugin_shell.rs`、`subprocess.rs`、`ring.rs`、`pump.rs`、`jobs_types.rs`、`executors.rs` 的 `ArmedDeadline`/`KillWatch`/`fulfill`/`rejected`/`stamp_sandbox`/`result`/`process_outcome`/`spawn_spec`/`execute_argv`/`final_output`、`terminal_sanitize.rs`、`terminal_session.rs` 的 `SendOperation` 全臂 + `LocalPtySession` 的 `read`/`signal`/`start_send`/`initialize`/`close`/`poller_tick` 四臂、`terminal_registry.rs` 的 `prepare_spawn`/`publish_spawn`/`fail_spawn`/`has_owner_activity`/`start_send`/`dispose_owned`/`dispose_all`/`abort_and_close`、`jobs_local.rs` 的 `with_config`/`start`/`remove`/`producer_settled`/`dispose_all`/`join_pump`/`wait`/`settle`/`record_session_event`、`service.rs` 的四带分派全部 30 个方法臂 + `dispose`/`sweep_subprocesses_by_tool_call`/`sweep_sends`/`wait_output`/`process_result`/`sweep_started`。
- **按风险聚焦、未逐行**：`terminal.rs`（901 行，读了 `spawn_terminal`/`TerminalHandle` 的 `write`/`terminate`/`wait_termination`/`signal_foreground`/`inspect_foreground`/`terminate_for_host_exit` 与三个真机测试，未逐行读 `TerminalState` 的 descendant 跟踪与 `map_wait_status` 全臂）；`inspect.rs`（954 行，读了 `parse_proc_stat`/`parse_syscall`/`is_stdin_waiting`/`scan_snapshot`，未逐行读 `ProcIntrospection` 的内存读取面 `read_memory`）；`terminal_bash.rs`（873 行，读了 `resolve_config`/`observe_fence`/`spawn_session`/`spawn_argv`/`pwsh_prompt_setup`/`fence_refusal`，未逐行读 16 个 config 键的逐项验证）；`terminal_buffer.rs`（195 行，仅读接口）。合计未逐行约 2 100 行，占本 crate 的 13%。
- **探针清单**：`/tmp/fr-review/m12/pgrp_probe.rs`（裸 rustc，符号反转的独立确认）；`crates/fr-shell/tests/m12_chain.rs`（两条 FAIL，真实 `subprocess::spawn` 的终止链）；`crates/fr-shell/tests/m12_probe.rs`（正负号对照，`the_group_probe_matches_a_process_group_with_a_survivor` 通过、幸存者逃逸用例 FAIL）；`crates/fr-shell/tests/m12_config_probe.rs`（FFI 探针，`resolved timeout=60000 (baseline 60000)`）。四者验证后全部删除。
- **生产树未改**：`git status --porcelain crates/` 为空；探针残留的 `sleep` 进程已 `pkill` 清理（`pgrep -a sleep` 仅剩与本审核无关的既有项）。
- **验证回执**：`cargo build -p fr-shell` EXIT=0；`cargo clippy -p fr-shell --all-targets -- -D warnings` EXIT=0（零警告）；`cargo test -p fr-shell` = 93 + 1 + 1 passed / 0 failed（三个测试二进制）。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

4 条未修项全部处置完毕（Phase 0 盘点前已有 8 条修完、7 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P1-1 classify_runner_failure 非门控签名把命令自带 bwrap 字样误分类为 sandbox_unavailable | 已修（Phase 2） | `a_signature_only_rule_needs_an_empty_stdout_witness` |
| P2-1 dispose_all 清空 backends 后无重建路径 | **不修 —— 证伪（2026-11-20 用户裁定）：dsh `disposeAll` 置 `disposing` 且永不复位，re-activation 走新 registry + 新 setup，故「服务在但无 backend」不可观察** | 就地标注 |
| P2-4 terminal_session.rs 的 expect 全在 FFI 可达栈上，锁中毒后无法自愈 | 已修（Phase 16） | `a_poisoned_session_lock_still_answers` |
| P2-6 js_number/ms/ms_u64 三份数值转换与调用点重复的「正有限」校验 | 已修（Phase 16） | `the_millisecond_gate_rejects_non_positive_and_non_finite` |

<!-- review-status:end -->
