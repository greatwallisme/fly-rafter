# fr-workflow-ptc（crates/fr-workflow-ptc/）

workflow 引擎插件：经共享 PTC 运行时执行脚本并扇出子代理（dsh `packages/workflow/workflow-ptc` 1:1；PRD 19.2 条 134/140）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；插件名 / schema 键 `fr-workflow-ptc`；provide `workflowEngine`。
- inject：`subagents`, `ptcRuntime`, `sandbox-policy`, `working-directory`, `session-persistence`, `jobs`；listen 空。
- 服务方法：describe=0 / start=1 / poll=2 / cancel=3 / dispose=4；guest 回调端点 100 begin / 101 start-child / 102 child-result / 103 dispose-child / 104 progress（常量在 `fr_wire::services::workflow`）。
- 行 config kebab-case：`provider`(spawn) / `max-concurrent-agents`(0=自动) / `max-total-agents`(1000) / `max-items-per-call`(4096) / `sync-timeout-ms`(5000)。
- 持久记录（setup 期声明）：`tool-workflow/run-start|agent-start|agent-end|run-end`；事件：`workflow/start|phase|log|agent-start|agent-end|end`。

## 关键文件

- `src/engine.rs` — 引擎服务：start 同步校验/发布、后台 external job 登记、guest 回调、进度事件/持久记录/job 镜像、取消与 dispose、运行线程驱动与结果收口。
- `js/guest.js` — 从 dsh `guest-source.ts` 逐字抽出的 ESM guest 运行时，以 data URL 注入 PTC 程序。
- `src/config.rs` / `src/outbound.rs` / `src/plugin_shell.rs` / `src/export.rs` — 行配置、出站 require/grant/emit、dylib 壳与导出表隔离。

## 数据流与不变量

- dougong 实例锁阻止 `on_event` 监听器在工具 execute 阻塞期间重入，故 dsh 在 tool-workflow 插件里的持久记录与后台 job 镜像/结算合入引擎线程（PRD 19.2 条 140(e)）。
- start 在任何事件/记录/作业发布前完成 meta/脚本解析/provider/cap/policy/语言校验；运行失败经 result stopReason 返回，不拒绝 Promise 载体。
- `ptcRuntime` 回调 endpoint 以 `{runTag, args}` 封装，wait 端点 10ms 轮询 `{"pending":true}`；`agent()` 子代理以 `delivery:"caller"` 启动，结果轮询 activation-result 并在结束后 dispose。
- 取消首因生效并传播至 `ptcRuntime#cancel`；teardown 取消全部活 run 并 join 线程。
- setup grant `ptcRuntime` 与 `jobs` 调用 `workflowEngine`（前者用于 PTC 绑定回调，后者用于后台 job kill 的 cancel 端点转发）。

## 测试与合约

- `cargo test -p fr-workflow-ptc`（config/engine/plugin_shell 单测）。
- e2e：`cargo test -p fr --test workflow_e2e`（真实 cdylib 装配；先 `cargo build --workspace`）。
- 主合约：`specs/generated/task-req-fr-workflow-workflow.spec.md`（REQ-FR-WORKFLOW）。
