# MCP 子系统代码质量审核

- 审核对象：`crates/fr-mcp`（主）、`fr-mcp-core`、`fr-mcp-resources`、`fr-mcp-mount`
- 审核方式：纯源码阅读（未编译、未跑 clippy、未跑测试）
- 审核日期：2026-11-14
- 结论：**不建议合并，需返工 P0 三项 + P1 批**；C ABI 壳层与文档质量可保留

## 总体结论

`fr-mcp` 自身的插件壳（descriptor / export / C ABI / 四条导出函数的 SAFETY 注释）写得干净，wire 形状与 fr-tools 的 `{"call": ...}` / `{"call","result"}` 帧确实对得上，e2e 也真起 python 假服务器；**但子系统的三个核心行为在生产装配下不可达**：

1. 重连在第一次重试就会因 hub 重名拒绝而必然失败（`hub_register` 被放进每次 `sync_build`）；
2. `tools/list_changed` 重同步在 stdio 上自死锁，即便绕过死锁也被同一个重名拒绝；
3. 取消链路（spec 的 MUST「调用方取消透传」）根本没有提供方写入标志位。

这些都被"fake seams 永远返回 Ok"的单元测试整体遮住，且 `http_transport_handshakes_and_lists_tools` / `stdio_transport_handshakes_and_lists_tools` 两个按合约绑定到传输实现的测试**完全没有触碰 `StdioTransport` / `HttpTransport`**（真正 1216 行传输代码零单测）。合约验证因此是假绿。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件模型 | 3 | 激活期 effect / teardown 顺序基本正确，但 core 既装 ABI 胶水又建 HTTP 客户端，与 `fr-mcp-core/src/lib.rs:9-11` 声明的 "carries no kernel types" 相反 |
| 2 协议实现正确性 | 2 | 无版本校验、capabilities 采集后不用、服务端反向请求不回 error、取消未实现；分页/参数/帧格式正确 |
| 3 错误处理与鲁棒性 | 2 | 非测试路径无 `unwrap`/`panic`（好），但多处静默 `null` 激活失败、`unwrap_or(())` 吞关键 Result、route 未知 kind 走 execute |
| 4 并发与资源 | 2 | 读线程内同步重入（死锁）、join 无上限、`projections`/`canceled` 无界增长、写 stdin 不受超时约束 |
| 5 API 与类型建模 | 3 | 公开面小、Value 只用在 wire 边界合理；但有死常量、被忽略的 `id`/`_structured` 参数、三份 `body_error` |
| 6 可测试性 | 2 | 传输层零单测；`list_changed` 测试把缺陷当契约断言；`sleep(50ms)` 时序断言 |
| 7 文档与一致性 | 2 | lib.rs "lands in slices"、"fails ... (the default)"、inject 列表与文档不符、重复 SAFETY 注释 |
| 8 契约一致性 | 2 | spec 的 5s 关闭确认、取消透传、list_changed 串行重同步、换装先 dispose 旧代四条 MUST 均未实现 |

---

## 问题清单 · fr-mcp（主审核对象）

### P1

1. `crates/fr-mcp/src/plugin_shell.rs:184-189` → 配置解析/重连策略拒绝时直接返回 `null_mut()`，**不写任何 diagnostic**。用户的 YAML 拼错 server-name 或 reconnect 键时，装配只是"这个插件没起来"，stderr 一字不吐，与 182-183 行注释 "refusal text reaches the operator" 自相矛盾。建议两条 `else` 分支都 `diagnostics::line(...)` 后再返回 null。
2. `crates/fr-mcp/src/plugin_shell.rs:200-206` → 当 `error.is_some() && !fail_on_startup_error`（默认配置）时，连接以"零工具"状态被保留，且**没有任何日志**。默认路径下 MCP 工具静默缺席。建议无论哪条分支都对首次失败打一行 diagnostic。
3. `crates/fr-mcp/src/plugin_shell.rs:79` → `session.is_some()` 即视为非本实例，与 `fr-mcp-resources/src/core.rs:425-437`（`has_server_scoped` 对会话可见全局服务器）和 `:448-467`（section 文本把全局服务器列给会话）冲突。会话作用域调用**全局**配置的 MCP 服务器资源时，静态 fr-mcp 丢弃帧、mount 也找不到 → "no connection answered"，而系统提示词还在告诉模型这个 server 可用。
4. `crates/fr-mcp/src/plugin_shell.rs:90-97` → `kind` 不是 `"render"`/`"project-content"` 时一律走 `execute_tool`。hub 侧将来加第三种 kind（或帧损坏）会**被当成工具执行**，属 fail-open。建议显式匹配 `"execute"`，其余 `return body_error(...)`。
5. `crates/fr-mcp/src/lib.rs:11-12` + `plugin_shell.rs:8-12` → "The crate lands in slices within Phase 20"、"injects `tools`, `system-prompt`, and `mcp-resources`" 已漂移：descriptor（:47-48）实际 inject 五个面（含 `attachments`、`llm`）。审阅者会误判装配依赖面。
6. `crates/fr-mcp/src/plugin_shell.rs:194-196` → 注释称 fail-on-startup-error 是 "the default"，实际 `config.rs:82-83` 的 `#[serde(default)]` = false。

### Nit

