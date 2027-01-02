# fr-tools-builtin（crates/fr-tools-builtin/）

内置模型工具域：shell、文件、搜索、状态、交互、PTY、web、skill、内省、session-query 与 job 工具。

## 形态与契约

- 形态：cdylib 插件（ABI v11）；支持 `plugin` feature（默认开）隔离 DSO 导出符号以便 rlib 消费者链接。
- provide：`builtin-tools`, `fs`, `user-questions`, `plan-mode`, `goals`, `session-query`, `skills`。
- inject：`tools`, `shell`, `jobs`, `sandbox-policy`, `approval`, `session-persistence`, `system-prompt`, `subprocess`, `attachments`, `llm`, `session-projections`, `session-projection-cache`, `storage-domain`, `terminals`, `working-directory`。
- listen：`agent/inbox/claimed`, `job/settled`, `session/created`, `session/event-projection`, `session/disposed`。（`agent/pre-step` 的 plan-mode 挂起选择冲刷与 todo advisory reminder 读取均由 `fr-agent-preset` 代理调用（`plan-mode#METHOD_PRE_STEP_BOUNDARY` 与 `builtin-tools#METHOD_TODO_REMINDER_PRE_STEP`），避免 fs 提供方持有实例锁跨 deferred continuation 触发 `reentrancy_cycle`；`agent-preset/selected` 与每个已接纳 pre-step 边界触发 `exit_plan_mode` 条件工具 offer，加载期 `agents.list()` 补齐已存在 Agent。注：`agent/created` 不额外监听——dougong serial 分发把上一监听者返回值作为下一监听者载荷且非空即 bail，第二个监听者会吞掉 hooks SessionStart 桥的载荷。）

## 关键文件

