# fr-remote-access（crates/fr-remote-access/）

Web remote-access 机制（附录 v3 §7/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v8）。
- provide：remoteAccess。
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
- 落地面：W1-c 落单策略 per principal、bindings 不缓存、policy-failed 静默、资源三优先级、snapshotFor/follow、__FR_REMOTE_ACCESS__ 注入行。M5 只有机制；业务策略另裁。
