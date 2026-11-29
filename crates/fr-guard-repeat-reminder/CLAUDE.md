# fr-guard-repeat-reminder（crates/fr-guard-repeat-reminder/）

建议式重复调用守卫：按 agent 统计连续相同调用，post-execute 时叠加 gentle-then-detailed 提醒。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`guard-repeat-reminder`。
- inject：`tools`。
- listen：`agent/user-admitted`。
- 以运行时 grant 加入 `tools` 的 post-execute 阶段（D31 + Q101′A）。

## 关键文件

- `src/lib.rs` — 连续相同调用计数（含被拒绝的调用）、委托后折入提醒、用户插话重置链。
- `src/plugin_shell.rs` — dylib 壳：grant `tools`、注册两腿端点、订阅 `agent/user-admitted` 重置通知（Q102′A）。

## 数据流与状态机

- enter 腿：`PostEnter` 已携带 dispatch 结果；在下游决定（`next`）前计数（denied 也算）。
- 委托：后续监听器仍可作决定。
- exit 腿：把提醒折到下游决定上（不改变决定本身）。
- 用户插话 `agent/user-admitted` → 重置该 agent 的连续链。

## 失败路径与不变量

- `setup` 读 loader 行配置（`null` 才回落 dsh 烘焙常量）；行值非法则拒绝激活，不静默回落。
- 配置键用 schema 声明的 kebab `arguments-preview-chars`（camelCase `argumentsPreviewChars` 仅作回退），符合 PRD 19.2 item 3。

- 守卫只建议、绝不否决或改写调用。
- 被拒绝的调用继续计数（模型反复撞拒绝正是要打断的循环）。
- 提醒文案分两级（gentle → detailed），不得跳级。
- 重置只由用户插话触发，不得由模型输出触发。

## 测试与合约

- `cargo test -p fr-guard-repeat-reminder`。
- 主合约：`task-req-fr-tools-requirement.spec.md`（REQ-FR-TOOLS）。