- `src/plugin_shell.rs` — 激活序列：向 `llm` 广播 `fs-backend`（`METHOD_SET_FS_BACKEND`）→ grant 四个消费者（tools/session-projections/working-directory/system-prompt）→ 读 shell 默认模式与 attachments → 本地构造全部域 → 登记三个 `RELEASE_BY_OWNER` watch → 注册 10 条 `tool:*` section（web/pty 按门追加）+ plan-policy section + 五个自有投影（todos/goal/userQuestions/plan/sideConversations）+ host-only `todoReminder` fold 投影 + 30 个工具 → `ENSURE` 声明 change 词表 → 打开 schedule 存储域 → 最后 spawn worker；任一拒绝使 setup 返回 null，内核失败回滚按 watch 注销已完成注册；teardown join 调度 worker 后向 storage-domain 发 `CLOSE` 关闭 schedule 域（同进程再激活可重开）。子模块：`plugin_shell/host_link.rs`（vtable 包装）、`plugin_shell/state.rs`（BuiltinState/投影状态）、`plugin_shell/wire_seams.rs`（Seams 与各 seam trait 实现）、`plugin_shell/remote_fs.rs`（WireRemoteFs/WireStandingPolicy）、`plugin_shell/goal_and_plan.rs`（goal/plan seams 与 serve）、`plugin_shell/interactions.rs`（user-questions 应答链）、`plugin_shell/session_query_registrations.rs`（session-query 工具与 wire）、`plugin_shell/tool_registrations.rs`（register_tools 与各工具注册/schema）、`plugin_shell/activation.rs`（declare/grant/sections/projections/setup/call/events/teardown）、`plugin_shell/tests.rs`。
- `src/service.rs` — `builtin-tools` 服务端点（0 describe，bash 1-4，pwsh 11-14，投影 fold 901-904 + `todoReminder` fold 929 + pre-step reminder 930，`METHOD_SCHEDULE_LIMITS=932` 刷新 `schedule_create` 描述，`METHOD_REGISTER_ENV_CONTRIBUTOR=206` 注册固定值 shell-env contributor；900 属 working-directory 服务面）；`service/schedule.rs`、`service/goal.rs` 承载对应端点实现。
- `src/job_notice.rs` / `src/job_finalize.rs` — job 完成通知机（`inline-output-bytes` 内联/持有读取、pending notice 账本、`job_output` 撤回与 held 读取拼接、finalizeContent 输出上限）；`src/todo_reminder.rs` — todo advisory reminder（`reminder` 行配置、`todoReminder` fold、`todo-reminder` 快照消息渲染、pre-step 读取）。
- `src/tools.rs` / `src/persistent.rs` / `src/render.rs` / `src/schema.rs` — bash/pwsh 工具体、持久 shell 对、渲染与 schema。
- `src/fs_domain.rs` / `src/fsio.rs` / `src/fence.rs` / `src/fs_types.rs` / `src/fs_patch.rs` 由共享 rlib `fr-fs-domain` 提供，本 crate 在根 `pub use fr_fs_domain::{fence, fs_domain, fs_patch, fs_types, fsio};` 保持既有公共路径；`src/fs_tools.rs` / `src/apply_patch_tool.rs` / `src/observation.rs` — fs 工具体、`apply_patch` 补丁执行器与观察门（配置键 `fs-observation-policy` 默认关，dsh 行默认 disabled）；`src/tool_texts_v4.rs` — dsh 0.4 fs 工具 guidance 与 apply_patch 文案；`RemoteFs` trait 支持行键 `fs-backend: ssh` 委托 `fs-ssh`（含 mkdir/patchText/deleteFile/moveFile）。
- `src/search_core.rs` / `src/search_tools.rs` / `src/search_views.rs` — glob/grep。
- `src/goal*.rs` / `src/plan_*.rs` / `src/todo.rs` / `src/todo_reminder.rs` / `src/user_questions.rs` — 状态与交互域（含 todo advisory reminder 与 `todo-reminder` source）；`user-questions` wire 端点链载荷携带调用 `agent` 并支持端点 `{"error":{code,message}}` 已认领错误传播（SDK 应答桥）。
- `src/skill_runtime.rs` / `src/skill_filesystem.rs` / `src/skill_tools.rs` — skill 能力、文件系统 provider 与加载工具。
- `src/session_query*.rs` — session-query 引擎与五个模型工具；`src/session_search_tools.rs` — 两个搜索工具体（消费 `session-search` 服务、命中授权与渲染）；`src/session_search_v4.rs` — dsh 0.4.0 `session_search`/`session_event_search` 参数表与描述（`fields` 语义字段）。
- `src/web_*.rs` — web seam 与各 search/fetch provider；激活期 `build_web_runtime` 注册完 provider 后经 `HostLink.emit` 发射 `web/providers-changed`（payload `{args:[]}`，dsh 无参数通知；发送失败仅 stderr）。
- `src/terminal_*.rs` — PTY 工具与渲染。
- `src/shell_env.rs` — `ShellEnvRegistry`：五内置键（`with_launch_profile()` 读取 `FR_PROFILE`/`FR_PROFILE_DIR` 成对注入）、dsh contributor 拒绝族、`StaticContributor` wire 信封解码。
- `src/catalog_gen.rs` / `src/verify.rs` — 工具目录常量（生成物，禁止手改）与冻结校验。
- `src/schedule_forward.rs` / `src/schedule_schema.rs` / `src/schedule_texts.rs` — dsh 0.4 `schedule_create/list/view/edit` 工具转发、schema 与逐字文案（服务在 `fr-schedule`）；`schedule_create` 的 `target` 描述按 `newSessionIntervalSeconds` 生成（`schedule_create_parameters_with`/`schedule_create_registration_with`，经 `refresh_schedule_create` 刷新）。
- `src/subagent_wait.rs` — `wait_agent` 工具体（`builtin-tools#METHOD_SUBAGENT_WAIT=931`）：轮询调用方 `inbox` 投影状态（`session-projections#STATE_OF`）并用 `SESSION_READ` live 探针检查存活；放在本插件以避免 `fr-subagent` 实例锁阻塞 inbox 唤醒路径。

## 数据流与状态机

- 激活期注册 prompt section、投影与工具；工具体通过 in-crate 域服务与跨插件 wire 面消费 shell/jobs/sandbox/approval。
- shell 组工具经 `'shell'` resolve/start/result 与 `'jobs'` wait/read/kill/remove 消费；dougong 实例锁覆盖整次 wire 调用，工具体绝不在自有服务上阻塞。
- 模型调用 → `builtin-tools` 端点（或 `fs`/`skills` 等自有面）→ 域执行 → 结果呈现。

## 失败路径与不变量