7. `plugin_shell.rs:118` `serde_json::to_vec(&reply).unwrap_or_else(|_| payload.to_vec())`：序列化失败时回退成"未应答"，把内部 bug 伪装成 hub 的 fail-closed 错误。
8. `plugin_shell.rs:211-213` 与 `fr-mcp-mount/src/plugin_shell.rs:136-139` 用 `.unwrap_or(())` 吞掉 section 注册失败——虽注释称 advisory，但没有日志。

---

## 问题清单 · fr-mcp-core（协议正确性核心）

### P0

9. **重连必然失败**：`connection.rs:917-920`（`sync_build` 内 `hub_register`）+ `fr-mcp-resources/src/core.rs:328-330`（重名拒绝）+ `connection.rs:1041-1053`（重试前不解除公告）。断连后 hub 仍持有该 server 名，第二次 `hub_register` 返回 `serverName "X" is already in use`，`attempt` 判 Failed，一直空转到 give-up。spec「重连 MUST」整条失效，断连即等于永久下线；`exhaustion_unregisters_with_give_up_log`、`startup_failure_dual_modes` 因 FakeSeams 的 `hub_register` 恒 Ok（`connection/tests.rs:285-291`）完全看不出。建议：hub 公告与工具注册只在"首代"做，重连/重同步复用已分配的 method 三元组；或重试前先 `hub_unregister`。
10. **stdio 自死锁**：`connection.rs:800-812`（listener 内同步 `resync`）+ `protocol.rs:394-403`（listener 在读线程上被同步调用）。`resync → sync_build → list_tools → Transport::request` 等待 `pending` 完成，而唯一能完成它的读线程正卡在 listener 里，直到 60s 超时；错误在 `connection.rs:810` 被 `unwrap_or(())` 吞掉。即便绕过死锁，`sync_build` 仍会撞上第 9 条的 hub 重名，且旧代工具从未注销（`resync` :969-991 直接换 snapshot，`dispose` 只注销新代）→ 注册表双份登记/泄漏。spec「tools/list_changed 触发串行重同步」「换装先 dispose 旧代再注册新代」两条 MUST 均不成立。建议：通知只置"待重同步"标志，由 supervisor 线程在 `wait_until_down` 处消费；重同步前先注销旧代 + 复用 route 三元组。
11. **合约绑定的传输测试是假绿**：`protocol/tests.rs:184-204`、`:164-182` 名为 `http_transport_handshakes_and_lists_tools` / `stdio_transport_handshakes_and_lists_tools` 的测试全部用 `MockTransport`，**没有一行执行 `HttpTransport` / `StdioTransport`**（全仓只有 `protocol.rs` / `wire_seams.rs` 引用这两个类型，且后者是生产胶水，无测试）。合约 spec 明确把这两个场景绑到这两个测试名，并把替身写成"本地 `TcpListener` 假 HTTP 服务器 / 内存管道"。SSE 解析（`protocol.rs:668-721`）、读线程 pending 表、写-插竞态（第 13 条）全部零覆盖——正撞项目判例"可以 fake vtable 应答，不许 stub setup"。建议：至少一个真子进程 echo server 单测 + 一个 `TcpListener` 上的 SSE 分片测试；名字要么改真，要么把实现补上。

### P1

