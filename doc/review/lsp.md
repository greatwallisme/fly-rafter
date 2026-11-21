# LSP 子系统代码质量审核

- 审核对象：`crates/fr-lsp`（主）、`crates/fr-lsp-stdio`、`crates/fr-tool-lsp`
- 审核方式：纯源码阅读（未编译、未跑 clippy、未跑测试）；关键结论另做 dsh 源码 / dougong 内核交叉核对
- 审核日期：2026-11-14
- 结论：**P0 为 0，方向正确，暂不建议合并**——`fr-lsp-stdio` 有 8 项 P1 需在本切片或紧邻切片清掉（fail-open 入参、激活失败零诊断、abort 探针 fail-open、死配置、pending 泄漏、teardown 无界、panic 跨 FFI、有损写入）

> **修复状态（2026-11-19 收口）**：Phase 8e 收口 15 条 P1；最后一处残留（`teardown` 的
> `lock().expect("entries lock")` 在 `extern "C"` 栈内）已改 `PoisonError::into_inner`（Phase 17c）。

## 总体结论

三层切分干净：`fr-lsp` 只做注册表与路由（不碰协议），`fr-lsp-stdio` 独占连接/协议/进程池，`fr-tool-lsp` 独占工具面与渲染。没有协议代码泄漏到注册表层，没有领域 crate 反向依赖入口 crate；`fr-lsp` 在转发前就释放了注册表锁，没有把锁带进 provider 的 `require`，这是有意的正确设计。协议骨架（帧边界、UTF-16 协商、transient didOpen/didClose、`$/cancelRequest`+grace+terminate 阶梯、单一 transport 重试）实现得扎实，provider 核心通过三个 trait 完全可测。

问题集中在三处：

1. **fail-closed 在"服务面入参"和"可选能力"上被大面积破坏**。必填字段用 `unwrap_or_default()` / `unwrap_or(0)` 兜底，形成一条真实的错误链：`fr-lsp` 缺 `operation` → 前转 `Value::Null` → `fr-lsp-stdio` 兜成 `""` → `translate.rs:15` 的 `_ => "textDocument/hover"` → 最终在 `0:0` 位置跑一次 hover 并返回"合法但答错"的结果。同理，abort 探针 `require` 失败被当作"未取消"，用户取消永久失效。
2. **错误路径与资源路径无界**。`pending` 表在写失败/取消成功后不清理；reader 以 10Hz 跨插件 FFI 空转；`teardown` 逐实例同步 `dispose`（最坏每实例约 6s）并 `join` 无硬上限，而内核 teardown 必须等它返回；`shutdown-timeout-ms` 被解析、被 schema 化、被测试，却从未在生产代码里读取。
3. **`extern "C"` 栈内的 `lock().expect()`**（三个 crate 共 13 处）与项目一级风险（dylib panic = abort 宿主）直接冲突，且与 `fr-mcp-core` 统一的中毒容忍策略不一致。

`fr-lsp-stdio/src/plugin_shell/tests.rs` 是**只有一行文档注释的空文件**：装配层（`build_entries` 的全有或全无、`register_with_registry` 的 register+grant+watch、`teardown` 的 dispose 序列、`serve_query` 的默认值）零测试，而 provider 测试全部绕过 shell 直接构造 `Provider`/`Instance`。装配完备性最需要钉的地方恰好是盲区。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件模型 | 4 | 三层职责干净、无协议泄漏、锁不跨层；扣分于 `register` 无回滚与扩展名归一化跨 crate 重复 |
| 2 错误处理与鲁棒性 | 2 | 服务面必填字段大量默认值兜底、未知 operation 落到 hover、abort 探针静默 false、setup 丢弃全部错误文本 |
| 3 并发与资源 | 2 | `pending` 错误路径不清理、10Hz 跨插件轮询、teardown/join 无总上界、13 处中毒即 panic |
| 4 协议正确性 | 3 | 帧/UTF-16/取消阶梯正确；扣于"整生命周期预算"实际按阶段各给一份、编码协商失败被误判为 transport、stdout 4 MB 硬编码与解码上限不一致 |
| 5 API 与类型建模 | 3 | trait 边界与 newtype 用得好；`closed` 是死防御、操作词表无 enum、`LspRegistry` 公开面吃 `serde_json::Map` |
| 6 可测试性 | 3 | provider 核心有真实 fake 并覆盖取消/超时/重试；但 shell 全未测，且 `disposed_state_refuses` 是只断言自己刚写的 flag 的假测试 |
| 7 文档与一致性 | 3 | 模块文档总体准确；`timeout_ms`、`shutdown_timeout_ms` 两处文档与代码漂移，`let _ = owner` 是残留 |

---

## 问题清单 · fr-lsp

### P1

1. **panic 跨 FFI**：`plugin_shell.rs:217-222`、`:242`、`:294-298` 三处 `lock().expect("registry lock poisoned")` 位于 `unsafe extern "C" fn call`（:341）的调用栈内。Rust 不允许 unwind 穿过 `extern "C"` 边界，任何一次 panic 都会 **abort 整个宿主进程**（不是丢一次请求），而此刻内核正持有该实例锁。同仓 `fr-mcp-core/src/protocol.rs:389` 全部用 `unwrap_or_else(PoisonError::into_inner)`。建议：加一个 `lock_registry()` 辅助统一中毒容忍。

