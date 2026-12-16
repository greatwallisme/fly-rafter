spec: task
name: "上下文管理与压缩"
tags: [requirements, generated-draft, compaction, context]
satisfies: [REQ-FR-COMPACTION]
---

## Intent

长会话超出模型上下文窗口。fly-rafter 需要与 dsh compaction / compaction-basic 对齐的压缩契约：summarizer 提示词逐字、剪枝、图片卸载与 spill 溢出存储，经 surface replace-op 落地。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- 压缩契约与默认后端 MUST 对齐 dsh compaction / compaction-basic；summarizer 提示词常量 COMPACTION_INSTRUCTION MUST 逐字引用 dsh summarizer.ts:32-147（9 个固定 ## 节名与合并非复制既有 <compacted-summary> 规则在内）。
- 触发数学 MUST：thresholdTokens = floor(min(contextWindow × 0.8, messageBudget − 65536))；messageBudget = contextWindow − reservedCompletionTokens；reserved = routed requestHeader maxTokens ?? adapter defaultMaxTokens ?? 0；缺上下文窗 → 警告一次后跳过；自动触发挂 agent/pre-step，仅 measured totalTokens ≥ thresholdTokens 时触发且剪枝后复查；pre-step 压缩失败警告 `step compaction failed: <msg>; continuing the turn` 后继续 turn；会话已 dispose 的迟到 pre-step（读 header/view 返回 `is not live in this store`）静默跳过，不产生失败压缩警告（`/clear` 生命周期竞态）。
- 摘要请求 MUST：消息组成为（表面节点 0 为 system/message 时的 system head）+ 影子区消息按表面序 + 会话工具（自 request header）+ 恰一条 user 消息全文为 COMPACTION_INSTRUCTION；摘要目标 = 配置 summarizationProvider/Model 对 > 最新 routed request header > agent options，全无报错 "no provider/model available for summarization: ..."；provider/model 必须成对设置；调用 maxTokens = config.maxTokens（默认 headroomTokens 65536）。
- 摘要 fail-closed MUST：finish error/aborted → LlmError；max-tokens → 错误码 'MAX_TOKENS' 文案 "summarization truncated at the token cap (incomplete checkpoint)"；image 输出拒绝 UNSUPPORTED_CONTENT；空文本 → "summarization produced no text summary content"。
- 替换消息 MUST 为 CHECKPOINT_PREAMBLE（"This is an automatically generated checkpoint condensing an earlier span..."）+ `<compacted-summary>` 包裹摘要 + 收尾标记；收缩门：框架后估算 MUST 小于影子区 tokens 否则 "summary is not smaller than the shadowed content (N estimated framed tokens >= M)"；摘要错误经 waterfall 'compaction/summary-error'（recover 默认 false）裁决，重试时重备输入。
- 保留 MUST：retainRatio 0.16 → retainTokens = floor(messageBudget × 0.16)；retainRatio ≥ thresholdRatio 拒绝装载；resolved retainTokens ≥ thresholdTokens 拒绝装载；选区永不含 node-0 的 system/message（firstIdx=1）、自尾累积至 retainTokens、边界回退到 toolPairingBalancedBefore 使 assistant tool-call/result 对不拆分、无可压缩返回 null。
- 溢出恢复 MUST：agent/request-error 码 CONTEXT_WINDOW_EXCEEDED → 剪枝 + retainTokens 0 强制压缩，成功 {kind:'retry'}；计数器在 idle 与每 assistant/message 重置；耗尽透传原错误；表面已收缩后压缩失败仍重试；自动压缩仍超限报 "compaction still above threshold after N compaction attempts (X estimated tokens >= threshold Y)"。
- 压缩 MUST 以持久括弧落地：compaction/start … compaction/summary + replace-surface user/message … compaction/end；失败 close 留可检测未配对 start；摘要结算后 MUST 全表面稳定性复查。
- 工具结果剪枝 MUST：仅触 tool/result 表面事件；度量=文本块 Unicode 码点（非文本块计 0）；total > 8192 才剪；移除段 = [4096, total−1024) 码点区间；标记仅在首个相交块插入一次，文本逐字 `\n\n[... tool result middle pruned ...]\n\n`；非文本块保序；替换结果须更小且 ≤ threshold；每次替换 append compaction/prune 影子事件 + surfaceOp replace 的 tool/result（sourceEventSeqs=[seq]）；配置校验 head+marker+tail ≤ threshold。
- spill MUST：max-inline-tokens 12500（省略=禁用）；挂 tools/post-execute 的 accepted 结果（跳过 exec.name==='read' 与纯文本 PTC 子调用）并限界 PTC dispatch 日志；定价=文本估算 + 每图模型 adapter 图像定价；超限全文落盘（图片渲染为 `[Image: <readonlyPath>; <mediaType>; <w>x<h>. Use read_image to view it.]`）；模型面替换 = 保留头 + `\n\n[...]\n\n` + 保留尾 + footer `(Omitted N bytes.[ Omitted M images.] Full formatted result stored at: <locator>. <retrievalHint>)`；预算预留最坏 notice 后头尾对半、图片不可分、surrogate 安全切片；任一步失败警告 `spill-policy: ...; keeping the inline content` 保留内联；存储布局 `<root>/session-<sha256(sessionId) 前 12hex>/<12hex 随机>-<encodedName>`、文件 0600 目录 0700、缺省 root=OS temp 下 mkdtemp `dsh-spill-XXXXXX`；启动清扫删 mtime 超清理期（默认 30 天、0 禁用）并剪空目录；激活 setup MUST 经 D31 grant `builtin-tools -> spill-store` 与 `tools -> compaction` 并向 `tools` 注册 `post-execute`/`dispatch-log` 两个端点；endpoint enter 帧镜像对齐 fr-tools 真实 wire（post-execute `call.parent` 数字 token；dispatch-log 帧 `{dispatch:{exec,subCallId,name,isError,content}}`），两臂按 `(arm, token)` 配对。
- /compact MUST：仅空闲 agent（busy → "manual compaction requires an idle agent with no waking queued work"）；选区 retainTokens 0；成功 → `Compacted N history items (~M tokens).`；无可压缩 → 'No compactable history yet.'；取消 → "Compaction cancelled."；错误码 busy/cancelled/changed/summary/commit/persistence 各有固定文案；落地前 ctx.sessions.flush 确保持久。
- 图片卸载恢复 MUST（dsh compaction-image-offload 1:1）：agent/request-error 码 IMAGE_OFFLOAD_REQUIRED 且 failure.offloadImages 已定义且未中止 → 按 failed 请求输入序扫 user/message|tool/result 表面事件，深度优先图序（含已卸载与嵌套）选最旧未卸载 occurrence，append 持久 `image/offload` 决策事件 `{targets:[{seq,imageIndexes}]}`（索引严格递增、每 seq 至多一 target），返回 {kind:'retry'}（持久表面修复：不耗重试预算、不记 retry 事件）；无可卸载或中止 → next()。compaction/summary-error waterfall：LlmError 同码同位 → 对 sourceEventSeqs 同法卸载 → recover=true；非该码/未定义/不可卸载 → next()（默认 false）。image/offload 投影 MUST fail-closed：data 单键 targets 非空数组、target 恰 {seq,imageIndexes}、索引严格递增非负安全整数、seq 为当前表面节点、源为 user/message|tool/result、无重复 seq、选中 occurrence 未卸载且存在——违者报错；合法 targets 将选中图置 offloaded:true，消息身份与节点不变；后续请求对已卸载 occurrence 发送占位文本（PRD 19.2 条 14 的 message projection 机制随本消费方补加）。

