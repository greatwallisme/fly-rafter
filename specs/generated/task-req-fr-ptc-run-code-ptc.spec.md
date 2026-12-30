spec: task
name: "run_code / PTC"
tags: [requirements, generated-draft, ptc, tools]
satisfies: [REQ-FR-PTC]
---

<!-- lint-ack: bdd-rule-grouping — 36 场景按需求条款 REQ-FR-PTC-1..13 平铺即规则分组镜像，同 fr-mcp 判例不再二次分组 -->
<!-- lint-ack: bdd-implementation-detail-step — 「访问其变量/访问第一次的变量」为 persistent 状态保留行为的自然语言陈述，无 UI 语义；钉测断言状态可见性 -->
<!-- lint-ack: bdd-implementation-detail-step — 「分别请求同模式、更宽模式与非目标模式升级」为审批升级三分支的行为枚举，非页面操作 -->

## Intent

run_code 是程序化工具调用（PTC）入口：TypeScript scoped-REPL 程序（仅可擦除语法，strict，显式 inspect 输出），按 stateOwner 复用保留的 Node 子进程（无 owner 时临时进程），全链路 1:1 对齐 dsh 0.4 PTC 运行时。fr-ptc 单 crate 承载：node 子进程 wire 协议宿主侧、子进程 JS 运行时资产（1:1 手搓移植内嵌）、run_code 保留传输定义与安装、子调度司机 lane、声明生成与 tools:sdk/tools:ptc-only 系统提示词 section、配置 rail 默认值。

## Decisions