2. **`activation_alive` 把宿主错误当"已死"，误删活注册**：`plugin_shell.rs:114-117` 用 `== STATUS_OK` 判存活，任何非 OK（含 `STATUS_HOST_ERROR`/`STATUS_FAILED`）都算死 → `prune_dead`（`registry.rs:219-229`）会把这些 owner 的 provider 连同扩展名路由**永久删除**，此后查询返回 `LSP_UNAVAILABLE`。一次瞬时宿主错误就丢光注册，且没有恢复路径。fail-closed 的方向应当是"不删"。建议：只把明确的 `STATUS_INACTIVE` 当死，其余状态保守保留并让本次查询显式失败。

3. **入参 fail-open 链的源头**：`plugin_shell.rs:253-260` 把缺失的 `operation`/`position`/`workspace_root` 以 `Value::Null` 前转，而不是拒绝。经 `fr-lsp-stdio`（第 9 条）与 `translate.rs:15` 的 `_ => "textDocument/hover"`，最终变成一次 `0:0` 的 hover 查询。建议在 `serve_query` 硬校验（operation 四值枚举、position 非负整数、workspace_root 非空），缺失即 `LSP_BAD_REQUEST`。

### P2

4. `plugin_shell.rs:363` + `:392` → `closed: AtomicBool` 是**不可达的死防御**：`teardown` 先 `Box::from_raw`（:391）取得所有权，再 `store(true)`（:392），函数返回时才释放；任何合法 `call` 都被内核的 teardown-quiescence 挡在 `teardown` 之前（dougong `fiber.rs:1352-1358`、`timeout.rs:57-65`），能读到 `true` 的调用必然已持有失效 handle（UAF）。`tests.rs:116` 只构造 `false`，`LSP_DISPOSED` 分支零覆盖。建议：删除字段与分支，把"内核保证 call 与 teardown 不重叠"写进模块文档；不要给它补测试（补不出合法路径）。
5. `plugin_shell.rs:242-243` → 持 registry 锁调用 `activation_alive`（每 owner 一次跨插件 FFI）。**不构成死锁**：dougong 的探针只读全局 `LIVE_ACTIVATIONS`（`dougong-dylib/src/lib.rs:797-800`、`:1885-1902`），不取 owner 实例锁，无锁序环。真正的问题是 N 个 owner = N 次 FFI 全在锁内，register/release 与所有并发查询被串行阻塞。建议：先在锁外快照 owner 并探测，再取锁按集合差异批量摘除。
6. `plugin_shell.rs:187-207` → `service` 只校验"是字符串"，空串也接受 → 注册成功，查询时 `require("")` 必失败，故障从激活期推迟到每次查询。建议 `service.trim().is_empty()` 直接 `LSP_INVALID_PROVIDER`。
7. `plugin_shell.rs:286-298` → `RELEASE_BY_OWNER` 直接信任请求体里的 `owner`，而注册路径用内核权威的 `caller_activation`（:210）。当前 `fr-lsp` 未向任何插件 grant 自身 face，故不可达；一旦将来 grant 出去，等于允许被授权者摘除他人路由。建议做调用方校验，或在文档里声明"仅允许内核 watch 投递"。
8. `plugin_shell.rs:36-39` → `MAX_REPLY_CAPACITY`(16 MiB) 与 `HostSeam::require` 的增长缓冲循环在 `fr-lsp`/`fr-lsp-stdio`/`fr-tool-lsp`/`fr-mcp*` 各写一份（约 40 行 × 4）。建议下沉 `fr-wire::outbound` 为 `require_grow(host, service, method, payload, ceiling)`。
9. `plugin_shell.rs:95` → `caller_activation` 用固定 64 字节缓冲；返回 `STATUS_CAPACITY` 时一律变成 `None`，然后报 `LSP_OWNER_REQUIRED`（语义错误：不是"没有激活"，而是"读不到激活"）。建议区分两种失败。**（保持现状，2026-11-20 裁定：ABI 该回复是极小的 `{"activation":N}`，固定缓冲在协议上不可能溢出，动态缓冲只多一次分配。）**
10. 缺"注册/释放并发"与"中毒恢复"测试：`registry` 的原子性有测，`Shared` 层的锁语义完全没覆盖。

---

## 问题清单 · fr-lsp-stdio

### P1

