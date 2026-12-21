# Fly Rafter 代码审核与改造设计

> 状态：**审核发现 + 改造设计文档**。工作区代码处于审核前基线（未执行任何拆分或修改）。本文件用于评审设计，后续实现按本文件的里程碑逐项落地并在文中勾选记录。
>
> 审核范围：81 个 workspace crate（约 56 万行 Rust）、`web/` 前端（约 6.9 万行 TS/TSX、168 个组件）、最近 30 天 git 变更热点，以及 `AGENTS.md` / 各 crate `AGENTS.md` 中记录的协议、依赖方向与质量门禁约束。

---

## 一、总览与优先级

| 优先级 | 问题 | 类别 | 处置方向 |
| --- | --- | --- | --- |
| P0 | 生产大文件与内联测试混排：`fr-tui/plugin_shell.rs` 16,076 行、`fr-tui/ui.rs` 12,423 行、`fr-tools-builtin/plugin_shell.rs` 8,157 行、`fr-agent-loop/driver.rs` 7,242 行等 | 冗余/可维护性 | 先移出测试模块；再按职责拆成真实子模块 |
| P0 | `fr-schedule/occurrences.rs` 对损坏的存储记录 `panic!` | 健壮性 | 改为 `Result` 链传播，调用方按现有错误类型映射 |
| P1 | `HostLink`/`Vtable`/`unsafe impl Send/Sync` 在约 15 个 crate 中复制且论证不一致 | 安全 | 收敛到独立 rlib 支撑件的单一实现 |
| P1 | 生产代码 2,661 处 `unwrap/expect`、185 处 `panic!`，部分在外部输入/持久化路径 | 健壮性 | 按信任边界分级审计，先处理解码/服务入口 |
| P1 | 重试/轮询路径中 133 处 `thread::sleep`，16 处 `block_on` | 并发/取消 | 用可取消等待替换；审计阻塞调用线程 |
| P1 | 配置/工具/session 文件读取无统一上限（106 处 `read_to_string`/`fs::read`） | 安全/健壮性 | 统一有界读取 helper，按路径分级设限 |
| P2 | 依赖版本并存（thiserror 1/2、syn 2/3、hashbrown×4、windows-sys×4 等） | 编译/供应链 | 建立重复依赖门禁；按上游兼容性逐步收敛，不强升/不强 patch |
| P2 | 缺少文件体量与重复度门禁；复杂度增长无自动化防线 | 工程质量 | 增补规模/重复度检查脚本并接入 `scripts/check.sh` |
| P2 | Web 前端 `App.tsx` 1,844 行、`TrajectoryTable.tsx` 3,539 行、111 处泛型 `throw new Error` | 前端架构 | 拆出组合根/控制器与子组件，引入统一 API 错误类型 |
| P3 | session 跨项目目录 ID 冲突仅靠运行期扫描发现 | 一致性 | 设计写入期唯一性检查（保持 dsh 会话格式前提下） |

---

## 二、审核发现

### 2.1 冗余性

1. **Rust 巨型文件**（基线行数，尚未拆分）：
   - `crates/fr-tui/src/plugin_shell.rs` 16,076 行（内联测试约 5.7K 行）
   - `crates/fr-tui/src/ui.rs` 12,423 行
   - `crates/fr-tools-builtin/src/plugin_shell.rs` 8,157 行
   - `crates/fr-agent-loop/src/driver.rs` 7,242 行（内联测试约 3.7K 行）
   - `crates/fr-schema/src/registry.rs` 6,176 行
   - `crates/fr-tui/src/model.rs` 5,892 行、`crates/fr-tui/src/keys.rs` 4,943 行
   - `crates/fr-compaction/src/plugin_shell.rs` 5,189 行
   - `crates/fr-agent-loop/src/plugin_shell.rs` 4,880 行、`crates/fr-web-gateway/src/plugin_shell.rs` 4,010 行
   - `crates/fr-session/src/service.rs` 3,967 行、`crates/fr-shell/src/service.rs` 3,883 行
   - `crates/fr-wire/src/services.rs` 3,665 行、`crates/fr-headless/src/runner.rs` 3,498 行、`crates/fr-llm/src/generation.rs` 3,432 行、`crates/fr-llm-openai/src/adapter.rs` 3,415 行、`crates/fr-subagent/src/manager.rs` 3,075 行、`crates/fr-tools-builtin/src/schema.rs` 3,054 行
   - 全仓非测试代码中内联测试字符占比约 29.4%；`fr-session-projections`（52%）、`fr-approval`（49%）、`fr-config`/`fr-headless`/`fr-agent-loop`（约 48%）的测试接近一半。内联测试与生产逻辑堆在同一文件，是体量与导航成本的主要来源之一。
2. **`fr-wire/src/services.rs`**：几乎全部是服务名/方法号/事件名常量（3,667 行、仅 14 个函数），同质内容集中在一个文件；属于协议对齐必要成本，但适合按服务族分文件并保持路径稳定。
3. **`fr-schema/src/registry.rs`**：6,177 行、0 个 `struct/enum/impl`，主体是每插件一组 `*_row()` 的纯函数注册表，机械重复多。
4. **Web `App.tsx`（1,844 行）**：77 个 import，直接来自 `api/`（19）、`state/`（4）、`transport/`（1）与 40+ 组件；20 个 `useEffect`、66 处 hook 调用、48 个 JSX 节点；装配、路由、流、侧栏、设置、审批、反馈、草稿、上传全部耦合。
5. **Web `TrajectoryTable.tsx`（3,539 行）**：虚拟列表、表格、检查器、指标、复制、图像渲染多领域混在一个组件中；`ui-primitives/icons/index.tsx` 1,658 行也偏大。
6. **ABI/HostLink 机械重复**：69 个 `plugin_shell.rs` 各自实现 `descriptor`/`setup`/`call`/`teardown`/`on_event`/`on_next` 六个入口；`ShellState` 在 42 个 crate 中定义；`HostLink` 在 15 个 crate 中定义且存在至少 7 种 SAFETY 注释变体；`unsafe impl Send/Sync for HostLink` 出现 86 处（含测试 fake）。

### 2.2 耦合性

1. `fr-tui/plugin_shell.rs` 同时负责宿主 ABI、线程、终端、审批、状态机、渲染模型；git churn 与之吻合：最近 30 天改动最多的是 `fr-tui/src/ui.rs`（52 次提交）、`fr-tui/src/plugin_shell.rs`（47 次）、`fr-wire/src/services.rs`（44 次）、`fr-tui/src/model.rs`（44 次）。
2. `fr-agent-loop/driver.rs` 同时连接会话、系统提示、LLM、工具、重试、恢复、流等多个边界（220 个函数、157 处 unwrap/expect），是核心复杂度集中点。
3. Web `App` 对 API、状态 store、transport、组件和业务操作都有直接依赖，缺少应用级 composition root / service 层；当前 `useEffect` 达 215 个（168 个组件）。
4. 跨插件领域模块通过 `fr_wire`、同名 Service、公共 DTO 强数据耦合；`std::env` 直接访问散落 296 处（fr-tui 37、fr-tools-builtin 31、fr-shell 28、fr-sandbox 26…），环境事实未收口到单一 provider，与“the home MUST resolve the same way the host and the other plugins do”这类注释约定只能靠人工维持。

### 2.3 代码质量

1. **`fr-schedule/occurrences.rs:570-574` 持久化路径 `panic!`**：`time_parts()` 对缺失/非数字字段 `panic!`（注释自述用其替代旧的静默 `unwrap_or(0)`，标记 P3-5）。路径从存储记录解码后进入 occurrence 计算，手工编辑/截断/跨版本损坏的持久化文件会使整个 schedule 服务线程崩溃。
   - 同类运行期可达 panic：`fr-compaction/src/session_view.rs:189`、`fr-mcp/src/plugin_shell.rs:369`、`fr-config/src/stack.rs:866`。
