# 基础设施子系统代码质量审核（fr-wire / fr-schema / fr-timeout / fr-net）

- 审核对象：`crates/fr-wire`（5499 行）、`crates/fr-schema`（7963 行）、`crates/fr-timeout`（533 行）、`crates/fr-net`（1331 行）
- 审核方式：源码全量阅读 + 关键路径**实证探针**（Rust 探针/裸 socket 连通性/URL 解析器行为对照）；未改任何生产文件，探针文件已删除
- 审核日期：2026-11-15
- 强度：`high`（7 角度 + 2 finder + 内联验证 + sweep）
- 结论：**P0 为 0；P1 6 项，P2 8 项**。四个 crate 的架构分界与 fail-closed 骨架总体成立，问题集中在三处——(1) `fr-wire` 用 `#[serde(untagged)]` 做「已知/未知」合并扩展，代价是**已知类型的畸形载荷被静默降级为不透明对象**；(2) `fr-net` 的 IP 公网判定与 `ipaddr.js` 的 `SpecialRanges` 不等价，且 `fr-net` 对外错误通道把底层原因整段丢弃；(3) `fr-schema` 的 Union 校验与自身投影的 JSON Schema 语义漂移。

> **修复状态（2026-11-19 收口）**：P1-3 的 `map_err` 腿（Phase 9c）与其余八条（Phase 16）均已修：
> `is_public_v6` 补 `::/96`、`is_non_public_ip_literal` 写明 URL 规范化前提、带 body 的 GET/DELETE 错误带原因、
> 错误路径按容量返回 `STATUS_CAPACITY`、三处 `untagged` 改手写 `Deserialize`（已知 tag 必严格解码）、
> Union 传播 `required`、`json_stream` 与发布文档对齐、`abort_with` 先记录原因再发布中止。
> 严格解码还逮出一条真实生产缺陷（`plan_controller` 注入消息缺 `id`），已修。
> P1-20 的窗口从外部不可断言，属结构性修复（见 progress.md 记账）。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件模型 | 4 | 四个 crate 均为纯 rlib 支撑件，无内核类型泄漏；`fr-wire` 集中承载跨插件契约常量（`services`）是既定判例的正确落点；`outbound` 常量带测量依据。扣分于 `fr-net` 的 http 后端与 pinned 解析器同 crate 放置但 CM 边界含糊 |
| 2 错误处理与鲁棒性 | 2 | `fr-net` 把每个 ureq 失败塌缩成常量串 `"HTTP request failed"`，模块文档却承诺「verbatim」；`fr-schema::validate_plugin_config` 丢弃 `Violation::path`；`fr-net` 错误路径吞 `write_out` 返回值 |
| 3 并发与资源 | 3 | `fr-timeout` 的 CAS-then-lock 顺序制造了 `is_aborted()==true && reason()==None` 的窗口；`fr-wire::acp::LineBuffer` 对未终止行无上限 |
| 4 协议/序列化正确性 | 2 | `#[serde(untagged)]` 的 Known|Other 三分支（`TurnEndReason`/`Message`/`ContentBlock`）把畸形已知载荷转成不透明；已知事件 `data` 的新增字段在同一事件读出再写回时被丢弃 |
| 5 API 与类型建模 | 3 | newtype 与 `TrueOnly` 用得好；但 `SessionSeq`/`SessionLogOffset` 的 `Deserialize` 绕过自身 `new` 的范围准入，两个入口语义不一致（**已修（Phase 7）**，见问题清单第 9 条标注） |
| 6 可测试性 | 3 | `fr-net`/`fr-timeout`/`fr-wire` 单测覆盖扎实、注释带 dsh 行号；`fr-schema` 的 registry 4583 行里大量表驱动断言只验「存在性与形状」，不验行为 |
| 7 文档与一致性 | 3 | 模块文档总体准确且引用精确；`fr-net` 的「verbatim」与代码相反、`SessionHeader.version` 的文档承诺 4 而类型不设限 |

---

## 问题清单 · fr-net

### P1

