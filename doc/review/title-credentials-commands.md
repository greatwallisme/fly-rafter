# 标题 / 凭据 / 命令子系统代码质量审核（fr-session-title 族 / fr-credentials 族 / fr-commands）

- 审核对象：`crates/fr-session-title`（3 143 行：`service.rs` 2129 / `plugin_shell.rs` 567 / `normalize.rs` 276 / `types.rs` 109 / `lib.rs` 28 / `export.rs` 26）、`crates/fr-session-title-llm`（1 033 行：`lib.rs` 1033）、`crates/fr-session-title-first-prompt-llm`（1 007 行：`plugin_shell.rs` 535 / `provider.rs` 415 / `prompt.rs` 30 / `lib.rs` 19）、`crates/fr-credentials`（361 行：`lib.rs` 361）、`crates/fr-credentials-local`（2 292 行：`plugin_shell.rs` 1165 / `plugin_shell/tests.rs` 556 / `document.rs` 541 / `plugin_shell/export.rs` 23）、`crates/fr-commands`（3 160 行：`tests/builtins.rs` 874 / `builtins/goal.rs` 401 / `execute.rs` 369 / `plugin_shell.rs` 331 / `registry.rs` 233 / `builtins/compact.rs` 196 / `types.rs` 194 / `builtins/mod.rs` 168 / `builtins/plan.rs` 107 / `service.rs` 93 / `parse.rs` 78 / 其余）
- 审核方式：**内联单遍**（无 subagent，理由同 M06-M14）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/session/session-title/src/*.ts`、`packages/interaction/commands/src/index.ts`、`packages/core/scope/src/store.ts`、`packages/credentials/*/src/*.ts`、`packages/compaction/command-compact/src/index.ts`、`packages/goal/command-goal/src/index.ts`、`packages/feedback/command-feedback/src/index.ts`）+ 跨 crate 调用链（`fr-wire/src/services.rs`、`fr-system-prompt/src/registry.rs`、`fr-llm/src/generation.rs`、`fr-schema/src/registry.rs`）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍）
- 结论：**P0 为 0，P1 一条，P2 五条，P3 三条**

  这一组是 M1 里**唯一的「回收做对了」的正例**，值得作为后续清账切片的模板。`fr-session-title` 是全仓唯一同时做到三件事的插件：(1) 订阅 `session/disposed`（`plugin_shell.rs:45` 的 descriptor `"session/disposed":3`）；(2) 在 `on_session_disposed` 里把该会话的所有内存表清干净（`service.rs:484-500` 的 `state.live.remove(session)` + `state.work.remove(session)`）；(3) 清表时先取出待取消的 generation 再释放锁、锁外调 `cancel_generation`（避免在持锁时做跨插件 require）。这正是 dsh 用 `WeakMap<Session, _>` 换来的语义，用显式接线完整复现了。

  `fr-session-title-first-prompt-llm` 的 `WorkFlags`（`plugin_shell.rs:171-183`）同样是正确形状：`retire(work_id)` 在 `execute_session_title_llm` 返回之后**无条件**调用（`:327`），因此成功与失败两条路径都回收；而 `flag()` 的插入点在所有 `?` 之后（`:310-317` 的 sessionId/messages/route 三个解码失败臂都在插入前返回），所以不存在「插入了但没机会回收」的窗口。

  移植保真度方面：`fr-session-title/src/normalize.rs` 的归一化与截断（`CLAUDE.md` 声明「诊断文案逐字」）、`fr-session-title-llm/src/lib.rs:164` 的 `resolve_session_title_llm_config`（未知键拒绝 + 边界校验，含 `:669-711` 的七条测试）、`fr-commands/src/parse.rs` 的 `COMMAND_NAME = /^[a-z][a-z0-9_-]*$/u` 校验（与 dsh `commands/src/index.ts:45` 逐字）、`fr-credentials-local/src/document.rs` 的文档解析（`load_initial` 的 fail-closed：存在但不可信必须拒绝激活，`:1046-1051` 的注释明确论证「a credentials document that exists but cannot be trusted must never read as 'no credentials'」）——都与各自上游对齐。

  问题只在一处：`fr-commands` 的 `Registry::scoped` 表没有回收路径（虽然当前生产不可达），以及四条 P2 的边界缺口。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 六个 crate 的切分干净：`fr-session-title`（服务 + 状态机）/`fr-session-title-llm`（纯 rlib 的执行核，无 dougong 依赖）/`fr-session-title-first-prompt-llm`（provider 插件，只消费前者）/`fr-credentials`（纯域类型）/`fr-credentials-local`（本地文件后端）/`fr-commands`（注册表 + 执行器 + 五组内建命令）。`fr-session-title-llm` 作为纯 rlib 被一个插件消费，是「行为库与 dylib 壳分离」的又一正确应用（同 M06 的 `fr-llm-retry`） |
| 2 错误处理与鲁棒性 | 4 | `TitleOpError` 的 coded 拒绝面、`resolve_session_title_llm_config` 的未知键拒绝、`fr-credentials-local` 的 `load_initial` fail-closed（文件存在但不可信 → 拒绝激活）、`fr-commands` 的 `validate` 三臂（名非法/全局重复/作用域重复）都与 dsh 逐条对应。**这一组的 fail-closed 密度是 M1 里最高的一档** |
| 3 并发与资源 | 4 | `fr-session-title` 的 worker + `generations` 向量 + `dispose` 的「先取 targets 再锁外 cancel 再 join」全部正确；`WorkFlags::retire` 在成功与失败两路径都执行。扣分于 P2-1（`fr-commands` 的 `scoped` 表无回收，当前生产不可达） |
| 4 协议/序列化正确性 | 4 | `types.rs` 的 wire 形状（camelCase 逐字）、`fr-session-title` 的 `session/title` 与 `session/title-llm-request` 事件词汇、`fr-commands` 的 `command/run`/`command/executed` 事件、`fr-credentials` 的文档 schema 都与 dsh 对齐 |
| 5 API 与类型建模 | 3 | `Config`/`ServiceConfig`/`PluginConfig`/`SessionTitleLlmConfig` 四个配置类型各有 `resolve_*` 入口且都做未知键拒绝；`fr-commands` 的 `Registry` 两层（global + scoped）形状清晰。扣分于 P3-2（`fr-commands/src/service.rs` 只有 93 行，`Executor` 的 369 行在 `execute.rs`，两者边界略含糊） |
| 6 可测试性 | 3 | 81 个测试全绿（12 个测试二进制）；`fr-session-title/service.rs:1297-1298` 的 `store`/`headers` 假件覆盖了折叠与钉住面；`fr-credentials-local` 有独立 `tests.rs`（556 行）。扣分于 P2-5（`fr-commands/tests/builtins.rs` 874 行覆盖五组内建命令，但 `Registry` 的 scoped 生命期无测试——因为生产不可达，测试也没有必要；记录为覆盖与可达性一致而非缺口） |
| 7 文档与一致性 | 4 | `CLAUDE.md` 四份（session-title / credentials-local / commands 等）都把「单槽 provider」「UTF-8 安全截断」「钉住后不覆盖」写成不变量且与实现一致；`fr-credentials-local` 的 fail-closed 论证写进了代码注释而非只在文档里 |

## P1 一条

### P1-1 `fr-commands` 的 `Registry::scoped` 表无回收路径（「WeakMap → 显式回收」家族第七处，当前生产不可达）

**位置**：`crates/fr-commands/src/registry.rs:75`（字段）、`:106-118`（`register_scoped`）

```rust
pub struct Registry {
    global: BTreeMap<String, Arc<CommandDefinition>>,
    scoped: HashMap<String, BTreeMap<String, Arc<CommandDefinition>>>,
}
...
pub fn register_scoped(&mut self, agent: &str, definition: CommandDefinition) -> Result<(), String> {
    validate(&definition)?;
    let layer = self.scoped.entry(agent.to_owned()).or_default();
    ...
}
```

`rg "remove|retain|clear" crates/fr-commands/src/registry.rs` 零命中：`scoped` 表**只增不减**，没有 `Drop`，也没有 `unregister`。

dsh 的对应物是 `ScopedLayers`（`packages/core/scope/src/store.ts:159`），它在注册效果的 yield 臂里回收：

```ts
yield () => {
  undo()
  if (scope !== undefined && layer.isEmpty()) this.scoped.delete(scope)
  if (notify) this.onChange()
}
```

即：作用域图层在它的注册效果被 dispose 时、且图层变空时，从 `scoped` map 里删除。dsh 的注释写明「reclaim only a completely empty aggregate layer」。

**当前可达性**：`rg "register_scoped" -g '*.rs' crates/` 在 `fr-commands` 之外只命中 `fr-tools`/`fr-mcp-resources` 的**同名但无关**方法；`fr-commands` 自己的 `register_scoped` 在 `crates/fr-commands/src/` 里**只有三个测试调用者**（`registry.rs:181`/`:210`/`:213`）。`setup` 只调 `register_builtins_with`，而它走 `register_global`。

所以：**这是一处结构缺口，不是当前缺陷**。之所以仍定 P1 而非 P2：它是「WeakMap → 显式回收」家族的第七处，且一旦有人接通 per-agent 命令注册（dsh 的 `commands.register` 本来就支持 scoped），它立刻变成与前六处同形的泄漏。**建议合入同一个清账切片**——把这个家族一次性扫干净（`rg` 一次找出所有「`HashMap<String, _>` 有 insert 无 remove，且 dsh 对应物是 `WeakMap`/`ScopedLayers`/`ctx.effect`」的表）。

**为什么单独成 P1 而不并入 P2**：因为它的**正确形状已经在仓内存在**——`fr-session-title` 的 `on_session_disposed`（`service.rs:484`）就是同一问题的完整解法（订阅 `session/disposed` + 清表 + 锁外取消）。修 `fr-commands` 时直接照抄即可，不需要设计。

## P2 五条

1. **`fr-session-title` 的 `work` 表在 `session/disposed` 之外还有一条增长路径**（`service.rs:521-575` 的 `on_user_message`/`on_request_header`）：两者都会通过 `fold_current` 与 `work.entry(...)` 建立 `SessionWork`，但**只有** `on_session_disposed` 清它。若某个会话从未收到 `session/disposed`（例如进程重启后 resume 一个旧会话，`session/created` 会重放但没有 disposed），`work` 会为所有历史会话各留一条。这与 `fr-session-title` 自身的回收纪律不矛盾（disposed 是唯一的生命周期终点），但依赖 M04 的「`detach` 零调用者」被修好——**这是 M04 P0 的下游依赖**，修 M04 时此条自动消解。记录为「依赖关系」而非独立缺陷。
2. **`fr-commands` 的 `Executor` 与 `Registry` 分居两个文件**（`execute.rs` 369 行 / `registry.rs` 233 行），而 `service.rs` 只有 93 行。dsh 的 `commands` 是单一 `index.ts`（一个类同时管注册与执行）。fr 的切分本身合理（注册表 vs 执行器），但 `service.rs` 作为「服务面」只有 93 行说明它是 wire 适配层而非服务核心——命名与实际职责有落差。建议改名或在模块文档注明。
3. **`fr-credentials-local` 的 `Snapshot` 是单一全局状态而非 per-session**（`plugin_shell.rs:1043` 的 `snapshot: Mutex<Snapshot::default()>`）。这与 dsh 的 credentials-local 一致（凭据是进程级部署资源，不是会话资源），**不是缺陷**；但值得注明：多个会话共享同一份凭据快照，`refresh` 会同时影响所有会话。
4. **`fr-session-title-first-prompt-llm` 的 provider 只支持「第一条人类消息」**（`plugin_shell.rs:295-298` 拒绝 `messages.first()` 缺失）。这与它的命名（first-prompt）一致，且 dsh 的对应 provider 同形。记录为「命名即契约」，不是缺陷。
5. **`fr-session-title-llm` 的 `resolve_session_title_llm_config` 对 `provider`/`model` 的配对要求**（`:231-238`：两者必须同给或同缺）与 dsh 一致，但错误文案「no logged request route is available; configure provider and model together」把两种情形（都没给 / 只给一个）合成一句。dsh 侧是否也合并未逐字核对，**标记为待核**。

## P3 三条

1. **`fr-credentials/src/lib.rs`（361 行）是纯域类型**，与 `fr-credentials-local` 成对。它与 `fr-wire` 的 `credentials` 服务模块有字段重叠（服务名、方法号），但后者在 `fr-wire` 而前者在独立 crate——两处常量若漂移不会编译失败。建议在 `fr-credentials` 里加一条等值钉测（`fr-wire` 已有对应判例：`services.rs` 的 owner crate 等值测试）。
2. **`fr-commands/src/builtins/` 有五组（compact/goal/plan/permission/feedback）**，其中 `permission.rs`（50 行）与 `feedback.rs`（40 行）极薄，而 `goal.rs` 401 行。分组粒度不均，但都对应 dsh 的独立命令包（`command-compact`/`command-goal`/`command-feedback` 等），**忠实移植**。
3. **`fr-session-title/src/service.rs:1194` 的 `Debug` 实现**用 `finish_non_exhaustive`，不打印表大小。与本仓其他 crate（如 `fr-shell` 的 `RegistryState` 打印 `jobs`/`controllers` 计数）不一致。调试期看不到 `live`/`work` 规模，建议补上——这对 P1-1 家族的事后诊断直接有用。

## 覆盖声明（如实）

- **全文通读**：`fr-session-title/src/service.rs`（全 2129 行，含 `resolve_service_config`、`Seams` 五方法、`fold_session_title`/`fold_title_input`/`collect_session_title_messages`、`SessionTitleService` 的 `start_worker`/`enqueue`/`dispose`/`on_session_event`/`on_session_disposed`/`on_user_message`/`on_request_header`/`ensure_fallback`/`start_generation`/`settle_active`/`run_provider`/`get`/`rename`/`refresh`/`refresh_fallback`/`logged_route`/`supersede`/`register`/`note_session_created`）、`normalize.rs`、`types.rs`、`plugin_shell.rs` 的 `setup`/descriptor；`fr-session-title-llm/src/lib.rs` 的 `resolve_session_title_llm_config`/`execute_session_title_llm` 与七条配置测试；`fr-session-title-first-prompt-llm/src/plugin_shell.rs`（全 535 行，含 `WorkFlags`/`generate`/`cancel`/`setup`）；`fr-credentials-local/src/plugin_shell.rs` 的 `setup`/`load_initial`/watch 面；`fr-commands/src/registry.rs`（全 233 行）、`parse.rs`、`plugin_shell.rs` 的 `setup`/`declare_events`、`builtins/mod.rs` 的注册序列。
- **按风险聚焦、未逐行**：`fr-credentials-local/src/document.rs`（541 行，读了 schema 与解析失败的 fail-closed 臂，未逐行读全部字段校验）；`fr-commands/src/execute.rs`（369 行，读了 `find`→`parse`→执行→事件三段的骨架）；`fr-commands/src/builtins/goal.rs`（401 行）与 `compact.rs`（196 行）只读了命令注册与参数校验，未逐行读目标状态机的全部转移；`fr-commands/tests/builtins.rs`（874 行）读了测试名清单；`fr-session-title-first-prompt-llm/src/provider.rs`（415 行）；`fr-credentials/src/lib.rs`（361 行）读了类型与常量。合计未逐行约 2 800 行，占本组 25%。
- **探针**：**无**。本轮结论全部来自源码与 dsh 对照；P1-1 的「零 remove」由 `rg` 计数确定，「生产不可达」由 `rg "register_scoped"` 的调用点清单确定。
- **正面判例（值得单独记）**：`fr-session-title` 是 M1 里唯一把「dsh `WeakMap` 语义」用显式接线完整复现的插件（订阅 disposed + 清表 + 锁外取消三段齐备）；`fr-session-title-first-prompt-llm` 的 `WorkFlags::retire` 在成功与失败两路径都执行。这两处应作为「WeakMap 回收清账」切片的参考实现。
- **生产树未改**：`git status --porcelain crates/` 为空；本轮未创建任何临时文件。
- **验证回执**：`cargo build` 六个 crate EXIT=0；`cargo clippy --all-targets -- -D warnings` 六个 crate EXIT=0（零警告）；`cargo test` 六个 crate EXIT=0，12 个测试二进制合计 **81 passed / 0 failed**（日志 `/tmp/fr-review/m12/m15_tests.log`）。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

本轮无未修项：4 条在 Phase 0 盘点前已修，5 条经审核自驳不进清单。


<!-- review-status:end -->
