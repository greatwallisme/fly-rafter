# fr-tool-lsp（crates/fr-tool-lsp/）

`lsp` 工具插件：一个只读工具（四个操作）加其 prompt section。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`lsp-tool`。
- inject：`tools`, `lsp`, `system-prompt`, `working-directory`。
- listen：无。

## 关键文件

- `src/lib.rs` — crate 根与模块文档；工具体在 `src/plugin_shell.rs`（`serve_execute`/`dispatch`），四操作转发 `lsp` 服务，带超时预算与 abort token。
- `src/render.rs` — 一基坐标 → 零基转换；按工作区分组的位置渲染与 `file:` URI 解析；hover 渲染。
- `src/schema.rs` — 参数/输出表（catalog 冻结行与 dsh `defineTool` 输出联合）。
- `src/dialect.rs` — catalog 作者方言与注册表标准 JSON Schema 的差异（首共同装载判例）。
- `src/catalog_gen.rs` — 生成的 catalog 常量（禁止手改）。
- `src/plugin_shell.rs` — dylib 壳：`setup` 注册 `tool:lsp` prompt section、工具行（端点在本插件自有面）、授权 tools fabric 访问；`teardown` 注销行。

## 数据流与状态机

- 模型调用工具 → 本插件执行端点 → 转发 `lsp` 服务（带超时与 abort token）→ 结果 → 渲染。
- `setup` 注册顺序：prompt section → 工具行 → grant；任一失败即拒绝激活。

## 失败路径与不变量

- 工具只读：不得暴露写操作。
- 坐标转换必须一基/零基严格成对；越界参数按工具错误返回。
- 参数/输出 schema 由 catalog 生成并冻结；漂移即测试失败。
- 超时预算由配置注入；abort 必须能中断在途查询。

## 测试与合约

- `cargo test -p fr-tool-lsp`。
- e2e：`cargo test -p fr --test lsp_e2e`。
- 主合约：`task-req-fr-lsp-lsp-stdio.spec.md`（REQ-FR-LSP）。