1. **`is_public_v6` 与 `ipaddr.js` 的 `SpecialRanges` 不等价（安全）** — `crates/fr-net/src/pinned.rs:283-303`

   代码逐条镜像了 `ipaddr.js` 2.2.0 的 IPv6 `SpecialRanges`（我下载该版本源码逐条比对），覆盖 `ipv4Mapped`/`rfc6145`/`rfc6052`/`6to4`/`teredo`/`benchmarking`/`amt`/`as112v6`/`deprecated`/`orchid2`/`drone`/`reserved`。但 **`::/96`（IPv4-compatible，`ipaddr.js` 里没有对应 range）完全未被覆盖**，因此 `::7f00:1`、`::a00:1` 这类地址被判为 public。

   实证（本机 Linux 6.12，127.0.0.1 上监听后以 IPv6 socket 连接）：

   ```
   ::7f00:1         -> OSError [Errno 101] Network is unreachable
   ::ffff:0:7f00:1  -> OSError [Errno 101] Network is unreachable
   ::ffff:7f00:1    -> CONNECTED -> reaches 127.0.0.1
   ```

   即当前内核下 `::/96` 不可路由，**这条在本机不可利用**；但分类器的正确性依赖内核策略而非代码自身，且在启用 IPv4-compatible 路由的栈（部分 BSD/嵌入式）上会直接绕开 SSRF 防护。这是 dsh 侧由 `ipaddr.js` 语义承担、fr 侧手工镜像时遗失的一格。

   建议：`is_public_v6` 增补 `p[..6] == [0,0,0,0,0,0]`（`/96`，且已排除 `::` 与 `::1`）判为 private；或在文档中明确记录「镜像 `ipaddr.js` 2.2.0，`::/96` 的差异是刻意保留」，并补一条钉测把这个决定固定下来。当前**两者都没有**——既未覆盖也未记录。

2. **`is_non_public_ip_literal` 用 Rust 的 `IpAddr` 解析器，而非 WHATWG 主机名规范化（安全）** — `crates/fr-net/src/pinned.rs:94-99`

   dsh 对位实现（`packages/web/web-fetch-http/src/network.ts:173`）用的是 `isIP()`；fr 用 `str::parse::<IpAddr>()`。两者的差异在代理路径上才显现：`is_non_public_ip_literal` 的语义是「无需解析、地址已明示，交给本机代理就等于直连被禁的 loopback/私网」。而调用方拿到的 hostname 是 **URL 解析后的规范化主机名**。

   实证（`url` 2.x，与 `fr-tools-builtin` 同一依赖）：

   ```
   http://2130706433/        -> host=Some("127.0.0.1")      # 通过 Rust 解析，判为非公网 ✅
   http://[::7f00:1]/        -> host=Some("[::7f00:1]")      # Rust 解析成功但 is_public_v6 判公网 ❌
   http://[::ffff:127.0.0.1]/-> host=Some("[::ffff:7f00:1]") # to_ipv4_mapped 覆盖 ✅
   ```

   `url` 已经把 `2130706433`/`0x7f.1`/`0177.0.0.1` 规范化成 `127.0.0.1`，所以第 3 条 finder 候选（inet_aton 拼写漏判）**被驳倒**——URL 解析层已经吃掉。真正的漏洞是第 1 条的 `::/96` 通过这里传导。

   建议：修第 1 条之后本项自动闭合；同时把「主机名必先经 `url` 规范化」写进 `is_non_public_ip_literal` 的文档与钉测。

3. **`fr-net` 丢弃全部传输错误原因，与模块文档直接矛盾** — `crates/fr-net/src/http.rs:256`

   ```rust
   .map_err(|_error| TransportError::new("HTTP request failed"))?;
   ```

   模块文档（`http.rs:6-8`）明确承诺「the seam carries transport failures verbatim from the HTTP layer」。实际上 DNS 失败、TCP 拒绝、TLS 证书错误、读超时全部塌缩成同一个常量串。`TransportError` 只有 6 个构造点，`message()` 的唯一生产消费者是 `web_fetch_http.rs:438`（把它拼进 `WEB_PROVIDER_ERROR` 文本）与 `files_api.rs:415`（丢弃）。

   用户可见后果：`web_fetch` 拿到的错误是 `web fetch failed: HTTP request failed`，而 dsh 对位实现（`provider.ts:270`）是 `web fetch failed: ${String(error)}`——带原始原因。运维无法从这条错误区分「域名不存在」和「证书过期」。

   建议：`TransportError::new(format!("HTTP request failed: {error}"))` 或保留 `source` 链；若判定「不外泄底层文本」是刻意裁决，则必须改掉模块文档那句「verbatim」，并补一条注释说明取舍。