2. **手写 unwrap/expect 量化**：非测试代码 2,661 处，`panic!` 185 处；crate 分布前列为 fr（710）、fr-tools（284）、fr-subagent（256）、fr-tools-builtin（157）、fr-web（141）、fr-web-api（88）、fr-tui（70）、fr-agent-loop（69）。相当部分是锁中毒 `.lock().expect(...)`、启动期装配与按构造不可达断言，但执行外部输入路径上的 unwrap 会降低插件在异常部署/损坏数据下的存活能力。
3. **缺复杂度与重复度门禁**：仓库无 CI，仅有本地 `scripts/check.sh` 四关；无文件体量、重复度、unsafe 新增、阻塞等待新增的 ratchet 防线；`TODO/FIXME/HACK` 仅 44 处，说明问题不是待办堆积，而是结构复杂度没有自动化约束。

### 2.4 额外发现

- **A. unsafe 面分散**：非测试代码 `unsafe` 1,888 处、`extern "C"` 726 处、plugin_shell 中 `from_raw_parts` 272 处。`HostLink` 的 Send/Sync 安全论证散落在各插件注释里；契约要点（vtable 可在任意插件线程并发调用；副本在本次激活 `teardown` 返回前有效；`teardown` 之后调用是 UB）没有单一锚点。
- **B. 线程与阻塞**：`std::thread::spawn` 86 处、`tokio::spawn` 2 处，全仓基本是线程+channel 模型（合理）；但 `thread::sleep` 133 处（fr-shell 21、fr-agent-loop 9、fr-lsp-stdio 8、fr-session 7、fr-llm-deepseek 7），其中 retry/backoff/轮询路径的 sleep 不可取消；`block_on`/`futures::executor` 16 处需要核查调用线程（不得在 kernel 实例锁或 `on_event`/`on_next` 外来回调线程上）。
- **C. 依赖并存**：`thiserror 1.0.69/2.0.21`（1.x 来源：portable-pty 0.9→filedescriptor 0.8.3、wasmtime-wasi→witx/wiggle）、`syn 2.0.119/3.0.9`、`hashbrown` 4 份、`windows-sys` 4 份、`getrandom` 3 份、`zstd`/`zstd-safe`/`strum`/`signal-hook`/`winnow` 各 2 份。注意 `portable-pty = "0.9"`、`ratatui = "0.29"` 等是 AGENTS 固定 pin，不应为消除重复而擅动。
- **D. 无界文件读取**：非测试代码 `fs::read`/`read_to_string` 106 处（fr-tools-builtin 20、fr-config 13、fr-compaction 7、fr-tui 6、fr-storage 6、fr-web 5…），无统一大小上限；session JSONL 读取侧已有损坏处理（`PersistError::Corruption`、`truncateTornTail` 语义）可作为设计参照，但配置/工具/compaction 侧缺少内存放大防护。
- **E. session 跨项目 ID 冲突**：`fr-session/src/persist/backend.rs` 有重复 ID 扫描期检测（"duplicate JSONL session id appears in multiple project directories"），缺写入期唯一性；属需要确认的兼容性取舍。
- **F. 前端错误形态**：`web/src` 中泛型 `throw new Error` 111 处，错误分类依赖 message 字符串匹配；`as any` 仅 8 处、无 `console.log`、`eslint-disable` 6 处，基础纪律好于 Rust 侧，主要风险仍是 `App.tsx` 单点装配。

---

## 三、改造红线（硬约束）

1. **禁止 `include!` 充当模块拆分**：拆文件必须用真正的 `mod xxx;` 子模块，有独立作用域与明确的 `pub(super)`/`pub(crate)` 接口。
2. **禁止把私有单元测试迁到 `tests/` 集成测试 + 新增 `internal-test` feature + 放宽 `pub` 可见性**：单元测试保留在原模块下，改用 `#[cfg(test)] mod tests;` 指向同目录 `src/<module>/tests.rs`；子模块天然可访问父模块私有项，零可见性改动、零 Cargo feature 改动。
3. **禁止按行数机械切块**：不出现 `parts/` 目录、`part_01.rs` 编号；文件名描述职责（如 `host_link.rs`、`loop_driver.rs`、`tool_registrations.rs`）；禁止深层 `tests/` 子目录。
4. **保留原入口文件路径**：`src/foo.rs` 保留为模块入口（内部声明 `mod` 与文档/协调代码），子模块放 `src/foo/<child>.rs`；不要把 `foo.rs` 删除改成 `foo/mod.rs`。
5. **每步只做一件事**：纯测试搬家与生产拆分分开提交；拆分与语义修复分开提交；禁止批量 sed 改可见性顺带修 bug。
6. **行为与协议不变**：不改 wire 字段/方法号/事件名、提示词文本、会话 v4 格式、CLI 参数；公共 API 路径保持，必要时 `pub use` 兼容；每个 crate 的 `AGENTS.md`“关键文件”契约卡随拆分更新。
7. **每一步验收**：`cargo fmt --check`；`cargo clippy --workspace --tests -- -D warnings`；`cargo test` 且测试数量与基线一致；`RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`；`FR_DSH_SOURCE=<dsh checkout> ./scripts/check.sh`（知识三门 + 抽取门）。一个里程碑一提交，可 `git revert` 回退。

---

## 四、改造设计

### 4.1 阶段 M1：测试模块物理迁移（零语义变化）

适用于含大段内联测试的源文件 `src/foo.rs`：

1. 找到文件内 `#[cfg(test)] mod <name> { ... }` 块；去掉外层花括号与统一缩进，块体原样写入 `src/foo/<name>.rs`（同目录，保持 `mod` 嵌套层级）。原文件只留下 `#[cfg(test)] mod <name>;` 声明。
2. **不动任何可见性、`Cargo.toml`、`use`**；测试里的 `super::` 访问父模块私有项天然合法。若 `src/foo.rs` 是文件模块，`mod tests;` 自动解析到 `src/foo/tests.rs`（Rust 2018 规则）。
3. 同一文件多个测试 mod（如 `fr-tui/src/ui.rs` 的 `tests` 与两个 render 测试 mod）逐个迁移为 `src/ui/<name>.rs`。
4. 验收：迁移前后 `cargo test -p <crate> -- --list | wc -l` 不变；`cargo test -p <crate>` 全绿；clippy 通过；diff 只包含测试块搬迁与 `mod` 声明行。
5. 测试文件迁移后若仍 >3K 行（如 `fr-tui/src/plugin_shell/tests.rs` 约 5.7K），再单独一步按主题拆分：在 `src/foo.rs` 里改声明 `#[cfg(test)] mod tests_<theme>;`，文件放 `src/foo/tests_<theme>.rs`；共享测试辅助放 `src/foo/test_support.rs`（真实模块 + 显式 `pub(super)`）——**目录仍只有一层**，不出现 `src/foo/tests/`。

**迁移顺序（每 crate 一个提交）**：

| 顺序 | crate / 文件 | 待迁测试行数（约） |
| --- | --- | --- |
| 1 | `fr-agent-loop/src/driver.rs` | 3,745 |
| 2 | `fr-tui/src/plugin_shell.rs` | 5,700 |
| 3 | `fr-tui/src/ui.rs` | 4,100 |
| 4 | `fr-tui/src/keys.rs`、`fr-tui/src/model.rs` | 1,500 / 950 |
| 5 | `fr-tools-builtin/src/plugin_shell.rs`、`fr-tools-builtin/src/schema.rs` | 2,800 / 950 |
| 6 | `fr-schema/src/registry.rs` | 3,100 |
| 7 | `fr-compaction`、`fr-agent-loop`、`fr-web-gateway` 的 `plugin_shell.rs` | 1.7K–2.6K / 个 |
| 8 | `fr-session/src/service.rs`、`fr-session/src/session.rs`、`fr-shell/src/service.rs` | 1.8K–2.0K / 个 |
| 9 | `fr-headless/src/runner.rs`、`fr-llm/src/generation.rs`、`fr-llm-openai/src/adapter.rs`、`fr-llm-deepseek/src/adapter.rs`、`fr-session-projections/src/projections.rs` | 1.3K–2.0K / 个 |

