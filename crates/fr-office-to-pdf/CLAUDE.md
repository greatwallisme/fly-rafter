# fr-office-to-pdf（crates/fr-office-to-pdf/）

Office→PDF 转换（附录 v3 §8.5/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：officeToPdf。
- inject：fs、subprocess。
- listen：无（W0 骨架）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor。

## 数据流与状态机

- W0 只交付装配面：descriptor 声明 + describe 应答；无跨插件监听。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名常量 owner 侧以测试钉住（W0 阶段值即附录 v3 §9.1 行表）。
- descriptor 静态 inject 与附录行表逐字一致；W0 装配探点钉无环。

## 测试与合约

- 合约：REQ-FR-WEB（`specs/generated/task-req-fr-web-web-m5.spec.md` 条款归属；切片场景随 W1–W5 绑定）。
- 落地面：W5 落 render/getGeneration（外部转换器子进程、超时/大小帽、缺席=结构化不可用 fail-closed；转换器选型 W5 前呈用户）。
