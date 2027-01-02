# fr-tool-worktree（crates/fr-tool-worktree/）

`enter_worktree` / `exit_worktree` 工具插件（dsh 0.4 `packages/experimental/tool-worktree` 1:1；PRD 19.2 条 134）：注册两个模型工具并把调用转发到 `worktrees` 服务。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`worktree-tool`（工具端点面：execute/render/present-call）。
- inject：`tools`, `worktrees`。
- listen：无。
- 工具名 `enter_worktree` / `exit_worktree`；`enter_worktree` 参数 `name: string?`、`from: string?`，输出 `{path, branch?, baseCommit?, repositoryRoot, created}`；`exit_worktree` 无参数，输出 `{path, branch?, baseCommit?, repositoryRoot}`。

## 关键文件

- `src/catalog_gen.rs` — 0.2.1 抽取面生成的 `create_worktree` 常量（禁止手改；Phase 12 随 anchor 迁移重生成）。
- `src/tool_texts_v4.rs` — dsh 0.4 `enter_worktree`/`exit_worktree` 描述与参数文案（逐字）。
- `src/schema.rs` — 两个工具的入参与输出 schema。
- `src/dialect.rs` — `required: true` 作者方言到标准 `required` 数组的转换。
- `src/plugin_shell.rs` — dylib 壳：setup 注册两行工具并 grant 端点面；enter execute 先尝试 `worktrees.enter`（仅 `WORKTREE_NOT_FOUND` 时回落 `worktrees.create`，`created` 标记真/假）；exit execute 转发 `worktrees.exit`；render 输出紧凑 JSON 文本；presentCall 返回 generic 卡片；teardown 注销两行。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- setup：注册 `enter_worktree`、`exit_worktree` 两行 → 授权 `tools` 调用 `worktree-tool`；任一失败拒绝激活（失败/授权失败回滚已注册行）。
- execute：缺 agent 返回 `enter_worktree requires a calling agent` / `exit_worktree requires a calling agent`；成功回 `{value: ...}`；服务失败经 `parse_service_failure` 剥离 host 包装（`{"code":"service_error",...,"message":"dylib call(method=N) failed: ..."}`）与 `WORKTREE_*: ` 码前缀后转 plain-Error body（name `Error`）。
- render：`[{type:"text", text: JSON.stringify(value)}]`。
- presentCall：`{card:"generic", title:"create_worktree", rawInput: args}`。

## 失败路径与不变量

- 工具行缺省 exclusive（不声明 isConcurrencySafe）、无 timeoutMs/presentResult/presentationMeta。
- 参数/描述 schema 由 catalog 生成并冻结；漂移即测试失败。
- 本插件不自行改动目录或创建分支，全部行为归 `worktrees` 服务。

## 测试与合约

- `cargo test -p fr-tool-worktree`。
- e2e：`cargo test -p fr --test worktree_e2e`（需先 `cargo build --workspace`）。
