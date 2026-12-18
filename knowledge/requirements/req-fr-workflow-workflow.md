---
kind: requirement
id: REQ-FR-WORKFLOW
title: "Workflow 编排引擎与工具"
status: accepted
liveness: auto
tags: [workflow, plugins, subagents, protocol]
---

## Problem

dsh 以 `packages/workflow` 三包提供 workflow 编排能力：`workflow`（服务缝类型/事件/结果校验与错误码）、`workflow-ptc`（经共享 Node PTC 运行时执行脚本并扇出子代理的 `workflowEngine` 服务）与 `tool-workflow`（模型可见 `workflow` 工具、持久记录与后台作业镜像）。PRD 19.2 条 134 将 workflow 移出 19.1 排除清单并要求行为与协议 1:1；fr 以 `fr-workflow`（纯 rlib）、`fr-workflow-ptc` 与 `fr-tool-workflow` 两个 cdylib 插件落地，跨 dylib 的 Promise/回调/作业闭包/子代理句柄载体与 `ptcRuntime` 服务面按 19.2 条 140 登记结构性偏差。

## Requirements

- [REQ-FR-WORKFLOW-1] fr-workflow MUST 1:1 提供 dsh workflow 缝词汇与宿主侧校验：`WorkflowError` 十一码（`SCRIPT_PARSE`/`META_INVALID`/`INVALID_ARGUMENT`/`UNSUPPORTED_OPTION`/`UNSUPPORTED_SCHEMA`/`AGENT_CAP`/`ITEM_CAP`/`AGENT_START`/`AGENT_RESULT`/`RESULT_UNSERIALIZABLE`/`CANCELLED`，默认 fatal）与 `{name:"WorkflowError", code, message, fatal}` 载体；`validateMeta` 对对象、未知字段（报 `meta.<key> is not a recognized field (name/description/whenToUse/phases)`）、name/description 非空字符串、whenToUse/phase 字段类型逐项收集违规并一次报 `META_INVALID`；meta 语句探测 `^\s*export\s+const\s+meta\b`；provider 解析（override 优先，空/带空白报 `workflow subagentProvider must be a non-empty normalized string`，未注册报 `no subagent provider registered for "<provider>"`）；maxTotalAgents 解析（缺省取 ceiling，非正安全整数报 `workflow maxTotalAgents must be a positive safe integer`，超 ceiling 报 `workflow maxTotalAgents <n> exceeds the engine ceiling <m>`）；guest 结果形状校验（stopReason 闭集、value 必须存在、agentsStarted 非负整数）与结果渲染信封 `workflow "<name>" completed (<n> agents).\nReturn value:\n<pretty JSON>`（单数 `1 agent`、按 UTF-16 字符上限截断并追加 `\n… [truncated: <n> more characters]`）。
- [REQ-FR-WORKFLOW-2] fr-workflow-ptc MUST 是 dougong 插件（插件名/schema 键 `fr-workflow-ptc`，provide `workflowEngine`，inject `subagents`/`ptcRuntime`/`sandbox-policy`/`working-directory`/`session-persistence`/`jobs`，listen 空）：服务方法 describe=0、start=1、poll=2、cancel=3、dispose=4 与 guest 回调端点 100 begin、101 start-child、102 child-result、103 dispose-child、104 progress（载荷 `{runTag, args}`，wait 端点返回 `{"pending":true}` 直至结算）；配置键 kebab-case：`provider` 默认 `spawn`、`max-concurrent-agents` 默认 0（自动 `min(16,max(1,cores-2))`）、`max-total-agents` 默认 1000 最小 1、`max-items-per-call` 默认 4096 最小 1、`sync-timeout-ms` 默认 5000 最小 1；setup 校验 schema 与值、经 `ptcRuntime#describe` 确认 language=typescript、经 `session-persistence` 声明四个记录类型并 grant `ptcRuntime` 与 `jobs` 调用 `workflowEngine`（前者用于 PTC 绑定回调，后者用于后台 job kill 的 cancel 端点转发）；start 在发布前同步拒绝关闭态（`workflow engine is closing`）、非字符串 script、meta 校验失败、脚本含 meta 语句（`SCRIPT_PARSE` 固定文案）、`ptcRuntime#parse` 解析失败（前缀 `workflow script does not parse: `）、provider/cap 失败、缺父会话、policy 解析失败与运行时语言不符（`workflow-ptc requires the Node TypeScript PTC runtime`）；成功后发布 `workflow/start`（`{id, meta}`）并写 `tool-workflow/run-start`（`{runId, name}`）、后台调用额外登记 external job（kind `workflow`、label=meta.name、owner=父会话、cancel 指向引擎 cancel 并带 `reason:"background workflow job killed"`）；运行线程经 `working-directory#ensure` 解析 cwd、以 `ptcRuntime#start` 启动脚本、10ms 轮询取结果并产出事件 `workflow/phase`（`{info,title}`）、`workflow/log`（`{info,message}`）、`workflow/agent-start|end`（`{info,agent}`）与 `workflow/end`（`{info,result}`）；持久记录 `tool-workflow/agent-start`（runId/seq/label/childId/可选 phase）、`tool-workflow/agent-end`（runId/seq/outcome）与 `tool-workflow/run-end`（runId/stopReason），仅顶层调用且首个 append 失败后禁用后续记录并告警 `tool-workflow: disabled durable record after <type> append failed: <err>`；后台作业镜像 phase 更新 progress、phase 行追加 `▸ <title>\n`、log 行追加 `<message>\n`、agent 行追加 `agent #<seq> <label> started\n` / `agent #<seq> <outcome>\n`，结算映射 completed→status completed+detail `<n> agent(s)`+result 渲染文本、cancelled→killed、error→failed+detail 错误消息；`agent()` 子调用以 subagents `delivery:"caller"` 启动（label `<meta.name> child <callId>`，透传 prompt/cwd/outputSchema/routeProvider/routeModel），取结果轮询 activation-result 并在结束后 dispose，支持 schema/结构化输出；取消首个原因生效（默认 `workflow cancelled` / `workflow disposed`），经 `ptcRuntime#cancel` 传播，取消结果 `workflow run cancelled: <reason>`，dispose 幂等移除已结算 run，teardown 取消全部活 run 并 join 线程；host 侧 policy 来自 `sandbox-policy#resolve`（mode/workspace_root/session_id）。
- [REQ-FR-WORKFLOW-3] fr-tool-workflow MUST 是 dougong 插件（插件名/schema 键 `fr-tool-workflow`，provide `workflow-tool`，inject `tools`/`workflowEngine`/`system-prompt`）：配置键 kebab-case：`tool-name` 默认 `workflow` 非空、`max-result-chars` 默认 50000 最小 1、`enable-run-in-background` 默认 true；setup 注册模型工具（名称=tool-name，描述与参数由 `scripts/generate-tool-catalog.py` 从 dsh tool-catalog 抽取，参数 script/meta/args/run_in_background，关闭后台时同时隐藏 run_in_background 并拒绝 `run_in_background: true` 报 `run_in_background is disabled for this tool`）、output schema oneOf background/foreground 两臂（foreground 的 result 为无类型 required 属性）、execute/render/presentCall 端点（workflow-tool 方法 0/1/2）、order 2600 且 `requiresTool`=tool-name 的 `tool:<name>` prompt section（文本 `Use the <name> tool ONLY when ...` 模板由目录生成），并 grant `workflow-tool` 给 tools；execute 缺调用 agent 报 `workflow tool requires a calling agent (exec.agent was undefined)`；前台调用 start→poll 循环（10ms）并在调用 abort token 翻转时发送 cancel reason `parent step aborted`，结束时 dispose，completed 映射 `{kind:"foreground", runId, agentsStarted, result}`，cancelled 报 `workflow run was cancelled`（有 error 时 `... (<error>)`），error 报 `workflow run failed: <error>`，未知 reason 报 `workflow run ended abnormally (<reason>)`，start/poll 失败以工具错误返回且失败路径 dispose；后台调用把 tool call `callId`/`rootCallId` 与 maxResultChars 传给引擎并立即返回 `{kind:"background", jobId, runId}`；render 后台文案 `workflow "<name>" started in the background as job <id>. Its return value arrives with the completion notice; check on it with job_output, stop it with job_kill.`，前台以 `render_result` 渲染文本块数组；presentCall 返回 `{card:"generic", title:"workflow: <name>", rawInput:<script>}`；teardown 注销 section 与工具，处置后调用返回 `workflow tool disposed`。
- [REQ-FR-WORKFLOW-4] 载体与结构性偏差 MUST 按 PRD 19.2 条 140 对齐：fr-ptc 增 provide `ptcRuntime`（方法 100 describe/101 start/102 poll/103 cancel/104 parse），`start` 以 binding 端点命名空间承载 guest 回调（wait 端点 10ms 轮询 `{"pending":true}`，runTag 包装），policy 失效（sandbox mode 变化）取消同会话运行；`parse` 在非内嵌 launch 下以 Node `--input-type=module --eval` 对 `new vm.Script('(async () => {\n'+body+'\n})()')` 做纯解析检查，内嵌 launch 跳过宿主解析由 guest 异步报告；fr-subagent 增显式交付模式 `delivery: "parent"|"caller"`（caller 不向父会话发 `subagent-settled` 通知与返回指引，结果留存至 dispose）及方法 22 `provider-exists`、23 `activation-result`（`pending` 或含 output/stopReason/structured 的 done 结果）、24 `activation-dispose`；fr-shell jobs 增外部生产者方法 1014 `register-external`（登记 cancel 端点并在 kill 时转发）、1015 `append`（log 通道）、1016 `progress`、1017 `settle`，使 workflow 后台运行与 job 输出环/结算完整联动；由于 dougong 实例锁阻塞监听器，持久记录与后台 job 镜像/结算合入引擎线程；fr-wire 增 `workflow`/`ptc_runtime`/`workflow_tool` 常量及 jobs/subagents 新方法；fr-tools 原始 schema 以无类型 `result` 承载 dsh `type:"json"` 输出契约。
- [REQ-FR-WORKFLOW-5] 装配、配置与目录 MUST：fr-schema 增 `fr-workflow-ptc`（五键默认值与上下界同上）与 `fr-tool-workflow`（三键默认值与约束同上）两行，未知键拒；两行加入 headless/tui/acp/sdk/web 五入口默认 bundle（dsh base bundle 同含两行）；web presets 按 dsh 对齐 standard/cordis 启用、ptc disabled，fr-agent-preset managed allow 表纳入 `workflow` 且 ptc/minimal 屏蔽，standard/cordis 暴露 workflow；`scripts/generate-tool-catalog.py` 增 workflow 抽出与冻结常量；config catalog 由生成器包含两行；PRD 19.2 条 140 登记；scope 负向枚举移除已实现的 workflow/create_worktree/present；真实 cdylib 装配 e2e 运行 foreground 工作流（两个 spawn 子代理、脚本返回值透传、父日志持久记录序列 run-start→agent-start/end×2→run-end、工具结果渲染 completed 信封且无子代理结算通知）。