11. **激活失败零诊断**：`plugin_shell.rs:687-708` 五处失败分支全是 `return std::ptr::null_mut()`——JSON 解码（:687）、`validate_plugin_config`（:690）、`parse_config`（:693）、`build_entries`（:703）、`register_with_registry`（:706）。其中 :703 是 `let Ok(entries) = build_entries(...) else { return null }`，把 `"executable \"rust-analyzer\" could not be resolved"` 这类唯一可操作的错误直接丢弃；:631-636 / :640-648 已经拼好的诊断串也被整段丢掉。建议每处 `diagnostics::line(...)` 后再返回 null。
12. **部分注册泄漏**：`plugin_shell.rs:600-652` 逐个 `register_provider`（:626），任一失败或 `grant`（:638）/`watch`（:644）失败都返回 `Err` → `setup` 返回 null，此时**不会有 teardown**，但已注册的 provider 仍挂在 `fr-lsp` 注册表里（owner = 本激活），只能等 `activation_alive` 判死后的下一次查询清理；在此之前这些扩展名路由指向一个永不响应的 face。建议失败时按已注册 id 逆序调 `RELEASE_BY_OWNER`。
13. **入参 fail-open**：`plugin_shell.rs:516-559` → `operation`/`file_path`/`workspace_root`/`language_id` 用 `unwrap_or_default()`，`position` 用 `unwrap_or(0)`，`timeout_ms` 用 `unwrap_or(60_000)`，`abort_token` 用 `unwrap_or(0)`。配合 `translate.rs:15` 的 `_ => "textDocument/hover"`，缺 operation 的请求会变成一次合法 hover。服务面是内核可直达的，这是最直接的 fail-closed 违反。建议全部改 `ok_or_else(|| LSP_BAD_REQUEST)` + operation 枚举校验。
14. **abort 探针 fail-open**：`plugin_shell.rs:418-435` 的 `ToolsProbe::state` 在 `require` 失败或 JSON 解码失败时返回 `(false, None)`，`provider.rs:421-446` 据此认为"未取消" → tools 服务缺席/异常时，用户取消被永久忽略，查询跑满整个预算。建议探针返回 `Result`，失败时让本次查询以显式错误码失败（或首次失败后终止等待）。
15. **`pending` 表错误路径泄漏**：`provider.rs:370-449` 只在收到响应（:272）或 `mark_closed`（:242-248）时清理。写失败（:384-391 直接 `?`）、超时/取消但在 grace 内收到响应（:407/:432 的 `wait` 返回 `Some`）两条路径都不 `remove(&id)` → 每次失败调用泄漏一个 `Arc<Pending>`（Mutex+Condvar），workspace 实例长期存活即无界增长。建议用 Drop guard 或在所有返回路径显式移除。
16. **`shutdown-timeout-ms` 是死配置**：`config.rs:50`/`:235-238` 解析、`config.rs:294` 断言默认值、`fr-schema/src/registry.rs:1736` 有 schema 条目，但**生产代码从未读取**（全仓仅 config 自身、测试、以及 `provider.rs:1074` 的测试夹具）。`dispose`（`provider.rs:457-478`）用的是 `kill_grace_ms`。这与 dsh 1:1 声明不符。建议 `request("shutdown", ..., shutdown_timeout_ms)`，`exit` 后再给 `kill_grace_ms`。
17. **teardown 无总预算**（已修，2026-11-19 review-leftover-remediation Phase 5）：`plugin_shell.rs:768-782` 对每个 provider 同步 `dispose_all()`，而 `dispose` 是 `shutdown`（预算 `kill_grace_ms`）+ `exit` + 两次 `wait` + `join`，默认 2s 时单实例最坏约 6s，多 server × 多 workspace 线性叠加；内核 teardown 必须等它返回（dougong `fiber.rs:1352`），卸载可被拖到数十秒且不可中断。建议：`teardown` 设总预算，超预算直接 `terminate` 并放弃等待；`reader.join()`（:474-477）同样需要上界（读线程是 daemon 语义，可用 `is_finished()` 轮询后放弃）。
18. **panic 跨 FFI**（已修，2026-11-19 review-leftover-remediation Phase 5）：`plugin_shell.rs:506`（`entries lock`）与 `:776`（teardown 的 `entries lock`）位于 `extern "C"` 栈内；`provider.rs` 另有 28 处（`:188/198/210/232/237/245/272/382/474/494/733/741/798/822/828/847/929/933/946/949/962/965/973/989/1001/1023/1055`）。`Pending::wait`（:210）的中毒会让**读线程**也 panic，之后 `mark_closed`（:237/245）再 panic，形成级联。`Provider::query` 的 `# Panics` 文档（:708-710）只是把这件事写成"a panicked holder is a bug"，并没有消除 abort 风险。
19. **有损写入**：`plugin_shell.rs:340` → `write_stdin` 用 `String::from_utf8_lossy(data)` 转成 `String` 再发。LSP 报文是 UTF-8 JSON，正常路径无损；一旦出现非法字节，`U+FFFD` 替换会**静默改变报文长度**，与已写出的 `Content-Length` 不符，服务器侧解码失败且本侧无从得知。建议 `std::str::from_utf8` 失败即返回 `Err`。

### P2

