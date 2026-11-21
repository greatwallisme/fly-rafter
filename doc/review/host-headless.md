# 宿主与 headless 子系统代码质量审核（fr / fr-headless）

- 审核对象：`crates/fr`（2338 行源码：`assembly.rs` 907 / `main.rs` 489 / `exit_watcher.rs` 238 / `pump.rs` 184 / `logging.rs` 157 / `diagnostics.rs` 139 / `manifest.rs` 105 / `signals.rs` 56 / `lane.rs` 45 / `lib.rs` 18）、`crates/fr-headless`（5309 行：`runner.rs` 2704 / `json_stream.rs` 908 / `plugin_shell.rs` 585 / `startup.rs` 544 / `adopt.rs` 260 / `reasoning.rs` 253 / `help_text.rs` 34 / `lib.rs` 21）
- 审核方式：源码全量阅读 + **真实二进制实证**（`target/debug/fr` 真进程、pty 探针、SIGTERM 时间窗探针、EPIPE 探针、HTTP mock 全链）+ 两个 finder 的独立候选经逐条复核
- 审核日期：2026-11-16
- 强度：`high`（7 角度 + 2 finder + 内联验证 + sweep）
- 探针目录：`/tmp/fr-review/m03/`（未触碰生产文件）
- 结论：**P0 为 1，P1 6 项，P2 4 项，P3 1 项**。装配链（`load_stack` → compose → manifest 合并 → 编译 → 装载 → join 收敛 → facts 中继 → 泵 + 信号）骨架成立，逐槽 fail-closed 与必需槽判定正确，`dump` 面的文案逐字对齐 dsh。问题集中在五处：**(1)** headless 的 stdin/TTY 判定取反，文档给出的主用法（管道喂任务）整条路断掉，真 TTY 反而挂死；**(2)** 关机前的"最终排水"是空操作且会丢记录；**(3)** `agent/assistant-stream` 镜像载荷缺会话标识，同进程子代理的 reasoning 会串到父会话；**(4)** 信号在启动窗内未注册，退出码与规格不符；**(5)** 入口行的声明 config 被 facts 文档整体替换，TUI 的 `show-reasoning` 永远读默认值。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件模型 | 4 | 宿主只做装配器 + 事件泵 + 入口分发，不 provide 领域服务；facts 经入口插件自有服务中继（dylib 激活拿不到槽位 config 的既定裁决）；`lane.rs` 把内核阻塞驱动收敛到单一载体 |
| 2 错误处理与鲁棒性 | 2 | 启动致命错误有 stderr 摘要 + 落盘全量报告（0700/0600、`create_new`、写失败降级 stderr）做得扎实；但 `run_stdio` 取反把正常输入判成错误，launcher 的 boot 路径把五种旗标错误压成一句，stdio 写错误被静默吞掉 |
| 3 并发与资源 | 2 | 事件泵独立 lane 线程 + 关机先停泵再退树（顺序正确）；但 `final_drain` 是空操作，且破坏性 `drain` 已把记录取走；`splice_pending` 在无 `turn/end` 时永不清算 |
| 4 协议/序列化正确性 | 3 | `--json` 八帧投影、二级截断梯（8 KiB 字符串/32 KiB 行/64 层）与 final 无损豁免逐条对齐 dsh；扣分于镜像载荷缺会话标识、`--json` 语法错误的 error 事件保留 `error: ` 前缀 |
| 5 API 与类型建模 | 3 | `BusEvent`/`DriveEnd`/`StartupOutcome` 形状清楚；`Outbound::require` 的 growable buffer 协议正确；但 baked facts 取代声明 config 后，只有 ACP/SDK 读 `entryConfig`，TUI 没读 |
| 6 可测试性 | 2 | 单测密度高（`startup.rs` 的 commander 语义、`json_stream.rs` 的截断梯、`exit_watcher.rs` 的 fail-closed 都有）；但 **`run_stdio` 这条唯一真实入口没有任何测试经过**，取反缺陷全程逃逸；e2e 也从不通过 stdin 喂任务 |
| 7 文档与一致性 | 2 | `crates/fr/CLAUDE.md` 把"boot 窗口走进程默认处置"写成既定事实，与 headless 规格的信号映射条款冲突；`pump.rs` 的 `final_drain` 注释声称"以 serial 同步派发"，代码是 `drop(future)`；`assembly.rs:296` 注释说"headless 和 TUI 忽略 entryConfig"，而 TUI 恰恰需要它 |