## Scenarios

Rule: REQ-FR-WORKFLOW-1 — 服务缝词汇与校验

场景: meta 校验收集全部违规
  假设 meta 为非对象、含未知键、缺 name/description、字段类型错误与 phase 形状错误
  当 调用 validate_meta
  那么 返回 META_INVALID 且消息一次列出全部违规字段与 dsh 文案

场景: meta 语句与 provider/cap 解析
  假设 脚本分别以空白开头导出 meta、普通 `export const metadata` 与普通 return
  当 探测 meta 语句并解析 provider 与 maxTotalAgents
  那么 仅 `export const meta` 判定为语句；非法 provider/上限与超 ceiling 按逐字文案拒绝，合法值返回解析结果

场景: guest 结果校验与信封渲染
  假设 guest 返回合法 completed 结果与多种畸形结果
  当 解析并渲染结果
  那么 畸形形状按 dsh 文案拒绝；渲染包含 workflow 名称/代理数/Return value 与 UTF-16 截断后缀

Rule: REQ-FR-WORKFLOW-2 — 引擎插件

场景: 引擎启动校验与同步拒绝
  假设 分别以关闭态、非字符串脚本、非法 meta、带 meta 语句脚本、解析失败脚本、非法 provider/cap、缺父会话与非 typescript 运行时调用 start
  当 引擎处理 start
  那么 在发布任何事件/记录/作业前按逐字文案同步拒绝

