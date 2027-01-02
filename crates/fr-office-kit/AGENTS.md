# fr-office-kit（crates/fr-office-kit/）

Office 文档服务：渲染/转换/重算、内容寻址输出缓存、Poppler 预览（dsh `office-kit` 1:1，PRD 18.5 / REQ-FR-WEB）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`officeKit`。
- inject：`fs`。
- listen：`session/disposed`（清理该 Session 的输出目录）。
- 配置行：`office-kit`（`fr-schema` 行；键名 kebab-case，默认值对齐 dsh Config）。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、`setup`（解析配置、注入 fs seam、注册 `session/disposed` 监听）、dispatch 0..9（describe/convert/renderImages/convertTo/recalculate/discoverRuntime/openDocument/render/generation/outputDirectory）、`on_event` 回显输入负载并清理已释放 Session 的输出。
- `src/kit.rs` — `OfficeKit` 核心：转换请求校验、渲染器选择（LibreOffice Kit 缺席即 `unavailable`）、预览渲染、源版本检查、输出保存。
- `src/queue.rs` — 有界准入队列、源别名/内容摘要缓存、前台/后台优先级、取消与 dispose。
- `src/outputs.rs` — 每 Session 私有输出目录（0700/0600）、保留期回收线程与启动清扫。
- `src/poppler.rs` — 本地直接执行 `pdfinfo`/`pdftoppm` 的短进程渲染（超时/取消即杀进程）、PNG 拼接切分与页数解析。
- `src/output.rs` — 有界读取已保存的 PDF/PNG 输出。
- `src/fs_seam.rs` — 经 HostLink 调用 `fs` 服务的解析/stat/有界读取。
- `src/config.rs` — dsh 配置键解析与校验；默认输出目录 `<FR_HOME>/office-kit/outputs`。
- `src/types.rs`/`src/error.rs`/`src/export.rs` — 类型、结构化错误码与 wire 映射、插件导出面。

## 数据流与状态机

- 工具插件调用 `officeKit` 方法 → 队列按源版本与内容摘要命中缓存 → 缺失时经 fs seam 读源 → 转换/重算走 LibreOffice Kit（缺席则结构化 `unavailable`）→ 结果写入 Session 私有输出目录 → 返回 `StoredOutput`/`OfficeKitGeneration`。
- 预览渲染走 Poppler 本地进程：`pdfinfo` 计页、`pdftoppm` 按页输出 PNG；失败/超时/取消杀进程并映射结构化错误。
- `session/disposed` 释放该 Session 的输出与缓存别名；激活期启动清扫过期输出。

## 失败路径与不变量

- LibreOffice Kit 缺席时转换/重算/`openDocument` 恒返回结构化 `unavailable`，绝不伪造结果。
- 输出目录仅当前用户可读写（0700/0600）；输出路径必须落在 Session 输出根内。
- 未知方法 fail-loud（`STATUS_FAILED` + JSON error 体）；`on_event` 必须回显输入负载。
- 队列/缓存/页数均有配置上限；不阻塞宿主事件泵；生产代码禁止 `thread::sleep`（用 `park_timeout`/条件变量）。

## 测试与合约

- `cargo test -p fr-office-kit`（配置默认值/校验、队列缓存与源变更、输出存储与保留、Poppler 页数/PNG 切分、dispatch 元数据与结构化错误、Poppler 进程渲染/超时）。
- 合约：`specs/generated/task-req-fr-phase9-tools-c.spec.md`（REQ-FR-WEB / REQ-FR-CONFIG）。