### 4.2 阶段 M2：生产代码按职责建真实子模块

统一形态（不删除入口文件）：

```text
src/foo.rs            // 入口：模块文档、use、mod 声明、少量协调代码/公共 re-export
src/foo/<child>.rs    // 职责子模块；跨模块可见性用 pub(super)/pub(crate)，只暴露必要接口
```

- 模块之间不互相访问私有项；共享数据类型放父模块或独立的 `<area>_types.rs`。
- 对外 `pub` API 与 `fr_wire` 路径保持不变；必要的重新导出放入口文件（`pub use`）。
- 每拆完一个 crate：运行四关 + 该 crate 测试；把新文件映射写进 `crates/<crate>/AGENTS.md` 的“关键文件”。

**核心文件拆分设计**（下列为拟建子模块文件，不含 `.rs`）：

| 文件（基线行数） | 子模块与职责 |
| --- | --- |
| `fr-tui/src/plugin_shell.rs` (16,076) | `host_link.rs`（vtable 副本、require/emit/grant 包装与 SAFETY 注释）；`activation.rs`（`setup`/`teardown`/接线/线程管理）；`state.rs`（`ShellState`/`UiCore`/共享状态与锁顺序）；`dispatch.rs`（`call` 方法路由表与错误映射）；`session_ops.rs`（create/resume/rename/switch/export 等会话生命周期）；`presets_and_models.rs`（preset/model/effort 选择与 catalog）；`prompt_and_queue.rs`（提交、编辑、队列/steer、draft）；`completion.rs`（命令/文件/路径补全与边界预算）；`changes_and_preview.rs`（changes、文件/子代理预览、复制/图片）；`terminal_ops.rs`（终端打开/输入/尺寸/关闭）；`ui_loop.rs`（事件循环、帧调度、终端尺寸与帧预算）；`worker_reply.rs`（worker 回包）；`allocator.rs`（`trim_allocator` 等内存调节）；`tests.rs`（M1 迁入）。 |
| `fr-tui/src/ui.rs` (12,423) | `frame.rs`（整帧编排、输入区/状态栏/布局）；`timeline_view.rs`（时间线、消息块、工具调用、推理块渲染）；`composer_view.rs`（输入框、光标、补全浮层）；`overlay_view.rs`（picker/审批/通知/plan 等浮层）；`sidebar_view.rs`（侧栏、状态指标）；`subagent_view.rs`（子代理面板/预览）；`timeline_cache.rs`（缓存刷新/失效）；`text_layout.rs`（宽度、换行、样式辅助）；测试文件按主题（`tests.rs`、`render_reasoning_tests.rs`、`render_input_tests.rs` 等）+ `test_support.rs`。 |
| `fr-tui/src/model.rs` (5,892) | `state.rs`（`Model` 字段与不变量）；`timeline.rs`（block 追加/折叠/缓存失效）；`completion.rs`（补全查询与 debounce 常量）；`pickers.rs`（preset/model/effort/picker 状态）；`settings.rs`（UI 设置应用/回写）；`tests.rs`。 |
| `fr-tui/src/keys.rs` (4,943) | `actions.rs`（`KeyAction` 与按键映射）；`editor.rs`（输入编辑键）；`overlays.rs`（picker/审批/队列键处理）；`jobs.rs`（job 输出滚动与跟踪键）。 |
| `fr-tools-builtin/src/plugin_shell.rs` (8,157) | `host_link.rs`；`activation.rs`（declare/grant/注册段）；`tool_registrations.rs`（`register_tools` 与各工具注册/schema 函数）；`session_query_registrations.rs`；`wire_seams.rs`（`Seams`/`PolicySeam`/`AttachmentSeam`/`LlmSeam`/`RouteHeaderSeam`/`ApprovalSeam`/`TerminalSeams` 实现）；`remote_fs.rs`（`WireRemoteFs`/`WireStandingPolicy`）；`goal_and_plan.rs`（`WireGoalSeams`/`WirePlanSeams` 与 serve）；`interactions.rs`（user-questions 应答链路）；`state.rs`（`BuiltinState`）。 |
| `fr-agent-loop/src/driver.rs` (7,242) | `types.rs`（`AgentOptions`/`RestoreView`/`PromptAssembly`/`DriverDeps`/seam traits/执行结果类型）；`loop_engine.rs`（`impl LoopDriver` 的 turn/step 主循环）；`tool_dispatch.rs`（工具组规划、并行/串行执行、结算）；`retry.rs`（`RetryRuling`/`AttemptEnd`）；`instruction_flow.rs`（用户消息/指令折叠、角色判定、touched path）；`turn_boundary.rs`（turn/step 边界与提交辅助）。 |
| `fr-schema/src/registry.rs` (6,176) | 入口保留 `lookup`/`table`/`build_table` + `mod` 声明；`rows_agent.rs`（agent-preset/agent-loop/default-model/system-prompt 等行）；`rows_tools.rs`（tools/working-directory/time-context/attachment 等行）；`rows_runtime.rs`（sandbox/storage/approval/permission-presets/session 等行）；`rows_web.rs`（web/web-gateway/web-connection/webhook 等行）；`rows_misc.rs`（credentials-local/plugin/schedule/lsp 等行）。 |
| `fr-wire/src/services.rs` (3,665) | 入口保留公共 `pub mod` 结构与跨领域常量；`services/agent.rs`、`services/session.rs`、`services/tools.rs`、`services/web.rs`、`services/mcp.rs`、`services/misc.rs`；**常量名/值/路径逐一不变**；用编译期路径测试钉住现有 `fr_wire::services::...` 引用。 |
| `fr-compaction/src/plugin_shell.rs` (5,189) | `host_link.rs`；`activation.rs`；`maintenance.rs`（`WindowGuard`、begin/poll/end）；`spill.rs`（spill 回调与策略/通知）；`event_service.rs`（`on_event`/`on_next` 与四个自动压缩监听臂）；`state.rs`。 |
| `fr-web-gateway/src/plugin_shell.rs` (4,010) | `activation.rs`；`gateway_state.rs`（`Gateway`/mux/stream 表）；`events.rs`（`EventHub`、broadcast 映射、`descriptor_json`）；`transport.rs`（open/poll/close/downlink）；`streams.rs`。 |
| `fr-session/src/service.rs` (3,967) | 入口保留 `SessionService` 公共 API；`dispatch.rs`（方法表与 reply 编码）；`lifecycle.rs`（create/resume/fork/dispose）；`sync.rs`（unstored suffix/checkpoint/mirror）；`listeners.rs`。 |
| `fr-shell/src/service.rs` (3,883) | 入口保留 `ShellService`；`service_shell.rs`、`service_jobs.rs`、`service_subprocess.rs`、`service_terminals.rs`（四个 band 直放 `src/` 同目录，不再加 `bands/` 子层）；`wait.rs`（`ms_checked` 与有界等待）。 |
| `fr-headless/src/runner.rs` (3,498) | `observer.rs`（`Observer`、whenIdle 探针）；`sinks.rs`（`JsonSink` 输出面）；`run_flow.rs`（`run`/`run_values` 主流程）；`startup_flow.rs`（argv/行解析/任务解析）。 |
| `fr-llm/src/generation.rs` (3,432) | `generation_types.rs`；`hub.rs`（`GenerationHub`/`HubState`/FIFO/worker）；`service.rs`（`GenerationService` 方法）；`wire.rs`（wire DTO 转换）。 |
| `fr-llm-openai/src/adapter.rs` (3,415) / `fr-llm-deepseek/src/adapter.rs` (2,331) | 保留 `adapter.rs` trait impl 入口；`transport.rs`（HTTP/SSE）、`translate.rs`（消息/工具/流翻译）、`options.rs`（模型目录/路由与配置解析）。 |
| `fr-subagent/src/manager.rs` (3,075) | `types.rs`（`Seams`/`Config`/`Provider`/`Delivery` 等）；`manager_impl.rs`（`Manager` 状态机）；`provider.rs`（外部 provider 运行/终态）。 |

