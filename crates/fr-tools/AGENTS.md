# fr-tools（crates/fr-tools/）

工具系统：schema DSL、强制 JSON Schema 子集、呈现词汇、注册表、执行管线、调度与 `tools` 服务面。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`tools`（dispatch 面 + Q101′A 监听器注册面）。
- inject：`system-prompt`。
- listen：无。
- 通知镜像经 outbound `emit`：`tools/change`, `tools/result`, `tools/settled`。

## 关键文件

- `src/registry.rs` — 工具注册表与五阶段执行管线（同步每调用 stage 模型）；`src/registry/step.rs` — `ToolStep` 捕获/声明/释放、`AgentToolRegistry` 条件工具可见集（`register_agent_tool`/`set_agent_tools`）、step 感知的 `execution_mode_for` 与 dispatch 重查。
- `src/schema.rs` — 作者侧 value-schema DSL → 强制 JSON Schema 子集 → 类型化参数校验。
- `src/json_schema.rs` — 跨工具共享的强制 JSON Schema 子集。
- `src/definition.rs` — 工具定义契约（schema 字段 + 执行/呈现端点 + `ToolGuidance` 系统提示段）。
- `src/presentation.rs` — 与 UI 无关的 render-intent 词汇。
- `src/service.rs` — `tools` 动态通道服务面（prepare → dispatch → settle pull → finalize/finish）；监听注册 DTO（`WireStage`/`WireEndpoint`/`RegisterListenerRequest` 等）从 `fr_wire::services::tools` re-export；`src/service/step.rs` — `capture-step`/`release-step`/`set-agent-tools`、step 声明的 `wire-schemas`、guidance section 注册/注销与 `WireToolCallParent`。
- `src/signal.rs` — 调用取消信号融合（caller + wrapper）。
- `src/plugin_shell.rs` — dylib 壳：激活期 grant `system-prompt` 读取 schema 的调用权（策略端点由各插件 setup 自行 install）、通知 mirror、teardown join dispatch worker。

## 数据流与状态机

- 执行：createExecution（参数快照冻结）→ `tools/pre-execute` waterfall（allow/deny/ask）→ guards（单调串）→ `tools/execute` waterfall → 工具体 → `tools/post-execute` → 由 fr-agent-loop 追加 `tool/call` + `tool/result`（模型序）；本 crate 仅发 `tools/result` 通知。
- guards 只在 pre-execute allow 后求值，跨 waterfall 单调不放宽；guard 拒绝仍必须过 post-execute。
- 调度：消费方按 prepare → dispatch → settle pull → finalize/finish 分段驱动，服务不驻留长任务。

## 失败路径与不变量

- `tools/post-execute` block → isError 结果附 feedback 文本；value/content 双替换抛 TypeError。
- finalize 必须先冻结执行记录再提交 `tool/result`。
- 强制 JSON Schema 子集是跨域共享执法面：不得为单个工具放宽。
- teardown 前 join 全部 dispatch worker；grant 只授权已提交目标激活。
- 0-14/20/21 与 `fr_wire` 等值（21 为 `RELEASE_BY_OWNER`）；15-19 与三个事件名仅本 crate 定义。
- render endpoint 回包按 `Vec<ContentBlock>` 解码；形状不符时保留 turn 存活但写 stderr 诊断（`tool render reply for <name> failed: …`），不得与「空结果」不可区分（2026-11-18 web 判例）。

## 测试与合约

- `cargo test -p fr-tools`（registry/pipeline/service/信号单测）。
- e2e：`cargo test -p fr --test ptc_run`（真实工具管线）；headless_run 不发起工具调用。
- 主合约：`task-req-fr-tools-requirement.spec.md`（REQ-FR-TOOLS）。
