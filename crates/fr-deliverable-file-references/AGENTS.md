# fr-deliverable-file-references（crates/fr-deliverable-file-references/）

`ui:deliverable-file-references` 系统提示段插件（dsh `@deepseek-ai/dsh-deliverable-file-references` 1:1）：Web/SDK 宿主共享的文件链接与结果交付指引，独立于 `present` 工具。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：无。
- inject：`system-prompt`。
- listen：无。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：setup 注册 `ui:deliverable-file-references` 段（order 9000 = dsh `DELIVERABLE_FILE_REFERENCES`，`fr-system-prompt` orders 表同名条目），text 为 dsh `FILE_REFERENCE_PROMPT` 逐字，retirement 为 dsh 逐字；teardown 注销；无自有服务面。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 仅注册静态段；不读文件、不提供 GUI/传输。挂载于 web 与 sdk bundle（dsh web-app/sdk-app 同形），不依赖 `present` 行。

## 失败路径与不变量

- 段文本/顺序/retirement 逐字对齐 dsh；任何注册拒绝使 setup 返回 null（fail-closed）。

## 测试与合约

- `cargo test -p fr-deliverable-file-references`（2 项：描述符/段载荷）。
- 合约：`specs/generated/task-req-fr-tools-requirement.spec.md`（REQ-FR-TOOLS；dsh 0.4 对齐）。
