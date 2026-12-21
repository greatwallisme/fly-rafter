# fr-ide（crates/fr-ide/）

IDE 集成插件：VSCode 选区感知的独立服务面（插件名 `fr-ide`）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`ide`。
- inject：`working-directory`（按会话实时读取当前 cwd 作为工作区归属根）。
- listen：无（本插件是 `ide/selection-changed` 内核事件的发射方）。
- 服务面常量单点在 `fr_wire::services::ide`；TUI 只经服务缝与事件消费，不链接本 crate rlib。

## 关键文件

- `src/lock.rs` — 锁文件发现：`<FR_HOME>/ide/<port>.lock`（默认 `~/.fly-rafter/ide/`），JSON 含 pid / workspaceFolders / ideName / transport / authToken；跳过死 pid、畸形 JSON 与非 32 位小写 hex token。
- `src/scope.rs` — 工作区归属判定：词法规范化 + `path_within`，失败时 canonicalize 回退（只增加接受，不放过真正的外项目路径）；`overlaps` 供窗口连接预筛语义单测。
- `src/selection.rs` — 按端口缓存快照、丢弃/消耗水位线、`pill_label`、`timeline_summary`、`render_ide_context`（单行摘要与 `<ide-context>` 块的单一来源；上下文字符数帽 200000，中立化嵌套边界标签）。
- `src/client.rs` — 后台 supervisor 线程：每 2 秒扫描锁目录，每个存活锁起一个 pump 线程连接 `127.0.0.1:<port>` WebSocket（握手头 `x-fr-ide-authorization`），读取 `selection_changed` 更新缓存并 emit `ide/selection-changed`；断线清本端口缓存并重连；teardown 停止并 join 全部线程。
- `src/plugin_shell.rs` / `src/export.rs` — descriptor、setup/teardown、方法分派（`METHOD_DESCRIBE/STATE/CONTEXT/DISMISS/CONSUME`）；`STATE/CONTEXT/DISMISS/CONSUME` 每次经 `working-directory#METHOD_GET` 读取当前 cwd 后在读点求值归属。

## 数据流与状态机

- 激活：复制 vtable → 构造缓存 → 启动 supervisor 线程（可失败步骤全部先于线程）；teardown 置 stop、join。
- 锁目录→pump 连接→`selection_changed`→`cache.update(port, snapshot)`（相同快照 no-op，新快照清除该端口丢弃水位线）→emit `ide/selection-changed`。
- `STATE {sessionId}` → `{pill, summary}`；`CONTEXT` → `{text}`；`DISMISS`/`CONSUME` → `{dismissed/consumed}`。
- 归属判定在读点按当前会话 cwd 求值：窗口的报告可能来自任何项目，但只有文件路径落在 cwd 内的快照会出现在 pill、摘要、上下文或 `/cd` 后的新视图。
- `selection_changed` 空快照（关闭最后一个编辑器）`is_no_editor()` 为真，不产生 pill/摘要/注入。

## 失败路径与不变量

- 锁目录不存在不是错误；死 pid/坏文件静默跳过。
- 连接失败/断开只清本端口快照，不影响其他窗口；重连间隔 500ms，扫描间隔 2s。
- 禁止把非 loopback 地址当连接目标；禁止在日志/错误里输出 authToken 值。
- 禁止在收到事件时一次性丢弃域外快照：`/cd` 后旧快照应重新参与判定；过滤必须在读点按当前 cwd 求值。
- 无会话 cwd 或畸形 sessionId 返回服务错误；未知方法 fail-loud。
- `pill_label`/`timeline_summary` 的 `]` 和换行归一化为单行（工作区文件名不可信）。

## 测试与合约

- `cargo test -p fr-ide`（锁文件、归属边界/符号链接、缓存丢弃/消耗、上下文边界与截断、服务分派、真实 loopback WebSocket pump）。
- `cargo test -p fr-tui ide_`（输入栏 pill 虚拟前缀、空输入 Backspace 丢弃、输出区摘要与上下文隐藏、布局宽度）。
- 扩展侧：`editors/vscode/`（TypeScript，`npm run compile`）。
