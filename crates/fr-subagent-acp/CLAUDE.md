# fr-subagent-acp（crates/fr-subagent-acp/）

ACP 委托桥：进程外 subagent provider，spawn 外部 ACP agent over stdio，驱动一轮 prompt 到结算并返回收尾文本。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`subagent-acp`。
- inject：`subagents`, `subprocess`。
- listen：无。
- ACP wire 词汇复用 `fr_wire::acp`；子进程传输走 `subprocess` 服务（流式 stdin、slice-wait 读）。

## 关键文件

- `src/engine.rs` — ACP 客户端引擎：initialize → session/new → session/prompt；按策略应答权限请求；收集已提交 assistant 文本。
- `src/child.rs` — 子进程传输：生产走 subprocess wire，测试用脚本化 double。
- `src/config.rs` — 桥配置（kebab-case）：如何 spawn/驱动外部 agent。
- `src/plugin_shell.rs` — dylib 壳：激活期向 `subagents` 注册 provider、`subagent-acp` 面（start/stop）、teardown 收割全部子进程。
- `src/wire.rs` — 桥 wire 词汇与选择子。

## 数据流与状态机

- 父请求 start → 按配置 spawn 子进程 → initialize → session/new → session/prompt → 收到 stop → 取收尾文本 → stop 面回收。
- 权限：外部 agent 的 permission 请求由桥按配置策略应答；无策略时按 fail-closed。

## 失败路径与不变量

- 处置阶梯：stdin EOF → 宽限窗 → 受管范围终止；三级按序，不得跳级。
- teardown 必须收割每个子进程（copied vtable 死亡前）。
- 外部 agent 的 ACP 帧必须逐字遵循 v1；不得自定义扩展。

## 测试与合约

- `cargo test -p fr-subagent-acp`。
- e2e：`cargo test -p fr --test acp_delegate`。
- 主合约：`task-req-fr-subagent-requirement.spec.md`（REQ-FR-SUBAGENT）。
