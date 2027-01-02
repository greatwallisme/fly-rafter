# fr-agent-loop（crates/fr-agent-loop/）

agent 主循环插件：每会话一个 loop driver（独占 OS 线程）驱动 turn/step、inbox 与流结算。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`agent`（create/resume/send/steer/inject/followup/cancel/status/… 方法面）。
- inject：`llm`, `tools`, `system-prompt`, `session-persistence`, `session-projections`, `session-folds`, `skills`, `agentPresets`。
- listen：`llm/chunk-ready`, `tools/settled`, `workspace/session-activity`, `workspace/session-stop`（turn family archive admission：运行中报告 `{kind:'turn'}`，stop 以 user cause 取消并丢弃 inbox）。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳入口/公共 re-export：持 ABI v3 outbound vtable；agent 服务入口 quick-enqueue-then-wake；on_event 快路径只置位唤醒。子模块：`plugin_shell/mailbox.rs`（SessionMailbox/SessionMap/命令与路由事实；`effective_options` 为请求选集的唯一读取面）、`plugin_shell/state.rs`（请求 DTO 与 ShellState/Shared）、`plugin_shell/dispatch.rs`（方法表与 inbox 变更）、`plugin_shell/lifecycle.rs`（session create/resume/attach/dispose 与 realm 生命周期）、`plugin_shell/activation.rs`（descriptor/setup/call/on_event/teardown/shutdown）、`plugin_shell/archive_admission.rs`（workspace archive 事件与 waterfall 前置）、`plugin_shell/export.rs`、`plugin_shell/tests.rs`、`plugin_shell/archive_tests.rs`。
- `src/driver.rs` — 入口/公共 re-export；`LoopDriver` 单会话 turn/step 控制流（dsh `ReactLoopAgent` 移植），直接持有 `io`/`journal`/`state`/`seams` 四组状态并负责编排（字段私有）；每步 preStep 在组装前捕获 `ToolStep`（`tools` 服务 `capture-step`），调用携带 `tool_step`，步结束释放。直接子模块：`driver/types.rs`（配置、seam 接口、`EventSink` 窄事件缝与结果类型）、`driver/state.rs`（`SessionIo`/`Journal`/`TurnState`/`Seams`，字段全部私有、只经本模块方法访问，`check-size.py` 以 `loop_engine_state_pub_fields=0` 钉住）、`driver/{step,request,stream,turn,tools}.rs`（步骤、请求装配、流结算、turn 循环与工具调度；`request.rs::request_seed` 是请求 seed 的纯函数——生效路由（`model_selection::effective_route`）叠加在 logged header 基线上，`step.rs::pre_step` 每步快照 `effective_options` 进 `TurnState::assembled_options` 并经 `route_change_notice` 在批尾追加路由切换 notice）、`driver/tool_dispatch.rs`（`ToolGroup` 窄上下文上的工具组规划/并行/结算）、`driver/retry.rs`（`RetryFlow` 重试裁决）、`driver/instruction_flow.rs`（`InstructionFlow` 指令折叠/角色判定）、`driver/turn_boundary.rs`（turn/step 边界纯 helper）、`driver/test_support.rs` + `driver/tests_{loop,instructions,dispatch_retry,request_seed}.rs`（测试）。所有权边界：`LoopDriver` 定义在 `driver` 父模块，字段私有；`impl LoopDriver` 只允许存在于 `driver.rs` 与上述 6 个直接子模块；其他 driver 子模块只接收自身定义的窄上下文，不得直接访问 driver 状态。
- `src/model_selection.rs` — 模型选择：`modelSelection` durable 投影 fold（dsh model-selection-projection.ts）、运行期路由事实（`route_of`/`selection_route`/`logged_route`/`same_route`/`route_label`/`effective_route`/`route_change_notice`）与切换 notice 构造 `switch_notice`（dsh core/agent model-selection.ts 的 `modelSwitchNotice`，source kind `model-selection`）。
- `src/inbox.rs` / `src/loop_inbox.rs` — durable inbox fold 与 JS-splice 归一化 planner；每次变更经 `agent/inbox/spliced` 落日志。
- `src/phase.rs` — 三相位：`idle` / `maintenance`（结构化任务占用循环，新 step 拒绝）/ `running`。
- `src/assistant_stream.rs` — 单次模型 attempt 的紧凑 durable stream 与有序增量。
- `src/turn_boundary.rs` / `src/runtime_context.rs` — turn/step 边界与 runtime-context 投影状态；`system_updates` 把 `systemSections` 已提交状态与本次 assembly 的 `RenderedSection` 比较，产出 `system/message` 写入（append delta / compaction 后 rebuild）。
- `src/fold_endpoint.rs` — 激活级投影 fold 端点（turnBoundary/inbox/modelSelection/systemSections）；`systemSections` 委托 `fr_system_prompt::admission::apply`。
- `src/outbound.rs` — 类型化 outbound 层；每个 loop 线程持有自己的副本。
- `src/session_client.rs` / `src/tools_client.rs` / `src/llm_client.rs` / `src/prompt_client.rs` / `src/skill_client.rs` — 消费侧服务客户端。
- `src/realm_parent.rs` — 子 realm 父激活角色与自工件路径发现（18e fiber_realm）。

## 数据流与状态机

