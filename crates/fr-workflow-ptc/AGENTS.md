# fr-workflow-ptc（crates/fr-workflow-ptc/）

workflow 引擎插件：经共享 PTC 运行时执行脚本并扇出子代理（dsh `packages/workflow/workflow-ptc` 1:1；PRD 19.2 条 134/140）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；插件名 / schema 键 `fr-workflow-ptc`；provide `workflowEngine`。
- inject：`subagents`, `ptcRuntime`, `sandbox-policy`, `working-directory`, `session-persistence`, `jobs`；listen 空（脚本库/fs 归 `fr-workflow-library`）。
- 服务方法：describe=0 / start=1 / poll=2 / cancel=3 / dispose=4；fr-own 控制 5 pause / 6 resume / 7 stop-agent / 8 restart-agent；guest 回调端点 100 begin / 101 start-child / 102 child-result / 103 dispose-child / 104 progress（常量在 `fr_wire::services::workflow`）。
- 行 config kebab-case：`provider`(spawn) / `max-concurrent-agents`(0=自动) / `max-total-agents`(1000) / `max-items-per-call`(4096) / `sync-timeout-ms`(5000)。
- 持久记录（setup 期声明）：dsh `tool-workflow/run-start|agent-start|agent-end|run-end` 与 fr-own `workflow-obs/run|phase|agent|agent-end|control`；事件：`workflow/start|phase|log|agent-start|agent-end|end`。

## 关键文件

- `src/engine.rs` — 引擎核心：start 同步校验/发布、后台 external job 登记、guest 回调、取消与 dispose、运行线程驱动与结果收口；子模块 `engine/control.rs`（fr-own 暂停门控/重启 swap/停止）、`engine/records.rs`（进度事件校验/应用、`workflow-obs/*` 持久记录与 job 镜像）、`engine/run.rs`（guest 执行驱动/取消/结算与结果映射）与 `engine/tests.rs`。
- `js/guest.js` — 从 dsh `guest-source.ts` 逐字抽出的 ESM guest 运行时，以 data URL 注入 PTC 程序。
- `src/config.rs` / `src/outbound.rs` / `src/plugin_shell.rs` / `src/export.rs` — 行配置、出站 require/grant/emit、dylib 壳与导出表隔离。

## 数据流与不变量

- dougong 实例锁阻止 `on_event` 监听器在工具 execute 阻塞期间重入，故 dsh 在 tool-workflow 插件里的持久记录与后台 job 镜像/结算合入引擎线程（PRD 19.2 条 140(e)）。
- start 在任何事件/记录/作业发布前完成 meta/脚本解析/provider/cap/policy/语言校验；运行失败经 result stopReason 返回，不拒绝 Promise 载体。
- `ptcRuntime` 回调 endpoint 以 `{runTag, args}` 封装，wait 端点 10ms 轮询 `{"pending":true}`；`agent()` 子代理以 `delivery:"caller"` 启动，结果轮询 activation-result 并在结束后 dispose。
- 控制不变量：pause gate 在创建 child 前挂起 `guest_start_child`、扣留 `guest_child_result`、缓冲 progress 且不持锁等待（`progress_gate` 串行 resume 排空与 progress 应用；暂停缓冲有上限），cancel/dispose 在 paused 锁下改状态并在 settlement 时唤醒所有 waiter；restart 在 calls 锁内中断旧 child、以相同请求启动新 child 并原子替换映射，已投递/已结算拒绝且暂停中禁用，失败/并发结算时把新 child 记入 `retired_children`；stop 以 user(parent) authority 中断 child 并记 obs control；cancel 结算首因并追加 `workflow-obs/control`(cancel)。
- 取消首因生效并传播至 `ptcRuntime#cancel`；teardown 取消全部活 run 并 join 线程。
- setup grant `ptcRuntime` 与 `jobs` 调用 `workflowEngine`（前者用于 PTC 绑定回调，后者用于后台 job kill 的 cancel 端点转发）。

## 测试与合约

- `cargo test -p fr-workflow-ptc`（config/engine/plugin_shell 单测）。
- e2e：`cargo test -p fr --test workflow_e2e`（真实 cdylib 装配；先 `cargo build --workspace`）。
- 主合约：`specs/generated/task-req-fr-workflow-workflow.spec.md`（REQ-FR-WORKFLOW）。
