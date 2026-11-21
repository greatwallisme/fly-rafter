# LLM 核心子系统代码质量审核（fr-llm / fr-llm-retry / fr-token-meter）

- 审核对象：`crates/fr-llm`（9519 行：`generation.rs` 3045 / `assistant_stream.rs` 1102 / `projection.rs` 1088 / `adapter.rs` 1055 / `plugin_shell/channel.rs` 907 / `plugin_shell/mod.rs` 840 / `assembler.rs` 549 / `retry_policy.rs` 386 / `error.rs` 370 / `attribution.rs` 71 / `api_key.rs` 60）、`crates/fr-llm-retry`（1533 行：`plugin_shell.rs` 549 / `core.rs` 536 / `wire.rs` 214 / `persist.rs` 170）、`crates/fr-token-meter`（4988 行：`plugin_shell.rs` 1113 / `turn_usage.rs` 795 / `meter.rs` 722 / `breakdown_projection.rs` 512 / `usage_projection.rs` 438 / `surface_fold.rs` 329 / `estimate.rs` 307 / `surface_projection.rs` 288 / `route_pricing.rs` 278 / 其余）
- 审核方式：**内联单遍全文阅读**（无 subagent，理由见「审核方法说明」）+ 对位 dsh 源码逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/llm/llm/src/{assembler,error,retry-policy,index,api-key,content,message}.ts`、`packages/llm/llm-retry/src/index.ts`、`packages/llm/token-meter/src/index.ts`）+ 跨 crate 调用链追踪（`fr-agent-loop/src/{driver,llm_client}.rs`）+ 一个可执行探针（`/tmp/fr-review/m06/trimprobe.rs`，JS `String.trim()` 与 Rust `str::trim()` 的字符集差集，用 node 对照）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍；无 sweep 派活，sweep 由本轮第二遍通读承担）
- 结论：**P0 为 0，P1 三项，P2 四项，P3 三项**

  行为库质量是本次审核里最高的一档。`assembler.rs` 与 dsh `assembler.ts` 逐行同构（含 max-tokens 截断与 replay envelope 同步剪枝的「同一判定」不变量、closed 块拒绝 straggler、delta-only 协议容错）；`error.rs` 的五组 context-overflow 与五组 quota 正则与 dsh 字面一致；`retry_policy.rs` 的八条拒绝文本按 dsh 行号逐字钉住且校验顺序一致；`meter.rs` 的 fold 与 dsh `_foldEvent` 连「先算全部可失败步骤再改状态」的顺序都对齐；`projection.rs` 的 `normalizedAccessText` 与 dsh 逐字。`fr-llm-retry` 的单槽 `pending` 经查是安全的（dougong 的实例锁跨 deferred continuation 持有）。

  问题集中在生命周期的「回收面」与一处字符集语义差：**`GenerationService` 的 `prepared` 表只插不删**、**被中止的 generation 永不被 drain 因而留在 hub 里连同 FIFO 一起常驻**、**`retired` 的 JoinHandle 在 shutdown 前只增不减**——这三者都源于「dsh 靠 GC，Rust 需要显式所有权」，而 fr 没有补上显式的回收点。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 三个 crate 职责干净：`fr-llm` 是服务 + 行为库，`fr-llm-retry` 只做 waterfall 裁决（纯核心 + dylib 壳分离得很彻底），`fr-token-meter` 只做计量与三投影。回退帧（`interface` 边界：`core.rs` 不依赖 dougong、`meter.rs` `#![forbid(unsafe_code)]`）都用到了点子上；行为库与 dylib 壳的依赖方向单一 |
