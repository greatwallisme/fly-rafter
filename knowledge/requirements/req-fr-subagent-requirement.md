---
kind: requirement
id: REQ-FR-SUBAGENT
title: "子代理系统"
status: accepted
liveness: auto
tags: [subagent, agents]
---

## Problem

复杂任务需要委派子代理。fly-rafter 提供进程内 spawn/fork 与 ACP 委派桥；明确不做 claude-code / codex 委派桥（用户裁决）。

## Requirements

- [REQ-FR-SUBAGENT-1] 进程内 spawn MUST：child id = randomUUID 会话 id（external = provider 铸造、跨父跨 provider 唯一）；重复 id → `subagent "X" already exists` 码 DUPLICATE_CHILD；subagent 工具即时返回 `{kind:'activation', subagentId}` 渲染 `started subagent <id>`；父 durable log 收 subagent/catalog 分块清单记录（childId/label/mode）；生命周期边为事件 subagent/start（{runId,provider,id,local}）与 subagent/end（+stopReason,lastAssistantMessage?）作用于委派父；spawn 不共享任何对话上下文（inheritsParentContext:false、agentPreset 能力 true）。
- [REQ-FR-SUBAGENT-2] 结果送达 MUST：manager 清理后以 user 消息投递（父空闲 queue、运行中 steer）；文案族逐字 `Background subagent <id> finished and will do no further work unless you send it more.` / `…finished. It cannot receive follow-up messages.` / `…was stopped before it finished.` / `…ran out of room…` / `…declined the task.` / `…failed before it finished.`，后接 `Its closing message:`（无则 `It left no closing message.`）与可选 `Structured result: <json>`；source {kind:'subagent-settled',form:'notice',summary,senderSessionId}；stop reasons completed/aborted/error/max-tokens/refusal；可续 provider 的子初始 prompt 追加返回指引（父 id 与 send_message 指令）。
- [REQ-FR-SUBAGENT-3] fork MUST：种子 = 父日志最后一个 turn/end 为止的均衡完成 turn 前缀（in-flight turn 排除、无完成 turn 则空），创建时一次捕获为子自有持久 transcript；子继承 preset 组合与委托策略；cwd 默认父生效目录；fork agentPreset:false、inheritsParentContext:true。
- [REQ-FR-SUBAGENT-4] interrupt_agent MUST：同步输出 `interrupt requested for agent <id>` 与 {accepted:true}，不等待；取消信号下目标可继续运行至观察点；未领取 inbox、Activation 与已发布后代保留；external 目标永久停止；local 目标 cancel({kind:'user'|'parent'},{keepInbox:true})；目标不存在为 accepted no-op；UNAUTHORIZED 判四情形：非活跃祖先、self-interrupt、他父子代、非活跃后代。
- [REQ-FR-SUBAGENT-5] send_message MUST：运行中目标下 step 准入（steer）、空闲目标开新 turn（queue/followup）；渲染 `message delivered to agent <id>` 返回 {messageId}（送达确认非答案）；child→parent 投递包裹 `Agent <id> sent a message: …` source {kind:'agent-message',form:'relay',senderSessionId}；缺席 direct child 从持久层冷续；非驻留 child 向父发送拒绝 `…cannot send to parent…` UNAUTHORIZED；external child → NOT_CONTINUABLE。
- [REQ-FR-SUBAGENT-6] list_agents MUST：scope children（默认，直接子代自持久 catalog、不加载 Agent）| descendants（递归前序、行含 parent 与 depth）；one-shot 与 external 子代不列出；诊断行 {kind:'diagnostic',reason:'corrupt'|'unsupported'|'unavailable'}；status running/inactive 自活跃注册表；空渲染 `(no subagents)`；行格式 `<id> [<status>] parent=<p> depth=<d> — <label>`。
- [REQ-FR-SUBAGENT-7] 容量与深度 MUST：per-root ActivationPool 经不间断可续父链全后代共享；超限 → `subagent limit reached (active child limit: N); wait for an existing child to finish or complete this work with the current agents`；子深度 = 父 + 1、持久头为单调下界（resume 不归零）；超帽 → `subagent depth D exceeds maxDepth M`；数字 maxDepth 需 provider depthLimit 能力否则装载失败 `provider "X" cannot enforce maxDepth (no depthLimit capability) — set maxDepth: 'provider-managed'…`；到帽 agent 获模型上下文 `Delegation depth for \`subagent\`: current D, maximum M, remaining levels 0. Do not call…`。
- [REQ-FR-SUBAGENT-8] preset 门控 MUST：请求 agentPreset 需能力且 !inheritsParentContext，否则 UNSUPPORTED_CAPABILITY "does not support independent agent preset selection"；缺 agent-presets 服务 → PRESET_UNAVAILABLE；新建 append agent-preset/selected 与 subagent/descriptor 事件；省略继承父 preset；独立选 preset 的子冷续需 preset 投影否则 NOT_RESUMABLE。
- [REQ-FR-SUBAGENT-9] 委托策略 MUST：子审批钉 'never'；父沙箱 override 与 Auto/Full-access preset 以 source:'delegation' 事件捕获；子获固定上下文 "You are a delegated subagent: your permission scope was fixed…"。
- [REQ-FR-SUBAGENT-10] subagent-acp 委派桥 MUST 把任务委派给外部 ACP agent（permission 默认 reject；`disposeEofGraceMs`/`disposeGraceMs` 配置；spawn 环境在清洗后的父环境上合并显式 env），与 fr-acp 共享 ACP 客户端代码（fr-wire 的 acp 协议模块）；外部子进程只收集 `agent_message_chunk` 文本作为最终输出；stopReason 映射 end_turn→completed、max_tokens→max-tokens、refusal→refusal、cancelled→aborted、max_turn_requests 与未知→error；MUST NOT 实现 claude-code / codex 委派桥。
- [REQ-FR-SUBAGENT-11] 外部 provider 线上面 MUST：subagents 服务接受外部 provider 注册（name、capabilities、inheritsParentContext、service 端点）；启动前按能力门控拒绝不支持的 agentOptions/agentPreset/outputSchema/数字 maxDepth；外部运行结果可轮询结算、stop 只中止该子；external 子代不列 catalog、send_message 报 NOT_CONTINUABLE、interrupt 永久停止；dispose 排干 external 子代；诊断只含 provider 级固定安全事实（不含工具标题/选项文本）。

