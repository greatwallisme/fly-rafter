# fr-acp（crates/fr-acp/）

ACP 服务器入口（M3）：ACP v1 over stdio（ndjson JSON-RPC），一条连接并发承载多个持久会话。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`acp-startup`。
- inject：`agent`, `session-persistence`, `subagents`, `approval`, `attachments`, `llm`, `token-meter`, `mcp`。
- optional（ABI v11 D38）：`session-projections`, `fs`；缺席时 `session/new` 保留请求 cwd 原拼写（dsh `fs === undefined`），模型选择读按无记录选择回落部署兜底。
- listen：`agent/status`, `agent/error`, `session/event`。

## 关键文件

- `src/engine.rs` — 协议引擎：首包 initialize 门、帧分类、错误码族、`$/cancel_request`、出站请求/响应注册表、每请求处理线程。
- `src/server.rs` — 连接状态：会话表、方法处理器、会话级 MCP 挂载、审批桥、组合事件镜像。
- `src/session.rs` — 单会话：owned agent 身份、模型控制、有序 update worker、in-flight prompt 槽、记忆化静默 teardown。
- `src/updates.rs` — 仅从已提交会话事件派生 ACP update（assistant text/thought、tool-call 生命周期、上下文占用）。
- `src/content.rs` — prompt 内容准入与 assistant 投影（图片先过附件存储）。
- `src/model_control.rs` — 基于 live `llm` 面与会话 `modelSelection` 投影（`pending ?? lastUsed`，部署配置兜底）的模型目录与选择；选择变更写入 `model/selection` 事件并更新下一 step 的 live 选项。
- `src/mcp.rs` — MCP server 声明校验（先校验后发布）与挂载行翻译。
- `src/link.rs` — 跨插件 seam：复制的 host vtable 包在可测 trait 后；每次 require 都在插件自有线程。
- `src/wire.rs` — 插件身份、`acp-startup` 入口服务、审批 answerer 选择子、退出事件与 descriptor。
- `fr_wire::sync`（`src/lib.rs` re-export）— 毒性容忍锁（panic 后恢复 inner 值，避免拖死整条连接）。

## 数据流与状态机

- stdio 行 → engine 解析/首包门 → 每请求线程 → server 方法分派 → session 生命周期（new/list/resume/close/prompt/cancel）。
- 会话事件总线 → 每会话有序 update worker → ACP update 帧；顺序由 worker 保证。
- 审批：工具 ask → 审批桥 → `session/request_permission` → 客户端应答 → 回包。
- MCP：会话创建前校验 server 声明 → 创建后挂载；close 清理链调用 mcp unmount 释放本会话全部连接（失败并入 close 的 failures 聚合，重复 close 幂等）。

## 失败路径与不变量

- 只有已提交语义可以跨 ACP wire（未提交 attempt 不出现）。
- 所有 require 必须发生在插件自有线程；`on_event` 外来回调内禁止 require。
- 锁中毒必须恢复，不得让一个会话的 panic 拖死整条连接。
- 参数错误与内部错误分属不同错误类别；teardown 必须停止 reader 并处置全部会话。
- 审批桥缺席/失败按 fail-closed（`'unavailable'`），不静默放行。

## 测试与合约

- `cargo test -p fr-acp`。
- e2e：`cargo test -p fr --test acp_entry` / `--test acp_flow` / `--test acp_delegate`。
- 主合约：`task-req-fr-acp-acp.spec.md`（REQ-FR-ACP）。

- 会话 settle 的 `children_progressing` 读 `fr-subagent` 的 `METHOD_WAIT_FOR_CHILDREN`（dsh `waitForTreeWork` 口径）：未 settled/失败待结算的子代理与根在途结算投递都会阻止提前结算。
