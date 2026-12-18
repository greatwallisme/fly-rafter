spec: task
name: "Workflow 编排引擎与工具"
tags: [requirements, workflow, plugins, subagents, protocol]
satisfies: [REQ-FR-WORKFLOW]
---

## Intent

按 PRD 19.2 条 134/140 落地 dsh `packages/workflow` 三包的 1:1 行为：`fr-workflow` 提供缝词汇与宿主校验（meta/错误码/provider/cap/结果信封），`fr-workflow-ptc` 以 `workflowEngine` 服务经共享 PTC 运行时执行脚本并扇出 caller 交付的子代理，`fr-tool-workflow` 注册 `workflow` 模型工具、`tool:workflow` prompt section、持久记录与后台作业镜像；两行进入五入口默认 bundle 并按 dsh 预设启用/disabled。跨 dylib 的 Promise/回调/作业闭包/子代理句柄与 `ptcRuntime` 服务偏差按条 140 登记。

## Decisions

- `fr-workflow`（纯 rlib）逐字移植 dsh `workflow` 缝词汇与校验：`WorkflowError` 十一码/`{name,code,message,fatal}` 载体、`validate_meta` 收集全部违规一次报 `META_INVALID`、meta 语句正则 `^\s*export\s+const\s+meta\b`、provider/cap 解析逐字文案、guest 结果形状校验、`workflow "<name>" completed (<n> agents).\nReturn value:\n<pretty JSON>` 渲染与 UTF-16 截断后缀。
- `fr-workflow-ptc`（provide `workflowEngine`；inject `subagents`/`ptcRuntime`/`sandbox-policy`/`working-directory`/`session-persistence`/`jobs`）：方法 describe=0/start=1/poll=2/cancel=3/dispose=4，guest 回调 100 begin/101 start-child/102 child-result/103 dispose-child/104 progress；配置 kebab-case 默认 `provider=spawn`/`max-concurrent-agents=0`/`max-total-agents=1000`/`max-items-per-call=4096`/`sync-timeout-ms=5000`；start 先同步校验后发布事件/记录/作业；后台运行登记 external job（kind `workflow`、cancel 指向引擎 cancel，reason `background workflow job killed`）并镜像 phase/log/agent 写入 job 环与 progress；持久记录 `tool-workflow/run-start|agent-start|agent-end|run-end` 仅顶层调用，append 失败后停写并告警；`workflow/*` 内核事件载荷按 dsh；取消首因生效并传播 `ptcRuntime#cancel`，teardown 取消全部活 run 并 join。
- `fr-tool-workflow`（provide `workflow-tool`；inject `tools`/`workflowEngine`/`system-prompt`）：配置 kebab-case `tool-name=workflow`/`max-result-chars=50000`/`enable-run-in-background=true`；注册参数与描述从 dsh tool-catalog 抽取、output oneOf 两臂（foreground `result` 无类型 required 承载 dsh `type:"json"`）、order 2600 且 requiresTool=tool-name 的 `tool:<name>` section；前台 start→10ms poll→abort 转发 cancel `parent step aborted`→dispose，非 completed reason 逐字错误；后台返回 jobId/runId 并固定文案；render/presentCall 与 dsh 对齐；teardown 注销。
- 载体偏差（PRD 19.2 条 140）：dsh 进程内 Promise/回调/作业闭包/子代理句柄改为非阻塞服务 handle + 10ms 轮询 + guest 回调端点；`fr-ptc` 增 provide `ptcRuntime`（方法带 100–104：describe/start/poll/cancel/parse，bindings 端点 `{runTag,args}`、wait 10ms 轮询 `{"pending":true}`，`parse` 用 Node `--input-type=module --eval` 做 `new vm.Script` 检查、内嵌 launch 跳过宿主解析）；`fr-subagent` 增 `delivery:"parent"|"caller"`（caller 不向父会话发 `subagent-settled`/返回指引，结果留存至 dispose）与方法 22 provider-exists/23 activation-result/24 activation-dispose；`fr-shell` jobs 增外部生产者 1014 register-external/1015 append/1016 progress/1017 settle；dougong 实例锁使持久记录与后台 job 镜像/结算合入引擎线程。
- 装配：`fr-schema` 增 `fr-workflow-ptc`/`fr-tool-workflow` 两行（未知键拒、默认值/上下界）；五入口 bundle 加两行；web presets standard/cordis 启用、ptc disabled；`fr-agent-preset` managed allow 表纳入 `workflow` 且 ptc/minimal 屏蔽；`scripts/generate-tool-catalog.py` 抽 workflow 目录；config/tool catalog 由生成器更新；scope 负向枚举移除已实现的 workflow/create_worktree/present。
- 不变式：任何失败（meta/脚本/provider/cap/运行时/工具输入）在发布副作用前拒绝或映射为工具错误，不 panic；取消与 dispose 幂等；跨插件调用必须由 setup 的 grant 授权（`ptcRuntime` → `workflowEngine`、`jobs` → `workflowEngine`、`workflow-tool` → tools）；wire 字段名保持协议 camelCase，Rust 标识符 snake_case。