- fr-ptc MUST 以 scoped-REPL 求值 TypeScript（strip-only 类型擦除；strict；顶层声明在后续程序间按值复制；无 owner 时全新 Node 子进程，有 stateOwner 时按 owner 复用）；会话状态仅经显式 stateOwner 保留；文件系统访问 MUST 按沙箱策略执行（非禁止）；进程在沙箱策略执行世界中启动；沙箱 seam 不表达网络限制（如实承袭 dsh 事实）；语言 flavor 仅 TypeScript（对齐 dsh 0.4 TYPESCRIPT_FLAVOR 文本）。
- D1（2026-11-07 用户裁决 1A）：strip 在**子进程侧**执行——boot/run 帧 `code` 字段携带原始 TS 程序，wire 帧格式（4 字节 BE u32 长度前缀 + JSON 体，bootstrap version 6 握手）不变；子进程入口 stripTypeScriptTypes 后以 scoped-REPL evaluator 求值；strip 抛错归类 exception 且程序不执行；该载体偏差为 fr 宿主非 node 的不可避免架构事实，行为与 dsh 等价，不登记 PRD 19.2。
- wire 帧协议 MUST 对齐 dsh channel.ts/json-wire.ts/protocol.ts 的帧上限、有界写队列、流式 stdout、崩溃分类、bootstrap protocol 6 握手（不匹配拒绝）；image token 与 binding `{value, inspection?}` 回包 MUST 对齐；实现于 fr-ptc（tokio + 子进程）。
- 失败分类全集 `exception | timeout | abort | worker-exit | invalid-output | output-limit | protocol | sandbox-unavailable`，全部 fail-closed；触发条件 MUST 精确：exception=strip 抛或程序抛；timeout=wall 计时器；abort=取消信号且非超时；worker-exit=先行退出/输出流失败/清理失败；invalid-output=最终值非 lossless JSON；output-limit=completion value 超出预算（输出文本/图片截断不算失败）；protocol=非法帧/坏 log/坏 call id（须严格递增）/未声明绑定/pending 双上限（128 个与 128MiB）/bootstrap 版本不匹配；sandbox-unavailable=SandboxUnavailableError 或 runner spawn 规则。
- 能力面：工具以全局 async 函数注入（`await tools.name(args)`），参数/返回值必须 lossless JSON；程序 MUST 用 `inspect(...values)` 显式输出（字符串原样、非字符串 util.inspect、直接 inspect 文本型工具结果显示宿主 inspection 文本、Image 以 image 输出、嵌套 Image 按顺序输出；返回值/最终表达式不自动显示）；`console` 保留但不鼓励；输出（文本+图片）计入共享字节预算，超限截断并置 `outputTruncated: true` 且继续执行；`timeout-ms` 预算超时归类 'timeout'。
- 绑定名校验：binding global 须匹配 `^[A-Za-z_][A-Za-z0-9_]*$` 且不在 ECMAScript∪Python 保留字并集、不在 RESERVED_BINDING_GLOBALS（`console`、`__dsh_main__`、`__builtins__`、`__name__`、`__debug__`）；error class 名同规则且不得与 global 重名；error member 名非空且不在 RESERVED_ERROR_MEMBERS（`name`/`message`/`stack`/`args`/`with_traceback`/`add_note`）且非 dunder 形（`/^__.+__$/`）；dunder 与 `__proto__` 在绑定 global 位 MUST NOT 拒绝；`__proto__` 成员名 MUST 按普通 own key 注入（null-prototype 宿主 defineProperty，child 同）（dsh bindings.ts:7-53、ptc.ts:686-694、ptc-runtime-node/src/bootstrap.ts:313-358、ptc-runtime/src/index.ts:42-89）。
- 声明生成：从当前注册工具 schema 生成 TS 绑定声明文本，经系统提示词 TOOLS_SDK section（order 5000）下发模型；工具按 name 字典序、键非裸标识符 JSON 引号、JSDoc 折叠转义 `*/`、additionalProperties!==false 追加 Record 重载、敌意 schema 降级 unknown；run_code 为 registry 保留传输（mode: ptc），不参与可过滤能力层（dsh tools/src/ts-types.ts:18-38,169-171,240-247）。
- 子调度：回流完整管线（含审批升级 approveEscalation），append `tool/ptc-dispatch-start` 与 `tool/ptc-dispatch`（parentCallId/subCallId 配对）；`max-parallel-sub-calls` 默认 10、submission-ordered；嵌套调用携带外层 `tool_step`，PTC binding 按该 step 固定；沙箱策略切换中止在跑程序。MCP/工具图片结果中匹配最终 content attachment 的块 MUST 在程序中变为 `Image`（含 attachmentId/path/width/height），不可读/未全部替换时保留原始值并把完整 content 延后到模型上下文；`read_image`/`cua` 返回单个 Image。
- 默认且唯一执行形态是 scoped-REPL：有 stateOwner（通常为 agent，除非本地沙箱升级或同 runtime 嵌套占用）时每 owner 一个受限保留 Node 进程、单并发；换沙箱模式/workspace root MUST 自动 retire 旧进程并新建（发 `ptc-runtime/state-lost`）；`execution-mode`/`script-persistence`/`repl-scoped` 仅接受旧默认值作为 no-op；`disable-node-api` 限制全局与 import；`stop-grace-ms` 控制协作停止等待。
- node 缺失时该工具调用 fail-closed 报错，系统其余部分零影响；Python 后端不在范围；caller 取消导致的 abort MUST 映射为 `ABORTED`（AbortError），其余运行时失败（timeout/worker-exit/exception/invalid-output/output-limit/protocol/sandbox-unavailable/运行时本地 abort）为 `CODE_RUN_FAILED`；`ptc-runtime/state-lost` 发一次并驱动 pre-step 的 `<system-reminder>` 重建提示。
- 子调用协议 MUST：子调用 id 形如 parent 加 ptc 加序号且严格递增；pending 双上限（128 个与 128MiB）；dispatch-start 于真正获得槽位时追加；dispatch-log waterfall 听众抛错 contained 回退不传播；logWork 超过子并发上限应用背压排队；abort 时排队未启动者 abandon 不记日志（dsh ptc.ts:447-532,613-620,662、tools/src/index.ts:1331-1341）。
- 审批升级 MUST：permissions 与 justification 成对非空；同模式免审、升级须严格更宽（目标仅 workspace-write 与 danger-full-access）；rejected、cancelled、unavailable 一律抛错（dsh escalation.ts:41-63,165-217）；升级逻辑复用 fr-sandbox escalation.rs（approve_escalation/validate_escalation_args 已内建），fr-ptc 只做参数校验与接线。
- mode:ptc 下模型直接工具调用（非经 run_code 程序）MUST 在策略管线前坍缩终结：UNKNOWN_TOOL 加路由文本，绕过 pre-execute 与 guards（dsh tools/src/index.ts:1461-1482）；fr-tools registry 已内建 collapses/resolve_execution/visible_tools 与逐字路由文本（registry.rs:487-556,1195-1201），本片零行为改动只补钉测。
- PTC 运行时默认值 MUST：execution-mode 'per-call'、timeoutMs 120000、maxTimeoutMs 600000、maxOutputBytes 67108864（64MiB）、maxOldGenerationSizeMb 512、maxMessageBytes 134217728（128MiB）、maxPendingCalls 128、graceMs 3000；validate 规则逐字对齐 dsh config.ts:50-61（正有限、timer≤2147483647、maxOutputBytes≥4 安全整数、maxMessageBytes≤u32、余者安全整数）。
- D2（2026-11-07 用户裁决 2A）：node 可执行**运行期 PATH 解析**（对齐 dsh subprocess.resolveExecutable 语义；spawn 前解析、ENOENT/EACCES→sandbox-unavailable 分类路径）；node 缺失→该调用 fail-closed 明确报错；零新配置键、零 PRD 19.2 登记。
- crate 形态：单 crate fr-ptc（cdylib+rlib、doctest=false，fr-mcp 判例）；子进程 JS 资产（process/bootstrap/channel/json-wire/output-json/environment/persistent-process 的 1:1 手搓移植，纯 JS 形状可被 node 原生 strip-only 装载）经 include_str! 内嵌，`--input-type=module --eval` 启动（对齐 dsh source 模式 scriptBootstrapArgs，免 confine 文件可见性问题）。
- 保留传输安装：fr-ptc 经 wire 调 tools set-ptc-transport 安装 run_code 定义（承载=fr-tools 内建 WireToolDefinition 转发 fr-ptc execute 端点；fr-tools registry.rs:352 执法点；RUN_CODE_NAME 保留名注册拒绝 registry.rs:384 已内建）；run_code schema 的 description/parameters 为语言感知 getter（TS function-body flavor 逐字）。
- 系统提示词双 section：fr-ptc 经 system-prompt 缝注册 tools:sdk（order 5000，render 空条件=调用 scope 非 ptc mode）与 tools:ptc-only（order 800，PTC_ONLY_INSTRUCTION 逐字「`run_code` is the only tool you can call directly — a tool call naming any other tool fails. Reach every tool the SDK declares below from inside the program.」）。
- 子调度载体：fr-ptc 桥内单 driver lane（commit 队首 settled 先提交、exclusive 屏障至 commit 完成、启动前懒重分类 execution_mode、logWork 背压、abandon 不记日志），staged 调用 fr-tools prepare_scheduled/dispatch_scheduled/finalize_scheduled/finish 与 shape_dispatch_log（contained 回退内建于 fr-tools service.rs:1451）。
- 策略切换中止：fr-ptc 自听 durable sandbox/mode 事件实现 PtcCalls 会话串行化（同 session 串行、变化即中止 mode 不同调用）与 PolicyProcesses 进程失效；fr-sandbox 拉模式 fold 不改。
- stateOwner 语义：owner=agent 按 session 键控；agent teardown→release(agent) 释放在跑 persistent 进程；stateOwner 缺席的运行用一次性进程。
- 图片与上下文透传：子调用成功结果含 image block → 经执行面 defer 用户消息（source ptc-mode）；additionalContexts 透传；concludesTurn 仅成功结果可携带。
- 测试基座：真 node e2e（本机 v24.22.0；CI 装 node 对齐 PRD 745）+ 全缝脚本化 fake 单测；e2e REQUIRED_ARTIFACTS 翻转（host_boot.rs:214 移除 fr-ptc pending、ptc_run.rs 新文件）。

