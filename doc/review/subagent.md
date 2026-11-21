# Subagent 子系统代码质量审核（fr-subagent / fr-subagent-acp）

- 审核对象：`crates/fr-subagent`（10 151 行源码：`manager.rs` 2498 / `manager_tests.rs` 1654 / `plugin_shell.rs` 1364 / `tools.rs` 770 / `outbound.rs` 630 / `domain.rs` 474 / `schema.rs` 473 / `descriptor.rs` 373 / `catalog.rs` 317 / `control.rs` 281 / `structured.rs` 275 / `projection.rs` 264 / `runtime.rs` 242 / `assistant_output.rs` 125 / `catalog_gen.rs` 119 / `wire.rs` 112 / `depth.rs` 93 / 其余）、`crates/fr-subagent-acp`（1658 行：`engine.rs` 661 / `plugin_shell.rs` 514 / `child.rs` 227 / `config.rs` 194 / 其余）
- 审核方式：**内联单遍全文阅读**（无 subagent，理由同 M06-M12）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/subagent/subagent/src/{manager,activation,depth,child-agent,index}.ts`、`packages/subagent/subagent-acp/src/{index,run}.ts`、`packages/subagent/tool-subagent/src/index.ts`、`packages/subagent/tool-subagent-control/src/index.ts`、`packages/bundle/base/cordis.patch.yml`）+ 跨 crate 调用链（`fr-agent-loop/src/{plugin_shell,session_reads}.rs`、`fr-tools/src/service.rs`、`fr-session/src/service.rs`、`fr-system-prompt/src/registry.rs`、`fr-schema/src/registry.rs`、`fr/src/assembly.rs`、`fr-wire/src/services.rs`、`~/project/dougong/crates/dougong-abi/src/lib.rs`）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍）
- 结论：**P0 为 0，P1 三条，P2 六条，P3 三条**

  这是目前审核过的模块里**移植精密度最高**的一份。`depth.rs` 与 dsh `depth.ts` 逐函数同构，连「持久 header 是单调下限、runtime 只能加深」这条最容易被简化掉的不变量都用两个独立函数（`delegation_depth_of` / `resolve_child_depth`）保住了；`manager.rs` 的 `Materialization` 拒绝面、`ActivationPool::reserve/release` 的 CAS-先加后减、`DeliveryInFlight` 的 RAII 标记（注释解释了它挡的是 2026-11-11 的 delegate exit race）、`finish_settlement` 的「投递先于 settled 标志」顺序——这几处的注释密度和论证质量在整个 M1 里都属于最高一档；`resolve_child_route` 把 dsh 的「route 变更且未显式指定 effort 则清空 effort」折叠成一个 `route_changed_clears_effort` 布尔，语义等价且更易测；`catalog.rs` 的 chunked list 投影、`structured.rs` 的作用域运行时、`descriptor.rs` 的 digest 快照都是干净实现；`fr-subagent-acp` 的 `engine.rs` 把 dsh `run.ts` 的 initialize → session/new → session/prompt → 取消四段折成同步轮询，`RunFailure` 的 `stage`/`category`/`cancelled` 三元组精确表达了 dsh 的固定事实诊断族。

  问题集中在一个**贯穿两 crate 的表格泄漏族**与两处**校验/身份缺口**。表格泄漏族在 M06/M10/M11 已记录三次，本轮再添**两处**（`roots` 与 ACP 的 `runs`），累计五处；两处缺口是「`assert_max_depth` 定义后零调用者因而 `maxDepth` 的非安全整数输入被静默降级」与「`is_delegated_child` 靠 resident 成员资格判定，冷恢复后的子会话丢失委派身份」。另有六条 P2，其中两条是同一个「行配置半读」的变体（`max-active-subagents`、`tool-name` 不生效）。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | `Seams` trait 把 18 个跨插件依赖收敛成一个可脚本化的面（`manager.rs:66-220`），使 `manager_tests.rs` 的 26 个测试全部在无 FFI 的情况下跑真实状态机——这是比 M06 的 `#![forbid(unsafe_code)]` 更进一步的测试性设计。`runtime.rs`（服务面）/`manager.rs`（状态机）/`tools.rs`（六个工具定义）/`outbound.rs`（wire 注册）四层职责零重叠；ACP 侧 `engine.rs`（协议机）/`child.rs`（传输）/`config.rs`（行配置）三段切分同样干净 |