12. `wire_seams.rs:198-211` → `system_prompt METHOD_UNREGISTER` 只发 `{"name": ...}`，而 `fr-system-prompt/src/service.rs:215-217` 的 `UnregisterRequest.kind` 是必填字段（无 `#[serde(default)]`）→ 解码失败 → **每次 teardown 的 section 注销都失败**，`mcp:<server>` 段永久留在 prompt 注册表；错误又被 `connection.rs:662-665` 吞掉。对照 `fr-mcp-resources/src/outbound.rs:264-268` 发的 `{"kind":"section","name":...}` 是对的。建议统一发 `{"kind":"section","name","sessionId"}`，并加一条真 WireSeams→fr-system-prompt 的接线钉测。
13. `protocol.rs:473-488` → 先 `write_all` 再 `pending.insert`。服务器立即回包时会话已被读线程 `remove` 掉（此时表里没有），请求随后必然走满超时。建议先插入再写，写失败时再移除。
14. `protocol.rs:430-448`、`:554-558`、`:406` → `fire_down_hook` 取 `Option` 一次性消费，**若 EOF/close 早于 `set_down_hook`（`connection.rs:818`），死亡信号永久丢失**：`closed=true` 但 hook 为 None，`wait_until_down` 永不唤醒。建议 transport 记 `down_fired`，`set_down_hook` 安装时若已 down 立即执行。
15. **取消未实现**：`connection.rs:676-690` + `:383-407` + spec「调用方取消透传」。`cancel_flag_for` 只 insert 从不置 true，全仓无任何 `store(true)`；fr-tools 提供了 `METHOD_ABORT_STATE`（`fr-tools/src/service.rs:110`，`fr-lsp-stdio/src/plugin_shell.rs:422` 已在用），MCP 侧没有消费。取消/abort 对 MCP 工具完全无效，只能等 60s 超时。
16. `connection.rs:624-666` + `:30` → `GENERATION_CLOSE_TIMEOUT_MS = 5_000` 声明后从未使用，`dispose` 直接 `thread.join()` 无上限。spec「5s 关闭确认」未实现；若 supervisor 卡在 30s handshake 或 60s tools/list（`protocol.rs:135`、`connection.rs:874-878`），teardown 会把宿主一起挂住。
> **已修（Phase 6，2026-11-19）** fetch 工厂按每请求剩余 deadline 绑 read window，读超时经分类器归 Timeout 臂。
17. `protocol.rs:681-682` → SSE 超时只在**每次 read 之后**检查，而 `Read::read` 是阻塞的；服务器保持连接不发数据时超时永不生效。建议 SSE 读循环走带读超时的后端，或把 deadline 交给底层 socket 超时。
> **已修（Phase 6）** 握手按 SDK 2.2.0 SUPPORTED_PROTOCOL_VERSIONS 校验（capabilities 门禁此前已落地）。
18. `protocol.rs:126-156` + `connection.rs:742-778` → 握手既**不校验服务器返回的 `protocolVersion`**（任何版本都接受，甚至 `"1999-01-01"`），也**从不读 `Handshake.capabilities`**：服务器没声明 `tools` 能力时仍然 `tools/list`（必得 -32601 → 整次连接失败），没声明 `resources` 时资源工具照常下发。与不合规/老版本服务器交互时行为不可预期，违背"MCP 规范 1:1"。
> **已修（Phase 6）** response_id 归一化（数字 / canonical 十进制字符串 / FNV-1a 高位空间），服务器请求 -32601 臂此前已落地。
19. `protocol.rs:369`、`:394-404` → 响应 id 只认 `as_u64`；字符串 id 的响应被丢弃，服务器发来的**请求**（有 `method` + id，如 sampling/roots）被当通知吞掉、从不回 `-32601`。规范要求的"未知方法必须回 error"缺失，服务器侧会一直等。
> **已修（Phase 6）** 专职写线程 + enqueue_write，deadline 覆盖排队、写与 flush。
20. `protocol.rs:473-489` → `stdin.write_all` 在 `Mutex<ChildStdin>` 内无超时：子进程不读 stdin 时所有调用方阻塞在写锁上，`timeout` 从写完之后才开始计。建议写放独立线程或 `set_write_timeout` 等价手段；至少让 deadline 覆盖写阶段。
21. `protocol.rs:478-481`、`:541-544` → 读线程解码失败 `continue` 静默丢弃（`protocol.rs:366-368`），`stderr(Stdio::null())`（`:313`）把子进程错误输出全扔。服务器崩在一行半截 JSON 上时完全没有现场。建议非 JSON 行限频打 diagnostic；stderr 至少保留尾部 N 字节进诊断。
22. `protocol.rs:261` → `ResourceOp::Read` 的 `uri` 缺失时发 `{"uri": ""}` 而不是拒绝。配合 `fr-mcp/src/plugin_shell.rs:113` 的 `and_then(as_str)`，模型漏传 uri 会变成一次空 URI 请求。建议缺 uri 直接 `Framing("resources/read requires uri")`。
23. `connection.rs:1173-1213` → `validate_call_result` 的 `_structured` 形参完全没用：工具声明了 `outputSchema` 却不校验 `structuredContent`，与注释 "dsh specTypeSchemas.CallToolResult twin" 以及 spec「outputSchema 仅在支持时保留」不齐。建议 `structured` 为真时要求 `structuredContent` 是对象，否则进 issues。
> **部分成立，已修（Phase 6）**：对码 dsh 裁定 structured/projectContent 主张不成立（render 即单 text 块 extractText(content, rawName)，args 显式忽略；另两语义本就实现）；真缺陷 = 空内容占位符匿名，已修（render frame 顶层 name 载体）。
24. `connection.rs:366-375` → `render_tool` 忽略 `args`，固定返回单个 text 块，`structuredContent` 与 `projectContent` 的语义都被丢弃；而 hub 侧 `fr-mcp-resources/src/core.rs:554-568` 的 render 又自己实现了一遍"文本 + blob 保护"。建议 render 至少保留多块结构与 structured 分支。
25. `connection.rs:515-529` / `:678-689` → `projections` 与 `canceled` 都以 token 为键、只增不减，且 `unwrap_or_default()` 让**缺 token 的调用全部落到 0 号槽**：A 调用的图片投影可能被 B 调用的 project-content 取走（`project_content_route` 只比 value/fallback，不比调用身份），永不被 project 的条目则永久泄漏。建议 token 缺失直接拒绝 staging；projections 加 LRU/代数上限，或随 generation 一起清。

### P2