| 2 错误处理与鲁棒性 | 3 | `LlmError::try_new` 的五条构造校验与 dsh 一致；worker 线程 panic 会被 `catch_unwind` 兜住并补一个 terminal error chunk（`generation.rs:1185-1203`），不会让消费者永久 park；扣分于 `from_wire_retry_policy` 的 `unwrap_or_default()` 能把一个 `normal` 策略降成「零可重试码」，属于静默默认 |
| 3 并发与资源 | 2 | 每 generation 一个 worker + FIFO + `drain` 观察 `done` 才退休、`shutdown` 逐个 join，主体正确；扣分于三处无界增长：`prepared` 表（`generation.rs:1484` 只 insert，全仓无 remove）、未 drain 到 `done` 的 generation（`driver.rs:2237` abort 后 hub 条目留在 `generations` 里连同 FIFO）、`retired` JoinHandle 向量（`generation.rs:1253` 只在 shutdown 清） |
| 4 协议/序列化正确性 | 4 | `WireGenerateOptions` 结构性排除 `signal`（取消只走 `METHOD_ABORT`）是正确的设计裁决；`PrepareCallReply` 的 config/model/adapterDefaults/retryPolicy 四件套与 dsh `PreparedLlmCall` 对齐；一次性 dispatch 与 `callConfigEquals` 的闸顺序（先 CAS 后比对、不匹配则回滚 CAS）与 dsh `index.ts:997-1010` 逐条同构 |
| 5 API 与类型建模 | 3 | `GenerationSource` 五方法 + 七个默认臂的 trait 划分清晰；扣分于「不 dyn-compatible 的 AFIT」与「runtime registry 迟到」在 `adapter.rs` 顶部注释里被记为待办，而 `prepare_call` 已经按「每次调用都 mint 一个新 binding」的方式落地——契约（一次性句柄）与容器（永久表）彼此不自洽 |
| 6 可测试性 | 3 | `assembler.rs`/`retry_policy.rs`/`error.rs` 的反例密度很好（max-tokens 剪枝、臂序、八条文本）；`generation.rs` 有 begin/drain 往返、abort 可见、shutdown 三件套；但 `prepared` 表与 `retired` 向量没有任何存活断言，`from_wire_retry_policy` 的 `unwrap_or_default` 也没有反例——本清单的 P1 全部落在这些空白上 |
| 7 文档与一致性 | 3 | crate 契约卡准确，dsh 出处引用到位；扣分于 `api_key.rs` 的注释写「the same reading」，实际与 dsh 在 U+FEFF 上分歧（见 P2-5），而 `generation.rs` 的模块注释说 prepared 绑定「travels with the binding, exactly as dsh captures it in the prepared closure」——dsh 的闭包随 GC 消失，fr 的表不消失，注释掩盖了这处结构性差异 |

---

## 问题清单

### P1

1. **`GenerationService::prepare_call` 的绑定表只插不删：每步一个 prepared binding 永久常驻** — `crates/fr-llm/src/generation.rs:1484`

   ```rust
   lock(&self.prepared).insert(prepared_id.clone(), Arc::new(PreparedBinding { .. }));
   ```

   全仓对 `self.prepared` 只有两处访问：这里的 `insert`（`:1484`）与 `begin` 里的 `get`（`:1598`）。没有任何 `remove`，`shutdown()`（`:1654`）也不清它——它只 `state.stopping = true` 再 `hub.shutdown()`，`prepared` 完全不在清理范围内。

   dsh 对位（`packages/llm/llm/src/index.ts:960-1010`）：`prepareCall` 返回的是 `Object.freeze({ config, retryPolicy, ..., stream })` 一个**闭包**，`dispatched` 是本地的 `let`。没有容器，调用方丢掉引用即回收。fr 把同样的 `dispatched: AtomicBool` 挪进了 `Arc<PreparedBinding>` 并挂进一张服务级 `HashMap`，于是「一次性」变成了「一次有效、永久占位」。

   调用面是每步一次：`fr-agent-loop/src/llm_client.rs:85-97` 的 `prepare_call` 在每次请求装配时调 `METHOD_PREPARE_CALL`，随后 `driver.rs:2230` 用 `prepared_id` 走 `begin`。一个跑 200 步的会话留下 200 个 `PreparedBinding`；长驻 ACP 进程按会话累积，直到进程退出。

   每条的持有量：`config: LlmCallConfig`（provider/model/controls 的 clone）+ `Arc<dyn GenerationSource>` + `ResolvedModelInfo` 在 `PreparedRecord` 里不随绑定存（绑定只存 config），所以单条不大，但**永不为零**，且 id 计数器单调递增意味着键永不重复。

   修法：`begin` 在成功取得绑定后立刻 `self.prepared.remove(prepared_id)`（dsh 的语义正是「dispatch 之后句柄失效」）；或在 CAS 成功且 config 比对通过后删除。补一条断言「N 次 prepare 后表长回到 0」的测试。

