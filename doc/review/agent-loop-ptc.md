# Agent Loop 与 PTC 子系统代码质量审核（fr-agent-loop / fr-ptc）

- 审核对象：`crates/fr-agent-loop`（约 26 000 行：`driver.rs` 6539 / `plugin_shell.rs` 4006 / `agent_events.rs` 1188 / `outbound.rs` 831 / `runtime_context.rs` 760 / `loop_inbox.rs` 740 / `configured_agents.rs` 697 / `tools_client.rs` 641 / `assistant_stream.rs` 548 / `prompt_client.rs` 544 / `llm_client.rs` 523 / `session_client.rs` 484 / `inbox.rs` 476 / `phase.rs` 391 / `fold_endpoint.rs` 354 / `realm_parent.rs` 275 / `turn_boundary.rs` 254 / `session_reads.rs` 241 / `skill_client.rs` 195 / `driver_factory.rs` 180 / `agent_service.rs` 148 / 其余）、`crates/fr-ptc`（约 14 000 行：`kernels.rs` 2505 / `runtime.rs` 2204 / `bridge/tool.rs` 1443 / `lane.rs` 1395 / `plugin_shell.rs` 1025 / `declarations.rs` 853 / `testutil.rs` 550 / `config.rs` 453 / `channel.rs` 442 / `escalation.rs` 429 / `bindings.rs` 422 / `wire.rs` 415 / `calls.rs` 412 / `json_text.rs` 322 / `ledger.rs` 287 / `local.rs` 251 / `child.rs` 250 / 其余）
- 审核方式：**内联单遍全文阅读**（无 subagent，理由同 M06/M07）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness/packages/core/agent-loop/src/{agent,index,inbox,tool-calls,assistant-stream,runtime-context}.ts`、`packages/ptc-runtime/ptc-runtime-node/src/{channel,output-ledger,output-json,config,index,protocol}.ts`、`packages/llm/llm-retry/src/index.ts`）+ 跨 crate 调用链（`fr-llm/src/generation.rs`、`fr-tools/src/service.rs`、`fr-headless/src/runner.rs`、`fr-subagent/src/manager.rs`、`fr-working-directory/src/core.rs`、`fr-approval/src/lib.rs`、`fr-compaction/src/plugin_shell.rs`）+ 三个可执行探针（`/tmp/fr-review/m08/{fd7b,abort}.rs` 与两个临时集成测试，验证后删除）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍；sweep 由第二遍通读承担）
- 结论：**P0 为 0，P1 三项（均已修复：8i/8j/8k），P2 五项，P3 三项**

  行为库质量很高。`inbox.rs` 的 `plan_splice`/`fold_inbox` 与 dsh `inbox.ts` 的 `mutate`/`apply` 逐行同构（JS `Array.prototype.splice` 的负索引与钳位、跨队列 id 唯一性、no-op 不落盘、`canceled` 只在丢弃时标记）；`runtime_context.rs` 的 `project_system_prompt` 与 `RuntimeContextProjection` 把 dsh 的 `undefined | null | {seq,text}` 三态用 `Retention` 枚举精确表达，连 `nodeText` 的「空内容读作空串、多块读作 None」三态都保住了；`assistant_stream.rs` 的帧序列与 wire 形状（`attemptId` 的 `<sessionId>:<attempt>`、revision 单调、dense index、committed/abandoned 两臂）逐字段对齐；`json_text.rs` 的 `code_point_bytes` 与 dsh `serializedCharacterBytes` 的六条成本分支一致（含代理对 4 字节、`\b\t\n\f\r` 2 字节、其他控制字符 6 字节），`js_number_string` 实现了 ES2024 `Number::toString` 的 `(-6, 21]` 窗口；`config.rs` 的 `validate` 字段序与 dsh `validateConfig` 一致（positive-finite 扫 7 字段 → timer ceiling 3 字段 → 三个整数门）；`ledger.rs` 的 `limit` 与 `output-ledger.ts` 的「保留前缀 + 诊断占预算」算术逐字节一致。

  问题集中在三处：**控制 fd 的 `dup2` 同值 no-op**（P1-1，已实证）、**非唤醒型 `inject` 丢失唤醒**（P1-2，已实证）、**`SessionReads`/`ToolsFace` 把传输失败变成 panic**（P1-3，已实证）。三者都不是移植偏差，而是 Rust 侧的机制缺口：dsh 的 `send`/`inject` 同步执行、`session.get()` 同步抛出，fr 换成了队列与 FFI，却没有为新的失败面补上错误通道。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 两个 crate 的分层都很干净：`fr-agent-loop` 的 `driver`（turn/step 控制流）/`phase`（相位机）/`inbox`+`loop_inbox`（fold 与 planner）/`assistant_stream`（帧与紧凑流）/`*_client`（五个服务客户端）职责不重叠；`fr-ptc` 的 `runtime`（宿主侧执行主循环）/`kernels`（持久内核表）/`lane`（子调度车道）/`channel`+`wire`（传输两件套）/`ledger`+`json_text`（字节会计）边界清楚。dsh 的 `ReactLoopAgent` 类被拆成 `driver` + `phase` + `mailbox` 三个协作体，是正确的 Rust 化（JS 的 `AbortController` 无法跨线程共享，换成 latch + 队列） |
| 2 错误处理与鲁棒性 | 2 | `channel.rs` 的五类 `ChannelError`、`ledger.rs` 的显式溢出失败、`config.rs` 的八条拒绝文本都做对了；扣分于 P1-3：`SessionReads` 与 `ToolsFace` 的**全部**读/写臂都走 `fail_read`/`fail_loud` 的 `-> !` panic，把「服务暂时不可用」升级成「会话永久死亡」 |
| 3 并发与资源 | 2 | 相位机的 `transition` 互斥（`maintenance_begin` 与 idle→running 的原子化）设计正确且有注释解释竞态；`wait_step`/`wait_idle`/`wait_retry_backoff` 三个等待点的谓词各自正确；`CommitHandoff` 避免瞬态 Idle 的判例很细致。扣分于 P1-2（非唤醒入队）与 P2-1（`retired`/`generations` 类的无界增长在 M06 已记，此处不重复计分） |
| 4 协议/序列化正确性 | 3 | `wire.rs` 的扁平前序 token 传输与 dsh `json-wire.ts` 的校验规则一致（marker 精确两字段、dense unique keys、remaining-token 界、至多一 root、负零拒绝）；`channel.rs` 的 4 字节大端长度前缀与硬帧帽一致。扣分于 P2-3：`decode_marker_children` 的 object 臂先查 `keys.len() > remaining_tokens` 再逐键去重，与 dsh 的检查顺序相同但少了一条「keys 必须是 dense 数组」的等价约束（`as_array()` 已保证 dense，等价，不报） |
| 5 API 与类型建模 | 3 | `Phase`/`AgentStatus`/`AbortLatch` 的建模精确（维护相位折叠到 idle 的 `status()` 与 dsh 的 getter 一致）；`InboundCommand` 三臂 + `RetryWait` 三臂清楚；`FrameParser`/`WriteQueue`/`ChargeGuard` 的所有权表达把 dsh 的 `Set<PendingWrite>` 映射到 RAII。扣分于 `SessionReads` trait 的「infallible by design」裁决——把 dsh 的 `throw` 翻成 `panic` 是把可恢复错误变成了不可恢复 |
| 6 可测试性 | 3 | `inbox.rs` 的六组测试覆盖 JS splice 归一化、跨队列重复、no-op 不落盘；`phase.rs` 的 status 折叠与 commit 翻值测试到位；`loop_inbox.rs` 有 `pending_sink` 与 claim 顺序；`channel.rs` 有逐字节喂入与队列背压；`ledger.rs` 有四个溢出边界。扣分于 P1-1/P1-2 都**没有**对应测试（fd 号碰撞无覆盖、非唤醒入队无覆盖），且 `session_reads.rs` 的 panic 面没有反例 |
| 7 文档与一致性 | 3 | 注释的 dsh 出处精确到文件与行号，`driver.rs` 的每个函数都标了对位方法名；`plugin_shell.rs` 的模块注释解释了 ABI v3 线程纪律与 Q84-B2 单 bit 唤醒的语义。扣分于 `local.rs` 的 `pre_exec` 注释说「`dup2` 本身清除目标 fd 的 CLOEXEC」——这句话对 `oldfd != newfd` 成立，对同值不成立（见 P1-1） |

---

## 问题清单

### P1

1. **控制 fd 的 `dup2(child_raw_fd, 7)` 在 fd 已恰好为 7 时是 no-op，CLOEXEC 保持置位，exec 关掉控制管道（已实证）** — `crates/fr-ptc/src/local.rs:144-155`（`dup2` 调用在 `:151`）

   ```rust
   let (parent_end, child_end) = UnixStream::pair()?;
   let child_raw_fd = std::os::unix::io::AsRawFd::as_raw_fd(&child_end);
   ...
   unsafe {
       command.pre_exec(move || {
           if libc::dup2(child_raw_fd, CONTROL_FD) == -1 {   // CONTROL_FD = 7
               return Err(std::io::Error::last_os_error());
           }
           if libc::setpgid(0, 0) == -1 { ... }
           Ok(())
       });
   }
   ```

   注释写「`dup2` 本身清除目标 fd 的 CLOEXEC」。`dup2(2)` 的原文是：

   > If oldfd is a valid file descriptor, and newfd has the same value as oldfd, then dup2() does nothing, and returns newfd.

   而 `UnixStream::pair()` 返回的两个 fd 都带 `FD_CLOEXEC`（Rust 的 `socketpair(2)` 调用带 `SOCK_CLOEXEC`）。所以当 `child_raw_fd == 7` 时，`dup2(7, 7)` 什么都不做，`FD_CLOEXEC` 留在 fd 7 上，`exec` 时该 fd 被关闭。

   探针 `/tmp/fr-review/m08/fd7b.rs` 复现：在子进程里检查 `/proc/self/fd/7`，把 socketpair 的 child 端推到 fd 7 的那一档得到 `FD7_CLOSED`，其余档位（child 端落在 5/9/11/…）都是 `FD7_OPEN`。

   后果：子运行时的 `openInheritedControlChannel()`（`crates/fr-ptc/js/control.js:25`）执行 `new Socket({ fd: 7, ... })` 时 fd 7 已不存在，`EBADF`。该异常发生在 bootstrap 阶段，父侧看到的是一条 `worker-exit` 或 `protocol` 失败，与程序本身的正确性无关。可达性取决于宿主进程当时的 fd 占用奇偶：`pair()` 分配两个连续 fd，只要开跑前有奇数个 fd 常驻（例如一个已打开的日志文件 + 一个 socket），child 端就可能落在 7。这不是纯理论窗口——`fr` 常驻持有 session 日志、插件 dylib、多个 socket。

   正确形状是把同值情形显式排除（`if child_raw_fd != CONTROL_FD { dup2(...) }` 且保留 `child_end` 活到 exec，或用 `fcntl(F_SETFD, 0)` 清 CLOEXEC），并且 `pre_exec` 里改用 `fcntl(fd, F_SETFD, 0)` 而不是依赖 `dup2` 的副作用——`dup3(fd, 7, 0)` 亦可，但它对同值返回 `EINVAL`，需要同样的分支。

2. **非唤醒型 `inject` 入队后不通知，已停在 `Condvar::wait` 的空闲 driver 永远收不到（已实证）** — `crates/fr-agent-loop/src/plugin_shell.rs:613-627`

   ```rust
   pub fn enqueue(&self, command: InboundCommand) {
       let wakes = matches!(
           &command,
           InboundCommand::Input { wakeup: true, .. }
               | InboundCommand::Cancel { .. }
               | InboundCommand::MaintenanceEnd
       );
       { let mut inner = self.inner.lock()...; inner.commands.push_back(command); }
       if wakes { self.wake.notify_all(); }
   }
   ```

   `METHOD_INJECT` 构造的是 `Input { wakeup: false }`（`:1047-1053`）。命令入了 `commands`，但没有 `notify_all()`。`wait_idle` 的谓词是 `!commands.is_empty() || shutdown`，所以**先入队、后进入等待**的线程会立刻返回；但空闲 driver 的稳态恰恰是「先进入 `Condvar::wait`、后收到命令」——`run()` 在每次 drain 完命令后立刻回park。

   探针（临时集成测试，验证后删除）把这一点钉死：先让一个线程进入 `wait_idle` 并睡 100 ms 确保它已进 `Condvar::wait`，然后执行与 `METHOD_INJECT` 完全相同的 `enqueue`，300 ms 后该线程**仍在等待**；随后任意一次无关唤醒（`notify_tool_settled`）立刻把它放行，并 drain 出那条命令。断言 `inject_never_wakes_an_already_parked_driver` 通过。

   后果链：注入的命令留在队列里，`METHOD_STATUS`（`:1081-1095`）把 `has_commands()` 折进 `Running`，于是 headless 的 `agent_settled` 判定（`crates/fr-headless/src/runner.rs:377`）永远读到 `running`，`whenIdle` 栅栏永不解除。唯一能救它的是某个无关唤醒（tool settle、chunk-ready、shutdown）。也就是说：**一个在 agent 空闲时注入的 notice，会让该次 headless 运行挂到超时或被外部杀掉**，并且期间 `status` 一直谎报 `running`。

   真实注入方有四个：`fr-approval::set_policy` 的策略切换 notice（`:374`）、`fr-working-directory` 的目录变更 notice（`core.rs:555`）、`fr-subagent` 的 settlement 投递失败兜底（`manager.rs:1293`）、以及 `fr-subagent` 的 `agent_inject`。前三者的设计意图正是「agent 空闲时排队，下一次 step 消费」——dsh 的 `inject` 不唤醒是**对的**（它同步写进 inbox，下一个 step 自然看见），但 fr 的 `inject` 落在了一个需要被 drain 的队列里，不唤醒就等于永不消费。

   修法有二：(a) 让 `enqueue` 对 `wakeup: false` 也 `notify_all()`，语义变成「唤醒但不开 turn」——driver 被唤醒后 `apply_commands` 写入 inbox，然后因 `kick_pending` 为假而回park，与 dsh 的「不 initiate driver activity」仍然一致；(b) 保持不唤醒，但让 `inject` 绕过队列、在入口线程直接 splice inbox（会违反 decision 46 的单线程 durable mutation 纪律）。(a) 是唯一不破坏既有架构的选择。

3. **`SessionReads` 与 `ToolsFace` 把传输失败翻成 `panic!`，一个瞬时服务错误永久杀死该会话的 driver（已实证）** — `crates/fr-agent-loop/src/session_reads.rs:239-241`、`crates/fr-agent-loop/src/tools_client.rs:333-344`

   ```rust
   fn fail_read(what: &str, error: &SessionClientError) -> ! {
       panic!("session read {what} must not fail: {error}");
   }
   ```

   `SessionReadsClient` 的**七个** trait 方法全部经 `fail_read`（11 个调用点，覆盖 `restore`/`request_header`/`request_context`/`derive_messages`/`tool_history`/`surface_generation`/`system_prompt_nodes`）。`ToolsClient` 有同形的 `fail_loud`/`fail_finish`（6 个调用点）。

   这些 panic 发生在 **driver 线程**（`driver_factory.rs:104` 的 `spawn(move || driver.run())`），不是 FFI 线程，所以不会像 `extern "C"` 逃逸那样 abort 进程（探针 `/tmp/fr-review/m08/abort.rs` 证实 `extern "C"` 逃逸是 `SIGABRT`/exit 134，而 driver 线程的 panic 只终结该线程）。但后果同样严重：

   - driver 线程死亡后，`dispose_local_session` 的 `driver.join()`（`plugin_shell.rs:1961`）会拿到 `Err(panic)` 并返回 `"session driver join panicked"`；
   - 该 session 的 mailbox 仍在 `SessionMap` 里，`METHOD_STATUS` 仍会回答（`has_commands()` 可能为真 → `Running`），所以 `whenIdle` 栅栏可能永久挂住；
   - 该会话的后续所有 `send`/`steer`/`followup` 都只是入队，永不执行。

   已用临时集成测试钉住：`SessionReadsClient::surface_generation()` 在 inert vtable（require 恒失败）下 `catch_unwind` 返回 `Err`，即它 panic 而非返回。

   dsh 的对位是 `session.get()`/`session.append()` 同步 `throw`，由 `kick()` 的 `try/catch` 在 driver 边界contained 成 `turn/end { reason: error }` 并让 agent 回到 idle——**会话存活，错误可见，下一次 send 仍能工作**。fr 把「contained 的 turn 失败」升级成了「会话死亡」。

   正确形状：`SessionReads` trait 的每个方法返回 `Result`，driver 把 `Err` 映射成 `DriverError` 并走既有的 `turn_body` 错误臂（该臂已经会 `emit_error` + 写 `turn/end`）；`ToolsFace` 同理。这需要改 trait 签名（`driver.rs:106-121`），是本次审核里唯一需要结构性重构的一条。

### P2

4. **`dispatch_routed` 对未知 session 的方法在 Parent 角色下直接报错，而 `METHOD_DESCRIBE` 之外的只读面没有回退** — `crates/fr-agent-loop/src/plugin_shell.rs:1491-1530`。`route_session_method` 对 9 个 session 级方法（send/steer/inject/followup/cancel/status/maintenance-*）在非 Child 角色下查 `realms`，缺失即返回 `agent "<id>" is not registered`。这与 dsh 的 `ctx.agents.get(id)` 返回 `undefined` → 调用方处理不同，但错误文本本身是合理的 fail-closed，且 parent 的 realm 注册是 create/resume 的原子尾段（`spawn_session_realm` 只在成功后才 insert），所以不存在「已 live 但查不到」的窗口。**不报为缺陷**，仅记录该差异供后续 ACP 面核对。

5. **`run_maintenance` 在生产装配里零调用者，只有测试用** — `crates/fr-agent-loop/src/driver.rs:923`（唯一调用点 `:4561` 在 `#[cfg(test)]`）。dsh 的 `runMaintenance` 是 `AgentLoop.create`/`createAgent` 的 `initializeAgent` 包装（`index.ts:1050-1065`），用于在 setup 期间占用相位机。fr 把 setup 放在 realm 子进程的 `create_session_driver` 里同步做完，不需要维护窗口。这是**结构差异而非缺陷**，但意味着 `run_maintenance` 的 40 行代码（含 `commit_handoff` 的细致判例）目前只有测试价值；远程维护窗口（`METHOD_MAINTENANCE_BEGIN`/`POLL`/`END`）由 compaction 走 wire 使用，走的是 `sync_window`/`converge_maintenance` 另一条路径。建议在 crate 契约卡里注明，避免后续误以为它是生产路径。

