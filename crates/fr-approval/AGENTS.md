# fr-approval（crates/fr-approval/）

审批能力 seam：会话策略、asked/decided 审计对与 fail-closed answerer 链。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`approval`。
- inject：`system-prompt`, `session-persistence`, `tools`。
- listen：无。
- 激活期：声明三个 durable 审计事件、向 `system-prompt` 注册 `approval:policy` 运行时上下文端点（order `APPROVAL_POLICY`）、把请求端点装为 `tools` 的 ask seam（Q109-A）；两处回调权均走运行时 grant（D31）。

## 关键文件

- `src/lib.rs` — 策略 fold、审计协议、answerer 链（会话日志 / agent inject / Answerer seam）。
- `src/service.rs` — `approval` 服务方法面。
- `src/plugin_shell.rs` — dylib 壳与运行时 grant/默认策略烘焙。

## 数据流与状态机

- 工具 ask → approval 请求端点 → 先按会话策略判定（`never` 在 dispatch 前确定性拒绝）→ 需要交互时按注册顺序询问 answerer。
- 决策与结果成对落日志：`approval/asked` + `approval/decided`，位于需要该决策的 open turn 内。
- 策略切换通知进入 agent 下一 step 的 inject 队列。

## 失败路径与不变量

- answerer 缺席或异常 → `'unavailable'`（fail-closed）；唯一授予值 `'allowed-once'`，无持久 allow-list。
- 无 answerer 时 ask 解析 `'unavailable'`；TUI/ACP 入口注册交互 answerer（headless 原生组合不装）。
- answerer 按注册顺序 dispatch（Q108′A），不得并行竞答。
- 默认策略来自激活行 `policy`（dsh `static Config`）；键缺席时才回落 `FR_PERMISSION_MODE` 的 bundle 表达式烘焙，未打补丁的行与旧行为一致。

## 测试与合约

- `cargo test -p fr-approval`。
- e2e：`cargo test -p fr --test tui_smoke`（审批交互）；`headless_run` 不覆盖 ask 路径。
- 主合约：`task-req-fr-approval-requirement.spec.md`（REQ-FR-APPROVAL）。

- `ApprovalAsk`（fr 扩展）携带可选工具执行 `token`；`METHOD_REQUEST` 从请求 payload 读取（非扇入字段，仅 Some 时追加到 answerer 端点 payload），供 SDK `fr-sdk-answerer` 轮询 `tools#abort-state` 实现 per-tool abort 取消；审计事件不写 token。