2. **被中止的 generation 永不被 drain 到 `done`，hub 条目与 FIFO 一起常驻** — `crates/fr-agent-loop/src/driver.rs:2237` 与 `crates/fr-llm/src/generation.rs:1266`

   `pump_generation` 的循环只在 `drained.done` 时返回（`driver.rs:2259`）；任何 `?` 提前返回——`self.poll()?`（取消/关机）或 `drain` 失败——都会跳出循环。此时 `consume_stream` 只做 `drop(self.llm.abort(&generation))`（`:2237`），而 `abort` 的实现是：

   ```rust
   fn abort(&self, generation_id: &str) {
       let state = lock(&self.state);
       if let Some(generation) = state.generations.get(generation_id) {
           generation.signal.abort();   // 只置标志
       }
   }
   ```

   它不删条目。`GenerationHub::drain` 才是唯一的退休点（`:1249-1256`：`done && remove && retired.push`）。所以被取消的 generation 留在 `state.generations` 里，连同它的 `Fifo`（`Vec<StreamChunk>`，已推送的全部 chunk 仍在，因为没人调用 `take()`）与 `session: Option<String>`。

   窗口有多宽：worker 收到 abort 后会按 dsh 语义推 settlement chunk 并 `finish()`，但**没有任何人再 drain**，所以 `fifo.chunks` 的最终内容永久驻留。多轮取消（用户反复 Esc、或 subagent 超时取消）会线性累积，且每条都握着一个已退出 worker 的 `JoinHandle`（直到 shutdown 才 join）。

   修法：`abort` 除了置标志，还应在 worker 已 `done` 时立即退休（或在 abort 路径上 drain 一次丢弃）；更简单的是让 `abort` 走一条「settle-and-retire」：置标志后把 `generations.remove(id)` 的条目塞进 `retired`（FIFO 随条目 drop）。补一条「abort 后 hub 不再持有该 id」的测试。

3. **`retired` 的 worker 句柄只增不减，直到进程 shutdown** — `crates/fr-llm/src/generation.rs:1133`、`:1253`

   `drain` 观察到 `done` 时把 worker 句柄 `state.retired.push(worker)`（`:1253`）。`retired` 只在 `shutdown()` 里被 `std::mem::take` 然后统一 join（`:1292-1300`）。因此每个完成的 generation 都留下一个已退出线程的 `JoinHandle`（Linux 上 `JoinHandle` 持有 thread id + 少量元数据，线程栈已释放，但句柄本身是本进程堆上的常驻项），一个跑满的会话 = 步数条。

   dsh 没有对位概念（Node 的 promise 自然结束，无句柄）。这是 Rust 特有的「必须有人 join」义务，而 fr 选择了「攒到 shutdown 一次 join」，代价是无界常驻。

   修法：`drain` 里若 worker 已 `is_finished()`，直接就地 `join` 并把结果丢弃（`let _ = worker.join()`），只有仍在跑的才 push 进 `retired`。这样 `retired` 只装「已 done 但线程还没真正退出」的极短窗。

### P2

4. **`from_wire_retry_policy` 用 `unwrap_or_default()` 把缺失的 `retryableCodes` 降成空表，与 dsh 的默认集相反** — `crates/fr-llm/src/generation.rs:1686-1690`

   ```rust
   RetryPolicy::Normal {
       max_retries: policy.max_retries.unwrap_or(5),
       retryable_codes: policy.retryable_codes.clone().unwrap_or_default(),  // 空表
       backoff,
   }
   ```

   `WireRetryPolicy::retryable_codes` 是 `Option<Vec<String>>`（`generation.rs:306-308`，`skip_serializing_if = "Option::is_none"`）。对端只有在策略是 `normal` 且解析出 `retryableCodes: Some(..)` 时才会填它；一个 `retryable_codes: None` 的 `mode: "normal"` 报文在本 crate 内不该产生（`From<&RetryPolicy>` 对 `normal` 恒填 `Some`），但**跨插件线**上这个字段可选，而 `unwrap_or_default()` 把「缺席」解释成「一条都不重试」，与 `resolve_retry_policy` 的「缺席 → `DEFAULT_RETRYABLE_CODES`」（`retry_policy.rs:186-189`）正好相反。

   后果：任一对端发来省略该字段的 `normal` 策略（新版本字段裁剪、或第三方 provider 插件），所有错误都变成不重试——一个静默的行为降级，且没有任何诊断。这条路径有四个调用点（`plugin_shell/channel.rs:446`、`llm_client.rs:95`、`llm-retry/plugin_shell.rs:168`），其中 `llm-retry` 那条直接决定真实重试。

   修法：`unwrap_or_else(|| DEFAULT_RETRYABLE_CODES.iter().copied().map(str::to_owned).collect())`，与 `resolve_retry_policy` 同源；或把该字段在 wire 上改为必填。