4. **错误路径吞掉 `write_out` 的返回值，容量不足时静默失败** — `crates/fr-net/src/plugin_shell.rs:120`

   ```rust
   let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
   return STATUS_FAILED;
   ```

   成功路径在同样条件下返回 `STATUS_CAPACITY`（`:125`）。一处 `dispatch` 失败且错误文本长于 `cap` 时，内核收到 `STATUS_FAILED` 但 `out_len` 未被写入（`write_out` 在 `src.len() > cap` 时直接 `return false`，不写 `*out_len`），调用方拿到的 `out_len` 是上次调用残留值——**可能读到越界或读到陈旧字节**。

   建议：错误路径同样区分 `STATUS_CAPACITY`，并由调用方按 `STATUS_CAPACITY` 扩容重试。

### P2

5. `crates/fr-net/src/http.rs:285` — 非 UTF-8 响应头经 `to_str().unwrap_or("")` 变成空串，`HttpResponse::header` 对实际存在的头回答 `Some("")`。响应头在 HTTP/1.1 下允许 obs-text（0x80-0xFF），一旦服务端回 Latin-1 编码的 `Content-Disposition` 文件名，`web_fetch` 会看到空值而非拒绝。

   > **已修（Phase 8）** `fetch_raw` 改 `String::from_utf8_lossy(value.as_bytes())`——obs-text 字节以 U+FFFD 可见保留，存在的头不再塌成空串（钉测 `obs_text_header_values_survive_the_transport`，变异回退→红）。

6. `crates/fr-net/src/http.rs:201` — `pinned()` 传 `window: None`，继承 SSE-gap 裁决。生产路径 `web_fetch_http.rs:417` 已改用 `pinned_with_read_window(.., Some(remaining))`，所以无生产消费者；但公开 API 留了一个「无读超时也无总时限」的构造点，下一个调用者会踩到。建议把 `pinned` 改为 `pub(crate)` 或让它 `#[deprecated]`。

   > **已修（Phase 8）** `pinned()` 构造点整体删除，`pinned_with_read_window` 成为唯一 pinned 入口（窗口必传），文档写明理由；crate 内唯一测试调用点改走显式窗口。workspace 全量构建证明无外部消费者。

7. `crates/fr-net/src/pinned.rs` — `discover_nat64_prefixes` 在每次 `resolve_public_addresses` 时都对 `IPV4ONLY_DISCOVERY_HOST` 做一次真实 DNS 查询（`:137-141`），而 `resolve_public_addresses` 没有成功缓存。`web_fetch` 每个重定向 hop 都走一次，等于每个 hop 两次 DNS。dsh 侧同样如此（同构），但 fr 没有注释说明这是刻意对齐而非疏漏。

   > **已修（Phase 8）** `discover_nat64_prefixes` 文档写明「刻意不缓存 = dsh 同构 + 安全面理由（过期前缀集会在网络变更后误分类 NAT64）」；钉测 `nat64_discovery_runs_once_per_resolution_without_caching` 计数 lookup（变异：插 OnceLock 缓存→红）。

## 问题清单 · fr-wire

### P1