## Boundaries

### Allowed Changes
- crates/fr-compaction/**
- crates/fr-token-meter/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: summarizer 提示词逐字一致
  Test: compaction_constants_match_the_dsh_sources
  当 以脚本抽取 summarizer 提示词常量时
  那么 与 dsh summarizer.ts:32-147 逐字一致，含 9 个固定 ## 节名与合并非复制规则

Scenario: 摘要请求消息组成
  Test: summarize_request_composes_the_cacheable_prefix
  假设 压缩启动且表面节点 0 为 system/message
  当 构造摘要请求时
  那么 消息含 system head、影子区消息按表面序、会话工具与恰一条全文为指令的 user 消息

Scenario: 阈值计算与触发
  Test: pre_step_compacts_and_defers
  假设 上下文窗 200000、routed maxTokens 8192
  当 计算 thresholdTokens 时
  那么 取 floor(min(200000×0.8, (200000−8192)−65536)) 且 measured totalTokens 达阈值即在 pre-step 触发

Scenario: 缺上下文窗跳过
  Test: missing_capacity_warns_once_and_defers
  假设 adapter 未声明上下文窗
  当 解析目标压力时
  那么 警告一次后跳过该 provider/model，不报错中断

Scenario: 剪枝后复查
  Test: prune_progress_below_threshold_skips_compaction
  假设 触发时先执行工具结果剪枝
  当 剪枝结算后
  那么 复查 totalTokens，已低于阈值则不再压缩

Scenario: 目标三级回退
  Test: target_resolution_walks_the_three_sources
  假设 依次配置摘要对、缺省摘要对两种部署
  当 选摘要目标时
  那么 配置对优先于最新 routed header 再优先于 agent options，缺配对拒绝装载，全无报 no provider/model available for summarization

Scenario: max-tokens 截断拒绝
  Test: maps_finish_faces_to_fail_closed_errors
  假设 摘要流以 max-tokens 结束
  当 结算时
  那么 错误码 MAX_TOKENS 文案 summarization truncated at the token cap (incomplete checkpoint)

Scenario: 空文本拒绝
  Test: empty_summary_fails_closed
  假设 摘要流成功但零文本
  当 结算时
  那么 报 summarization produced no text summary content

Scenario: 替换消息形状
  Test: frames_the_checkpoint_with_the_extracted_brackets
  假设 摘要文本就绪
  当 构造替换 user 消息时
  那么 为 CHECKPOINT_PREAMBLE 加 <compacted-summary> 包裹与收尾标记

Scenario: 收缩门拒绝
  Test: shrink_gate_rejection_closes_the_bracket_with_the_error
  假设 框架后估算不小于影子区 tokens
  当 结算替换时
  那么 拒绝并报 summary is not smaller than the shadowed content (N estimated framed tokens >= M)

Scenario: summary-error waterfall 默认不恢复
  Test: summary_error_payload_pins_and_identity_means_no_recovery
  假设 摘要调用失败
  当 compaction/summary-error waterfall 裁决时
  那么 recover 默认 false；重试时重备输入

Scenario: 保留边界与配平回退
  Test: selection_falls_back_to_the_balanced_pair_boundary
  假设 尾部累积越过 retainTokens 且下一节点是半个 tool 对
  当 选区结算时
  那么 边界回退到配平位置使 assistant tool-call/result 对不拆分，且永不含 node-0

Scenario: 非法保留配置拒绝装载
  Test: pressure_invariants_reject_at_spec_time
  假设 retainRatio ≥ thresholdRatio 或 resolved retainTokens ≥ thresholdTokens
  当 插件装载时
  那么 拒绝并报明确错误

Scenario: 上下文超限恢复重试
  Test: bookkeeping_resets_the_overflow_sequence
  假设 请求失败码 CONTEXT_WINDOW_EXCEEDED
  当 恢复结算时
  那么 剪枝并以 retainTokens 0 强制压缩，成功返回 retry 且计数器随后续 assistant/message 重置

Scenario: 恢复耗尽透传
  Test: request_error_recovery_rules_retry_then_budget_exhausts
  假设 恢复重试次数耗尽仍失败
  当 结算时
  那么 透传原始请求错误

Scenario: 括弧事件序列
  Test: commits_the_full_bracket_and_collapses_the_surface
  假设 一次压缩成功
  当 检查日志时
  那么 含 compaction/start 与 compaction/summary、replace-surface 与 compaction/end 的完整序列，失败 close 留可检测未配对 start

Scenario: 全表面稳定性复查
  Test: manual_path_classifies_surface_changes_as_changed
  假设 摘要结算时表面已被并发修改
  当 复查时
  那么 检出变化并按稳定性规则处理（放弃或重试）

Scenario: 剪枝度量与标记
  Test: default_config_prunes_the_documented_span
  假设 某工具结果含 10000 码点文本与非文本块
  当 剪枝结算时
  那么 仅按文本码点计总量，超 8192 才剪，移除 [4096, total−1024) 段，标记一次逐字 \n\n[... tool result middle pruned ...]\n\n，非文本块保序

Scenario: 剪枝落盘形态
  Test: overflow_prune_lands_shadow_priced_replacements
  假设 一次剪枝生效
  当 检查日志时
  那么 append compaction/prune 影子事件与 surfaceOp replace 的 tool/result 且 sourceEventSeqs 恰含原 seq

Scenario: spill 替换形状与 footer
  Test: spill_post_execute_bounds_the_accepted_result
  假设 某工具结果估算超 12500 tokens
  当 spill 结算时
  那么 全文落盘、内联替换为头加 [...] 加尾加逐字 footer (Omitted N bytes.[ Omitted M images.] Full formatted result stored at: <locator>. <retrievalHint>)，read 工具与纯文本 PTC 子调用豁免

Scenario: spill 存储与清扫
  Test: expired_files_delete_and_empty_dirs_prune
  假设 多会话产生 spill 文件且存在超 30 天旧文件
  当 启动清扫运行时
  那么 删除超期文件并剪空目录，路径为 session-<sha256 前 12hex> 布局、文件 0600 目录 0700

Scenario: spill 失败保留内联
  Test: spill_refusal_keeps_the_inline_content
  假设 spill 落盘或替换任一步失败
  当 结算时
  那么 警告 spill-policy: ...; keeping the inline content 并保留内联原文

Scenario: spill 两臂并发会话按臂配对
  Test: spill_arms_pair_their_own_conversations_on_a_shared_token
  假设 post-execute 与 dispatch-log 两臂各有一个 enter 腿在飞且持有相同 continue token（fr-tools 为每个注册端点独立编号，两个计数都从 1 起）
  当 两臂的 exit 腿分别到达时
  那么 各臂取回自己 enter 腿的会话事实，落盘工件分别归属各自 agent 的 session 目录，任一侧都不报 no enter leg

Scenario: 溢出卸载恢复重试
  Test: request_error_offload_arm_rules_retry
  假设 provider 以 IMAGE_OFFLOAD_REQUIRED 拒绝且 failure.offloadImages 为 2
  当 request-error 恢复结算时
  那么 记录 image/offload 决策选中保留面最旧的 2 个未卸载输入图并返回 retry，不耗重试预算不记 retry 事件；无可卸载则透传 next()

Scenario: 摘要失败卸载恢复臂
  Test: overflow_offload_recovery_completes_with_marks
  假设 摘要调用失败码为 IMAGE_OFFLOAD_REQUIRED
  当 compaction/summary-error waterfall 裁决时
  那么 影子区按序卸载最旧未卸载输入图返回 recover=true；非该码默认 false

Scenario: 卸载投影 fail-closed
  Test: offload_decision_projects_selected_marks
  假设 image/offload 事件 targets 含重复 seq 或越界索引或重复卸载
  当 投影重放时
  那么 报错拒绝；合法 targets 将选中图置 offloaded:true 且消息身份与节点不变

Scenario: /compact 空闲限定与文案
  Test: manual_compaction_lands_the_full_face
  假设 agent 忙碌时执行 /compact
  当 结算时
  那么 报 manual compaction requires an idle agent with no waking queued work；空闲成功时回 Compacted N history items (~M tokens).，无历史回 No compactable history yet.

Scenario: 会话销毁回收每会话溢出行
  Test: session_disposed_reclaims_the_overflow_rows
  假设 某会话发生过一次上下文溢出恢复（计数器与溢出标记各落一行）
  当 该会话收到 session/disposed 时
  那么 两行都被删除；同名会话再次溢出时按首次溢出裁决重试而不是读到陈旧预算

Scenario: 手动压缩的维护窗口关闭义务是结构属性
  Test: the_window_guard_closes_on_close_and_on_drop
  假设 手动压缩已开启维护窗口（BEGIN 成功返回 token）
  当 事务正常结束或守卫被丢弃（未来的提前返回或 unwind 路径）时
  那么 显式 close 与 Drop 两条腿都会向循环面发 END 结束该窗口，随后同会话的 BEGIN 重新被接纳；关闭义务不依赖调用点的线性顺序（dsh runMaintenance 的 finally 语义）

Scenario: spill D31 授权与 tools 端点注册
  Test: spill_endpoints_register_into_the_tools_face
  假设 fr-compaction 以配置的 max-inline-tokens 激活且 tools/builtin-tools 已提交
  当 setup 完成 spill 接线时
  那么 发出 builtin-tools -> spill-store 与 tools -> compaction 两条 D31 grant，并向 tools 注册 post-execute 与 dispatch-log 两个端点（禁用 cap 时仍授权 spill-store 但注册 no-op）

Scenario: 已销毁会话的迟到 pre-step 静默跳过
  Test: pre_step_skips_a_disposed_session_quietly
  假设 旧会话已从 session-persistence dispose
  当 agent/pre-step 仍以该 sessionId 触发 compaction 监听器时
  那么 监听器照常 defer 且不调用 summarizer、不记失败压缩警告（is not live in this store 视为正常跳过）

## Questions

- Source trace: doc/prd.md#12: 契约与默认后端对齐 compaction/compaction-basic；summarizer.ts:33 逐字；剪枝参数；图片卸载；spill max-inline-tokens 12500；/compact 触发, confidence: high
- Replace pending test selectors with real test names before lifecycle verification.
