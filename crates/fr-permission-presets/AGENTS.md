# fr-permission-presets（crates/fr-permission-presets/）

面向用户的权限预设：在独立的 sandbox-mode 与 approval-policy 旋钮之上提供预设表、`permissions` 投影、seeding 与 `/permission` 行为。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`permission-presets`。
- inject：`sandbox-policy`, `approval`, `session-persistence`, `session-projections`。
- listen：`session/created`。

## 关键文件

- `src/lib.rs` — 预设切换、旋钮写入路径、`permissions` 投影与 fold。
- `src/service.rs` — 服务面：describe 0 / catalog 1 / fold 2 / command 3（`/permission` 行为面）；`set` 为域方法，live-mode 读取经 `sandbox-policy` seam。
- `src/plugin_shell.rs` — 激活：grant 投影中继、读部署 sandbox mode、声明 durable 事件、注册投影、`session/created` seeding。

## 数据流与状态机

- 切换预设 → 记录选中项 → 每个变化的旋钮走各自 canonical 写路径：自由函数 setter 追加 `sandbox/mode` 与 `approval/policy`；`/permission` 命令路径走 `approval` 服务的 `set-policy`（携带通知）。
- 读取：进程级 catalog + 仅当前值的 `permissions` 投影。
- fold 自持（Q110′A′）：本 crate 自己经 persistence 读面拉日志并本地 fold，与 wire fold 端点共用同一实现。
- 新会话：`session/created` 监听器在首 turn 前 seeding（Q106-A）。

## 失败路径与不变量

- `sandbox-policy` seam 缺失 = 未受限执行器错配：激活必须拒绝。
- sandbox-mode / approval-policy 词表是 owner 包的本地镜像：插件 rlib 互链会撞导出符号，禁止跨插件 import。
- 预设表与 `default-preset` 来自激活行（dsh `static Config`）；键缺席时回落 bundle 表。`catalog().default_preset` 报告配置值而非重新推导值。
- dsh 结构性缺席项（Auto 注册钩子、catalog-changed emit、可选 settings/commands 子件、启动 seeding loop）不得自行补造。

## 测试与合约

- `cargo test -p fr-permission-presets`。
- 预设表/derive 绑定在 `task-req-fr-approval-requirement.spec.md:41`；`permissions` 投影单元无合约绑定（session-v4 只覆盖 approval/policy 直写归属）；`/permission` 行为见 commands 合约。
