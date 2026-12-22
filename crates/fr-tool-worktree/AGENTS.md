# fr-tool-worktree（crates/fr-tool-worktree/）

`create_worktree` 工具插件（dsh `packages/experimental/tool-worktree` 1:1；PRD 19.2 条 134）：注册模型工具并把调用转发到 `worktrees` 服务。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`worktree-tool`（工具端点面：execute/render/present-call）。
- inject：`tools`, `worktrees`。
- listen：无。
- 工具名 `create_worktree`；参数 `name: string?`、`from: string?`；输出 `{path, branch, baseCommit, repositoryRoot}`。

## 关键文件

- `src/catalog_gen.rs` — 生成的工具描述/参数常量（禁止手改；`scripts/source/sync-from-dsh.py tool-catalog` 从 dsh tool-catalog 抽取）。
- `src/schema.rs` — 参数解析表与四字段输出 schema。
- `src/dialect.rs` — `required: true` 作者方言到标准 `required` 数组的转换。
- `src/plugin_shell.rs` — dylib 壳：setup 注册工具行并 grant 端点面；execute 解析参数并转发 `worktrees.create`（带 agent/token/tool_call）；render 输出紧凑 JSON 文本；presentCall 返回 generic 卡片；teardown 注销工具行。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- setup：注册 `create_worktree` 行 → 授权 `tools` 调用 `worktree-tool`；任一失败拒绝激活（grant 失败回滚已注册行）。
- execute：缺 agent 返回 `create_worktree requires a calling agent`；成功回 `{value: CreatedWorktree}`；服务失败转 plain-Error body（name `Error`，无 code）。
- render：`[{type:"text", text: JSON.stringify(value)}]`。
- presentCall：`{card:"generic", title:"create_worktree", rawInput: args}`。

## 失败路径与不变量

- 工具行缺省 exclusive（不声明 isConcurrencySafe）、无 timeoutMs/presentResult/presentationMeta。
- 参数/描述 schema 由 catalog 生成并冻结；漂移即测试失败。
- 本插件不自行改动目录或创建分支，全部行为归 `worktrees` 服务。

## 测试与合约

- `cargo test -p fr-tool-worktree`。
- e2e：`cargo test -p fr --test worktree_e2e`（需先 `cargo build --workspace`）。
