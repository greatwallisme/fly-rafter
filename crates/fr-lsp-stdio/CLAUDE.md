# fr-lsp-stdio（crates/fr-lsp-stdio/）

stdio LSP provider：按工作区进程池与瞬态文档查询。

## 形态与契约

- 形态：cdylib 插件（ABI v8）。
- provide：`lsp-stdio`。
- inject：`fs`, `lsp`, `subprocess`, `tools`。
- listen：无。

## 关键文件

- `src/config.rs` — `servers` 表：每本地服务器一个稳定 provider id；正字节帽/计时器边界/非空表校验。
- `src/framing.rs` — LSP base protocol：`Content-Length` 定界 JSON-RPC。
- `src/provider.rs` — provider 核心：每规范工作区惰性 single-flight 一个服务器进程；瞬态 `didOpen` → 查询 → `didClose`。
- `src/translate.rs` — 纯协议翻译：Location/LocationLink/Hover 归一化为闭集结果。
- `src/plugin_shell.rs` — dylib 壳：`setup` 解析 `servers`、全有或全无解析可执行文件、向 `lsp` 注册 provider、注册 teardown watch。

## 数据流与状态机

- 激活：解析 servers → 解析每个可执行文件（全有或全无）→ 逐 entry 向 `lsp` 注册（owner=本激活）→ 注册 teardown 释放。
- 查询：provider 取/建 canonical workspace 对应服务器 → 瞬态打开文档 → 请求 → 关闭文档 → 归一化结果。
- 传输失败：同一查询内 evict+dispose 后以新进程重试一次；再失败即返回。

## 失败路径与不变量

- servers 表必须非空；任一可执行文件解析失败即整个激活拒绝。
- 每 provider 每 canonical workspace 至多一个进程（single-flight）。
- 瞬态文档必须成对打开/关闭；进程在 teardown 时回收。
- 只做只读查询，不提供写操作。

## 测试与合约

- `cargo test -p fr-lsp-stdio`。
- e2e：`cargo test -p fr --test lsp_e2e`。
- 主合约：`task-req-fr-lsp-lsp-stdio.spec.md`（REQ-FR-LSP）。