20. **整生命周期预算实际按阶段各给一份**：`provider.rs:143` 的文档写 `timeout_ms` 是 "budget for the whole lifecycle"，但 `initialize`（:540-552）拿一份完整 timeout，文档请求（:627-632）再拿一份，再加取消 grace → 60s 预算可跑成约 122s；而工具面 `timeoutMs`（`fr-tool-lsp/plugin_shell.rs:235`）用同一个配置值，工具层必然先超时。建议按 `Instant` 算剩余预算逐阶段扣减，`initialize` 用独立小预算。
21. `provider.rs:392` + `:762` → `Instant::now() + Duration::from_millis(request.timeout_ms)`：`timeout_ms` 在服务面未做上界校验（`plugin_shell.rs:545-554` 只要求整数），`u64::MAX` 会溢出 panic（debug）或得到荒谬截止（release）。工具面有 `MAX_TIMER_DELAY_MS` 夹取，服务 face 可被直接调用。建议在 `serve_query` 就夹取到 ABI timer 上限。
22. `provider.rs:553-558` → `negotiate_position_encoding` 失败被 `ProviderError::transport` 包装 → 触发"单一 transport 重试"，重开进程、再被同一个服务器以同一编码拒绝，最终报 `LSP_TRANSPORT` 而不是"编码不支持"。建议新增非 transport 的 `LSP_UNSUPPORTED_ENCODING`。
23. `provider.rs:268` → 响应帧只认 `Value::Number` 且 `as_i64()` 成功才匹配；**字符串 id 的响应被静默丢弃**（LSP 允许 string|number），该请求挂到超时，表现为"服务器不理我"。
24. `provider.rs:612` + `:634` → 每次查询都 `didOpen` 且 `version: 1`，`didClose` 的失败被 `let _ =` 丢弃。若 `didClose` 失败，服务器保留旧文本，下次 `didOpen` 送同一 URI 的 version 1 新文本——按 LSP 语义是"版本未前进"，部分服务器会忽略或报错，结果是**用旧文本算出的位置结果**且无错误。建议 didClose 失败即标记实例不可用（现在只在 didOpen 失败时置 `disposed`，:617-619）。
25. `plugin_shell.rs:325` → stdout `max_bytes: 4_000_000` 硬编码，解码器上限却是 `max_message_bytes`（默认 16 MB）→ 4–16 MB 的合法响应被 subprocess 面截断，帧解析随即判流损坏并杀连接。建议由 `max_message_bytes` 派生。
26. `plugin_shell.rs:360-375` → `read_output` 对缺失 `text`/`next_offset`/`sealed` 全部默认（空串/`from`/`false`）→ 畸形应答时 reader 永远"读到空且未 seal"，10Hz 空转到查询超时，故障点被掩盖。建议缺字段即 `Err`，让 `read_loop` 走 `mark_closed`。
27. `plugin_shell.rs:487` + `provider.rs:417` → reader 以 `read_output(..., 100)` 紧循环轮询（每实例每秒 10 次跨插件 FFI，空闲时也照跑）；`pending.wait(50ms)` 在没有 abort 探针时也是无意义唤醒。多 workspace 时线性放大。建议 subprocess 面提供可阻塞读，或指数退避到约 1s。
28. `provider.rs:340-363` → reader 线程 `spawn` 失败直接 `Err`，已 spawn 的子进程（:340）无人 `terminate` → 子进程与管道泄漏，`ConnectionState` 无 `Drop` 兜底。`Provider`/`Connection` 也都没有 `Drop`，唯一保证回收的路径是 `teardown → dispose_all`；reader 线程持有并使用拷贝的 host vtable，任何漏掉的 dispose 都是"孤儿进程 + vtable UAF"。建议 `Connection: Drop`（terminate + 有界 join）作最后防线。
29. `provider.rs:291-322` → 服务端反向请求的应答由 reader 线程写入 stdin，与查询线程的写入并发出现在同一管道，正确性依赖"subprocess 面单次 write 原子"这一未在此处声明的契约。建议在 `ConnectionState` 内加写锁串行化整帧，或注明依赖。
30. `config.rs:190-206` → `args` 里非字符串元素被 `filter_map` 丢弃、`env` 里非字符串值被丢弃 → 配置笔误静默变成"少一个参数"，不是拒绝。与 `positive()` 的严格风格不一致。建议遇非字符串即 `ConfigFailure`。
31. `config.rs:20-22` + `Cargo.toml:20` → 声明了 `fr-timeout` 依赖却从未使用，同时手抄 `MAX_TIMER_DELAY_MS = 2_147_483_647` 并注释"fr-timeout 是单一真源"；`fr-tool-lsp/plugin_shell.rs:56` 又抄了第三份（且没有该依赖）。建议直接用 `fr_timeout` 常量。
32. `plugin_shell.rs:650` → `let _ = owner;`：`owner` 取到后不使用（真正 owner 由内核在 `register_provider` 内部取 `caller_activation`）。要么删掉这次 `self_activation()`（少一次 FFI），要么用它校验服务端回传的 owner 形成闭环。
33. `plugin_shell.rs:746` + `:748` → 与 `fr-lsp:363` 同构的 `closed` 死标志；且 `LSP_DISPOSED` 体只有 `{"code":...}`，`fr-lsp:364` 是 `{code,message}`，两处形状不一致。
34. `framing.rs:88` → `body_start + usize::try_from(content_length).unwrap_or(usize::MAX)` 未检查加法溢出；`config.rs:217` 的 `max-message-bytes` 只有下界、无上界，配成接近 `u64::MAX` 时 debug 会 panic。建议 `checked_add` + 给 `max_message_bytes` 加上界（如 ≤ 256 MB）。

### Nit

35. `framing.rs:95` 用 `Vec::drain(..body_end)` 逐帧搬移整缓冲，批量合并帧时 O(n²)；`framing.rs:100-104` 的 `find` 每次从缓冲区起点重扫，逐字节到达的帧也是 O(n²)。建议游标 + 扫描位置缓存。**（半修，Phase 14：`find` 一半已改 `scan_from` 游标线性扫描；`drain(..body_end)` 保留——帧连续消费时总搬移量等于剩余字节数，它是 std 唯一的区间删除手段，无行为可测，属复杂度条目而非缺陷。）**
36. `framing.rs:108-129` 不校验 `Content-Type: ...charset=utf-8`（LSP 规范要求），当前不构成问题。
37. `provider.rs:186-194` 的 `Pending::complete` 是"先到者胜"，未说明重复完成（响应与 `mark_closed` 竞争）时丢弃后者是刻意的。
38. `provider.rs:417` 的 50ms 与 `:487` 的 100ms 是魔法数，建议提成命名常量或配置。
39. `plugin_shell.rs:89` 的 16 MiB 上限错误体是裸字节串，与其它路径的 `{code,message}` 形状不同。