场景: 引擎配置与描述
  假设 行 config 为空、kebab 全键与越界值
  当 解析配置并 describe
  那么 默认值/provider/上限正确，非法键或越界拒绝，describe 回显 provider 与 maxTotalAgents

场景: guest 回调与进度事件
  假设 guest 依次回调 begin/start-child/child-result/dispose-child/progress 并传入合法与畸形进度事件
  当 引擎处理回调
  那么 begin 返回 meta/body/limits（含 args），start-child 启动 caller 子代理并回 callId/childId，child-result 以 pending/done 轮询返回 output/stopReason/structured，progress 校验后发 workflow 事件与记录并镜像到后台 job

场景: 引擎取消与处置
  假设 运行中的 run 收到 cancel（带/不带 reason）并再次 cancel 与 dispose
  当 引擎处理取消与 dispose
  那么 首个取消原因生效并传播到 ptcRuntime、结果标 cancelled、重复 cancel/dispose 幂等、teardown 取消全部并 join 线程

场景: 后台作业结算映射
  假设 completed/cancelled/error 三种 stopReason 的 WorkflowResult
  当 引擎映射 job outcome
  那么 completed 带 agent 数 detail 与渲染 result，cancelled 为 killed，error 为 failed 且 detail 为错误消息

场景: 引擎持久记录与告警
  假设 顶层调用与嵌套调用分别发起，且 append 首次成功/后续失败
  当 引擎写 run/agent 记录
  那么 只有顶层记录 run-start/agent-start/agent-end/run-end，字段与 dsh 一致，首个失败后停写并输出固定告警