26. `connection.rs:432-437` vs `fr-mcp-resources/src/wire.rs:55-88` → 同一个 reply envelope 一边手写 `json!({"ok":..,"value":..})`、一边用 `ReplyEnvelope` 反序列化；`fr-mcp/src/plugin_shell.rs:106-109` 回的 `{"error":{"message"}}` 与 `ReplyEnvelope.error: Option<String>` **形状不兼容** → hub 只能报 "undecodable routing reply"（`core.rs:516`），把 "unknown resource operation" 的真话丢掉。建议 envelope 只在 fr-wire 定义一次，两端共用。
> **已修（Phase 15）** `ReplyEnvelope` 单点在 `fr_wire::mcp`，两端共用（fr-mcp-core 的 `wire.rs` 亦改为委托共享构造器）。
27. `wire.rs:15-17`、`fr-mcp-resources/src/core.rs:654-656`、`fr-mcp-mount/src/plugin_shell.rs:237-239` → `body_error` 三份实现；`MAX_REPLY_CAPACITY` 两份（`wire_seams.rs:25`、`outbound.rs:191`）。建议并入 fr-wire。
> **已修（Phase 15）** `body_error`/`body_value`/`ReplyEnvelope`/`tool_registration` 下沉 `fr-wire::mcp`；增长循环下沉 `fr_wire::outbound::call_growable`。
28. `protocol.rs:75-82`、`:452`、`:751` → `Transport::request(id, ...)` 的 `id` 两个实现都不用（内部各自 `alloc_id`），调用方 `timed_request` 的 `NEXT_ID` 因此毫无意义。建议删参数或真正使用它（真正使用还能让 HTTP 的响应匹配更严格）。
> **已修（Phase 15）** 删除形参与 `NEXT_ID`（id 由各 transport 分配）。
29. `connection.rs:1041-1053` → instructions 超限属永久性配置/服务器缺陷，却被当瞬时错误跑满 10 次退避（默认 ~5 分钟）才 give-up。建议超限直接给不可重试终态。
> **证伪（Phase 15）** dsh `connection.ts:320-333` 同样当普通失败退避重试，为 1:1 保留。
> **Phase 19 补记（resync/reconnect 重复注册，Phase 15 门禁转来的真缺陷）**：fr 的 swap 原为 register-first（resync 先注册新代再注销旧代；reconnect 从不注销旧代），而 fr-tools 注册表同名即 `Duplicate` 拒绝——每次 `tools/list_changed` 刷新与每次断线重连都会注册失败 → withdraw_hub → 该服务器全部工具下线。已按 dsh `tools.ts:139-141` 的 dispose-previous-first 顺序重排 `sync_build`/`resync`/`attempt`（fetch 失败不动旧代；注册冲突回滚 partial；resync 冲突不撤 hub 公告），并根修 settle 先于 commit 的 ready 竞态（dsh `ready` 由 settling 之后的 microtask 解析，观察者必然见到已提交的 generation）。钉测 `the_swap_disposes_the_previous_generation_before_registering`（FakeSeams 加 registry 忠实的同名拒绝/释放守卫，贯通 reconnect + resync 两腿）；变异（回退 register-first）→ 红。
30. `connection.rs:1116-1124` → `first_error` 只记第一次且永不清除：重连成功后再 `startup()` 仍返回旧错误。当前无人调用，但语义是坑。
> **已修（Phase 15）** 改 `Snapshot.startup`，按 dsh `ready` 只在首次尝试结算一次；`first_error` 删除。
31. `connection.rs:328-332` → 非对象 `arguments` 静默坍缩为 `{}`（合约如此裁决），但 `arguments` 缺失与 `arguments: "垃圾"` 无法区分；建议保留一次诊断。
> **已修（Phase 15）** 非对象 arguments 打一行 diagnostic（带 JSON 类型），缺失仍按 `{}`。
32. `connection.rs:597-607` `image_indexes[offset]`：`decoded` 与 `image_indexes` 的对齐依赖"校验全空"这个远端不变量，一旦将来允许部分解码就会**静默把附件挂到错误的图片下标**。建议 `DecodedImage` 内带 index。
> **已修（Phase 15）** `DecodedImage.index` 携带内容数组下标，save 循环直接用它。
33. `connection.rs:726` `let _ = connected_at;` → 无意义语句，暴露状态机变量只被 `&mut` 借用传递。
> **已修（Phase 15）** 删除该死语句。
34. `connection/tests.rs:928-961` → 断言 `["alpha","alpha","gamma"]` 并注释 "the resync registers the refreshed set alongside the initial one"，**把第 10 条的重复注册当成期望结果固化**；同文件 `:539-545`、`:563` 用 `sleep`/轮询做时序断言。建议改成断言"旧代已注销、新代唯一"，并用条件变量替代 sleep。
35. `connection/tests.rs:285-291` `hub_register` 恒 `Ok((100,101,102))`：正是它让第 9 条的重名拒绝无法被发现。建议 FakeSeams 用真实的"名字占用集合"语义（register 验重、unregister 释放）。
> **已修（Phase 15）** FakeSeams 维护 `hub_live` 集合，重名即拒绝，并加直测。

### Nit

36. `protocol.rs:199-205` vs `connection.rs:1147-1149` → `saturating_millis` 两份完全相同实现。
37. `protocol.rs:203` 注释 "Negative and absurd spans saturate at ~49 days" 与实现 `min(u32::MAX) ms`（≈49.7 天）勉强一致，但 `timeout_ms.max(1.0)` 让 0 变 1ms，与 `saturating_millis` 的 "NaN 归零" 注释互相打架。
> **已修（Phase 15）** 新增 `request_timeout`（saturating 后 `max(1)`），NaN/负数统一抬到 1ms。

---

## 问题清单 · fr-mcp-resources

### P1

38. `plugin_shell.rs:187-192` → `register_section` 失败直接 `null_mut()`，注释称 "refusal text reaches the operator through the host's activation-failure diagnostic"，但 ABI 通道里没有这段文本（同 `fr-mcp` 第 1 条）。建议先 `diagnostics` 再 null。
39. `core.rs:321-334` → 持有 `servers` 锁的同时调用 `attach_tools()`（跨插件 `require` 注册三个工具）。外来调用期间锁不可释放，任何回调重入 hub 就是死锁；失败回滚路径也在这把锁里。建议先在锁外算"是否首个 server"并 attach，成功后再取锁插入名字。

### P2