---

## 问题清单 · fr-tool-lsp

### P1

40. **激活失败零诊断**：`plugin_shell.rs:462-470` 的 JSON 解码、`validate_plugin_config`、`Config::parse` 三条路径都 `return null`，其中 `Config::parse` 已返回精确到字段的错误串（如 `"timeout-ms must be ... no greater than 2147483647"`），被 `is_err()` 直接丢弃。配置错误表现为"插件未激活"。建议统一走 `diagnostics::line`。
41. **section 注册无回滚**：`plugin_shell.rs:394-445` 的顺序是 section（:404）→ tool（:417）→ grant（:438），后两步任一失败都返回 `Err`，`setup` 返回 null，但**已注册的 section 不会回滚**（:556-557 说明 section 只在 teardown 显式反注册）→ 提示词里残留一个指向不存在工具的工具说明，且这里没有 `fr-lsp` 那样的懒清理。建议把 section 注册放到最后，或失败分支显式 `METHOD_UNREGISTER_SECTION`。
42. **panic 跨 FFI**：`plugin_shell.rs:437`（`setup` 路径）与 `:546`（`teardown` 路径）的 `lock().expect("tool id lock poisoned")` 都在 `extern "C"` 栈内；setup 阶段尤其不可接受（激活失败应返回 null，而不是杀进程）。
43. **假测试**：`plugin_shell/tests.rs:275-288` 的 `disposed_state_refuses` 只 `store(true)` 后 `load()` 断言自己刚写入的值，**从未调用 `dispatch`/`call`** → `LSP_DISPOSED` 分支实际零覆盖，却给评审一个"已测"的假象。建议改为构造 `ShellState` 后经 export 的 `call` 断言 `STATUS_FAILED` + `LSP_DISPOSED`；若按第 4 条应删该分支，则连测试一起删。
44. **setup/teardown 未测**：`plugin_shell/tests.rs:121-170` 的 `lsp_registration_pins_the_row`/`lsp_section_registration_pins_the_row` 直接调 `tool_registration` 与 `register_face`，`setup`/`teardown` 完全没执行；"teardown 是否真的反注册了工具行与 section""grant 是否在注册之后"均无断言。按项目判例"可以 fake vtable 应答，不许 stub setup"，这里 stub 的正是 setup。建议补一条 fake host 记录 require/grant 序列的端到端：断言 section→tool→grant 顺序与 teardown 的 tool→section 顺序。

### P2

45. `plugin_shell.rs:334-348` → `kind` 为 `"locations"` 之外的一切值（含缺失、拼错）都走 `format_hover` → 畸形结果被渲染成 `"No hover information."`，错误被吞成正常文本。建议 `match` 穷举，其余返回 `ShellFailure`。
46. `plugin_shell.rs:306-317` → provider 错误体解码失败时 `unwrap_or(Value::Null)`，code/message 兜成 `LSP_UNAVAILABLE`，原始 `_status` 被丢弃 → "服务未注册"与"服务内部错误"不可区分。建议保留 status 与 body 摘要。
47. **`catalog_gen::LSP_PARAMETERS_JSON` 是死常量**：`catalog_gen.rs:20` 由脚本生成，但全仓无任何引用（`schema.rs:11-38` 是手写的同构表）→ 生成真源失效，手写表与目录漂移无人发现。建议 `lsp_parameters()` 改为解析该常量再做 dialect 转换，或删掉该常量。
48. **渲染顺序与 dsh 不一致**：`render.rs:127-146` 用 `BTreeMap` 分组，输出按路径字典序重排；dsh `packages/lsp/tool-lsp/src/render.ts:94-104` 用 `Map` 保持首次出现顺序。多文件引用结果的行序因此不同（1:1 口径下的可见偏差）。建议保持插入序（`Vec<(String, Vec<String>)>` + 线性查找，结果集 ≤ max_locations）。
49. **截断计量与 dsh 不一致**：`render.rs:170-181` 的 `bound_result` 用 `chars().count()`/`chars().take()`；dsh `render.ts:123-128` 用 JS `text.length`/`slice`，即 UTF-16 code unit。含 emoji / 扩展 B 区字符时截断边界不同。建议按 `encode_utf16().count()` 计量并以 UTF-16 边界切片，或明确记录该偏差。
50. **操作词表四处硬编码**：`render.rs:12-17`、`schema.rs:18`、`translate.rs:11-16`、`catalog_gen.rs:27` 各自维护同一组四个 operation，无共享 enum；`request_method` 的 `_ => hover` 与 `capability_value` 的 `_ => hoverProvider` 就是"漏改即静默降级"的形态。建议在 `fr-wire` 定义 `LspOperation`，schema 的 enum 由其生成。
51. `schema.rs:55-62` 与 `:78-86` → `range` 变量构造后只在 hover 臂使用，locations 臂又把同一结构手写一遍 → 双份 schema，改一处漏一处。建议复用闭包。
52. `dialect.rs:50-53` → `object.entry("required").or_insert(...)` 在"已有标准 required 数组 + 属性里又有 `required: true`"的混合 schema 上会静默丢弃后者。当前 schema 不混合，但函数是公开的通用转换。建议合并去重而非 `or_insert`，并补混合用例。
53. `plugin_shell.rs:56` → `MAX_TIMER_DELAY_MS` 复制字面量且注释称 "the fr-timeout constant is the single source"（同第 31 条）。
54. `plugin_shell.rs:259` → `token` 缺失默认 `0`，而 `0` 同时是 `fr-lsp-stdio` 侧的"无 token"哨兵（`plugin_shell.rs:555-558`），二者不可区分。建议 `Option<u64>` 透传，无 token 时不探测。
55. Nit：`render.rs:244-251` 的 `present_call` 直接把 `Value::Null` 插进标题，缺字段时卡片标题为 `LSP hover a.rs:null:null`（正常路径由 `parse_args` 保证，仅影响异常展示）。