8. **已知类型的畸形载荷被静默降级为不透明对象（三处同构）** — `crates/fr-wire/src/event.rs:26`、`crates/fr-wire/src/message.rs:184`、`crates/fr-wire/src/content.rs:175`

   三处都是 `#[serde(untagged)] enum { Known(..), Other(RawObject) }`。untagged 的语义是「任一分支成功即可」，所以**已知 tag + 畸形载荷**会落到 `Other`，与「未知 tag」不可区分。

   实证（`crates/fr-wire` 探针，已删除）：

   ```
   {"type":"turn/end","data":{"turn":0,"reason":{"kind":"aborted","reason":{"kind":"bogus"}}}}
     -> TurnEnd { reason: Other({"kind":"aborted","reason":{"kind":"bogus"}}) }
   {"type":"user/message","data":{"role":"user"}}
     -> UserMessage(Other({"role":"user"}))
   {"type":"user/message","data":{...,"content":[{"type":"text"}]}}
     -> UserMessage(Known(..)) 且 blocks[0] == Other({"type":"text"})
   ```

   三个后果，按严重度：

   - `TurnEndReason`：一个损坏的 `aborted` 原因被读成「插件自定义的未知原因」。`fr-acp/src/codec.rs:10-19` 的 `turn_end_to_stop_reason` 对未知原因返回 `StopReason::EndTurn`——**一次本该报错的中断被报告为正常结束**。
   - `Message`：`message_projection.rs:329` 对 `Message::Other` 返回空 blocks，于是 deriveMessages 静默丢掉这条消息；`fr-llm-*/history_transform.rs` 也把它投影为空。既没有 corrupt 拒绝，也没有 diagnostic。
   - `ContentBlock`：一个畸形 `text` block 变成不透明块，`message_projection` 把它当作无内容块跳过。

   `fr-session` 的 v4 准入（`persist/v4_checks.rs`）确实补了一部分（`assert_v4_developer_data`、`assert_v4_system_message_fields` 等），但**只覆盖持久化读路径**，且覆盖面是「若干已知事件类型」的枚举而非全集——`turn/end` 的 `reason` 结构不在检查范围内（`v4_checks.rs` 里 `reason` 只出现在测试 fixture）。

   建议：`Known` 分支的判别必须先按 tag 命中、再解析载荷，tag 命中但载荷畸形时**返回 Err**。具体做法是给 `SessionEvent` 的 `deserialize_data`（已有按 type 精确分派的骨架）同样给 `TurnEndReason`/`Message`/`ContentBlock` 加按 tag 的分派层，只在 tag 未知时落 `Other`。这正是 `event.rs` 模块文档自述的目标（「a known type and its data can never drift」），但实现只对事件层做到，对更深的两层没做到。

9. **`SessionSeq`/`SessionLogOffset` 的 `Deserialize` 绕过自身的范围准入** — `crates/fr-wire/src/ids.rs:78`、`:123`

   `#[serde(transparent)]` 直接透传 `u64`，`new()` 里的 `SAFE_INTEGER_MAX` 检查不参与反序列化。任何超过 2^53-1 的 seq 都能从 JSON 读进来，然后在 `time`/`seq` 运算里静默丢精度（JS 语义下根本不存在这种值）。

   `fr-session` 的 `framing::safe_count`（`persist/framing.rs:47-52`）在物理行层做了同样的检查，所以**持久化路径是安全的**；不安全的是非持久化入口：`fr-acp/src/session.rs:480`、`fr-acp/src/server.rs:890` 两处 `serde_json::from_value::<SessionEvent>(...)` 直接吃插件事件，无 framing 层。

   建议：给两个 newtype 手写 `Deserialize`（`u64::deserialize` 后走 `new()`，越界报 `serde::de::Error`）。这是唯一让「准入」名副其实的做法；否则 `new()` 的文档「Admits `value` when…」与实际可达面不符。

   > **已修（Phase 7）** 手写 `Deserialize`（`u64::deserialize` → `new()` → `serde::de::Error::custom`，越界值进入错误文本）；连带改判一处：`SessionLogOffset::new` 原样复用 `SessionSeqRangeError`，拒绝文案谎报 `SessionSeq`——新增 `SessionLogOffsetRangeError`。钉测覆盖两个 newtype 的 cap 拒收 + `SessionEvent` 信封 `seq` 与 `sourceEventSeqs` 成员的越界拒收（变异校验：回退透传 → 3 钉测红，恢复 → 59 全绿）。

### P2

10. `crates/fr-wire/src/event.rs:681` — 已知事件的 `data` 解码进 struct 后，struct 无 `#[serde(flatten)] extra`，因此**新写入者加到已知事件 `data` 里的字段在「读出再写回」时被丢弃**。实证：`{"type":"turn/start","data":{"turn":0,"newWriterField":{"a":1}}}` 重新序列化后 `data` 只剩 `{"turn":0}`。这与 `message.rs`/`content.rs` 刻意保留 `extra` 的做法不一致（那两处的文档明确写「a newer writer's log is never silently reshaped」）。触发面：fork（`fork.rs:38` 对整个 prefix 做 `.to_vec()` 后重写）、repair（`repair.rs` 合成 closer）、以及 ACP/SDK 的事件中转。建议给所有已知 `*Data` struct 加 `#[serde(flatten)] extra: RawObject`。

