spec: task
name: "内置工具集"
tags: [requirements, generated-draft, builtin-tools, tools]
satisfies: [REQ-FR-BUILTIN-TOOLS]
---

## Intent

内置工具是模型能力面。全部工具的参数级 schema 以 dsh docs/tool-catalog.md 为权威，需以生成式文档防漂移；plugin_market 明确不做。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- 2026-11-10 用户裁 Q2A：subagent 五工具族的目录常量由 scripts/generate-tool-catalog.py 从 dsh 源抽取生成 crates/fr-subagent/src/catalog_gen.rs；钉测 subagent_family_pins_the_catalog_tables 绑定其 37 场景。
- 第 17 节工具全集 MUST 实现：shell（bash、pwsh、persistent bash/pwsh，persistent 经 preset scoped 挂载且 minimal 默认）；文件（read、write、edit、read_image、glob、grep、str_replace_editor opt-in）；web（web_search、web_fetch）；任务状态（todo_write、create_goal/get_goal/update_goal、job_kill/job_list/job_output、schedule_create/delete/list/update）；交互（ask_user_question、exit_plan_mode）；会话查询（session_search、session_trace、session_event_read、session_event_search、session_event_trace）；PTY 六件套（terminal_open/read/send/signal/list/close，默认随 fr-tools-builtin 注册，`enable-run-in-background`/`max-result-bytes` 行配置驱动）；技能（skill、load_workspace_dependencies）；代码智能（lsp）；目录（working_directory）；内省管理（cordis_inspect_list、cordis_inspect_query、plugin_manager）。
- 每个工具的参数级 schema MUST 对照 dsh docs/tool-catalog.md 冻结，并以生成脚本产出 fly-rafter 的 tool-catalog 供 diff 验证。
- grep 工具 MUST 经内置 ripgrep 子进程（解析 PATH 上的 rg，`FR_RIPGREP` 可指认，打包期捆绑）；缺失时 grep 工具明确报错。
- ask 类工具（ask_user_question 等）在 headless 下 MUST fail-closed。
- MUST NOT 实现 plugin_market。
- web_search 与 web_fetch MUST 支持 provider 可换（deepseek-official / exa / perplexity / http 适配位）。
- shell 组单合同双 crate（Q92-A）：fr-shell 插件承载执行体与作业域（provide shell/subprocess/jobs），fr-tools-builtin provide 全部域服务与工具（Q93-A）；caller-abort kill 走 fr-shell jobs killByToolCall 载体（Q16a-6：fr-tools watcher require jobs 1008，fr-shell D31 grant jobs→tools；body 以切片 wait 释放实例锁承接）。
- 每工具参数级 schema 以 scripts/generate-tool-catalog.py 从 dsh docs/tool-catalog.md 抽取生成常量（Q95-A），--check 钉测防漂移；tool:bash/tool:pwsh 两 systemPrompt section 文本同脚本抽取自 dsh 工具源（2026-10-29 section-text 裁决，PRD 22 规则）；escalation 对、非 promote timeoutMs 文本与 pwsh Windows 附件段为注册时变体，留在组合源并由钉测覆盖。
- working-directory 域抽移 MUST（2026-11-05 18d 执行决策 47-3A）：域（workingDirectory 投影 stateVersion 1、ensure 存在臂+null 回填臂+消失恢复腿、set 空拒+目录腿+commit 同值早退、recovered/changed 两通知变体逐字、context 文本 ensure+取文本合一、`working-directory/change` 事件声明）=独立 fr-working-directory 插件：provide `working-directory` 服务（get/set/ensure/fold/context-text），inject `fs`/`session-persistence`/`agent`/`session-projections`/`system-prompt`（dsh session/working-directory index.ts:63 三项 inject+ambient agent 的 fr 声明纪律同形）；投影 fold 注册+context textProvider 注册+事件声明随域迁移至该插件激活序列；fs 腿经 fr-wire fs 面 resolve/stat/process_path（dsh ctx.fs.resolve+stat+processPath 对应）。Allowed += crates/fr-working-directory/**。
- working_directory 工具留位 MUST（Q93-A 聚合判例；dsh tool-working-directory index.ts:13 inject ['tools','workingDirectory'] 的 fr 映射）：工具本体/registration/schema/catalog 说明留 fr-tools-builtin；descriptor inject 增 `working-directory`；工具 set/ensure 两腿与 bash/skill/persistent 等域内 ensure 消费经 Seams `working_directory_ensure`/`working_directory_set` 走 wire require 到 fr-working-directory 服务（dsh 逐字文案经 require 错误链透传）。
- fr-working-directory config rail MUST：fr-schema 增 `fr-working-directory` 行=可选单键 `default-directory`（dsh defaultDirectory kebab 投影，绝对目录）；dylib 激活无 config 通道→缺省值烘焙 process.cwd()（fr-shell 键表文档载判例）。
- skills 面接线 MUST（2026-11-09 22h 用户裁选项1）：fr-tools-builtin 移除 `agent` 声明 inject；fr-agent-loop descriptor 声明 `skills`，并在 setup 以 D31 grant 把 `agent` 授予 builtin-tools（完成通知消费）。grant 目标未提交时 setup 按既有失败路径 fail-closed。

- 2026-11-15 用户裁 F3=C（内核 effect 化）：激活的跨插件注册由 ABI v8 `watch` 回滚——setup 先登记三个 `RELEASE_BY_OWNER` 交付目标，再执行 section/投影/工具注册；本地可失败构造前移、vocabulary ensure 与存储域打开置末、插件自有 worker 最后 spawn。失败 setup 的 effect 回滚由内核投递释放，无需手写补偿日志。成功 teardown 在 join 调度 worker 后向 storage-domain 发 `METHOD_CLOSE {domain: schedule}`；域名的 on_close 释放使同进程再激活可重开。
- BUILTIN-TOOLS-7 attachments 文件宿主路径选择子（2026-11-22 缺陷修复补遗）：`attachments` face 增 `METHOD_FILE_HOST_PATH`(9)（fr-wire services.rs，既有 1-8 不动）——`{ref: FileAttachmentRef}` → `{path: string|null}`，宿主路径来自 fr-attachment `LocalFileStore::file_host_path`（dsh attachment fileHostPath 对位）；无效引用拒绝 ATTACHMENT_NOT_FOUND 族（READ_FILE 同族）；fr-attachment 本地选择子与 fr-wire 表等值钉测绑定；消费方为 provider adapter 的 file 句柄文本投影链（REQ-FR-LLM-14）。

- terminal/persistent-shell 工具族落地（2026-12-17 决策 137）：terminal 六件套随 fr-tools-builtin 默认注册（tool:pty section 与 terminal finalize listener 同挂），行配置 enable-run-in-background/max-result-bytes 驱动 terminal_send 后台参数/后台禁用与 render/finalize 截断；persistent bash/pwsh 不全局注册，经 preset scoped overlay 挂载（minimal 默认），backend-type/timeout-ms/max-output-chars/description 行配置驱动 spawn/超时/截断/注册描述；preset managed allow 表纳入 lsp 与 terminal_* 遮蔽全局项。
- session-query 观察面分页 MUST（2026-12-16 缺陷修复）：`WireSessionQuery` 的 live read / persisted cold read 经 fr-wire 共享分页 helper（metadata probe 取 total，128 条分页，单页触发 16MiB ABI ceiling 时按实际跨度减半重试，兼容旧无 total 全量回复）累加完整事件；observe/preview/corpus 的全量事件语义不变，不再以单次回复读取超过上限的长日志。

- BUILTIN-TOOLS-8 ShellEnvRegistry 与 contributor 注册（PRD 19.2 条 25/143/144，2026-12-19）：五内置键 `FR_HOME`/`FR_SHELL`/`FR_SESSION_ID`/`FR_PROFILE`/`FR_PROFILE_DIR`；profile 对由 `with_launch_profile()` 在 `FR_PROFILE`/`FR_PROFILE_DIR` 均非空时成对进入 collect，缺席保持缺席；contributor 注册拒绝族逐字；`builtin-tools` 服务增 `METHOD_REGISTER_ENV_CONTRIBUTOR=206` 解码固定值信封 `{name, variables:{key:{description}}, values:{key}}` 并注册进同一 registry。

## Boundaries

### Allowed Changes
- crates/fr-tools-builtin/**
- crates/fr-tools/**
- crates/fr-shell/**
- crates/fr-attachment/**
- crates/fr-llm/**
- crates/fr-working-directory/**
- crates/fr-subagent/**（Phase 19：subagent 五工具族适配器与定义级钉测归位，Q93-A 域归属精神+PRD 4.5 唯一 crate 边界）
- crates/fr-wire/**（F3=C：三个 RELEASE_BY_OWNER 选择子）
- crates/fr-net/**（web_fetch/web_search 的 HTTP 站点；2026-11-17 追加：loopback 夹具声明
  `Connection: close` + transport 失败保留 ureq 原因）
- scripts/**（2026-11-10 用户裁 Q2A：工具目录抽取扩 subagent 五工具族）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 注册表含第 17 节全部工具
  Test: register_tools_enumerates_the_baked_section_17_names
  当 列举 ToolRegistry 时
  那么 含 shell、文件、web、任务状态、交互、会话查询、PTY、技能、lsp、working_directory 与内省管理的全部工具名

Scenario: session/disposed 关闭该 owner 的 PTY
  Test: session_disposed_closes_the_owners_ptys
  假设 一个 owner 拥有已发布 PTY 会话
  当 收到该会话的 session/disposed
  那么 owner 进入已处置集合、其 PTY 会话被关闭，且后续 spawn 在 liveness 栅栏处以 not the registered PTY owner 拒绝

Scenario: 崩溃兜底注册受管进程组并在结束时注销
  Test: a_published_terminal_registers_and_retires_its_host_exit_group
  假设 一个 PTY 会话被发布
  当 观察宿主退出注册表
  那么 会话的 shell 进程组被登记为进程退出时的强制终止目标，会话关闭后该登记被注销（不留可被后续 spawn 复用的组 id）

Scenario: terminal 六件套默认注册
  Test: register_tools_enumerates_the_baked_section_17_names
  假设 默认装配 fr-tools-builtin
  当 列举注册工具与 section 时
  那么 terminal_open/terminal_read/terminal_send/terminal_signal/terminal_close/terminal_list 六者与 tool:pty section、terminal finalize listener 均注册

Scenario: terminal 行配置驱动后台与结果帽
  Test: setup_config_reaches_the_terminal_and_persistent_bodies
  假设 fr-tools-builtin 配置 enable-run-in-background=false 且 max-result-bytes=96
  当 setup 后读取 terminal_send 执行与 render 面时
  那么 后台 terminal_send 被禁用且不调用 sendBackground，terminal render/finalize 截断到配置帽

Scenario: persistent shell 需 preset 挂载
  Test: standard_does_not_mount_persistent_shell
  假设 standard/ptc/cordis preset 未包含 persistent-bash/persistent-pwsh 行
  当 编译这些 preset 的工具计划时
  那么 无持久 shell overlay 挂载，lsp 与 terminal_* 全局项被 managed allow 表遮蔽；minimal preset 经 scoped overlay 挂载持久 bash

Scenario: persistent shell 行配置驱动执行
  Test: persistent_config_parses_and_pins_the_dsh_defaults
  假设 fr-tools-builtin 配置 backend-type、timeout-ms、max-output-chars 与 description
  当 解析配置并执行持久 shell 时
  那么 配置值按 dsh 默认/约束解析并驱动 PTY spawn 类型、命令超时、输出截断与持久工具注册描述

Scenario: 工具 schema 与 catalog diff 为空
  Test: generated_catalog_matches_the_dsh_sources
  假设 以生成脚本从真实装配产出 tool-catalog
  当 与冻结的参数表比对时
  那么 diff 为空

Scenario: ripgrep 缺失明确报错
  Test: missing_rg_fails_with_the_launch_text
  假设 PATH 与 FR_RIPGREP 均无 rg
  当 调用 grep 工具时
  那么 返回明确错误而非静默降级

Scenario: FR_RIPGREP 指认生效
  Test: fr_ripgrep_pointer_wins_over_the_bare_probe
  假设 FR_RIPGREP 指向一个 rg 可执行文件
  当 调用 grep 工具时
  那么 使用该指认的 rg 执行

### Rule: attachments-file-host-path — attachments 文件宿主路径选择子（BUILTIN-TOOLS-7）

Scenario: fileHostPath 返回存储路径
  Test: file_host_path_resolves_and_refuses
  假设 一个逐字文件对象已由 saveFile 提交（digest 内容寻址）
  当 以其 FileAttachmentRef require attachments 面 METHOD_FILE_HOST_PATH 时
  那么 回包 path 为存储根内该对象的真实宿主路径

Scenario: fileHostPath 无效引用拒绝
  Test: file_host_path_resolves_and_refuses
  假设 digest 与字节不对应的畸形引用
  当 require attachments 面 METHOD_FILE_HOST_PATH 时
  那么 拒绝为 ATTACHMENT_NOT_FOUND 族错误而非回空路径

Scenario: fileHostPath 方法号与 fr-wire 表等值
  Test: file_host_path_selector_equals_the_wire_table
  假设 fr-attachment 本地选择子常量
  当 与 fr-wire services 表 METHOD_FILE_HOST_PATH 比对时
  那么 两值等值（等值钉测绑定）

Scenario: headless 下 ask 工具 fail-closed
  Test: ask_execute_fails_closed_on_the_wire
  假设 headless 形态调用 ask_user_question
  当 工具执行时
  那么 fail-closed 返回，模型收到拒绝结果

Scenario: 注册表不含 plugin_market
  Test: describe_surface_excludes_plugin_market
  当 列举全部工具与插件名时
  那么 不存在 plugin_market

Scenario: web_search provider 可切换
  Test: selection_pins_the_configured_arms
  假设 web 搜索 provider 配置为 exa
  当 调用 web_search 时
  那么 请求经 exa 适配位发出

Scenario: 替代编辑器默认不装配
  Test: baked_bundle_leaves_the_editor_unregistered
  假设 未启用 str_replace_editor 配置
  当 列举默认装配工具时
  那么 无 str_replace_editor

Scenario: run_in_background 产生可管理作业
  Test: background_returns_the_handle_and_escalation_approves
  假设 bash 以 run_in_background 执行
  当 作业运行时
  那么 job_list 可见、job_output 可读、job_kill 可终止

Scenario: todo 状态流转校验
  Test: execute_appends_and_counts_and_refuses_without_an_agent
  假设 todo 列表含 pending、in_progress 与 completed 项
  当 todo_write 提交状态变更时
  那么 非法流转被拒，合法流转写入

Scenario: bash 调度与呈现
  Test: presentations_pin_the_card_shapes
  假设 合约要求的行为已实现
  当 读取工具 bash 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

Scenario: bash 参数越界拒绝
  Test: presentations_pin_the_card_shapes
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: bash 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 bash 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: bash 参数 description 形状
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [description:string:req（主动语态 5-10 词，置于 command 前）] 的名称与类型按目录行实现

Scenario: bash 参数 description 约束
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [description:string:req（主动语态 5-10 词，置于 command 前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: bash 参数 command 形状
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [command:string:req（bash -c 命令）] 的名称与类型按目录行实现

Scenario: bash 参数 command 约束
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [command:string:req（bash -c 命令）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: bash 参数 timeoutMs 形状
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [timeoutMs:number:opt（执行器施加默认与上限；到期转后台 job 而非杀死）] 的名称与类型按目录行实现

Scenario: bash 参数 timeoutMs 约束
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [timeoutMs:number:opt（执行器施加默认与上限；到期转后台 job 而非杀死）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: bash 参数 workdir 形状
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [workdir:string:opt（默认 session workspace）] 的名称与类型按目录行实现

Scenario: bash 参数 workdir 约束
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [workdir:string:opt（默认 session workspace）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: bash 参数 run_in_background 形状
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [run_in_background:boolean:opt（无 job registry 或 enableRunInBackground:false 时不注册）] 的名称与类型按目录行实现

Scenario: bash 参数 run_in_background 约束
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 已注册
  当 校验 schema 时
  那么 参数行 [run_in_background:boolean:opt（无 job registry 或 enableRunInBackground:false 时不注册）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: bash 行为 1
  Test: bash_registration_matches_the_frozen_catalog
  假设 工具 bash 执行时
  当 达到触发条件时
  那么 每次调用全新 shell，勿用 cd 传 workdir；DSH_* 暴露 harness 事实；长输出截尾、完整输出落盘报路径；删除/移动前校验解析后绝对路径；未设变量展开为空串用 ${VAR:?} 防护；沙箱拒绝报 [sandbox: file access denied under <mode

Scenario: pwsh 调度与呈现
  Test: validation_refusals_pin_the_texts
  假设 合约要求的行为已实现
  当 读取工具 pwsh 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

Scenario: pwsh 参数越界拒绝
  Test: validation_refusals_pin_the_texts
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: pwsh 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 pwsh 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: pwsh 行为 1
  Test: pwsh_registration_matches_the_frozen_catalog
  假设 工具 pwsh 执行时
  当 达到触发条件时
  那么 pwsh -Command 方言，每次新进程无持久 PTY；C:\ 原生路径与 $env:NAME；Windows 强杀 [exit code: 1] 视为中断；勿赋值 $HOME 等自动变量；mirror bash 但无沙箱控制

Scenario: persistent-bash 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 persistent bash 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

Scenario: persistent-bash 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: persistent-bash 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 persistent bash 无说明 section（dsh 真源 tool-bash-persistent 不注入 systemPrompt）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: persistent-bash 参数 command 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 persistent bash 已注册
  当 校验 schema 时
  那么 参数行 [command:string:req] 的名称与类型按目录行实现

Scenario: persistent-bash 参数 command 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 persistent bash 已注册
  当 校验 schema 时
  那么 参数行 [command:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: persistent-bash 行为 1
  Test:
    Package: fr
    Filter: web_assembly_presents_each_preset_tool_set_in_one_process
  假设 一次真实 web 装配中的 minimal 会话挂载 persistent bash
  当 第一条命令导出环境变量、第二条命令读取该变量
  那么 owner 隔离持久 PTY，第二次返回第一条写入的值；模型 schema 为 persistent bash，config backendType 默认 shell、timeoutMs 300000、maxOutputChars 16000

Scenario: persistent-pwsh 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 persistent pwsh 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

Scenario: persistent-pwsh 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: persistent-pwsh 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 persistent pwsh 无说明 section（dsh 真源 tool-pwsh-persistent 不注入 systemPrompt）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: read 调度与呈现
  Test: read_round_trip_pins_the_shapes
  假设 合约要求的行为已实现
  当 读取工具 read 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: read 参数越界拒绝
  Test: read_refusals_pin_the_texts
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: read 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 read 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: read 参数 file_path 形状
  Test: read_registration_matches_the_frozen_catalog
  假设 工具 read 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req] 的名称与类型按目录行实现

Scenario: read 参数 file_path 约束
  Test: read_registration_matches_the_frozen_catalog
  假设 工具 read 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: read 参数 offset 形状
  Test: read_registration_matches_the_frozen_catalog
  假设 工具 read 已注册
  当 校验 schema 时
  那么 参数行 [offset:number:opt:1（1-based 起始行）] 的名称与类型按目录行实现

Scenario: read 参数 offset 约束
  Test: read_registration_matches_the_frozen_catalog
  假设 工具 read 已注册
  当 校验 schema 时
  那么 参数行 [offset:number:opt:1（1-based 起始行）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: read 参数 limit 形状
  Test: read_registration_matches_the_frozen_catalog
  假设 工具 read 已注册
  当 校验 schema 时
  那么 参数行 [limit:number:opt:2000（最大行数）] 的名称与类型按目录行实现

Scenario: read 参数 limit 约束
  Test: read_registration_matches_the_frozen_catalog
  假设 工具 read 已注册
  当 校验 schema 时
  那么 参数行 [limit:number:opt:2000（最大行数）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: read 行为 1
  Test: read_round_trip_pins_the_shapes
  假设 工具 read 执行时
  当 达到触发条件时
  那么 返回行号内容；config readLimit（默认兼上限）/readMaxLineLength/readMaxBytes/readStreamMinSize（超限转流）；presence/absence 发 fs/observed

Scenario: read_image 调度与呈现
  Test: presentation_faces_pin_the_read_family_card_and_path_meta
  假设 合约要求的行为已实现
  当 读取工具 read_image 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: read_image 参数越界拒绝
  Test: blank_and_unsupported_paths_refuse_before_any_io
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: read_image 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 read_image 无说明 section（dsh 真源 read-image.ts 不注入 systemPrompt）；注册表恰七条 tool:* section 且 order 位于 1000-3000

Scenario: read_image 参数 file_path 形状
  Test: read_image_registration_matches_the_frozen_catalog
  假设 工具 read_image 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req] 的名称与类型按目录行实现

Scenario: read_image 参数 file_path 约束
  Test: read_image_registration_matches_the_frozen_catalog
  假设 工具 read_image 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: read_image 行为 1
  Test: happy_path_saves_observes_and_returns_the_reference
  假设 工具 read_image 执行时
  当 达到触发条件时
  那么 PNG/JPEG/WebP/GIF 返回图像本体，大图自动缩；无 ctx.attachments 不注册；仅精确路由模型声明 image input 才执行否则拒绝

Scenario: attachments 面回读已存文件并校验完整性
  Test:
    Package: fr-attachment
    Filter: read_file_round_trips_the_stored_bytes
  假设 文件已由 saveFile 逐字提交（digest 内容寻址）
  当 attachments 面收到 readFile 请求（选择子 8）
  那么 回包携带原引用与原始字节（base64），与其落盘布局一致

Scenario: attachments 面拒绝读取不存在的对象
  Test:
    Package: fr-attachment
    Filter: read_file_refuses_a_missing_object
  假设 请求引用的 digest 在存储中没有对应对象
  当 attachments 面收到 readFile 请求
  那么 以 ATTACHMENT_NOT_FOUND 错误文档拒绝，绝不回包空字节（导出侧据此整体失败而非写出短条目）

Scenario: write 调度与呈现
  Test: edit_family_pins_the_arms
  假设 合约要求的行为已实现
  当 读取工具 write 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff

Scenario: write 参数越界拒绝
  Test: write_create_then_guarded_update_round_trips
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: write 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 write 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: write 参数 file_path 形状
  Test: write_registration_matches_the_frozen_catalog
  假设 工具 write 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req（先于 content）] 的名称与类型按目录行实现

Scenario: write 参数 file_path 约束
  Test: write_registration_matches_the_frozen_catalog
  假设 工具 write 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req（先于 content）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: write 参数 content 形状
  Test: write_registration_matches_the_frozen_catalog
  假设 工具 write 已注册
  当 校验 schema 时
  那么 参数行 [content:string:req（完整 UTF-8）] 的名称与类型按目录行实现

Scenario: write 参数 content 约束
  Test: write_registration_matches_the_frozen_catalog
  假设 工具 write 已注册
  当 校验 schema 时
  那么 参数行 [content:string:req（完整 UTF-8）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: write 行为 1
  Test: write_create_then_guarded_update_round_trips
  假设 工具 write 执行时
  当 达到触发条件时
  那么 创建或整文件替换；发 fs/write-intent；read-before-write 由 fs-observation-policy 施加

Scenario: edit 调度与呈现
  Test: edit_family_pins_the_arms
  假设 合约要求的行为已实现
  当 读取工具 edit 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff

Scenario: edit 参数越界拒绝
  Test: edit_family_pins_the_arms
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: edit 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 edit 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: edit 参数 file_path 形状
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req（先于 old/new）] 的名称与类型按目录行实现

Scenario: edit 参数 file_path 约束
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [file_path:string:req（先于 old/new）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: edit 参数 old_string 形状
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [old_string:string:req] 的名称与类型按目录行实现

Scenario: edit 参数 old_string 约束
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [old_string:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: edit 参数 new_string 形状
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [new_string:string:req（空串即删除）] 的名称与类型按目录行实现

Scenario: edit 参数 new_string 约束
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [new_string:string:req（空串即删除）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: edit 参数 replace_all 形状
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [replace_all:boolean:opt:false（false 时 old_string 须恰好出现一次）] 的名称与类型按目录行实现

Scenario: edit 参数 replace_all 约束
  Test: edit_registration_matches_the_frozen_catalog
  假设 工具 edit 已注册
  当 校验 schema 时
  那么 参数行 [replace_all:boolean:opt:false（false 时 old_string 须恰好出现一次）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: edit 行为 1
  Test: edit_family_pins_the_arms
  假设 工具 edit 执行时
  当 达到触发条件时
  那么 UTF-8 字面替换；发 fs/edit-intent；read-before-write 同 write

Scenario: glob 调度与呈现
  Test: glob_round_trip_pins_the_shapes
  假设 合约要求的行为已实现
  当 读取工具 glob 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

Scenario: glob 参数越界拒绝
  Test: argument_refusals_pin_the_texts
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: glob 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 glob 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: glob 参数 pattern 形状
  Test: glob_registration_matches_the_frozen_catalog
  假设 工具 glob 已注册
  当 校验 schema 时
  那么 参数行 [pattern:string:req（无分隔符按任意深度 basename 匹配，带分隔符锚定深度）] 的名称与类型按目录行实现

Scenario: glob 参数 pattern 约束
  Test: glob_registration_matches_the_frozen_catalog
  假设 工具 glob 已注册
  当 校验 schema 时
  那么 参数行 [pattern:string:req（无分隔符按任意深度 basename 匹配，带分隔符锚定深度）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: glob 参数 path 形状
  Test: glob_registration_matches_the_frozen_catalog
  假设 工具 glob 已注册
  当 校验 schema 时
  那么 参数行 [path:string:opt（默认 session workspace）] 的名称与类型按目录行实现

Scenario: glob 参数 path 约束
  Test: glob_registration_matches_the_frozen_catalog
  假设 工具 glob 已注册
  当 校验 schema 时
  那么 参数行 [path:string:opt（默认 session workspace）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: glob 行为 1
  Test: glob_round_trip_pins_the_shapes
  假设 工具 glob 执行时
  当 达到触发条件时
  那么 打包 ripgrep 经 ctx.subprocess 前台运行（永不后台 job、无 host rg 依赖、无 shell 层）；返回 ≤100 路径按 mtime 序；超限按 sampleOverCapGlobResults 顶层采样并报完整列表保存位置（spill 落盘）

Scenario: grep 调度与呈现
  Test: grep_round_trip_pins_the_shapes
  假设 合约要求的行为已实现
  当 读取工具 grep 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

Scenario: grep 参数越界拒绝
  Test: argument_refusals_pin_the_texts
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: grep 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 grep 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: grep 参数 pattern 形状
  Test: grep_registration_matches_the_frozen_catalog
  假设 工具 grep 已注册
  当 校验 schema 时
  那么 参数行 [pattern:string:req（ripgrep 正则）] 的名称与类型按目录行实现

Scenario: grep 参数 pattern 约束
  Test: grep_registration_matches_the_frozen_catalog
  假设 工具 grep 已注册
  当 校验 schema 时
  那么 参数行 [pattern:string:req（ripgrep 正则）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: grep 参数 path 形状
  Test: grep_registration_matches_the_frozen_catalog
  假设 工具 grep 已注册
  当 校验 schema 时
  那么 参数行 [path:string:opt] 的名称与类型按目录行实现

Scenario: grep 参数 path 约束
  Test: grep_registration_matches_the_frozen_catalog
  假设 工具 grep 已注册
  当 校验 schema 时
  那么 参数行 [path:string:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: grep 参数 include 形状
  Test: grep_registration_matches_the_frozen_catalog
  假设 工具 grep 已注册
  当 校验 schema 时
  那么 参数行 [include:string:opt（单 glob，不支持否定）] 的名称与类型按目录行实现

Scenario: grep 参数 include 约束
  Test: grep_registration_matches_the_frozen_catalog
  假设 工具 grep 已注册
  当 校验 schema 时
  那么 参数行 [include:string:opt（单 glob，不支持否定）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: grep 行为 1
  Test: grep_round_trip_pins_the_shapes
  假设 工具 grep 执行时
  当 达到触发条件时
  那么 匹配行+行号按文件分组 ≤250 匹配；超限报完整列表位置；config globMaxResults/grepMaxMatches/grepMaxLineBytes/searchMetaMaxBytes/rawOutputMaxBytes（溢出 SEARCH_RAW_OUTPUT_OVERFLOW

Scenario: str_replace_editor 调度与呈现
  Test: present_call_pins_the_four_arms
  假设 合约要求的行为已实现
  当 读取工具 str_replace_editor 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff(str_replace/create)+generic(view)

Scenario: str_replace_editor 参数越界拒绝
  Test: required_parameter_refusals_pin_the_texts
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: str_replace_editor 说明逐字与呈现四臂
  Test: present_call_pins_the_four_arms
  假设 工具 str_replace_editor 已注册且组装系统提示词时
  当 扫描 section 注册表与读取工具声明时
  那么 工具 str_replace_editor 无说明 section（dsh 真源不注入 systemPrompt）；description 12 句逐字抽取；presentCall 四臂=view 读卡/create 与 str_replace diff 卡/insert 行锚编辑卡

Scenario: str_replace_editor 参数 command 形状
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [command:string:req:enum[view|create|str_replace|insert]] 的名称与类型按目录行实现

Scenario: str_replace_editor 参数 command 约束
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [command:string:req:enum[view|create|str_replace|insert]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: str_replace_editor 参数 path 形状
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [path:string:req（绝对路径）] 的名称与类型按目录行实现

Scenario: str_replace_editor 参数 path 约束
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [path:string:req（绝对路径）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: str_replace_editor 参数 file_text 形状
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [file_text:string|null:opt（create 必填，已存在不可 create）] 的名称与类型按目录行实现

Scenario: str_replace_editor 参数 file_text 约束
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [file_text:string|null:opt（create 必填，已存在不可 create）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: str_replace_editor 参数 insert_line 形状
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [insert_line:integer|null:opt（insert 必填）] 的名称与类型按目录行实现

Scenario: str_replace_editor 参数 insert_line 约束
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [insert_line:integer|null:opt（insert 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: str_replace_editor 参数 new_str 形状
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [new_str:string|null:opt（str_replace 可选=删除，insert 必填）] 的名称与类型按目录行实现

Scenario: str_replace_editor 参数 new_str 约束
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [new_str:string|null:opt（str_replace 可选=删除，insert 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: str_replace_editor 参数 old_str 形状
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [old_str:string|null:opt（str_replace 必填，须唯一匹配否则不替换）] 的名称与类型按目录行实现

Scenario: str_replace_editor 参数 old_str 约束
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [old_str:string|null:opt（str_replace 必填，须唯一匹配否则不替换）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: str_replace_editor 参数 view_range 形状
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [view_range:array<integer>|null:opt（1-based，[start,-1] 到末尾）] 的名称与类型按目录行实现

Scenario: str_replace_editor 参数 view_range 约束
  Test: str_replace_editor_registration_matches_the_frozen_catalog
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
  那么 参数行 [view_range:array<integer>|null:opt（1-based，[start,-1] 到末尾）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: str_replace_editor 行为 1
  Test: view_family_pins_the_arms
  假设 工具 str_replace_editor 执行时
  当 达到触发条件时
  那么 view=cat -n；目录 view 列非隐藏两层；长输出截断标 <response clipped>；未用命令的 null 占位视为省略

Scenario: web_search 调度与呈现
  Test: web_registrations_pin_the_full_faces
  假设 合约要求的行为已实现
  当 读取工具 web_search 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search+web

Scenario: web_search 参数越界拒绝
  Test: parse_args_pins_the_refusals
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: web_search 说明 section 注册
  Test: web_sections_carry_the_variant_texts
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 web_search 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: web_search 参数 queries 形状
  Test: web_tools_pin_the_catalog_tables
  假设 工具 web_search 已注册
  当 校验 schema 时
  那么 参数行 [queries:array<string>:req（1-4 条，结果合并）] 的名称与类型按目录行实现

Scenario: web_search 参数 queries 约束
  Test: web_tools_pin_the_catalog_tables
  假设 工具 web_search 已注册
  当 校验 schema 时
  那么 参数行 [queries:array<string>:req（1-4 条，结果合并）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: web_search 行为 1
  Test: execute_pins_single_and_merged_batches
  假设 工具 web_search 执行时
  当 达到触发条件时
  那么 可选摘要答案+源 URL 列表；config searchTimeoutMs 30000、searchMaxQueries/searchMaxResults 上限；后端 deepseek/exa/perplexity

Scenario: web_fetch 调度与呈现
  Test: web_registrations_pin_the_full_faces
  假设 合约要求的行为已实现
  当 读取工具 web_fetch 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 fetch+web

Scenario: web render 回包是可解码的文本块数组
  Test: web_render_replies_decode_as_the_consumers_block_list
  假设 web_search 与 web_fetch 各有一个成功结果值
  当 服务层以 render 选择子回包时
  那么 回包按 `Vec<ContentBlock>` 严格解码成功且恰为一个 text 块——回裸字符串会让消费端解码失败并被静默吞成 `content: []`，即模型看不到搜索结果与页面正文而 UI 卡片仍显示成功

Scenario: scripted provider 的抓取正文能到达模型
  Test: a_scripted_fetch_reaches_the_model_as_a_non_empty_block
  假设 注册一个返回固定正文的 web_fetch provider
  当 执行一次抓取并把其值送入 render 包装后再按消费者方式解码时
  那么 解码得到的单个 text 块包含该正文（执行与纯格式函数各自正确，缺陷只在两者之间的包装层）

Scenario: web_fetch 参数越界拒绝
  Test: fetch_presentation_pins_the_shapes
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: HTTP transport 失败保留底层原因
  Test: a_transport_failure_keeps_the_underlying_reason
  假设 连接被拒（端口无监听者）
  当 经 UreqFetch 取一次 URL 时
  那么 错误文本以 `HTTP request failed: ` 开头且携带 ureq 细节：裸文本曾让本仓的
       偶发失败无法在单次复跑内定位（同一测试五次隔离复跑都拿不到原因）

Scenario: web_fetch 说明 section 注册
  Test: web_sections_carry_the_variant_texts
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 web_fetch 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: web_fetch 参数 url 形状
  Test: web_tools_pin_the_catalog_tables
  假设 工具 web_fetch 已注册
  当 校验 schema 时
  那么 参数行 [url:string:req（HTTP(S)）] 的名称与类型按目录行实现

Scenario: web_fetch 参数 url 约束
  Test: web_tools_pin_the_catalog_tables
  假设 工具 web_fetch 已注册
  当 校验 schema 时
  那么 参数行 [url:string:req（HTTP(S)）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: web_fetch 行为 1
  Test: fetch_execute_round_trips_the_value
  假设 工具 web_fetch 执行时
  当 达到触发条件时
  那么 解码为文本；config fetchTimeoutMs 30000、fetchMaxOutputChars 200000、search/fetch 注册开关默认 true

Scenario: todo_write 调度与呈现
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 todo_write 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

Scenario: todo_write 参数越界拒绝
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: todo_write 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 todo_write 无说明 section（dsh 真源 tool-todo 不注入 systemPrompt）；注册表恰七条 tool:* section 且 order 位于 1000-3000

Scenario: todo_write 参数 todos 形状
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 工具 todo_write 已注册
  当 校验 schema 时
  那么 参数行 [todos:array<object>:req（完整表替换）] 的名称与类型按目录行实现

Scenario: todo_write 参数 todos 约束
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 工具 todo_write 已注册
  当 校验 schema 时
  那么 参数行 [todos:array<object>:req（完整表替换）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: todo_write 参数 todos[].content 形状
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 工具 todo_write 已注册
  当 校验 schema 时
  那么 参数行 [todos[].content:string:req] 的名称与类型按目录行实现

Scenario: todo_write 参数 todos[].content 约束
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 工具 todo_write 已注册
  当 校验 schema 时
  那么 参数行 [todos[].content:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: todo_write 参数 todos[].status 形状
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 工具 todo_write 已注册
  当 校验 schema 时
  那么 参数行 [todos[].status:string:req:enum[pending|in_progress|completed]] 的名称与类型按目录行实现

Scenario: todo_write 参数 todos[].status 约束
  Test: todo_write_registration_matches_the_frozen_catalog
  假设 工具 todo_write 已注册
  当 校验 schema 时
  那么 参数行 [todos[].status:string:req:enum[pending|in_progress|completed]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: todo_write 行为 1
  Test: execute_appends_and_counts_and_refuses_without_an_agent
  假设 工具 todo_write 执行时
  当 达到触发条件时
  那么 session 持有状态；并行工作可多个 in_progress（allowParallelInProgress:true），false 则恰一活跃且多标拒绝

Scenario: create_goal 调度与呈现
  Test: goal_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 create_goal 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

Scenario: create_goal 参数越界拒绝
  Test: goal_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: create_goal 说明 section 注册
  Test: goal_section_composes_over_the_extracted_template
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 create_goal 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: create_goal 参数 objective 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 create_goal 已注册
  当 校验 schema 时
  那么 参数行 [objective:string:req（直接人类请求推断的长时目标）] 的名称与类型按目录行实现

Scenario: create_goal 参数 objective 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 create_goal 已注册
  当 校验 schema 时
  那么 参数行 [objective:string:req（直接人类请求推断的长时目标）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: create_goal 参数 max_goal_rounds 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 create_goal 已注册
  当 校验 schema 时
  那么 参数行 [max_goal_rounds:number:opt（正安全整数）] 的名称与类型按目录行实现

Scenario: create_goal 参数 max_goal_rounds 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 create_goal 已注册
  当 校验 schema 时
  那么 参数行 [max_goal_rounds:number:opt（正安全整数）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: create_goal 行为 1
  Test: create_flow_commits_over_the_human_turn
  假设 工具 create_goal 执行时
  当 达到触发条件时
  那么 跨自动续轮；仅长时目标

Scenario: get_goal 调度与呈现
  Test: goal_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 get_goal 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: get_goal 参数越界拒绝
  Test: goal_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: get_goal 说明 section 注册
  Test: goal_section_composes_over_the_extracted_template
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 get_goal 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: get_goal 行为 1
  Test: get_flow_reads_the_current_goal
  假设 工具 get_goal 执行时
  当 达到触发条件时
  那么 读当前 goal 含 id/revision

Scenario: update_goal 调度与呈现
  Test: goal_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 update_goal 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: update_goal 参数越界拒绝
  Test: goal_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: update_goal 说明 section 注册
  Test: goal_section_composes_over_the_extracted_template
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 update_goal 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: update_goal 参数 goal_id 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [goal_id:string:req] 的名称与类型按目录行实现

Scenario: update_goal 参数 goal_id 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [goal_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: update_goal 参数 revision 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [revision:number:req（精确正 revision）] 的名称与类型按目录行实现

Scenario: update_goal 参数 revision 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [revision:number:req（精确正 revision）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: update_goal 参数 action 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [action:string:req:enum[edit|pause|resume|complete|blocked]] 的名称与类型按目录行实现

Scenario: update_goal 参数 action 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [action:string:req:enum[edit|pause|resume|complete|blocked]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: update_goal 参数 objective 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [objective:string:opt（仅 edit）] 的名称与类型按目录行实现

Scenario: update_goal 参数 objective 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [objective:string:opt（仅 edit）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: update_goal 参数 max_goal_rounds 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [max_goal_rounds:number:opt（仅 edit）] 的名称与类型按目录行实现

Scenario: update_goal 参数 max_goal_rounds 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [max_goal_rounds:number:opt（仅 edit）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: update_goal 参数 blocked_reason 形状
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [blocked_reason:string:opt（仅 blocked 必填）] 的名称与类型按目录行实现

Scenario: update_goal 参数 blocked_reason 约束
  Test: goal_registrations_match_the_frozen_catalog
  假设 工具 update_goal 已注册
  当 校验 schema 时
  那么 参数行 [blocked_reason:string:opt（仅 blocked 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: update_goal 行为 1
  Test: update_flow_pins_the_action_families
  假设 工具 update_goal 执行时
  当 达到触发条件时
  那么 edit/pause/resume 需直接人类 root 权威；blocked 在最小轮前被拒（blockedAfterConsecutiveRounds 默认 3）

Scenario: job_kill 调度与呈现
  Test: job_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 job_kill 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

Scenario: job_kill 参数越界拒绝
  Test: job_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: job_kill 说明 section 注册
  Test: jobs_section_pins_the_extracted_text
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 job_kill 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: job_kill 参数 job_id 形状
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_kill 已注册
  当 校验 schema 时
  那么 参数行 [job_id:string:req] 的名称与类型按目录行实现

Scenario: job_kill 参数 job_id 约束
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_kill 已注册
  当 校验 schema 时
  那么 参数行 [job_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: job_kill 参数 reason 形状
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_kill 已注册
  当 校验 schema 时
  那么 参数行 [reason:string:opt（入日志并转发）] 的名称与类型按目录行实现

Scenario: job_kill 参数 reason 约束
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_kill 已注册
  当 校验 schema 时
  那么 参数行 [reason:string:opt（入日志并转发）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: job_list 调度与呈现
  Test: job_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 job_list 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: job_list 参数越界拒绝
  Test: job_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: job_list 说明 section 注册
  Test: jobs_section_pins_the_extracted_text
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 job_list 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: job_list 行为 1
  Test: output_and_list_bodies_drive_the_registry_faces
  假设 工具 job_list 执行时
  当 达到触发条件时
  那么 列 running+finished 的 id/kind/status

Scenario: job_output 调度与呈现
  Test: job_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 job_output 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: job_output 参数越界拒绝
  Test: job_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: job_output 说明 section 注册
  Test: jobs_section_pins_the_extracted_text
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 job_output 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: job_output 参数 job_id 形状
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_output 已注册
  当 校验 schema 时
  那么 参数行 [job_id:string:req] 的名称与类型按目录行实现

Scenario: job_output 参数 job_id 约束
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_output 已注册
  当 校验 schema 时
  那么 参数行 [job_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: job_output 参数 wait 形状
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_output 已注册
  当 校验 schema 时
  那么 参数行 [wait:boolean:opt:false] 的名称与类型按目录行实现

Scenario: job_output 参数 wait 约束
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_output 已注册
  当 校验 schema 时
  那么 参数行 [wait:boolean:opt:false] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: job_output 参数 timeout_ms 形状
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_output 已注册
  当 校验 schema 时
  那么 参数行 [timeout_ms:number:opt（默认 30s，钳至 maxWaitTimeoutMs 10min）] 的名称与类型按目录行实现

Scenario: job_output 参数 timeout_ms 约束
  Test: job_registrations_match_the_frozen_catalog
  假设 工具 job_output 已注册
  当 校验 schema 时
  那么 参数行 [timeout_ms:number:opt（默认 30s，钳至 maxWaitTimeoutMs 10min）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: job_output 行为 1
  Test: output_and_list_bodies_drive_the_registry_faces
  假设 工具 job_output 执行时
  当 达到触发条件时
  那么 流式增量读取；wait 超时留 job 运行

Scenario: schedule_create 调度与呈现
  Test: schedule_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 schedule_create 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

Scenario: schedule_create 参数越界拒绝
  Test: schedule_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: schedule_create 说明 section 缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 无工具 schedule_create 的说明 section（dsh 真源 tool-schedule 不注入 systemPrompt）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: schedule_create 参数 prompt 形状
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_create 已注册
  当 校验 schema 时
  那么 参数行 [prompt:string:req] 的名称与类型按目录行实现

Scenario: schedule_create 参数 prompt 约束
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_create 已注册
  当 校验 schema 时
  那么 参数行 [prompt:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: schedule_create 参数 title 形状
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_create 已注册
  当 校验 schema 时
  那么 参数行 [title:string:req（≤120 字符规则）] 的名称与类型按目录行实现

Scenario: schedule_create 参数 title 约束
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_create 已注册
  当 校验 schema 时
  那么 参数行 [title:string:req（≤120 字符规则）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: schedule_create 行为 1
  Test: create_resolves_the_target_and_projects_the_model_task
  假设 工具 schedule_create 执行时
  当 达到触发条件时
  那么 rrule+target 解析为 Host 目标请求并投影 modelTask（保留 scheduledAtLocal）

Scenario: schedule_delete 调度与呈现
  Test: schedule_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 schedule_delete 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: schedule_delete 参数越界拒绝
  Test: schedule_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: schedule_delete 说明 section 缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 无工具 schedule_delete 的说明 section（dsh 真源 tool-schedule 不注入 systemPrompt）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: schedule_delete 参数 id 形状
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_delete 已注册
  当 校验 schema 时
  那么 参数行 [id:string:req] 的名称与类型按目录行实现

Scenario: schedule_delete 参数 id 约束
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_delete 已注册
  当 校验 schema 时
  那么 参数行 [id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: schedule_delete 行为 1
  Test: edit_delete_forwards_and_view_passes_the_not_found_value
  假设 工具 schedule_edit(delete) 执行时
  当 达到触发条件时
  那么 删除经 edit 转发；view 未命中返回 schedule_not_found 值形

Scenario: schedule_list 调度与呈现
  Test: schedule_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 schedule_list 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: schedule_list 参数越界拒绝
  Test: schedule_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: schedule_list 说明 section 缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 无工具 schedule_list 的说明 section（dsh 真源 tool-schedule 不注入 systemPrompt）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: schedule_list 行为 1
  Test: list_projects_each_item_and_keeps_the_page_fields
  假设 工具 schedule_list 执行时
  当 达到触发条件时
  那么 列 Host 任务分页并投影 modelTask

Scenario: schedule_update 调度与呈现
  Test: schedule_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 schedule_update 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: schedule_update 参数越界拒绝
  Test: schedule_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: schedule_update 说明 section 缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 无工具 schedule_update 的说明 section（dsh 真源 tool-schedule 不注入 systemPrompt）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: schedule_update 参数 id 形状
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_update 已注册
  当 校验 schema 时
  那么 参数行 [id:string:req] 的名称与类型按目录行实现

Scenario: schedule_update 参数 id 约束
  Test: schedule_registrations_match_the_frozen_catalog
  假设 工具 schedule_update 已注册
  当 校验 schema 时
  那么 参数行 [id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: schedule_update 行为 1
  Test: edit_argument_checks_run_before_the_service_call
  假设 工具 schedule_edit 执行时
  当 达到触发条件时
  那么 delete 带 patch 字段/update 空 patch 本地拒绝 invalid_selector，转发前不 require 服务

Scenario: ask_user_question 调度与呈现
  Test: interaction_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 ask_user_question 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: ask_user_question 参数越界拒绝
  Test: interaction_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: ask_user_question 说明 section 缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 无工具 ask_user_question 的说明 section（dsh 真源 tool-ask-user 不注入 systemPrompt，inject 仅 tools 与 userQuestions；Q16d-4A）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: ask_user_question 参数 questions 形状
  Test: interaction_registrations_match_the_frozen_catalog
  假设 工具 ask_user_question 已注册
  当 校验 schema 时
  那么 参数行 [questions:array<object>:req（[].id:req 稳定 id、[].question:req、[].header:opt、[].options:opt（label 必填+description；推荐首位加 (Recommended)）、[].multi_select:opt:false）] 的名称与类型按目录行实现

Scenario: ask_user_question 参数 questions 约束
  Test: interaction_registrations_match_the_frozen_catalog
  假设 工具 ask_user_question 已注册
  当 校验 schema 时
  那么 参数行 [questions:array<object>:req（[].id:req 稳定 id、[].question:req、[].header:opt、[].options:opt（label 必填+description；推荐首位加 (Recommended)）、[].multi_select:opt:false）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: ask_user_question 行为 1
  Test: timed_variant_pins_the_validation_arms
  假设 工具 ask_user_question 执行时
  当 达到触发条件时
  那么 默认阻塞等回答；config mode:timed 启用超时+pending result（timeout 默认 120s，-1 无限阻塞）

Scenario: exit_plan_mode 调度与呈现
  Test: interaction_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 exit_plan_mode 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: exit_plan_mode 参数越界拒绝
  Test: interaction_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: exit_plan_mode 说明 section 缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 无工具 exit_plan_mode 的说明 section（dsh 真源：plan:policy@500 段由 dsh-plan-mode 包注册而非工具注入；Q16d-4A）；注册表恰十条 tool:* section 且 order 位于 1000-3000

Scenario: exit_plan_mode 参数 plan 形状
  Test: interaction_registrations_match_the_frozen_catalog
  假设 工具 exit_plan_mode 已注册
  当 校验 schema 时
  那么 参数行 [plan:string:req（完整 markdown，# 标题开头）] 的名称与类型按目录行实现

Scenario: exit_plan_mode 参数 plan 约束
  Test: interaction_registrations_match_the_frozen_catalog
  假设 工具 exit_plan_mode 已注册
  当 校验 schema 时
  那么 参数行 [plan:string:req（完整 markdown，# 标题开头）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: exit_plan_mode 行为 1
  Test: exit_body_pins_the_refusal_order
  假设 工具 exit_plan_mode 执行时
  当 达到触发条件时
  那么 schema 常驻防 churn；plan 外 execute 拒绝；plan 内经 user-questions 呈批 approve/继续规划；批准在 step 边界记录 inactive

Scenario: run_code 调度与呈现
  Test: run_code_survives_filtering
  假设 合约要求的行为已实现
  当 读取工具 run_code 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic（PTC）

Scenario: run_code 参数越界拒绝
  Test: execute_refuses_bad_arguments_before_anything_runs
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: run_code 说明 section 注册
  Test: section_rows_freeze_the_dsh_orders
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 run_code 的说明 section 为 tools:ptc-only、order 800（dsh PTC_ONLY 真值，非 1000-3000 通用带）、文本 PTC_ONLY_INSTRUCTION 逐字（2026-11-08 用户裁决 A，dsh system-prompt/src/index.ts:136 + tools/src/index.ts:859-861 三锚）

Scenario: run_code 参数 code 形状
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [code:string:req（TypeScript 程序）] 的名称与类型按目录行实现

Scenario: run_code 参数 code 约束
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [code:string:req（TypeScript 程序）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: run_code 参数 description 形状
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [description:string:req（5-10 词）] 的名称与类型按目录行实现

Scenario: run_code 参数 description 约束
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [description:string:req（5-10 词）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: run_code 参数 timeoutMs 形状
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [timeoutMs:number:opt（正数，受部署上限封顶）] 的名称与类型按目录行实现

Scenario: run_code 参数 timeoutMs 约束
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [timeoutMs:number:opt（正数，受部署上限封顶）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: run_code 参数 sandbox_permissions 形状
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [sandbox_permissions:string:opt:enum[workspace-write|danger-full-access]] 的名称与类型按目录行实现

Scenario: run_code 参数 sandbox_permissions 约束
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [sandbox_permissions:string:opt:enum[workspace-write|danger-full-access]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: run_code 参数 justification 形状
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [justification:string:opt（用户当前请求语言）] 的名称与类型按目录行实现

Scenario: run_code 参数 justification 约束
  Test: registration_carries_the_verbatim_definition
  假设 工具 run_code 已注册
  当 校验 schema 时
  那么 参数行 [justification:string:opt（用户当前请求语言）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: run_code 行为 1
  Test:
    Package: fr
    Filter: run_code_happy_path
  假设 工具 run_code 执行时
  当 达到触发条件时
  那么 mode:ptc 保留传输不可过滤；子调用经完整 guarded pipeline；并发安全子调用重叠至 maxParallelSubCalls（默认 10，1=串行）；图片型子工具结果 run 后附加

Scenario: session_search 调度与呈现
  Test: session_query_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 session_search 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

Scenario: session_search 参数越界拒绝
  Test: session_query_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: session_search 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 session_search 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: session_search 参数 query 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_search 已注册
  当 校验 schema 时
  那么 参数行 [query:string:req] 的名称与类型按目录行实现

Scenario: session_search 参数 query 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_search 已注册
  当 校验 schema 时
  那么 参数行 [query:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_search 参数 availability 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_search 已注册
  当 校验 schema 时
  那么 参数行 [availability:enum[live|persisted]:opt（至少一选）] 的名称与类型按目录行实现

Scenario: session_search 参数 availability 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_search 已注册
  当 校验 schema 时
  那么 参数行 [availability:enum[live|persisted]:opt（至少一选）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_search 行为 1
  Test: session_search_walks_the_filters_then_hits_the_disabled_state
  假设 工具 session_search 执行时
  当 达到触发条件时
  那么 跨 workspace 搜先前会话每会话回最强匹配；config maxSearchResults 100、searchTimeoutMs 30000

Scenario: session_trace 调度与呈现
  Test: session_query_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 session_trace 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: session_trace 参数越界拒绝
  Test: session_query_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: session_trace 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 session_trace 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: session_trace 参数 session_id 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_trace 已注册
  当 校验 schema 时
  那么 参数行 [session_id:opt（省略当前）] 的名称与类型按目录行实现

Scenario: session_trace 参数 session_id 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_trace 已注册
  当 校验 schema 时
  那么 参数行 [session_id:opt（省略当前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_trace 行为 1
  Test: trace_session_walks_ancestors_and_refuses_cycles
  假设 工具 session_trace 执行时
  当 达到触发条件时
  那么 读授权谱系

Scenario: session_event_read 调度与呈现
  Test: session_query_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 session_event_read 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: session_event_read 参数越界拒绝
  Test: session_query_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: session_event_read 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 session_event_read 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: session_event_read 参数 seq 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_read 已注册
  当 校验 schema 时
  那么 参数行 [seq:integer:req] 的名称与类型按目录行实现

Scenario: session_event_read 参数 seq 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_read 已注册
  当 校验 schema 时
  那么 参数行 [seq:integer:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_event_read 参数 session_id 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_read 已注册
  当 校验 schema 时
  那么 参数行 [session_id:opt] 的名称与类型按目录行实现

Scenario: session_event_read 参数 session_id 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_read 已注册
  当 校验 schema 时
  那么 参数行 [session_id:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_event_search 调度与呈现
  Test: session_query_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 session_event_search 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

Scenario: session_event_search 参数越界拒绝
  Test: session_query_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: session_event_search 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 session_event_search 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: session_event_search 参数 query 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_search 已注册
  当 校验 schema 时
  那么 参数行 [query:string:req] 的名称与类型按目录行实现

Scenario: session_event_search 参数 query 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_search 已注册
  当 校验 schema 时
  那么 参数行 [query:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_event_search 行为 1
  Test: event_search_caps_the_current_session_step
  假设 工具 session_event_search 执行时
  当 达到触发条件时
  那么 排除执行本调用的 step

Scenario: session_event_trace 调度与呈现
  Test: session_query_registrations_match_the_frozen_catalog
  假设 合约要求的行为已实现
  当 读取工具 session_event_trace 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: session_event_trace 参数越界拒绝
  Test: session_query_registrations_match_the_frozen_catalog
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: session_event_trace 说明 section 注册
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 session_event_trace 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: session_event_trace 参数 seq 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
  那么 参数行 [seq:integer:req] 的名称与类型按目录行实现

Scenario: session_event_trace 参数 seq 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
  那么 参数行 [seq:integer:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_event_trace 参数 session_id 形状
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
  那么 参数行 [session_id:opt] 的名称与类型按目录行实现

Scenario: session_event_trace 参数 session_id 约束
  Test: session_query_registrations_match_the_frozen_catalog
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
  那么 参数行 [session_id:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: session_event_trace 行为 1
  Test: trace_event_walks_the_replacement_and_source_chains
  假设 工具 session_event_trace 执行时
  当 达到触发条件时
  那么 读直接替换与关系

Scenario: terminal_open 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 terminal_open 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

Scenario: terminal_open 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: terminal_open 说明 section 注册
  Test: pty_section_registers_only_when_enabled
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 terminal_open 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: terminal_open 参数 type 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_open 已注册
  当 校验 schema 时
  那么 参数行 [type:string:req（通常 shell）] 的名称与类型按目录行实现

Scenario: terminal_open 参数 type 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_open 已注册
  当 校验 schema 时
  那么 参数行 [type:string:req（通常 shell）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_open 参数 name 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_open 已注册
  当 校验 schema 时
  那么 参数行 [name:opt] 的名称与类型按目录行实现

Scenario: terminal_open 参数 name 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_open 已注册
  当 校验 schema 时
  那么 参数行 [name:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_open 参数 cwd 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_open 已注册
  当 校验 schema 时
  那么 参数行 [cwd:opt（非绝对按 Session 目录解析）] 的名称与类型按目录行实现

Scenario: terminal_open 参数 cwd 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_open 已注册
  当 校验 schema 时
  那么 参数行 [cwd:opt（非绝对按 Session 目录解析）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_read 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 terminal_read 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: terminal_read 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: terminal_read 说明 section 注册
  Test: pty_section_registers_only_when_enabled
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 terminal_read 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: terminal_read 参数 sessionId 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_read 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的名称与类型按目录行实现

Scenario: terminal_read 参数 sessionId 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_read 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_read 参数 offset 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_read 已注册
  当 校验 schema 时
  那么 参数行 [offset:opt:0] 的名称与类型按目录行实现

Scenario: terminal_read 参数 offset 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_read 已注册
  当 校验 schema 时
  那么 参数行 [offset:opt:0] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_read 参数 count 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_read 已注册
  当 校验 schema 时
  那么 参数行 [count:opt:500（后端封顶）] 的名称与类型按目录行实现

Scenario: terminal_read 参数 count 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_read 已注册
  当 校验 schema 时
  那么 参数行 [count:opt:500（后端封顶）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_send 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 terminal_send 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: terminal_send 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: terminal_send 说明 section 注册
  Test: pty_section_registers_only_when_enabled
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 terminal_send 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: terminal_send 参数 sessionId 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的名称与类型按目录行实现

Scenario: terminal_send 参数 sessionId 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_send 参数 text 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [text:string:req] 的名称与类型按目录行实现

Scenario: terminal_send 参数 text 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [text:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_send 参数 submit 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [submit:boolean:opt:true] 的名称与类型按目录行实现

Scenario: terminal_send 参数 submit 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [submit:boolean:opt:true] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_send 参数 run_in_background 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [run_in_background:opt（立即返回 job id）] 的名称与类型按目录行实现

Scenario: terminal_send 参数 run_in_background 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_send 已注册
  当 校验 schema 时
  那么 参数行 [run_in_background:opt（立即返回 job id）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_send 行为 1
  Test: send_body_runs_both_arms
  假设 工具 terminal_send 执行时
  当 达到触发条件时
  那么 默认等 prompt/静默/超时/退出；后台经 ctx.jobs

Scenario: terminal_signal 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 terminal_signal 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

Scenario: terminal_signal 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: terminal_signal 说明 section 注册
  Test: pty_section_registers_only_when_enabled
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 terminal_signal 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: terminal_signal 参数 sessionId 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的名称与类型按目录行实现

Scenario: terminal_signal 参数 sessionId 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_signal 参数 signal 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
  那么 参数行 [signal:string:req:enum[SIGINT|SIGTERM|SIGKILL|SIGTSTP|SIGHUP]] 的名称与类型按目录行实现

Scenario: terminal_signal 参数 signal 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
  那么 参数行 [signal:string:req:enum[SIGINT|SIGTERM|SIGKILL|SIGTSTP|SIGHUP]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_signal 行为 1
  Test: signal_foreground_fences_shell_sigkill_and_delivers_int
  假设 工具 terminal_signal 执行时
  当 达到触发条件时
  那么 shell 目标 SIGKILL 被拒用 terminal_close

Scenario: terminal_list 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 terminal_list 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: terminal_list 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: terminal_list 说明 section 注册
  Test: pty_section_registers_only_when_enabled
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 terminal_list 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: terminal_close 调度与呈现
  Test: terminal_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 terminal_close 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 delete

Scenario: terminal_close 参数越界拒绝
  Test: terminal_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: terminal_close 说明 section 注册
  Test: pty_section_registers_only_when_enabled
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 terminal_close 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: terminal_close 参数 sessionId 形状
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_close 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的名称与类型按目录行实现

Scenario: terminal_close 参数 sessionId 约束
  Test: terminal_family_pins_the_catalog_tables
  假设 工具 terminal_close 已注册
  当 校验 schema 时
  那么 参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: terminal_close 行为 1
  Test: terminate_ladder_clears_the_descendant_tree
  假设 工具 terminal_close 执行时
  当 达到触发条件时
  那么 等待 owned 进程树消亡

Scenario: skill 调度与呈现
  Test: skill_row_defaults_to_exclusive_with_read_presentation
  假设 合约要求的行为已实现
  当 读取工具 skill 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: skill 参数越界拒绝
  Test: validate_args_reports_argument_violations
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: skill 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 skill 无说明 section（dsh 真源 tool-skill 不注入 systemPrompt）

Scenario: skill 参数 name 形状
  Test: skill_pins_the_catalog_table
  假设 工具 skill 已注册
  当 校验 schema 时
  那么 参数行 [name:string:req（精确技能名）] 的名称与类型按目录行实现

Scenario: skill 参数 name 约束
  Test: skill_pins_the_catalog_table
  假设 工具 skill 已注册
  当 校验 schema 时
  那么 参数行 [name:string:req（精确技能名）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: load_workspace_dependencies 调度与呈现
  Test: load_workspace_dependencies_registration_pins_the_row
  假设 合约要求的行为已实现
  当 读取工具 load_workspace_dependencies 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: skills 选择子经 artifact call 真实派发
  Test: the_skills_selector_band_dispatches_through_the_artifact_call
  假设 fr-tools-builtin 已完成真实 setup
  当 内核以 method 1501（`skills::METHOD_LIST`）调用该 artifact 的 call 导出时
  那么 返回 STATUS_OK 与 `{skills:[…]}`，而非落到 artifact 级 unknown-method 兜底——selectors 1500 与 1501 同在一张导出表，band 必须覆盖全段

Scenario: skill 目录只列 user-invocable
  Test: serve_lists_only_user_invocable_skills_for_the_slash_menu
  假设 registry 中同时有 user-invocable 与仅模型可调用的 skill
  当 以 1501 列出目录时
  那么 只返回 user-invocable 行（`{name,description,whenToUse}`），model-only 不入菜单——否则菜单会给出 gesture 随后拒绝加载的候选；session 缺席时仍应答

Scenario: load_workspace_dependencies 参数越界拒绝
  Test: tool_gate_and_memo_faces
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: load_workspace_dependencies 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 load_workspace_dependencies 无说明 section（dsh 真源 tool-workspace-dependencies 不注入 systemPrompt）

Scenario: load_workspace_dependencies 行为 1
  Test: resolve_and_install_round_trip
  假设 工具 load_workspace_dependencies 执行时
  当 达到触发条件时
  那么 返回捆绑 Python+库路径与版本（numpy/pandas 等）；Node/pnpm 在 payload 提供时附上

Scenario: lsp 调度与呈现
  Test: lsp_registration_pins_the_row
  假设 合约要求的行为已实现
  当 读取工具 lsp 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: lsp 参数越界拒绝
  Test: lsp_parse_args_pins_the_refusals
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: lsp 说明 section 注册
  Test: lsp_registration_pins_the_row
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 lsp 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: lsp 参数 operation 形状
  Test: lsp_tools_pin_the_catalog_tables
  假设 工具 lsp 已注册
  当 校验 schema 时
  那么 参数行 [operation:string:req:enum[goToDefinition|findReferences|goToImplementation|hover]] 的名称与类型按目录行实现

Scenario: lsp 参数 operation 约束
  Test: lsp_tools_pin_the_catalog_tables
  假设 工具 lsp 已注册
  当 校验 schema 时
  那么 参数行 [operation:string:req:enum[goToDefinition|findReferences|goToImplementation|hover]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: lsp 行为 1
  Test: execute_refuses_unavailable_after_the_workspace_leg
  假设 工具 lsp 执行时
  当 达到触发条件时
  那么 无 provider 返回结构化 LSP_UNAVAILABLE 不改 schema；config maxLocations 100、maxResultChars 16000、timeoutMs 60000（即 60000 归属 lsp）

Scenario: working_directory 调度与呈现
  Test: working_directory_registration_pins_the_partial_face
  假设 合约要求的行为已实现
  当 读取工具 working_directory 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: working_directory 参数越界拒绝
  Test: parse_args_pins_the_shapes
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: working_directory 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 working_directory 无说明 section（dsh 真源 tool-working-directory（目录变更走 user context，非 section） 不注入 systemPrompt）

Scenario: working_directory 参数 cd 形状
  Test: working_directory_tools_pin_the_catalog_tables
  假设 工具 working_directory 已注册
  当 校验 schema 时
  那么 参数行 [cd:string:opt（省略读当前）] 的名称与类型按目录行实现

Scenario: working_directory 参数 cd 约束
  Test: working_directory_tools_pin_the_catalog_tables
  假设 工具 working_directory 已注册
  当 校验 schema 时
  那么 参数行 [cd:string:opt（省略读当前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: working_directory 行为 1
  Test: set_leaves_the_process_and_origin_untouched
  假设 工具 working_directory 执行时
  当 达到触发条件时
  那么 shell 与运行进程保留自身目录；origin 元数据与权限根固定

Scenario: working-directory 服务面装配
  Test: working_directory_service_pins_the_descriptor_and_registrations
  假设 fr-working-directory 插件激活
  当 读取其 descriptor 与激活注册载荷
  那么 provide working-directory、inject fs/session-persistence/agent/session-projections/system-prompt、投影 fold 与 context textProvider 两端点指向自身服务、working-directory/change 事件已声明

Scenario: working_directory 工具经服务收发
  Test: working_directory_seams_route_through_the_service
  假设 fr-tools-builtin descriptor 已声明 working-directory 依赖
  当 工具 set/ensure 两腿与域内 ensure 消费触发
  那么 经 wire require 到 fr-working-directory 服务收发且 dsh 逐字文案经错误链透传

Scenario: cordis_inspect_list 调度与呈现
  Test: cordis_inspect_registrations_pin_the_rows
  假设 合约要求的行为已实现
  当 读取工具 cordis_inspect_list 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: cordis_inspect_list 参数越界拒绝
  Test: execute_list_returns_the_empty_directory
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: cordis_inspect_list 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 cordis_inspect_list 无说明 section（dsh 真源 tool-cordis 不注入 systemPrompt）

Scenario: cordis_inspect_list 行为 1
  Test: registry_stays_empty_and_refuses_honestly
  假设 工具 cordis_inspect_list 执行时
  当 达到触发条件时
  那么 列全部 Inspect Provider；写/配插件前先调用

Scenario: cordis_inspect_query 调度与呈现
  Test: cordis_inspect_registrations_pin_the_rows
  假设 合约要求的行为已实现
  当 读取工具 cordis_inspect_query 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

Scenario: cordis_inspect_query 参数越界拒绝
  Test: parse_query_args_pins_the_rows
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: cordis_inspect_query 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 cordis_inspect_query 无说明 section（dsh 真源 tool-cordis 不注入 systemPrompt）

Scenario: cordis_inspect_query 参数 platform 形状
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [platform:string:req:enum[host|client]] 的名称与类型按目录行实现

Scenario: cordis_inspect_query 参数 platform 约束
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [platform:string:req:enum[host|client]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: cordis_inspect_query 参数 provider 形状
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [provider:string:req（精确 ID）] 的名称与类型按目录行实现

Scenario: cordis_inspect_query 参数 provider 约束
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [provider:string:req（精确 ID）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: cordis_inspect_query 参数 method 形状
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [method:string:req（manifest 精确方法）] 的名称与类型按目录行实现

Scenario: cordis_inspect_query 参数 method 约束
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [method:string:req（manifest 精确方法）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: cordis_inspect_query 参数 input 形状
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [input:any:opt（满足 input schema）] 的名称与类型按目录行实现

Scenario: cordis_inspect_query 参数 input 约束
  Test: cordis_inspect_tools_pin_the_catalog_tables
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
  那么 参数行 [input:any:opt（满足 input schema）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 调度与呈现
  Test: plugin_manager_registration_pins_the_row
  假设 合约要求的行为已实现
  当 读取工具 plugin_manager 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: plugin_manager 参数越界拒绝
  Test: argument_gates_carry_the_dsh_texts
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: plugin_manager 说明 section 注册缺席
  Test: prompt_sections_pin_the_twelve_tools
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 plugin_manager 无说明 section（dsh 真源 dsh-plugin-manager tools.ts 不注入 systemPrompt）

Scenario: plugin_manager 参数 action 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [action:string:req:enum[list_plugins|list_bundles|set_plugin|set_bundle|install_bundle|remove_bundle|list_version_exemptions|set_version_exemption]] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 action 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [action:string:req:enum[list_plugins|list_bundles|set_plugin|set_bundle|install_bundle|remove_bundle|list_version_exemptions|set_version_exemption]] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 target 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [target:opt] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 target 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [target:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 enabled 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [enabled:opt（set 必填）] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 enabled 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [enabled:opt（set 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 runtimeVersion 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [runtimeVersion:opt（精确版本）] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 runtimeVersion 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [runtimeVersion:opt（精确版本）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 acceptRisk 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [acceptRisk:opt] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 acceptRisk 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [acceptRisk:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 approvedBuilds 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [approvedBuilds:opt] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 approvedBuilds 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [approvedBuilds:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 registry 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [registry:opt] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 registry 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [registry:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 offset 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [offset:opt:0] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 offset 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [offset:opt:0] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 参数 limit 形状
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [limit:opt:25（1..100）] 的名称与类型按目录行实现

Scenario: plugin_manager 参数 limit 约束
  Test: plugin_manager_pins_the_catalog_table
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
  那么 参数行 [limit:opt:25（1..100）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: plugin_manager 行为 1
  Test: approval_gate_runs_before_any_file_touch
  假设 工具 plugin_manager 执行时
  当 达到触发条件时
  那么 每动作需 danger-full-access 或本次批准；安装可执行允许的 build 脚本

Scenario: subagent 调度与呈现
  Test: subagent_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 subagent 的声明时
  那么 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: subagent 参数越界拒绝
  Test: subagent_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: subagent 说明 section 注册
  Test: subagent_family_pins_the_catalog_tables
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 subagent 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: subagent 参数 description 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 subagent 已注册
  当 校验 schema 时
  那么 参数行 [description:string:req（3-5 词）] 的名称与类型按目录行实现

Scenario: subagent 参数 description 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 subagent 已注册
  当 校验 schema 时
  那么 参数行 [description:string:req（3-5 词）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: subagent 参数 prompt 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 subagent 已注册
  当 校验 schema 时
  那么 参数行 [prompt:string:req（自包含，child 不共享对话）] 的名称与类型按目录行实现

Scenario: subagent 参数 prompt 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 subagent 已注册
  当 校验 schema 时
  那么 参数行 [prompt:string:req（自包含，child 不共享对话）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: subagent 参数 cwd 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 subagent 已注册
  当 校验 schema 时
  那么 参数行 [cwd:opt（相对按当前，省略继承；双方后续变更互不影响）] 的名称与类型按目录行实现

Scenario: subagent 参数 cwd 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 subagent 已注册
  当 校验 schema 时
  那么 参数行 [cwd:opt（相对按当前，省略继承；双方后续变更互不影响）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: subagent 行为 1
  Test: parent_log_gains_the_catalog_chunks_and_lifecycle_edges
  假设 工具 subagent 执行时
  当 达到触发条件时
  那么 立即返回 child id，完成通知；config provider 必填、maxDepth（0=禁委托或 provider-managed；省略读 Host 默认 1）、agentPreset/allowedAgentPresets（非空才暴露 agent_preset）

Scenario: interrupt_agent 调度与呈现
  Test: subagent_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 interrupt_agent 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: interrupt_agent 参数越界拒绝
  Test: subagent_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: interrupt_agent 说明 section 注册
  Test: subagent_family_pins_the_catalog_tables
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 interrupt_agent 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: interrupt_agent 参数 agent_id 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 interrupt_agent 已注册
  当 校验 schema 时
  那么 参数行 [agent_id:string:req（直接子代或更深后代）] 的名称与类型按目录行实现

Scenario: interrupt_agent 参数 agent_id 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 interrupt_agent 已注册
  当 校验 schema 时
  那么 参数行 [agent_id:string:req（直接子代或更深后代）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: interrupt_agent 行为 1
  Test: interrupt_requests_return_without_waiting
  假设 工具 interrupt_agent 执行时
  当 达到触发条件时
  那么 请求停止不等待；外部执行永久停止；其启动的 subagent 继续跑

Scenario: list_agents 调度与呈现
  Test: subagent_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 list_agents 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: list_agents 参数越界拒绝
  Test: subagent_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: list_agents 说明 section 注册
  Test: subagent_family_pins_the_catalog_tables
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 list_agents 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: list_agents 参数 scope 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 list_agents 已注册
  当 校验 schema 时
  那么 参数行 [scope:opt:enum[children|descendants]（descendants 深>1 仅可 interrupt）] 的名称与类型按目录行实现

Scenario: list_agents 参数 scope 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 list_agents 已注册
  当 校验 schema 时
  那么 参数行 [scope:opt:enum[children|descendants]（descendants 深>1 仅可 interrupt）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: send_message 调度与呈现
  Test: subagent_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 send_message 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: send_message 参数越界拒绝
  Test: subagent_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: send_message 说明 section 注册
  Test: subagent_family_pins_the_catalog_tables
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 send_message 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: send_message 参数 agent_id 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 send_message 已注册
  当 校验 schema 时
  那么 参数行 [agent_id:string:req] 的名称与类型按目录行实现

Scenario: send_message 参数 agent_id 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 send_message 已注册
  当 校验 schema 时
  那么 参数行 [agent_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: send_message 参数 message 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 send_message 已注册
  当 校验 schema 时
  那么 参数行 [message:string:req] 的名称与类型按目录行实现

Scenario: send_message 参数 message 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 send_message 已注册
  当 校验 schema 时
  那么 参数行 [message:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: send_message 行为 1
  Test: send_message_returns_delivery_confirmation
  假设 工具 send_message 执行时
  当 达到触发条件时
  那么 工作中者最近 step 收到，空闲者开新轮；返回送达确认非答案

Scenario: list_subagent_models 调度与呈现
  Test: subagent_family_pins_the_catalog_tables
  假设 合约要求的行为已实现
  当 读取工具 list_subagent_models 的声明时
  那么 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

Scenario: list_subagent_models 参数越界拒绝
  Test: subagent_family_pins_the_catalog_tables
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

Scenario: list_subagent_models 说明 section 注册
  Test: subagent_family_pins_the_catalog_tables
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 工具 list_subagent_models 的说明 section 由工具插件注册且 order 位于 1000-3000，文本从 catalog 逐字抽取

Scenario: list_subagent_models 参数 provider 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
  那么 参数行 [provider:opt] 的名称与类型按目录行实现

Scenario: list_subagent_models 参数 provider 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
  那么 参数行 [provider:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: list_subagent_models 参数 model 形状
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
  那么 参数行 [model:opt（需 provider）] 的名称与类型按目录行实现

Scenario: list_subagent_models 参数 model 约束
  Test: subagent_family_pins_the_catalog_tables
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
  那么 参数行 [model:opt（需 provider）] 的 required、默认值与枚举约束按目录行实现并冻结对照

Scenario: list_subagent_models 行为 1
  Test: list_subagent_models_answers_the_live_catalog
  假设 工具 list_subagent_models 执行时
  当 达到触发条件时
  那么 目录仅 advisory

Scenario: agent-loop 授予反向消费者 agent 面
  Test: skills_grant_breaks_the_declaration_cycle
  假设 fr-agent-loop 与 fr-tools-builtin 同时装配，agent-loop 声明 skills
  当 boot 完成时
  那么 agent-loop 的 grant 使 builtin-tools/working-directory/approval 可 require agent，装配无声明环

Scenario: 激活失败由内核 watch 回滚跨插件注册
  Test: a_failed_setup_watches_the_release_targets_and_retries
  假设 激活在跨插件注册完成后、存储域打开时失败
  当 setup 返回 null
  那么 三个 RELEASE_BY_OWNER watch 记录已登记并由内核失败回滚统一投递；同一宿主重试激活成功且不留 worker

Scenario: 三个释放目标在注册前登记 watch
  Test: setup_watches_the_three_release_targets
  当 激活装配跨插件注册时
  那么 先向 system-prompt、session-projections、tools 登记 RELEASE_BY_OWNER 交付

Scenario: watch 登记被拒绝即拒绝激活
  Test: a_refused_watch_declines_the_setup
  假设 宿主拒绝 watch 登记
  当 setup 时
  那么 拒绝整个激活（fail-closed），不进入跨插件注册

Scenario: 受管范围在直接子进程退出后仍存活于后台成员
  Test: a_survivor_outliving_the_direct_child_keeps_the_range_observable
  假设 一次 spawn 的直接子进程在组内留下仍存活的后台成员后退出
  当 查询 wait_for_exit 时
  那么 不返回已结算，且 terminate 的终止阶梯杀掉该后台成员（组存活探针按正值 pgrp 判定，范围空以 `kill(-pid, 0)` 的 ESRCH 为准）

Scenario: workspace-write 围栏在根目录 root 下不误拒
  Test: the_root_separator_is_not_doubled
  假设 workspace-write 模式且 workspaceRoot 为 /
  当 判定 /home/... 或 /srv/... 是否位于可写根之下时
  那么 判为包含（root 已以分隔符结尾时不得再补一个分隔符，否则 "//" 前缀匹配任何路径都失败，dsh isLexicallyUnder 语义）

Scenario: 成功 teardown 关闭 schedule 存储域
  Test: a_failed_setup_watches_the_release_targets_and_retries
  假设 激活成功且调度 worker 已 join
  当 teardown 时
  那么 向 storage-domain 发送 METHOD_CLOSE {domain: schedule 域名}；存储域 on_close 释放域名，同进程再激活可重新 open

Scenario: 附件存储行配置驱动准入限额
  Test: the_row_config_reaches_the_store_limits
  假设 激活行配置为 home=<scratch>、max-image-bytes=1048576、max-images-per-message=2
  当 setup 解析行配置并装配本地附件存储时
  那么 存储的准入限额为 1 MiB 与 2 张，而不是部署默认的 20 MiB 与 20 张

Scenario: 附件行配置缺键回落部署默认
  Test: an_absent_row_key_keeps_the_deployment_defaults
  假设 激活行 config 为空对象
  当 解析行配置时
  那么 取部署默认；非整数限额与非字符串 home 拒绝解析，零限额在存储校验期被拒

Scenario: 图片压缩限流排队不自锁
  Test: three_concurrent_saves_complete_under_a_bound_of_two
  假设 实例压缩上限为 2 且三个保存任务同时到达
  当 第三个任务排队等待空位时
  那么 等待会释放限流状态锁，前两个任务结算后能唤醒排队者，三者都在有界时间内完成且并发峰值不超过 2；任务 panic 时其槽位仍经 Drop 归还（dsh CompressionLimiter 的 FIFO 语义）

场景: shell 行配置驱动执行器预算
  测试: the_row_config_reaches_the_wired_service
  假设 激活行写 bash-local.timeout-ms=1234
  当 setup 解析行配置并装配 shell 服务时
  那么 bash 执行器解析出的 timeout 为 1234ms，而不是 bundle 烘焙的 60000ms

场景: shell 行配置缺键回落烘焙值
  测试: an_absent_row_key_keeps_the_baked_values
  假设 激活行 config 为空对象
  当 解析行配置时
  那么 取烘焙值（每 owner 并发 10、bash timeout 60s、无 backend-type 覆盖）；负数/非整数/词表外 shell-dialect 与错误的 bash-local 形状拒绝激活，且 jobs-local 与终端后端两组键均可经行值覆盖

Scenario: 子进程句柄随调用方最后一次使用退休
  Test: a_settled_subprocess_retires_its_handle_row
  假设 一条前台搜索子进程已结算且其输出已被读取
  当 调用方显式 dispose 该句柄时
  那么 子进程表删除该行、后续对该句柄的调用报未知句柄；仅结算而不 dispose 时该行保留以便继续读取

Scenario: profile 进程事实进入模型 shell 环境
  Test: collect_carries_the_profile_pair_when_present
  假设 以 profile 事实（web / /profiles/web）构造 ShellEnvRegistry，或无事实构造
  当 collect
  那么 有事实时快照含 FR_HOME/FR_PROFILE/FR_PROFILE_DIR/FR_SESSION_ID/FR_SHELL 五键；无事实时保持 FR_HOME/FR_SESSION_ID/FR_SHELL

Scenario: contributor 信封注册与拒绝
  Test: static_wire_contributor_registers_and_enforces_duplicates
  假设 空 ShellEnvRegistry
  当 StaticContributor::from_wire(web-runtime 信封) 后 register 再 collect；另尝试重复 name 与未声明 value
  那么 FR_WEB_URL=value 出现在快照；重复 name 拒绝；未声明 value 解码拒绝

## Questions

- Source trace: doc/prd.md#17: 内置工具清单与关键语义；参数级 schema 权威来源 docs/tool-catalog.md, doc/prd.md#22: ripgrep 分发对策, confidence: high（清单级；参数级以 catalog 为权威）
- Replace pending test selectors with real test names before lifecycle verification.
