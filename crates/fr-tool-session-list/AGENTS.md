# fr-tool-session-list（crates/fr-tool-session-list/）

`list_workspace` / `list_session` 只读元数据工具插件（dsh `packages/session-query/tool-session-list` 1:1）；opt-in（不随 shipped bundle 挂载，部署 patch 加行启用）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`session-list-tool`（execute/render/presentCall 端点 0-5）。
- inject：`tools`, `session-persistence`, `session-projections`, `session-projection-cache`, `workspace`, `agent`。
- listen：无。

## 关键文件

- `src/execute.rs` — 两个工具体（`list_workspace`/`list_session`）：分页校验（limit 1..100 默认 20；offset 非负安全整数）、Workspace registry 顺序、archive/subagent 过滤、live（`session-projections#state-of` 的 `title`/`sessionListMetadata`）与 cold（`session-projection-cache` 快照 + predecessor 仅标题回落）元数据选择、按活动时间降序 + UTF-16 id 升序排序；`ListingBackend` trait 供单测注入。
- `src/schema.rs` — 描述/参数/输出 schema（catalog 逐字）。
- `src/instant.rs` — ISO-8601 canonical instant（`new Date().toISOString()` 形状）。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup 注册两行 + grant tools、teardown 注销；`WireBackend` 组合五个服务。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 模型调用 → 本插件端点 → `WireBackend`：`workspace#baseline`（workspace 列表 + `archivedSessionIds`）、`session-persistence#persisted-list`（header-only 语料，含 live-pending）、`agent#live-set`（批量 live 判定）、`session-projections#state-of`（live 标题与 `sessionListMetadata`）、`session-projection-cache#get-projections-from-cache`（cold 标题/活动）→ 渲染为单 JSON 文本块。
- 不打开日志、不激活 Agent；`list_session` 的 `workspace_id` 只过滤该 Workspace 的成员 header。

## 失败路径与不变量

- 参数拒绝为 `ToolArgsError` / `INVALID_ARGS`（`limit` 校验先于 `offset`）；未知 Workspace 报 `workspace_id "<id>" is not registered; use list_workspace to find a workspace`。
- live 单元失败（`state-of` 回 `error`）使整次 listing 失败（dsh 抛错语义）。
- `sessionListMetadata` 投影由 `fr-tools-builtin` 注册（key `sessionListMetadata`，stateVersion 1，带 identity view），本插件只读。
- fr 结构差异：dsh 的投影缓存为可选服务；fr 的注入是静态边，本插件把 `session-projection-cache` 列为 inject（shipped bundle 均挂载该服务）。
- 输出渲染必须是 `[{type:"text",text}]` 块数组。

## 测试与合约

- `cargo test -p fr-tool-session-list`（17 项：分页/排序/过滤/元数据/live 失败/错误形状/描述符/schema）。
- 合约：`specs/generated/task-req-fr-tools-requirement.spec.md`（REQ-FR-TOOLS；dsh 0.4 工具目录对齐）。