---

## 跨 crate：职责切分与重复实现

- **切分正确，无职责泄漏**：`fr-lsp` 不含 LSP 协议知识（只认扩展名与 service 名），`fr-lsp-stdio` 不含工具 schema/渲染，`fr-tool-lsp` 不含连接与帧。三者都不依赖入口 crate，符合 PRD 4.5。
- **装配对齐全**：`fr-lsp-stdio` 提供 `lsp-stdio`、向 `lsp` grant 自己的 face、watch `RELEASE_BY_OWNER`（:638-648）；`fr-lsp` 提供 `lsp` 并以调用帧的 `caller_activation` 记 owner（:208-216）；`fr-tool-lsp` 注入 tools/lsp/system-prompt/working-directory 并 grant `lsp-tool` 给 tools（:438）。**这三对没有任何测试钉住**（`fr-lsp-stdio/src/plugin_shell/tests.rs` 是空文件）。
- **重复实现**（建议收敛）：
  - 增长缓冲 `require` 循环三份逐字复制（`fr-lsp:50-91`、`fr-lsp-stdio:62-100`、`fr-tool-lsp:132-174`，含同一 16 MB 上限）。
  - 扩展名归一化两份：`fr-lsp/registry.rs:74-81` 与 `fr-lsp-stdio/plugin_shell.rs:613-620`，**后者少了 `is_well_formed_extension` 校验**——归一化规则变更必然半边漂移，且校验强度不一致。
  - 计时上限常量三份：`fr-timeout/src/lib.rs:24`（真源）、`fr-lsp-stdio/config.rs:22`、`fr-tool-lsp/plugin_shell.rs:56`。
  - `{code,message}` 错误体三处各自拼装，`LSP_DISPOSED` 体形状还不一致。
  - 操作词表四处（第 50 条）。
- **`closed` + `LSP_DISPOSED` 死代码三份**（`fr-lsp:363`、`fr-lsp-stdio:746`、`fr-tool-lsp:513`），两处 body 形状还不同。
- `on_event`/`on_next` 返回 `STATUS_FAILED` 的三份空实现是 ABI 样板，属合理重复。

## 与合约的偏差（对照 `specs/generated/task-req-fr-lsp-lsp-stdio.spec.md`）

1. **取消载体**：spec 明写"在**队列等待**与 subprocess 等待切片间轮询探针"，实现只在取锁前后各查一次（`provider.rs:722`/`:741`/`:748`）——同工作区前一个查询持锁 60s 时，已取消的调用会陪跑满 60s。这是本次审核唯一一条**明确的合约不符**。
2. **`shutdown-timeout-ms`**：schema、config、测试三处齐备，生产代码零引用（第 16 条），属"合约/文档有、行为无"。
3. **场景绑定**：18 个 `Test:` 选择器全部能解析到真实 `fn`（逐条 grep 核对），无 `pending_*`；provider 测试用 fake faces（`FsFace`/`SubprocessFace`/`AbortProbe`）驱动真实 `Provider`，符合"可以 fake vtable 应答，不许 stub setup"。但 shell 层的三个装配对无测试（见跨 crate），`disposed_state_refuses` 是假测试（第 43 条）。
4. **e2e**：`lsp_query_over_the_real_assembly` 与 `bundles_skip_the_lsp_rows` 存在，覆盖真装配与四 bundle 零挂载。

## 亮点