### 4.3 质量与健壮性修复设计

**（1）`fr-schedule/occurrences.rs` panic → Result 链**
- `time_parts(&str) -> Result<(i8,i8,i8,i32), ScheduleLogError>`：缺字段、非数字、越界均返回 `ScheduleLogError`（保留原错误语义与用户可见文本）。
- 上游 `next_matching_target`、`latest_due_occurrence`、`next_daily_target`、`next_weekly_target`、`resolve_daily_occurrence`、`resolve_weekly_occurrence` 全链路 `?` 传播；`domain.rs` 创建路径用 `map_err` 把不可能的生命期错误映射到对应 `ScheduleInputError`；`runtime.rs` 现有的 `Err(_) => None` 丢弃策略保持不变（不新增 panic）。
- 不变量：`decode_daily_record`/`decode_weekly_record` 已校验 grammar；本改动覆盖损坏存储在运行期进入 occurrence 计算的路径。测试：坏 `time` 字符串返回 `Err` 不 panic；有效输入结果与基线逐字节一致（复用现有 golden）；`cargo test -p fr-schedule` 与 clippy 全绿。
- 同类运行期 panic 按同模式处理：`fr-compaction/src/session_view.rs:189`、`fr-mcp/src/plugin_shell.rs:369`、`fr-config/src/stack.rs:866`；锁中毒类统一用 `unwrap_or_else(PoisonError::into_inner)` 或 `fr_wire::sync::lock`，不新增 `.lock().expect(...)`。

**（2）unwrap/expect 治理（分级，不求一次清零）**
- A 级（必须改为 `Result`/显式错误）：反序列化/持久化/文件/网络输入、服务 RPC 入口（`call`/`dispatch` handler）、插件 activation 可选路径。
- B 级（可保留但需注释理由）：固定常量构造、启动期不可恢复配置断言；测试代码不计。
- `scripts/audit-unwraps.py` 输出按 crate/文件计数基线并接入 ratchet 报告；先治理 `fr-tools`、`fr-tools-builtin`、`fr-web-api`、`fr-subagent`、`fr-tui/plugin_shell` 的入口路径；不批量替换，逐点改并补错误路径测试。

**（3）HostLink / unsafe 收敛到独立 rlib**
- 约束：`fr-wire` 是“纯 serde、无指针”的契约库（见 `crates/fr-wire/AGENTS.md`），且插件 crate 不得依赖入口 crate（PRD 4.5：`fr-sdk` 等入口 crate 不能被领域 crate 依赖）。因此不能放 `fr-wire` 或 `fr-sdk`。
- 设计：新增 rlib 支撑件 `fr-host-link`（加入 workspace members / 文档 crate map），仅依赖 `dougong-abi` 与 `fr-wire`（缓冲常量 + `call_growable`）：
  - `Vtable(pub HostExports)` + `HostLink`：唯二的 `unsafe impl Send` / `unsafe impl Sync`，SAFETY 文档集中说明 dougong-abi v10+ 契约（所有 vtable 入口允许任意插件线程并发调用；vtable 副本在本次激活 `teardown` 返回前有效；`teardown` 后调用是 UB）。
  - 方法集覆盖当前全体使用者：`require`（经 `call_growable` 增长缓冲，超限错误文案统一）、`emit`、`grant`、`watch`、`dispatch`，以及只读探测 `caller_activation`/`activation_alive`（未用方无成本）。
  - `unsafe fn read_host_slice<'a>(ptr: *const u8, len: usize) -> &'a [u8]`：集中处理空指针/零长度规则，消除各 shell 的 `from_raw_parts` 复写。
- 迁移：先迁移 3 个试点 crate（`fr-token-meter`、`fr-approval`、`fr-schedule`）验证 cdylib 导出与测试，再批量替换 15 个自带 `HostLink` 的 crate；每个 crate 删除本地 `HostLink` 及重复 `unsafe impl`。结算：`unsafe impl Send/Sync for HostLink` 从 86 处降到集中实现（+ 尚未改的 fake）；`from_raw_parts` 包装集中到 helper；`fr-sdk/src/link.rs` 保留 `Link` trait 但内部用 `fr-host-link`。
- 验证：每个 crate `cargo test` + 全量 `headless_run`/`sdk_flow`/`acp_flow` e2e；确认插件导出表未变；禁止在 teardown 后仍可调用。

**（4）可取消等待与阻塞调用审计**
- 在现有 `fr-timeout`（rlib）新增 `WaitToken`（`AtomicBool` cancel + 绑定 `Condvar`）或 `wait_until(token, deadline)`：返回 `Ready | TimedOut | Cancelled`；等待使用 `wait_timeout`，teardown/cancel 时唤醒。
- 替换：`fr-llm-deepseek`/`fr-llm-openai` 重试 backoff、`fr-agent-loop` 轮询/重试、`fr-shell` 有界等待、`fr-lsp-stdio`、`fr-changes`、`fr-session`；等待时长/协议语义不变，只改为可中断。
- 16 处 `block_on`/`futures::executor`：逐处登记调用线程与锁上下文；禁止在 kernel 实例锁持有期或在 `on_event`/`on_next` 外来回调线程中执行阻塞等待；发现后改为入队/异步。
- 新增测试：cancel 后立即唤醒（远小于超时的耗时断言）、超时返回 `TimedOut`、正常数据返回 `Ready`；跑 `cargo test` 不得使用 `--test-threads=1` 掩盖问题。

**（5）依赖版本并存治理**
- 现状原因归档：`thiserror 1.x` 来自 `filedescriptor 0.8.3`（`portable-pty 0.9` 固定）与 `wasmtime-wasi → witx/wiggle`；`syn 3` 来自 wasmtime 48.x 生态；`hashbrown` 4 套来自 `yaml-edit/rowan/indexmap/wasmtime` 等。
- 处置：**不强行 `[patch]`，不违背 AGENTS 的版本 pin（portable-pty 0.9 / ratatui 0.29 等），不改静态链接红线**。
  1. `scripts/check-deps.py` 运行 `cargo tree -d --workspace` 生成本文档附录的重复依赖清单；新增重复项需更新 allowlist 与理由。
  2. 逐项确认上游是否有同时支持新版本的发布（例如 portable-pty 新版是否改用 thiserror 2、wasmtime 是否已消掉 thiserror 1），满足条件再升级并用 PTY/e2e 测试验证；升级前不宣称收敛。
  3. 每次命令使用 `--locked`，避免无意改写 `Cargo.lock`。

