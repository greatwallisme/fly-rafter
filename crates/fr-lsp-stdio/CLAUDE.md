# fr-lsp-stdio（crates/fr-lsp-stdio/）

stdio LSP provider：按工作区进程池与瞬态文档查询。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`lsp-stdio`。
- inject：`fs`, `lsp`, `subprocess`, `tools`。
- listen：无。

## 关键文件

- `src/config.rs` — `servers` 表：每本地服务器一个稳定 provider id；正字节帽/计时器边界/非空表校验。
- `src/framing.rs` — LSP base protocol：`Content-Length` 定界 JSON-RPC。
- `src/provider.rs` — provider 核心：每规范工作区惰性 single-flight 一个服务器进程；瞬态 `didOpen` → 查询 → `didClose`。
- `src/translate.rs` — 纯协议翻译：Location/LocationLink/Hover 归一化为闭集结果。
- `src/plugin_shell.rs` — dylib 壳：`activate` 解析 `servers`、全有或全无解析可执行文件、向 `lsp` 注册 provider、注册 teardown watch；失败时按 owner 回滚已注册路由。`setup` 只负责把 `activate` 的拒绝原因写到诊断汇。
- `src/diagnostics.rs` — crate 内诊断行出口（stderr）；激活拒绝不走这里，走 `activate` 的返回值。

## 数据流与状态机

- 激活：解析 servers → 解析每个可执行文件（全有或全无）→ 逐 entry 向 `lsp` 注册（owner=本激活）→ 注册 teardown 释放。任一注册失败按该 owner 释放已注册路由（激活不会再 teardown，不释放即留下指向空面的路由）。
- 查询：provider 取/建 canonical workspace 对应服务器 → 瞬态打开文档 → 请求 → 关闭文档 → 归一化结果。
- 传输失败：同一查询内 evict+dispose 后以新进程重试一次；再失败即返回。

## 失败路径与不变量

- servers 表必须非空；任一可执行文件解析失败即整个激活拒绝。
- QUERY 的必填字段（operation 四值词表 / file_path / position 两个非负坐标 / workspace_root / language_id）在此面再次校验（`fr_wire::services::lsp::validate_query`，与 fr-lsp 同一份）；缺字段不得降级为默认值。
- abort 探针不可达不计为取消：首次故障熔断该次调用轮询、写一行诊断，查询仍由自身 deadline 结算。
- 每 provider 每 canonical workspace 至多一个进程（single-flight）。
- 瞬态文档必须成对打开/关闭；进程在 teardown 时回收，优雅 `shutdown` 腿用 `shutdown-timeout-ms`、`kill_grace_ms` 只用于取消 grace 与终止阶梯；dispose 阶梯自身有界 = 配置份额 + 2×kill_grace + 500ms reader-join 上界（超时的 reader 弃线并写诊断，其后到达的 subprocess 错误属预期可忽略）；配置份额不被任何上限钳制。
- `pending` 行必须在每条返回路径回收（写失败、预算耗尽、取消 grace 都算）。
- 出站帧必须是无损 UTF-8：`write_stdin` 拒绝非法字节而不是做有损替换。
- 只做只读查询，不提供写操作。

## 测试与合约

- `cargo test -p fr-lsp-stdio`。
- e2e：`cargo test -p fr --test lsp_e2e`。
- 主合约：`task-req-fr-lsp-lsp-stdio.spec.md`（REQ-FR-LSP）。
