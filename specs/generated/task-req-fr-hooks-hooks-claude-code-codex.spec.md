spec: task
name: "Hooks 桥（Claude Code / Codex）"
tags: [requirements, generated-draft, hooks, plugins, events, protocol]
satisfies: [REQ-FR-HOOKS]
---

## Intent

dsh 以 `hook-protocol`（共享库）+ `hooks-claude-code` + `hooks-codex` 三包提供用户现有 `hooks.json` 的命令钩子桥：在 `agent/created`、`agent/pre-step`、`tools/pre-execute`、`tools/post-execute`、`agent/turn-stopping` 与子代理起止点运行外部命令，按退出码/结构化 stdout 形成 block、ask、additionalContext 与 continue 决策，并把每次调用以 `hook/invoked` / `hook/result` 写入会话日志。PRD 19.2 条 134 将其移出排除清单并要求行为与协议 1:1；fr 以 `fr-hook-protocol`（纯 rlib）+ `fr-hooks-claude-code` + `fr-hooks-codex` 两休眠 cdylib 插件落地，跨动态通道的回调端点、串行生命周期事件与 shell-job 取消载体按 19.2 条 138 登记结构性偏差。

## Decisions

- 实现以 fr-hook-protocol 纯 rlib 承载 dsh hook-protocol 与两桥共享运行时，fr-hooks-claude-code / fr-hooks-codex 为两休眠 cdylib 薄壳；结构性偏差按 PRD 19.2 条 138 登记（tools 回调端点、agent/created 与 turn-stopping 串行事件、unowned shell-job 取消载体、fancy-regex），两行不进入五入口默认 bundle。
- fr-hook-protocol MUST 1:1 移植 dsh hook-protocol 的方言无关面：matcher 校验/匹配（Claude 纯 `[A-Za-z0-9_|]+` 为精确或选择、其余为无锚正则；Codex 一律无锚正则；缺省/空串/`*` 匹配全部；非法正则诊断逐字 `invalid <mode> regex matcher "<pattern>"`）、输出解码（exit 2 为 block 且 trimmed stderr 为 reason；exit 0 且 trimmed stdout 以 `{` 开头时解析顶层 `continue`/`stopReason`/`systemMessage`/legacy `decision`(approve|block)/`reason` 与 `hookSpecificOutput` 的 `hookEventName` 守卫、`permissionDecision`(allow|deny|ask 覆盖 legacy)、`permissionDecisionReason`/`additionalContext`/`updatedInput`；其他退出码非阻塞）、决策归并（rank deny/block > ask > approve/allow > none；同最高 rank 非空 reason 以空行连接；首个 `continue:false` 的 stopReason 保留；context/systemMessage 丢弃空串保序）、事件载荷（`hook/invoked` 与 `hook/result` 字段形与可选省略同 dsh）、runner（timeout 秒→毫秒、缺省 600000；stdin 序列化并可尾换行；基础设施失败转为无 exitCode 的非阻塞 output；durationMs 为整数毫秒）与 stderr 摘要截断（默认 500 字符、超长加 `…`）。
- fr-hooks-claude-code MUST 是 dougong 插件（插件名/ schema 键 `fr-hooks-claude-code`，provide `hooks-claude-code`，inject `shell`/`jobs`/`session-projections`/`working-directory`/`tools`/`agent`/`session-persistence`，listen 六事件 id 固定为 created=1、pre-step=2、turn-stopping=3、subagent/start=4、subagent/end=5、disposed=6）：config `config-path` 必填，`plugin-root`/`project-dir` 可选替换 `${CLAUDE_PLUGIN_ROOT}`/`${CLAUDE_PROJECT_DIR}` 并以后者导出环境变量（缺省运行时目录），`default-timeout-ms` 默认 600000，`stderr-summary-max-chars` 默认 500 且运行期为正整数；支持七个事件 SessionStart/UserPromptSubmit/PreToolUse/PostToolUse/Stop/SubagentStart/SubagentStop；只运行 command 类型，其他类型告警跳过；UserPromptSubmit/Stop 丢弃 matcher；无效 matcher 使整个配置加载失败且不注册任何 hooks（告警含诊断）；缺文件或 JSON 错误同样 inactive 且循环正常运行；payload 按 dsh `base()`/`turnBase()`/`commandOf()`/`blocksToText()` 逐键构造，stdin 末尾带换行，PreToolUse ask 决策生效，SubagentStart/Stop 仅在活子代理上取会话 cwd。
- fr-hooks-codex MUST 是 dougong 插件（插件名/ schema 键 `fr-hooks-codex`，provide `hooks-codex`，inject/listen 与 Claude 桥同构）：config `config-path` 必填、`model` 默认空串、`default-timeout-ms` 默认 600000、`stderr-summary-max-chars` 默认 500；仅支持 PreToolUse/PostToolUse/SessionStart/UserPromptSubmit/Stop 五事件子集；`type` 非 command 与 `async:true` 跳过并告警、`timeout`/`timeoutSec` 别名均可；payload 每事件含 `model`/`permission_mode: "default"`/`transcript_path: null` 且 turn 作用域事件含 `turn_id`（Pre/Post/Stop 取 lastTurn，UserPromptSubmit 取事件 turn）、tool_input 为 `{command}` 形；stdin 无尾换行；SessionStart/UserPromptSubmit 纯 stdout 仅在 exit 0 且非 `{` 开头且无 structured additionalContext 时作为 additionalContext；ask 决策被忽略（仅委托/阻断）。
- 决策与上下文集成 MUST：UserPromptSubmit deny 在模型调用前 rejected turn（事件序 turn/start→hook/invoked→hook/result→turn/end blocked，无 LLM 请求）；additionalContext 以 `source.kind: "hooks-claude-code"|"hooks-codex"` 的 user 消息注入（SessionStart 在首个 pre-step 前置到 claimed 批次并可被 UserPromptSubmit 看到；UserPromptSubmit/PostToolUse 追加到后续批次；PostToolUse block 反馈取 reason 或 `blocked by PostToolUse hook`，additionalContexts 恒存在且 hook context 置顶）；PreToolUse deny 阻止真实工具执行（reason 取 stderr 或 `blocked by PreToolUse hook`，ask 仅 Claude 生效并取 reason）；Stop deny 以 user 消息 steer 继续同 turn（reason 或 `continue: blocked by Stop hook`）；SubagentStart 经 agent inject 非唤醒注入活子会话、SubagentStop 观察并 detached 执行；SessionStart/Subagent 运行失败捕获告警不失败 turn（SessionStart 直跑、Subagent detached 且 teardown 取消/join）；hook/invoked→hook/result 仅在有 session 与 turn 时成对写入且 handlerId 一致，无 turn 点不写。
- 载体与结构性偏差 MUST 按 PRD 19.2 条 138 对齐：fr-agent-loop 在会话 attach 后以 MODE_SERIAL 发布 `agent/created`（`{sessionId, source}`，create=startup/resume=resume，创建/resume 入口失败时传播）；driver 在 turn 结束前以 MODE_SERIAL 发布 `agent/turn-stopping`（`{sessionId, turn}`）并在 dispatch 后 poll 以处理监听器 steer；tools 回调经 fr-wire `hooks_claude_code`/`hooks_codex` selectors（describe=0、pre-execute=1、post-execute=2）与 grant 完成 enter/exit CPS 帧；钩子命令经 shell 服务 resolve→start（unowned）→jobs wait→shell result→jobs remove，取消探针为 tools abort-state（工具点）/agent STATUS cancelPending（pre-step/Stop）/宿主 activation_alive(self)（处置与 detached），5s 取消收口宽限；matcher 用 fancy-regex；告警前缀为 fr-hooks-*。
- 装配与配置面 MUST：fr-schema 增 `fr-hooks-claude-code` 与 `fr-hooks-codex` 两行（键 kebab-case、未知键拒、默认值同上，`config-path` 必填）；两插件行在五入口 bundle 默认休眠（不出现），经部署 patch 可装配并完成真实 dylib 链路；config catalog 将两行列入休眠行说明；PRD 19.2 条 138 登记偏差。