**（6）有界文件读取**
- 提供统一 helper（归属待评审：优先放现有 rlib `fr-config` 的底层 util 模块或新增纯 std rlib `fr-fs-util`）：`read_to_string_bounded(path, max_bytes, context) -> Result<String, BoundedReadError>`，先检查 `metadata().len()`，再以 `take(max_bytes+1)` 读取，超过上限返回 `TooLarge{path, limit}`，对缺失/权限/非 UTF-8 保留上下文错误。
- 上限分级常量集中定义：配置/设置 ≤ 1–8 MiB；工具读文件遵守 dsh 工具的分页/截断语义（大文件不整读）；compaction/快照 ≤ 64 MiB；session JSONL 行级流式读取，单行上限另设（与 `PersistError::Corruption` 语义对齐）。
- 改造 106 处 `fs::read/read_to_string`，按信任边界优先级：`fr-tools-builtin`（20）、`fr-config`（13）、`fr-compaction`（7）、`fr-tui`（6）、`fr-shell`/`fr-net`/`fr-storage`/`fr-web` 等；补超限/损坏/目录/符号链接测试。

**（7）Session 跨项目 ID 冲突**
- 优先设计（不改 dsh 会话文件格式）：创建会话时在持后端写锁期间先做跨项目目录重复 ID 检查；目标文件以 `create_new` 原子创建防止同进程/跨进程竞态；失败返回现有 `PersistError`/调用方错误；保留现有扫描期重复检测为兜底。
- 涉及与 dsh 1:1 格式或目录布局变更的替代方案（在路径里引入 cwd hash 等）需先与用户确认，不擅自改。
- 测试：两个项目目录并发创建同 ID（线程/进程）、已存在重复目录时的拒绝行为、旧日志兼容读取。

**（8）复杂度与重复度门禁**
- `scripts/check-size.py`：输出每文件行数、按 crate 汇总；阈值（待确认，先 advisory）：生产 `.rs` ≤ 1,500 行、同模块测试 `.rs` ≤ 2,500 行、Web 组件 `.tsx` ≤ 800 行/控制器 `.ts` ≤ 1,000 行；拆清后清理基线并改为 error。
- ratchet 检查：新增 `include!`、`internal-test`、`unsafe impl Send/Sync`、`thread::sleep`、`mount` 数量变化，防止回退。
- 接入 `scripts/check.sh`，不得通过放宽 lint 或 `#[allow]` 压制门禁绕过；保留 workspace 既有 `[workspace.lints]` 严格集。

### 4.4 阶段 M4：Web 前端改造设计

**`App.tsx` → 组合根 + 控制器/hooks**
- `App.tsx` 目标 < 300 行：只做 provider/装配（store、transport、连接恢复、布局路由），不直接写业务逻辑。
- 新增：
  - `web/src/app/use-session-stream.ts`：跟随/快照/流连接、generation 恢复阶梯、帧路由；收拢现有 20 个 `useEffect` 的流生命周期。
  - `web/src/app/use-session-actions.ts`：发送/steer/队列/取消/重命名/切换等动作与错误映射（复用 `api/session-actions.ts`）。
  - `web/src/app/use-workspace-shell.ts`：侧栏、右 dock、设置、路由、布局持久化。
  - `web/src/app/use-approval-question-bridge.ts`：审批/问题卡片 bridge（waterfall → seat）。
  - `web/src/session/timeline-view-model.ts`：从事件流派生展示模型的纯函数/selector，替换 `App` 内联 `useMemo`。
- 依赖方向：`App` → `app/*` → `api/transport/state/components`；组件只通过 props/context 取状态，禁止组件反向 import `App`。验收：67 个 web 测试全绿、`scripts/check-web.sh` 通过、无新增 `as any`/`console`.

**`TrajectoryTable.tsx`（3,539 行）拆分**
- `web/src/components/trajectory/model.ts`：行/检查器/指标数据派生（纯函数）。
- `TrajectoryTable.tsx`（保留文件名/导出）：表头、行渲染、容器。
- `TrajectoryVirtualList.tsx`：滚动/虚拟窗口与行高测量。
- `TrajectoryInspector.tsx`：检查器面板。
- `trajectory/media.tsx`：图片/附件/复制渲染。
- 保持组件行为与现有 `fr/tests/web_components_contract.rs`、web 测试的断言不变。

**错误类型**
- 新增 `web/src/api/errors.ts` 判别联合（如 `TransportError | DomainError | ValidationError | UnavailableError`），逐步替换 111 处泛型 `throw new Error`；保留用户可见文本，逐组件改错误展示分支并补单测。

### 4.5 std::env 收口（次优先）
- 盘点所有 `FR_*` 环境变量与 296 处读取点，约定只由入口 crate / `fr-config` 启动期读取并通过配置/服务注入；插件不再各自 `std::env::var`。按 crate 分批，不与大文件拆分混做。

---

## 五、执行里程碑与验收

| 里程碑 | 内容 | 验收标准 |
| --- | --- | --- |
| M0 | 基线确认 | 工作区回到 HEAD；记录每个受影响 crate `cargo test -- --list` 的测试数基线 |
| M1 | 4.1 测试模块搬迁（按表逐 crate 提交） | diff 仅测试搬家 + `mod` 声明；测试数量逐 crate 与基线相等；四关通过 |
| M2 | 4.2 生产拆分（先 `fr-tui/plugin_shell`、`fr-tui/ui`、`fr-agent-loop/driver`、`fr-schema/registry`、`fr-wire/services`，再其余） | 全仓无 `include!`；无 `parts/`/编号文件/深层目录；公共 API 路径不变；`FR_DSH_SOURCE=... ./scripts/check.sh` 通过；更新对应 crate `AGENTS.md` |
| M3 | 4.3（1）-（8）质量修复，每项独立提交 | `occurrences.rs` 无 panic 且测试全绿；HostLink 收敛并有 e2e；可取消等待测试通过；bounded read 测试通过；依赖/规模门禁脚本接入 |
| M4 | 4.4 Web 拆分与错误类型 | `scripts/check-web.sh` 与 web 测试全绿；`App.tsx`/`TrajectoryTable.tsx` 职责分离 |
| M5 | 4.5 环境事实收口 + 文档收尾 | 门禁、AGENTS.md、crate map 更新；review.md 勾选全部完成项并附验证命令与提交号 |

**风险与回滚**：每个 crate / 每个主题单独提交；纯搬迁提交不可夹带语义改动；任何一步失败直接 revert 该提交，不留半成品分支；禁止用放宽 lint、删测试、`--test-threads=1` 掩盖失败。

---

## 附录 A：重复依赖 allowlist（待 `cargo tree -d` 生成后填写来源与升级条件）

- `thiserror 1.0.69`（filedescriptor 0.8.3 ← portable-pty 0.9；witx/wiggle ← wasmtime-wasi）
- `syn 3.0.9`（wasmtime 48.x 生态）
- `windows-sys` ×4、`hashbrown` ×4、`getrandom` ×3、`zstd`/`zstd-safe`/`strum`/`signal-hook`/`winnow` ×2

---

## 六、执行记录（实施时按项勾选）