40. `core.rs:529` → `(method - crate::wire::METHOD_TOOL_ROUTE_BASE) % 3`：`route_tool` 是 `pub`，直接以小子调用会下溢 panic（debug）/得到荒谬 kind（release）。现在靠 `plugin_shell.rs:106` 的 `>=` 守卫兜住，属"守卫在调用方"的隐患。建议函数内 `checked_sub` 后返回错误。
41. `plugin_shell.rs:106-111` → 任何 `>= METHOD_TOOL_ROUTE_BASE` 的未知 method 都进 `route_tool`，未分配时回 "no connection owns this tool route"，与"本服务无此方法"混为一谈。
> **已修（Phase 15）** `route_tool` 先判 below-base（unknown method）再判 unallocated（unowned route），两条文案区分。
42. `core.rs:369-399` → `unregister_scoped` 用 `retain` 扫全表解绑；method 号 `*next += 3` 只增不复用（`register_scoped:336-345`），注释 "never reused" 与 "frees its routing methods"（:367）措辞矛盾。
> **已修（Phase 15）** 注释改为「释放路由归属、method 号不复用」。
43. `outbound.rs:166-177` → `message_of` 用 `detail.find("{\"error\":")` 做字符串手术提取错误文本，格式一变就退化成整段 detail。建议直接 `serde_json::from_str` 整个 detail 后查 `error`（`wire_seams.rs:271-281` 就是这么写的，两处不一致）。
> **已修（Phase 15）** `Outbound::message_of` 委托 `fr_wire::outbound::error_message`。
44. `plugin_shell.rs:221-222` → 同一段 SAFETY 注释重复两遍（复制粘贴漂移）。
> **已修（Phase 15）** 删除重复行。
45. `plugin_shell.rs:70-95` → `METHOD_REGISTER` 用 `word()` 强校验非空但 `METHOD_UNREGISTER` 对空 server 静默 `{"unregistered": true}`，两条路径的失败语义不一致。
> **已修（Phase 15）** `METHOD_UNREGISTER` 改走 `word()` 强校验，空名即拒绝。

---

## 问题清单 · fr-mcp-mount

### P1

46. `plugin_shell.rs:114-118` → 只做 `serde_json::from_value` + `resolve_reconnect_policy`，**没有 `validate_server_name`**（`fr-mcp-core/src/config.rs:296-302` 的 loader 路径有）。ACP `session/new` 传入 `"a b"`、`"x".repeat(33)`、含 `\0` 的名字都能注册，`mcp:<server>` section 名与 hub 键被污染；两条入口的校验面不对称。
47. `plugin_shell.rs:125-142` → `fail_on_startup_error` 默认 false 时，**首连失败/工具注册被拒的 connection 仍被 `mounted.push` 并返回 `Ok({})`**，且全程无日志。ACP 收到"挂载成功"，模型侧零工具，用户无从察觉。建议至少把失败清单回给调用方（`{"mounted":[...],"failed":[{"server","error"}]}`）或打 diagnostic。

### P2

48. `plugin_shell.rs:143-152` → 同一 session 重复 `mount` 不先去重：第二次 mount 会在 hub 重名处失败（默认 fail-soft 后被保留为僵尸连接，见 47），而 `unmount` 会把两次的连一起 dispose。建议按 (session, server) 幂等替换。
> **已修（Phase 15）** 重挂先 dispose 旧连接（释放 hub 名）再启新；请求内同名去重；策略校验前移。
49. `plugin_shell.rs:30` → `ABI_VERSION` 只是 `dougong_abi::ABI_VERSION` 的转发常量，与另两个 crate 直接用 `dougong_abi::ABI_VERSION` 不一致；`plugin_name`/`name`、`descriptor_bytes`/`descriptor_bytes` 的导出名也与另两 crate 不齐。
50. `plugin_shell.rs:326` → `let _ = unsafe { write_out(...) }` 丢弃容量不足信号后仍返回 `STATUS_FAILED`（另两 crate 会区分 `STATUS_CAPACITY`）。

---

## 跨 crate：职责切分 / 重复实现 / 依赖方向

**结论：无循环依赖**（依赖图单向：`fr-mcp`、`fr-mcp-mount` → `fr-mcp-core`；`fr-mcp-resources` 独立），**但有明确的职责泄漏与三处实质重复**。

### 职责声明与实现相反（分层倒置）

`fr-mcp-core/src/lib.rs:9-11` 写 "carries no kernel types；plugin shells implement the [`connection::ConnSeams`] glue over their own outbound vtable"，实际 `fr-mcp-core/src/wire_seams.rs:12-42` 就是那个 ABI 胶水（`HostExports` 拷贝 + `unsafe impl Send/Sync`），还在 `:257` 直接 `UreqFetch::new()` 建生产 HTTP 客户端。于是 `fr-mcp`、`fr-mcp-mount` 的 "shell" 只剩 descriptor + 路由 + C ABI 转发，**两个壳的 `route()`（`fr-mcp/src/plugin_shell.rs:70-119` 与 `fr-mcp-mount/src/plugin_shell.rs:178-234`）近乎逐字重复**（约 50 行，含同样的 `mcp_body_error`/`body_error`）。要么把 `route` 下沉到 core（它只依赖 `ResourceOp` + `Connection`），要么承认 core 是"含 ABI/HTTP 的连接运行时"并改文档。PRD 4.5 把 `fr-mcp-core` 列为"不依赖 dougong 内核服务"的共用 rlib，而它依赖 `dougong-abi`——依赖列表本身自洽（abi ≠ 内核），但文档口径与实现不一致。
> **已修（Phase 15）** 注册文档与 `ReplyEnvelope` 下沉 `fr-wire::mcp`，两侧只传差异字段。