1. **帧解码器的失败语义正确**：header 上限、body 上限、非 UTF-8 header、缺失/非法 `Content-Length`、非法 JSON 全部判为致命并交由调用方断连（`framing.rs:55-129`），拆帧/并帧/大小写/超限用例齐全（:142-185）。
2. **注册表"全有或全无"**：先校验后写入，冲突在 `pending` 阶段发现即整体不发布，`release_owner` 幂等且按 provider 校验路由归属（`registry.rs:136-214`），测试直接钉住"`.py` 被回滚"（:286-327）。
3. **三个 trait 让取消阶梯可被真实驱动**：`provider.rs:1246-1350` 用 fake 进程覆盖了 transport 重试一次、预取消零 I/O、飞行中取消、预算耗尽不重试四条关键路径，不是 sleep 式冒烟。
4. **注册身份取内核权威值**：owner 来自 `caller_activation`（`fr-lsp/plugin_shell.rs:208-216`），并有 `prune_dead` 作为 teardown 投递丢失的懒兜底——方向正确（缺陷在第 2 条的判死条件）。
5. **能力门在 I/O 之前**：`supports_operation`/`supports_transient_open` 在发起任何协议请求前拒绝，错误码语义准确（`provider.rs:593-604`）；`answer_server_request` 对 `workspace/applyEdit` 明确拒绝而非假装成功（:305-309）。
6. **超时只算一次**：`request` 用绝对 `deadline`，且取消后不触发传输重试（`provider.rs:392-416` 注释明确"the caller's retry never doubles a spent budget"）。
7. **每个 `extern "C"` 入口都做 handle 空检查**，`on_event`/`on_next` 在未声明监听/瀑布时明确返回 `STATUS_FAILED`，没有"假装成功"的兜底。

## 复核记录（主审核人独立验证的关键结论）

| 结论 | 证据 | 结果 |
| --- | --- | --- |
| 缺 operation 会在 `0:0` 跑一次 hover | `fr-lsp:255`（前转 Null）→ `fr-lsp-stdio:517-521`（`unwrap_or_default`）→ `translate.rs:15`（`_ => hover`） | 成立，链条三环均已读码 |
| `shutdown-timeout-ms` 从未被读取 | 全仓 grep 仅 `config.rs`、`fr-schema` schema、`provider.rs:1074` 测试夹具；`dispose` 用 `kill_grace_ms` | 成立 |
| `activation_alive` 误判会永久删注册 | `fr-lsp:116`（`== STATUS_OK`）→ `registry.rs:219-229`（`release_owner`） | 成立 |
| `disposed_state_refuses` 是假测试 | `fr-tool-lsp/src/plugin_shell/tests.rs:275-288` 只 store/load | 成立 |
| render 顺序与截断口径偏离 dsh | dsh `render.ts:94-104`（`Map` 插入序）、`:123-128`（`text.length`/`slice` = UTF-16） | 成立 |
| 锁跨 FFI 不构成死锁 | dougong `dougong-dylib/src/lib.rs:797-800`、`:1885-1902`（探针只读全局 liveness，不取实例锁） | 成立（故定级 P2，仅串行化问题） |

## 审核范围声明

**逐行读过**：
- `crates/fr-lsp/{src/lib.rs, src/plugin_shell.rs, src/plugin_shell/tests.rs, src/plugin_shell/export.rs, src/registry.rs}`
- `crates/fr-lsp-stdio/{src/lib.rs, src/config.rs, src/framing.rs, src/plugin_shell.rs, src/plugin_shell/export.rs, src/plugin_shell/tests.rs（单行空文件）, src/provider.rs（含其 mod tests）, src/translate.rs}`
- `crates/fr-tool-lsp/{src/lib.rs, src/plugin_shell.rs, src/plugin_shell/tests.rs, src/plugin_shell/export.rs, src/render.rs, src/schema.rs, src/dialect.rs, src/catalog_gen.rs}`
- 交叉核对：dougong `crates/dougong/src/timeout.rs:30-109`、`fiber.rs:1335-1379`、`dougong-dylib/src/lib.rs:797-800/1885-1902`；dsh `packages/lsp/tool-lsp/src/render.ts:60-139`；`fr-mcp-core/src/protocol.rs:389`；`fr-timeout` 导出面；`specs/generated/task-req-fr-lsp-lsp-stdio.spec.md` 全文

**未读 / 未做**：
- **没有编译、没有跑 clippy、没有跑任何测试**；"无 clippy 警告""测试全绿"类结论不在本报告内
- 未读 `fr-wire` 的 `services::{lsp,lsp_stdio,tools,fs,subprocess,working_directory}` 常量定义，method/name 假设均按常量一致处理
- 未读 dougong loader 的完整 activation 回滚路径（只读了 teardown-quiescence 与 rollback 片段），"setup 返回 null 后内核是否清理插件自注册项"是基于 `fiber.rs:1351-1365` 的推断
- 未读 dsh `lsp-stdio` 对位源码（只核对了 `tool-lsp/render.ts`），`initialize` 预算、`shutdown-timeout-ms` 语义、didOpen 版本策略的 1:1 程度未做逐条对照
- 未验证 `fr-schema` 的配置校验表与两个 `Config::parse` 是否重复/冲突
- 未做性能量化：10Hz 轮询、锁内 N 次 FFI 均为静态推算，非实测
- 覆盖估计：三个 crate 约 5.2k 行生产代码与全部测试代码已读，结论覆盖率约 95%（缺口即上述外部 crate 契约）

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

