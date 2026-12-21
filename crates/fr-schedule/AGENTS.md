# fr-schedule（crates/fr-schedule/）

schedule 服务（附录 v3 §8.5/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：schedule。
- inject：`storage-domain`, `agent`, `session-persistence`, `builtin-tools`（`builtin-tools` 仅作 D31 grant target：激活期 grant 给已提交的 `builtin-tools` 面调用 `schedule` 的权限，避免 `fr-tools-builtin` 反向静态 inject 导致无 schedule 行的 headless/acp/sdk 启动 Pending）。
- listen：无。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、激活期两阶段打开 schedule 域、runtime 线程、dispatch（describe/list/catalog/history/delete/update/create）。
- `src/domain.rs` / `src/occurrences.rs` / `src/service.rs` / `src/runtime.rs` — 任务校验、到点计算、投递历史、服务实现与到期 runtime 线程（自 `fr-tools-builtin` 平移）。

## 数据流与状态机

- 激活：打开 storage-domain 的 `schedule/tasks` 表（行 key 必须等于记录 id，校验失败 fail-closed）→ grant `builtin-tools` 面调用 `schedule` 的 D31 权限（失败回滚关闭域并拒绝激活）→ 全部可失败步骤完成后启动 runtime 线程；teardown 发停止信号、join 线程、关闭 storage 域。
- 方法：describe(0)/list(1)/catalog(2)/history(3)/delete(4)/update(5)/create(6)（常量在 `fr-wire::services::schedule`）；写面更新 storage 行并发射 `schedule/changed`（发射失败仅 stderr 告警，不影响调用结果）。
- 到期 occurrence 经 `agent` followup 投递回原会话、经 `session-persistence` flush 检查点；delegation depth 当前恒 0（M1 接线判例，W4-b 已登记）。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名/方法常量取自 `fr-wire::services`；descriptor 静态边与附录 §9.1 行表一致。
- storage/agent/persistence 错误上抛为调用失败；store 行与记录 id 失配拒绝激活。

## 测试与合约

- `cargo test -p fr-schedule`（domain/occurrences/service/runtime 与壳分派单测）。
- 合约：REQ-FR-WEB-SCHEDULE（`specs/generated/task-req-fr-web-w4b-schedule.spec.md`；装配常量见 `task-req-fr-web-w0-assembly.spec.md`）。