11. `crates/fr-wire/src/message.rs:113` 等 — `#[serde(flatten)] extra` 序列化时排在固定字段之后，所以从日志读出的消息重新编码后**键序与原写入不同**。`serde_json` 开了 `preserve_order`，键序影响逐字节对拍（`deriveMessages` 的「逐字节可重现」承诺靠锚点测试）。建议确认 golden 对拍是否会因此误报；若会，需要在读入时把 `extra` 的键合并回固定位置。

   > **已核对（Phase 8，不改行为）** golden 对拍不会误报：`crates/fr/tests/golden_session.rs` 的比较是 field-path 集合（`shapes()` 走 `BTreeSet`），`fr-session` golden 测试比较 `Message` 语义相等（`PartialEq`），两者都不读键序；「逐字节可重现」锚点无字节对拍测试。实测 `serde(flatten)` 的行为（钉测 `extra_fields_re_encode_after_the_fixed_fields`）：消息信封固定字段是闭集（extras 全落在 `source` 对象内、按插入序排在 `kind` 之后），属性被钉测固化——serde 升级若悄悄改变该行为即红。

12. `crates/fr-wire/src/base64.rs:90` — 解码器不校验被丢弃的低位，也不要求 padding 之后必须是字符串结尾。实证：`"Zg==Zm9v"` 解出 `[102,102,111,111]`（即 base64 **拼接**被当作合法），`"Zh=="` 解出 `[102]`（`0x68` 的低 4 位非零，标准编码器永远不会产出）。消费者包括 `fr-mcp-core/src/admission.rs:69`（附件字节）。建议：要求「`=` 必须在最后一组」且「非末组不得出现 `=`」，并校验末组的被丢弃位为 0。

   > **已修（Phase 8）** 三规则齐：padding 只许出现在整串最后一组（拼接 `Zg==Zm9v` 拒绝于首个 `=`）、丢弃位必须为零（`Zh==`/`Zm9=` 拒绝，值+位置进错误）、外加编码器全量回环钉测（0-64 字节编码全部可解码）。变异回退→红。

13. `crates/fr-wire/src/stream.rs:112` — `TextChunks`/`ReasoningChunks`/`ToolCallChunks` 的 `dt`/`texts`/`args` 长度在类型层无约束。消费者 `fr-llm/src/assistant_stream.rs:598-604` 做了一次 `dt.len() != fragments.len() - 1` 检查并返回 `None`，`expand_assistant_stream`（`:479-502`）做了完整校验——所以读路径是防御的。但 `AssistantStreamRecord` 是公开 wire 类型，任何第三方消费者都可能直接 `dt[i]`。建议在 `stream.rs` 提供 `struct PackedRun` 把所有三者绑成一个类型，让「一个 gap 一个成员」不可表达地违反。

   > **已修（Phase 8）** `PackedRun` 落地（`bind`/`from_record`：`dt.len() == members-1` 可构造即真）；wire serde 形状不动（dsh 1:1 兄弟数组），枚举文档写明不变量与 PackedRun 的证人角色。钉测 `packed_run_binds_only_well_formed_runs`。

14. `crates/fr-wire/src/event.rs:116` — `SessionHeader.version` 是裸 `u64`，文档说「always 4 today」，但类型不设限、也没有 `Deserialize` 准入。持久化层的 `refuse_foreign_format_version`（`persist/header_line.rs:103-117`）做了检查，非持久化入口没有。同第 9 条。

   > **已修（Phase 8）** 手写 `Deserialize`（内部 RawHeader 解码后 version != 4 即 decode error，文案对齐持久化层的 foreign-format 拒绝形状）；钉测 `session_header_deserialize_admits_only_version_four`（3/5/0 拒绝 + v4 往返），变异回退→红。

