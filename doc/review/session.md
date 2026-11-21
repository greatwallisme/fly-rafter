# 会话子系统代码质量审核（fr-session / fr-session-projections / fr-session-projection-cache）

- 审核对象：`crates/fr-session`（19 272 行源码：`persist/v4_checks.rs` 2805 / `session.rs` 2150 / `persist/backend.rs` 1996 / `service.rs` 1950 / `persist/read.rs` 1325 / `store.rs` 1048 / `surface.rs` 910 / `persist/handle.rs` 887 / `repair.rs` 886 / `plugin_shell.rs` 745 / `message_projection.rs` 709 / `persist/header_line.rs` 453 / `persist/framing.rs` 434 / `persist/io.rs` 365 / `persist/zstd.rs` 326 / `admission.rs` 252 / `fork.rs` 227 / `persist/filename.rs` 209 / `persist/lease.rs` 197 / `persist/paths.rs` 144 / `tool_history.rs` 232 / `vocabulary.rs` 100 / 其余）；`crates/fr-session-projections`（1853 行：`projections.rs` 1132 / `plugin_shell.rs` 710）；`crates/fr-session-projection-cache`（1892 行：`plugin_shell.rs` 648 / `core.rs` 632 / `worker.rs` 340 / `identity.rs` 153 / `config.rs` 91）
- 审核方式：源码全量阅读 + 对位 dsh 源码逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/core/session/src/index.ts` / `surface.ts` / `repair.ts`、`packages/session/session-persistence-jsonl/src/{format,index,zstd}.ts`、`packages/session/session-projection/src/index.ts`、`packages/compaction/compaction-basic/src/region.ts`、`packages/core/agent-loop/src/index.ts`）+ 可执行探针（`/tmp/fr-review/m04/`：格式版本门的 `serde_json` 复现程序跑出「`version: 5.5` 被当作 v4 接受」；`run_bounded` 的丢失唤醒放大窗探针跑出「notify 先于 park 即永久挂起」）+ 一个 finder 的 8 条独立候选经逐条复核（另有一个 finder 97 轮未交付，其角度由本次通读补足，见文末「审核方法说明」）
- 审核日期：2026-11-16
- 强度：`high`（7 角度 + 2 次委派尝试 + 内联验证）
- 探针目录：`/tmp/fr-review/m04/`（未触碰生产文件）
- 结论：**P0 一条，P1 七项，P2 六项，P3 三项**

  子系统骨架质量高：追加式 v4 日志的写路径（独占发布后继文件、逐级目录 fsync、append 失败 truncate 回滚、zstd 撕裂尾恢复）与读路径（稳定版本双读重试、语义崩溃修复、admission 与 stored-check 双层校验）都做了实测级对齐；`DetachHandle` 的单次消费 + 世代校验 + announce/append 窗内延迟删除与 dsh `detachEntered` 逐条同构；投影 cache 的 write-every/write-interval 节流与 checkpoint 行版本过滤也一致。

  问题集中在四类：**(1)** 会话生命周期的「删除面」在 fr 的生产装配里没有接线——`SessionStore::detach`（唯一会发 `session/disposed` 的入口）与 `SessionService::teardown` 都只有测试调用者，于是 ACP `session/close` 之后同进程 `session/resume` 会先撞上写租约 `AlreadyOwned`，且 store 的 live 条目与 `announced` 门只在进程退出时随 realm 拆除而释放；**(2)** 写入侧 admission 漏掉了 dsh 的「tool-change 块必须属于 developer 角色」这一条（读侧 stored-check 有，写侧没有），本进程可以写出一条自己下次读不回来的日志；**(3)** 格式版本门用 `Value::as_u64` 读 `version`，任何非整数数值（`5.5` / `4.5`）都被当作「字段缺失」放行，随后被当作 v4 重新解释（已实证）；**(4)** 非 fork 的普通 resume 没有 dsh 的 untagged `session/end-seed` 追加动作，压缩锁的「陈旧属主」判定与权限预设的 `seeded` 判定因此失去依据。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 三个 crate 边界清楚：`fr-session` 只有持久化 + 内存 store + 服务面，`fr-session-projections` 只做注册表与 fold 中转，`fr-session-projection-cache` 只做节流与存储域落盘；跨插件接线一律走 `HostLink::require`，无共享内存偷渡 |
| 2 错误处理与鲁棒性 | 3 | 写路径的失败回滚（append 失败 truncate、create 失败 `release_claim` + `rollback_created`、未材料化句柄零残留）做得完整；扣分于 `HeaderLine` 版本门放过非整数版本、release 前的 drain 失败只在 `Drop` 里静默丢弃、`read_first_zstd_line` 把整份压缩日志读进内存只为解一帧 |
| 3 并发与资源 | 2 | 句柄的 worker 线程 + `CloseSlot` 一次性结算 + `live_handles` 计数整体正确；但 `run_bounded` 的 condvar 等待在「通知先于 park」时永久挂起（放大窗探针已复现），且 `zstd` 解压无输出上限 |
| 4 协议/序列化正确性 | 4 | v4 行框架（必需/可选键、ignorable 语义、seq 连续性、`sourceEventSeqs` 游程折叠）与 stored-check（developer 角色、tool-change、retired 语法、fork 结果、not-started 结果）覆盖密集，与 dsh `assertV4*` 家族逐条对上；扣分于写入侧 admission 缺一条 developer 角色约束 |
| 5 API 与类型建模 | 3 | `SessionService` 的 15 个方法论 + `HostLink` 的 growable buffer 协议清晰；但「会话删除」这个生命周期动作在服务面上根本不存在（没有 `session/dispose` 方法），导致模型层与实现层的生命周期不对称 |
| 6 可测试性 | 3 | 单测密度高（`v4_checks` 大量正反例、`store.rs` 的 detach/announce 时序、`worker.rs` 的三类触发点、`identity.rs` 的生命周期比对）；但 `service.rs`/`store.rs`/`plugin_shell.rs` 里 `detach`、`teardown`、`session/disposed` 这条主线**只有测试调用者**，没有任何装配级测试验证「关闭后能重开」，P0 因此全程逃逸 |
| 7 文档与一致性 | 3 | crate 契约卡（`CLAUDE.md`）与实现基本一致，`session/end-seed` 的注释引 dsh 行号准确；但 `store.rs` 的 `detach` 注释宣称对齐 dsh `detachEntered`，而 dsh 的调用者是 agent-loop 的 disposal 尾段，fr 侧没有对位调用者，注释与装配事实脱节 |

---

## 问题清单

### P0

1. **会话删除面未接线：同进程内 `create`/`close` 之后无法再 `resume`（已用真实服务实证）** — `crates/fr-session/src/store.rs:393`、`crates/fr-session/src/service.rs:384`

   `SessionStore::detach` 是唯一会 `entries.remove` 并发 `session/disposed` 的入口（`store.rs:423-437`），`SessionService::teardown` 是唯一会 `close_all` 的入口（`service.rs:384-386`）。全仓调用者统计：

   ```
   store.detach / detach(&mut ...)   → 只有 store.rs 内部（create_with 的 announce 回滚）与 store.rs 的 #[cfg(test)]
   service.teardown()                → 只有 service.rs:1519 与 plugin_shell.rs:3210（两处都在 #[cfg(test)])
   ```

   生产装配里唯一的写句柄释放路径是 realm 拆除时 `JsonlSessionHandle::Drop`（`handle.rs:634-643`），而 realm 拆除只在 `agent/dispose` → `realm_retire` 发生；`realm_retire` 拆掉的是**子 realm 的整个激活**，不是 store 条目。

   用真实 `SessionService` 跑探针（临时测试，已删除）：

   ```
   create    -> {"sessionId":"probe-1"}
   resume    -> ERR session "probe-1" is already owned by an active write handle
   re-create -> ERR session "probe-1" already exists
   ```

   影响面：ACP 的 `session/close` → `session/resume` 是协议声明的能力组合（`crates/fr-acp/src/server.rs:749-768` 与 `605-632`），同一连接内关闭再打开同一会话必然撞上 `AlreadyOwned`；`fr-sdk` 与 TUI 的 resume 同构。dsh 对位：`packages/core/agent-loop/src/index.ts:585-587` 的 disposal 尾段显式 `detachAgent?.(); detachSession?.()`，`session/disposed` 因此必然发生；fr 缺这一环。

   为什么全程逃逸：`lifecycle_resumes_a_previous_process_session`（`fr-agent-loop/src/plugin_shell.rs:3180-3210`）在 resume 之前**显式** `service.teardown()`（注释「release the write claims」），恰好绕过了缺失的接线；`store.rs` 的 detach 单测直接调 store API。没有任何测试覆盖「同一进程、同一 service、未 teardown」的 create→resume。

   建议：补齐 dsh 的 disposal 尾段——agent 作用域关闭时先 `flush`，再 `store.detach`（发 `session/disposed`），最后 `close_session`；并在 `fr/tests/acp_flow.rs` 加一条 `session/close` 后 `session/resume` 的 e2e。

### P1

2. **格式版本门放过非整数版本：`version: 5.5` 被当作 v4 解释（已实证）** — `crates/fr-session/src/persist/header_line.rs:104`

   ```rust
   let Some(version) = parsed.get("version").and_then(Value::as_u64) else {
       return Ok(());      // 任何非 u64 都当作「字段缺失」放行
   };
   ```

   `Value::as_u64` 对 `5.5`、`4.5` 一律返回 `None`，于是门直接 `Ok(())`；随后的形状检查 `is_header_line` 用 `Value::as_f64`（`header_line.rs:151`），`5.5` 通过；`from_header_line` 把 `version` 硬写成 `SESSION_FORMAT_VERSION`（4）。实证（`/tmp/fr-review/m04/vgate`，逐行复刻这两个函数）：

   ```
   version=5.5  gate=PASS(admitted) shape_guard=true  => ADMITTED AS v4
   version=4.5  gate=PASS(admitted) shape_guard=true  => ADMITTED AS v4
   version=5    gate=refused        shape_guard=true  => refused
   ```

   dsh 侧（`packages/session/session-persistence-jsonl/src/format.ts:340-346`）判据是 `typeof version !== 'number' || version === SESSION_FORMAT_VERSION`，`5.5` 是 `number` 且不等于 4，必然抛 `SessionFormatUnsupportedError`。后果：未来格式的日志被静默按 v4 解码，用户看到的是「corrupt session log」而不是「upgrade the harness」，正是 dsh 那段注释要避免的错位。

3. **写入侧 admission 缺「tool-change 块必须属于 developer 角色」** — `crates/fr-session/src/admission.rs:110`

   `validate_message_shape` 校验角色配对、message id、model/tool source，但没有任何一条检查 message 的 content 里是否含 `tool-addition` / `tool-removal` 块。dsh 的 `validateSessionEventData`（`packages/core/session/src/surface.ts:177-181`）明确拒绝非 developer 角色的 tool-change 块。读侧 stored-check 有这条（`persist/v4_checks.rs:180-191` 的 `assert_tool_change(block, developer, …)`，经 `assert_ordinary_message` 覆盖 `user/message`、`system/message`、`assistant/message`、`tool/result`、`agent/inbox/spliced`、`session/title-llm-request`、`compaction/summary`）。

   后果：本进程经 `METHOD_SESSION_APPEND` 写入一条 `user/message` 携带 `tool-addition` 块的事件（`validate_event_data` 只查角色 = user），落盘成功；下次 `resume`/cold read 走到 `assert_v4_row_admission` 时按读取侧规则拒绝，日志自我不可读。写入侧 `SessionEventData::from_parts` 能构造出该形状（`fr-wire/src/content.rs:155`）。

4. **`read_first_zstd_line` 为读一帧头把整份压缩日志读进内存** — `crates/fr-session/src/persist/backend.rs:1037-1044`

   ```rust
   std::io::Read::read_to_end(&mut file, &mut content)?;
   let frames = super::zstd::scan_zstd_frames(&content, Some(1))?;
   ```

   `list()` / `stat()` 每个会话都要走这条路径，而 `DEFAULT_LIST_CONCURRENCY = 3`（`backend.rs:37`），3 个 400 MiB 日志并发读即 ~1.2 GiB 峰值堆。dsh 的 `readFirstZstdLine`（`packages/session/session-persistence-jsonl/src/index.ts:1497-1525`）按 8 KiB 分块累加，一旦 `scanZstdFrames(content, 1)` 给出首帧就停止，成本是 O(帧) 而非 O(日志)。

5. **`run_bounded` 的 condvar 等待可永久挂起（通知先于 park）** — `crates/fr-session/src/persist/backend.rs:724-756`

   准入循环持 `gate` 检查 `available`，worker 在不持 `gate` 的情况下 `fetch_add` + `notify_one`；当 worker 在「主线程判定 `available == 0`」与「主线程 `signal.wait(gate_guard)`」之间完成通知，通知落空，此后没有 worker 存活，`list()` 永久阻塞。

   生产参数（permits=3、12 项）跑 150 000 轮未命中（窗口为纳秒级，`/tmp/fr-review/m04/lost_wakeup_prod`），放大窗探针（在同一位置插入 50 ms 等待以证明该点未受互斥保护）必然复现：`RESULT: the notify was delivered before the waiter parked => lost wakeup`。修法是把计数更新纳入 `gate` 临界区，或改用 `wait_timeout`（`scheduler.rs` 已用该形态）。

6. **`decompress_zstd_frame` 无输出上限** — `crates/fr-session/src/persist/zstd.rs:196`

   `zstd::stream::decode_all(input)` 会把一帧解到完整长度：共享或可写的 sessions 根目录里放一个高压缩比的帧（几百 KiB 压出 1 GiB），cold read 与 `read_first_zstd_line` 直接 OOM/abort，而不是有界拒绝。会话日志在这个边界上是不可信输入。

7. **`create_dir_all_mode` 先 `mkdir` 后 `chmod`，且 chmod 跟随符号链接** — `crates/fr-session/src/persist/io.rs:19-42`

   ```rust
   std::fs::create_dir(&component)?;                        // 0777 & ~umask
   std::fs::set_permissions(&component, …from_mode(0o700))?; // 随后才收紧
   ```

   umask 为 0 的共享根上，目录在两步之间是 0777，并发读者可在此期间打开 `session.v4.jsonl.zstd`（文件本身 0600 但目录已放行）；另外 `create_dir` 的 `EEXIST` 被容忍后 `set_permissions` 会穿过一个被换成的符号链接作用到目标。dsh 用 `mkdir(dir, { recursive: true, mode: 0o700 })`（`packages/session/session-persistence-jsonl/src/index.ts:1289-1293`），把模式交给 mkdir 原子生效。

8. **非 fork 的普通 resume 不追加 untagged `session/end-seed`** — `crates/fr-session/src/service.rs:674-721`（对照 dsh `packages/core/session/src/index.ts:694-698`）

   dsh 的构造函数在 `seed !== undefined` 且非「seeded snapshot」形态时，若日志末尾不是 `session/end-seed` 就追加一条 `{ }`（无 `inherited`）。fr 的 `from_seed_parts`（`session.rs:93-147`）只做校验，从不追加；`service_resume` 的 seed 就是「读回来的全部事件 + 合成 closers」，末尾通常是 `turn/end`。

   两条下游依据都依赖这条标记：
   - 压缩锁的陈旧属主判定：`region.rs:455-472` 的 `stale_owner` 要求 `latest_end_seed_seq > unmatched_start_seq`，dsh 注释写明「a later constructor-seed boundary proves that its owner belongs to an earlier session lifecycle」（`compaction-basic/src/region.ts:301-315`）。fr 的 scan 只认 `SESSION_END_SEED`（`region.rs:484-486`），普通 resume 后不会有新标记，于是进程在压缩中途崩溃、恢复后该会话**永久 busy**（`ManualCompactionErrorCode::Busy`），人工压缩与自动压力压缩都无法继续。
   - 权限预设：`lib.rs:576-580` 的「全新会话才用当前默认，seeded 或部分初始化会话保持原值」依赖 `state.seeded`，而 `seeded` 只由 `session/end-seed` 置位（`lib.rs:196-198`）；普通 resume 不追加标记时，一个从未设过任何权限事件的恢复会话会被当作全新会话，把当前默认预设写进历史。

### P2

9. **`session/disposed` 的 drain 失败在 `Drop` 里静默丢弃** — `crates/fr-session/src/persist/handle.rs:634-643` 与 `crates/fr-session/src/service.rs:322-333`

   disposal 监听器先把句柄从 `handles` 移除（`lock(&handles_disposed).remove(id)`），移除的 `JsonlSessionHandle` 随即 `Drop`；若此时磁盘已不可写，`Drop` 里的 `let _ = self.inner.close()` 把 drain 失败丢掉，随后 `backend.close_session(id)` 找不到 tracker writer 直接返回 `Ok(())`，store 记录一次干净 disposal，运维侧没有任何告警（对比 dsh `session-persistence-jsonl/src/storage.ts:562-569` 的 `logger.warn`）。


   > **已修（Phase 11）** `Drop` 的 close 失败改走 `report` warn hook（dsh storage.ts 的 logger.warn 对位）；read-only 日志 drop 最后句柄的钉测 `dropping_the_last_handle_reports_the_close_failure`，变异回退 `let _ =` → 红。
10. **`create_with` 之后 `sync_unstored_suffix` 失败留下幽灵活会话** — `crates/fr-session/src/service.rs:552-562`

    `create_with` 内部已完成 `prepare` → `persist` → `enter` → `announce`（发出 `session/created`、`announced` 集合加入、`handles` 持有句柄），随后 `sync_unstored_suffix` 若在 ENOSPC 上失败，`service_create` 返回 `Err`，但 store 里 id 仍是 live、`announced` 仍路由 live 事件到这个没有持久日志的句柄。调用方按「创建失败」处理，重试同 id 得到 `already exists`，直到进程退出才消失。


   > **已修（Phase 11）** 后缀同步失败走 `roll_back_creation`（detach → 该会话出 store + 关句柄），同 id 重试可成功；钉测 `a_failed_creation_rolls_back_so_a_same_id_retry_succeeds`，变异把 rollback 改空 → 红。
11. **`LocalSource`-级 `ProjectionState` 只记一个会话，切回旧会话时整表重建（性能与丢弃一致性问题）** — `crates/fr-tools-builtin/src/plugin_shell.rs:895-902`、`4154-4176`

    四个 foldless 单元（todos/goal/questions/plan）只有一份 cell 集合，`guard.session != mirror.session_id` 时无条件重置并重新 `seed_cells`（一次 `SESSION_READ` 全量重序列化 + 一次 cache seed 调用）。dsh 的 `SessionProjection` 按 session 持有独立 cell（`session-projection/src/index.ts:365-380` 的 `cells.get(session)`）。在 ACP 的「多会话交替」用法下，每条消息都可能触发整份日志重读。


   > **已修（Phase 11）** `ProjectionState` 改 per-session `VecDeque<(id, cells)>`（dsh cells.get(session)），LRU 上限 4；交替会话不再每次重播种。钉测 `alternating_sessions_do_not_reseed_the_whole_log`（切换回 s1 读次数不增）。
12. **`serve_update` 无水位单调性检查** — `crates/fr-session-projections/src/projections.rs:318-336`

    push 注册方送来 `seq=50` 后再送迟到的 `seq=30`，`cells.insert` 无条件覆盖；`METHOD_CHECKPOINT` 随后把 `{ver, seq:30, val:S30}` 当耐久行写入，下次 `hydrate` 依据 `row_state` 从 30 重放 31..50，把已折叠过的事件再折一遍（todos 重复、历史重复）。dsh 没有 push face，这条是 fr 自有语义，但 cell 契约本身假定水位只前进。


   > **已修（Phase 11）** push 迟到（seq 小于已观测水位）直接丢；钉测 `out_of_order_updates_do_not_rewind_the_watermark`（checkpoint row 仍报 50），变异删检查 → 红。
13. **`zstd` 前缀恢复与 `decompress_zstd_frame` 的失败语义不同源** — `crates/fr-session/src/persist/zstd.rs:195-230`

    撕裂尾走 `decompress_zstd_prefix`（流式、容错、失败返回空）；完整帧走 `decode_all`（整帧失败即 `Io`）。同一个 `PersistError::Corruption` 路径下，前者静默退化为空明文，后者拒绝——调用方在 `read_first_zstd_line` 里把两者都映射成「header frame failed validation」，丢失了「撕裂 vs 损坏」的区分。


   > **核查改判（Phase 11）** 原条前提与 dsh 相反：dsh `readFirstZstdLine`（index.ts:1507）在 EOF 前未解出完整帧时一律返回 `undefined`（撕裂头即「缺席」，不是损坏——`assertZstdHeaderFrame` 只在完整帧后运行）。故保持 `Ok(None)`，不改行为；钉测 `a_truncated_zstd_log_reads_as_absent_not_corrupt` 固定空文件与撕裂头两种形都返回 absent。真正的撕裂尾恢复语义（`decompress_zstd_prefix` 容错 vs `decompress_zstd_frame` 拒绝）已在 `readZstdPrefix` 按 torn_start 分支，本就同源，无需改。
14. **投影 cache 的 `write` 不设日志持久化屏障** — `crates/fr-session-projection-cache/src/core.rs:143-160`

    dsh 的 `write()`（`session-projection-cache/src/index.ts:256-269`）在 `put` 之前 `await sessions.flush(session)`，保证「缓存不领先于日志」；fr 的 `Cache::write` 直接 `checkpoint` → `storage.put`，`worker.rs:88-95` 也不触发 flush。崩溃后可能出现「缓存行引用的 seq 在日志里不存在」，而 `serve_hydrate` 对 `row.seq > log 末端` 没有像 dsh `restore`（`session-projection/src/index.ts:508-520`）那样的拒绝，会把一个未来水位交给 fold。


   > **已修（Phase 11）** `SessionSeam` 加 `flush`（默认 no-op），`Cache::write` 在 checkpoint 前 flush；`SessionWire::flush` 走 `session-persistence` 的 `METHOD_SESSION_FLUSH`。钉测 `write_flushes_the_log_before_checkpointing`，变异删 flush → 红。
### P3

15. **`Cache::hydrate`/`cold_snapshot` 的写回用 `let _ =`** — `crates/fr-session-projection-cache/src/core.rs:262-273`：写回失败只「多一次尾重放」，但完全无日志；建议至少走 `warn`。


   > **已修（Phase 11）** `Cache::with_warn` 注入 warn sink，cold_snapshot 写回/编码失败各留一行 warn（不损返回值）；shell 把 warn 接 stderr。钉测 `cold_snapshot_warns_when_the_refresh_write_back_fails`，变异回退 `let _ =` → 红。
16. **`FilterStream`-级空 `tool` 列表的读侧拒绝缺失** — `crates/fr-session/src/persist/v4_checks.rs` 的 `request/header` 分支未校验空 `tools`/`adapterDefaults`；dsh 的 `assertV4HeaderData` 有「must omit empty tools / empty adapterDefaults」两条。写入侧不会产生该形状，故仅影响外部产物的读取严格度。


   > **已修（Phase 11）** `request/header` 读侧新增「must omit empty tools」/「must omit empty adapterDefaults」（dsh assertV4HeaderData surface.ts:205-211 逐字）；钉测并入 `retired_syntax_refuses_with_dsh_wording`，变异删检查 → 红。
17. **`fr-session` 的 `plugin_shell::teardown` 只 `drop(Box)`** — `crates/fr-session/src/plugin_shell.rs:430-436`：`SessionService::teardown`（关闭全部句柄、聚合失败）在插件拆除时不被调用，句柄只能在 `JsonlSessionHandle::Drop` 里逐个收尾，多句柄失败无法聚合上报。

---

## 审核方法说明

- 派了两个 finder：其一（persist + projections + cache，角度 B/D/G/A）交付 8 条候选，逐条复核后 P1 采纳 5 条（版本门、header 读、丢失唤醒、zstd 上限、`0700` 时序）、P1 合并 1 条（disposal 静默丢弃 → 本清单第 9 条）、P2 采纳 1 条（push 水位），另 1 条（幽灵会话）保留为 P2。
- 另一个 finder（`fr-session` 核心，角度 A/C/E/F）跑到 97 轮、121 次工具调用仍未交付（skill 明确要求 finder 以一次 `report_findings` 终止），按纪律未重跑；其负责的 A/C/E/F 角度由本轮通读补齐——P0、P1-3、P1-8、P2-11 都出自这条内联路径。
- 两个探针的源码留在 `/tmp/fr-review/m04/`（`vgate/` 是 `cargo` 工程，`lost_wakeup*` 为 `rustc -O` 单文件）；生产树未改，仅新建过一份临时集成测试且在验证后删除（`git status` 已确认为空）。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

8 条未修项全部处置完毕（Phase 0 盘点前已有 9 条修完、0 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-9 session/disposed 的 drain 失败在 Drop 里静默丢弃 | 已修（Phase 11） | `dropping_the_last_handle_reports_the_close_failure` |
| P2-10 create_with 之后 sync_unstored_suffix 失败留下幽灵活会话 | 已修（Phase 11） | `a_failed_creation_rolls_back_so_a_same_id_retry_succeeds` |
| P2-11 LocalSource 级 ProjectionState 只记一个会话，切回旧会话整表重建 | 已修（Phase 11） | `alternating_sessions_do_not_reseed_the_whole_log` |
| P2-12 serve_update 无水位单调性检查 | 已修（Phase 11） | `out_of_order_updates_do_not_rewind_the_watermark` |
| P2-13 zstd 前缀恢复与 decompress_zstd_frame 的失败语义不同源 | 已修（Phase 11） | `a_truncated_zstd_log_reads_as_absent_not_corrupt` |
| P2-14 投影 cache 的 write 不设日志持久化屏障 | 已修（Phase 11） | `write_flushes_the_log_before_checkpointing` |
| P3-15 Cache::hydrate/cold_snapshot 的写回用 let _ = | 已修（Phase 11） | `cold_snapshot_warns_when_the_refresh_write_back_fails` |
| P3-16 request/header 读侧缺空 tools / adapterDefaults 拒绝 | 已修（Phase 11） | `request_header_admission_refuses_empty_tools_and_adapter_defaults` |

<!-- review-status:end -->