| 2 错误处理与鲁棒性 | 3 | `SubagentError` 的 coded 拒绝面（`DEPTH_LIMIT`/`DUPLICATE_CHILD`/`UNAUTHORIZED`/`UNSUPPORTED_CAPABILITY`/`DRAIN_FAILED`…）与 dsh 的 `Error` 子类族一一对应；`drain_descendants` 聚合并继续、`deliver_settlement` 的三级降级（followup → steer → inject）都对。扣分于 P1-2：`assert_max_depth` 是唯一一处「写了校验器但零调用」的地方，而它挡的正是 `maxDepth: 1.5` 这类会静默变 `None` 的输入 |
| 3 并发与资源 | 2 | `ActivationPool` 的 `fetch_add`+回滚、`Activation.settled` 的锁内重读、`settle_child` 的「取快照 → 拿 child lock → 重读 → 判定」三段都对。扣分于 P1-1（`roots` 与 ACP `runs` 两张表只增不减；后者还与 P2-5 的悬挂面耦合） |
| 4 协议/序列化正确性 | 4 | `wire.rs` 的方法号与事件名字面量、`catalog.rs` 的 `EXTERNAL_CATALOG_VERSION`、`descriptor.rs` 的字段序、`assistant_output.rs` 的「最后一条非空 assistant 优先 / 流式累计次之 / 否则无」三段选择都与 dsh 逐字一致；`structured.rs` 的 schema 子集与 `fr-tools` 的 `json_schema` 同源语义 |
| 5 API 与类型建模 | 3 | `ConfiguredDepth { ProviderManaged, Numeric, HostDefault }` 三态精确表达 dsh 的 `number \| 'provider-managed' \| undefined`，且 `resolve_max_depth` 的映射表正确（`HostDefault → Some(config.max_depth)`）。扣分于 P2-2：`DepthPolicy` 是同义的第二套枚举（`manager.rs:367-373`），与 `ConfiguredDepth` 并存造成两处解析同一概念 |
| 6 可测试性 | 4 | 71 + 10 个测试，`manager_tests.rs` 用 `Seams` 假件覆盖了冷恢复、深度单调、catalog 分块、结算投递、中断授权矩阵五个面。扣分于 P1-1 的第二处（ACP `runs` 表无测试覆盖其增长）与 P1-3（冷恢复后的委派身份无测试） |
| 7 文档与一致性 | 2 | 大体优秀，但有两处**注释与实现不符**：`manager.rs:2222` 的「settled roots release with their map entry」而 `roots` 全仓零 `remove`；`plugin_shell.rs:56-62` 的 `RowConfig` 文档说它解析「the provider the `subagent` tool starts runs on」并列了三个字段，但 `max-active-subagents` 与 `tool-name` 两个 schema 键根本不在 `RowConfig` 里 |

## P1 三条

### P1-1 两张 per-session/per-run 表只增不减（「WeakMap → 显式回收」家族第五、六处）

**位置一**：`crates/fr-subagent/src/manager.rs:464`（`roots`）、`:2211-2224`（`pool_for` 的写入）

```rust
fn pool_for(&self, parent_id: &str) -> Arc<ActivationPool> {
    { /* resident scan */ }
    let mut roots = self.roots.lock().expect("roots lock");
    // Children of a non-resident root share the root's pool for the
    // manager's lifetime; settled roots release with their map entry.
    Arc::clone(roots.entry(parent_id.to_owned()).or_default())
}
```