Rule: REQ-FR-WORKFLOW-3 — 工具插件

场景: 工具注册与后台配置门控
  假设 RowConfig 为默认与 enable-run-in-background=false 两形
  当 构造工具注册与 section 文本
  那么 默认参数含 script/meta/args/run_in_background、输出 schema 两臂与 result 无类型 required，关闭后台隐藏参数；section 文本由模板拼出 tool-name

场景: 工具结果映射三态
  假设 completed/cancelled/error 结果 JSON
  当 调用结果映射
  那么 completed 返回 foreground 值，cancel/error 返回逐字错误文案

场景: 工具渲染与调用呈现
  假设 前台 completed 值与后台返回值、脚本与 meta.name 参数
  当 调用 render 与 presentCall
  那么 前台输出 text 块含 completed 信封与截断，后台输出固定后台提示，presentCall 返回 generic 卡片标题与 rawInput

Rule: REQ-FR-WORKFLOW-4 — 载体与偏差

场景: ptcRuntime 服务面与解析
  假设 policy 必填字段缺失/完整与内嵌/非内嵌 launch
  当 调用 ptcRuntime parse 与解析 policy
  那么 缺 mode/root 拒绝、完整 policy 回显、内嵌跳过解析、非内嵌 Node 解析失败返回 stderr/stdout 细节

场景: 子代理 caller 交付
  假设 以 caller 模式启动一个完成子代理
  当 子代理结算并读取 activation-result 后 dispose
  那么 父会话无 subagent-settled 通知与返回指引、activation-result 先 pending 后 done 含输出与 stopReason、dispose 后结果清除

场景: jobs 外部生产者联动
  假设 通过 register-external 登记带取消端点的 job 并追加日志/进度/结算
  当 kill 该 job 或读取 job
  那么 取消经端点转发、append/progress 进入输出环、settle 产生 completed/failed/killed 结果

Rule: REQ-FR-WORKFLOW-5 — 装配与端到端

场景: schema 两行与默认 bundle
  假设 fr-schema 注册表与五入口 bundle
  当 校验两行配置并枚举默认行
  那么 键/默认值/上下界正确且默认装配包含 workflow-ptc 与 tool-workflow（位于 ptc 之后）

场景: 真实装配运行 foreground workflow
  假设 真实 fr 二进制以 headless 装配加载 workflow 两插件，mock 模型先调用 workflow 工具（脚本顺序调用两个子代理并返回二者结果）再给最终答复
  当 运行会话
  那么 退出码 0、父日志记录序列为 run-start/agent-start/agent-end/agent-start/agent-end/run-end、工具结果含 completed 信封与两子结果、父会话无 subagent-settled 源且请求数为 4

场景: workflow 装配行与 preset 掩码
  假设 standard/cordis/ptc/minimal preset 与五入口默认 bundle
  当 计算可观察工具集与插件行
  那么 standard/cordis 暴露 workflow、ptc/minimal 屏蔽，preset 行启用/禁用状态与 dsh 对齐

## Dependencies

- REQ-FR-SUBAGENT
- REQ-FR-PTC
- REQ-FR-TOOLS
- REQ-FR-PROMPT
- REQ-FR-SESSION

## Source Trace

- doc/prd.md 19.2 条 134、140
- dsh packages/workflow/workflow/src/{index,types,result}.ts 与 packages/workflow/workflow-ptc/src/{index,host,meta,realm,types}.ts 及其 guest-source 抽取物
- dsh packages/workflow/tool-workflow/src/{index,record,types}.ts 与 packages/workflow/README.md
- dsh docs/subsystems/workflow.md、docs/tool-catalog.md、docs/config-catalog.md
- fr carrier extensions: crates/fr-ptc/src/ptc_runtime.rs、crates/fr-subagent/src/manager.rs、crates/fr-shell/src/{jobs_local,service}.rs、crates/fr-wire/src/services.rs
- confidence: high（行为与协议逐项对齐；载体偏差登记 19.2 条 140）

## Open Questions

None.