### 同一套 wire 类型重复定义

- `fr-mcp-core/src/wire.rs`(77) 与 `fr-mcp-resources/src/wire.rs`(211) **不是同一套类型**：前者是"连接侧"的 `WireBodyReply` 构造器 + `tool_registration`，后者是"hub 侧"的 `ReplyEnvelope` + 三个资源工具注册 + section 注册。语义上可分，但**两者描述的同一个 fr-tools 注册 face 有两套构造器**（`core/wire.rs:48-77` 带 `execute/render/projectContent`，`resources/wire.rs:154-171` 只有 `execute/render` 且 `output.schema = {}`），注册文档没有单一真源，任一侧改字段另一侧不会报错。
- 真正算红线的是**同一个逻辑形状被手写多份**：`{"error":{"message"}}` 三份、`{"ok":bool,"value"/"error"}` 一份结构体 + 一处手写 json + 一处 `{"error":{"message"}}`（形状还不兼容，见第 26 条）。1:1 对齐项目里"同名字段不同形状"的漂移正是最贵的 bug 源。建议 envelope 与 body reply 两个 enum 放进 `fr-wire`。
- `fr-mcp/src/lib.rs:17` 的 `pub use fr_mcp_core::wire;` 只是把 core 的模块改名成 `crate::wire` 用，本身不是重复定义；但它让 `fr-mcp` 与 `fr-mcp-resources` 各有一个叫 `wire` 的模块、含义完全不同。建议给 core 的模块改名（`body`/`reply`）。

### `wire.rs` vs `wire_seams.rs`

**不是重叠，也没有死代码**。`wire.rs` 只产 JSON 文档（纯值构造，无 I/O）；`wire_seams.rs` 是 `ConnSeams` 的宿主实现（`require` 协议 + 10 个方法）并复用 `wire::` 的构造器。分界清楚，唯一可挑的是 `wire_seams::message_of` 与 `outbound::message_of` 两份"从 detail 里抠 message"的逻辑（一份 JSON、一份字符串手术）。

### 职责泄漏

`fr-mcp-resources/src/core.rs` 同时承担"服务器注册表 + 三个工具生命周期 + prompt section 文本 + 队列线程 + 路由分派"（687 行），而 `outbound.rs` 又自己实现了一遍 `require`/`dispatch` 增长缓冲协议（与 `wire_seams.rs:66-100` 重复，含同一份 16 MiB 常量）。

### build.rs / export.rs

- 三个 `build.rs` **逐字节相同**（8 行，`-Wl,--allow-multiple-definition`），三个 `export.rs` 的 `PluginExports` 字段集也**完全一致**（`abi_version, name, descriptor, setup, call, on_event, on_next, teardown`），均取自 `dougong_abi::ABI_VERSION`，未见遗漏或版本漂移。
- 风险两条：(a) `fr-mcp-mount` 用本地转发常量 `ABI_VERSION`（`plugin_shell.rs:30`）而非直接引 `dougong_abi::ABI_VERSION`，只多一层无收益间接；(b) `--allow-multiple-definition` 让"依赖 rlib 里混进第二个 `DOUGONG_PLUGIN_EXPORTS`"从链接错误退化成"lld 先到先得"，**没有任何测试断言最终产物里导出的是本插件的表**。建议加一条构建期断言/测试：对 `target/*/libfr_mcp*.so` 校验 `DOUGONG_PLUGIN_EXPORTS.name()` 返回本插件名。
> **已处理（Phase 15）** 删 `fr-mcp-mount` 本地 `ABI_VERSION` 转发常量、导出函数统一 `name`；so 构建期校验转 Phase 19。

---

## 亮点

1. **C ABI 壳的 SAFETY 纪律**：每条 `unsafe` 都带具体不变量的 SAFETY 注释，`write_out` 失败统一映射 `STATUS_CAPACITY`，`teardown` 严格 `Box::from_raw` 一次（`fr-mcp/src/plugin_shell.rs:128-319`）。
2. **export 表与 CGU 隔离**：`DOUGONG_PLUGIN_EXPORTS` 单独成模块并配 build.rs 链接纪律，三个 crate 做法一致（`fr-mcp/src/export.rs:1-24`）。
3. **多实例路由选型**：不用"每实例 provide 一个服务"（同工件做不到），改用 hub 分配 method 三元组 + waterfall 身份续传 + "未应答即 fail-closed"（`fr-mcp-resources/src/core.rs:525-549`），两侧都实现了 `raw == payload` 的 fail-closed 判定。
4. **成功路径的 wire 形状确实对得上**：注册文档的 `execute`/`output.render`/`projectContent` 与 `fr-tools/src/service.rs:2026-2144` 的 `{"call"}` / `{"call","result"}` 帧一致，`taskSupport`/`outputSchema`/`inputSchema` 直通；`naming.rs` 的 64 字符 + `sha256(server\0raw)[:12]` 归一有纯函数测试与碰撞压力测试。
5. **两段式同步 + 回滚**：`sync_build` 先离册构建全部工具、任一注册失败回滚已注册项与 hub 公告（`connection.rs:915-963`），这是正确的事务形状（问题在于重连/重同步复用了它）。
6. **错误文案逐字对齐 dsh**：duplicate server、unavailable server、invalid tool list、task-required、image diagnostic、give-up 文案都与 spec 的逐字条款一致，且有测试钉住。

