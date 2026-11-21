# 权限与沙箱子系统代码质量审核（fr-approval / fr-sandbox / fr-permission-presets / fr-guard-timeout / fr-guard-repeat-reminder）

- 审核对象：`crates/fr-approval`（2400 行：`lib.rs` 965 / `plugin_shell.rs` 891 / `service.rs` 536）、`crates/fr-sandbox`（9141 行：`provider.rs` 1299 / `plugin_shell.rs` 958 / `win/spawn.rs` 703 / `win/ffi.rs` 660 / `win/sandbox.rs` 563 / `escalation.rs` 523 / `service.rs` 503 / `win/acl.rs` 501 / `bin/fr-landlock-run.rs` 444 / `policy.rs` 435 / `bin/fr-windows-acl-run.rs` 329 / `seam.rs` 320 / 其余）、`crates/fr-permission-presets`（2811 行：`lib.rs` 1382 / `plugin_shell.rs` 1119 / `service.rs` 302）、`crates/fr-guard-timeout`（818 行）、`crates/fr-guard-repeat-reminder`（1357 行）
- 审核方式：**内联单遍全文阅读**（无 subagent，理由同 M06-M09）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/interaction/user-approval/src/{index,types}.ts`、`packages/interaction/permission-presets/src/index.ts`、`packages/sandbox/sandbox/src/{escalation,roots,index}.ts`、`packages/sandbox/sandbox-local/src/{index,profiles}.ts`、`packages/sandbox/sandbox-policy/src/index.ts`、`native/system/packages/entry/src/{main.c,index.ts}`、`native/system/test/entry.test.js`）+ 跨 crate 调用链（`fr-tools/src/{registry,service}.rs`、`fr-tools-builtin/src/{tools,plugin_shell,fs_sandbox}.rs`、`fr-shell/src/{plugin_shell,executors}.rs`、`fr/src/assembly.rs`、`fr-schema/src/registry.rs`、`~/project/dougong/crates/dougong-dylib/src/lib.rs`、`~/project/dougong/crates/dougong-abi/src/lib.rs`）+ 一个可执行探针（`/tmp/fr-review/m10/sandbox_config_probe.rs`，经真实 `DOUGONG_PLUGIN_EXPORTS.setup` FFI 入口调用；验证后删除，生产树 `git status --porcelain crates/` 为空）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍）
- 结论：**P0 一条，P1 四条，P2 六条，P3 三条**

  行为库的移植保真度很高。`escalation.rs` 与 dsh `sandbox/src/escalation.ts` 逐条同构（严格放宽阶梯 `WIDER_MODES`、三臂参数配对校验的三条拒绝文案逐字、denial/hint 两条 marker 逐字、`approveEscalation` 的完整 fail-closed 顺序与五条错误文案逐字）；`fold_sandbox_mode`/`fold_permissions` 的「最后一个事件胜出」与种子水位跳过语义与 dsh 投影 `apply` 一致；`fr-approval` 的 `has_open_turn` 尾扫、`override_of` 的「最后一条 policy 胜出」、`request` 的审计对顺序（先 `approval/asked`、后 `approval/decided`）、`decide` 的「`never` 先于任何派发」与「rogue 词归一 `unavailable`」全部与 dsh 逐条对齐，连 `prepend: true` 监听器无法为 `never` 兜底的注释论证都保住了；`fr-landlock-run` 与 dsh `native/system/packages/entry/src/main.c` 结构逐段同构（本地定义 Landlock UAPI、ABI 1/2/3/5 位掩码协商、非目录规则的文件位裁剪、`no_new_privs` 先置、`execvp` 失败 125、`--probe` 实际自限并打印一行报告）。

  问题集中在一处**系统性的配置投递缺口**与四类机制缺口：

  **(1) P0：dylib 工件收到了配置却整体丢弃。** dougong ABI v7（D34）已把 loader 行的 `config` 字节送达 `setup`（`dougong-dylib/src/lib.rs:2820-2827`，`ABI_VERSION = 8`），但本模块三个服务插件（`fr-sandbox`、`fr-approval`、`fr-permission-presets`）在 `setup` 里把配置参数命名为 `_config` 或以 `validate_plugin_config(...)` 校验后丢弃，随后改读 `std::env::var("FR_PERMISSION_MODE")` 烘焙默认值（`fr-guard-timeout` 同样丢弃，但其行无 config、无 schema，属一致行为不计入）。四份 bundle（headless/tui/acp/sdk）的 `sandbox` 与 `approval-policy` 行都写 `!!js` 表达式，该表达式在装配期求值后**正是**这个被丢弃的 `mode`/`policy` 字段；于是「用户 patch 覆盖 `mode`」这条 PRD 6.1/6.3 承诺的配置面在生产装配里完全失效。已用真实 FFI 探针实证（见下）。

  **(2) P1 四条**：`approval.request` 缺取消通道（answerer 阻塞即悬挂审计对）、`fr-permission-presets` 的 `PinLane` worker 在 teardown 后仍可能写日志且失败只进 stderr、`fr-guard-timeout` 的 `budgets` 表在内层 execute 监听器返回 authored-final 时泄漏、`fr-sandbox` 的 `RunnerFailureRule` 非门控签名把「命令自己打印 bwrap 字样」误分类为 runner 失败。

> **修复状态（2026-11-19 复核）**：P0（三个 crate 的配置投递）已修（Phase 4a）；P1-2 审批取消经 Phase 8m 实证改修
> 真正可达的契约矛盾（Ctrl+C → `cancelled`）；P1-4 `budgets` 经 Phase 6 实证为不可达并改判。
> **仍未修的两条**：
> - ~~**P2-11**：`fr-guard-repeat-reminder` 未接行配置 + 键拼写不一致~~ **已修（Phase 17a，2026-11-19）**：
>   `setup` 改读行 config（`null` 才回落常量），`RepeatGuard::try_new` 优先读 kebab `arguments-preview-chars`。
> - **P1-3**（`PinLane` shutdown 依赖内核未承诺的行为）与 **P1-5**（`classify_runner_failure` 误分类）经复核仍成立，
>   尚未纳入 phase；P1-5 方向为安全（`sandbox_unavailable_text` 诱导放宽沙箱），需用户裁决「与 dsh 一致」还是修。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件模型 | 4 | 三 crate 切分干净（`fr-sandbox` 一工件双服务=PRD 4.5 既定判例）；approval/sandbox/presets 的 provide/inject/grant/declare/register 顺序正确，`try_new` 全有或全无；扣分于 `_config` 丢弃破坏「配置行即装配事实」的架构前提 |
| 2 安全语义与 fail-closed | 2 | 放行方向正确（唯一授予值 `allowed-once`、无期间 deny、`never` 先于派发），但配置丢弃使**用户收窄沙箱的补丁静默失效**；`runner_failure_rules` 的非门控签名可误分类 |
| 3 错误处理与鲁棒性 | 3 | 绝大部分拒绝文案逐字且 fail-closed；扣于 `fr-permission-presets` 的 pin 失败只打 stderr、`fr-guard-timeout` 的 `expect("budget lock")` 在 FFI 栈内 |
| 4 并发与资源 | 2 | `budgets` 表无界、`approval.request` 无取消、TUI/ACP answerer 的 `rx.recv()` 无超时；`PinLane` 的 off-lane 设计正确但 shutdown 语义有缝 |
| 5 协议与 wire 一致性 | 4 | 方法表、事件名、词表全部与 `fr-wire` 等值钉测；`display_reason` 的 `{en, zh}` 结构在 sandbox→approval 链上形状正确 |
| 6 可测试性 | 3 | `fr-sandbox` 的假宿主 + 真 vtable 钉测质量高（含 grant/require 全序）；但**没有一条测试把非默认 config 字节喂进 `setup`**，这正是 P0 长期潜伏的原因 |
| 7 文档与一致性 | 2 | 多处注释断言「dougong delivers no config to dylib artifacts」——该断言自 ABI v7 起已失效，且被当作烘焙判例的依据反复引用 |

---

## 问题清单

### P0

**1. `setup` 收到配置后整体丢弃，`sandbox`/`approval`/`permission-presets` 三个行的配置面在生产装配里失效**

- 位置：`crates/fr-sandbox/src/plugin_shell.rs:341-374`（`config`/`config_len` 只用于 `validate_plugin_config`，随后 `ShellState::try_new(link, ...)` 内 `baked_default_mode()` 读环境）、`crates/fr-approval/src/plugin_shell.rs:394-398`（`_config`/`_config_len` 完全未命名）、`crates/fr-permission-presets/src/plugin_shell.rs:497-508`（同 sandbox 形态）、`crates/fr-guard-timeout/src/plugin_shell.rs:281-285`（`_config`，该行无 schema 无配置，属一致行为）。
- 内核事实：`~/project/dougong/crates/dougong-dylib/src/lib.rs:2820-2827` 的 `apply` 已把 `config` 序列化为 `config_bytes` 传给 `setup`（D34/ABI v7），并有 `activation_config_reaches_setup_verbatim` 回归测。`ABI_VERSION = 8`。
- 装配事实：`fr/src/assembly.rs:365-403` 只在**入口行**用 facts 文档覆盖 slot config（`entryConfig` 保留原行配置），其余行原样下发。
- Bundle 事实：四份 bundle 的 `sandbox` 行写 `mode: !!js "env.FR_PERMISSION_MODE ?? 'workspace-write'"`，`approval-policy` 行写 `policy: !!js "(env.FR_PERMISSION_MODE ?? 'workspace-write') === 'danger-full-access' ? 'never' : 'ask'"`（`crates/fr-config/src/bundles/{headless,tui,acp,sdk}/fr.patch.yml`）。
- **实证**（`/tmp/fr-review/m10/sandbox_config_probe.rs`，经真实 `DOUGONG_PLUGIN_EXPORTS.setup` + `call`）：
  ```
  row_config_says=read-only   →   status=0 reply={"mode":"workspace-write"}
  ```
  即在 `FR_PERMISSION_MODE` 未设置时，行配置 `{"mode":"read-only"}` 被 schema 接受（探针未走 schema 拒绝路径，因为 `read-only` 是合法词与合法默认），但生效的仍是环境烘焙的 `workspace-write`。
- 失败场景（**安全方向**）：用户在 `<FR_HOME>/fr.patch.yml` 里写
  ```yaml
  - id: sandbox
    config: { mode: read-only }
  ```
  以收窄会话权限。`compile_to_loader_doc` 逐键替换行 config 并 schema 校验通过（`read-only` 合法），loader 把 `{"mode":"read-only"}` 送达 `setup`，`fr-sandbox` 校验后丢弃，`PolicyHome` 用 `baked_default_mode()` = `WorkspaceWrite`。**用户以为已收窄为只读，实际写入权限照旧。** 反向（放宽）同样失效：`mode: danger-full-access` 在无环境变量时不生效。
- 同源后果：`fr-permission-presets` 的 `baked_presets()` 是「read-only/workspace-write/danger-full-access 三行硬编码」+ `baked_default_preset() = None`，用户 patch 里 `presets` 表的增删改、`default-preset` 全部被忽略；`presets` 又是 `fr-commands` 的 `/permission` 与 TUI 预设菜单的唯一数据源，因此**用户可见的权限预设列表恒为内置三项**。
- 修法：三个 `setup` 把 `config_bytes` 交给 `RowConfig::parse` 形态的解析器（`fr-tools`/`fr-session`/`fr-subagent` 已建立该先例），`PolicyHome`/`Approval::new`/`PermissionPresets::try_new` 改用行值，仅在字段缺席时回落到环境烘焙值（保持「无配置也能跑」）。同时删除/改写所有「dougong delivers no config to dylib artifacts」注释（`fr-sandbox/src/plugin_shell.rs:291-292`、`fr-permission-presets/src/plugin_shell.rs:14-15`，以及 `fr-schema/src/registry.rs:739-743`、`:1481-1483` 两处把该断言当作 rail 理由的注释）。

---

### P1

**2. `Approval::request` 没有取消通道，阻塞型 answerer 让审计对永远写不完**

- 位置：`crates/fr-approval/src/lib.rs:391-425`（`request`）、`:428-458`（`decide`）。
- dsh 对位：`packages/interaction/user-approval/src/index.ts:280-300` 把 answerer promise 与 `req.signal` 竞速，`'cancelled'` 先赢且「late answer is discarded by construction」。
- fr 现状：`request` 的注释（`:378-390`）明确记录「signals do not cross the dylib wire，cancellation carrier is the calling tool pipeline's worker-vs-abort race」。但该 carrier 只在 `fr-tools` 的 `prepare_scheduled` 里生效（`registry.rs:867-886`：`service_ask` **同步返回后**才检查 `caller_aborted`），而 `service_ask` 内部是一次阻塞的跨界 `require`（`fr-tools/src/service.rs:645-670` 的 `WireApprovalSeam::request` → `answerer.answer` → `link.require`）。TUI/ACP 两个真实 answerer 都是 `rx.recv()` 无超时（`fr-tui/src/plugin_shell.rs:467`、`:498`；`fr-acp/src/engine.rs:272`）。
- 失败场景：用户在 TUI 弹出审批卡片后按 `Esc`/`Ctrl-C`（`keys.rs:1025` 的提示文案承诺 `ctrl+c cancel request`）。取消走 agent-loop 的 abort → `METHOD_CANCEL` → `caller_signal.abort_caller()`。但此时 `prepare_scheduled` 正卡在 `approval.request` 的跨界 require 里，`/permission` 卡片仍在等用户输入。结果：`approval/asked` 已落盘、`approval/decided` 永不落盘，turn 无法结束，会话日志出现只有 `asked` 的悬挂审计对（正是 dsh 注释所说的 `crash-tail garbage` 形态）。用户看到「取消了」但会话不推进。
- 修法：给 approval 的 `request` 增加取消腿（`METHOD_REQUEST` 携带 `abort_token`，或 `fr-approval` 自己的 `budgets`/`cancel` 句柄，形态同 `fr-tools` 的 `METHOD_CANCEL`+`METHOD_ABORT_STATE`），`decide` 在派发前后各检查一次；补一条「answerer 阻塞 + 取消」的钉测。

**3. `fr-permission-presets` 的 `PinLane` worker 在 teardown 后仍可能写日志，且失败只进 stderr**

- 位置：`crates/fr-permission-presets/src/plugin_shell.rs:246-306`（`PinLane::spawn`/`submit`/`shutdown`）、`:338-360`（`serve_event`）。
- 现状：`session/created` 监听器把会话 id 丢进 `mpsc::Sender`，worker 线程跑 `pin_initial_permission`。设计理由（off-lane，避免持实例锁做跨界日志调用）是正确的 dsh-等价适配。问题有三：
  1. `shutdown` 只 `drop(tx)` 再 `join()`，注释称「the loop drains its current pin, whose post-flip session-log calls fail, then exits」——这依赖**内核在 teardown 期间让 require 失败**。但 `PinLane` 持有 `Arc<WireSessionLog>`，其 `require` 走的是 `HostLink` 拷贝的原始 vtable；dougong 的契约是「插件自有线程须在本次 teardown 返回前终止并 join」（设计文档 A6），并未承诺 teardown 期间 require 必然失败。若 require 仍成功，`pin_initial_permission` 会在服务已撤销后追加 `permission/preset`/`sandbox/mode`/`approval/policy` 三条事件。
  2. `submit` 在 `tx.send` 失败时把错误回给内核（`serve_event` 的 `Err`），但 worker 侧 `pin_initial_permission` 失败只 `eprintln!`（`:271-275`），内核看不到；`session/created` 是**新会话的第一个事件之后**的播种点，失败意味着该会话缺失初始权限事实，后续 `derive` 恒为 `custom`。
  3. 通道无界，`session/created` 突发（子代理 spawn 潮）时 pin 排队但不背压。
- 失败场景：`fr` TUI 里连开 5 个子代理会话后立即 `Ctrl-C` 退出。teardown 与 5 个排队 pin 竞态；若第 2 个 pin 的 `sandbox/mode` append 在服务撤销后仍成功，会话日志出现「会话已创建但权限事实写了两遍」的重复事件，下次 resume 时 `fold_permissions` 取最后一次（无害但污染审计），若失败则只留一行 stderr。
- 修法：`shutdown` 改为「停收新事件 + 有界等待 stdout 排空（`tx` 关闭即可）+ 报告 worker 的失败计数」；把 worker 的失败通过一条 `diagnostics` 事件或 `ShellState` 的 `Mutex<Vec<String>>` 暴露给内核；通道改 `sync_channel(N)`。
- **（已修，2026-11-21 review-leftover-remediation Phase 19——本条在分片时漏入，收口阶段补修）**：通道改 `sync_channel(64)`，`submit` 改 `try_send`（满道即 fail-closed 拒绝，插件道绝不停车）；`shutdown` 改「drop(tx) 停收 → 2s 预算轮询 `is_finished` → 超时弃线（drop JoinHandle 分离线程）+ 诊断行」——不再依赖「post-flip require 必失败」的未承诺行为；worker 失败经 `PinFailures`（计数 + 末次 + stderr 行）记录，`teardown` 尾部打印汇总。钉测三条：`a_full_pin_lane_refuses_the_seed_rather_than_parking` / `a_pin_failure_lands_in_the_teardown_record` / `teardown_abandons_a_wedged_pin_worker_within_the_budget`（fixture 钉在 `thread::park` 挂点，非 `recv`——drop(tx) 会解锁 recv，那种形态钉不住裸 join）。变异校验三组红→绿：回退无界通道 → 满道钉测红；summary 恒 None → 记录钉测红；回裸 `join()` → 弃线钉测挂死 EXIT=124。

**4. `fr-guard-timeout` 的 `budgets` 表在内层 execute 监听器短路时泄漏**

- 位置：`crates/fr-guard-timeout/src/plugin_shell.rs:140`（`budgets: Mutex<HashMap<u64, f64>>`）、`:176-186`（enter 腿在 `Some(ms)` 时 `insert`）、`:196-210`（仅 exit 腿 `remove`）。
- 链结构事实：`fr-tools/src/registry.rs:956-977` 的 `run_execute_chain` 是**嵌套**续体——外层监听器拿到的 `next` 会递归跑完内层链。因此当 `fr-guard-timeout` 处在外层（它最先注册，装配顺序 `tools` → `guard-timeout`，见 `bundles/*/fr.patch.yml` 与 manifest 行序），内层任何监听器返回 authored final 都不影响外层自己的 exit 腿被调用，`budgets` 因此能配对清除。
- 泄漏路径：`fr-tools/src/service.rs:1128-1136` 的 `ExecReply::Final` 臂——远端监听器在 **enter** 腿就终局返回时，`mount_execute` 直接返回，exit 腿从不发送。若该远端监听器注册在 `guard-timeout` 之内（即 `guard-timeout` 是外层，见上），`guard-timeout` 的 enter 腿已经 `insert` 但永远等不到 exit。当前装配里 `guard-timeout` 是最外层（manifest 行先于任何 authored-final 监听器），所以**今天不可达**；但 `mount_execute` 的注册序由 `METHOD_REGISTER_LISTENER` 的到达顺序决定（`fr-tools/src/service.rs:1557-1561`），任何晚注册的 execute 阶段插件都排在外层之后，也就是内层——只要它返回 `Final`，外层 `guard-timeout` 必留一条记录。
- 失败场景：将来接入一个「按工具名一律拒绝」的 execute 阶段策略插件（目前无，但 `tools` 的 register-listener 面是公开扩展点）。该插件对每次调用返回 authored final。`guard-timeout` 作为外层，每次调用 enter 插入一条 `budgets`，exit 从不执行，表按调用数线性增长；单会话十万次调用约 2 MB 常驻，插件重启才清。
- 修法：`fr-tools/src/service.rs` 的 `ExecReply::Final` 分支在返回前补发一条「exit 腿」帧（result 用 enter 腿的 authored result），或在 `fr-guard-timeout` 的 enter 腿把插入推迟到「确认 delegate」之后（但 enter 腿无法预知内层是否 final）。**更干净的做法**：`fr-tools` 的 `mount_execute` 在 `Final` 分支向该 endpoint 发一条 `{leg:"exit", token, result, deadline:None}` 的补偿帧，让所有 enter 都有配对 exit。补一条「enter 返回 Final 后 budgets 表为空」的钉测。

**5. `RunnerFailureRule` 的非门控签名可把「命令自己打印 runner 字样」误判为 runner 失败**

- 位置：`crates/fr-sandbox/src/provider.rs:158-186`（`runner_failure_rules`：`Bwrap`/`Seatbelt` 的 `allowed_exit_codes: None`）、`crates/fr-sandbox/src/diagnostics.rs:77-140`（`classify_runner_failure`）、消费点 `crates/fr-shell/src/executors.rs:954-962` 与 `:1150-1166`。
- dsh 对位：`packages/sandbox/sandbox-local/src/index.ts:230-250` 的 `RUNNER_FAILURE_RULES` 与 fr 逐字一致，dsh 注释明确解释「bubblewrap's current fatal paths exit 1 but its public contract does not reserve that status」——即 dsh 也知道这条规则是**签名-only**。消费点 `packages/shell/bash-sandbox/src/index.ts:112-121`（`decorateResult`）与 fr 的 `executors.rs:954-962` 同形。
- 问题：`classify_runner_failure` 的判据是「非零退出 + 可选 exit 码门 + 任一 fatal 签名命中一行（剔除 informational 行后）」。对 `bwrap: ` 这条规则，任何**在 bwrap 内部运行**的命令往 stderr 打印以 `bwrap: ` 开头的行（例如脚本自己 spawn 一个 bwrap、回显一段含该前缀的日志、或被测程序本身就叫 bwrap），非零退出时都会被分类为「runner 未能启动」，进而 `executors.rs:955-962` 抛出 `sandbox_unavailable_text`，把「命令失败」升级成「沙箱后端不可用」。
- 失败场景：`bash -c 'echo "bwrap: oops" >&2; exit 3'` 在 read-only 沙箱下运行。真实原因是脚本退出 3；`classify_runner_failure` 返回 `Some("bwrap: oops")`，工具层据此把结果标成 `SANDBOX_UNAVAILABLE`，用户看到「本机无可用沙箱后端」而非「命令失败」。
- 定级理由：dsh `diagnostics.ts` 的 `classifyRunnerFailure` 与消费点同形，因此这是**忠实移植**；但 PRD 19.2 的偏离门槛只覆盖「不可避免」，此处可修（分类点先要求「runner 进程已启动且立即非零退出」的窗口条件，或给 bwrap/seatbelt 也加 `allowed_exit_codes`）。定 P1 而非 P2 的理由是**方向性**：误分类把「命令自己失败」变成「沙箱坏了」，而 `sandbox_unavailable_text` 的文案正是「otherwise switch the consumer to danger-full-access」——即在安全上诱导操作员放宽沙箱。若用户裁决「与 dsh 保持一致优先」，可降为 P2 并在此记录该裁决。

---

### P2

**6. `fr-sandbox` 的 `baked_default_mode_from` 契约与 schema 默认值不一致，且 `workspace-root` 行键完全无效**——`PolicyHome::new` 用 `PolicyConfig { mode: baked_default_mode()?, workspace_root: None }`（`plugin_shell.rs:264-267`），`workspace_root: None` 恒回落 `current_dir()`。而 `fr-schema` 的 `sandbox_row()`（`registry.rs:1481-1496`）声明了 `workspace-root` 键，dsh `sandbox-policy/src/index.ts:130-131` 也读 `config.workspaceRoot`。用户 patch 写 `workspace-root: /srv/ws` 时 fr 静默忽略。属 P0 同源但单独可修（即使 P0 修好 config 投递，`PolicyHome::new` 也需接受行值）。

**7. `baked_default_mode_from(None) = Some(WorkspaceWrite)` 与 schema 默认 `read-only` 相反**——`plugin_shell.rs:303-305` 在 `FR_PERMISSION_MODE` 缺席时返回 `WorkspaceWrite`，而 `fr-schema/src/registry.rs:1486-1490` 的 `sandbox_row()` 声明默认 `read-only`,dsh `sandbox-policy/src/index.ts:113` 也是 `default('read-only')`。两者的差异是**故意的**（bundle 表达式 `env.FR_PERMISSION_MODE ?? 'workspace-write'` 确实是 `workspace-write`，见 `findings.md:1995-1996` 的「烘焙两层并存」记录），但注释（`policy.rs:42-48`）把 `read-only` 说成「fail-safe default」而实际生效的是 `workspace-write`，读者会被误导。建议在 `baked_default_mode_from` 的文档里写清「本函数是装配层表达式值；域默认 `read-only` 仅在本文件被直接构造时生效」，并加一条钉测同时钉两个值（已有 `two_default_layers_coexist`，建议扩注释）。

**8. `fr-approval` 的 `expect("answerer lock")` 在 FFI 栈内**——`lib.rs:223`/`:331`/`:347`/`:435` 四处 `lock().expect(...)`。`request`/`decide`/`register_answerer` 的调用栈可经 `fr-tools` 的 `WireApprovalSeam` 上溯到 `crates/fr-approval/src/plugin_shell.rs` 的 `unsafe extern "C" fn call`。若某 answerer 在持锁期间 panic（`decide` 收集 `Arc` 后释放锁再调用，实际不会有；但 `register_answerer`/`unregister_answerer` 可被并发调用），中毒后的 `expect` 会在 `extern "C"` 栈内 panic → abort 宿主。这与 `fr-tools` 统一用 `recover()`（`PoisonError::into_inner`）的判例不一致。修法：改用 `recover` 形态。

**9. `fr-permission-presets` 的 `catalog()` 每次重新 `derive` 而忽略 `PermissionPresets.default_preset`**——`lib.rs:466-495` 的 `catalog` 用 `derive_of(&self.presets, &empty, mode, self.approval_default)` 算 `default_preset`，而 `try_new` 已解析出的 `self.default_preset`（含用户 `default-preset` 覆盖）未参与。`default_options` 与 `options` 也直接从 `self.presets` 全量列举。后果：用户 patch 设 `default-preset: read-only` 后，`catalog().default_preset` 仍返回 `workspace-write`（推导值），与 `default_preset()`（`lib.rs:399-403`，返回 `self.default_preset`）不一致。**注意**：P0 修好配置投递后此条才可触发；当前 `baked_default_preset() = None` 使两者巧合相等。属 P0 的连带缺陷，记录待修。

**10. `fr-sandbox` 的 `METHOD_CONTEXT_TEXT` 对 agent 键的回退掩盖了 `sessionId` 的缺失**（**已修（Phase 18，2026-11-21）**：会话键解析收为 `fr_wire::context::context_session`，未知键改为明确拒绝而非静默空串，canonical `sessionId` 优先、legacy `agent` 兼容；sandbox / approval / working-directory 三处同源。钉测 sandbox `context_text_refuses_an_unknown_carrier_and_reads_both_known_ones`、approval `context_text_round_trips` 与 working-directory 的 `serve_context_text_returns_the_bare_string`，以及 `fr-system-prompt` 的 `the_context_key_set_is_pinned_to_the_serialized_shape` 把闭集钉到 `WireAssembleContext` 的序列化字段集。变异：删未知键门 → 三条全红。）**
——`service.rs:140-160` 用 `request.get("agent").or_else(|| request.get("sessionId"))`，但 `context_text` 的语义是「一个 agent 的策略陈述」；两者皆缺时才返回空串。问题是 `fr-system-prompt` 的 context 装配实际传的是 `sessionId`（`findings.md` 记录「the first real assemble caught the wrap」），而 `agent` 键是遗留形状。一旦装配层改回传 `agent` 之外的键（如 `environment`），该端点会静默返回空串而非报错。建议：只在 `sessionId` 缺席且 `agent` 也缺席时返回空串，否则对未知键返回明确拒绝。

**11. `fr-guard-repeat-reminder` 的 `argumentsPreviewChars` 键与 schema 的 `arguments-preview-chars` 不一致**——`lib.rs:86` 读 `argumentsPreviewChars`（camelCase），而 `fr-schema/src/registry.rs:1537-1543` 声明 `arguments-preview-chars`（kebab）。PRD 19.2 item 3 规定配置键转 kebab。当前 `shell` 传的是 `BASE_CONFIG`（`plugin_shell.rs:45`，内含 camelCase），所以内部一致；但一旦按 P0 修法改成读行 config（kebab），`RepeatGuard::try_new` 会读到缺省 `500` 而忽略用户值。属 P0 的连带项，记录待修。

---

### P3

**12. `fr-permission-presets` 的 `current()`/`pin_initial_permission` 每次全量读日志**（**已修（Phase 18，2026-11-21）**：审核建议的 `stateOf` 在本插件会自环——本插件注册 fold 型投影，无 cell 时 relay 回调本激活 fold 端点，同线程重入即 `STATUS_REENTRANCY`（Phase 12 P2-5 已裁的同型判例）。故沿用等价修法：`SessionLog::read_all` 换为 `read_from(id, from)`，`SessionSlot` 记每会话水位与日志身份（`id`+`createdAt`，两字段皆必填），首次读全量、其后只读增量；`session/disposed` 监听回收条目，重建身份被采纳以免退化为永久全量读。钉测 `the_self_read_folds_the_whole_log_once_and_then_only_the_tail`（reads == [0, 1]）、`forget_session_drops_the_fold_entry`、`a_recreated_session_resets_the_fold_instead_of_trusting_the_watermark`、`a_failed_cold_fold_does_not_leave_an_entry_behind`。变异：`from` 恒 0 / 删身份采纳 / 删冷条目回收 → 各自红。）**
——`projection_state`（`lib.rs:735-741`）调 `log.read_all(session)` 再 `fold_permissions`。与 M05 记录的 `fr-working-directory` 同族，是全仓「每次读都全量折叠」模式的第 N 处。功能正确，但长会话（万条事件）下每次 `/permission` 命令都 O(n)。建议接入 session-projections 的 `stateOf`（该 crate 已注册 `permissions` 投影，`plugin_shell.rs:290-300`）。

**13. `fr-sandbox` 的 `writable_roots` 在 `TMPDIR` 指向 `/tmp` 时返回两条而非三条**——`roots.rs:58-75` 的 dedupe 逻辑正确，`roots.rs:88-110` 的测试已分档断言（`canonical_tmp == "/tmp"` → 2 条，否则 3 条）。这是**正确行为**（dsh `roots.ts:47-51` 的 `new Set(...)` 同形），但注释「A temp dir that is itself /tmp collapses the grants into a two-entry list」放在测试里容易被读成「降级」；建议注释改为「按 dsh 的 Set 语义去重」。

**14. `fr-landlock-run` 的 `parse` 对 `--probe` 的位置敏感但不报错**——`bin/fr-landlock-run.rs:150-200`：`--probe` 只有在 `args.len() == 1` 时生效，否则 `fail_usage("--probe takes no other arguments")`。这与 C 原版 `main.c:152-157` 的 `argc != 2` 完全同构（正确移植）。但 `--probe` 与 `--ro`/`--rw` 混写时错误信息只说「takes no other arguments」，不指出冲突项。建议在文案里带上实际多余的参数（dsh 也不带，属可选改进，不构成偏差）。

---

## 审核方法说明

- **覆盖声明**：本模块 16.5k 行按风险聚焦通读。`fr-approval`（三文件全文）、`fr-sandbox`（`escalation.rs`/`policy.rs`/`roots.rs`/`path_boundary.rs`/`seam.rs`/`service.rs`/`plugin_shell.rs`/`provider.rs`/`diagnostics.rs`/`profiles.rs`/`bin/fr-landlock-run.rs` 全文；`win/*` 约 2.6k 行按 `#[cfg(windows)]` 门后不可达，只核对了 `provider.rs` 的调用面与 `win/mod.rs` 的导出）、`fr-permission-presets`（三文件全文）、`fr-guard-timeout`（全文）、`fr-guard-repeat-reminder`（`lib.rs` 前 320 行 + `plugin_shell.rs` 全文）。**未逐行通读**：`fr-guard-repeat-reminder/src/lib.rs` 的 320-658 行（测试 + 详细提醒文本构造）、`fr-sandbox/src/bin/fr-windows-acl-run.rs`（Windows-only）。
- **实证清单**（`/tmp/fr-review/m10/`）：
  - `sandbox_config_probe.rs`：真 `setup`/`call`/`teardown` 三入口，喂 `{"mode":"read-only"}` 得 `{"mode":"workspace-write"}`——P0 的直接证据。探针以 `crates/fr-sandbox/examples/` 临时文件形式编译运行，验证后删除，生产树 `git status --porcelain crates/` 为空。
  - 交叉核对：`~/project/dougong/crates/dougong-dylib/src/lib.rs:2820-2827`（config 送达 `setup`）与 `:3523-3545`（`activation_config_reaches_setup_verbatim` 回归测）共同证否「dougong delivers no config」断言。
- **本轮主动撤回的初读误判**：
  - 「`fr-approval` 的 `unregister_answerer` 用 `position` 扫描会让后续 token 漂移」——本仓 `register_answerer` 用单调 `next_answerer_id` 而非位次（`lib.rs:329-333`），`unregister` 按 id 删除（`:344-357`），设计自纠正确。
  - 「`escalation_hint_marker` 的破折号可能被品牌替换」——逐字比对 dsh `escalation.ts:70-73`，`—`（U+2014）一致，非偏差。
  - 「`fr-permission-presets` 的 `CUSTOM_PRESET` 可作为 switch target」——`command_permission`（`lib.rs:520-546`）先 `self.names().contains(&name)`，`custom` 不在 `names()` 里，正确拒绝。
  - 「`fr-sandbox` 的 `provider.rs` 对 `runner_command` 断言 full enforcement 是 fail-open」——dsh `index.ts:400-410` 同形（操作员显式声明即承担），且 `validated()` 强制 `runnerFailureSignatures` 非空（`:203-224`），非 fail-open。
- **修复切片建议顺序**：P0（配置投递）→ P1-2（审批取消通道）→ P1-4（budgets 表）→ P1-5（runner 失败分类）→ P1-3（PinLane）→ P2 连带项（6/7/9/11 与 P0 同片修，8/10 独立）→ P3。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

4 条未修项全部处置完毕（Phase 0 盘点前已有 7 条修完、3 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P1-3 PinLane worker 在 teardown 后仍可能写日志、失败只进 stderr、通道无界 | **已修（Phase 19 补修（分片时漏入）：`sync_channel(64)` + `try_send` 满道 fail-closed、teardown 2s 预算轮询 `is_finished` 超时弃线+诊断、失败经 `PinFailures` 计数并在 teardown 汇总）** | `a_full_pin_lane_refuses_the_seed_rather_than_parking`、`a_pin_failure_lands_in_the_teardown_record`、`teardown_abandons_a_wedged_pin_worker_within_the_budget` |
| P1-5 RunnerFailureRule 非门控签名把「命令自己打印 bwrap 字样」误分类为 runner 失败 | 已修（Phase 2） | `a_signature_only_rule_needs_an_empty_stdout_witness` |
| P2-10 METHOD_CONTEXT_TEXT 对 agent 键的回退掩盖 sessionId 缺失，未知键静默返回空串 | 已修（Phase 18） | `context_text_refuses_an_unknown_carrier_and_reads_both_known_ones`、`the_context_key_set_is_pinned_to_the_serialized_shape` |
| P3-12 permission-presets 的 current()/pin_initial_permission 每次全量读日志折叠 | 已修（Phase 18） | `the_self_read_folds_the_whole_log_once_and_then_only_the_tail` |

<!-- review-status:end -->