---

## 问题清单

### P0

1. **`run_stdio` 的 TTY 判定取反：管道任务被拒、真 TTY 挂死** — `crates/fr-headless/src/runner.rs:1136`

   ```rust
   run(argv, facts, deps,
       !std::io::stdin().is_terminal(),   // 形参名是 stdin_is_tty
       &mut io, read_stdin);
   ```

   形参名 `stdin_is_tty`（`runner.rs:1070`），`parse` 里 `if task.is_none() && stdin_is_tty { return usage(TASK_REQUIRED) }`（`startup.rs:354`）。取反后语义整体倒转，**实测**（`target/debug/fr`）：

   | 调用形态 | 期望 | 实测 |
   | --- | --- | --- |
   | `echo "please run the tests" \| fr --profile headless` | 从 stdin 取任务并运行 | `error: a task is required` + `EXIT=1` |
   | `echo ... \| fr --profile headless --json` | `--json` 事件流 | `{"type":"error","message":"error: a task is required, ..."}` + `EXIT=1` |
   | 真 TTY `fr --profile headless --json`（pty 探针 8s） | usage error + exit≠0 | **不退出**，阻塞在 `read_to_string(stdin)` |
   | `echo ... \| fr --profile headless -` | 裸 `-` 读 stdin | `EXIT=0`（唯一侥幸正常的形态：走 task 分支，不经 TTY 判定） |

   影响面：`--help`（`help_text.rs:27`）把 `echo "run the tests" | fr headless` 列为示例；spec 场景「无 TASK 且 stdin 为 TTY 报 usage error」（`task-req-fr-headless-headless.spec.md:73-77`）直接对应这条路径。dsh 对位是 `task === undefined && internals.stdinIsTty()`（`startup.ts:110-113`）。

   **为什么全程逃逸**：`stdin_task_flows_when_the_argument_is_the_bare_hyphen`（`runner.rs:2516`）、`given_task_skips_the_stdin_read`（`runner.rs:2554`）直接调 `run_values` 并注入闭包式 `read_stdin`；`tty_usage_error_and_its_message`（`startup.rs:411`）直接调 `parse` 并显式传 `tty`。`run()` 与 `run_stdio()` 之间那行没有任何测试覆盖，e2e（`crates/fr/tests/headless_run.rs`）也从不经 stdin 喂任务。

   建议：删掉取反；补一条 e2e 走真实二进制 + 管道 stdin（不带 `-`），并补 pty 侧断言（无 TASK + TTY → usage error 而不是挂起）。

### P1

2. **`pump::final_drain` 的 `drop(ctx.serial(...))` 是空操作，"最终排水"实际丢弃记录** — `crates/fr/src/pump.rs:80-84`

   ```rust
   pub fn final_drain(rt: &tokio::runtime::Handle, ctx: &Context) {
       for (name, payload) in drain_records(rt, ctx) {
           drop(ctx.serial(&name, payload));   // 未 poll 的 future
       }
   }
   ```

   `Context::serial` 是 `async fn`（dougong `context.rs:916`），`drop` 一个未 poll 的 future 不执行任何监听器。上游 `drain_records` → `OutboundLog::drain`（`fr-session/src/service.rs:191-218`）是**破坏性**的：`pop_front()` 后不再放回，reply 只带 cursors。

   - 注释承诺（`assembly.rs:829-831`）：「drain the mirror lane one last time with a synchronous dispatch so the final turn/end or disposed edge reaches its listeners before the pump lane stops（the projection cache's durable checkpoint）」。
   - 实际：记录被从 mirror lane 取走、future 被丢弃、监听器从未被调用。

   持久化失败场景：一次运行在关机窗口内提交了最后一个 `turn/end`（或 `session/disposed`），这条记录只在 mirror lane 尾部。更糟的是顺序——`shutdown_tree` **先**发 `session-projection-cache` 的 `METHOD_FLUSH_ALL`（`assembly.rs:824-827`），**再** `final_drain`：checkpoint 在排空前执行，且排水本身无效。REQ-FR-SESSION-23 的关机前投影 checkpoint 因此看不到最后一条边。

   建议：`final_drain` 必须真正驱动 future（`crate::lane::drive_on_lane(rt, ctx.serial(...))`，该 lane 已是内核 sanctioned 载体），并移到 `METHOD_FLUSH_ALL` 之前；补钉测断言"mirror 尾部记录的监听器在关机路径上被调用"。