---

## 对三条交叉核实项的判定

1. **非测试路径零 `unwrap`/`panic`、锁统一中毒容忍——成立**。但"容忍中毒"在此**不等价于安全**，有两处具体缺口：`pending` 表在第 13 条的写-插竞态下本就可能丢条目，中毒后继续使用只是把同一类不一致延长；`stdin`/`child` 若在 `write_all` 中途 panic，锁中毒后继续写入会发出**半截 JSON 帧**（`protocol.rs:478-481` 的错误路径不会重置流）。其余被保护的只是普通数据（`snapshot`/`control`/`listener`/`down_hook`），容忍中毒合理、应保留。
2. **`fr-mcp/src/lib.rs:17` 与 `fr-mcp-resources/src/wire.rs` 不算同一套类型重复**（见上），但**同一个服务 face 的注册文档/envelope 有两套不一致实现**，这个算红线。三者边界：`core/wire.rs` = 连接侧 body reply 构造；`core/wire_seams.rs` = `ConnSeams` 宿主实现（不是类型定义）；`resources/wire.rs` = hub 侧 envelope + 资源工具/section 注册文档。说不清的只有"`fr-tools` 注册文档谁是真源"和"envelope 谁定义"。
3. **ABI 导出符号集与 `ABI_VERSION` 来源一致**，无遗漏/漂移；只有命名与转发常量的小不一致。

## Phase 15 复核补充（2026-11-20）

本批（P2/Nit/交叉 二十三条）修复时，独立 code-review 门禁另发现两条**超出本批条目**、
但确属真问题的缺陷，转 Phase 19（跨阶段全量审核）定性并修复：

1. **resync/reconnect 重复注册同名工具**：`sync_build` 在注销上一代**之前**注册新一代，
   而 fr-tools `register_scope` 对同名直接 `Duplicate`。若 registry 不先注销，每次
   `tools/list_changed` resync 与每次重连都会「注册失败 → withdraw_hub → 全部工具下线」。
   需交换 phase 2 顺序或改增量注册，并附真 registry 复现。
2. **`--allow-multiple-definition` 无导出断言**：`DOUGONG_PLUGIN_EXPORTS` 最终取自哪张表
   没有测试断言；建议加「对 `libfr_mcp*.so` 校验 `name()` 返回本插件名」的构建期测试。

## 主审核人独立抽验（复核记录）

以下三条结论在成文前已由主审核人单独核对，非仅采信子报告：

| 结论 | 证据位置 | 结果 |
| --- | --- | --- |
| listener 在读线程同步 `resync`，可自死锁 | `connection.rs:806-810`（`resync(...).unwrap_or(())` 位于 `set_listener` 闭包内） | 成立 |
| `sync_build` 内做 `hub_register`，重连会撞重名 | `connection.rs:917-920`；hub 侧 `fr-mcp-resources/src/core.rs:321-331` 对同 scope 重名返回 `duplicate_server_error` | 成立 |
| 两个"传输"测试不碰真传输 | `protocol/tests.rs:164-204` 均用 `MockTransport`；全仓 `StdioTransport::spawn`/`HttpTransport::new` 只在 `wire_seams.rs:221/259` 出现 | 成立 |
| section 注销缺 `kind` 必填字段 | `wire_seams.rs:199` 只发 `name`；`fr-system-prompt/src/service.rs:215-217` 的 `kind: UnregisterKind` 无 `#[serde(default)]` | 成立 |

## 审核范围声明

**逐行读过**：
- `crates/fr-mcp/{Cargo.toml,build.rs,src/lib.rs,src/export.rs,src/plugin_shell.rs}`
- `crates/fr-mcp-core/{Cargo.toml,src/lib.rs,src/protocol.rs,src/connection.rs,src/config.rs,src/wire.rs,src/wire_seams.rs,src/admission.rs,src/bridge_text.rs,src/naming.rs,src/diagnostics.rs,src/connection/tests.rs,src/protocol/tests.rs}`
- `crates/fr-mcp-resources/{Cargo.toml,src/lib.rs,src/wire.rs,src/core.rs,src/plugin_shell.rs,src/outbound.rs,src/export.rs,src/core/tests.rs 前 700 行}`
- `crates/fr-mcp-mount/{Cargo.toml,src/lib.rs,src/wire.rs,src/export.rs,src/plugin_shell.rs}`
- 对照：`crates/fr-tools/src/service.rs`（register/unregister/call_body/project 帧与 `METHOD_ABORT_STATE`）、`crates/fr-system-prompt/src/service.rs:200-500`（`UnregisterRequest` 必填 `kind`）、`crates/fr-lsp-stdio/src/plugin_shell.rs:422`（abort-state 消费先例）、`specs/generated/task-req-fr-mcp-mcp.spec.md` 全文、`doc/prd.md` 第 14 节及 4.5 依赖方向

