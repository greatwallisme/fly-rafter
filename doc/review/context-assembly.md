# 上下文装配子系统代码质量审核（fr-system-prompt / fr-attachment / fr-compaction）

- 审核对象：`crates/fr-system-prompt`（7965 行：`registry.rs` 1678 / `service.rs` 1458 / `instructions/state.rs` 1162 / `instructions/render.rs` 988 / `instructions/files.rs` 746 / `instructions/config.rs` 481 / `interpolate.rs` 435 / `plugin_shell.rs` 318 / `tool_order.rs` 252 / 其余）、`crates/fr-attachment`（4580 行：`request_image_pipeline.rs` 1001 / `store.rs` 765 / `plugin_shell.rs` 736 / `local.rs` 642 / `admission.rs` 418 / `normalize.rs` 309 / `file_store.rs` 257 / `limits.rs` 216 / 其余）、`crates/fr-compaction`（14176 行：`plugin_shell.rs` 4544 / `region.rs` 1859 / `config.rs` 1435 / `spill_policy.rs` 1061 / `engine.rs` 914 / `spill_cleanup.rs` 728 / `llm_face.rs` 523 / `tool_pairing.rs` 518 / `pruner.rs` 450 / `spill_local.rs` 438 / `types.rs` 419 / `summarizer.rs` 283 / 其余）
- 审核方式：**内联单遍全文阅读**（无 subagent，理由同 M06-M10）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/core/system-prompt/src/index.ts`、`packages/context/agent-instructions/src/{config,digest,files,index,render,state}.ts`、`packages/attachment/attachment/src/{index,types}.ts`、`packages/attachment/attachment-local/src/{index,store,request-image,compression-limiter}.ts`、`packages/compaction/compaction-basic/src/{index,region}.ts`）+ 跨 crate 调用链（`fr-schema/src/registry.rs`、`fr-tools/src/service.rs`、`fr/src/assembly.rs`、`fr-wire/src/services.rs`、`~/project/dougong/crates/dougong-dylib/src/lib.rs`、`~/project/dougong/doc/research/dougong-design.md`）+ 两个可执行探针（`/tmp/fr-review/m11/system_prompt_config_probe.rs`；`crates/fr-attachment/src/local.rs` 的临时 `limiter_probe` 单元测试，验证后删除）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍）
- 结论：**P0 一条，P1 四条，P2 五条，P3 三条**

  行为库的移植保真度很高。`interpolate.rs` 的 `interpolate`/`render_prompt`/`render_context_sections`/`join_context_sections` 与 dsh `system-prompt/src/index.ts` 逐条同构——含 `GROUP_AT = /^\{\{([^{}]*)\}\}/` 的「内层大括号即不完整组」判定、孤立 `{{` 按字面 prose 保留、已替换值不再扫描、四条诊断文本逐字，且**正确使用 `utf16_prefix` 按 UTF-16 码元截断诊断前缀**（M07 建立的移植规则在此处执行到位）；`tool_order.rs` 的 `validate_tool_order`/`order_tools` 与 dsh 逐条一致（含 `knownNames` 预限制宇宙、`rest` 按名插入、未注册名复数化文案、provider 返回保留名即失败）；`registry.rs` 的 section/context 排序（`order.total_cmp` 再按 `compare_names` 的 UTF-16 码元序）、`complete` 单例门、`suppress` 后仅保留 `required` 的两段式后处理、`refresh_context` 的 splice 语义全部对位；`instructions/state.rs` 的 `reconcileInstructionContext` 是最复杂的一段（分组探针、整组回滚、trimmed 摘要去重、元数据快路径、`pushRemoval`、`baseline`/`authority` 双源折叠），逐行对照 dsh 后确认语义等价；`instructions/render.rs` 的 `truncate_utf8`（回退到前导字节）、`escape_instruction_frame_body`（`</system-reminder>` → `<\/system-reminder>`）、`marker_text`/`build_instruction_text` 的预算阶梯与 dsh 逐字；`fr-attachment` 的 `descriptor`（请求图片身份摘要）字段顺序与 JSON 拼写与 dsh 逐字、测试钉住固定 digest、`write_cached`（0600 scratch + rename + finally 清理）同构、`file_leaf_name`/`ensure_file_reference` 的路径穿越防护完整（`..`/`.`/分隔符均被改写成 `file` 且与 `reference.name` 严格比对）；`fr-compaction` 的 `compact-now` 维护窗口处理（BEGIN 失败映射 busy、POLL 仲裁 cancelled 优先、END 在所有路径后调用）与 `spill` 两腿 enter/exit 词汇都与 dsh 对位。

  问题集中在一处**配置投递缺口（M10 同源，且本轮是三 crate 同犯）**与一处**实证死锁**：

  **(1) P0：三个插件都收到配置行却整体丢弃。** dougong ABI v7 起 `setup` 收到 loader 行 `config`（`dougong-dylib/src/lib.rs:2820-2827`），但 `fr-system-prompt`（`plugin_shell.rs:131-154`）、`fr-attachment`（`:290-313`）、`fr-compaction` 的部分配置面都校验后丢弃。`fr-system-prompt` 的探针实证：行配置 `{"include-harness-identity":false}` 下 identity section 仍然组装。**`fr-compaction` 是唯一真正读配置的（`resolve_config(&config_value)`）**，所以 P0 严格落在前两个 crate。

  **(2) P1：`CompressionLimiter::run` 在持有队列锁时进入 condvar 等待，第三个并发图片保存必死锁。**已用临时单元测试实证（`DEFAULT_IMAGE_COMPRESSION_CONCURRENCY = 2`，三线程并发 → 2 秒内无完成）。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件模型 | 3 | 三 crate 职责清晰、dylib 壳与域分离干净；扣分于「配置行即装配事实」在 system-prompt/attachment 上失效 |
| 2 安全语义与 fail-closed | 3 | 附件路径穿越防护完整（`file_leaf_name` + 严格比对）、`06/0400` 权限、`ensure_durable_directory` 逐级 fsync 都对；扣于 `max-image-bytes`/`max-bytes` 等准入上限被丢弃（用户收紧限制无效） |
| 3 错误处理与鲁棒性 | 3 | 诊断文本逐字且 fail-closed；扣于 `maintenance_end` 失败后无 RAII 关闭、`pending spill lock`/`budget lock` 的 `expect` 在 FFI 栈内 |
| 4 并发与资源 | 1 | **`CompressionLimiter` 死锁（P1，已实证）**；三处 per-session 表（`overflow_retries`/`overflow_sessions`/`sessions`）只增不减 |
| 5 协议与 wire 一致性 | 4 | 方法表/事件名/词汇与 `fr-wire` 等值钉测；请求图片 descriptor 的 digest 固定 |
| 6 可测试性 | 3 | `instructions/*` 的 MemoryFs 测试覆盖扎实（含回滚/去重/快路径）；但**没有任何测试用非默认 config 驱动 `extern "C" fn setup`**（与 M10 同一盲区），且 `CompressionLimiter` 零并发测试 |
| 7 文档与一致性 | 3 | 模块文档质量高（多数写明 dsh 对位与结构差异）；扣于 `fr-system-prompt/CLAUDE.md` 与 `fr-attachment/CLAUDE.md` 都写着「dylib 无 config 通道」这一已失效前提 |

---

## 问题清单

### P0

**1. `fr-system-prompt` 与 `fr-attachment` 收到配置行后整体丢弃，`RegistryConfig`/`InstructionConfig`/`AttachmentConfig` 全部走默认值**

- 位置：
  - `crates/fr-system-prompt/src/plugin_shell.rs:131-154`（`setup` 只用 `validate_plugin_config`，随后 `ShellState::try_new(seam)` 内部 `RegistryConfig::default()` + `InstructionConfig::base_patch()`，见 `:62-77`）
  - `crates/fr-attachment/src/plugin_shell.rs:290-313`（`setup` 校验后调 `ShellState::new()`，其内部 `AttachmentConfig::with_defaults()`，见 `:236-243`）
- dsh 对位：`packages/core/system-prompt/src/index.ts:430-437` 的 `static Config` 声明全部键并由构造函数读取（`config.includeHarnessIdentity`、`config.personaPrefix`、`config.toolOrder` 等）；`packages/attachment/attachment-local/src/index.ts:147-161` 的 `static Config` 同样全部生效。
- 声明面：`fr-schema/src/registry.rs:1345-1372` 为 `fr-system-prompt` 声明了 `include-harness-identity` / `include-runtime-context` / `project-root-markers` / `max-bytes` / `max-source-bytes`；`:1398-1430` 为 `fr-attachment` 声明了 `home` / `max-image-bytes` / `max-images-per-message` / `max-message-image-bytes` / `max-image-pixels` / `max-image-dimension`。**声明齐全、校验通过、运行时全部忽略。**
- **实证**（`/tmp/fr-review/m11/system_prompt_config_probe.rs`，经真实 `DOUGONG_PLUGIN_EXPORTS.setup` + `call(METHOD_ASSEMBLE)`）：
  ```
  row_says_identity_off=true; harness:identity still present = true
  identity sentence present = true
  ```
- 失败场景（两条，方向不同）：
  1. **收窄失效（安全向）**：用户 patch 写 `max-image-bytes: 1048576`（1 MiB）限制模型/客户端提交的图片体积。`fr-attachment` 校验通过（整数 ≥1），`AttachmentConfig::with_defaults()` 仍是 `20 MiB`（`limits.rs:12`）。1 MiB 的准入约束不生效，20 MiB 的门照旧。
  2. **扩容失效（功能向）**：用户写 `max-bytes: 262144` 想让 AGENTS.md 预算从 64 KiB 提到 256 KiB。`InstructionConfig::base_patch()` 的 `max_bytes = 65_536`（`config.rs:164`）不变，`compose` 的 `if config.max_bytes <= 0` 门与 `compose_budget` 都读默认值。用户的指令文件被静默截断。
  3. **展示向**：`include-harness-identity: false`（探针场景）或 `persona-prefix` 覆写不生效，模型看到的仍然是默认身份句。
- 修法：两个 `setup` 都改用 `RowConfig::parse` 形态（`fr-tools`/`fr-session`/`fr-subagent`/`fr-compaction` 已建立该先例），把解析结果交给 `RegistryConfig`/`InstructionConfig`/`AttachmentConfig`；字段缺席时才回落默认。同时改写 `crates/fr-system-prompt/CLAUDE.md` 与 `crates/fr-attachment/CLAUDE.md` 里「dylib 无 config 通道」的表述。

---

### P1

**2. `CompressionLimiter::run` 在持有 `state` 锁时等待 condvar，三个并发图片保存即死锁（已实证）**

- 位置：`crates/fr-attachment/src/local.rs:76-96`（`run`）、`:98-105`（`wait_turn`）、`:126-137`（`release_next`）。
- 机制：`run` 先 `lock(&self.state)`，若 `state.active >= concurrency` 就 `state.queue.push_back(...)` 然后**在仍持有 `state` 守卫的情况下**调用 `wait_turn(&slot.0, &slot.1)` 阻塞；被唤醒后执行 `state = lock(&self.state)`——但 `release_next`（`:126`）自己需要 `lock(state)` 才能 `wake(next)`。因此：前两个任务占满 `active == 2`，第三个线程在 `wait_turn` 里睡着但**从未释放 `state` 锁**；第一个任务完成时 `release_next` 卡在 `lock(state)` 上，永远无法唤醒第三个线程 → 三方全部挂死。
- dsh 对位：`packages/attachment/attachment-local/src/compression-limiter.ts:29-51` 是纯 JS 单线程实现，`waiting` 数组存续体、`active` 递减后 `this.waiting.shift()?.()` 直接调用，**没有锁、没有 condvar**，因此不存在该结构。fr 的同步物化是必要的（Rust 多线程），但把等待放进了临界区。
- **实证**（临时单元测试，已删除）：
  ```
  limiter = CompressionLimiter::new(2); 三个线程各 run(|| sleep(120ms); Ok(i))
  → "deadlocked or stalled: timed out waiting on channel"（2.0s）
  ```
- 触发面：`DEFAULT_IMAGE_COMPRESSION_CONCURRENCY = 2`（`limits.rs:29`）。`save_image`（`local.rs:335`）与 `save_images` 的逐项 `prepare_image_file`（`:356-358`）都走 `compression.run`。OMS 场景是「一条消息带 3 张图」——`fr-tools` 的 `read_image`/请求图片路径并发触发即命中。这是**生产默认可达**的死锁，不是理论窗口。
- 修法：把等待移出临界区——`drop(state)` 之后再 `wait_turn`，唤醒后重新取锁并递增；或改用 `tokio::sync::Semaphore`/`parking_lot::Condvar` 加显式 `state` 释放点。必须补一条「并发 3、concurrency 2、有界时间完成」的钉测。

**3. `fr-compaction` 的三处 per-session 表只增不减，dsh 对应物全是 `WeakMap`**

- 位置：`crates/fr-compaction/src/plugin_shell.rs:447`（`overflow_retries: HashMap<String, u32>`）、`:450`（`overflow_sessions: HashSet<String>`）、`crates/fr-system-prompt/src/service.rs:370`（`sessions: HashMap<String, SessionState>`）。
- dsh 对位（三处全是弱引用，随 session 对象回收而蒸发）：
  - `packages/compaction/compaction-basic/src/index.ts:135` `overflowAgents = new WeakMap<Session, Agent>()`
  - `packages/context/agent-instructions/src/index.ts:88-108` `instructionVersions`/`baselinePreparations`/`stepTouches` 三个 `WeakMap`
- fr 现状：
  - `overflow_retries` 只在 `handle_status` 的 idle 分支与 `handle_session_event` 的 `assistant/message` 分支删除（`:1280`、`:1301`），而插入点在每次 overflow 恢复（`:1411`、`:1428`）。**没有 session 关闭/销毁的清理钩子**——`session/disposed`（M04 记录的唯一下线事件）在 `fr-compaction` 里零订阅。
  - `overflow_sessions` **只有 `insert`（`:1348`）一次写入，全仓无任何 `remove`/`clear`**——严格单调增长。
  - `fr-system-prompt` 的 `sessions`（`compose` 的 per-session 状态）同样只有 `entry(...).or_default()`（`:804`、`:898`），无删除。
- 失败场景：长跑的服务进程（headless 常驻、ACP/SDK 宿主）里每开一个会话就多一条记录，永不释放。`overflow_sessions` 是 `HashSet<String>`，一个 36 字节的 UUID 加开销约 60-80 字节；一万个会话约 700 KB，十万个约 7 MB，且**语义上还有害**：`handle_session_event` 用 `overflow_sessions.contains` 判定是否重置 `overflow_retries`；一个早已销毁的会话 id 若被复用（resume/新建同名），会命中陈旧的 overflow 标记并清掉一个本不该清的计数器（当前 UUID 不复用所以不可达，但这是「靠 id 永不复用」维持的不变量，与 M08 记录的 `step_recovery` 同型）。
- 修法：订阅 `session/disposed` 并清理三处条目（`fr-compaction` 的 descriptor 增加 listen，`fr-system-prompt` 同理）；或接入 M04 修复后的统一会话生命周期钩子。这是 M06（`prepared` 表）、M10（`budgets` 表）之后**同一机制的第四次出现**，建议单独立一个「dsh WeakMap → fr 显式回收」的清账切片，一次性扫全仓 `HashMap<String, _>` 的 per-session 表。

**4. `compact-now` 的维护窗口没有 RAII 关闭，任何 `panic` 或 `maintenance_end` 失败都会把会话的空闲准入永久占住**

- 位置：`crates/fr-compaction/src/plugin_shell.rs:711-769`（`serve_compact_now`）、`:603-606`（`MaintenanceWindow` 无 `Drop`）。
- 现状：`maintenance_begin` 成功后，`serve_compact_now` 依赖顺序执行到 `:761` 的 `maintenance_end(...)?`。中途有三类提前退出：
  1. `run_manual_compaction` 内部 `panic`（该函数链上有 `expect`：如 `pending spill lock`、`budget lock`、`mint` 失败）；
  2. 第二次 `maintenance_poll` 的 `?`——不，这里用 `unwrap_or(false)` 容错；但 `maintenance_begin` 之后任何 `return Err` 之前的路径都必须经过 `:761`；
  3. `maintenance_end` 自身失败 → `?` 把 `Err` 传给调用者，但**窗口在服务侧仍处于打开状态**，注释（`:759-760`）自己说「a close refusal would strand the idle admission (an fr bug) and fails loudly」。
- dsh 对位：`packages/compaction/compaction-basic/src/index.ts:389-390` 用 `agent.runMaintenance(async (agentSignal) => {...})`——窗口的开与关由 agent 侧 `try/finally` 保证，调用方无从遗漏。
- 失败场景：手动 `/compact` 时摘要调用 LLM 失败并在 `run_manual_compaction` 里触发一个 `expect` panic。panic 在 `unsafe extern "C" fn call` 栈内会被内核 `catch_unwind` 捕获（dougong A4），但 `maintenance_end` 从未执行——该会话的 `METHOD_MAINTENANCE_BEGIN` 从此恒答 busy，用户再也无法手动压缩，且 `agent` 侧的空闲判定认为「维护中」，后续自动压缩也被拒。只有进程重启才能恢复。
- 修法：给 `MaintenanceWindow` 加 `Drop`（Drop 里调 `maintenance_end` 并 `log_warn` 失败），或用一个 `catch_unwind` + `finally` 形态的作用域守卫。补一条「事务 panic 后窗口已关闭」的钉测（用可注入的 panic 摘要器）。

**5. `spill` 两腿的 `pending_spill` 与 M10 的 `budgets` 同构：enter 插入、仅 exit 移除，`ExecReply::Final`（enter 终局）路径必定泄漏**

- 位置：`crates/fr-compaction/src/plugin_shell.rs:462`（`pending_spill`）、`:892-898`（enter 插入）、`:920-929` 与 `:996-1005`（两个 exit 腿移除）。
- 机制：与 M10 `fr-guard-timeout` 的 `budgets` 完全同构。`fr-tools` 的 `mount_post_execute`/`mount_dispatch_log` 在 enter 腿收到 `Final` 时不发 exit 帧；`fr-compaction` 的 enter 腿已经把 `SpillEnterFacts`（含 `agent`/`name`/`call_id`/`content: Vec<ContentBlock>`）插入表里。
- 与 M10 的差异（这使它比 M10 那条更严重）：`SpillEnterFacts.content` 是**完整的结果内容块**，不是 `f64`。一条带大工具输出的调用被 enter 腿短路时，泄漏的是整个结果载荷（可能数十 KB）。且 `spill` 端点注册在 `post-execute` **与** `dispatch-log` 两个阶段（`:572-585`），后者由 PTC 桥的每次子派发触发。
- 失败场景：一个 execute 阶段监听器对某类调用返回 authored final（当前装配下无，但 `tools` 的 register-listener 是公开扩展点），该调用仍需走 post-execute；`fr-tools` 的 `mount_post_execute` 若在 enter 腿收到 `Final`（同样存在该分支）就跳过 exit，`fr-compaction` 的 `pending_spill` 留下整份内容块。PTC 场景下每条 `run_code` 子派发都走 dispatch-log 腿，量级更大。
- 修法：与 M10 P1-4 同一修法——`fr-tools` 的 `mount_post_execute`/`mount_dispatch_log` 在 `Final` 分支补发补偿 exit 帧，或 `fr-compaction` 给表加 TTL/上限。**建议与 M10 的 `budgets` 合并成一个「enter-leg-final 补偿帧」切片**，因为根因在 `fr-tools` 一侧。

---

### P2

**6. `maintenance_end` 的失败被 `?` 上抛，但窗口的语义要求「无论结果如何都关闭」** **已修（2026-11-20 Phase 16）**：`serve_compact_now` 把关闭失败改送 warn sink、`outcome` 原样返回（成功臂仍回结果、失败臂仍回原分类），钉测 `a_window_close_refusal_preserves_the_committed_result` / `a_window_close_refusal_never_shadows_the_failure_class`。原摘要：`serve_compact_now` 的 `:761` 用 `?`，若 END 本身失败，返回给调用者的是「maintenance window close failed」而不是压缩结果。dsh 的 `runMaintenance` 把关闭失败与任务结果分开处理。这与 P1-4 同源（RAII 缺失），但单独记录：即使加了 Drop，END 失败时的诊断通道也需要区分「压缩成功但关闭失败」与「压缩失败」。属 P1-4 的修法细节。

**7. `fr-system-prompt` 的 `format_section` 按位置替换占位符，模板字面量含大括号时会错位**——`instructions/render.rs:321-345` 的 `format_section(template, args)` 顺序消费 `{...}` 组。当前所有模板（`prompts.rs` 生成的十四个）都只有一个到三个占位符且无字面大括号，测试也覆盖了固定形态，所以**今天不可达**。但注释自称「every template is a generated constant whose groups the call sites match one-for-one」，而生成器（`scripts/extract-prompts`）并不校验「dsh 模板正文里不能出现字面 `{`」。一旦 dsh 上游在 `Instructions from:` 之类的句子里加一个 `{`，fr 会把后续正文当占位符吞掉。建议生成器加一条断言：每个模板的 `{...}` 组数等于声明的参数个数，且所有组名都在白名单内。

**8. `fr-attachment` 的 `resolve_home` 忽略 `FR_HOME`，与 `fr-system-prompt` 的同名函数不一致**——`local.rs:31-42` 的实现是 `configured` → `$HOME/.fly-rafter`，而 `fr-system-prompt/src/instructions/config.rs:71-87` 的 `resolve_root` 支持 `FR_HOME` 环境覆盖。PRD 6.4 与决策 40 规定「`FR_HOME` > `~/.fly-rafter`」，`fr-config::resolve_home` 也是该判例。后果：`FR_HOME=/tmp/fr-home` 时，system-prompt 从 `/tmp/fr-home/AGENTS.md` 读全局指令，而附件存在 `$HOME/.fly-rafter/attachments`——两个子系统对「harness home」的定义分叉。`ShellState::new()` 目前恒传 `home: None`（P0 的连带），所以该分叉当前被 P0「掩盖」了；P0 修好后 `home` 键会生效，但环境变量那条路径仍然分叉。建议统一走 `fr-config::resolve_home`。

**9. `fr-attachment` 的 `CompressionLimiter::run` 在 `concurrency == 0` 时直接执行任务，但 `validate()` 已拒绝 0**——`local.rs:80-82` 的 `if self.concurrency == 0 { return task(); }` 是防御臂，而 `AttachmentConfig::validate`（`limits.rs:161-169`）拒绝 `0`。两处不一致：validate 保证非零，run 仍留 0 分支。属死代码（与 M08 记录的 `ChannelError::Closed` 同型），建议删除该分支或在 `CompressionLimiter::new` 里 `debug_assert!(concurrency > 0)`。

**10. `fr-compaction` 的 `overflow_retries` 在 `open_session` 失败时不回滚**——`:1348` 先 `overflow_sessions.insert(...)`，然后 `:1349` `open_session(...)?`；若读失败直接返回 `Err`，`overflow_sessions` 已留下该会话 id 而 `overflow_retries` 没有对应条目。下一次同会话的 request-error 会看到「已在 overflow 集合里」但计数为 0，行为正确（计数从 0 起），所以不是缺陷；但插入点应在所有可能失败的步骤之后。属整洁性建议。

---

### P3

**11. `fr-system-prompt` 的 `RegistryConfig`/`InstructionConfig` 用 `serde(rename_all = "camelCase")`，而 schema 声明 kebab 键**——`registry.rs:190-215` 与 `instructions/config.rs:137-156` 的 serde 面是 camelCase（`includeHarnessIdentity`），`fr-schema` 声明的是 kebab（`include-harness-identity`）。当前两者不相遇（P0 让行 config 失效），但 P0 修好后必须加一层 kebab→camel 转换，否则 `serde_json::from_value` 会全部落空。**这是 P0 修法的必做项**，记录为 P3 是因为它不独立成缺陷。

**12. `fr-system-prompt` 的 `prompts.rs` 是生成物，但 `PLAN_MODE_SECTION` 混在其中**——`prompts.rs` 头注释声明「@generated by scripts/extract-prompts」，而 `PLAN_MODE_SECTION`（`:151-155`）的注释写「dsh bundle/base cordis.patch.yml plan-mode `section` block (verbatim)」，来源是 bundle YAML 而非 TS 源。生成器是否覆盖 YAML 来源未在文件里说明；若不同步，`--check` 门会把它当作 TS 抽取物比对。建议在生成器里显式区分两类来源。

**13. `fr-compaction` 的 `overflow_sessions` 用 `HashSet<String>` 而非 `HashMap<String, ()>`/`IndexSet`**——纯风格，不影响行为。略。

---

## 审核方法说明

- **覆盖声明**：约 26.7k 行按风险聚焦通读。`fr-system-prompt` 的 `registry.rs`/`interpolate.rs`/`tool_order.rs`/`service.rs`（含 owners 与 compose 全链）/`instructions/state.rs`/`instructions/render.rs`/`instructions/config.rs`/`plugin_shell.rs` 全文，`instructions/files.rs` 与 `verify.rs` 按接口面读（`FileSeam`/`StdFs`/`MemoryFs` 三个实现 + 生成漂移检查）；`fr-attachment` 的 `local.rs`/`store.rs`/`file_store.rs`/`limits.rs`/`request_image_pipeline.rs`/`plugin_shell.rs` 全文，`admission.rs`/`normalize.rs` 按接口面读；`fr-compaction` 的 `plugin_shell.rs`（重点：compact-now 事务、spill 两腿、四条监听器、overflow 恢复）、`region.rs` 前 120 行 + 事务接口、`config.rs` 的 `resolve_config` 面。**未逐行通读**：`fr-compaction` 的 `spill_policy.rs`（1061 行，预算策略的算术面）、`spill_cleanup.rs`（728 行）、`engine.rs`（914 行）、`tool_pairing.rs`（518 行）、`pruner.rs`（450 行）——这些在 M09 的工具面审核中已就「tool-result 剪枝与配对平衡」交叉覆盖过一次，本轮按「与 dsh 同构」抽查了入口与不变量注释。
- **实证清单**（`/tmp/fr-review/m11/` 与临时测试）：
  - `system_prompt_config_probe.rs`：真 `setup`/`call`/`teardown`，喂 `{"include-harness-identity":false,"include-runtime-context":false}` 得 identity 仍组装 —— P0 的直接证据。以 `crates/fr-system-prompt/examples/` 临时文件编译运行，验证后删除。
  - `CompressionLimiter` 并发测试（`crates/fr-attachment/src/local.rs` 末尾的临时 `mod limiter_probe`）：`concurrency = 2` + 三线程 → 2 秒超时 panic —— P1-2 的直接证据。验证后删除。
  - 两处均确认后 `git status --porcelain crates/` 为空。
- **本轮主动撤回的初读误判**：
  - 「`truncate_utf8` 用 `bytes[end]` 会越界」——当 `bytes.len() > max_bytes` 时 `end == max_bytes < len`，索引合法；dsh `bytes.readUInt8(end)` 同形。
  - 「`escape_instruction_frame_body` 只转义 `</system-reminder>` 而漏 `</SYSTEM-REMINDER>` 等大小写变体」——dsh 用 `replaceAll(SYSTEM_REMINDER_CLOSE, ...)` 精确串匹配，同样大小写敏感，fr 一致。
  - 「`store.rs` 的 `ensure_durable_directory` 用 `create_dir_all` + `set_permissions(0700)` 是 M07 记录的权限时序缺陷」——对照 dsh `store.ts:156-169`，dsh 是 `mkdir(recursive, {mode:0o700})` **加** `chmod(target, 0o700)`，即 dsh 自己也做后置 chmod；fr 同形，非偏差。
  - 「`file_store.rs` 的 `root.join(&reference.name)` 存在路径穿越」——`ensure_file_reference` 要求 `reference.name == file_leaf_name(Some(&reference.name))`，而 `file_leaf_name` 剥掉 `/`、`\`，把 `.`/`..` 改写成 `file`，穿越被完整阻断。
  - 「`fr-compaction` 的 `compact-now` 在 `maintenance_begin` 后若 `maintenance_poll` 失败会漏 END」——`maintenance_poll` 用 `unwrap_or(false)` 容错，不构成提前退出；真正的缺口是 panic 与 END 自身失败（P1-4）。
- **修复切片建议顺序**：P1-2（死锁，生产默认可达）→ P0（配置投递，与 M10 P0 合并成「dylib 配置投递清账」切片）→ P1-5（与 M10 P1-4 合并成「enter-leg-final 补偿帧」切片）→ P1-3（per-session 表回收，与 M06 P1 合并）→ P1-4（MaintenanceWindow RAII）→ P2 连带项 → P3。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

1 条未修项全部处置完毕（Phase 0 盘点前已有 9 条修完、3 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-6 maintenance_end 失败被 ? 上抛，丢失「压缩结果与关闭失败」的区分 | 已修（Phase 16） | `a_window_close_refusal_preserves_the_committed_result`、`a_window_close_refusal_never_shadows_the_failure_class` |

<!-- review-status:end -->