## Scenarios

Rule: REQ-FR-SUBAGENT-1 — spawn 生命周期

场景: spawn 子会话 realm 隔离
  假设 主会话 spawn 一个子代理
  当 子代理运行时
  那么 子 agent 与子会话置于子 realm，工具即时返回 started subagent <id> 形态的 activation，子会话不进入模型主历史

场景: catalog 与生命周期事件
  假设 子代理自创建到结束
  当 检查父日志与事件时
  那么 父日志包含 subagent/catalog 分块清单，subagent/start 与 subagent/end 事件载荷含 runId/provider/id/local 与 stopReason

场景: 重复 id 拒绝
  假设 请求的 child id 已存在
  当 创建时
  那么 返回错误 subagent "X" already exists 码 DUPLICATE_CHILD

Rule: REQ-FR-SUBAGENT-2 — 结果送达

场景: 完成通知文案族
  假设 子代理分别以 completed、refusal、failed 结束且带收尾消息
  当 送达父会话时
  那么 对应逐字文案族出现并接 Its closing message: 与内容，source 为 subagent-settled notice

场景: 无收尾消息与结构化结果
  假设 子代理未留消息但产出结构化结果
  当 送达时
  那么 出现 It left no closing message. 与 Structured result: <json>

场景: 送达时机
  假设 父会话分别处于运行中与空闲
  当 子代理结束送达时
  那么 运行中走 steer 队列、空闲走 queue 开新轮并输出新 turn/start

Rule: REQ-FR-SUBAGENT-3 — fork 语义

场景: fork 前缀派生
  假设 主会话含三个完成 turn 与一个进行中 turn 时调用 subagent_fork
  当 子会话创建时
  那么 输出种子为最后 turn/end 为止的均衡前缀、in-flight 排除、delegationDepth 递增，子以后续冷续重放该 transcript 而非重新 fork

场景: fork 无完成 turn
  假设 父日志无任何完成 turn
  当 fork 时
  那么 种子为空且子会话照常创建

Rule: REQ-FR-SUBAGENT-4 — interrupt_agent

场景: 中止请求不等待
  假设 子代理运行中
  当 调用 interrupt_agent 时
  那么 立即返回 interrupt requested for agent <id> 与 accepted:true；目标可运行至观察点，未领取 inbox 与已发布后代保留

场景: 非法目标四情形
  假设 分别对不存在目标、自身、他父子代、非活跃后代调用
  当 结算时
  那么 不存在为 accepted no-op，其余三类返回 UNAUTHORIZED 错误

Rule: REQ-FR-SUBAGENT-5 — send_message

场景: 送达确认非答案
  假设 子代理运行中收到 send_message
  当 结算时
  那么 渲染 message delivered to agent <id> 并返回 messageId，消息于该子下 step 准入

场景: child 到 parent 中继
  假设 子代理向父发消息
  当 投递时
  那么 输出以 Agent <id> sent a message: … 包裹且 source 为 agent-message relay

场景: external 与缺席目标
  假设 对 external child 发消息、缺席 direct child 发消息
  当 结算时
  那么 external 返回 NOT_CONTINUABLE 错误，缺席者自持久层冷续后送达

Rule: REQ-FR-SUBAGENT-6 — list_agents

