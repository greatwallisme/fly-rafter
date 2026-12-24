# fr-session-projections（crates/fr-session-projections/）

`session-projections` 激活 crate：投影注册表从 fr-session 拆出，使 fold 调用不再发源于 persistence 激活持有的 lane 锁（决策 51，环族终止）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`session-projections`（selectors 1000-1010，wire 常量沿用拆分前；1009 为 `RELEASE_BY_OWNER`，1010 为 `INVALIDATE`）。
- 每个单元可声明两个 owner 端点：`fold`（全量日志 → host fold 状态）与 `view`（fold 状态 → 客户端 wire 值）。agent/subagent 的纯 fold/view 端点注册在独立零出站激活 `fr-session-folds` 上：relay 持锁调用它们时不会等待持有生命周期锁（含跨线程 join）的有状态激活。缺 `view` 即 host-only 单元（`VIEW` 跳过、不发布变更帧）。
- inject：`session-persistence`（仅 cold-read 腿）。
- listen：无。

## 关键文件

- `src/projections.rs` — 服务面：注册（含 `fold`/`view` 端点引用）、state-of、update（承载 wire 值）、checkpoint、hydrate、view（逐行调 owner view）。
- `src/plugin_shell.rs` — dylib 壳：descriptor、激活期装配、cold-read 走 persistence 读面。

## 数据流与状态机

- 注册：registrant 在自身 setup 期注册投影单元并发放运行时 grant（D31）；注册记录入站 `caller_activation` 为 owner。
- 释放：`RELEASE_BY_OWNER`（ABI v8 `watch` 交付目标）按 owner 递减引用计数；共享 key 仍由其它 owner 持有，最后一个引用释放时移除 key 与 per-session cells。
- 删除失效：`INVALIDATE {id}`（fr-own，1010）移除该 id 的全部 fold/push cells 并返回 `{invalidated}`；TUI `METHOD_PERSISTED_DELETE` 成功后调用，防止已删会话的缓存标题/状态被继续服务或在新会话复用 id 时误作 seed。
- fold：`STATE_OF` 未命中 → 走 `session-persistence` 的 `PERSISTED_COLD_READ`，不直接碰磁盘；CHECKPOINT 物化同样走读面。
- view（dsh `wire.view` 语义）：`VIEW` 对每个 `ver` 匹配、且声明了 view 的单元调其 owner 端点；应答缺 `value` 键 = 拒绝该行（省略且不计入 `asOfSeq`）。**UPDATE 绝不回调 owner**——owner → relay → owner 是跨实例环，故 push 载荷自带 `view` 字段由 registrant 计算，relay 原样作为变更帧值发布。
- 静态 inject 只命名 persistence：未来注册者无法出现在静态注入表里，只能靠运行时 grant。

## 失败路径与不变量

- null host 必须 fail-closed 拒绝激活（fold 调用腿需要复制的 vtable）。
- 根配置单一来源：本 crate 不复制会话根解析逻辑，也不建立第二份词汇聚合。
- 拆分前后行为必须一致；selectors 不可漂移。
- 共享 key 的两个注册方必须一致声明 view（不一致拒绝共享），否则交付形状随激活顺序漂移。
- 注册期的 host-only 声明是永久语义：补齐 view 需要重新注册（`stateVersion` 变更或显式新声明）。
- UPDATE 水位单调：晚到 push 不得回退 `observed_seq`。若 fold 单元被并发冷读推进水位、而晚到 push 的 `state` 与当前 cell 完全一致，则该 push 是冗余幂等 no-op（返回成功、保留新水位）；携带**不同** state 的陈旧 push 仍严格拒绝（不静默丢真实转换）。该判例修掉子代理首回合 `inbox` 投影冷读/推送竞态导致 turn error 进而父流程挂起的缺陷。

## 测试与合约

- `cargo test -p fr-session-projections`。
- 主合约：`task-req-fr-session-projections-requirement.spec.md`（REQ-FR-SESSION-PROJECTIONS）。
