# fr-office-to-pdf（crates/fr-office-to-pdf/）

Office→PDF 转换（附录 v3 §8.5/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：officeToPdf。
- inject：fs、subprocess。
- listen：无。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、dispatch（describe/render/getGeneration）与格式门/unavailable 信封。

## 数据流与状态机

- render：先按路径后缀门（doc/docx/xls/xlsx/ppt/pptx）；不支持即返回 `{ok:false, error:{code:"unsupported-format", ...}}`；支持格式但本部署未挂载转换器时返回结构化 `{ok:false, error:{code:"unavailable", ...}}`（绝不伪造 PDF）。
- getGeneration：转换器缺席部署恒返回 `{generation: 0}`。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名/方法常量取自 `fr-wire::services`；descriptor 静态边与附录 §9.1 行表一致。
- 转换器缺席/失败一律 fail-closed（结构化不可用），不伪造结果。

## 测试与合约

- `cargo test -p fr-office-to-pdf`（descriptor/describe/未知方法/格式门/generation 单测）。
- 合约：REQ-FR-WEB（`doc/appendix-web-v3.md` §8.5/§9.1；装配常量见 `specs/generated/task-req-fr-web-w0-assembly.spec.md`）。