## Boundaries

### Allowed Changes
- crates/fr-hook-protocol/**
- crates/fr-hooks-claude-code/**
- crates/fr-hooks-codex/**
- crates/fr-wire/src/services.rs
- crates/fr-schema/**
- crates/fr-agent-loop/**
- crates/fr/tests/**
- Cargo.toml
- Cargo.lock
- scripts/**
- doc/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 退出码与结构化输出解码
  Test:
    Package: fr-hook-protocol
    Filter: exit_code_semantics_match_the_protocol
  假设 输出分别来自 exit 0 空 stdin、exit 2 stderr、exit 1、启动失败与带 hookSpecificOutput 的结构化 stdout
  当 解码输出时
  那么 依次得到中性、block+reason、非阻塞错误、无 exitCode、按 eventName 守卫的 permissionDecision/additionalContext/updatedInput 字段，legacy decision 仅接受 approve/block

Scenario: 归并优先级与附加信息
  Test:
    Package: fr-hook-protocol
    Filter: merge_uses_restrictive_precedence_and_groups_reasons
  假设 多个 hook 输出分别带 deny、ask、block、continue:false 与上下文
  当 归并输出时
  那么 denial 优先于 ask/allow、reason 以空行连接、首个 stopReason 保留、空上下文丢弃且其余按序收集

Scenario: matcher 方言与选择
  Test:
    Package: fr-hook-protocol
    Filter: matcher_modes_follow_the_dialect_contract
  假设 matcher 分别为 Bash|Edit、正则、`(模式，或配置含空 hook 组
  当 校验与选择分组时
  那么 Claude 纯词模式按字面或匹配、Codex 一律正则、非法正则为精确诊断、匹配全部哨兵通过且空组不执行

Scenario: hook 事件载荷
  Test:
    Package: fr-hook-protocol
    Filter: durable_event_payloads_match_the_wire_shape
  假设 记录一次有 turn 的调用与一次 continue:false 结果
  当 生成事件数据时
  那么 hook/invoked 与 hook/result 的键名/可选字段/decision 别名（stop/pass）与 dsh 一致

Scenario: runner 帧化与错误降级
  Test:
    Package: fr-hook-protocol
    Filter: run_hook_frames_stdin_timeout_and_infra_errors
  假设 命令带超时与 stdin 载荷运行，或 shell 不可用，或时钟跨 5ms
  当 运行 hook 时
  那么 stdin 按方言尾换行、超时与默认值传递、durationMs 取差值、基础设施错误成为无 exitCode 输出

Scenario: 配置解析与替换
  Test:
    Package: fr-hook-protocol
    Filter: config_parsers_apply_dialect_rules
  假设 hooks.json 同时含 command 与非 command 钩子、CLAUDE_PLUGIN_ROOT 与 CLAUDE_PROJECT_DIR 词元、UserPromptSubmit matcher 与非法 matcher 两形
  当 加载配置时
  那么 command 得到替换并保留 timeoutSec、非 command 被跳过告警、UserPromptSubmit matcher 被丢弃、非法 matcher 使配置整体 inactive 且无 hooks 注册

Scenario: Claude 载荷与决策形状
  Test:
    Package: fr-hook-protocol
    Filter: bridge_maps_pre_tool_ask_deny_and_post_tool_context
  假设 SessionStart/UserPromptSubmit/PreToolUse/PostToolUse/Stop/SubagentStart/SubagentStop 各触发一个命令钩子
  当 构造 stdin 与映射结果时
  那么 stdin 以换行结尾、含 hook_event_name 与对应 source/tool_name/tool_input/tool_use_id/tool_response/agent_id/agent_type/cwd、CLAUDE_PROJECT_DIR 导出、ask 返回 final ask decision

Scenario: 真实装配会话启动与工具拒绝
  Test:
    Package: fr
    Filter: claude_code_start_context_and_pre_tool_use_deny_over_the_real_assembly
  假设 headless + patch 装配 fr-hooks-claude-code，SessionStart 输出 additionalContext 且 PreToolUse matcher=bash 退出 2
  当 模型先请求 bash 再给最终答复
  那么 首个模型请求含 SessionStart context、bash 命令未执行、tool_result 含拒绝原因、会话日志含 user/message hooks-claude-code 源与成对 hook 事件

Scenario: UserPromptSubmit 阻断无模型调用
  Test:
    Package: fr
    Filter: claude_code_user_prompt_submit_blocks_before_the_model_call
  假设 headless + patch 装配 fr-hooks-claude-code，UserPromptSubmit 脚本 exit 2
  当 提交任务时
  那么 运行以 blocked 退出、模型请求数为 0、日志顺序为 turn/start→hook/invoked→hook/result→turn/end

Scenario: Codex 配置子集与跳过规则
  Test:
    Package: fr-hook-protocol
    Filter: config_parsers_apply_dialect_rules
  假设 hooks.json 含 async command、prompt 类型、timeoutSec 别名与非法 matcher
  当 加载配置时
  那么 async/非 command 告警跳过、timeoutSec 生效、非法 matcher 拒绝整体配置

Scenario: Codex 载荷与纯 stdout 上下文
  Test:
    Package: fr-hook-protocol
    Filter: bridge_codex_payloads_stamp_model_turn_and_plain_stdout_context
  假设 Codex SessionStart 输出纯 stdout 且事件带 model 配置与 resume source，PreToolUse 带 command 参数
  当 构造 stdin 并注入上下文时
  那么 stdin 无尾换行、含 model/permission_mode/transcript_path:null 与 turn_id、tool_input 为 {command}、纯 stdout 成为 hooks-codex 源 context

Scenario: 真实装配 Stop 绕行
  Test:
    Package: fr
    Filter: codex_start_plain_context_and_stop_continue_over_the_real_assembly
  假设 headless + patch 装配 fr-hooks-codex，Stop 钩子首次 exit 2 后次次 exit 0
  当 模型给出第一版答复后 turn 将结束
  那么 Stop 理由以 hooks-codex context 注入并触发第二个模型请求，最终答复落地且日志含两次 Stop 调用（block 后 pass）

Scenario: SessionStart 与 UserPromptSubmit 上下文顺序
  Test:
    Package: fr-hook-protocol
    Filter: bridge_stages_session_start_context_and_appends_user_prompt_context
  假设 桥暂存 SessionStart context 后收到 pre-step 批次与 UserPromptSubmit additionalContext
  当 结算水位线链值时
  那么 首个延迟载荷把 SessionStart context 前置到 claimed 批次、续延决定追加 UserPromptSubmit context、hook/invoked/result 配对落盘

Scenario: PreToolUse ask/deny 与 PostToolUse 上下文
  Test:
    Package: fr-hook-protocol
    Filter: bridge_maps_pre_tool_ask_deny_and_post_tool_context
  假设 工具回调 enter/exit 帧分别触发 ask、exit 2 deny 与 PostToolUse additionalContext
  当 桥服务回调时
  那么 ask 返回 final ask、deny 返回 final deny（空 stderr 用默认原因）、post enter 委托且 exit 决定把 context 置顶到 additionalContexts、stdin 含 tool_name/tool_input/tool_response 与 turn

Scenario: 子代理钩子 detached 运行
  Test:
    Package: fr-hook-protocol
    Filter: bridge_subagent_start_injects_context_and_stop_runs_detached
  假设 SubagentStart 输出 additionalContext 且 SubagentStop 退出 0
  当 起止事件到达时
  那么 start 以非唤醒 agent inject 向活子会话注入 hooks-claude-code context，stop 在 detached worker 取子会话 cwd 运行并在 teardown join

Scenario: 配置加载失败保持透传
  Test:
    Package: fr-hook-protocol
    Filter: bridge_load_failure_is_inactive_and_preserves_the_waterfall_identity
  假设 config-path 指向不存在的文件
  当 插件激活并收到 pre-step 与工具回调时
  那么 不注册 tools 回调、不写 hook 事件、无续延与无续延两种 pre-step 分别返回 Deferred(None) 与原始 payload 字节

Scenario: agent/created 串行发布
  Test:
    Package: fr-agent-loop
    Filter: create_and_resume_publish_agent_created_serial_events
  假设 fr-agent-loop 执行 create 与 resume
  当 会话驱动 attach 后
  那么 分别以 MODE_SERIAL 派发 agent/created（source=startup/resume），派发在插件自有线程执行，失败使生命周期调用失败

Scenario: turn-stopping 派发后 steer 可续步
  Test:
    Package: fr
    Filter: codex_start_plain_context_and_stop_continue_over_the_real_assembly
  假设 driver 在 turn 收尾前发布 agent/turn-stopping 且监听器通过 agent steer 写入消息
  当 driver 完成 dispatch 并 poll 时
  那么 next-step 非空时循环继续而不结束 turn

Scenario: shell 任务取消载体
  Test:
    Package: fr-hook-protocol
    Filter: bridge_cancellation_probe_kills_and_removes_the_hook_job
  假设 钩子命令运行中 tool abort-state 或 agent cancelPending 或 activation_alive 翻转
  当 桥的等待切片轮询到取消时
  那么 发出 jobs kill 并等待进程收口，超 5s 宽限返回非阻塞错误；任务完成后 jobs remove

Scenario: schema 行形状
  Test:
    Package: fr-schema
    Filter: hook_bridge_rows_declare_the_dsh_keys_and_defaults
  假设 fr-schema 注册表已构建
  当 校验两桥行配置时
  那么 键为 kebab-case、config-path 必填、未知键拒绝、Claude 两数值默认 600000/500、Codex model 默认空串

Scenario: 休眠挂载与真装配
  Test:
    Package: fr
    Filter: hook_bridge_rows_stay_dormant_in_the_shipped_bundles
  假设 五入口 bundle 与部署 patch
  当 枚举默认行或 patch 启用桥行时
  那么 默认不出现两桥行；patch 启用后真实 dylib 装配可运行为 headless 会话并写 hooks 事件；config catalog 休眠说明包含两行

## Questions

None.
