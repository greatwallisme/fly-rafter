# 入口子系统代码质量审核（fr-acp / fr-sdk / fr-tui）

- 审核对象：`crates/fr-acp`（6 572 行：`server.rs` 1346 / `session.rs` 1345 / `engine.rs` 958 / `model_control.rs` 721 / `content.rs` 624 / `plugin_shell.rs` 455 / `mcp.rs` 388 / `link.rs` 203 / `updates.rs` 126 / `config.rs` 138 / 其余）、`crates/fr-sdk`（3 911 行：`server.rs` 1339 / `engine.rs` 716 / `notify.rs` 444 / `plugin_shell.rs` 437 / `session.rs` 210 / `content.rs` 203 / `link.rs` 176 / `wire.rs` 119 / `config.rs` 102 / `codec.rs` 80 / 其余）、`crates/fr-tui`（13 761 行：`plugin_shell.rs` 3205 / `model.rs` 1805 / `tests/scenarios.rs` 1678 / `backfill.rs` 1482 / `render/markdown.rs` 1448 / `ui.rs` 1155 / `complete.rs` 734 / `keys.rs` 697 / `env/` 758 / `render/diff.rs` 302 / `details.rs` 236 / `diagnostics.rs` 147 / 其余）
- 审核方式：**内联单遍**（无 subagent，理由同 M06-M13）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/acp/acp/src/{index,session,codec,content,mcp,model-control,updates}.ts`、`packages/sdk/server/src/{index,server}.ts`、`packages/sdk/protocol/src/transport.ts`、`packages/bundle/headless/*`）+ 跨 crate 调用链（`fr-wire/src/acp.rs`、`fr-wire/src/services.rs`、`fr-agent-loop/src/{assistant_stream,agent_events}.rs`、`fr/src/{assembly,pump,exit_watcher}.rs`、`fr-schema/src/registry.rs`）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍；TUI 的渲染层按风险聚焦）
- 结论：**P0 为 0，P1 四条，P2 七条，P3 四条**（P1-3 的四条人机功效缺陷已就地修复；P1-4 已于 2026-11-18 由 Phase 8n 修复；P2-7 已于 2026-11-18 由 Phase 14 修复，两处原登记见文末并就地标注修复回执）

  三个入口的**协议层**移植质量很高，且各自对位各自的上游属实而非套模板：`fr-acp/src/codec.rs` 的 `turn_end_to_stop_reason` 与 dsh `codec.ts` 逐分支一致（含「`aborted`/`blocked`/`error` 都归 `end_turn`，`cancelled` 只留给显式客户端取消与处置」这条最易搞错的语义）；`fr-acp` 的审批桥（`server.rs:813-860`）与 dsh `acp/src/index.ts:164-176` 逐字节一致——两个 option（`allow-once`/`reject-once`）、三种 outcome 映射（`cancelled` → `"cancelled"`、`allow-once` → `"allowed-once"`、其余 → `"rejected"`）；`session.rs:close_once`（`:857-940`）与 dsh `session.ts:447-479` 的 try/catch 链逐条对齐，连「`drainDescendants` 失败既写 warn 又入 failures 而 `flush`/`dispose` 只入 failures」这个不对称都保住了；`fr-sdk/src/engine.rs` 的帧分类（id+method 请求、仅 id 响应、仅 method 通知、其余静默丢弃）与 dsh `transport.ts:206-236` 一致，且注释明确「malformed line 忽略不答」——这与 ACP 的「-32700 且继续读」是**两条不同的上游规矩**，fr 正确地没有统一。

  P1 二条都落在**入口与装配面的接缝**上而非协议层：TUI 的 AI 流帧缺会话过滤（M03 已记的同一缺陷在本模块的落点）、以及 TUI 的 `tui-interaction` 端点在线程外阻塞导致审批悬挂的窗口。另有一条**跨模块确认**：`show-reasoning` 因 `bake_entry_facts` 整体替换 config 而永不生效（M03 P1-5 在 TUI 侧的实证），已写入「主动撤回」一节的第 2 条（该条原拟撤回，核对后确认成立并改记为实证）。P2 六条覆盖无界通道、`session/prompt` 的取消语义、SDK 与 ACP 的创建去重差异、TUI 的渲染缓存、以及 `list_sessions` 的 subagent 过滤。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 三个 crate 的分层同构且干净：`engine`（协议机）/`server`（连接状态与方法分派）/`session`（单会话生命周期）/`link`（可测的跨插件 seam）/`sync`（毒容忍锁）。`fr-acp` 额外的 `codec`/`content`/`updates`/`model_control`/`mcp` 五面各自单一职责；`fr-sdk` 的 `notify`（单 worker 严格有序）与 `codec`（行缓冲）边界清楚；`fr-tui` 的 `model`（折叠）/`ui`（渲染）/`keys`（路由）/`backfill`（采纳回填）/`details`（三值结算）互不越界 |
| 2 错误处理与鲁棒性 | 3 | `RpcError` 的错误码族与 dsh SDK 逐条对应（ACP：`-32700`/`-32600`/`-32601`/`-32602`/`-32603`/`-32800`；SDK：只有 `-32601` 与 `-32603`，因 SDK 装一个总处理器）；`fr-acp` 的 `sync.rs` 对锁中毒恢复是连接级不变量（单会话 panic 不拖死连接）。扣分于 P1-2 的审批悬挂窗口 |
| 3 并发与资源 | 2 | `fr-sdk` 的 `CreationSlot` 去重（`server.rs:602-632`，含「racer 在状态锁外 park」的正确注释）与 `ShutdownFlight` 的单飞（`:456-484`）都是好设计。扣分于 P2-1（TUI 的五个无界通道）与 P2-3（ACP 无创建去重） |
| 4 协议/序列化正确性 | 4 | `codec.rs` 逐分支同构；ACP 的 `initialize` 门（`engine.rs:568-592`：非对象 params、缺失/非法 `protocolVersion`、越界值三条拒绝）与 SDK v1 的单一版本语义一致；ACP 的 batch 拒绝并关连接（`engine.rs:459-468`）是 v1 的正确裁决；`updates.rs` 只从**已提交**事件派生（`session.rs:on_session_event` 只对 Assistant/ToolCall/ToolResult 入队）守住了「未提交 attempt 不上 wire」 |
| 5 API 与类型建模 | 3 | `Inbound`/`LineWriter`/`Link` 三个 trait 让三个引擎都能在无 stdio 的情况下被单测驱动；`fr-tui` 的 `KeyAction` 与 `AskKind` 枚举把「模态优先级」变成类型而非注释。扣分于 P3-1（`fr-acp/src/sync.rs` 与 `fr-sdk/src/sync.rs` 是同一文件的第二份拷贝） |
| 6 可测试性 | 4 | 59 + 47 + 113 + 66 = 285 个测试全绿；`fr-tui/tests/scenarios.rs` 用 `UiCore` 的 `apply_*` 方法直接驱动，**与真实 select 循环共用同一批方法**（`plugin_shell.rs:1185-1195` 的注释明确说明「loop plumbing 与 tested behavior 不能漂移」），这是入口层最好的测试形状 |
| 7 文档与一致性 | 3 | 模块文档精确且引用上游行号；`fr-tui` 的 `adopt_session`（`:1089-1150`）用一整段注释解释了「为什么 resume 必须携带 route」（Phase 38 判例）。扣分于 P1-1 的注释缺口：`model.rs:apply_frames` 完全没有提到会话过滤 |

## P1 二条

### P1-1 TUI 的 AI 流帧无会话过滤，同进程子代理的 reasoning 会串进父会话显示

**位置**：`crates/fr-tui/src/plugin_shell.rs:374-380`（`decode_event` 的 3 号臂）、`crates/fr-tui/src/model.rs:977-1005`（`apply_frames`）

```rust
3 => {
    let frames = serde_json::from_value::<
        Vec<fr_agent_loop::assistant_stream::AssistantStreamFrame>,
    >(value.get("frames")?.clone())
    .ok()?;
    Some(BusEvent::Frames(Box::new(frames)))
}
```

`decode_event` 对 1/2/4/7 号事件都抽 `sessionId`，**唯独 3 号（`agent/assistant-stream`）不抽**，`BusEvent::Frames` 也只携带帧数组。而 `apply_frames`（`model.rs:977`）无条件把帧折进当前模型的 `stream`：

```rust
AssistantStreamFrame::Chunk { chunk, .. } => {
    let Some(stream) = self.stream.as_mut() else { continue };
    match chunk.as_ref() {
        StreamChunk::Known(KnownStreamChunk::TextDelta { text, .. }) => stream.text.push_str(text),
        StreamChunk::Known(KnownStreamChunk::ReasoningDelta { text, .. }) => stream.reasoning.push_str(text),
        _ => {}
    }
}
```

这是 M03 记入的同一缺陷在 TUI 侧的落点（M03 的记录点是 `fr-agent-loop/src/agent_events.rs:130-135` 的载荷缺会话标识）。dsh 的对应处置是**按 subject 过滤**（`packages/core/agent-loop/src/index.ts:122` 的 `streamReasoning` 里 `subject !== agent` 即跳过）。

**后果**：`fr-subagent` 的 in-process child 经 `agent::METHOD_CREATE` 走同一 `AgentEvents` 镜像、发到同一总线。于是子代理的 reasoning/text delta 会串进父 TUI 的流式显示区，表现为「用户没在问的东西突然流出来」。headless 单会话场景无感，TUI 的 `subagent` 工具是主要触发路径。

**可用的判据已经在数据里**：`AssistantStreamFrame::Start { attempt_id, .. }` 的 `attempt_id` 形如 `{session_id}:{attempt}`（M08 已核对 `assistant_stream.rs` 的帧序列）。修复有两条路：(a) 在 `decode_event` 里抽 `sessionId`（`fr-agent-loop` 的 `AssistantStreamBatchPayload` 需要先补这个字段——即 M03 的 P1-3）；(b) 暂时从 `attempt_id` 前缀解析并只接受当前会话的帧。**正确修法是 (a)**，因为 `attempt_id` 前缀是协议细节而非稳定标识。

### P1-2 `tui-interaction` 端点在线程外阻塞，审批/提问悬挂时无超时也无取消

**位置**：`crates/fr-tui/src/plugin_shell.rs:452-478`（审批臂）与 `:479-508`（提问臂）

> **已修（2026-11-19 review-leftover-remediation Phase 3）**：两处 `rx.recv()` 改为
> `wait_for_ask_reply`：`stop` 存活闸（teardown/UI 退出立即 fail-closed delegate）+ 200ms
> `recv_timeout` 切片 + 600s 总预算兜底（`ShellState::interaction_wait_budget` 可注入，测试用短预算验证）。
> 偏离与残余登记 PRD 19.2 条 58（固定上限截断长思考；wire 无取消载体，与 M10 P1-2 同根因待统一切片）。
> 钉测三条（stopped-ui ×2、elapsed-budget ×1），变异校验：回退裸 recv 三测全挂（EXIT=124）。
> **2026-12-11 P2 补足片**：TUI 在 `turn/end`、`agent/error`、running→非 running、切会话、teardown 时直接向已 park 的 reply lane 回 fail-closed delegate；600s 预算只留作“UI 存活但无事件”的最后兜底。`ask_tx`/`key_tx`/`cmd_tx` 同时改为有界。

```rust
let (tx, rx) = std::sync::mpsc::channel();
if state.ask_tx.send(Ask { kind, reply: tx }).is_err() {
    return Ok(json!({ "answer": "delegate" }).to_string().into_bytes());
}
Ok(rx.recv().map_or_else(
    |_| json!({ "answer": "delegate" }).to_string().into_bytes(),
    |value| value.to_string().into_bytes(),
))
```

`rx.recv()` 是**无超时阻塞**。这个 `serve_interaction` 是 `extern "C" fn call` 的臂，即它跑在**调用方插件自己的线程**上，并且横跨 dougong 的实例锁（CLAUDE.md 的「禁止在 handler 内无界等待」纪律）。

该窗口在三种情形下会永久悬挂：

1. **UI 线程已退出**（`run_ui` 的 `ui_loop` 返回后 `stop` 置位，`UiCore` 被 drop，`ask_rx` 的接收端消失）。`ask_tx.send` 仍成功（`UnboundedSender` 在接收端 drop 后才失败），但 `rx.recv()` 永远等不到回复——因为 `tx` 只被 `UiCore::try_apply_ask` 消费，而 UI 已不在。
2. **UI 线程卡在渲染**（`terminal.draw` 阻塞在慢 tty 上），用户决定无法被处理。
3. **`ask_tx` 是 `UnboundedSender`**（`:278`）：UI 不消费时，ask 无限堆积。

**与 M10 的 P1-2 是同一根因的两端**：M10 记录「`Approval::request` 无取消通道，answerer 阻塞即留悬挂 `approval/asked`」；本处是那个 answerer 的 TUI 实现，它把「阻塞」实现成了「无超时、无取消、无 UI 存活检查」。dsh 的对应面是 `AbortSignal` 竞速（`user-approval` 的 `req.signal`），TUI 的 answerer 在 signal abort 时返回 `'unavailable'` 而非继续等。

**fail-closed 方向是对的**（`send` 失败与 `recv` 断开都答 `"delegate"`，即交回上层走 fail-closed 路径），缺的是**主动退出阻塞**的能力。修法：把 `rx.recv()` 换成 `rx.recv_timeout(...)` 或在 `UiCore` 与 answerer 之间加一个 `Arc<AtomicBool>` 的「UI 存活」闸；两者都失败时答 `"delegate"`。这与 M10 P1-2 应合成一个切片（「审批应答链的取消通道」）。

## P2 六条

1. **TUI 的五个无界通道**（`plugin_shell.rs:276-278` 的 `bus_tx`/`ask_tx`，`:997` 的 `key_tx`，`:1574` 的 `cmd_tx`，以及 `:236` 的 `reply` 用的是有界 `std::sync::mpsc::channel`）。其中 `bus_tx` 是 bus 事件的唯一入口：`on_event` 只做 `bus_tx.send(event)` 并把返回值 `let _ =` 丢弃（`:713-716`）。若 UI 线程落后（例如渲染慢），bus 事件在无界队列里无限堆积——而 `agent/assistant-stream` 是高频率事件。`key_tx` 同样无界（poller 每 100 ms 最多一次，风险低）；`cmd_tx` 由命令执行回包驱动。建议至少给 `bus_tx` 加上界（丢弃最旧或合并 frames），因为它是唯一可能被高频流事件打满的通道。
   **2026-12-11 P2 补足片**：`bus` 早为 `BoundedQueue(256)`；本片把 `ask_tx`（8）、`key_tx`（256）、`cmd_tx`（64）全部改为 bounded，满时 ask 回 fail-closed delegate、key/command 丢弃并诊断。
2. **ACP 的 `session/prompt` 在取消后仍会等 `cancellationDone`**（`session.rs:790-830` 的 `settle_cancelled`）：`inflight.message_queued` 为真时，它会进入一个 `loop { if !snapshot.running || snapshot.closed { break } seen = wait_advance(seen, &|| false) }`——**这里的 cancelled 谓词是 `&|| false`**，即该内层循环**不响应后续取消**，只等 running 翻 false 或 closed。这与 dsh 的 `cancellationDone`（等被取消的活动到 idle）语义一致，但 `fr-acp` 的 `close_once` 也走同一个 `wait` 且传 `&|| false`（`:881-889`），所以一次 agent 永不进入 idle 的情形会让 `session/close` 永久挂着（且 `close` 的单飞闸会让后续 close 一起 park）。dsh 侧同样无超时，故**忠实移植**；但结合 M04 的「`detach` 零调用者」，这条路径没有后备释放。记录为「与 dsh 同形但无后备」。
3. **ACP 无创建去重，SDK 有**：`fr-acp/src/server.rs:375-460` 的 `new_session` 直接把 `agent::METHOD_CREATE` 发出去，靠 `state.activating` 集合（`list_sessions` 里读、`new_session` 里写）防重入，但两个并发的 `session/new` 携带**同一** `session_id` 时，第二个会等第一个？——不会：`activating` 只被 `list_sessions` 用来过滤，`new_session` 没有「同 id 已被 activating」的检查。`fr-sdk` 的 `CreationSlot` 则正确地让 racer park 在同一个 outcome 上（`server.rs:602-632`）。ACP 的 `session/new` 通常由不同客户端生成不同 id，所以风险低；但 ACP 协议允许客户端指定 id（`NewSessionParams` 无 id 字段则由服务端分配），实际不可达。记为**结构性不对称**而非缺陷。
4. **TUI 的 `render/markdown.rs`（1448 行）与 `render/diff.rs`（302 行）带 shadow-tui 出处头**（`CLAUDE.md` 的「`src/render/` — markdown/diff 渲染（带 shadow-tui 出处头）」）。本轮未逐行读这两块（属渲染保真度而非协议/状态机），只抽读了 `markdown.rs` 的表格与代码块边界处理。若需要渲染层级别的对照，应单独立项对位 shadow-tui 而非 dsh。
5. **~~`fr-acp/src/server.rs:590-604` 的 `agent_live` 每次 `session/list` 对**每个**持久化 header 调一次 `agent::METHOD_LIVE`~~**。一个含 500 个会话的 home 目录会让 `session/list` 发出 500 次跨插件 require（每次带实例锁与 JSON 编解码）。dsh 的 `listSessions` 读的是 `ctx.sessions.get(id)` 的同步注册表。建议改为一次批量查询或让 agent 服务提供 `live-set` 方法。
6. **SDK 的 `initialize` 校验 route 但 ACP 的 `initialize` 不校验 selection**：`fr-sdk/src/server.rs:256-348` 的 `initialize` 会拒绝空 effort、非正 `maxTokens`、未列出的 provider、模型不声明的 effort（四条各有逐字文案）；`fr-acp` 的 `initialize`（`server.rs:324-358`）只回 capabilities 与 agentInfo。这与 dsh 一致（ACP 的 model selection 走 `session/set_config_option` 而非 initialize），但两个入口对「route 合法性」的把关强度差异值得在文档里注明，免得被误读为 ACP 的缺漏。

   > **已修（Phase 18，2026-11-21）**：`agent` 服务新增 `METHOD_LIVE_SET`（18，`{sessionIds}` → `{live: {id: bool}}`），`fr-acp` 的 `list_sessions` 先做本地过滤，再把候选按 `LIVE_SET_CHUNK`（64）分块批量探活；某块被拒时**只对块内 id 回落单点探针**，因此一次批量失败不会让整页 fail-open。钉测 `list_sessions_asks_liveness_once_for_the_whole_page`（断言批量面恰一次、单点面零次，且批量负载只含候选 id）与 `a_refused_liveness_batch_falls_back_to_the_single_probe`；agent-loop 侧 `live_set_answers_the_whole_candidacy_list_without_mailboxes` 钉批量面与单点面同一判据且不建邮箱。变异：回退逐 header 探活 → 红；删回落 → 红。

## P3 四条

1. **~~`fr-acp/src/sync.rs` 与 `fr-sdk/src/sync.rs` 是逐字重复的两份~~（各约 30 行，`lock` + 毒容忍）。`fr-tui` 没有第三份（它用 `Mutex::lock()` + `let Ok(...) else`）。建议提到 `fr-wire` 或一个共享 rlib。

   > **已修（Phase 18，2026-11-21）**：两份副本删除，收为 `fr_wire::sync`（`lock` + `wait`），`fr-acp`/`fr-sdk` 改为 `pub use fr_wire::sync`。随共享面补两条钉测：`a_poisoned_lock_still_answers`（中毒锁仍返回内部值）与 `a_poisoned_wait_still_answers`（中毒 condvar 的 `wait` 仍返回 guard；用「先持锁再起通知线程」保证通知不丢、测试不挂死）。
2. **`fr-acp/src/config.rs`（138 行）与 `fr-sdk/src/config.rs`（102 行）都存在，但 `fr-tui` 的配置解析在 `plugin_shell.rs:1430` 的 `resolve_show_reasoning`**。三个入口的配置读取形状不统一；TUI 只有一个键（`show-reasoning`，PRD 19.2 item 52），故不算缺陷，但降低了三个入口的可比性。
3. **`fr-tui/src/ui.rs`（1155 行）的退化尺寸处理**在 `CLAUDE.md` 里被列为不变量（「退化尺寸不得 panic」），但没有找到针对 0×0 / 1×1 的显式测试名（`tests/scenarios.rs` 里搜 `degenerate`/`tiny` 无命中）。建议补一条。
4. **`fr-sdk/src/engine.rs:355-370` 的 `object_params`** 把数组/标量/null 全折成 `{}`（注释称「the dsh `objectParams` twin」）。dsh 的 `transport.ts` 对非对象 params 的处理是直接透传还是折叠，本轮未逐字核对到那一行；若 dsh 是透传则这是一处语义差。**标记为待核**而非缺陷。

## 撤回与自我纠错（两条）

1. **`fr-acp` 的 `on_event` 在 `?` 之后还在做 require**——不是缺陷。`on_event`（`server.rs:862-908`）全程只有 `serde_json::from_slice`、`lock`、`apply_status`/`note_error`/`on_session_event`/`touch` 五个动作，**零跨插件调用**。`touch()` 是 condvar 通知。三个入口都正确遵守了「`on_event` 外来回调只入队」的纪律（`fr-tui` 的 `on_event` 只有 `bus_tx.send`，`fr-sdk` 的 `on_event` 只有 notify worker 入队）。
2. **TUI 的 `show-reasoning` 配置被 facts 覆盖**（M03 曾记为 P1）——**经核对后该条成立，我最初想撤回它是错的**。我一度以为 `show_reasoning` 在 `setup` 里从 config 解析就安全，但完整的链路是：

   - `fr/src/assembly.rs:388-404` 的 `bake_entry_facts` 把入口行的 `config` **整体**替换成 facts 文档：

     ```rust
     let slot = plugins.iter_mut().find(|slot| ... == Some(entry_slot))?;
     slot["config"] = facts.clone();
     ```

     即 loader 交给 `fr-tui::setup` 的 config 字节是 **facts 文档**，不是 `fr.patch.yml` 里该行的 `config`。
   - `fr-tui/src/plugin_shell.rs:594-597` 的 `resolve_show_reasoning(Some(&value))` 解析这个 facts 文档，而 `:1430` 的实现按 `show-reasoning` 键查找——facts 文档里没有这个键（它只有 `app`/`model`/`entryConfig` 等）。
   - 于是 `show-reasoning: false` 的用户补丁永远不生效，`show_reasoning` 恒为默认 `true`。

   **这正是 M03 的 P1-5**（「入口行的声明 config 被 facts 文档整体替换」）在 TUI 侧的后果：TUI **确实**从 `setup` 的 config 读，但那个 config 已经不含用户声明。`assembly.rs:296` 的注释「headless and TUI ignore the key」说的是 `entryConfig` 子键（声明 config 在 facts 里的存放位置），而 TUI **没有**去读 `entryConfig`——`fr-acp`/`fr-sdk` 读了（各自 `Config::parse` 从 `entryConfig` 取）。所以正确的修法是 TUI 的 `setup` 从 `value.pointer("/entryConfig")` 读 `show-reasoning`，与 ACP/SDK 一致。

   **M03 的 P1-5 结论因此不变**，本条不再算撤回（本轮为一次自我纠错：最初的撤回判断是错的，已在覆盖声明中如实记录）。

   > **已修（Phase 10 P2-13；Phase 18 补装配链路回归钉测）**：`fr-tui` 的 `setup` 已改为从 facts 文档的 `entryConfig` 读 `show-reasoning`（`crates/fr-tui/src/plugin_shell.rs` 的 `setup` 分支），裸配置文档（无 `app` 键）仍按原样消费。Phase 18 补的钉测钉在**装配链**而非 TUI 分支上：`the_baked_facts_keep_the_declared_row_config_under_entry_config` 经生产 `entry_facts` 构造 facts，断言槽位 `config` 整体等于 facts、声明 config 落在 `entryConfig` 下、顶层键消失。变异：删 `entryConfig` 腿 → 红。

## P1-3（用户指出，已实现修复）TUI 的四条人机功效缺失

本轮首稿把 TUI 的渲染/补全/命令路由按「shadow-tui 保真度」跳过了逐行通读，**这是覆盖判断的错误**：缺陷恰恰全在那一面。用户指出的四条经复核实全部成立，且都已实现修复：

1. **`@` 无法模糊匹配文件**（原判「`CompletionKind::File` 分支存在所以没问题」是错的）。根因是 `complete.rs` 的 `MentionToken::looks_like_a_path` 用 `contains('/') || contains('.')` 做**形状**判定，而 `model.rs::current_completion_query` 用它做「是否打开菜单」的门：输入 `@sr` 时 `sr` 既无分隔符也无点，菜单直接不打开；只有 `@src/` 才开。修法：谓词改为「非空即开菜单」（`looks_like_a_path`），把形状判定拆成独立的 `has_path_shape` 供提交面的「静默臂」使用。补测 `test_every_typed_prefix_opens_the_file_menu` 覆盖 `@s`/`@sr`/`@src`/`@RE`/`@src/`/`@src/m`。
2. **`@` 引用在提交时从不被解析**（比补全更深的一层）。`submit_prompt` 原来只发 `[{type:"text"}]`，`@path` 只是字面文本。修法：新增 `user_content_blocks`，用同一份 `mentions_in` 语法把每个可解析的 mention 读成字节、经新增的 `attachments::METHOD_SAVE_FILE`（wire 号 7，转发到已有的 `fr-attachment::save_file_verbatim`）落成 `FileAttachmentRef`，作为 `{type:"file"}` 块随消息发出。不存在的路径静默不产生块（保持「散文里的 `@handle` 不报错」）。
3. **没有 `/clear`**（新起对话）。修法：`details.rs` 的本地命令层新增 `DetailsOutcome::Effect(LocalEffect)`，`/clear` 返回 `LocalEffect::Clear`；`settle_command_line` 的返回类型扩展为 `(CommandDisposition, Option<LocalEffect>)`，UI 循环据此调新增的 `clear_session`（create 新会话 + 重建 `Model` + 更新 `session_id`）。
4. **没有 `/exit`**。同一机制，返回 `LocalEffect::Exit(0)`，循环把 `exit_code` 置 0 并 break（走既有的 `tui/exit` 事件）。
5. **`/` 无法调 skill**。核实结果：pre-step 的 `SKILL_GESTURE`（`fr-tools-builtin/src/skill_tools.rs:554`）**已经**会识别 leading `/name` 并注入 skill body，所以缺的只是**目录**。修法：`skills` 服务面新增 `METHOD_LIST`（1501）列出 user-invocable skill；TUI 的 `/` 补全把 `LOCAL_COMMANDS` 与 skill 行合并排序；descriptor 的 inject 增 `skills`。
6. **`/export`（用户追加裁定：dsh 有则补齐）**。dsh 的 `/export` 是 **Web-only**：`session-log-export` 的 handler 只回一句「Session log download requested.」，真正的下载走 `connectionOf(ctx).fetch.register(...)` 注册的 HTTP 路由，由 `archive.ts`（616 行）用 fflate 流式产 ZIP（根日志 + `subagents/<id>/` + `media/` + `files/`）。fr 无 Web 入口，TUI 侧的等效形态是**写盘**：`LocalEffect::Export` → `export_session`，经 `session-persistence::METHOD_PERSISTED_COLD_READ`（1003）取 `{header, events}`，逐行序列化成 canonical JSONL（header 首行 + seq 序事件行 + 尾换行），写入 `<tmp>/<sessionId>.session.v4.jsonl`；文件名严格对位 dsh `sessionFormatLogFilename(4)`（`packages/session/session-format/src/filename.ts:14` → `session.v${generation}.jsonl`）。**不做 ZIP**：ZIP 服务于 HTTP 单文件下载与附件去重，本地写盘时文件名与既有内容寻址的 attachment 目录已承担区分；「连附件一起导出」应作独立切片复用 `fr-attachment::stored_file_path`，不塞进本命令。两条行为测试：`export_writes_the_header_then_one_line_per_event`（3 行、header 首行、事件保序、尾换行）与 `export_keeps_the_session_when_the_persistence_face_refuses`（拒绝时不留残片）。

**同时修正一处我自己写错的诊断**：初稿把 `complete.rs` 头注释「candidate universe (commands, skills, project files)」当成已实现证据，但 `CompletionKind` 只有 `Command`/`File` 两个变体，skill 从未接入。注释描述的是**意图**而非现状。

**验证**：`fr-tui`/`fr-wire`/`fr-attachment`/`fr-tools-builtin` 的 `clippy --all-targets -D warnings` 全绿；`cargo test` = 36 + 118 + 66 + 47 + 410 passed（`fr-tools-builtin` 带 `FR_DSH_SOURCE`）；`cargo build --workspace` EXIT=0；e2e `tui_entry`/`acp_entry`/`sdk_flow` 全绿。

## P1-4（已于 2026-11-18 修复）`/export` 写出的文件不是合法会话日志

**位置**：`crates/fr-tui/src/plugin_shell.rs` 的 `export_session`（本轮新增）

> **修复回执（2026-11-18，Phase 8n / commit `5931d9f`）**：按下方修法 (a) 落地——`session-persistence` 新增 `METHOD_PERSISTED_EXPORT_TEXT`(1010)，`crates/fr-session/src/persist/export.rs` 的 `serialize_session_log` 内部调 `header_line::to_header_line` 重建物理首行并逐事件序列化；导出前还经 `repair::open_turn_closers` 补齐中断 turn 的 closer，保证导出文本是平衡日志。TUI 侧 `export_session` 只取回 `{text}` 写盘，不再自行序列化 header。钉测：`export_writes_the_canonical_log_the_persistence_owner_renders` / `export_lands_under_the_sanitized_segment` / `export_keeps_the_session_when_the_persistence_face_refuses` / `export_path_segment_neutralizes_untrusted_ids`，加 `fr-session` 侧 `the_exported_text_reads_back_as_a_canonical_log` 等三条；合约场景「/export 写出的文件是后端可读回的合法会话日志」「/export 的目标文件名不随会话 id 逃出临时目录」均 pass。以下为原登记内容，保留作缺陷溯源。

我实现 `/export` 时把冷读回复里的 `header` 直接 `serde_json::to_string` 写出。但核对了写盘路径后确认这是错的：冷读回复的 `header` 是 **`SessionHeader` 结构体**（`crates/fr-session/src/persist/read.rs:61-63` 的 `ReadOutcome.meta: SessionHeader`），字段是 `id`/`createdAt`/`isSeeded`/`delegationDepth`（可缺省）等 camelCase **逻辑**字段；而磁盘上的物理 header 行必须由 `header_line::to_header_line`（`crates/fr-session/src/persist/header_line.rs:34-73`）重建，它额外做三件事：

1. 插入 `"type": "session"`——**缺它则读取端 `parse_header_record`（`:148`）直接拒绝**（`if object.get("type")… != Some("session") { … }`）；
2. 用常量 `SESSION_FORMAT_VERSION` 覆盖 `version`（而非透传 header 里的值）；
3. 把 `delegationDepth` 补成 `header.delegation_depth.unwrap_or(0)`——**缺它则非顶层的子会话丢失深度**。

dsh 的对应实现同样是显式重建而非透传（`packages/session-query/session-log-export/src/archive.ts:110-135` 的 `serializeSessionLog`，注释写明「deliberately mirrors the JSONL backend's `toHeaderLine`」，并同样有 `delegationDepth: header.delegationDepth ?? 0`）。

**后果**：`/export` 产出的文件**不是**该后端能读回的日志——首行缺 `type`，`fr-session` 自己的 `parse_header_record` 会判它损坏。文件本身是合法 JSONL，但语义上不是会话日志。

**修法**：TUI 不能依赖 `fr-session`（两个插件 rlib 会撞 `DOUGONG_PLUGIN_EXPORTS` 符号），所以有三条路可选：(a) 由 `session-persistence` 新增一个「导出为 canonical JSONL」选择子，内部调 `to_header_line` + 逐事件序列化，TUI 只拿到最终文本——**推荐**，因为规范化逻辑只有一份，且天然支持后续的子代理/附件扩展；(b) 让冷读回复的 `header` 直接返回已重建的物理行（改 `service_persisted_cold_read` 的输出形状，风险是其它消费者）；(c) TUI 侧复制一份重建规则（违反「一份真源」，不推荐）。

**登记时的状态（已过期）**：用户曾指示「先别急于实现，把相关问题都登记」。P1-4 已于 8n 落地（见上方修复回执）；P2-7（下面的登记）已于 Phase 14 落地，收口建议的四步全部执行。

## P2-7（本轮新发现，已于 2026-11-18 由 Phase 14 修复）`/export` 不导出子代理与附件，与 dsh 差距三处

> **修复回执（2026-11-18，Phase 14）**：四条缺口全部落地。
>
> 1. `attachments` 服务面新增 `METHOD_READ_FILE`(8)，接线 `LocalFileStore::read_file` 的带完整性校验读取（`crates/fr-wire/src/services.rs`、`crates/fr-attachment/src/plugin_shell.rs`）。
> 2. `/export` 由单文件改为目录布局 `<tmp>/fr-session-<净化 id>/`，四类条目逐条对齐 dsh。新增纯逻辑模块 `crates/fr-tui/src/export.rs` 承载路径派生与引用收集，`plugin_shell.rs` 的 `export_session` 只做编排。
> 3. 子代理血缘走 `subagents::METHOD_LIST_DESCENDANTS`(6) 枚举后逐个经 `PERSISTED_EXPORT_TEXT`(1010) 冷读，写 `subagents/<净化 id>/session.v4.jsonl`；diagnostic 行不是会话，不产生条目。
> 4. 图片/文件按事件载体（`user/message`、`tool/result`、`agent/inbox/spliced`、`compaction/summary`、`assistant/message` 的 settled `block-end`）收集并按 id 去重，经 `READ_IMAGE`(6)/`READ_FILE`(8) 读取，写 `media/<id>.<ext>` 与 `files/<prefix>/<digest>/<name>`。
>
> 任一条目不可读即整体失败并点名（缺条目归档比如实拒绝更危险）。路径净化两条规则（会话 id 段、文件叶名）各由纯函数承载并各自钉测；四个变异（去收集、去叶名清洗、错扩展名、去 `(digest, name)` 去重键）均验证会变红。
>
> 验证：TUI lifecycle 115/115 pass，builtin-tools lifecycle 432/432 pass，全量门 3103 passed / 0 failed / 0 warnings（`/tmp/fr-p2-7-check.log`）。以下为原登记内容，保留作缺陷溯源。

dsh 的 `/export` 产出 ZIP，内含四类条目（`archive.ts:341-400` 的 `sessionLogZipEntries`）：

| dsh 条目 | 内容 | fr 现状 |
| --- | --- | --- |
| `session.v4.jsonl` | 根会话日志 | **有**（P1-4 已修，header 现由 `to_header_line` 重建） |
| `subagents/<id>/session.v4.jsonl` | 每个子代理的日志，按血缘序 | **无** |
| `media/<attachmentId>.<ext>` | 被任意日志引用的图片，内容寻址去重 | **无** |
| `files/<prefix>/<digest>/<name>` | 被引用的普通文件 | **无** |

三处缺口的**现有能力盘点**（不是「做不了」，是「没串起来」）：

1. **子代理血缘**：`fr-subagent` 已有 `subagents::METHOD_LIST_DESCENDANTS`（wire 号 6，`crates/fr-subagent/src/runtime.rs:167-171`），实现走持久化 catalog 的 DFS（`manager.rs:1480-1500`，含 `visited` 去重与 `external` 叶子），返回 `Row::Child { id, label, status, parent?, depth? }`——**深度与父 id 都在**，足够按 dsh 的 `subagents/<id>/` 布局逐个冷读。`fr-tools-builtin` 另有 `session_query::trace_event`（`session_query.rs:644`）做血缘追踪，但那是**事件级**追踪，导出需要的是**会话级**枚举，`list_descendants` 才是对的那个面。
2. **图片读取**：`attachments::METHOD_READ_IMAGE`（wire 号 6）已存在，返回 `{ref, data: base64}`，`fr-attachment` 侧带完整性校验。dsh 的 `mediaEntryPath` 用 `mediaType` 选扩展名（png/jpg/webp/gif 四档）。
3. **文件读取**：**这是唯一真缺的能力**。`fr-attachment::LocalFileStore::read_file`（`crates/fr-attachment/src/local.rs:421-425`）与 `file_store::read_file_verbatim`（`:222`）都已实现且带 digest 校验，但 **`attachments` 服务面没有对应的选择子**——`fr-wire/src/services.rs` 的 attachments 模块只有 `describe`/`saveImage`/`imageLimits`/`imageHostPath`/`saveImages`/`readImage`/`saveFile`（本轮新增）七个，没有 `readFile`。补一个 `METHOD_READ_FILE: u32 = 8` 即可。

另需注意 dsh 的两条防注入规则（fr 若实现应照做）：`safeSessionIdSegment`（`archive.ts:302-306`，把 session id 的非 `[A-Za-z0-9_-]` 全换成 `_`，防 `../` 穿越到归档路径）与 `fileEntryPath` 的文件名清洗（`archive.ts:186-192`，替换 `[\\/\u0000-\u001f\u007f]`、把 `.`/`..`/空名改成 `file`）。fr 的 `file_leaf_name` 已有等价逻辑，但走的是附件存储路径而非导出路径，**导出侧仍需独立清洗**。

**收口建议（单一切片）**：P1-4 的 (a) 已落地（`session-persistence` 出 canonical JSONL，见上方修复回执），剩余顺序为：加 `attachments::METHOD_READ_FILE`、TUI 侧 `list_descendants` 的 DFS 导出、图片/文件收集（按 `attachmentId` 去重）。输出形态是**目录**（`<tmp>/fr-session-<id>/`）而非 ZIP：本地写盘不需要归档，且目录布局与 dsh 的 ZIP 内路径一一对应，便于人工核对。若要真正产出 ZIP，需引入压缩依赖并重新评估（fr 目前无压缩 crate 依赖，除了会话日志的 zstd）。

## 覆盖声明（如实）

- **全文通读**：`fr-acp` 的 `engine.rs`（全 958 行）、`codec.rs`、`config.rs`、`plugin_shell.rs` 的 `setup`/`serve_interaction` 面、`server.rs` 的 `handle_request` 全部 8 个方法臂 + `new_session`/`resume_session`/`close_session`/`list_sessions`/`prompt`/`approval_ask`/`on_event` + 游标编解码、`session.rs` 的 `prompt`/`settle`/`settle_cancelled`/`close`/`close_once`/`children_progressing`/`on_session_event`/`Watch` 全臂；`fr-sdk` 的 `engine.rs`（全 716 行）、`server.rs` 的 `handle_request` 全部 7 个方法 + `open_session`/`create_session`/`wait`/`shutdown`/`perform_shutdown`、`session.rs` 的 `Mirror`/`Failure`/`mark_closing`、`notify.rs` 的 worker 面、`codec.rs`、`config.rs`；`fr-tui` 的 `plugin_shell.rs` 的 `setup`/`call`/`on_event`/`teardown`/`parse_args`/`run_ui`/`ui_loop` 骨架/`create_session`/`adopt_session`/`UiCore` 的 `apply_*` 全臂/`serve_interaction`/`decode_event`/`resolve_show_reasoning`、`model.rs` 的 `apply_event`/`apply_frames`/`apply_status`、`details.rs`、`diagnostics.rs`、`keys.rs` 的路由优先级。
- **按风险聚焦、未逐行**：`fr-acp/src/model_control.rs`（721 行，读了 `options`/`set`/`snapshot` 与 provider/model 校验，未逐行读 catalog 分页）；`fr-acp/src/content.rs`（624 行，读了 `admit_prompt` 的图片臂，未逐行读 block 转换全表）；`fr-acp/src/updates.rs`（126 行）、`mcp.rs`（388 行，读了声明校验与挂载行翻译）；`fr-sdk/src/content.rs`（203 行）；`fr-tui/src/ui.rs`（1155 行，读了 band-stack 布局与审批/提问覆盖层，未逐行读全部 widget）；`fr-tui/src/render/markdown.rs`（1448 行）与 `render/diff.rs`（302 行）——只抽读，属 shadow-tui 保真度而非协议面；`backfill.rs`（1482 行，读了时间线重放骨架与 resume 预检）；`complete.rs`（734 行）；`env/`（758 行，读了 lifecycle/keyboard/signal 三块的接口）。合计未逐行约 6 900 行，占三 crate 的 28%。
- **探针**：**无**。本轮结论全部来自源码与 dsh 对照；P1-1 与 P1-2 的后果链是推理（前者有 `decode_event` 缺 `sessionId` 与 `apply_frames` 无过滤两处硬证据，后者有 `rx.recv()` 无超时与 `ask_tx` 无界两处硬证据）。**未在真机上跑过 TUI 的子代理并发流与审批悬挂**，已在条目内标注为「推理链路」。
- **生产树未改**：`git status --porcelain crates/` 为空；本轮未创建任何临时文件。
- **验证回执**：`cargo build -p fr-acp -p fr-sdk -p fr-tui` EXIT=0；`cargo clippy -p fr-acp -p fr-sdk -p fr-tui --all-targets -- -D warnings` EXIT=0（零警告）；`cargo test -p fr-acp -p fr-sdk -p fr-tui` EXIT=0，59 + 47 + 113 + 66 = **285 passed / 0 failed**（日志 `/tmp/fr-review/m12/entries_tests.log`）。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

4 条未修项全部处置完毕（Phase 0 盘点前已有 6 条修完、7 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P1-2 tui-interaction 端点 rx.recv() 无超时无取消，审批/提问可永久悬挂 | 已修（Phase 3） | `a_stopped_ui_answers_the_approval_delegate_within_a_bounded_time`、`an_elapsed_wait_budget_answers_the_fail_closed_delegate` |
| P2-5 ACP session/list 对每个持久化 header 各发一次 agent::METHOD_LIVE | 已修（Phase 18） | `list_sessions_asks_liveness_once_for_the_whole_page`、`a_refused_liveness_batch_falls_back_to_the_single_probe` |
| P3-1 fr-acp/src/sync.rs 与 fr-sdk/src/sync.rs 逐字重复 | 已修（Phase 18） | `a_poisoned_lock_still_answers`、`a_poisoned_wait_still_answers` |
| 撤回-2 TUI 的 show-reasoning 配置被 bake_entry_facts 覆盖（文档自述该条成立） | 已修（Phase 18） | `the_baked_facts_keep_the_declared_row_config_under_entry_config` |

<!-- review-status:end -->