- [x] M1-1 `fr-agent-loop/src/driver.rs` → `src/driver/tests.rs`（`7f96a91`；测试数 179 与基线一致）
- [x] M1-2 `fr-tui/src/plugin_shell.rs`、`ui.rs`、`keys.rs`、`model.rs`（`59baf18`、`6b732be`；测试数 472 一致）
- [x] M1-3 `fr-tools-builtin/src/plugin_shell.rs`、`schema.rs`（`951f4e0`；测试数 452 一致）
- [x] M1-4 `fr-schema/src/registry.rs`（`8f2854b`；测试数 101 一致）
- [x] M1-5 `fr-compaction`、`fr-agent-loop`、`fr-web-gateway` 的 `plugin_shell.rs`（`7132ad2`、`9a73e9d`、`e023be8`）
- [x] M1-6 `fr-session`、`fr-shell`、`fr-headless`、`fr-llm`、`fr-web-gateway` 等其余文件（`fbde80b`..`6c19bc6`；逐 crate 测试数一致）
- [x] M2-1 `fr-tui/plugin_shell.rs` 按职责拆真子模块（`1f37a15`；14 个子模块 + 既有 tests；AGENTS 更新）
- [x] M2-2 `fr-tui/ui.rs`、`model.rs`、`keys.rs`（`2bae582`、`ca861d6`、`02854da`）
- [x] M2-3 `fr-agent-loop/driver.rs`（`c18dee3`）
- [x] M2-4 `fr-schema/registry.rs`（`3e9492d`）、`fr-wire/services.rs`（`7011a54`）
- [x] M2-5 其余 `plugin_shell.rs`/`service.rs`/`runner.rs`/`adapter.rs`/`manager.rs`（`6ae0c3d`..`520a569`；`fr-host-link`/read_host_slice 在 M3 进一步收敛）
- [x] M3-1 `fr-schedule/occurrences.rs` panic→Result；同类持久化 panic（`df80daf`；`cargo test -p fr-schedule` 27 passed）
- [x] M3-2 HostLink 收敛到 `fr-host-link`（e5d2176；`cargo test -p fr-host-link` + 全量 e2e `headless_run`/`sdk_flow`/`acp_flow` 见 /tmp/review_m5_test_all.log）
- [x] M3-3 可取消等待替换 retry/poll sleep；审计 block_on（e5d2176；`cargo test -p fr-timeout` 10 passed；生产 thread::sleep 0；3 处生产 block_on 登记于 `doc/review-remediation-2026-12-20.md`）
- [x] M3-4 有界读取 helper 与调用点（e5d2176；`cargo test -p fr-fs-util` 6 passed；生产 fs::read/read_to_string 0）
- [x] M3-5 unwrap 分级治理（e5d2176；`python3 scripts/audit-unwraps.py` 398 sites/137 files baseline；生产 lock().expect 0）
- [x] M3-6 依赖重复/规模门禁脚本接入 `scripts/check.sh`（e5d2176；`python3 scripts/check-size.py`、`python3 scripts/check-deps.py`、`python3 scripts/audit-unwraps.py` 全绿）
- [x] M4-1 `App.tsx` 组合根与控制器/hooks（edac156；App.tsx 27 行；`web/src/app/*` + `web/src/session/timeline-view-model.ts`）
- [x] M4-2 `TrajectoryTable.tsx` 拆分与前端错误类型（edac156；拆出 7 个职责模块（model/media/icons/inspector-panels/controller/VirtualList/Inspector）；`web/src/api/errors.ts` 替换 111 处泛型 throw；`scripts/check-web.sh` 通过、501 tests 全绿）
- [x] M5 环境事实收口 + crate `AGENTS.md`/文档同步（e5d2176；`fr_config::process` 启动快照，50 文件/83 处 env 读取收口；`doc/env-inventory.md`、`doc/review-remediation-2026-12-20.md`、根/各 crate AGENTS 更新）

### 验收回执（2026-12-20）

```bash
# 全量门与各专项门禁（均在本轮执行）
FR_DSH_SOURCE="$HOME/project/reference/cordis/deepseek-harness" ./scripts/check.sh
python3 scripts/check-size.py --summary
python3 scripts/check-deps.py
python3 scripts/audit-unwraps.py
cd web && ./scripts/check-web.sh   # = cd web && npm ci && npm run typecheck && npm run test && npm run build
```

- 测试：`cargo test --workspace` 基线 5036 条 + M3 新增回归测试（fr-schedule +1、fr-timeout +3、fr-fs-util +6）；全量日志 ` /tmp/review_m5_test_all.log`；隔离复跑 provider_wiring anthropic flake 通过（`/tmp/review_m5_provider_isolated.log`）。
- Web：提交 `edac156`；`scripts/check-web.sh` exit 0，vitest 36 files / 501 tests 全绿，`web/dist/index.html` 生成。
- M3/M5 提交 `e5d2176`；门禁：`check-size.py` 66 个历史超限文件基线（App.tsx/TrajectoryTable.tsx 已清零基线）、0 回归；`check-deps.py` 49 个重复依赖族与基线一致（无强升/无 `[patch]`）；`audit-unwraps.py` 398/137 基线。

---

## 七、第三方复审发现与处置设计（2026-12-21）

> 复审对象：M0–M5 落地后的 `develop` 分支（HEAD `ec11cca` 附近）。以下 5 条意见已逐条对照源码核查，**均事实成立**；按 R1–R5 记录问题、证据、处置设计与验收标准，实施时在本节勾选并附提交号/回执。红线沿用第三节（禁止 `include!`、`parts/`、编号文件、按行数机械切块；行为与协议不变；每步独立提交可 revert）。

### 7.1 R1（P1，最高优先）TUI `ui_loop` 控制流耦合

**问题（已核实）**
- `crates/fr-tui/src/plugin_shell/ui_loop.rs` 原 2,352 行；`ui_loop` 函数约 1,883 行、接收 29 个参数；单个 `tokio::select!` 集中处理 bus/ask/key/command/completion/history/worker/ticker 及终端、补全、子代理刷新、渲染与退出收口。

**处置（已实施，LoopContext + 按事件来源拆分）**
- 新增 `plugin_shell/ui_loop/context.rs`：`LoopContext<'a>` 按语义收拢全部 29 项入口参数（装配/会话路由/事件通道/终端渲染/UI 偏好）；`ui_loop(ctx: LoopContext<'_>)` 签名收敛为单参数，函数体缩至约 269 行（目标 ≤300），只保留初始化、`select!` 调度、合并调用、渲染调用与退出收口。
- 事件来源处理单元拆为真实子模块（`ui_loop.rs` 保留模块入口与 `run_ui`）：
  - `ui_loop/handlers.rs`：`handle_bus_pop` / `handle_ask` / `handle_command_reply` / `handle_completion_reply` / `handle_history_batch` / `handle_worker_report`、`handle_tick`、`render_frame`、`coalesce_after_select`；
  - `ui_loop/key_handlers.rs`：`handle_key_event`（键/粘贴/鼠标/缩放与 `KeyAction` 分派）及 `KeyOutcome`；
  - `ui_loop/local_effect_handlers.rs`：`handle_local_effect`（本地命令 `LocalEffect` 执行）。
- 未使用 `include!`/`parts/`/编号文件；`ui_loop.rs` 入口路径保留；`crates/fr-tui/AGENTS.md` 关键文件契约卡同步更新。

**验收**
- `cargo test -p fr-tui`：**473 passed**（基线 472 不减少）；`cargo clippy -p fr-tui --all-targets -- -D warnings` exit 0。
- 终端渲染/交互行为无回归；`cargo fmt --check` 通过。

### 7.2 R2（P2）Agent Loop `LoopDriver` 共享状态

**问题（已核实）**
- `crates/fr-agent-loop/src/driver/loop_engine.rs` 中 `LoopDriver` 的字段（会话、phase、inbox、seam、计数器、恢复状态等）均为 `pub(super)`；子模块 `tool_dispatch.rs`、`instruction_flow.rs`、`turn_boundary.rs`、`retry.rs` 通过 `impl LoopDriver` 直接读写同一状态机，约 167 处 `self.<field>` 直接访问。
- 外部 seam（`SessionReads`、`SystemPromptFace`、`LlmFace`、`ToolsFace`、`InstructionsBridge`、`SkillPreStep`）设计良好，问题集中在内部子模块共享可变状态。

