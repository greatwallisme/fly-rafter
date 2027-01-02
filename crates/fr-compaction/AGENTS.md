# fr-compaction（crates/fr-compaction/）

上下文压缩插件：压缩服务词汇、checkpoint 消息源、工具配对平衡与 compaction-basic 配置解析。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`compaction`, `spill-store`。
- inject：`llm`, `token-meter`, `session-persistence`, `agent`, `tools`。
- listen：`agent/pre-step`, `agent/request-finish`, `agent/status`, `session/event-assistant`。

## 关键文件

- `src/engine.rs` — replay 感知的压缩管线：两个自动触发都为最新 durable routed request envelope 定价。
- `src/region.rs` — surface 保留选择与共享的日志记录压缩事务。
- `src/session_view.rs` — wire 支撑的会话视图（每次 open 全量读一次）。
- `src/summarizer.rs` / `src/llm_face.rs` — 一次性摘要调用与 durable checkpoint framing。
- `src/tool_pairing.rs` — 工具配对平衡：安全切点按当前 surface 顺序推导，不按 step 标记。
- `src/pruner.rs` — 确定性 tool-result 剪枝（head/middle/tail，shadow 定价替换）。
- `src/image_offload.rs` — provider 驱动的图片离线恢复。
- `src/spill*.rs` — spill seam、本地后端、启动清理与预算策略。
- `src/checkpoint.rs` / `src/brand.rs` / `src/types.rs` / `src/config.rs` — checkpoint 源、事务身份、词汇与配置。`compaction/summary` 带可选 `omittedSeqs`/`toolResultLimits`（dsh `2026-12-13-compaction-summary-request-omissions`），由摘要适配省略循环按需写入。
- `src/recent_messages.rs` — checkpoint 内 `<recent-messages>` 引用（dsh `recent-messages.ts` 1:1）。
- `src/prompts.rs` — 生成的压缩提示词（0.2.1 抽取面，禁止手改）；`src/prompts_v4.rs` 是 0.4.0-rc.1 的压缩提示词常量（Phase 12 从 0.4.0 锚点再生成 `prompts.rs` 后并入）。
- `src/plugin_shell.rs` — dylib 壳入口/公共 re-export：compact-now、两个 spill 回调端点、四个自动监听器、summary-error relay；`agent/pre-step` 监听器在模型切换时对目标上下文做 `requireBelowThreshold` 压力压缩，失败以 `MODEL_SWITCH_COMPACTION_FAILED` 拒绝。子模块：`plugin_shell/host_link.rs`（vtable 包装）、`plugin_shell/state.rs`（ShellState/Relay/镜像与视图）、`plugin_shell/maintenance.rs`（WindowGuard/begin-poll-end 与手动压缩）、`plugin_shell/spill.rs`（spill 端点/策略/通知）、`plugin_shell/event_service.rs`（on_event/on_next 与自动压缩监听臂/摘要恢复钩）、`plugin_shell/activation.rs`（setup/call/dispatch/teardown/接线）、`plugin_shell/tests.rs`。

## 数据流与状态机

- 自动触发（pre-step / request-finish）：给最新请求 envelope 定价 → 决定是否压缩 → 选区 → 摘要 → 记录 compaction 事务与 shadow 事件；模型切换在 pre-step 按目标路由检查压力，失败以 `MODEL_SWITCH_COMPACTION_FAILED` 拒绝。
- compact-now（`/compact`）：在调用者 frame 内、经 agent 服务的 maintenance 窗口（BEGIN/POLL/END）执行；禁止在 job 回调内重入 require（`STATUS_REENTRANCY`）。
- summary-error 恢复：经插件自有 relay 线程 dispatch `compaction/summary-error`，等待方阻塞在 relay 回包上。
- 两个 spill 端点（post-execute / dispatch-log）是**独立注册的 tools 监听器**，各自占一条 continue-token 序列；`pending_spill` 的键因此必须是 `(SpillArm, token)` 而非裸 token，否则两臂同 token 在飞时 exit 腿会取到对方的会话事实。
- spill 图片访问经 `llm#METHOD_FS_BACKEND` 取执行世界位（读取失败按远地 no-path 失败关闭并告警），用 `fr-llm` 的纯本地映射/远地 no-path，不 require `fr-tools-builtin` 的 `fs` 面。

## 失败路径与不变量

- 压缩改变 surface 位置：安全切点必须从当前 surface 顺序推导。
- `auto` 配置门在 handler 内查询（内核无条件投递声明事件）。
- 提示词常量只由脚本抽取；drift 由 extractor `--check` 捕获。
- teardown 前 join relay 与 startup sweep 两个插件自有线程。
- 失败压缩至多一次 close；close 失败故意留下未匹配的 `compaction/start` 作为可检测残留。手动压缩错误按分类返回。
- 每个 spill enter 腿都必须有配对的 exit 腿取走其 `(arm, token)` 记录；两侧都不可跨臂复用。

## 测试与合约

- `cargo test -p fr-compaction`（engine/region/tool_pairing/pruner/spill 等单测）。
- 集成：`cargo test -p fr-compaction` 的 `residue` / `wire_shapes`。
- 主合约：`task-req-fr-compaction-requirement.spec.md`（REQ-FR-COMPACTION）。
