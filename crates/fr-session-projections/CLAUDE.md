# fr-session-projections（crates/fr-session-projections/）

`session-projections` 激活 crate：投影注册表从 fr-session 拆出，使 fold 调用不再发源于 persistence 激活持有的 lane 锁（决策 51，环族终止）。

## 形态与契约

- 形态：cdylib 插件（ABI v8）。
- provide：`session-projections`（selectors 1000-1009，wire 常量沿用拆分前；1009 为 `RELEASE_BY_OWNER`）。
- inject：`session-persistence`（仅 cold-read 腿）。
- listen：无。

## 关键文件

- `src/projections.rs` — 服务面：注册、state-of、update、checkpoint、hydrate、view。
- `src/plugin_shell.rs` — dylib 壳：descriptor、激活期装配、cold-read 走 persistence 读面。

## 数据流与状态机

- 注册：registrant 在自身 setup 期注册投影单元并发放运行时 grant（D31）；注册记录入站 `caller_activation` 为 owner。
- 释放：`RELEASE_BY_OWNER`（ABI v8 `watch` 交付目标）按 owner 递减引用计数；共享 key 仍由其它 owner 持有，最后一个引用释放时移除 key 与 per-session cells。
- fold：`STATE_OF` 未命中 → 走 `session-persistence` 的 `PERSISTED_COLD_READ`，不直接碰磁盘；CHECKPOINT 物化同样走读面。
- 静态 inject 只命名 persistence：未来注册者无法出现在静态注入表里，只能靠运行时 grant。

## 失败路径与不变量

- null host 必须 fail-closed 拒绝激活（fold 调用腿需要复制的 vtable）。
- 根配置单一来源：本 crate 不复制会话根解析逻辑，也不建立第二份词汇聚合。
- 拆分前后行为必须一致；selectors 不可漂移。

## 测试与合约

- `cargo test -p fr-session-projections`。
- 主合约：`task-req-fr-session-projections-requirement.spec.md`（REQ-FR-SESSION-PROJECTIONS）。