- 会话变更入口（send/steer/inject/followup/cancel/inbox-prepend）入队+唤醒；describe/status/set-options/maintenance 只读面同步应答；create/resume/live 走 `dispatch_lifecycle`。`agent#inbox-prepend`（方法 28）把消息 prepend 到 next-step 队首（durable `agent/inbox/spliced`，dsh `agent.inbox.prepend`）：`wakeup:true` 时在空闲相位启动 turn（fr 异步恢复扩展，默认 false），已在任一队列 pending 的重复 id 跳过，且必须在 `session_method_entry` 路由表中登记以便 child realm 本地路由。
- 活选路由（2026-12-27）：`SET_OPTIONS`/followup selection 写入 mailbox（`declared`/turn pin）；`apply_selection` 按 dsh pick 规则：声明路由半边替换、缺省路由半边保留，**effort 严格等于 pick 所声明的——不带 effort 的 pick 即 provider 默认，旧 effort 不随任何 pick 存活（同路由重选、ACP provider-default 同口径）**，空串路由半边在 `set_options` 边界按字段名拒绝；`resume_session_driver` 支持 `preopened:true`（调用方已通过 session-persistence 预开会话并在发布前完成 setup，本臂跳过 `session-resume`、只读 header 并挂接 driver）；命名路由但不带 effort 的 resume 沿用 logged header 对该路由的显式 effort（adapter 默认不算；dsh resume 的 options 不是 pick，`selection.current = picked ?? loggedHeader.config` 连 effort 一起续上）；带 `selectionRecorded` 的 resume（会话记录的 modelSelection 权威值，dsh `AgentModel.current()`）不回落 logged effort：缺省 effort 即 provider 默认；`SessionMailbox::effective_options` 是唯一的「pin 优先、否则 declared」读取面；`pre_step` 每步快照进 `TurnState::assembled_options`（dsh `selection.assembled`），本步全部 attempt 的 `request_seed` 复用——请求路由统一经 `model_selection::effective_route`（声明半边优先、未声明半边回落 logged header，dsh `selection.current = picked ?? loggedHeader.config`）：首请求取生效路由（resume 未声明的半边回落 logged header，不带路由的 resume 从首请求起继续 logged 路由与 effort）与 effort（选集 effort ?? 同路由 logged 显式 effort，dsh `persistedReasoningEffort`；`selectionRecorded` 权威选集只取选集 effort）/maxTokens，后续请求以 `requestProposal(logged header)` 为基线叠加生效路由，effort 三分：有选集（SET_OPTIONS/pin/带路由的 resume）= pick 所声明的；无选集 = logged header 的选集（路由+显式 effort）（dsh `installModelSelection` 的 `agent/request` override 内联于此，fr 无插件监听 `agent/request`）。切换因此到达下一请求并以 `request/header change` 落盘；旧 pick 的 effort 不随任何 pick 存活，未声明/半声明选集保留 logged 路由与其显式 effort。生效路由与最近 `request/header` 不同时（同一 `route_change_notice` 纯判定，半声明切换同样通知），已接纳批次尾追加 `[model changed: …]` notice（user 角色、source `model-selection`，durable `user/message`，不计入 prompt 历史/user-admitted；空批次不加）。`ensure_persisted_header` 在缓存快照被失败步骤 `take` 后未还时（`TurnState::persisted_header_missing`）重读会话，而不是让后续每个 turn 都死在「logged header 缺席」误报上。
- LLM 流：provider 写入 per-generation 缓冲 → `llm/chunk-ready {session_id, generation_id}` 通知置位 → loop 线程批量拉取。
- 工具结算：`tools/settled {token}` 无会话路由，唤醒广播到全部 mailbox；loop 线程从权威队列拉事实。
- 唤醒是单 bit 的 pending 标记，不是事实缓存：乱序、重复、丢失均无害（事实从源拉取）。
- turn 收尾经 `turnBoundaryProjection` 记录顺序；inbox 变更先落盘再 fold。

## 失败路径与不变量

- on_event 快路径禁止 `require`/阻塞；违反会破坏外来回调线程纪律。
- maintenance 相位拒绝新 step；cancel 在 `!keep_inbox` 时先 durable clear inbox 再 arm latch；latch 本身在内存（不持久化）。
- teardown 前必须 join 全部插件自有线程（teardown 后 vtable 调用是未定义行为）。
- parent dispose 不得在激活锁内 join `realm_retire`：dispose 起插件自有 retire 线程（无锁）后立即返回，teardown join 跟踪句柄。子驱动在锁内 require `system-prompt`（其 provider 再 require `subagents`）时，锁内 join 与 subagent dispose 的 `subagents` 锁形成不可见等待环（`fr-agent-loop:retire` 回归测钉非阻塞返回）。
- `skills` 为静态 inject（子 realm 驱动直接消费）；`agent` 能力经 D31 grant 反向授予 builtin-tools/working-directory/approval；投影 fold/view 端点注册到纯激活 `fr-session-folds`（不指向 `agent`，避免 relay 持锁折叠等待生命周期锁跨线程 join）。
- agent 事件经 `emit` 发布，模型历史只含已提交内容。
- 读/结算面全部可失败（2026-11-17 doc/review M08 P1-3）：`SessionReads` 七方法与 `ToolsFace::settled`/`finish` 返回 `Result`，driver 把错误映射为 `DriverError` 走 step/turn 错误臂（`agent/error` + `turn/end { reason: error }`）——服务瞬时不可用只结束一个 turn，会话与 driver 线程存活；禁止把这类失败翻成 panic（会永久杀死该会话）。

## 测试与合约

- `cargo test -p fr-agent-loop`（driver/inbox/phase/投影单测）。
- e2e 经 `crates/fr/tests`（headless_run / sdk_flow / acp_flow 等真实装配链）。
- 主合约：`task-req-fr-agent-loop-agent.spec.md`（REQ-FR-AGENT-LOOP）。