5. **`normalize_api_key` 的 `trim()` 与 dsh `String.trim()` 字符集不同：U+FEFF 处的密钥 dsh 接受、fr 拒绝（已探针实证）** — `crates/fr-llm/src/api-key.rs:25`

   ```rust
   let value = raw.trim();
   ```

   Rust 的 `str::trim()` 按 Unicode `White_Space` 属性裁剪；JS 的 `String.prototype.trim()` 按 ECMAScript 的 `WhiteSpace + LineTerminator` 集合裁剪，其中包含 **U+FEFF（ZWNBSP）**，而 `White_Space` 不含它。

   探针（`/tmp/fr-review/m06/trimprobe.rs` + node 对照）：

   ```
   U+FEFF: rust trim = "\u{feff}sk-abc" (chars 7)
   node:   JSON.stringify("\uFEFFsk-abc".trim()) = "sk-abc"  (len 6)
   U+FEFF-prefixed key passes fr's printable-ASCII check: false
   ```

   后果：一个从网页/文档复制、在开头粘进一个不可见 ZWNBSP 的密钥，dsh 静默修剪后正常使用，fr 报 `IllegalCharacters`（`api_key.rs:31-32` 的 printable-ASCII 判定把 U+FEFF 判非法），并把 `INVALID_CREDENTIAL` 抛给用户。用户看到「密钥含 HTTP header 不能携带的字符」但密钥肉眼完全正常——这正是 dsh 那段注释想避免的「用晦涩 401 换本地拒绝」，fr 反向制造了一个同样晦涩的本地拒绝。

   修法：`raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')`，或显式实现 ECMAScript 的 WhiteSpace+LineTerminator 集合（`\t\n\v\f\r \u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}`）。

6. **`session` 字段随 generation 常驻，但只在 `DrainReply` 里回给消费者** — `crates/fr-llm/src/generation.rs:1116`、`:1240`

   `Generation` 持 `session: Option<String>` 仅为 `drain` 构造 `DrainReply { session_id }`。这是对的（消费方要按会话路由批），与 P1-2 是同一处：被中止的 generation 不被 drain，`session` 字符串也一起留下。单独列出是因为即便修好 P1-2 的「移除条目」，正确做法是**保留**该字段直到最后一次 drain——修 P1-2 时不要顺手把它从 `abort` 路径上丢掉，否则消费方拿不到 `sessionId`。

7. **`pump_generation` 在 `poll()` 返回 `Aborted` 后不区分「已交付前缀」与「零前缀」** — `crates/fr-agent-loop/src/driver.rs:2248-2262`

   ```rust
   loop {
       self.poll()?;                       // 取消在此返回 Err
       let drained = self.llm.drain(generation)...?;
       ...
   }
   ```

   取消发生在 drain 之后、下一轮 poll 之前：本轮已 `drain` 出的 chunk 已经 `live.push` 进 `AssistantStreamAttempt`，下一次 `poll()?` 直接返回 `DriverError::Aborted`，`live` 里**已经收到的**帧仍会被 `settle_interrupted` 用作 interrupted 块（这是对的）。但取消若发生在 drain 之前，本轮未 drain 的 chunk 就留在 FIFO 里，配合 P1-2 变成永久驻留。也就是说 P1-2 的触发频率等于「取消点落在两次 drain 之间」的概率。

   这条不是独立缺陷，是 P1-2 的触发面说明。修 P1-2 时若把 abort 做成「只在 `done` 时移除」，需注意 worker 收到 abort 后可能还差一次 drain 才 `done`——正确形状是 abort 直接退休，而不是等下一次 drain。