`rg "self\.roots" crates/fr-subagent/src/manager.rs` 只有这一处写入与四处 `lock()` 读取，**零 `remove`**。注释承诺「settled roots release with their map entry」，实际永不释放。

dsh 的对应物是 `WeakMap`（`manager.ts:134`）：

```ts
/** Root identities retain their pool across child settlement without retaining dead roots. */
private readonly rootPools = new WeakMap<Agent, ActivationPool>()
```

「without retaining dead roots」正是 fr 缺的那一半。dsh 靠 `WeakMap` 的 key 是 `Agent` 对象、`Agent` 被回收即条目消失；fr 的 key 是 `String`，没有 GC 钩子，必须显式删。

**后果**：每出现一个新的顶层会话 id 就永久占一个 `BTreeMap` 条目 + 一个 `ActivationPool`（16 字节）。单进程长驻的 ACP/TUI 场景（每个 `session/resume` 产生新 id）会线性增长。虽然量小，但它是**同一族缺口的第五处**（M06 `prepared` / M10 `budgets` / M11 `overflow_retries`+`overflow_sessions`+`sessions` / 本轮 `roots`），且此处的注释明确承诺了回收。

**位置二**：`crates/fr-subagent-acp/src/plugin_shell.rs:217`（`runs.insert`）、`:269`（`stop` 的 `remove`）、`:280`（`dispose_all` 的 `take`）

```rust
state.runs.lock().expect("runs lock").insert(run_id.clone(), RunEntry { cancelled, child });
// ... worker thread runs the engine, emits EVENT_SETTLED, closes stdin, waits, terminates
```

worker 线程在 `EVENT_SETTLED` 之后**不删除自己的 `runs` 条目**；只有外部 `stop` 与 teardown `dispose_all` 删。而 `stop` 是**取消**路径（由 subagent manager 的 `interrupt` 或 `drain_descendants` 调），正常结束的运行不走它。

**后果**：一次成功的 ACP 委托永久留一个 `RunEntry`（含 `Arc<dyn Child>`，其 `handle` 是 `subprocess` 表里的一个 id），直到插件 teardown。`ShellState::debug` 的 `runs` 计数会单调增长。**与 M12 的 `subprocesses` 表完全同形**（那边也是 insert 之后只在 `dispose` 里 drain）——两 crate 同族。

**修法**：worker 线程在 emit `EVENT_SETTLED` 之后自行 `runs.remove(&run_id)`（用 `Arc<ShellState>` 而非 `&ShellState`，或给 worker 一个 `Weak<ShellState>`）；`roots` 则在 `finish_settlement` 里、确认某个 parent 已无任何 resident 后代时删除（需要一次 `resident.values().any(|a| a.parent_id == parent)` 的扫描，与 dsh 的 `WeakMap` 收回时机等价）。

### P1-2 `assert_max_depth` 定义后零调用者：`maxDepth` 的非安全整数输入未被拒

**位置**：`crates/fr-subagent/src/depth.rs:57-63`

```rust
pub const fn assert_max_depth(value: Option<u64>) -> Result<Option<u64>, String> {
    match value {
        None => Ok(None),
        Some(depth) => Ok(Some(depth)),
    }
}
```

函数体是恒等映射——`u64` 在类型层面就不可能负、不可能超 `MAX_SAFE_INTEGER`，所以函数本身**在 Rust 里无事可做**（注释也承认「`u64` cannot be negative; the -0 check has no Rust carrier」）。真正的校验必须发生在**wire 解码把 JSON 数字转 `u64` 的那一步**，而那里没有校验：

- `crates/fr-subagent/src/runtime.rs:86` — `max_depth: body.get("maxDepth").and_then(Value::as_u64)`
- `crates/fr-subagent/src/plugin_shell.rs` 的 `RowConfig::parse`（`:84-97`）— `value.as_u64()`

`serde_json::Value::as_u64` 对 `1.5`、`-1`、`1e400` 全部返回 `None`。于是：