6. **`generate_request` 的 `retry_policy` 只在 `prepared` 上携带，`NO_ADAPTER` 回退时静默丢失** — `crates/fr-agent-loop/src/driver.rs:2034`。`prepare_request` 在 `Err(NO_ADAPTER)` 时返回 `(proposed, None)`，于是 `PreparedCall` 为 `None`，`retry_ruling` 的 `prepared.and_then(|p| p.retry_policy)` 得到 `None`，`fr-llm-retry` 的 `recover` 走 `policy === undefined → next()`，即**不重试**。dsh 的 `prepareRequest` 有完全相同的形状（`agent.ts:596-603` 的 `catch` 只吞 `NO_ADAPTER`，`preparedCall` 留 `undefined`），所以这是**忠实移植**。记录在案是因为它意味着「middleware 提供的未注册路由永不重试」，运营上容易误判为「重试策略没生效」。

7. **`fail_read` 的 `-> !` 让 `SessionReads` 的 trait 契约与实现互相矛盾** — 见 P1-3 的根因说明。此处单列是因为即使 P1-3 按建议改成 `Result`，`trait SessionReads` 的注释（`driver.rs:100-121` 的 "the fold ownership stays with the session service"）仍需要同步改写，否则下一位读者会重新引入 panic。

8. **`channel.rs` 的 `ChannelError::Closed` 与 `Ended` 在生产路径上不可达** **已修（2026-11-20 Phase 16）**：`Closed` 死变体已删除，变体表注释改为两态（open/ended）说明，钉测 `a_failed_write_reports_ended` 固定「写端失败 → `Ended`」；原摘要： — `crates/fr-ptc/src/channel.rs:30-35`。`FrameParser::feed` 只产出 `FrameLimit`/`BadJson`；`send_frame` 只产出 `BadJson`/`QueueLimit`/`Ended`。`Closed` 没有任何构造点（dsh 的 `JsonChannel.send` 在 `this.closed` 时返回 `Promise.reject(new Error('control channel is closed'))`）。fr 的 `send_frame` 没有 closed 状态——关闭是 `control_write` 被 drop 后由 `write_all` 返回 `EPIPE` → `Ended`。功能上等价，但 `Closed` 变体是死代码，且它的存在暗示了一个不存在的状态机。建议删除或注明。