15. `crates/fr-wire/src/acp.rs:343` — `LineBuffer::push` 把未终止字节无限追加进 `self.pending`，无单行上限。`fr-acp`/`fr-sdk` 都从 stdin 喂它（`fr-acp/src/engine.rs:124`、`fr-sdk/src/engine.rs:121`），一个不吐换行的对端可以让宿主进程内存无限增长。dsh 侧（`packages/sdk/protocol/src/transport.ts:175-178`）同样无上限——同构，但 fr 是长驻进程，风险更高。建议加一个显式行上限并返回 `FrameFailure`。

   > **已修（Phase 8）** 两份 `LineBuffer`（fr-wire acp 与 fr-sdk codec）各加 `MAX_LINE_BYTES = 16 MiB`（与宿主 reply 面同界）：`push` 超限返回 `Err(超限字节数)`，两消费方 engine 的读循环接住即 fail-closed（stdin 失败文本带 cap 与实际值，shutdown 退出 1）。钉测双侧（恰好 cap 缓冲、+1 拒绝、完整超限行照常闭合），变异删 cap→红。

16. `crates/fr-wire/src/services.rs:547` — `session-projections::METHOD_RELEASE_BY_OWNER = 1009` 与 `session-persistence::METHOD_PERSISTED_REQUEST_HEADER = 1009` 数值相同。**核查结论：不是冲突**。两个 service 名不同，`fr-session` 的 dispatch 只路由自己的 13 个选择子、其余一律 `unknown session-persistence method`（`plugin_shell.rs:298-303`），`fr-session-projections` 独立 provide 自己的 service。数字复用有文档依据（`services.rs:504-506`、`CLAUDE.md:8`）。此候选**驳回**，但建议在 `services.rs` 的两个 1009 旁边各加一句「与另一 service 的 1009 同值，按 service 名分派，不冲突」，免得下一个读者或静态检查重复报。

   > **已修（Phase 8，按建议的注释项）** 两个 1009（`session-persistence::METHOD_PERSISTED_REQUEST_HEADER` 与 `session-projections::METHOD_RELEASE_BY_OWNER`；另 `fs::METHOD_STREAM_TEXT` 同值一并注明）各加「同值按 service 名分派，不冲突」文档。

## 问题清单 · fr-schema

### P1

17. **Union 校验恒以 `required=false` 下钻，与自身投影的 JSON Schema 语义相反** — `crates/fr-schema/src/schema.rs:347-370`

   `validate_value(alternative, value, false, path, &mut violations)` 对每个分支强制 `required=false`。但 `validate_value` 的第一句是 `if value.is_null() && !required { return; }`（`:250-252`），所以 **null 永远满足 Union**。

   与此同时 `to_json_schema`→`project_core` 对 required 的 Union 投影出 `not: {"type": "null"}`（`schema.rs:571-589`，union 走 `type_name=None` 分支）。

   即：`to_json_schema` 告诉用户「这个字段不可为 null」，`validate` 却接受 null。两个面字面互相矛盾。

   可达性：我扫了 `registry.rs` 全部 `Property` 声明，**当前只有一个 Union 属性 `max-depth`，且 `required: false`**，所以生产路径下两者恰好一致，缺陷**当前不可观测**。但这是「契约面与执行面漂移」的种子——一旦有人加一个 required Union，投影文档与激活期校验会给出相反的裁决。

   建议：`validate` 的 Union 分支把外层 `required` 透传给各 alternative；同时补一条钉测，断言「required Union + null → violation」，让投影与校验在同一断言里互相校验。

18. **`json_stream` 的整数校验用 `as_i64()`，与其自身发布的 schema 文档不一致** — `crates/fr-schema/src/json_stream.rs:176`

   `schema.rs:263-278` 明确按 JSON Schema 2020-12 的「零小数即整数」语义用 f64 域校验，并注释说明这是刻意对齐 dsh 运行时。`json_stream.rs:137` 的 `to_document` 投影出 `{"type":"integer","minimum":0}`，同样按 2020-12 语义。但 `json_stream.rs:176` 的 `check` 用 `value.as_i64()`——`1.0` 被拒。

   可达性：`validate_line` 的消费者是 `fr-headless/src/json_stream.rs` 的测试（`:762`），生产路径不校验。属测试基础设施的自相矛盾。

   建议：改成与 `schema.rs` 同款 f64 + `fract()==0.0` 判定，或直接复用 `schema::validate`。