3. **`agent/assistant-stream` 镜像载荷无会话标识，子代理 reasoning 串进父会话输出** — `crates/fr-agent-loop/src/agent_events.rs:130-135`

   ```rust
   pub struct AssistantStreamBatchPayload { pub frames: Vec<AssistantStreamFrame> }
   ```

   对照兄弟载荷：`StatusPayload` 有 `session_id`、`ErrorPayload` 有 `session_id`、`InboxClaimedPayload` 有 `session_id`，pump 的 `session/event` 记录也带 `sessionId`（`fr-session/src/service.rs:780`）。只有 assistant-stream 没有。

   后果：`AgentEvents` 是**每个 driver 一个实例**，但 `mirror()` 把每条记录 emit 到同一内核总线（`agent_events.rs:583-599`）。headless 的 `RunnerBus` 对 `Status`/`Failure`/`SessionEvent` 都有 `if subject != session_id { return; }`（`runner.rs:594-627`），唯独 `BusEvent::Frames` 直接喂 `ReasoningStream`（`runner.rs:614-621`）；TUI 同理（`plugin_shell.rs:1229`）。

   可达性由仓库自己的 e2e 证明：`headless_spawn_places_the_child_session_in_its_own_realm`（`crates/fr/tests/headless_run.rs:884`）表明 headless 组合会跑出子会话；headless bundle 挂 `fr-subagent`（`bundles/headless/fr.patch.yml:103-106`），local child 走 `agent::METHOD_CREATE` → 各自 `AgentEvents` → 同一总线。于是「子代理思考时父进程 stderr 出现子代理 reasoning」可构造，且子代理的 `Start`/`End` 帧会在父 burst 中间插入换行。

   dsh 显式防护：`if (subject !== agent) return`（`index.ts:122-123`）。

   缓解现状：`attempt_id` 里嵌了 session 前缀（`{session_id}:{attempt}`，`assistant_stream.rs:150`），但无消费方使用。

   建议：载荷增 `session_id`（与兄弟一致），headless/TUI 消费方按会话过滤；补一条两 driver 同总线的钉测。

4. **信号在 serve 首 poll 才注册，启动窗内 SIGTERM/SIGINT 走 OS 默认处置** — `crates/fr/src/signals.rs:41-52`

   `wait_shutdown()` 第一次被 poll 才调 `tokio::signal::unix::signal(...)`，而它只在 `serve_until_shutdown` 的 `select!` 里被 poll（`assembly.rs:786-787`）。**实测**（`/tmp/fr-review/m03/sigterm_probe.py`，真二进制 + 真 SIGTERM）：

   | 发送时刻 | 实测退出码 | 规格要求 |
   | --- | --- | --- |
   | boot 后 5 ms | `-15`（143） | 0 |
   | boot 后 40 ms | `-15`（143） | 0 |
   | boot 后 200 ms（serve 中） | 0 | 0 |

   规格：`task-req-fr-headless-headless.spec.md:29`「信号面 MUST：SIGINT 映射退出码 130、SIGTERM 映射退出码 0」，`:27` 还写"入口插件激活持事实后进程等信号"。dsh 在 boot 之前就注册，注释明写 "Signals own teardown throughout the startup window, not only after boot() settles"（`apps/cli/src/profile-boot.ts:296-308`）。

   而 `crates/fr/CLAUDE.md:18` 把"boot 窗口走进程默认处置"写成既定事实——文档与规格互相矛盾，二者必有一错。

   影响：编排器/CI 在启动窗口内 `SIGTERM` 一个 `fr` 进程会拿到 143 而不是 0，在"stop request 即成功"的语义下会被判失败。

   建议：在 boot 入口（编译前）就构造 signal 流并保留句柄，serve 只 await 已注册的流；若坚持现状，必须先用户裁决改 spec 并同步 CLAUDE.md。