**处置（已实施，结构性所有权边界）**
- `LoopDriver` 字段改为私有，组合四组明确所有者（`driver/loop_engine/state.rs`）：
  - `SessionIo`（session_id/options/mailbox/events/clock/next_id/max_parallel/emit_user_admitted）；
  - `Journal`（SessionClient、runtime-context 投影、last_seq、step-recovery；`commit` 与 `recover_step_results` 归其所有，并实现对象安全 `EventSink`）；
  - `TurnState`（PhaseMachine、LoopInbox、touched_paths、request/attempt 计数、kick_pending、current_route）；
  - `Seams`（reads/prompt/llm/tools/instructions/skills）。
- 编排实现收在 `driver/loop_engine*` 子树：`loop_engine.rs`（状态装配、run、命令/相位/窗口）、`loop_engine/turn.rs`（turn/turn_body）、`loop_engine/step.rs`（pre_step/step/请求/流结算）、`loop_engine/tools.rs`（工具组编排）；`impl LoopDriver` 只允许出现在该子树。
- 其他 driver 子模块改为窄上下文，不再接触 `LoopDriver` 或状态组：
  - `tool_dispatch.rs`：`ToolGroup<'a>`（tools face、`&mut dyn EventSink`、inbox、touched_paths、next_id、route、parallel window）负责 fill/commit/cancel/append；
  - `instruction_flow.rs`：`InstructionFlow<'a>`（inbox、runtime_context、next_id、touched_paths、reads）负责 runtime-context 插入与指令折叠；
  - `retry.rs`：`RetryFlow<'a>`（session_id、events、mailbox、`&mut dyn EventSink`）负责重试裁决与等待结算；
  - `turn_boundary.rs`：仅保留 `arm_fresh_running_latch`、`decode_pre_step_decision`、`dispatch_turn_stopping` 纯 helper。
- 新增结构门禁（`scripts/check-size.py` ratchet，已写入基线并归零）：`loop_driver_pub_fields`（`LoopDriver` 公共字段数）与 `loop_driver_impls_outside_engine`（loop_engine 子树外的 `impl LoopDriver` 数）；任何增长直接失败，不依赖口头约束。
- 测试通过 `#[cfg(test)] LoopDriver::set_skills` 访问注入点；既有 179 条 driver/插件测试全绿，外部 API 与协议不变。

**验收**
- `cargo test -p fr-agent-loop`（179 passed）；`cargo check -p fr-agent-loop --all-targets` 零 warning。
- `python3 scripts/check-size.py`：`loop_driver_pub_fields = 0`、`loop_driver_impls_outside_engine = 0`，无结构回归。
- `crates/fr-agent-loop/AGENTS.md` 已记录状态所有权与子模块边界。

### 7.3 R3（P2）Web 状态共享与 `use-session-actions.ts` 职责混合

**问题（已核实）**
- `web/src/app/use-session-actions.ts` 原 588 行，混合会话生命周期、草稿/附件、快捷键、预设、行菜单、goal live、命令执行与导出等职责；`appStore` 被 14 个前端文件引用，projection store 被 8 个文件引用。

**处置（已实施，组合根 + 聚焦 hooks）**
- `use-session-actions.ts` 缩为组合根（保留原 `useSessionActions` 返回面与 `parseImageLimits` re-export），拆为职责单一的真实 hooks：
  - `use-session-drafts.ts`：草稿/附件 registry、图片限制、附件 seat、预览；
  - `use-session-presets.ts`：新会话 preset staging/偏好过滤/会话创建；
  - `use-session-shortcuts.ts`：快捷键安装、命令注册、全局键盘处理；
  - `use-session-rows.ts`：行动作、通知、重命名请求、行菜单；
  - `use-session-goal-live.ts`（`use-goal-live.ts`）：goal live 读取与 `goal/activation-changed` 订阅；
  - `use-session-commands.ts`：提交/取消/导出/命令行/分支等会话命令。
- 各 hook 只接收自身需要的输入并显式返回状态与回调；全局 store 消费保持原有边界，未新增跨组件直写。
- `web/AGENTS.md` 无需改动；组合根 API 与组件行为保持。

**验收**
- `npm run typecheck` exit 0；`npm run test`：36 files / **501 tests passed**（不减少）。
- `./scripts/check-web.sh` 全绿（typecheck + vitest + vite build，见 7.8）。
- `App.tsx` 仍保持薄组合根（27 行）。

### 7.4 R4（P1，低风险快赢）插件协议字面值与类型化 payload

**问题（已核实）**
- 跨插件调用通过 service 名、方法号与 JSON payload 在运行时通道传递；生产调用存在 `"tools"`、`"system-prompt"`、`"session-projections"`、`"builtin-tools"`、`"webServer"`、`1` 等裸字面值；监听注册 payload 由各调用点手写 `json!`。

**处置（已实施）**
- 扫描全部生产 `grant/require` 调用并将字面值替换为 `fr_wire::services::*` 的 `SERVICE_NAME`/`METHOD_*` 命名常量（compaction、guard-repeat-reminder、guard-timeout、approval、sandbox、changes、time-context、web-connection、session-title-first-prompt-llm、sandbox-ssh、subprocess-ssh、fs-ssh、subagent、tools-builtin、agent-loop 等）；`session-projection-cache` 按 fr-wire 既定边界保留在 owner crate，tools-builtin 用本地常量 + 等值钉测绑定 owner 常量；复扫生产 `grant/require` 字面值剩余 **0**。
- 监听注册 DTO（`WireStage`/`WireEndpoint`/`RegisterListenerRequest`/`RegisterListenerReply`/`UnregisterListenerRequest`）迁入 `fr_wire::services::tools`，`fr-tools::service` 以 `pub use` 保持既有路径；compaction spill 与 guard-timeout/guard-repeat-reminder 改用类型化 `RegisterListenerRequest` 序列化 payload。
- `crates/fr-wire/AGENTS.md`、`crates/fr-tools/AGENTS.md`、`crates/fr-session-projection-cache/AGENTS.md` 同步更新；wire 字段/方法号/事件名未改。

**验收**
- 生产 `grant/require` 调用中裸 service/method 字面值 0；`fr-wire`/`fr-tools`/`fr-compaction`/guard 插件/`fr-session-projection-cache` 测试全绿（含 `FR_DSH_SOURCE` 目录校验）。
- 类型化 payload 序列化字段与既有 wire 形状逐字一致；不引入 `fr-wire` 非 serde 依赖。

### 7.5 R5（P3）`fr-ssh-helper-runtime` → `fr-tools-builtin` 依赖

**问题（已核实）**
- `crates/fr-ssh-helper-runtime/Cargo.toml` 直接依赖 `fr-tools-builtin = { workspace = true, default-features = false }`。
- 实际使用集中在 `crates/fr-ssh-helper-runtime/src/fs_ops.rs`：`fs_domain::{FsDomain, FsDomainConfig, StandingPolicy}`、`fence`、`fsio`、`fs_types`（文件系统域、路径围栏与安全策略）。
- `fr-tools-builtin` 依赖面较大（`fr-tools`、`fr-session`、`fr-sandbox`、`fr-net`、`html-to-markdown-rs`、`jiff`、`regex` 等）；`default-features = false` 仅关闭插件导出表，不裁剪编译依赖面。