**未读 / 未做**：
- `crates/fr-mcp-core/src/admission/tests.rs`（120 行）、`fr-mcp-resources/src/core/tests.rs` 700-859 行、`crates/fr/tests/mcp_run.rs` 只读了前 120 行
- **没有编译、没有跑 clippy、没有跑任何测试**。第 9/10 条的"必然失败"是由调用链与 `register_scoped` 重名判断推出的静态结论，未经运行验证（返工前建议先用一条真 WireSeams + 真 ResourceHub 的接线测试复现）
- 未读 dougong 内核的 waterfall / `require` / teardown 锁语义源码，只依据 CLAUDE.md 与仓库内既有用法推断
- 未审查 `fr-wire` 的 `services::mcp_resources` 常量与 dsh 的逐字对齐
- 未做性能量化（吞吐、分配次数）

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

28 条未修项全部处置完毕（Phase 0 盘点前已有 25 条修完、0 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| Nit-7 serialize 失败回退未应答帧 | 已修（Phase 15） | `a_refused_config_reaches_the_operator_with_its_reason` |
| Nit-8 section 注册失败被 unwrap_or(()) 吞掉且无日志 | 已修（Phase 15） | `a_refused_config_reaches_the_operator_with_its_reason` |
| P1-17 SSE 超时只在每次 read 之后检查 | 已修（Phase 6） | `a_stalled_sse_read_surfaces_at_the_deadline` |
| P1-18 握手不校验 protocolVersion、不读 capabilities | 已修（Phase 6） | `an_unsupported_protocol_version_refuses_the_handshake` |
| P1-19 字符串 id 响应丢弃 / 服务器请求被当通知 | 已修（Phase 6） | `a_string_id_response_resolves_its_request` |
| P1-20 stdin.write_all 在 Mutex 内无超时 | 已修（Phase 6） | `a_wedged_stdin_write_consumes_the_deadline` |
| P1-24 render_tool 忽略 args、丢 structuredContent/projectContent 语义 | **不修 —— 证伪（Phase 15）：dsh `tools.ts:261-263` 同样单 text 块、忽略 args、structuredContent 留在 canonical value，fr 逐字对应** | 就地标注 |
| P2-27 body_error 三份与 MAX_REPLY_CAPACITY 两份 | 已修（Phase 15） | `the_reply_envelope_round_trips_both_arms`、`the_registration_carries_project_content_only_when_asked` |
| P2-28 Transport::request 的 id 形参两实现都不用 | 已修（Phase 15） | 结构性/文档类修复（无行为钉测） |
| P2-29 instructions 超限被当瞬时错误重试到 give-up | **不修 —— 证伪（Phase 15）：dsh `connection.ts:320-333` 超限同样落 catch → scheduleReconnect 退避重试，为 1:1 保留** | 就地标注 |
| P2-30 first_error 只记首次且永不清除 | 已修（Phase 15） | `startup_settles_on_the_first_attempt_like_the_ready_promise` |
| P2-31 非对象 arguments 静默坍缩为 {} | 已修（Phase 15） | `non_object_arguments_collapse_to_empty` |
| P2-32 image_indexes[offset] 的对齐依赖远端不变量 | 已修（Phase 15） | `image_save_keys_by_the_blocks_own_index_not_a_parallel_vector` |
| P2-33 let _ = connected_at 无意义语句 | 已修（Phase 15） | 结构性/文档类修复（无行为钉测） |
| P2-34 测试把重复注册当期望并大量 sleep 断言 | 已修（Phase 15） | `wait_until` |
| P2-35 FakeSeams hub_register 恒 Ok 掩盖重名拒绝 | 已修（Phase 15） | `fake_hub_refuses_a_duplicate_announcement` |
| Nit-37 timeout_ms.max(1.0) 与 saturating_millis 的 NaN 归零注释打架 | 已修（Phase 15） | `request_timeout` |
| P2-41 任何 >= BASE 的未知 method 与无路由回答混同 | 已修（Phase 15） | `a_below_base_method_is_outside_the_route_vocabulary`、`route_tool_distinguishes_unknown_methods_from_unowned_routes` |
| P2-42 unregister_scoped 全表 retain 与 never reused/frees 措辞矛盾 | 已修（Phase 15） | 结构性/文档类修复（无行为钉测） |
| P2-43 outbound::message_of 用字符串手术抠 error | 已修（Phase 15） | 结构性/文档类修复（无行为钉测） |
| P2-44 同一段 SAFETY 注释重复两遍 | 已修（Phase 15） | 结构性/文档类修复（无行为钉测） |
| P2-45 unregister 对空 server 静默成功，与 register 的 word() 不对称 | 已修（Phase 15） | `unregister_refuses_a_blank_server_like_register` |
| P2-48 同一 session 重复 mount 不去重 | 已修（Phase 15） | `remounting_the_same_session_and_server_replaces_it` |
| P2-49 ABI_VERSION 转发常量与导出名与另两 crate 不一致 | 已修（Phase 15） | 结构性/文档类修复（无行为钉测） |
| P2-50 call 丢弃容量不足信号仍返回 STATUS_FAILED | 已修（Phase 15） | `a_fail_soft_mount_reports_every_failed_attempt` |
| 交叉核实-1 中毒容忍的成立性与两处具体缺口 | 已修（Phase 15） | `an_abandoned_write_never_reaches_the_server` |
| 交叉核实-2 同一服务 face 的注册文档/envelope 两套实现 | 已修（Phase 15） | `the_reply_envelope_round_trips_both_arms` |
| 交叉核实-3 ABI 导出符号集一致但命名与转发常量小不一致 | 已修（Phase 15） | 结构性/文档类修复（无行为钉测） |

<!-- review-status:end -->