5. **`--json` 语法错误的 error 事件保留 `error: ` 前缀，且 stderr 仍写一行** — `crates/fr-headless/src/runner.rs:1080-1090`

   **实测**：`fr --profile headless --json --jso`
   ```
   stdout: {"type":"error","message":"error: unknown option '--jso'\n(Did you mean --json?)"}
   stderr: error: unknown option '--jso'
           (Did you mean --json?)
   ```

   dsh 两处都不同（`startup.ts:82-94`）：事件载荷先 `message.replace(/^error: /, '')`（注释：「The event message matches the runner's runtime errors, which carry no commander `error: ` prefix」），并且替换 `program.error` 使 commander 自己不打印（注释：「The JSON contract keeps stderr to `dsh:` diagnostics」）。dsh 测试直接钉死 `expect(observed.err).toBe('')`（`packages/bundle/headless/tests/startup.spec.ts:176,185`）。

   fr 的消费者因此拿到两种不同形状的 `message`（语法错误带前缀，运行错误不带），且 `--json` 模式下 stderr 混入非 `fr:` 前缀的行。

   建议：`--json` 分支对 usage message 施加同样的前缀剥离；`--json` 下不写 stderr（保留 exit 1）；补钉测对齐 dsh 的两条断言。

6. **静止闸把任何非 `running` 状态读成已静止（fail-open）** — `crates/fr-headless/src/runner.rs:374-377`

   ```rust
   let Ok(value) = serde_json::from_slice::<serde_json::Value>(&reply) else {
       return true;            // 解码失败也读成"已静止"
   };
   value.get("status").and_then(serde_json::Value::as_str) != Some("running")
   ```

   dsh 要求正向值：`agent.status === 'idle'`（`index.ts:372`）。fr 用"不等于 running"代替"等于 idle"，并把无法解码的回复也当静止。今天 `AgentStatus` 只有 `Idle|Running`（`phase.rs:29-35`）且 `METHOD_STATUS` 只会回这两个值（`plugin_shell.rs:1091-1097`），所以当前不可达；但一旦 status 词表扩展（维护相位之外的新状态）、wire 改名，或回复被截断，闸门会提前放行，`flush_and_collect` 在仍有排队 turn 时拆掉 agent——这正是 Phase 36c 在 error 腿上修过的同一类 teardown 缺陷，只是换了接口形状。

   建议：改成 `== Some("idle")`，解码失败按"未静止"处理（fail-closed）；补一条"非 idle 状态保持等待"的钉测。

7. **静止循环里的 `read_total(...)?` 把正常关机变成失败退出** — `crates/fr-headless/src/runner.rs:931,935`

   ```rust
   let idle_seq = read_total(deps, &session_id)?;        // 931
   ...
       && read_total(deps, &session_id)? == idle_seq     // 935
   ```

   同一函数在 flush/read 路径上刻意把 teardown 期的 require 失败路由到 `shutdown_or_error`（`:1010-1012, 1028-1031`）走安静返回；但静止循环这两处直接 `?` 传播。竞态窗口真实存在：`wait_turn_cycle` 返回 true 之后、`read_total` 之前，宿主广播处置使树退场，require 报错 → `run_values` 返回 `Err` → `run()` 写 `fr: <message>` 并 `request_exit(deps, 1)`，与宿主的退出码竞争。

   规格（`:29`）与 dsh 都要求 SIGTERM 安静返回 0。**判定 PLAUSIBLE**：需要精确撞上退场窗口，未在本地构造出该时序。

   建议：把两处 `?` 也走 `shutdown_or_error`（或在循环内先查 `deps.bus.is_closed()`）；补一条"处置中的 require 失败 → `DriveEnd::Shutdown`"的单测。

### P2