## Boundaries

### Allowed Changes
- crates/fr-ptc/**（新 crate：宿主桥/子进程资产/声明生成/配置/单测）
- crates/fr-schema/src/registry.rs（ptc rail 行声明）
- crates/fr-tools/src/service.rs（set-ptc-transport 安装臂：WireToolDefinition 承载的 wire 方法，坍缩/可见性零语义变更）
- crates/fr-tools/src/registry.rs（仅测试模块：保留传输可见性/坍缩钉测）
- Cargo.toml（members 增 crates/fr-ptc）
- crates/fr/tests/ptc_run.rs（新 e2e）
- crates/fr/tests/common/**（共享脚本 mock 读取器；单次 read 会让脚本应答错位）
- crates/fr/tests/host_boot.rs（fr-ptc pending 翻转）
- crates/fr/tests/mcp_run.rs（排除注释更新）
- specs/generated/task-req-fr-ptc-run-code-ptc.spec.md（本合约）
- doc/prd.md（仅 4.5 表 fr-ptc 行补全形态注记，若需要）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目（PTC Python 后端、webworker runtime、Electron embedded launch 等）
- 子进程 JS 资产禁外部 npm 依赖、禁 node 以外运行时
- 不得改 fr-sandbox 拉模式策略折叠（fr-ptc 只监听不改 fold）
- 不得给 fr-tools 坍缩/可见性行为引入任何语义变更（仅补测试）

## Completion Criteria

Scenario: run_code happy path
  Test:
    Package: fr
    Filter: run_code_happy_path
  层级: e2e
  替身: 真 node v24 子进程 + 假工具服务（command 注入）
  假设 模型提交合法 TS 程序调用两个工具
  当 子进程执行完成时
  那么 返回结果为 lossless JSON，日志含 tool/ptc-dispatch-start 与 tool/ptc-dispatch

Scenario: 不可擦除语法 fail-closed 拒绝
  Test:
    Package: fr
    Filter: non_erasable_syntax_fails_closed
  层级: e2e
  替身: 真 node v24 子进程
  假设 程序含 strip-only 模式不可擦除的语法（enum）
  当 子进程装载程序时
  那么 fail-closed 报错且不执行程序（归类 exception）

Scenario: 超帧上限归类 protocol
  Test:
    Package: fr-ptc
    Filter: frame_over_limit_is_protocol
  层级: unit
  替身: 脚本化内存控制管道
  假设 一帧超过协议帧上限
  当 帧解析时
  那么 该调用以 protocol 失败分类结算

Scenario: 大输出触发有界写队列背压
  Test:
    Package: fr-ptc
    Filter: write_queue_backpressures
  层级: unit
  替身: 慢消费脚本化管道
  假设 子进程 stdout 大量输出
  当 写队列达到上限时
  那么 应用背压，不无界缓冲

Scenario: 程序超时归类 timeout
  Test:
    Package: fr-ptc
    Filter: deadline_expires_as_timeout
  层级: unit
  替身: 脚本化假子进程（不发 done）
  假设 程序超过 timeout-ms 预算
  当 预算耗尽时
  那么 失败分类为 timeout 且 fail-closed 返回

Scenario: 子进程异常退出归类 worker-exit
  Test:
    Package: fr-ptc
    Filter: premature_exit_is_worker_exit
  层级: unit
  替身: 脚本化假子进程（立即退出）
  假设 子进程非正常退出
  当 结算时
  那么 失败分类为 worker-exit 且 fail-closed 返回

Scenario: 输出超预算截断并继续执行
  Test:
    Package: fr-ptc
    Filter: output_limit_frame_is_output_limit
  层级: unit
  替身: 脚本化假子进程（超额 log 帧）
  假设 程序输出超过共享字节预算
  当 结算时
  那么 保留适配前缀、标记 outputTruncated 并继续执行到 done

Scenario: 非 lossless JSON 值被拒
  Test:
    Package: fr
    Filter: lossy_arguments_reject_call
  层级: e2e
  替身: 真 node v24 子进程 + 假工具服务
  假设 程序以不可 lossless JSON 化的参数调用工具
  当 该调用在程序内结算时
  那么 该子调用以『binding arguments must be lossless JSON』拒绝，程序可捕获继续

Scenario: 保留名绑定被拒
  Test:
    Package: fr-ptc
    Filter: reserved_globals_are_rejected
  层级: unit
  替身: 纯函数校验（无进程）
  假设 绑定 global 声明为 "console"、"__dsh_main__"、"__builtins__"、"__name__"、"__debug__" 或 ECMAScript/Python 保留字
  当 绑定名校验时
  那么 拒绝该程序（__proto__ 与 dunder 形在 global 位不在拒绝集，分属本组另两场景）

Scenario: TOOLS_SDK 声明覆盖全部工具
  Test:
    Package: fr-ptc
    Filter: sdk_section_covers_registry
  层级: unit
  替身: 假注册表+假 system-prompt 缝
  假设 registry 已注册全部内置工具
  当 生成 TS 绑定声明文本并经 order 5000 section 下发时
  那么 声明覆盖全部注册工具 schema（排除 run_code 自身）且非 ptc scope 渲染空文本

Scenario: 子调度回流完整管线并触发审批
  Test:
    Package: fr
    Filter: subdispatch_reruns_pipeline
  层级: e2e
  替身: 真 node v24 子进程 + 假工具服务（含审批门）
  假设 程序内子调用命中需审批操作
  当 子调度回流管线时
  那么 走同一审批 seam（asked/decided 对落日志），未应答则 fail-closed

Scenario: 子调用并发上限 submission-ordered
  Test:
    Package: fr-ptc
    Filter: queued_calls_start_in_order
  层级: unit
  替身: 假 staged scheduler（延迟可控）
  假设 程序发起 11 个子调用且上限为 10
  当 并发提交时
  那么 第 11 个排队，完成一个放行一个，dispatch-start 按获得槽位顺序追加

Scenario: 沙箱策略切换中止在跑程序
  Test:
    Package: fr-ptc
    Filter: mode_change_aborts_program
  层级: unit
  替身: 假事件镜像（durable sandbox/mode）+ 假子进程
  假设 程序运行中权限模式切换
  当 切换事件结算时
  那么在跑程序被中止（归类 abort），同 session 后续调用待前任清理后准入

Scenario: scoped-REPL 状态跨调用保留
  Test:
    Package: fr
    Filter: persistent_state_survives
  层级: e2e
  替身: 真 node v24 REPL 子进程
  假设 同一 state owner 连续两次调用（默认 scoped-REPL）
  当 第二次调用访问第一次的顶层声明时
  那么 状态按值复制可见

Scenario: node 缺失仅该工具报错
  Test:
    Package: fr-ptc
    Filter: missing_node_fails_call
  层级: unit
  替身: 假解析器（返回 not-found）+ 隔离 registry 环境
  假设 运行环境无 node
  当 调用 run_code 时
  那么 该调用报明确错误，系统其余部分零影响

Scenario: run_code 不参与可过滤能力层
  Test:
    Package: fr-tools
    Filter: run_code_survives_filtering
  层级: unit
  替身: 内存 registry+假 transport
  假设 配置了工具过滤能力且已安装 ptc transport
  当 应用过滤时
  那么 run_code 仍注册（mode 为 ptc 的保留传输），不可被过滤移除

Scenario: 程序 stdout 流式回传
  Test:
    Package: fr
    Filter: stdout_streams_before_exit
  层级: e2e
  替身: 真 node v24 子进程
  假设 程序持续输出 stdout
  当 程序未结束时
  那么 输出已流式回传宿主，不等待进程结束

Scenario: 子调用 id 与 pending 上限
  Test:
    Package: fr-ptc
    Filter: pending_caps_are_protocol
  层级: unit
  替身: 脚本化假子进程（并发 call 洪水）
  假设 程序并发提交超过 pending 双上限（128 个或 128MiB）
  当 host 结算时
  那么 超限以 protocol 失败，id 非严格递增亦然

Scenario: 升级路径判定
  Test:
    Package: fr-ptc
    Filter: escalation_paths_resolve
  层级: unit
  替身: 假 approval 应答器
  假设 程序分别请求同模式、更宽模式与非目标模式升级
  当 approveEscalation 结算时
  那么 同模式免审、合法宽模式走审批、非法目标直接抛错、rejected/cancelled/unavailable 一律抛错

Scenario: 失败分类 exception 归类
  Test:
    Package: fr-ptc
    Filter: program_throw_is_exception
  层级: unit
  替身: 脚本化假子进程（done error=exception）
  假设 程序抛出异常（strip 阶段抛出由 e2e 不可擦除语法场景覆盖）
  当 结算时
  那么 失败分类精确为 exception 且 fail-closed 返回

Scenario: 失败分类 timeout 归类
  Test:
    Package: fr-ptc
    Filter: deadline_expires_as_timeout
  层级: unit
  替身: 脚本化假子进程（不发 done）
  假设 程序运行越过 wall 计时器预算
  当 结算时
  那么 失败分类精确为 timeout 且 fail-closed 返回

Scenario: 失败分类 abort 归类
  Test:
    Package: fr-ptc
    Filter: cancel_is_abort
  层级: unit
  替身: 脚本化假子进程
  假设 收到取消信号且并非超时路径
  当 结算时
  那么 失败分类精确为 abort 且 fail-closed 返回

Scenario: 失败分类 worker-exit 归类
  Test:
    Package: fr-ptc
    Filter: premature_exit_is_worker_exit
  层级: unit
  替身: 脚本化假子进程（先行退出/输出流失败/清理失败三臂）
  假设 子进程先行退出、或输出流失败、或清理阶段失败
  当 结算时
  那么 失败分类精确为 worker-exit 且 fail-closed 返回

Scenario: 失败分类 invalid-output 归类
  Test:
    Package: fr-ptc
    Filter: lossy_completion_is_invalid_output
  层级: unit
  替身: 脚本化假子进程（wire 值不可解码）
  假设 程序最终值非 lossless JSON
  当 结算时
  那么 失败分类精确为 invalid-output 且 fail-closed 返回

Scenario: 失败分类 output-limit 归类（completion 超预算）
  Test:
    Package: fr-ptc
    Filter: oversized_completion_is_output_limit
  层级: unit
  替身: 内存 ledger（completion 字节测量）
  假设 completion value 超出共享字节预算
  当 结算时
  那么 失败分类精确为 output-limit 且 fail-closed 返回

Scenario: 失败分类 protocol 归类
  Test:
    Package: fr-ptc
    Filter: bad_control_traffic_is_protocol
  层级: unit
  替身: 脚本化假子进程（非法帧/坏 log/坏 call id/未声明绑定）
  假设 出现非法帧、坏 log、非严格递增 call id、未声明绑定或 pending 双上限
  当 结算时
  那么 失败分类精确为 protocol 且 fail-closed 返回

Scenario: 失败分类 sandbox-unavailable 归类
  Test:
    Package: fr-ptc
    Filter: confine_failure_is_sandbox_unavailable
  层级: unit
  替身: 假 confine 缝（抛 SandboxUnavailableError）+ 假 spawn（ENOENT）
  假设 SandboxUnavailableError 或 runner spawn 规则命中
  当 结算时
  那么 失败分类精确为 sandbox-unavailable 且 fail-closed 返回

Scenario: __proto__ 绑定按 own key 注入
  Test:
    Package: fr-ptc
    Filter: proto_member_is_own_key
  层级: unit
  替身: 纯函数校验+boot 载荷断言
  假设 程序声明名为 __proto__ 的绑定成员
  当 宿主构建绑定声明时
  那么 不拒绝，boot 载荷按普通成员名携带（子进程 null-prototype defineProperty 注入为 own key）

Scenario: error 成员位 dunder 拒绝
  Test:
    Package: fr-ptc
    Filter: dunder_error_member_rejected
  层级: unit
  替身: 纯函数校验
  假设 程序在 error 成员位声明 dunder 名或 RESERVED_ERROR_MEMBERS 名
  当 绑定名校验时
  那么 以 RESERVED_ERROR_MEMBERS/dunder 规则拒绝；同名出现在绑定 global 位则放行

Scenario: 程序包装与严格求值
  Test:
    Package: fr
    Filter: wrapped_body_runs_strict
  层级: e2e
  替身: 真 node v24 子进程
  假设 模型提交含 top-level await 与 return 的合法 TS 程序，以及含 strict-only 违规的程序
  当 装载执行时
  那么 前者按 async function 体求值返回结果，后者以 exception 归类（包成 __dsh_program__ 经 stripTypeScriptTypes 后以 AsyncFunction('use strict') 求值）

Scenario: 控制 fd 跨 exec 存活
  Test:
    Package: fr-ptc
    Filter: install_control_fd_survives_exec_even_when_the_numbers_match
  层级: 单测（真 fork/exec 子进程）
  替身: 真 sh 子进程检查 /proc/self/fd/7
  假设 socketpair 的 child 端恰好落在控制 fd（7）本身，或落在其他编号
  当 子进程完成 fd 安装并 exec 后
  那么 控制 fd 两侧都保持打开；同号臂必须先清 FD_CLOEXEC（dup2 同值时不做任何事，裸 dup2 会让 exec 关闭该 fd，子进程 opener 以 EBADF 失败）

Scenario: 程序 fs 访问按沙箱策略
  Test:
    Package: fr-ptc
    Filter: policy_reaches_confinement
  层级: unit
  替身: 假 confine 缝
  假设 程序内子调用触发文件系统访问
  当 沙箱策略结算该访问时
  那么 解析后的策略原样送达 confine（danger-full-access 不 confine），不因 PTC 路径一律禁止

Scenario: PTC 默认值全表
  Test:
    Package: fr-ptc
    Filter: config_defaults_match_dsh
  层级: unit
  替身: 纯配置常量
  假设 部署未覆盖 ptc-runtime-node 配置
  当 读取生效配置时
  那么 execution-mode 'per-call'、timeoutMs 120000、maxTimeoutMs 600000、maxOutputBytes 67108864、maxOldGenerationSizeMb 512、maxMessageBytes 134217728、maxPendingCalls 128、graceMs 3000，validate 拒坏值

Scenario: 声明文本规范化
  Test:
    Package: fr-ptc
    Filter: declarations_follow_normalization
  层级: unit
  替身: 纯文本投影（无进程）
  假设 registry 含名称字典序交错、键含非裸标识符、JSDoc 含闭合序列的工具
  当 生成 TS 声明时
  那么 工具按 name 字典序、非裸键 JSON 引号、JSDoc 转义闭合序列、additionalProperties!==false 追加 Record 重载、敌意 schema 降级 unknown

Scenario: 换策略自动 retire 旧环境并新建
  Test:
    Package: fr-ptc
    Filter: release_before_policy_switch
  层级: unit
  替身: 假进程缝（Kernel 级）
  假设 persistent-in-memory 进程存活且请求切换沙箱策略
  当 策略切换结算时
  那么 先 release 旧进程再新建；进程存活期间同 owner 第二并发请求被拒

Scenario: dispatch-log 听众抛错 contained
  Test:
    Package: fr-ptc
    Filter: dispatch_log_error_falls_back
  层级: unit
  替身: 假 dispatch-log 端点（抛错）
  假设 dispatch-log waterfall 某听众抛错
  当 结算时
  那么 错误 contained 回退原文，不传播给程序或宿主

Scenario: 图片结果由桥接层决定程序 Image 或延后上下文
  Test:
    Package: fr-ptc
    Filter: image_result_defers_context
  层级: unit
  替身: 假执行面 defer 缝
  假设 子调用成功结果含 image block
  当 commit 结算时
  那么 结果图片经 defer 用户消息附加（source ptc-mode），additionalContexts 透传且 concludesTurn 仅成功结果可携带

Scenario: model-direct 调用在管线前坍缩
  Test:
    Package: fr-tools
    Filter: model_direct_call_collapses
  层级: unit
  替身: 内存 registry+假 transport
  假设 mode:ptc 下模型直接提交 run_code 以外的工具调用
  当 结算时
  那么 在策略管线前以 UNKNOWN_TOOL 加路由文本终结，绕过 pre-execute 与 guards

Scenario: inspect 显式输出与返回值不自动显示
  Test:
    Package: fr-ptc
    Filter: registration_carries_the_verbatim_definition
  层级: unit
  替身: 无（纯定义/文本断言）
  假设 scoped-REPL 工具定义与提示词
  当 模型读取 run_code 描述与 SDK 文本
  那么 描述要求 inspect(...values)、声明 Image/inspect、run_code 的 code 参数说明为程序

Scenario: caller 取消映射 ABORTED
  Test:
    Package: fr-ptc
    Filter: caller_cancellation_maps_to_aborted
  层级: unit
  替身: 直接构造 RunOutcome
  假设 runtime abort 且 caller 已取消
  当 映射 run_code 结果
  那么 错误码为 ABORTED 且消息为 tool call aborted

Scenario: 保留环境丢失发 state-lost
  Test:
    Package: fr-ptc
    Filter: state_lost_notifies_once_per_retained_environment
  层级: unit
  替身: 脚本化子进程 + 回调
  假设 已建立的保留环境被释放
  当 连续 release 两次
  那么 state-lost 回调每个环境只触发一次

Scenario: PTC 根注册表按 ToolStep 固定 binding
  Test:
    Package: fr-tools
    Filter: ptc_root_pins_bindings_by_step_and_switches_scopes
  层级: unit
  替身: 内存 registry + 假 transport
  假设 PTC 根已选择且捕获了一个模型 step
  当 替换注册并执行旧/新 step 的嵌套调用
  那么 旧 step 固定旧定义失败，新 step 固定新定义成功，切回 native 后直接可见

Scenario: inspect 显式输出且完成值不显示
  Test:
    Package: fr
    Filter: inspect_is_explicit_and_completion_is_discarded
  层级: e2e
  替身: 真 node v24 子进程 + 脚本化 Messages SSE
  假设 scoped-REPL 程序调用 inspect 并留下一个非 undefined 完成值
  当 run_code 结算
  那么 工具结果包含 inspect 文本且不包含完成值

Scenario: 超时协作停止保留环境
  Test:
    Package: fr-ptc
    Filter: timeout_preserves_a_cooperatively_stopped_environment
  层级: unit
  替身: 脚本化子进程（响应 revoke 后 done）
  假设 保留环境在 stop-grace 内确认 revoke
  当 墙钟超时结算
  那么 结果标记 retained variables were preserved 且下次运行复用进程

Scenario: 子调用预算按超时与速率计算
  Test:
    Package: fr-ptc
    Filter: sub_call_budget_follows_the_timeout_rate
  层级: unit
  替身: 无（纯预算计算）
  假设 max-sub-calls-per-minute 与 timeout 已解析
  当 计算 run_code 子调用预算
  那么 无超时为无界、有超时为 floor(timeout/60000*rate)

## Questions

- [x] Source trace: doc/prd.md#9.4: run_code/PTC 完整规格（wire、能力面、失败分类、子调度、persistent-in-memory、node 缺失），confidence: high（已通读 dsh 全源核实）
- [x] Replace pending test selectors with real test names before lifecycle verification.（45 场景已绑真测名：8 e2e + fr-ptc/fr-tools unit）
