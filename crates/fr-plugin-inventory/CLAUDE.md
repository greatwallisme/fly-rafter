# fr-plugin-inventory（crates/fr-plugin-inventory/）

插件清单/管理（附录 v3 §11.5/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：pluginInventory、pluginManager。
- inject：无。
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
- 落地面：W5 落 list（装配行只读快照、phase=null）与 patch/profile 行面；install/remove/version-exemption 族按 PRD 19.2 条 26 结构化拒绝（无 npm/HMR 载体）。