38 条未修项全部处置完毕（Phase 0 盘点前已有 20 条修完、1 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-4 fr-lsp 的 closed 是不可达死防御 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-5 持 registry 锁逐 owner 做跨插件 activation_alive | 已修（Phase 14） | `lsp_liveness_probe_runs_outside_the_registry_lock` |
| P2-6 注册时 service 只校验是字符串，空串被接受 | 已修（Phase 14） | `lsp_registry_refuses_an_empty_service`、`lsp_registry_refuses_a_blank_service_directly` |
| P2-7 RELEASE_BY_OWNER 直接信任请求体 owner | 已修（Phase 14） | `lsp_release_refuses_a_foreign_owner` |
| P2-8 MAX_REPLY_CAPACITY 增长缓冲循环多份复制 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-9 caller_activation 固定 64 字节缓冲且状态混同 | **不修 —— 保持现状（2026-11-20 裁定）：ABI 回复是极小的 `{"activation":N}`，固定 64 字节缓冲在协议上不可能溢出** | 就地标注 |
| P2-10 缺注册/释放并发与中毒恢复测试 | 已修（Phase 14） | `lsp_liveness_probe_runs_outside_the_registry_lock`、`lsp_release_refuses_a_foreign_owner`、`lsp_registry_refuses_an_empty_service` |
| P1-17 teardown 无总预算、reader.join 无上界 | 已修（Phase 5） | `lsp_stdio_dispose_honours_the_configured_share_and_always_returns`、`lsp_stdio_dispose_abandons_a_wedged_reader_within_the_join_budget` |
| P1-18 panic 跨 FFI（fr-lsp-stdio shell 与 provider 28 处 expect） | 已修（Phase 5） | `lsp_stdio_a_poisoned_queue_lock_recovers_and_serves` |
| P2-20 整生命周期预算按阶段各给一份 | 已修（Phase 14） | `lsp_stdio_dispose_honours_the_configured_share_and_always_returns` |
| P2-22 编码协商失败被包装成 transport 触发重试 | 已修（Phase 14） | `lsp_stdio_unsupported_encoding_is_not_a_transport_failure` |
| P2-23 字符串 id 的响应被静默丢弃 | 已修（Phase 14） | `lsp_stdio_string_response_id_resolves_the_pending_row` |
| P2-24 didOpen 恒 version 1 且 didClose 失败被忽略 | 已修（Phase 14） | `lsp_stdio_transient_open_advances_the_version` |
| P2-25 stdout max_bytes 硬编码 4 MB，与解码上限不一致 | 已修（Phase 14） | `lsp_stdio_output_read_requires_every_field` |
| P2-26 read_output 对缺失字段全默认，掩盖畸形应答 | 已修（Phase 14） | `lsp_stdio_output_read_requires_every_field` |
| P2-27 reader 10Hz 轮询与 50ms 无意义唤醒 | 已修（Phase 14） | `lsp_stdio_queue_wait_honours_the_abort_probe` |
| P2-28 reader spawn 失败泄漏已 spawn 的子进程 | 已修（Phase 14） | `lsp_stdio_failed_reader_spawn_retires_the_child` |
| P2-29 查询线程与 reader 线程并发写同一 stdin，无写锁 | 已修（Phase 14） | `lsp_stdio_stdin_writes_are_serialized` |
| P2-30 config args/env 非字符串元素被静默丢弃 | 已修（Phase 14） | `lsp_stdio_config_refuses_non_string_entries_and_oversized_limits` |
| P2-31 声明 fr-timeout 依赖却未使用，常量手抄 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-33 fr-lsp-stdio 的 closed 死标志与 LSP_DISPOSED 体形状不一致 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-34 framing body_start 加法溢出与 max-message-bytes 无上界 | 已修（Phase 14） | `lsp_stdio_config_refuses_non_string_entries_and_oversized_limits` |
| Nit-35 framing drain/find 逐帧 O(n²) | **不修 —— 半修（Phase 14）：扫描半边改 `scan_from` 游标；`drain(..body_end)` 保留，帧连续消费时总搬移量等于剩余字节数，无行为可测** | 就地标注 |
| Nit-37 Pending::complete 先到者胜未说明 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| Nit-38 50ms/100ms 魔法数 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| Nit-39 16 MiB 上限错误体是裸字节串 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-45 render kind 非 locations 一律走 hover | 已修（Phase 14） | `render_refuses_an_unknown_kind` |
| P2-46 provider 错误体解码失败即丢 status 并兜成 LSP_UNAVAILABLE | 已修（Phase 14） | `execute_refuses_unavailable_after_the_workspace_leg` |
| P2-47 catalog_gen::LSP_PARAMETERS_JSON 死常量 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-48 render 用 BTreeMap 分组丢失首次出现序 | 已修（Phase 14） | `render_orders_groups_and_bounds_by_utf16` |
| P2-49 截断按 chars 而非 UTF-16 code unit | 已修（Phase 14） | `render_orders_groups_and_bounds_by_utf16` |
| P2-50 操作词表多处硬编码 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-51 output schema 的 range 结构与 hover/locations 双份 | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-52 dialect 的 required 合并用 or_insert 丢属性级 required | 已修（Phase 14） | `standardize_required_merges_into_an_existing_array` |
| P2-53 MAX_TIMER_DELAY_MS 字面量复制（tool-lsp） | 已修（Phase 14） | 结构性/文档类修复（无行为钉测） |
| P2-54 token 缺失默认 0，与无 token 哨兵不可区分 | 已修（Phase 14） | `lsp_execute_forwards_the_query` |
| Nit-55 present_call 把 Value::Null 插进标题 | 已修（Phase 14） | `render_orders_groups_and_bounds_by_utf16` |
| 合约偏差-1 取消载体：队列等待阶段不轮询探针 | 已修（Phase 14） | `lsp_stdio_queue_wait_honours_the_abort_probe` |

<!-- review-status:end -->
