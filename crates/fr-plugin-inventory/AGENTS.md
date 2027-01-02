# fr-plugin-inventory（crates/fr-plugin-inventory/）

插件清单/管理（PRD 18.5 / REQ-FR-WEB-11.5）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：pluginInventory、pluginManager。
- inject：无。
- listen：无。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、方法分派（pluginInventory/pluginManager）、profile 事实解析。
- `src/engine.rs` — 组合后 patch 视图（profile patch 先行、home patch 最后、winner-by-id）：inventory list、manager list、启用/停用写面与结构化拒绝；`setPluginEnabled` 同时接受 bundle 层已声明但 patch 尚未点名的行（如可选实验行 `session-auto-resume`，模块名从内置 bundle 层解析）。
- `src/plugin_shell.rs` — `setPluginEnabled` 写入成功后有 host link 时经插件自有线程 dispatch waterfall `fr/assembly/reconcile` 请求宿主重编译并 reconcile 活树：成功回 `application: "applied"`（移除 `restartReason`/`nextStep`；无变化亦为 applied，dsh hmr 语义），失败回 `failed` + `operation-error` 诊断；home 层覆盖使写入不生效时回 `overridden`（不触发 reconcile，dsh 覆盖提示）；无 host link 保持 `restart-required`。

## 数据流与状态机

- `pluginInventory.list` 读当前 profile 的组合 patch 行（`fiberPhase` 恒 null、无显示元数据；无 profile 时答 profile-absent 形状）；`pluginManager` 的 listPlugins / setPluginEnabled / setBundleEnabled 读/写 profile/home patch；setPluginEnabled 可寻址 bundle 层行并热 apply（见上）；listBundles 恒空，install/remove/version-exemption/registries/inspect 按 PRD 19.2 条 26 返回结构化拒绝（无 npm 载体）。
- 激活期读启动事实 `FR_PROFILE`（`fr-config::resolve_home` 定位 profile 目录）；无 profile 时 `managementAvailable=false`。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名/方法常量取自 `fr-wire::services`；descriptor 静态边与附录 §9.1 行表一致。
- 业务拒绝走 OK 通道的值形状错误（ChangeResult/ManagementError），不伪造成功；坏 patch/IO 错误上抛。

## 测试与合约

- `cargo test -p fr-plugin-inventory`（engine 组合/写面/拒绝与壳分派单测）。
- 合约：REQ-FR-WEB（组件面见 `specs/generated/task-req-fr-web-w5e3-components.spec.md`；装配常量见 `task-req-fr-web-w0-assembly.spec.md`）。