### P3

9. **`sample_from_uuid` 用 UUIDv4 的 64 位前缀做 jitter 源** — `crates/fr-llm-retry/src/plugin_shell.rs:64-74`（M06 已记为 P3-8，本轮复核确认同一结论：`f64::from_bits((bytes >> 12) | 0x3FF0_...)` 在数学上产出 `[0,1)` 均匀样本，版本位与变体位带来的结构偏置可忽略；dsh 用 `Math.random()`。不影响正确性）。

10. **`kernels.rs` 的 `InMemoryExecution::run` 在 `owner` 为 `None` 时仍把 kernel 压进 `kernels` 再立刻 `retain` 移除** — `crates/fr-ptc/src/kernels.rs:1587-1603`。这段「先 push 后 retain」是 dsh `live` Set 的 `add`/`delete` 直译，但在 Rust 里两次持锁是无意义的往返。功能正确（`dispose` 期间能看到 in-flight ownerless kernel，这正是需要的），仅记录为可简化项。

11. **`testutil.rs` 的 `ChildDouble`/`ScriptedSeams` 与 `driver.rs` 的测试替身存在重复形状** — `crates/fr-ptc/src/testutil.rs:1-550` 与 `crates/fr-agent-loop/src/driver.rs:3120-3270` 各自实现了 fake session/tools/llm 面。两个 crate 不能共享（依赖方向禁止 `fr-ptc` 依赖 `fr-agent-loop` 的测试面），所以这不是可修的重复，仅记录。

