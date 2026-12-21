# fr-token-meter（crates/fr-token-meter/）

replay 感知的 token 计量插件：请求压力与 surface 压力单一计量服务。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`token-meter`。
- inject：`session-persistence`, `session-projections`, `llm`。
- listen：无。
- 三个投影单元在激活期注册：`tokenUsage`（v2）、`contextPressure`（v5）、`contextBreakdown`（v6）；fold 端点经运行时 grant 授权（Q110′A′）。

## 关键文件

- `src/meter.rs` — replay owner：单一 estimator + 每会话隔离 fold。
- `src/estimate.rs` — 固定密度启发式（UTF-16 code unit 计长）。
- `src/route_pricing.rs` — 按路由模型请求图片/文件表示计价。
- `src/surface_fold.rs` — 保留节点的位置计价。
- `src/usage_projection.rs` / `src/surface_projection.rs` / `src/breakdown_projection.rs` — 三个投影单元的纯 fold。
- `src/turn_usage.rs` — 一个完整 turn 的 attempt 生命周期精确记账。
- `src/types.rs` / `src/projection.rs` — 公开计量词汇与 client-safe 投影。
- `src/plugin_shell.rs` — dylib 壳与 grant 注册。

## 数据流与状态机

- `measure`：从 durable tail 重放该会话 → 更新 fold → 返回 `TokenMeasurement`（compaction 触发/选择/收缩门消费）。
- `estimate-message`：纯 estimator 实例面。
- 投影：每个已提交 assistant 事件更新 tokenUsage/contextPressure；surface 变更更新 contextBreakdown。
- 已测会话不靠事件监听同步：每次 measure 先追平 durable tail，答案与 dsh 字节一致。
- `file_text` 解析结果按 `FileAttachmentRef` 在激活期内缓存（有界 LRU，`FILE_TEXT_CACHE_CAPACITY=256`；失败与 `llm` 答复的 no-path 降级文本不缓存），同一已解析引用只走一次 `llm#METHOD_FILE_REQUEST_TEXT`，后续 measure 不再重入 LLM/fs 解析链。

## 失败路径与不变量

- 不得从缺失的 attempt 生命周期推断用量：任一边界缺失/usage 不完整即不产出精确记账。
- LRU 逐出只导致下次从头重放，答案不变。
- dsh 的 soft `llm` 依赖改为硬 inject；但每次 `llm` require 失败仍回落到固定启发式（降级路径仍存在）。
- meter 服务与纯 fold 共用固定启发式；route pricing 会有意替换图片/文件价格，允许与其不同。

## 测试与合约

- `cargo test -p fr-token-meter`。
- 主合约：`task-req-fr-session-v4.spec.md` / `task-req-fr-compaction-requirement.spec.md`。