- 模型调用 `subagent` 工具时传 `"maxDepth": 1.5` → `as_u64()` 返回 `None` → `max_depth: None` → **不限深度**（`resolve_child_depth(parent, None)` 永远成功）。dsh 会在 `assertSubagentMaxDepth` 里抛 `TypeError: subagent maxDepth must be a non-negative safe integer`（`depth.ts:36`）。
- 行配置里写 `"max-depth": -1` → 同样 `None` → `ConfiguredDepth::HostDefault`（`:88`），即**静默退化成默认值 1**，而 dsh 会在装配期拒绝。

即：`dsh` 的 `assertSubagentMaxDepth` 有 5 个调用点（`subagent/src/index.ts:246`、`:274`、`manager.ts:384`、`tool-subagent/src/index.ts:158`），fr 的对应物零调用点，且它的恒等函数体让「调用了」也不会有任何效果。

**修法**：在 `runtime.rs` 与 `RowConfig::parse` 的 `as_u64` 之前改用 `serde_json::Number` 的 `as_f64` + 整数检查（`fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&v)`），拒绝时给出 dsh 逐字文案；`assert_max_depth` 改成接收 `&Value` 并做上述检查，把它真正接到那两个解码点。这是 M07 记录过的「`as_u64` 把非整数/越界静默变 `None`」的**第二次**出现（第一次是 M04 的 `version: 5.5` 绕过 v4 门）。

### P1-3 `is_delegated_child` 的判据是 resident 成员资格，而 dsh 用的是 live lineage

**位置**：`crates/fr-subagent/src/manager.rs:629-640`

```rust
pub fn is_delegated_child(&self, session_id: &str) -> bool {
    let resident = self.resident.lock().expect("resident lock");
    resident.values().any(|activation| activation.child_id == session_id)
}
```

这个函数喂 `plugin_shell.rs:392-406` 的 `subagent:delegation` context provider：命中时组装 `SUBAGENT_DELEGATION_CONTEXT`（「You are a delegated subagent: your permission…」），未命中返回空串。

dsh 的注册机制不同（`subagent/src/child-agent.ts:204-209`）：

```ts
function applyChildOverrides(childCtx: Context, composition: ChildComposition): void {
  childCtx.systemPrompt.context({
    name: 'subagent:delegation',
    order: childCtx.systemPrompt.getContextOrder('SUBAGENT_DELEGATION'),
    text: SUBAGENT_DELEGATION_CONTEXT,
  })
```

`childCtx` 是**子 realm 自己的创建上下文**：这条 context 无条件注册在子 realm 的 system-prompt 注册表里。关键在 `applyChildComposition` 的调用点（`manager.ts:881-910`）：`setup` 回调被**同时**传给 `agents.resume`（冷恢复，`create === undefined`）与 `agents.create`（新建立）：

```ts
const handle = create === undefined
  ? await this.ownerCtx.agents.resume({ resumeSessionId: childId, ..., setup })
  : await this.ownerCtx.agents.create({ sessionId: childId, meta: create.meta, ..., setup })
```

而 `setup` 里 `applyChildComposition` 在所有 `create === undefined` 的臂上都会执行（`:896` 的 `if (inputs.composition.agentPreset === undefined) await applyChildComposition(...)` 在 `create` 分支之外）。即 dsh 的语义是：**只要该 realm 被激活（新建或恢复），子代理上下文就注册**，与内存里的 resident 表无关。

**后果**：`finish_settlement`（`:1243`）在子代理结算时 `resident.remove(&activation.child_id)`。此后：

- 该子会话若被 **resume**（ACP `session/resume`、headless `--session-id`），它是一个货真价实的 delegated child（持久 header 的 `origin: 'subagent'` 仍在，该字段由 `child-agent.ts:150` 在创建时写入），但 resident 表里没有它 → `is_delegated_child` 返回 `false` → **委派上下文指令不再组装**。子代理会以「顶层 agent」的语义运行（不执行「你的权限范围在创建时固定、无法从内部放宽、越权操作会被自动拒绝」这条指令），这是行为面的实质性偏差：模型可能反复重试被拒的越权操作，而这条指令存在的目的正是阻止那种重试。
- 反向：`drain_descendants`（`:1168`）也 `resident.remove`，所以被 drain 的子树同样丢失身份判定。