### P2

19. `crates/fr-schema/src/lib.rs:48` — `validate_plugin_config` 只把 `violation.message` 拼进错误串，丢弃 `violation.path`。嵌套配置组的违规时报错是 `fr-tui config: expected string`，无法定位到是哪个键。`Violation.path` 就是为此而生的字段（`schema.rs:218-220` 的文档）。这是所有插件激活失败的共享诊断面，改一行即可（`format!("{}: {}", violation.path, violation.message)`）。

   > **已修（Phase 8）** 非 path 违规改 `"{path}: {message}"`（path 空保持裸 message，不出悬空分隔符）；钉测断言 `fr-tool-lsp config: max-locations: …` 形状 + 无悬空 `: :`，变异回退→红。

## 问题清单 · fr-timeout

### P1

20. **`abort_with` 的 CAS-then-lock 顺序制造出「已中止但无原因」的可观测窗口** — `crates/fr-timeout/src/lib.rs:178-188`

   ```rust
   if self.state.aborted.compare_exchange(false, true, ...).is_ok()
       && let Ok(mut slot) = self.state.kind.lock()
   { *slot = Some(kind); }
   ```

   CAS 成功与 reason 写入之间不是原子的。另一个线程在此窗口里读 `is_aborted()`（`load(SeqCst)`）得到 `true`，再读 `reason()` 得到 `None`。

   更糟的是**中毒路径**：`&& let Ok(mut slot) = ...` 在锁中毒时整条短路，`aborted` 已被置 true 而 reason 永远不写。`reason()` 本身也 `lock().ok()?`——中毒时返回 `None`。

   生产影响：`fr-tools/src/service.rs:1157` 与 `fr-guard-timeout/src/lib.rs:93` 都走 `timeout_of(signal.reason(), Some(CODE))`。`reason()` 为 `None` 时 `timeout_of` 返回 `None`，于是**超时被判为「非超时」**——工具超时该返回 `TOOL_TIMEOUT` 却走了普通完成路径。`fr-tools/src/service.rs:1155` 还有 `let fired = deadline.check();` 是 true 但 `timeout_code` 是 None 的组合。

   这违反 PRD 的 fail-closed 原则：不确定时必须按失败处理，而不是按成功处理。

   建议：(a) 把 reason 塞进 `AtomicPtr`/`AtomicU64` 索引表，让「置位」与「写原因」是同一次原子写；(b) 至少让中毒路径 `unwrap_or_else(PoisonError::into_inner)`（项目既定模式，见 `fr-mcp-core/src/protocol.rs:389`），并把 `&&` 短路改成嵌套 `if`，保证 `aborted=true` 时 reason 一定被写入。

### P2

21. `crates/fr-timeout/src/lib.rs:119` — `clamp_timeout` 只校验调用方 hint，不校验 `def`。若 `def` 是 `NAN`/`0`/负数，`f64::min(NAN, max)` 返回 `NAN`，`Some(NAN)` 一路传到 `Duration::from_millis`。**核查结论：生产路径已被堵住**——`fr-shell/src/executors.rs:334-345` 与 `fr-ptc/src/config.rs:189-200` 都在配置层 `assert_positive_finite` 了 `timeout_ms`/`max_timeout_ms`。所以这是「库函数语义不完整」而非可达缺陷。建议在 `clamp_timeout` 文档里明确「`def` 由调用方的配置校验负责」，或顺手加一行 `debug_assert`。

   > **已修（Phase 8，按建议双管）** 文档写明「`def`/`max` 由调用方配置层负责（生产两调用方已在 config admission 校验）」+ `debug_assert!` 双断言（def/max 正有限），测试补契约形状断言。

---

## 值得记录的驳回项