8. **`splice_pending` 只由后续 `turn/end` 清算，被丢弃的排队工作会让静止闸永久为假** — `crates/fr-headless/src/runner.rs:644`

   `splice_pending` 在 `agent/inbox/spliced` 分支置真（`:644`），只在 `turn/end` 分支清假（`:635`）。而 `LoopInbox::clear()` 会发两条 splice 移除（`loop_inbox.rs:190-196`），`cancel` 只 arm latch 不再开 turn（`driver.rs:1102-1117`）。于是「cancel + 非空 inbox」的组合让 `splice_pending` 永不为假，`wait_turn_cycle` 的 idle 谓词（`:695-697`）永久假，`pop_wait` 在驱动已空闲时无限等待：无输出、无退出请求、无诊断。

   可达性：headless 自身不调 cancel；`fr-subagent` 的 cancel 面向子会话。故主要经部署 patch 引入的取消面（如 ACP 风格会话复用）触发。**判定 PLAUSIBLE**。

   > **已修（Phase 10）** `agent/inbox/spliced` 分支改 `splice_pending = !splice_is_canceled(&event)`：`outcome: "canceled"` 的 splice（cancel 的丢弃臂）参与清算。钉测 `canceled_splice_clears_the_pending_flag`（断言 flag 归零）+ `plain_splice_still_latches_the_pending_flag`（普通 splice 仍闩住闸）；变异回退透传→等待永久挂起（测试挂 60s+ 即证红）。

   建议：`agent/inbox/discarded` 或 splice 移除也参与清算，或在 cancel 后把 `splice_pending` 归零；补一条"cancel 后无 turn/end 仍能收敛"的钉测。

9. **`request_exit` 的 emit 失败回退到 `std::process::exit`，绕过宿主有界关停** — `crates/fr-headless/src/runner.rs:811-817`

   spec 决策行明写「宿主壳持有信号注册与有界退出通道，插件不直接退出进程」（`task-req-fr-headless-headless.spec.md:25`）。emit 失败时直接 `process::exit(code)` 会跳过 `shutdown_tree` 的 `pump::final_drain`、投影 checkpoint、插件 teardown/join，使关机路径产生差异行为（会话日志一致，但 cache/文件 checkpoint 落后），退出码也由插件而非宿主决定。

   建议：回退路径改为"交给宿主"（例如保留 exit lane 的兜底，或至少先走一次同步 flush）；若确需直接退出，在 spec 与该决策行之间先做一次用户裁决。

   > **已修（Phase 10，按「至少先 flush」臂）** 直接退出臂保留（bus 已亡时无宿主通道可交），但先 `stdout().flush()` 把累积的 final 帧推出再退出；注释写明该臂仅在宿主退出通道消失时运行（spec 决策行治理正常路径）。

10. **`shutdown_or_error` 在 bus 关闭时把真实持久化失败读成成功** — `crates/fr-headless/src/runner.rs:988-994`

    ```rust
    fn shutdown_or_error(deps: &RunnerDeps, message: String) -> Result<Option<RunOutcome>, String> {
        if deps.bus.is_closed() { Ok(None) } else { Err(message) }
    }
    ```

    bus 由**任何** teardown 关闭（包括无关槽位失败引起的处置）。因此一次真实的存储错误（会话不在 store、磁盘满、日志损坏）若恰好与退场同时发生，会被吞成 `DriveEnd::Shutdown`：不打印答案、不打印 `fr:` 行、以宿主退出码（SIGTERM 时 0）离场。运维看到"零退出的静默运行"，无法区分"正常关机"与"数据丢失"。dsh 无此保护，会报 `dsh: <message>` + exit 1。

    建议：区分两种关闭来源（宿主信号 vs 插件失败），或至少在吞掉前写一行 stderr 说明被吞的错误原文。

   > **已修（Phase 10，按「stderr 说明」臂）** `shutdown_or_error` 静默路径先写 `fr: swallowed during teardown: <原文>` 到 stderr；钉测 `swallowed_teardown_failure_leaves_a_stderr_line` + `live_bus_failure_still_fails_the_run`（bus 活着时仍真失败），变异删 stderr 行→红。

11. **stdio 写错误全部被丢弃，消费端关管道后静默截断且 exit 0** — `crates/fr-headless/src/runner.rs:720-741`

    ```rust
    fn write(&mut self, chunk: &str) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(chunk.as_bytes());   // EPIPE 被吞
        let _ = out.flush();
    }
    ```

    **实测**（`/tmp/fr-review/m03/epipe_mock.py`：HTTP mock + 读到首帧后关闭读端）：进程以 **exit 0** 结束，`final` 帧永久丢失，stderr 为空。`--json` 契约的「末事件 final」静默失效，消费者无从得知。dsh 走 `process.stdout`，EPIPE 会作为未捕获流错误暴露并给非零退出。

    建议：记录首次写失败并在收尾把它升级为失败（或至少写 stderr 告警）；`final` 写失败必须影响退出码。

   > **已修（Phase 10，按「记录+升级退出码」臂）** `StdoutSink` 加 sticky 失败标志（首次写/flush 失败即置位），进程 face 收尾时标志置位 → `process::exit(74)`（独立于 0/1/130 的可区分码）；stderr 同加 sticky 但不影响退出码。变异删升级→行为面回退（exit 0 + final 丢失）。