**处置（已实施，彻底消除重依赖边）**
- 新增共享 rlib crate `crates/fr-fs-domain`，从 `fr-tools-builtin` 迁出 `fs_types.rs`、`fsio.rs`、`fence.rs`、`fs_domain.rs` 四个真实模块；依赖仅为 `fr-fs-util`、`fr-sandbox`（default-features = false）、`fr-wire`、`serde`、`serde_json`、`uuid`，不依赖 dougong/工具域/会话域。
- `FsDomain::serve(plugin_name, method, payload)` 的 describe 回复由调用方传入插件名（`fr-tools-builtin` 传 `crate::service::PLUGIN_NAME`），共享 crate 不硬编码宿主插件名。
- `fr-tools-builtin` 在 crate 根 `pub use fr_fs_domain::{fence, fs_domain, fs_types, fsio};` 保持既有 `fr_tools_builtin::fs_domain::...` 等公共路径；`fs_domain`/`fence` 测试迁到 `src/fs_domain/tests.rs`、`src/fence/tests.rs`（共 15 条），不增加体量基线。
- `fr-ssh-helper-runtime` 的 `Cargo.toml` 改为依赖 `fr-fs-domain`，移除 `fr-tools-builtin`；`fs_ops.rs` 改用 `fr_fs_domain::{fs_domain, fs_types, fence, fsio}`。workspace members/workspace.dependencies、根 `AGENTS.md` crate 地图（84 members / 13 rlibs）与相关 crate `AGENTS.md` 同步更新。

**验收**
- `cargo test -p fr-fs-domain`（15 passed）；`cargo test -p fr-tools-builtin` 与 `cargo test -p fr-ssh-helper-runtime --test ssh_direct` 全绿。
- `cargo tree -p fr-ssh-helper-runtime -i fr-tools-builtin` 无输出（依赖边已消除）；`cargo tree -p fr-ssh-helper-runtime` 仅见 `fr-fs-domain`。
- `python3 scripts/check-size.py` 无新增超限文件/基线增长；公共路径 `fr_tools_builtin::fs_domain::...` 不变。

### 7.6 R6（CI 回归）`tmux_smoke_covers_approvals_questions_holdback_and_exit` 失败

**问题与根因**
- CI `quality` 全量门在 `cargo test --workspace` 中失败：`crates/fr/tests/tui_smoke.rs:112` 报 `scripts/tui-smoke.sh failed with exit status: 1`，测试总耗时约 32s（单条 `wait_for` 默认 25s 超时形状）。
- `tui_smoke.rs` 的 5 条测试在同一测试二进制内默认并行运行，各自启动真实 `fr tui`、tmux server 与 python 脚本端点；CI runner CPU/磁盘受限时并发启动与 UI 等待互相争用，导致 tmux 脚本中的 25s `wait_for` 超时。本地单条直接运行通过，串行 5 条亦通过（56.74s）。

**处置（已实施）**
- `crates/fr/tests/tui_smoke.rs` 增加进程内 `SMOKE_LOCK: Mutex<()>`，`run_script` 串行化 5 个 tmux 脚本，避免同时抢占资源。
- `scripts/tui-smoke.sh` 的 `wait_for` 默认等待从 250 tries（25s）提高到 600 tries（60s），只放宽 UI 等待窗口，不放宽断言内容。
- CI 重试族按既有判例登记 `tui_smoke`（`.github/workflows/quality.yml` 的测试失败一次整门重试正则），`doc/quality-gates.md` 同步更新；永久失败仍会失败，lint/build 错误不重试。

**验收**
- `cargo test -p fr --test tui_smoke`（真实 tmux + 新构建产物）：5 passed（56.74s，串行）。
- 全量 `FR_DSH_SOURCE=... ./scripts/check.sh` 的构建/格式/结构门/clippy/非 PTY 测试通过；tmux 冒烟在全访问环境 5/5 通过（详见 7.8 与执行环境说明）。

### 7.7 复审项执行清单与优先级

| 项 | 优先级 | 工作量 | 风险 | 处置 |
| --- | --- | --- | --- | --- |
| R1 TUI `ui_loop` context + 事件源拆分 | P1 | 中 | 中（行为敏感） | LoopContext + 4 个事件源子模块（已实施） |
| R4 协议字面值改命名常量 + 类型化 payload | P1（快赢） | 小 | 低 | 25 处字面值清零 + 监听 DTO 入 fr-wire（已实施） |
| R3 Web `use-session-actions` 拆分 | P2 | 中 | 低–中 | 6 个聚焦 hooks + 组合根（已实施） |
| R2 LoopDriver 共享状态解耦 | P2 | 中 | 中 | 四组私有状态 + 窄上下文 + 结构 ratchet（已实施） |
| R5 ssh helper 依赖边界 | P3 | 中 | 低 | 抽取 `fr-fs-domain` 共享 rlib，移除 `fr-tools-builtin` 依赖（已实施） |
| R6 CI tmux_smoke 失败 | P1（CI） | 小 | 低 | 测试串行化 + wait 60s + CI 重试族登记（已实施） |

**执行清单（实施后勾选并附提交号/回执）**
- [x] R1 `ui_loop` 参数收为 `LoopContext`，按事件来源拆处理单元；`fr-tui` 473 tests 全绿、行为无回归
- [x] R2 `LoopDriver` 私有状态分组 + 窄上下文 + 结构 ratchet 落地；179 tests 全绿、零 warning
- [x] R3 `use-session-actions.ts` 拆为聚焦 hooks；typecheck + 501 vitest tests 全绿
- [x] R4 生产协议字面值替换为 `fr_wire` 常量；类型化 payload 首期落地；相关测试全绿
- [x] R5 `fr-fs-domain` 抽取落地；`fr-ssh-helper-runtime` 移除 `fr-tools-builtin` 依赖；相关测试全绿
- [x] R6 `tui_smoke` 串行化/等待窗口/CI 重试族登记落地；5 条 tmux smoke 全绿（全访问下 56.74s）
- [x] 全量门禁回执：`FR_DSH_SOURCE=... ./scripts/check.sh` exit 0 与 `./scripts/check-web.sh` exit 0（见 7.8）

### 7.8 本轮验证回执（2026-12-21）

```bash
# 全量门（最终回执，均 exit 0）
FR_DSH_SOURCE="$HOME/project/reference/cordis/deepseek-harness" ./scripts/check.sh
#   日志 /tmp/final_check4.log：build → fmt --check → check-size/check-deps/audit-unwraps/debt-report
#   → clippy --workspace --all-targets -- -D warnings → cargo test --workspace
#   → cargo doc --workspace --no-deps（RUSTDOCFLAGS=-D warnings）→ agent-spec 三门 → all gates passed
./scripts/check-web.sh
#   日志 /tmp/final_web.log：npm ci → tsc --noEmit → vitest（36 files / 501 tests）→ vite build → web gate passed
```

- 专项测试：`fr-fs-domain` 15 passed；`fr-tools-builtin` 438 passed（含新增 `projection_cache_selectors_match_the_owner_constants` 钉测，需 `FR_DSH_SOURCE`）；`fr-agent-loop` 179 passed；`fr-tui` 473 passed；`fr-ssh-helper-runtime --test ssh_direct` 5 passed；`fr --test tui_smoke` 5 passed（串行约 57s）；`fr --test web_components_contract` 74 passed；`fr --test quality_scope_gates` 18 passed。
- 结构门：`check-size.py` 64 oversized baseline / 725 ratchets，无回归（`web_components_contract.rs` 因纳入 6 个拆分 hooks 的 6 行增长已通过 `--allow-growth` 记录理由）；`check-deps.py` 49 重复依赖族一致；`audit-unwraps.py` 398 sites / 138 files 精确匹配。
- 依赖边：`cargo tree -p fr-ssh-helper-runtime -i fr-tools-builtin` 无输出；helper 仅见 `fr-fs-domain`。
- 生产协议字面值扫描：生产 `grant/require` 裸 service/method 字面值 0。

**通用验收（每项均适用）**
- 每项独立提交，可单独 `git revert`；纯搬迁/重构与语义修复分开提交。
- 行为与协议不变：不改 wire 字段/方法号/事件名、提示词文本、会话 v4 格式、CLI 参数；公共 API 路径保持。
- 测试数量不减少；禁止放宽 lint、删测试/断言、`--test-threads=1` 掩盖失败。
- 更新受影响 crate 的 `AGENTS.md`“关键文件”契约卡。