场景: 清单行格式与空态
  假设 存在直接子代与孙代、另有 one-shot 子代
  当 分别以 children 与 descendants scope 列举时
  那么 列表输出 children 仅直接子代，descendants 前序含 parent 与 depth；one-shot 不列；空时渲染 (no subagents)

场景: 诊断行与状态
  假设 catalog 存在损坏记录且部分子代活跃
  当 列举时
  那么 产出 diagnostic 行（corrupt/unsupported/unavailable）且活跃行 status 为 running

Rule: REQ-FR-SUBAGENT-7 — 容量与深度

场景: 激活池超限
  假设 活跃子代达 maxActiveSubagents 上限后再次 spawn
  当 结算时
  那么 返回错误文案 subagent limit reached (active child limit: N) 且建议等待或收敛

场景: 深度超帽
  假设 委派深度达 maxDepth 后继续委派
  当 结算时
  那么 返回错误 subagent depth D exceeds maxDepth M；到帽 agent 收到逐字 Delegation depth 上下文

场景: maxDepth 能力门控
  假设 provider 无 depthLimit 能力而配置数字 maxDepth
  当 装载时
  那么 失败并返回错误 cannot enforce maxDepth (no depthLimit capability) 指引 provider-managed

Rule: REQ-FR-SUBAGENT-8 — preset 门控

场景: 独立 preset 能力校验
  假设 fork（inheritsParentContext）请求自定义 agentPreset
  当 结算时
  那么 返回 UNSUPPORTED_CAPABILITY does not support independent agent preset selection；spawn 路径合法放行并在日志中 append agent-preset/selected 与 subagent/descriptor

场景: 冷续投影要求
  假设 独立选 preset 的子代理进程消失后冷续
  当 恢复时
  那么 preset 投影存在则恢复，缺失返回 NOT_RESUMABLE 错误

Rule: REQ-FR-SUBAGENT-9 — 委托策略

场景: 子审批与沙箱委托
  假设 父会话携带沙箱 override 与 Full-access preset 委派子代理
  当 子会话组装时
  那么 子审批策略钉 never、委托事实以 delegation 来源事件留存于文件、子获固定委派上下文文案并输出

Rule: REQ-FR-SUBAGENT-10 — ACP 桥与排除

场景: ACP 桥端到端委派
  假设 外部 ACP agent 进程可用
  当 通过 subagent-acp 委派任务时
  那么 任务结算结果回流主会话且权限请求默认返回 reject

场景: 委派桥清单仅含 ACP
  当 列举全部委派桥时
  那么 输出仅存在 subagent-acp，无 claude-code 与 codex 桥

场景: 桥的 stopReason 与诊断映射
  假设 外部 ACP agent 分别以 end_turn、max_tokens、refusal、cancelled、max_turn_requests 结束
  当 子代理结果结算时
  那么 依次映射 completed、max-tokens、refusal、aborted、error；max_turn_requests 与未知不得记为 completed，诊断只含固定安全事实

场景: 桥的权限策略
  假设 permission 配置为 reject 或 allow，外部 agent 请求权限
  当 应答时
  那么 reject 模式返回 cancelled（denied），allow 模式选择首个 allow_once 或 allow_always 选项

Rule: REQ-FR-SUBAGENT-11 — 外部 provider 线上面

场景: 外部 provider 注册与能力门控
  假设 注册 acp provider（四项能力 false、inheritsParentContext false）
  当 请求携带 agentOptions、agentPreset、outputSchema 或数字 maxDepth 时
  那么 返回 UNSUPPORTED_CAPABILITY 拒绝，provider-managed 深度放行

场景: 外部运行结算与停止
  假设 两个外部子任务分别运行中与已结算
  当 轮询结果并 stop 运行中的子时
  那么 结算返回 output/stopReason/diagnostic，stop 只中止该子且不触碰其他子代

场景: external 子代语义
  假设 对外部子代发送消息、列举、interrupt
  当 结算时
  那么 send_message 返回 NOT_CONTINUABLE 错误、list 不列出、interrupt 永久停止

## Dependencies

- REQ-FR-SESSION
- REQ-FR-AGENT-LOOP
- REQ-FR-ACP

## Source Trace

- doc/prd.md#15: 进程内 spawn/fork、配套工具、ACP 委派桥、不做 claude-code/codex
- doc/prd.md#18.3: ACP 方法面与委派桥共享客户端代码（fr-subagent-acp 行）
- confidence: high
- dsh `packages/subagent/subagent-acp/src/{index,run}.ts`：外部 provider 能力矩阵、stopReason 映射、permission 策略、dispose 阶梯（REQ-FR-SUBAGENT-10）
- dsh `packages/subagent/subagent/src`：registerProvider 外部槽（REQ-FR-SUBAGENT-11）

## Open Questions

None.