---

## 审核方法说明

- **本轮未派 finder，采用内联单遍。** 依据：`doc/review/` 与 `findings.md` 记载的连续三批 finder（M03 leader 130 次工具调用未交付、M04 核心 97 轮未交付、M05 两路 62/99 轮未交付）都违反了「以一次 `report_findings` 终止」的 harness 契约；code-review 技能对这种情况的既定补救是 inline single pass。本轮据此执行，7 角度全部走完，未缩小覆盖。
- **三条 P1 全部有可执行证据**：
  - P1-1：`/tmp/fr-review/m08/fd7b.rs`，用 `UnixStream::pair()` + `dup(1)` 调奇偶把 child 端推到 fd 7，子进程检查 `/proc/self/fd/7` 得到 `FD7_CLOSED`；其余档位 `FD7_OPEN`。`man 2 dup2` 的「newfd 与 oldfd 同值则 dup2 什么都不做」是判据来源。
  - P1-2：临时集成测试 `crates/fr-agent-loop/tests/m08_probe_inject_wake.rs`（验证后删除）。先让线程进入 `wait_idle` 并睡 100 ms，再执行与 `METHOD_INJECT` 完全相同的 `enqueue`，300 ms 后线程仍在等待；随后 `notify_tool_settled()` 立刻放行并 drain 出该命令。
  - P1-3：临时集成测试 `crates/fr-agent-loop/tests/m08_probe_fail_read.rs`（验证后删除）。`SessionReadsClient::surface_generation()` 在 inert vtable 下 `catch_unwind` 返回 `Err`。另用 `/tmp/fr-review/m08/abort.rs` 确认 `extern "C"` 逃逸是 exit 134（`SIGABRT`），从而界定该 panic 的爆炸半径是「driver 线程 + 该会话」而非整个进程。