### P3

12. **`--session-id=`（空附加值）被当成未知选项** — `crates/fr-headless/src/startup.rs:310-317`

    **实测**：`fr --profile headless --session-id= go` → `error: unknown option '--session-id='` + `(Did you mean --session-id?)`。原因是 `--flag=value` 臂要求 `!value.is_empty()`，空值落到 unknown 累积。commander 接受 `--opt=` 并存空串，dsh 因此走到 action 并报 `error: --session-id requires a non-empty session id`（`startup.ts:109-113`）。fr 对语法接受的值报语法错，且建议文案让用户重输同一个旗标。

    建议：`--session-id=` 空值进入 `SESSION_ID_EMPTY` 分支；补钉测。

   > **已修（Phase 10，按建议）** `--session-id=` 空值进入 `SESSION_ID_EMPTY` 分支（对齐 dsh action 路径文案）；钉测 `session_id_empty_attached_value_reports_the_domain_error`，变异回退 `!value.is_empty()` 门→红。

### P2（来自 Finder A、经主审复核）

13. **入口行的声明 config 被 facts 文档整体替换，TUI 的 `show-reasoning` 永远读默认值** — `crates/fr/src/assembly.rs:399-404` × `crates/fr-tui/src/plugin_shell.rs:588-598`

    `bake_entry_facts` 执行 `slot["config"] = facts`（`assembly.rs:403`），facts 只有 `app`/`model`/`entryConfig` 三键。而 fr-tui 的 `setup` 从**原始槽位 config** 读 `show-reasoning`：

    ```rust
    if !config.is_null() && config_len > 0 { ... resolve_show_reasoning(Some(&value)) ... }
    ```

    它从不读 `entryConfig`（`rg -c entryConfig crates/fr-tui/src` = 0），而 ACP/SDK 都读了（`fr-acp/src/config.rs:48`、`fr-sdk/src/config.rs:31`）。

    后果：TUI 行若配置 `show-reasoning: false`，实际仍为 `true`——即 `task-req-fr-tui-tui.spec.md:35`「初值 = TUI 行 config 键 `show-reasoning`」这条 MUST 不成立。`assembly.rs:296` 的注释「headless 和 TUI ignore the key」把缺陷写成了设计。

    建议：TUI 的 `setup` 优先读 facts 的 `entryConfig`（缺省回退槽位 config，以兼容直连测试）；补一条"TUI 行 show-reasoning=false 生效"的钉测。

   > **已修（Phase 10，按建议）** fr-tui `setup` 改读 facts 的 `entryConfig` 段（`app` 键存在即 facts 文档；裸 config 文档——直连测试——原样消费，与 fr-acp/fr-sdk 的 `row_section` 同形）；`assembly.rs:296` 的「TUI ignore the key」注释更正。钉测 `setup_reads_show_reasoning_from_entry_config_section`（facts 形态 show-reasoning=false 生效）+ `setup_reads_show_reasoning_from_a_bare_config_document`（裸形态），变异回退读原始 config→红。

---

## 复核但排除的候选

