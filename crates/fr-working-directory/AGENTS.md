# fr-working-directory（crates/fr-working-directory/）

工作目录上下文插件：每会话已提交目录及其模型可见变更（projection、ensure/set、通知对、prompt 上下文）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`working-directory`。
- inject：`session-persistence`, `session-projections`, `system-prompt`, `tools`（携带执行 token 的调用在提交前经 `tools.abort-state` 探测取消）。
- listen：`session/disposed`（摘除该会话的 slot：串行闸 + fold 水位）。
- 服务面常量单点在 `fr_wire::services::working_directory`；消费方不得链接本插件 rlib（重复导出符号判例）。

## 关键文件

- `src/core.rs` — 域：投影 fold、每会话串行 `ensure`/`set`、recovered/changed 通知对、runtime-context 文本。
- `src/outbound.rs` — copied-vtable require seam + session-log/agent-inject/abort-probe 三个 wire seam；目录腿是本地 `LocalDirectoryLeg`（`core.rs`）。
- `src/wire.rs` — 工件本地常量（`ROOT_CHANGE_EVENT`/`CHANGE_EVENT`）与 `WorkspaceRootChange`/`ExecutionHost` 类型化形状；wire 词汇 re-export。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。
- `src/plugin_shell.rs` — dylib 壳：descriptor、激活期注册、服务分派。

## 数据流与状态机

- 激活：声明 durable 变更词汇、注册投影 fold 与 prompt 上下文；任一拒绝 fail-closed。
- 启动目录：读该行 `default-directory`（相对路径 fail-closed 拒绝），缺省回退 `process.cwd()`（dsh `config.defaultDirectory ?? process.cwd()`）。
- 上下文可见性：读该行 `required`（默认 true，dsh `working-directory-context` Config）；false 时上下文随 optional runtime context 一起被抑制。
- 变更读：`get` 按 slot 水位只读日志尾（`read_from(id, from)`），不做 reentrant `stateOf`；header 的 `(id, createdAt)` 变化即视为新日志并从零重折。
- `ensure`/`set`：按会话串行；变更以 `workspace-root/change {cwd, host?}` 落日志（dsh 0.4；`working-directory/change` 保留可读但无写入方，新读者折叠时忽略）→ 投影 fold 更新 → 通知对进入 agent 下一 step。
- prompt 上下文：把当前目录渲染进 runtime-context（先 `ensure` 再读提交值）。

## 失败路径与不变量

- 半接线的工作目录 owner 不得存在：任何注册拒绝即拒绝激活。
- `ensure`/`set`/`get` 按会话串行（slot 锁）；slot 随 `session/disposed` 摘除，表规模由活跃会话数界定。
- 目录变更只经日志事件，不旁路内存。
- 消费方跨插件只经服务面；直接链接插件 rlib 会撞 `DOUGONG_PLUGIN_EXPORTS`。

## 测试与合约

- `cargo test -p fr-working-directory`。
- 上下文单测：`cargo test -p fr-working-directory context_tracks_the_working_directory`；装配链 `cargo test -p fr --test headless_run`（不断言目录文本）。
- 主合约：`task-req-fr-prompt-requirement.spec.md`（工作目录上下文）；builtin-tools 合约约束工具面消费。
