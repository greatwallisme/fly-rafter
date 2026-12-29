# fr-llm-retry（crates/fr-llm-retry/）

provider 路由的重试执行器插件：挂在循环的 `agent/request-finish` waterfall 上，判定重试并把决定落盘。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：无（descriptor 声明空表）。
- inject：`session-persistence`。
- listen：`agent/request-finish`。

## 关键文件

- `src/core.rs` — 纯重试判定核心（validateConfig、策略/状态键、投影 fold、延迟计算）。
- `src/plugin_shell.rs` — dylib 壳：descriptor、激活期事件类型声明、CPS waterfall 监听器（立即裁决，绝不 sleep）。
- `src/persist.rs` — outbound require seam + session-persistence 客户端。
- `src/wire.rs` — 单点 wire 词汇（agent-loop 消费本 crate 的 rlib，不复制值）。
- `src/export.rs` — 导出表隔离。

## 数据流与状态机

- `agent/request-finish` 到达 → 监听器先检查 `reason.kind`（仅 `error`/`aborted` 处理，其余 `next()`）→ 立即判定 → 先 append `llm/retry`（durable，即使等待被取消也保留）→ 回 `{kind:"retry", delayMs, retryId, retry}`。
- loop 线程按 delay 做可取消等待；等待完成后 append `llm/retry-started`。
- 重试状态表按 `(session, turn, step, provider, policyKey)` 键；首次见到会话时冷读日志重建（事件数据携带全部 fold 输入）。

## 失败路径与不变量

- 监听器 foreign entry 内绝不 sleep；取消必须即时生效。
- 取消的等待不得产生 `llm/retry-started`；`llm/retry` 仍保留（与 dsh 字节一致）。
- 冷读重建必须在每次重启后给出与 dsh fold 相同的状态。
- 不重试的门：policy 缺失、code 不可重试、重试次数耗尽（`policy_key` 是 total 函数，无解析失败臂）。

## 测试与合约

- `cargo test -p fr-llm-retry`。
- e2e：`cargo test -p fr --test headless_run`（流错误重试路径）。
- 主合约：`task-req-fr-agent-loop-agent.spec.md`（REQ-FR-AGENT-LOOP）。