- **`civil_from_days` 的 `era` 优先级怀疑**（Finder A 提出）：`if z >= 0 { z } else { z - 146_096 } / 146_097` 在 Rust 中 `if` 表达式整体是除法左操作数，语义正确。跑探针（`/tmp/fr-review/m03/civil_check.rs`，9 个日期含负数）与参考实现 0 mismatch。
- **内核日志泄漏插件 config**（Finder A 提出）：`FR_LOG=debug/trace` 实测日志不含 `launch-environment`/`entryConfig`/凭证；`rg -c` 为 0。
- **pump relay 丢 `cursor` 字段**（Finder A 提出）：relay 只转发 `kind` 派生的 `session/*` 名字与 `payload`，而消费方 `classify_event` 只读 `sessionId` 与 `/event/type`（`fr-session-projection-cache/src/worker.rs:101-121`），payload 已含 `sessionId`（`service.rs:780`），不构成缺失。
- **非必需 parked 槽耗尽 30s 预算**（Finder A 提出）：`join_tree` 对非必需槽 `join_with_timeout(remaining)` 理论会等满预算，但实测一个 parked 槽（`extra-workdir`）的 boot 总耗时 1.08-1.23s，远低于 30s——parked fiber 的驱动任务已结束，`busy` 为假立即返回（dougong `fiber.rs:1437-1445`）。
- **未知 profile 的失败面**：`fr --profile totally-unknown` → `fr: cannot assemble the profile: fr: profile "totally-unknown" does not exist` + 落盘诊断，fail-loud 正确。
- **dump 与 boot 的 profile 准备路径分叉**：两者共用 `prepare_profile`/`load_stack`，无两套语义。
- **`manifest::reserved_rows` 无条件追加**：用户 patch 若用同名 id 会被 loader 的 `duplicate plugin name` 拒绝；用不同 id 但同一插件名则撞 `session event type ... already declared` 并 park。两者都不是静默错装配，符合 PRD 6.3 的逐槽策略。
- **`json_stream` 截断梯**：8 KiB 字符串/键、32 KiB 行、64 层、final 豁免，逐条对齐 dsh `json-stream.ts:16-66` 且有梯级钉测。
- **`adopt.rs` 的四拒 + 损坏 preset 记录**：顺序与文案逐字对齐 dsh `index.ts:212-231`，损坏记录 fail-loud，正确。

## finder 覆盖说明

- Finder B（`crates/fr-headless`）交付 10 条，全部经主审逐条复核：8 条保留（B1→#1、B2→#5、B3→#3、B5→#7、B6→#8、B7→#9、B9→#10、B10→#11），B4 降级为 P1→#6，B8 保留为 P3→#12。
- Finder A（`crates/fr`）在 130 次工具调用后仍未调用 `report_findings`，被主审主动停止；其叙述中的候选由主审逐条独立复验：`final_drain`（→#2）、信号窗（→#4）、TUI `entryConfig`（→#13）确认为真，civil date / 日志泄漏 / pump cursor / parked 预算四条被驳倒（见上节）。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

10 条未修项全部处置完毕（Phase 0 盘点前已有 3 条修完、0 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P1-4 信号在 serve 首 poll 才注册，启动窗内走 OS 默认处置 | 已修（Phase 1） | `a_pending_signal_beats_a_parked_boot`、`a_real_sigterm_resolves_a_parked_boot` |
| P1-5 --json 语法错误事件保留 error: 前缀且仍写 stderr | 已修（Phase 1） | `json_usage_error_also_emits_the_error_event` |
| P1-6 静止闸把任何非 running 状态与解码失败读成已静止 | 已修（Phase 1） | `the_settle_gate_requires_the_idle_word` |
| P1-7 静止循环里的 read_total(...)? 把正常关机变成失败退出 | 已修（Phase 1） | `a_settle_read_during_teardown_is_the_quiet_shutdown`、`a_provider_gone_read_is_the_quiet_shutdown_before_the_bus_closes` |
| P2-8 splice_pending 只由 turn/end 清算 | 已修（Phase 10） | `canceled_splice_clears_the_pending_flag` |
| P2-9 request_exit 的 emit 失败回退 process::exit 绕过宿主有界关停 | 已修（Phase 10） | `stdout_failed_flag` |
| P2-10 shutdown_or_error 在 bus 关闭时把真实持久化失败读成成功 | 已修（Phase 10） | `swallowed_teardown_failure_leaves_a_stderr_line`、`benign_teardown_failures_stay_silent` |
| P2-11 stdio 写错误全部被丢弃，EPIPE 后静默截断且 exit 0 | 已修（Phase 10） | `live_bus_failure_still_fails_the_run` |
| P3-12 --session-id= 空附加值被当成未知选项 | 已修（Phase 10） | `session_id_empty_attached_value_reports_the_domain_error` |
| P2-13 入口行声明 config 被 facts 整体替换，TUI show-reasoning 永远读默认值 | 已修（Phase 10） | `setup_reads_show_reasoning_from_a_bare_config_document` |

<!-- review-status:end -->