- **finder A #1（`is_public_v6` 漏 `::/96`）**：保留为 P1，但已实证本机内核不可路由，实际可利用性低；价值在于代码与 `ipaddr.js` 的偏离未被记录。
- **finder A #3（`is_non_public_ip_literal` 漏 inet_aton 拼写）**：**驳回**。校验发生在 `url::Url` 规范化之后，`2130706433`/`0x7f.1`/`0177.0.0.1` 全部已被 `url` 归一为 `127.0.0.1`（实证见第 2 条）。
- **finder B #1（`RELEASE_BY_OWNER` 1009 冲突）**：**驳回**，见第 16 条。
- **finder B #3（`json_stream` 整数判定漂移）**：保留为 P1，但降级说明——生产不消费 `validate_line`，仅测试基础设施自相矛盾。
- **finder A #8（`clamp_timeout` 不校验 `def`）**：降为 P2，生产路径已在配置层校验。
- **finder B #10（`pinned()` 无读超时）**：降为 P2，生产路径已改走 `pinned_with_read_window`。

## 未覆盖项

- 角度 D 的一部分：`fr-net` 的 `UreqFetch` 是同步阻塞客户端，没有连接池/并发上限的静态审视——它每请求新建 `Agent`（`pinned` 路径刻意如此，`new()` 路径共享 `OnceLock`），并发上限由上层（`fr-llm-deepseek` 的工作线程）决定，本模块无对应约束。
- `fr-schema/src/registry.rs`（4583 行）只审了 Union/null 相关的投影与校验路径；该文件是纯声明表，其余 4000 行是逐插件配置节的镜像，未逐条与 dsh 的 26 个插件声明对拍（这属于 binding-audit 而非 code review 的范围）。

## 建议的修复顺序

1. 第 20 条（`fr-timeout` CAS/lock）—— 唯一会把「超时」误判成「正常完成」的缺陷，影响全部工具与 LLM 流。
2. 第 8 条（三处 untagged 降级）—— 日志损坏被静默吞掉，波及 deriveMessages、ACP stop reason、fork。
3. 第 3 条（`fr-net` 错误塌缩）—— 一行改动，直接决定 `web_fetch` 的可运维性。
4. 第 9 条（seq/offset 反序列化准入）—— 两个手写 `Deserialize`。
5. 第 17、18、19 条（`fr-schema` 三处契约面漂移）—— 第 19 条一行，17/18 各一个小改动 + 钉测。
6. 第 1、2、4 条（`fr-net` IP 判定与错误路径）—— 第 4 条是防御性的，1/2 需要先决定「镜像 ipaddr.js 还是镜像内核行为」。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

11 条未修项全部处置完毕（Phase 0 盘点前已有 9 条修完、1 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-5 非 UTF-8 响应头被 to_str().unwrap_or 变成空串 | 已修（Phase 8） | `obs_text_header_values_survive_the_transport` |
| P2-6 公开的 pinned() 仍构造无读窗口后端 | 已修（Phase 8） | `pinned_transport_roundtrips_loopback_with_domain_host` |
| P2-7 NAT64 前缀发现每 hop 两次 DNS 且无刻意对齐注释 | 已修（Phase 8） | `nat64_discovery_runs_once_per_resolution_without_caching` |
| P1-9 SessionSeq/SessionLogOffset 的 Deserialize 绕过 SAFE_INTEGER_MAX 准入 | 已修（Phase 7） | `session_seq_deserialize_admits_cap_and_rejects_beyond`、`session_log_offset_deserialize_admits_cap_and_rejects_beyond` |
| P2-11 flatten extra 使重编码键序与原写入不同 | 已修（Phase 8） | `extra_fields_re_encode_after_the_fixed_fields` |
| P2-12 base64 解码器不校验填充位置与非末组被丢弃位 | 已修（Phase 8） | `decode_rejects_concatenation_and_nonzero_dropped_bits` |
| P2-13 TextChunks/ReasoningChunks/ToolCallChunks 的长度关系在类型层无约束 | 已修（Phase 8） | `packed_run_binds_only_well_formed_runs` |
| P2-14 SessionHeader.version 为裸 u64 且无反序列化准入 | 已修（Phase 8） | `session_header_deserialize_admits_only_version_four` |
| P2-15 LineBuffer::push 对未终止行无上限 | 已修（Phase 8） | `line_buffer_refuses_an_oversized_unterminated_line` |
| P2-19 validate_plugin_config 丢弃 violation.path | 已修（Phase 8） | `config_failures_carry_the_violation_path` |
| P2-21 clamp_timeout 只校验 hint 不校验 def | 已修（Phase 8） | `clamp_timeout_pins_semantics_and_text` |

<!-- review-status:end -->