## Boundaries

### Allowed Changes
- crates/fr-workflow/**
- crates/fr-workflow-ptc/**
- crates/fr-tool-workflow/**
- crates/fr-ptc/**
- crates/fr-subagent/**
- crates/fr-shell/**
- crates/fr-wire/src/services.rs
- crates/fr-schema/**
- crates/fr-config/**
- crates/fr-agent-preset/**
- crates/fr/tests/**
- Cargo.toml
- Cargo.lock
- scripts/**
- doc/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目
- 不得放宽 lint、断言或测试门槛换取绿灯

## Completion Criteria

Scenario: meta 校验收集全部违规
  Test:
    Package: fr-workflow
    Filter: meta_validation_names_every_violation
  假设 meta 为非对象、含未知键、缺 name/description、字段类型错误与 phase 形状错误
  当 调用 validate_meta
  那么 返回 META_INVALID 且消息一次列出全部违规字段与 dsh 文案

Scenario: meta 语句探测
  Test:
    Package: fr-workflow
    Filter: meta_statement_detection_matches_the_dsh_regex
  假设 脚本分别以空白开头导出 meta、普通 `export const metadata` 与普通 return
  当 探测 meta 语句
  那么 仅 `export const meta` 判定为语句

Scenario: provider 与 cap 解析
  Test:
    Package: fr-workflow
    Filter: provider_and_cap_resolution_follow_dsh
  假设 提供覆盖/缺省 provider、非法 provider、未注册 provider 与合法/非法/超 ceiling 的 maxTotalAgents
  当 解析 provider 与 maxTotalAgents
  那么 合法值返回解析结果，非法值按逐字文案与错误码拒绝

Scenario: guest 结果校验
  Test:
    Package: fr-workflow
    Filter: guest_result_parsing_rejects_malformed_shapes
  假设 guest 返回合法 completed 结果与多种畸形结果
  当 解析结果
  那么 畸形形状按 dsh 文案拒绝，合法形状返回 stopReason/value/agentsStarted

Scenario: 结果信封渲染与截断
  Test:
    Package: fr-workflow
    Filter: result_rendering_matches_the_dsh_envelope_and_cap
  假设 值分别未截断、单数 agent 与超过 UTF-16 上限
  当 渲染结果
  那么 输出包含 workflow 名称、agents/agent 单复数、Return value 与 UTF-16 截断后缀

Scenario: 引擎启动校验与同步拒绝
  Test:
    Package: fr-workflow-ptc
    Filter: start_rejects_closed_and_malformed_requests_before_outbound_calls
  假设 分别以关闭态、非字符串脚本、非法 meta、带 meta 语句脚本与合法早期请求调用 start
  当 引擎处理 start
  那么 在发布任何事件/记录/作业前按逐字文案同步拒绝，早期校验失败不触达 outbound

Scenario: 引擎配置解析
  Test:
    Package: fr-workflow-ptc
    Filter: kebab_keys_parse_and_bounds_refuse
  假设 行 config 为空、kebab 全键与越界值
  当 解析 RowConfig
  那么 默认值/provider/上限正确，未知键或越界拒绝

Scenario: 引擎描述
  Test:
    Package: fr-workflow-ptc
    Filter: describe_reports_provider_and_cap
  假设 引擎以默认配置激活
  当 调用 describe
  那么 回显 service=workflowEngine、provider=spawn 与 maxTotalAgents=1000

Scenario: guest 回调与进度校验
  Test:
    Package: fr-workflow-ptc
    Filter: guest_begin_and_progress_expose_state_and_validate_events
  假设 运行中 run 收到 begin 与合法/畸形 progress 事件
  当 引擎处理回调
  那么 begin 返回 meta/body/limits/args，合法 progress 更新 live agent 状态，畸形事件按逐字文案拒绝

Scenario: 进度事件校验文案
  Test:
    Package: fr-workflow-ptc
    Filter: progress_validation_matches_host_messages
  假设 进度事件依次为非对象、未知 type、seq 非正与非法 outcome
  当 校验进度事件
  那么 分别按 dsh 逐字文案拒绝

Scenario: 引擎取消与处置
  Test:
    Package: fr-workflow-ptc
    Filter: cancel_uses_first_reason_and_dispose_removes_settled_runs
  假设 运行中的 run 收到带 reason 的 cancel、未知 run 的 cancel 与两次 dispose
  当 引擎处理取消与 dispose
  那么 首个取消原因生效、重复/未知调用幂等、已结算 run 被移除

Scenario: 后台作业结算映射
  Test:
    Package: fr-workflow-ptc
    Filter: job_outcomes_map_the_three_stop_reasons
  假设 completed（单数 agent）/cancelled/error 三种 stopReason
  当 映射 job outcome
  那么 completed 带 `1 agent` detail 与渲染 result，cancelled 为 killed，error 为 failed 且 detail 为错误消息

Scenario: 持久记录失败后停写
  Test:
    Package: fr-workflow-ptc
    Filter: record_append_failure_disables_further_records
  假设 顶层 run 的 record 已启用且 append 传输失败
  当 调用 append_record
  那么 record 被禁用，后续记录不再尝试

Scenario: 引擎描述符声明
  Test:
    Package: fr-workflow-ptc
    Filter: descriptor_declares_the_engine_and_dependencies
  假设 读取静态 descriptor
  当 解析 JSON
  那么 name=fr-workflow-ptc、provide=[workflowEngine]、inject 六项与 dsh 载体面一致

Scenario: 工具配置解析
  Test:
    Package: fr-tool-workflow
    Filter: defaults_and_kebab_keys_parse
  假设 行 config 为空、kebab 全键与非法值
  当 解析 RowConfig
  那么 默认 tool-name=workflow/max-result-chars=50000/后台开启，非法值拒绝

Scenario: 工具参数目录行与后台门控
  Test:
    Package: fr-tool-workflow
    Filter: parameters_pin_the_catalog_row_and_background_gate
  假设 后台开启与关闭两形配置
  当 构造参数表
  那么 默认含 script/meta/args/run_in_background 且 script 描述取目录常量，关闭后台隐藏 run_in_background

Scenario: 工具输出 schema 两臂
  Test:
    Package: fr-tool-workflow
    Filter: output_schema_pins_the_foreground_and_background_arms
  假设 构造输出 schema
  当 读取 oneOf 两臂
  那么 background/foreground 常量正确，foreground 的 result 为无类型 required

Scenario: 工具 required 方言折叠
  Test:
    Package: fr-tool-workflow
    Filter: standardize_required_folds_the_authoring_dialect
  假设 注册表含 property 级 required 的嵌套 schema
  当 运行 standardize_required
  那么 折叠为对象级 required 数组且不破坏已有标准形

Scenario: 工具注册与后台门控
  Test:
    Package: fr-tool-workflow
    Filter: tool_registration_hides_background_when_disabled
  假设 RowConfig 为默认与 enable-run-in-background=false 两形
  当 构造工具注册
  那么 工具名 workflow、默认暴露 run_in_background、关闭时移除该参数

Scenario: 工具 section 文本模板
  Test:
    Package: fr-tool-workflow
    Filter: section_text_composes_the_generated_template
  假设 工具名分别为 workflow 与自定义名
  当 拼接 section 文本
  那么 模板由抽取的头尾包裹 tool-name 且以 `Use the ... tool ONLY` 开头

Scenario: 工具结果映射三态
  Test:
    Package: fr-tool-workflow
    Filter: result_mapping_covers_the_three_stop_reasons
  假设 completed/cancelled/error 结果 JSON
  当 调用结果映射
  那么 completed 返回 foreground 值，cancel/error 返回逐字错误文案

Scenario: 工具渲染与调用呈现
  Test:
    Package: fr-tool-workflow
    Filter: render_and_present_call_pin_the_two_envelopes
  假设 前台 completed 值与后台返回值、脚本与 meta.name 参数
  当 调用 render 与 presentCall
  那么 前台输出 text 块含 completed 信封，后台输出固定提示，presentCall 返回 generic 卡片标题与 rawInput

Scenario: 工具执行拒绝
  Test:
    Package: fr-tool-workflow
    Filter: execute_refuses_missing_agent_and_disabled_background
  假设 调用帧缺 agent，或后台禁用时传入 run_in_background=true
  当 调用 execute
  那么 分别返回逐字工具错误且不启动引擎调用

Scenario: ptcRuntime policy 解析
  Test:
    Package: fr-ptc
    Filter: policy_requires_mode_and_root
  假设 policy 缺 root 或字段完整
  当 解析 policy
  那么 缺必填字段拒绝，完整字段回显 mode/session_id

Scenario: ptcRuntime 结果投影
  Test:
    Package: fr-ptc
    Filter: outcome_json_preserves_error_and_sandbox
  假设 RunOutcome 同时携带 logs/error/sandbox
  当 序列化 outcome
  那么 保留 error kind/message、sandbox enforcement 与 logs

Scenario: 子代理 caller 交付
  Test:
    Package: fr-subagent
    Filter: caller_delivery_collects_the_result_without_a_parent_notice
  假设 以 caller 模式启动一个完成子代理
  当 子代理结算并读取 activation-result 后 dispose
  那么 父会话无 subagent-settled 通知与返回指引、activation-result 先 pending 后 done 含输出与 stopReason、dispose 后结果清除且 provider-exists 正确

Scenario: jobs 外部生产者联动
  Test:
    Package: fr-shell
    Filter: external_producer_jobs_band_roundtrips
  假设 通过 1014 register-external 登记带取消端点的 owned job
  当 调用 1015 append（log/stdout）、1016 progress、1005 kill 与 1017 settle 后 1003 read
  那么 活态 progress 可见、kill 返回 requested、结算后 status/detail/result 与 log/stdout 块可读

Scenario: schema 两行与配置默认
  Test:
    Package: fr-schema
    Filter: workflow_rows_declare_the_dsh_keys_and_defaults
  假设 fr-schema 注册表
  当 校验两行配置与未知键
  那么 键 kebab-case、默认值/上下界与 dsh 一致且未知键拒绝

Scenario: workflow 装配行与 preset 掩码
  Test:
    Package: fr-agent-preset
    Filter: standard_and_cordis_expose_workflow_and_ptc_masks_it
  假设 standard/cordis/ptc/minimal preset 计算可观察工具集
  当 读取 preset 行与 allow 结果
  那么 standard/cordis 暴露 workflow、ptc/minimal 屏蔽，preset 行启用/禁用状态与 dsh 对齐

Scenario: 默认 bundle 包含 workflow 两行
  Test:
    Package: fr
    Filter: default_assembly_matches_the_frozen_m1_manifest
  假设 headless 默认装配编译
  当 枚举默认 manifest id
  那么 workflow-ptc 与 tool-workflow 位于 ptc 之后且其余冻结行集合保持

Scenario: 真实装配运行 foreground workflow
  Test:
    Package: fr
    Filter: workflow_runs_two_children_and_records_durable_events
  假设 真实 fr 二进制以 headless 装配加载 workflow 两插件，mock 模型先调用 workflow 工具（脚本顺序调用两个子代理并返回二者结果）再给最终答复
  当 运行会话
  那么 退出码 0、父日志记录序列为 run-start/agent-start/agent-end/agent-start/agent-end/run-end、工具结果含 completed 信封与两子结果、父会话无 subagent-settled 源且请求数为 4

Scenario: 真实装配运行 background workflow
  Test:
    Package: fr
    Filter: workflow_background_job_mirrors_progress_and_settles_with_result
  假设 真实 fr 装配下模型以 run_in_background=true 启动双子代理 workflow，完成通知后调用 job_output wait:true
  当 运行会话
  那么 后台作业记录 job/settled 为 completed（detail=2 agents），tool/result 含后台启动提示、job_output 返回 completed 信封与两个子结果，父日志记录序列完整且无 subagent-settled 源

## Questions

- Source trace: doc/prd.md 19.2 条 134、140；dsh packages/workflow/{workflow,workflow-ptc,tool-workflow} 源码与 docs/{subsystems/workflow.md,tool-catalog.md,config-catalog.md}；载体扩展见 crates/fr-ptc/src/ptc_runtime.rs、crates/fr-subagent/src/manager.rs、crates/fr-shell/src/{jobs_local,service}.rs、crates/fr-wire/src/services.rs。
- confidence: high（行为与协议逐项对齐；跨 dylib 载体偏差登记 19.2 条 140；后台 job_output wait 在子代理启动期间受既有 dougong 实例锁串行化约束，e2e 按完成通知后收取结果路径验证）。
