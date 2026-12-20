# fr-timeout（crates/fr-timeout/）

共享超时原语：融合的 deadline 信号、一次性 deadline、可重臂 idle watchdog（dsh `util/timeout` 阻塞面移植）。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件）。
- 职责边界：本库只**通知**超时；停止工作、翻译超时原因的机制归各能力自己所有。

## 关键文件

- `src/lib.rs` — `TimeoutReason`、deadline 信号融合、`timeout_of` 分类与 watchdog；M3-3 新增 `WaitToken`/`WaitOutcome`/`wait_until`/`wait_for`（Condvar 可取消等待，信号/取消即时唤醒，超时 TimedOut）。

## 数据流与状态机

- 能力发起一次待决操作 → 按预算建立 deadline 信号；有进展信号时重置 rearmable watchdog。
- 超时触发 → 产出首个 abort 原因（first-abort-wins）→ 调用方把 `TimeoutReason {code, timeout_ms}` 翻译为公开结果。
- timer 仅在存在未完成 demand 时存在；drop 即清理，不需要单独 dispose 面。

## 失败路径与不变量

- `abort_with` 先持锁写入原因、再发布 `aborted`：旧顺序（CAS 后锁）产生 `is_aborted()==true && reason()==None` 的可观测窗口。该窗口从外部不可断言（观察都在调用返回后），属结构性修复；测试钉可观察契约（first-wins 与一致性）。

- 计时上限 `2^31-1` ms（Node 不钳制的最大值），`<= 0` 为“不设 timer”哨兵。
- 本库绝不主动中止工作、绝不直接杀进程；只发信号。
- 首个 abort 原因拥有 reason 所有权，后续 abort 不得覆盖。

## 测试与合约

- `cargo test -p fr-timeout`。
- 主合约：`task-req-fr-llm-provider.spec.md`（LLM 超时面）；其它能力（shell/jobs）复用同一原语。