### P3

8. **`fr-llm-retry` 的 `sample_from_uuid` 把 UUID 前 8 字节当 jitter 源** — `crates/fr-llm-retry/src/plugin_shell.rs:66-74`。`f64::from_bits((bytes >> 12) | 0x3FF0_0000_0000_0000) - 1.0` 生成 `[0,1)` 均匀样本，数学上正确，但 UUIDv4 的版本位与变体位在固定位置，`>> 12` 后仍保留 4 位模板常量，分布有极小的结构偏置。dsh 用 `Math.random()`。不影响正确性（jitter 只需近似均匀），记录在案。

9. **`fr-token-meter` 的 `LruSessions` 用 `VecDeque` + `position` 实现 LRU，命中时 O(n)** — `crates/fr-token-meter/src/plugin_shell.rs:155-177`。`SESSION_CACHE_CAPACITY` 是小常量，实际开销可忽略；但它与 `fr-llm` 的两张无界表形成对照，说明「有界」这件事在本模块里是**逐处手工决定**的，没有统一约定——P1-1/P1-2/P1-3 正是漏掉的那三处。

10. **`attribution.rs` 的注释承诺「no path can suppress attribution」，但没有类型级约束** — `crates/fr-llm/src/attribution.rs:5-6`。`attribution_headers()` 返回固定一项，确实不可抑制；但「每个 adapter 必须调用它」靠的是各 provider crate 自觉。`rg 'attribution_headers' crates/fr-llm-*` 可查（三个 provider 都调了），属现状可接受、契约无强制。

---

## 审核方法说明

- **本轮未派 finder，采用内联单遍。** 依据：`doc/review/` 与 `findings.md` 记载的连续三批 finder（M03 leader 130 次工具调用未交付、M04 核心 97 轮未交付、M05 两路 62/99 轮未交付）都违反了「以一次 `report_findings` 终止」的 harness 契约；code-review 技能对这种情况的既定补救是「inline single pass」，并要求在总结中明说「这是没有 subagent 的单遍审核」。本轮据此执行，7 角度全部走完，未缩小覆盖。
- **`fr-llm-retry` 的单槽 `pending` 经查是安全的**：`ShellState.pending` 是 `Mutex<Option<Pending>>`，`on_event` 写、`on_next` 取。dougong 的实例锁跨 deferred continuation 持有（`dougong-dylib/src/lib.rs:2655-2690` 的 `ChainPoll` 在每个 poll 上重建链），所以同一激活的 waterfall 不会被并发穿透。这一点本轮专门查过，未报为缺陷。
- **三个 P1 都做了调用链闭环**：`prepared` 表追到 `fr-agent-loop/src/llm_client.rs:85-97`（每步一次）；未 drain 的 generation 追到 `driver.rs:2237` 与 `2248-2262`（abort 只置标志）；`retired` 追到 `:1253` 与 `:1292`（仅 shutdown 清）。三者的共同根因是「dsh 靠 GC / Rust 需显式回收」，而 fr 的回收点只设在 shutdown。
- **P2-5 用可执行探针定案**：`/tmp/fr-review/m06/trimprobe.rs` 跑出 Rust 侧字符集，`node -e` 跑出 JS 侧，两者在 U+FEFF 上分歧确定；再由 `api_key.rs:31-32` 的 printable-ASCII 判定确认 fr 的最终行为是拒绝。
- **明确未报的候选**（复核后驳回）：`assembler.rs` 的 max-tokens 剪枝与 envelope 剪枝（与 dsh 逐行同构，含「错位则整份丢弃」）；`error.rs` 的正则（五组逐字）；`retry_policy.rs` 的臂序（dsh 注释已说明 backoff 最后校验）；`meter.rs` 的 `consumed_events` 递增时机（与 dsh `_sync` 同构，先 fold 后 `+= 1`）。
- 生产树未改：`crates/` 无改动；探针只在 `/tmp/fr-review/m06/`。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

本轮无未修项：5 条在 Phase 0 盘点前已修，5 条经审核自驳不进清单。


<!-- review-status:end -->
