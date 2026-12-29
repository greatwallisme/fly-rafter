# fr-session-folds（crates/fr-session-folds/）

纯投影 fold/view 端点激活（zero-outbound）：`session-projections` relay 在持锁态调用投影单元端点；把这些纯端点从有状态的 `agent`/`subagents` 激活移到本激活，避免 fold 等待生命周期持锁（子 realm teardown 的线程 join —— dougong 等待图看不见 join，环会挂死而非返回 `reentrancy_cycle`）。

## 形态与契约

- 形态：cdylib 插件（ABI v10；`crate-type = ["cdylib", "rlib"]`，`default = ["plugin-export"]`）。
- provide：`session-folds`（方法 0 describe；1-6 agent 的 turnBoundary/inbox/modelSelection/systemSections fold + view；10-13 / 20-23 subagent 的四个投影 fold + view）。
- inject：`session-projections`（仅为 setup 期 grant 的目标先提交；服务处理器只做纯 JSON 计算，不 require 任何服务、不等待锁）。listen：空。
- setup 向 `session-projections` 发放 D31 grant（relay 调用本服务的权限）。

## 关键文件

- `src/plugin_shell.rs` — descriptor/setup（grant）/call 分派（委托 `fr-agent-loop::fold_endpoint` 与 `fr-subagent::projection_endpoint::serve_projection_endpoint`）/teardown。
- `build.rs` — release 链接 `--allow-multiple-definition`（依赖的插件 rlib 也携带 `DOUGONG_PLUGIN_EXPORTS`，本地表优先）。
- `src/tests.rs` — descriptor、服务身份、agent/subagent fold/view 与未知方法拒绝测试。

## 失败路径与不变量

- 未知方法/坏 payload fail-loud（`STATUS_FAILED` + `{"error": ...}`）；handler 无 outbound、无阻塞，激活锁不会跨等待持有。
- 注册方（fr-agent-loop/fr-subagent）的投影注册行指向本服务的常量，不指向自身有状态服务。
- 极简依赖边：descriptor `inject: ["session-projections"]`（grant 目标先提交）/ `listen: {}`；运行期 handler 零 outbound。

## 测试与合约

- `cargo test -p fr-session-folds`。