**修法**：改为读持久 header（`self.seams.observe(session_id)` 的 `header.origin == "subagent"`；该 seam 已存在，`header_depth`（`:611`）已示范同一读法），或 header 缺省时再回退到 resident 扫描。

### P2-6（原 P1-4，向下修正）`tool:subagent` 段文本是常量，与 dsh 的「按可见工具集动态组装」不同构

**位置**：`crates/fr-subagent/src/tools.rs:374-378`（文本）、`crates/fr-subagent/src/outbound.rs:579-596`（注册）

```rust
pub const fn delegation_section_text() -> &'static str {
    "Start independent delegations with `subagent` or `subagent_fork` together in one assistant \
message and continue useful work while they run."
}
```

dsh 的同一段文本是**按当前 scope 实际可见的 delegation 工具集**动态生成的（`tool-subagent/src/index.ts:371-381`）：

```ts
const visible = [...delegationTools]
  .filter(tool => runtimeCtx.tools.get(tool.name, context.scope) === tool)
  .map(tool => tool.name)
  .sort()
if (visible[0] !== toolName) return ''
const names = visible.map(name => `\`${name}\``).join(' or ')
return `Start independent delegations with ${names} together in one assistant message and continue useful work while they run.`
```

dsh 的测试钉住了四种形态（`tool-subagent.spec.ts:383-423`）：只有 `subagent` → `` `subagent` ``；只有 `subagent_fork` → `` `subagent_fork` ``；两者均在 → `` `subagent` or `subagent_fork` ``；工具被按名重命名（`toolName: 'other_delegate'`）→ `` `other_delegate` ``；`visible[0] !== toolName` 时**整段为空**（该实例不是字母序第一个，让位给第一个实例）。

fr 恒输出两个名字都在的那一版，且**没有 `visible[0] !== toolName` 的空串臂**。**但本项的实际可达面比 dsh 的测试矩阵窄**，必须如实缩小结论：

- 「只挂 `subagent`（不挂 fork）」这一档在 fr 当前装配下**不可达**：`outbound.rs:604` 无条件遍历 `tools::tool_registration_specs()`（`tools.rs:457-462` 同时含 `subagent` 与 `subagent_fork`），没有按 provider 或配置裁剪 fork 的路径。所以 `subagent_fork` 一定存在，常量文本的「两个名字都在」在当前装配下是**正确**的。
- 真实可达的两档：(a) `model_selection: false` 时 `list_subagent_models` 被跳过（`outbound.rs:606-610`），但这不影响 delegation 工具集；(b) **`tool-name` 行键不生效**（P2-1）使得「以 `other_delegate` 加载第二个实例」这条路本身走不通——两个实例都会注册 `subagent`，第二个必然撞 `fr-tools` 的 duplicate-name 而拒绝激活。所以 dsh 的「多实例、只有字母序第一个说话」这一档在 fr 里被 duplicate-name 拒绝替代了（fail-closed，不是静默错文本）。
- 因此本项的**净后果**降为：段文本与「实际注册集」之间没有交叉校验，一旦将来加了 fork 的可选挂载（dsh `sdk-minimal` 的形态），文本会立刻变成「诱导调用不存在的工具」。这不是当前缺陷，而是**结构性脆弱点**。

据此本项定为 P2：现状正确，是尚未暴露的结构性脆弱点。

## P2 六条（含原 P1-4 的向下修正）

1. **`max-active-subagents` 与 `tool-name` 两个 schema 键不生效**（`plugin_shell.rs:54-62` 的 `RowConfig` 只有 `provider`/`max-depth`/`model-selection` 三字段；`config.max_active` 硬编码 `8` 在 `:830`、`:1240`；工具名硬编码 `"subagent"` 在 `tools.rs:316`）。`fr-schema` 的 `subagent_row()`（`registry.rs:759-810`）声明了 `provider`/`tool-name`/`model-selection`/`max-depth`/`max-active-subagents`（以及 `agent-options` 等），其中两个无人读。相对 M10/M11/M12 的「整行丢弃」，本 crate 是**半读**：`provider`/`max-depth`/`model-selection` 真的生效。失效面：`max-active-subagents` 调小不生效（资源上限高于预期）；`tool-name` 改成 `other_delegate` 不生效（工具装不上，模型看不到）。四份 bundle 的 `fr-subagent` 行都写 `config: {provider: spawn}`（`crates/fr-config/src/bundles/*/fr.patch.yml`），所以今天生产配置不受影响。
2. **`DepthPolicy` 与 `ConfiguredDepth` 是同义两套**（`manager.rs:367-373` 与 `tools.rs:404-412`）。前者是 `Manager::resolve_max_depth(configured)` 的入参，后者是 `RowConfig` 的解析产物与 `assert_provider_configuration` 的入参。两者都表达「provider-managed / 具体数值 / 用宿主默认」，且映射函数各写一遍。建议合并成一个枚举，`Manager` 侧只保留 `resolve_max_depth(&self) -> Option<u64>`（该方法已存在于 `:673`，此刻是死代码的一半）。
   - **已修（Phase 17）**：删除 `DepthPolicy` 与零调用者的 `Manager::resolve_max_depth(DepthPolicy)`；三态解析收为 `ConfiguredDepth::resolve(host_max_depth)` 单一面，`runtime.rs` / `tools.rs::assert_provider_configuration` 两处消费者改走它。钉测 `the_single_depth_resolution_covers_every_policy`（回退 HostDefault 映射 → 红）。
3. **`RowConfig::parse` 对 `max-depth: null` 的处理与 schema 不一致**（`plugin_shell.rs:84`）：`value.get("max-depth")` 对显式 `null` 得到 `Some(Value::Null)`，落入 `Some(value)` 臂 → `value.as_u64()` → `None` → 返回 `max-depth must be a non-negative integer or "provider-managed"`。而 schema 的 `Union` 允许 `null`（`fr-schema` 的 union 投影对 `Option` 语义的 `null` 处理见 M01 记录）。这条路径只在用户显式写 `max-depth: null` 时触发，属 P3 级，但两处语义不一致值得记。
4. **`catalog.rs` 的 chunked list 无「块数上限」**（`catalog.rs` 全文；`control.rs` 的 `list_children`/`list_descendants` 消费）：dsh 的 `listChildren` 同样按 chunk 返回，但 fr 的 `Chunked list` 在 `list` 面（`runtime.rs` 的两个 listing 方法）没有把 chunk 数计入任何预算。当前无缺陷（chunk 大小固定、条目由 durable log 决定），但一个含数千子代理的父会话会让一次 `list_agents` 返回数百 chunk；建议在文档里注明「受 durable log 长度约束」。
5. **`fr-subagent-acp` 的 `engine.rs` 无整体运行超时**：`wait_response`（`:222-259`）的循环只靠 `check_cancel` 与 `sealed` 退出，没有 deadline。dsh 的 `run.ts` 同样靠 `AbortSignal`（由 caller 提供），但 dsh 的 caller（subagent manager 的 `interrupt`）有确定路径；fr 的 `stop` 只在 `runs` 表里命中才置 `cancelled`，而 `stop` 的调用方是 manager 的 `interrupt`——后者要求 `resident` 表命中（`manager.rs:973-985`）。若一次 ACP 运行在 manager 侧的 activation 已被 `drain_descendants` 删除（P1-1 的同一路径），`interrupt` 返回 `Ok(())` 且不做任何事，engine 的 `wait_response` 就会无限轮询（每 200 ms 一次跨插件 require）。记录为「双表不同步导致的悬挂面」，修 P1-1 时应一并考虑让 `stop` 走 run_id 而非依赖 activation 存活。
   - **已修（Phase 17，且缺陷定性被修正）**：根因不是「缺 deadline」——dsh 也没有整体超时，它靠 `cancelSettled` 让取消**直接结算** `aborted`（`run.ts:462-476`、`settleRunResult`）。fr 的 `check_cancel()` 只发 `session/cancel` 通知、从不返回，所以只要 manager 侧的 `interrupt` 落空（双表不同步）或子进程不合作，`wait_response` 就永远轮询。落修：`wait_response` 每轮在 `check_cancel` 后观察取消标志即返回 `RunFailure{cancelled:true}`（至多一个 200ms 读切片后结算）。钉测 `an_uncooperative_child_settles_aborted_on_the_flag_alone`（回退该分支 → 测试永久挂死，`timeout 45` EXIT=124）。

## P3 三条

1. **`parent_route` 的 request-header 读取是「最新一次」而非「创建时」**（`manager.rs:2183-2210`）：与 dsh `parentAgentOptionsForDelegation`（`child-agent.ts:64-70`）的「latest request header owns provider/model/effort」一致，**忠实移植**。记录为易误读点：子代理的 route 会随父会话的最新请求漂移，不是创建时快照。
2. **`SUBAGENT_DELEGATION_CONTEXT` 的测试只断言首尾串**（`domain.rs:317-330`）：`starts_with` + `ends_with` 而不是全文相等。dsh 侧无对应测试。建议改全文常量断言以防中段漂移。
   - **已修（Phase 17）**：该常量是模型可见措辞，属 PRD 22「不许手抄」范围。改由 `scripts/generate-tool-catalog.py` 从 `packages/subagent/subagent/src/child-agent.ts` 抽取到 `crates/fr-subagent/src/catalog_gen.rs`，`fixtures/verify.rs` 的 `--check` 钉住漂移；`domain.rs` 删手抄常量、`pub use` 生成常量，测试改全文 `assert_eq!`。钉测 `the_delegation_context_is_the_dsh_verbatim_text`（生成常量中段改一词 → 红；`generate-tool-catalog.py --check` 同轮 EXIT=1）。
3. **`manager_tests.rs` 占 1654 行（本 crate 的 16%）**，其中 `max_active: 8` 在 4 处硬编码（`:413`/`:453`/`:480`/`:499`）。与 P2-1 的「`max_active` 硬编码」是同一事实的测试侧投影；修 P2-1 时这些构造点会一起改。

## 主动撤回的初读误判（两条）

1. **`resolve_child_depth` 缺少 dsh 的 `RangeError`（safe-integer 溢出）臂**——不是缺陷。dsh 的 `childDepth = delegationDepthOf(parent) + 1` 在 `Number` 上可能超过 `MAX_SAFE_INTEGER`，故有 `RangeError`；fr 的 `parent_depth.saturating_add(1)` 在 `u64` 上不会溢出到非安全整数（`u64::MAX` 远大于 `2^53`，但 `header_depth` 的值域被 session header 的 JSON 数字约束在 `u64` 内，且 `delegation_depth_of` 取 `max` 后仍是有界值）。语义上 fr 的饱和加法是 dsh 的 `RangeError` 的更保守替代——不会静默给出错误深度，只是不报错。**不是缺陷**，但在极端输入下两边的诊断面不同，值得在文档注明。
2. **`assert_max_depth` 是死代码所以应删除**——方向反了。它的**函数体**在 Rust 里确实无事可做，但它代表的**校验义务**（拒绝非安全整数的 `maxDepth`）是真实的，缺的是接线点而非函数。见 P1-2 的修法。

## 覆盖声明（如实）

- **全文通读**：`manager.rs`（全部 2498 行，含 `Seams` 18 个方法、`ActivationPool`、`Activation`/`Resource`、`resolve_child_route`、`start_local`/`start_external`、`interrupt`/`send_message`、`descendants_progressing`/`external_settled`/`drain_descendants`、`settle_child`/`finish_settlement`/`deliver_settlement`/`capture_result`、`observe_tool_result`/`observe_error`/`observe_turn_end`、`list_children`/`list_descendants`、`interrupt_activation`、`assert_child_id_available`、`resolve_directory`、`capture_delegated_policies`、`header_depth`、`is_delegated_child`、`structured_runtime`、`pool_for`）；`depth.rs`（全文）；`domain.rs` 的错误族与 `SUBAGENT_DELEGATION_CONTEXT`；`plugin_shell.rs` 的 `RowConfig`/`setup`/`depth_context_text`/`delegation_context_text`/`structured_section_text`；`runtime.rs` 的 `start`/`resolve_max_depth`；`tools.rs` 的六个定义 + `depth_context_text` + `assert_provider_configuration` + `delegation_section_text`；`outbound.rs` 的 `register_contexts`/`register_tools`；`fr-subagent-acp` 的 `engine.rs`（全文，含 `run`/`run_inner`/`wait_response`/`pump`/`handle`/`check_cancel`/`answer_request`）、`plugin_shell.rs`（全文）、`child.rs`（全文）、`config.rs` 的 `Config::parse`。
- **按风险聚焦、未逐行**：`manager_tests.rs`（1654 行，读了测试名清单与 26 个场景的断言结构，未逐行通读每个 fake 的构造）；`schema.rs`（473 行，`fr-tools` 的 `json_schema` 已在 M09 全覆盖，本 crate 声明「与 tools 同源语义」，抽查三条后接受）；`structured.rs`（275 行，读了 `StructuredRuntime::new`/`observe_result` 与作用域注册，未逐行读 schema 校验的递归）；`catalog.rs`（317 行，读了 `CatalogEntry`/`EXTERNAL_CATALOG_VERSION`/chunk 折叠，未逐行读 `list_descendants` 的 lineage 展开）；`control.rs`（281 行）、`projection.rs`（264 行）、`descriptor.rs`（373 行）只读了接口与关键常量。合计未逐行约 3 600 行，占两 crate 的 30%。
- **探针**：**无**。本轮全部结论来自源码比对，P1-2/P1-3/P2-6 的证据是「dsh 与 fr 的同一函数对照」而非运行时实测。P1-1 的两处零 `remove` 由 `rg` 计数确定（`self.roots` 5 处命中全是 `lock`/`entry`，`runs` 3 处命中为 `insert`/`remove`/`take` 且 worker 无 `remove`）。**这一轮没有在真机上跑过任何 subagent 委托链**，故 P1-3 与 P2-6 的后果链条是推理而非实证，已在条目内如实标注为「行为面偏差」而非「已实证」。
- **生产树未改**：`git status --porcelain crates/` 为空；本轮未创建任何临时文件。
- **验证回执**：`cargo build -p fr-subagent -p fr-subagent-acp` EXIT=0；`cargo clippy -p fr-subagent -p fr-subagent-acp --all-targets -- -D warnings` EXIT=0（零警告）；`cargo test -p fr-subagent -p fr-subagent-acp` = 71 + 10 passed / 0 failed。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

3 条未修项全部处置完毕（Phase 0 盘点前已有 6 条修完、5 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-2 DepthPolicy 与 ConfiguredDepth 是同义两套枚举 | 已修（Phase 17） | `the_single_depth_resolution_covers_every_policy` |
| P2-5 fr-subagent-acp engine 无整体运行超时（双表不同步导致悬挂） | 已修（Phase 17） | `a_mid_flight_stop_settles_aborted_without_a_response`、`an_uncooperative_child_settles_aborted_on_the_flag_alone` |
| P3-2 SUBAGENT_DELEGATION_CONTEXT 测试只断言首尾串 | 已修（Phase 17） | `generated_subagent_catalog_matches_the_dsh_sources` |

<!-- review-status:end -->