- 仅 job-backed 注册变体（M1 组合恒有 jobs）；foreground-only 臂结构性不可达。
- 任何注册/读取拒绝都使 setup 返回 null；跨插件注册由 ABI v8 watch 在失败回滚/teardown 中注销（system-prompt/session-projections/tools 三目标），worker 只在全部可失败步骤后 spawn。
- teardown 在 join 调度 worker 后关闭 schedule 存储域（storage-domain `CLOSE`），使同进程再激活不撞 already-open。
- 目录常量由脚本从 dsh 抽取；参数 schema 漂移由 `verify` 冻结测试捕获。
- 观察门（fs observation policy）与 fence 是 fs 变更的唯一策略执法点。
- 工具名/参数/描述逐字对齐 dsh；FR_ 前缀只用于自有命名。
- **wire render 必须回 `[{type:"text",…}]` 块数组，不是字符串**（2026-11-18 web 判例）：消费端按 `Vec<ContentBlock>` 严格解码，回裸字符串会解码失败并被静默吞成 `content: []`。web 两臂统一走 `web_tools::render_search_output`/`render_fetch_output`，形状只有一处定义。

## 测试与合约

- `cargo test -p fr-tools-builtin`（域单测 + schedule + verify）。
- e2e：`cargo test -p fr --test ptc_run`（真实工具管线）；`tui_entry` 仅入口帮助/config，`headless_run` 不发工具调用。
- 主合约：`task-req-fr-builtin-tools-requirement.spec.md`（REQ-FR-BUILTIN-TOOLS）；Phase 10 切片合约 `task-req-fr-phase10-sdk-answerer.spec.md`（端点载荷与声明错误传播场景）。

## 0.4 对齐（Phase 9 切片 2）
- `BodyError::tool_args`（`ToolArgsError`/`INVALID_ARGS` + `invalid arguments: ` 前缀）；bash/pwsh 未广告升级字段（含单 justification）与 `enable-run-in-background: false` 时的后台请求以 `INVALID_ARGS` 拒绝；shell 参数校验同用 `INVALID_ARGS`；write/edit/apply_patch 无沙箱后端升级字段 `INVALID_ARGS`（no sandboxing filesystem to escalate）；`read_image` 无图像路由 `ImageInputError`/`MODEL_DOES_NOT_SUPPORT_IMAGES`。
- `tools/tests.rs`：`tools.rs` 的内联测试模块移到外部测试文件（size ratchet 下降）。

## 0.4 对齐（Phase 10 goal-round-driver 挂接）
- `Goals` 发 `goal/changed`（`GoalSeams::emit_changed`，壳层经 HostLink.emit）：负载 `{sessionId, change:{operation, ref, goal?}, initiatedBy: "host"|"model"}`；clear 无 goal；`pause_from_model` 供 `update_goal` 工具记录 model 来源（host/service pause 记 host）。
- `Goals::disarm`（清进程内 activation、不落持久变更、仅在变化时发 `goal/activation-changed`）；wire `goals` 新增 `METHOD_DISARM=1608`、`METHOD_BLOCK=1609`（`serve_goal` 认领 1600..=1609 区间）。
- activation pending-edge 交错处理：append 落点与捕获 offset 不一致时，读回 `[offset, landed)` 区间；仅当区间内出现另一条 `goal/change`（或读失败）才 fail-closed disarm，无关事件（如并发 session/title）交错时保留请求的 activation（fr wire append 异步窗口；dsh 同步 append 无此窗口）。
- `goal_tools` 的 pause 动作走 `pause_from_model`。

- teardown 在状态释放前发 `goals/unavailable` 事件（dsh `inject` effect 卸载回调的 fr 载体），让 SDK QueryActivity 以 `The goal service was unloaded before the goal finished.` 结束仍在等待的 goal 查询。

## Phase 10.4 运行期插件开关
- `src/plugin_manager_live.rs`：`plugin_manager` 工具的 `set_plugin` 在写入 profile patch 后经插件自有线程 dispatch waterfall `fr/assembly/reconcile` 请求宿主运行期 reconcile；成功改 `application: "applied"`（移除 `restartReason`/`nextStep`），失败改 `failed` + `operation-error`；home 层覆盖时改 `overridden`（跳过 reconcile）；无 host link 保持 `restart-required`/`no-hmr` 形状。bundle 层可选行（`session-auto-resume`）在 patch 未点名时可由内置 bundle 层解析模块名并寻址。