- **明确未报的候选**（复核后驳回）：
  - `execute_tool_calls` 的 `run_group` 把 dsh 的 `inFlight: Map<index, Promise>` + `Promise.race` 换成 `in_flight: Vec<index>` + `mailbox.wait_step()` + 遍历 `tools.settled()`。机制不同但语义等价：dsh 的 race 是「任一 settle 唤醒」，fr 的单 bit 唤醒 + 全量扫 settled 队列是同一件事的批处理形式，且 `tools/settled` 不携带会话路由时扇出到全部 mailbox 的裁决已在注释中说明。
  - `step_recovery`（`ToolCallRecovery`）只观察 driver 自己的 `commit()`，而 dsh 用 `ctx.on('session/event')` 观察所有写入方。查过所有可能写入 `tool/result` 的 crate：只有 `fr-agent-loop` 自己写（`rg '"tool/result"'` 的其余命中全是测试与 wire 常量）。compaction 在 maintenance 窗口期间写，此时 driver 不在 step 内、`step_recovery` 为 `None`。**当前无缺陷**，但若将来有第二个写入方，这个不变量会静默失效——已记入 P2-5 的说明。
  - `truncate_error_text` 之外的 UTF-16 计数面：本轮的 `json_text.rs` 用 `chars()` 走码点，与 dsh 的 `codePointAt` 一致（M07 的 P1 是另一回事：那里 dsh 用 `text.length`，这里 dsh 用 `codePointAt`+`slice`，两者都对）。
  - `decode_marker_children` 的 object 臂检查顺序：与 dsh `containerToken` 相同（先 `keys.length > remaining` 再逐键唯一性），`as_array()` 已保证 dense，无偏差。
  - `frame_parser` 的 `payload = vec![0; length]` 每次分配：dsh 用 `Buffer.allocUnsafe(length)` 同样每次分配，等价。
  - `Kernel::dispose` 的 condvar 等待：dsh 的 `await stop()` 等价，`significant_drop_tightening` 的 expect 有注释解释。
- 生产树未改：`crates/` 无改动（`git status --porcelain crates/` 为空）；两个临时集成测试文件与 `crates/fr-agent-loop/tests/` 目录在验证后删除；探针只在 `/tmp/fr-review/m08/`。
- 两个 crate 的 `cargo build` 与 `cargo clippy --all-targets -D warnings` 均 EXIT=0；`cargo test -p fr-agent-loop -p fr-ptc` 为 163 + 86 passed、0 failed。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

1 条未修项全部处置完毕（Phase 0 盘点前已有 4 条修完、6 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-8 ChannelError::Closed 在生产路径上不可达（死变体） | 已修（Phase 16） | `a_failed_write_reports_ended` |

<!-- review-status:end -->
