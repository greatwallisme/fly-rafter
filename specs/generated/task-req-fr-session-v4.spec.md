spec: task
name: "会话系统（v4）"
tags: [requirements, generated-draft, session, persistence]
satisfies: [REQ-FR-SESSION]
---

## Intent

dsh 的“协议即会话日志”原则要求：模型可见即已记录，每次 LLM 请求必须能从会话日志确定性重建。fly-rafter 需要完整的 v4 会话格式：追加式 JSONL+zstd、surface/replace-op、deriveMessages、fork、abort 补偿，字段与 dsh 逐字一致。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- fr-session MUST 实现全部 durable SessionEvent 类型与字段，与 dsh `packages/core/session/src/types.ts` 判别联合逐字一致；公共字段 type/seq/time/data/ignorable?/surfaceOp?/sourceEventSeqs?；request/header 携带 EpochHeader（config + tools + adapterDefaults，reason: initial/resume/change/series，startsSeries?: true）；turn/end reason MUST 为七变体：completed / aborted{reason: user|parent|hook{reason}|disposed} / error{LlmFailure} / max-tokens / blocked / interrupted（crash 孤儿 turn 由 resume 追加关闭，loop 永不 live 发出）/ forked（仅 fork seed 携带）（2026-10-23 勘误 E1）；user/message 的 data MUST 为 UserMessage 直载（无 {turn,step,message} 包裹，其余四类 surface 事件均 {turn,step,…} 包裹，勘误 E2）。
- fr-session MUST 只实现会话格式 v4；文件为 `session.v4.jsonl`（可选 zstd 压缩 `session.v4.jsonl.zstd`）；世代命名，永不改名或删除已发布文件；读到非 v4 文件 MUST 报明确错误；写路径 = 编码 → 校验 → 独占发布后继文件。
- fr-session MUST 支持 surface 与 replace-op：压缩经 `{op:'replace', startSeq, endSeq}` 重写表面，新内容引用 sourceEventSeqs，旧内容永久留存于日志。
- fr-session MUST 实现 deriveMessages：每次请求前从日志按 request/header 世代 + 表面 + 工具增删 developer/message 重建消息数组并冻结；`tool/ptc-dispatch*` 一律忽略；同输入两次重建 MUST 逐字节一致。
- fr-session MUST 实现 session/fork：以 sourceEventSeqs 前缀派生新会话；fork 会话与子代理会话 MUST NOT 被 `--session-id`/`session/resume` 采纳。
- abort 时 MUST 为未派发的工具调用补合成错误 `tool/result`，保证重放合法。
- 重建时遇到未知必需事件 MUST 拒绝重建（ignorable: true 语义照搬 dsh）。
- SessionHeader 逻辑头 MUST 为 version/id/createdAt/cwd?/parentSession?/isSeeded/origin/delegationDepth?/agentPreset?（cwd、parentSession、origin、delegationDepth、agentPreset 可选；delegationDepth 缺省即 0；origin 值只允许 'subagent'）；磁盘头 MUST 恰含六必需键 type/version/id/createdAt/isSeeded/delegationDepth；MUST NOT 定义或接受 seedLength 字段（dsh session/src/types.ts:95-131、session-persistence-jsonl/src/format.ts:84-96）。
- 消息角色 System/Developer/User/Assistant/ToolResult MUST 均带 MessageSource 判别；ContentBlock MUST 为全集：text、reasoning、image、file、tool-call、tool-addition、tool-removal。
- system prompt MUST 以 system/message 节点流存在于表面，支持 in-history 增量追加与 first-node 归一化两条路由；空渲染 MUST 清空活跃尾部 system 节点且 head 节点以 replace 落为空文本节点（head 亦占节点，dsh agent-loop/src/runtime-context.ts:104-110）。
- 编码与发布不变量 MUST：种子信封仅六键、seq 从 0 连续；首发 wx 0600 fsync 后 link+unlink 独占发布（禁 rename）并逐级目录 fsync；append 失败 truncate 回滚；zstd 撕裂尾恢复完整记录；文件名世代与头 version 不一致报错（dsh session-persistence-jsonl/src/index.ts:1282-1461）。
- surface 约束 MUST：仅 system/developer/user/assistant message 与 tool/result 五类入表面；replace 区间为表面节点双闭区间且必须早于当前 seq；sourceEventSeqs 非空、无重复、全部更小、必须覆盖全部被遮蔽节点、assistant 禁带；tool/result 替换只许改 content；node-0 只许 system/message 单节点重写（dsh surface.ts:50-56,290-507）。
- abort 两级补偿 MUST：调度器跳过 = ABORTED_BEFORE_DISPATCH（AbortError）；步级恢复 = TOOL_NOT_STARTED / TOOL_OUTCOME_UNKNOWN（精确文案）；恢复 seq 从 last.seq+1 连续、time 复用最后真实事件（dsh repair.ts:15-197、tool-calls.ts:250-260）。
- sourceEventSeqs 落盘 MUST 为折叠编码（连续 run 长度 3 以上折叠为 [start,end]），解码校验严格递增（dsh seq-ranges.ts:18-67）。
- deriveMessages 投影 MUST：contentGeneration 变化时从该节点起整表重建，纯尾增长走增量投影；空 assistant（无内容块仅承载 max-tokens usage）MUST 投影为 null（dsh session/src/index.ts:984-1005、agent-loop/src/agent.ts:686-694）。
- request/header canonical MUST：canonicalHeader 的 tools 为空时整体省略；tool schema 以 JSON.stringify 形态做顺序敏感比较；工具增删仅当 baseline 存在且名字集合有差才追加 developer/message，headerSeq 仅 additions>0 时携带（dsh agent-loop/src/agent.ts:635-665、request-header.ts:21-52）。
- 继承切点 MUST 为最后一个 tagged session/end-seed 所在 seq：isSeeded 头必须携带继承事件数（cut），非 isSeeded 头 cut 必须为 0（dsh session-persistence-jsonl/src/format.ts:117-127）。
- 事件词表 MUST 以激活期声明聚合（2026-10-23 Q34A）：fr-session 内核类型静态 + 各插件激活期声明其拥有的持久事件类型名，fr-session 聚合为读路径已知集（语义同 dsh KNOWN_SESSION_EVENT_TYPES，known-event-types.ts:22-85）；重复声明同类型 MUST 报装配错误（fail-closed）；重激活幂等通道（2026-11-08 裁决：METHOD_DECLARE_EVENT_TYPES_ENSURE=1005，已知名跳过/新名严格准入，fiber_realm 父子激活共享进程级词表时不产生失败 require）；descriptor 自由 JSON 扩展键 MUST NOT 作为声明通道（dougong 宿主 trait 不回透 descriptor）。
- plugin 记录通道 MUST（2026-10-23 Q33A）：fr-session 提供 append-record 服务入口——ignorable:true 强制、类型名 `plugin:` 小写段语法校验（语法同 dsh types.ts:525）、data 丢失无损 JSON 校验；读回 API 等价 dsh pluginRecordOf；M1 无调用方，调用方约束入合约 Boundaries。
- tools 投影 MUST（2026-10-23 Q36A 补遗，dsh tool-history.ts）：request/header 进 headers 表，reason==='series' 或 startsSeries 或同名工具定义变更（JSON.stringify 比较）即重置基线；developer/message 的 tool-addition 经 headerSeq 解析定义追加进 updates；快照 = {tools: 基线, updates: [{messageId, additions}]}；active≠available 时 legacy 回退 updates: []。
- 写侧坐标正数 MUST（2026-10-24 裁决 B 案，19.2 条 17）：system/message 与 developer/message 的写侧 admission 对 turn 或 step 为 0 即拒（文案 `session event <type> turn must be positive` / `session event <type> step must be positive` 四条），镜像存储侧 positivity 门（dsh assertV4SystemMessageFields / assertV4DeveloperData developer 分支的读侧族）；turn/step 编号自 1 起；turn 链单调性不入写侧（读侧专属不变量）。
- 写侧 system/message 保护头 MUST（2026-10-24 裁决 B 案，19.2 条 18）：surface 非空且保护头缺席时的 system/message 写入即拒，文案与存储侧逐字一致（`system/message requires a protected first surface head`）；空 surface 首插 system/message 建立保护头，单节点 system/message 重写转移保护头——写侧折叠状态与读侧 fold_surface 语义逐点一致，seed 重放同受检。
- headerEquals 归属与 18f 归属核对 MUST（2026-11-06 18f Q1A 兑现）：dsh `headerEquals`（core/session/src/request-header.ts:43-52，dsh-session 导出）在 fr 的归位=fr-session（与 canonical_header 同模块）；fr-token-meter 本地副本删除、改用 fr-session 实现（其唯一内部消费点 meter 锚跟踪不变）；fr-agent-loop 的 request/header change 判定与 toolsChanged 两处比较切换为 headerEquals 语义（tool schema JSON.stringify 键序敏感）。session 批 15 枚（approval 9+杂 6）+header_reason+两级补偿码的归属核对结论：approval/asked+decided 触发面=fr-approval（字段与 dsh types.ts 逐字）、approval/policy 触发面=fr-approval set_policy 与 fr-permission-presets DirectApproval、三事件表面归属与回环=fr-session 层（ignorable unknown 记录）、in-history/first-node/空渲染三路由投影面=fr-agent-loop runtime_context 纯核、工具增删 developer 门控面=fr-agent-loop driver、tool schema 顺序敏感面=headerEquals（fr-session）。Allowed += crates/fr-approval/**、crates/fr-permission-presets/**、crates/fr-agent-loop/**、crates/fr-token-meter/**（各仅测试与上述归属核对所指实现面）。
- 投影缓存 MUST（2026-11-09 用户裁「新开功能切片」，dsh session-projection-cache 1:1）：fr-session 投影注册表按 (sessionId, key) 持有单元状态与 observedSeq；fr-session-projection-cache 插件在 storage-domain 的 `session_projcache` 域（v7、表 `sessions`、per-record 布局）持久化每会话 checkpoint `{identity, rows: {key: {ver, seq, val}}}`；三个 mandatory 写点 = `session/created`、`turn/end`、`session/disposed`，其余事件按 `write-every-events`/`write-interval-ms`（默认 bundle 200/5000，kebab 键）节流；写失败 fail-soft（警告后自愈，不损事件路径）；读路径按身份（formatVersion/createdAt/cwd/isSeeded/inheritedEventCount）与 ver 匹配接受记录，不匹配即丢并回落全量冷读；coldSnapshot 从 checkpoint 水位补尾事件并回写；hydratePrepared 播种并在 malformed 时回退全量；cachedSnapshot/cachedPredecessorTitle 提供零 I/O listing 视图；缓存永不作为权威，不得产生错误值。
- 会话标题生成面 MUST（2026-11-10 用户裁「session-title,session-title-llm 要实现」+批 2 定稿，dsh packages/session/{session-title,session-title-llm,session-title-first-prompt-llm} 1:1）：三 crate 布局=fr-session-title（服务插件，provide `session-title` 缝：get/rename/refresh/register 四法 seam 级全量、单槽 provider 注册、title/titleInput 两投影注册、session/event 监听与并发账 revision/pending/active、teardown drain）+ fr-session-title-llm（纯库：辅助标题 LLM 执行策略——route 解析（显式对→logged route→报错）、字节上限在 log/dispatch 之前抛、先 append `session/title-llm-request` 后流式、purpose=session-title、deadline 组合、迟到成功拒绝、finish 分类）+ fr-session-title-first-prompt-llm（provider 插件：automatic=first-prompt，五行系统提示逐字（脚本抽取）、target-words/target-cjk-characters 与五共享键全必填、EMPHASIS_WRAPPER 解析、只收 finish=stop、reasoning effort 取 efforts[0] 地板）；事件两 kind `session/title`+`session/title-llm-request` 经词表 declare 激活（v4 校验器已预留，fr-session 零改动）；config 三键 fallback-max-words/fallback-max-bytes/max-title-bytes 全必填+跨字段 fallback-max-bytes≤max-title-bytes 激活期再校验；装配=base/headless/tui 双行启用（session-title 5/40/80 + session-title-llm 挂 first-prompt provider 5/10/4096/4096/60000 含 dsh 注释行），sdk/acp 双行 disabled:true（dsh sdk-app/acp-app 同型）；触发=path 1 单路（合格用户消息→pending 调度+异步保底 fallback；provider 启动=request/header 晚于消息且 route 匹配；fork 不触发；user 钉住）；dsh onMainRequest（llm/stream 全局前置观测）不移植（其唯一实载面=all-prompts 中途修订，fr all-prompts 延后同 dsh 实验态口径）；服务四法不新增入口 rename wire 面（fr 无 session-controller/gateway，web M5 延后）；golden 对拍升级含标题行（22e fixture 重生成）。
- 持久化读取面的分页与兼容 MUST（2026-12-16 缺陷修复）：`SESSION_READ`（method 9）维持可选 `from`/`to`/`includeEvents`/`includeSurface`/`types`/`dataFields` 与 `total`；`PERSISTED_COLD_READ`（method 1003）additive 支持 `{id, from?, to?, includeEvents?}`，回复仍为均衡日志（含 interrupted-turn closers）`{log:{header, inheritedEventCount, events}}`，任一显式分页/投影参数出现时附 `total`；无这些字段的旧 `{id}` 请求回复逐字节不变（不附 total）。`from`/`to` 为半开事件下标，`from<=to<=total` 违者 `persisted cold read range {from}..{to} is outside the log (0..{total})`；`includeEvents:false` 为只读 metadata probe；分页切片拼接与全量均衡日志逐事件一致。客户端共享分页 helper 先探 total，按 128 条分页，单页触发 16MiB ABI ceiling 时按实际跨度减半重试，保证长会话读取不触碰单回复上限。（2026-12-24 内存修复补遗）`PERSISTED_COLD_READ` 另接受可选 `types`（与 `SESSION_READ` 同名过滤）：`events` 仅含匹配类型，`from`/`to`/`total` 仍以原始均衡日志计；带 `types` 的冷读为一次性投影，未命中解码缓存时不写入，已有未变缓存条目仍复用。冷读解码缓存以 16 条 + 32MiB 估算堆字节（解压 JSONL 字节 ×3，单条超预算不缓存）为上限并 LRU 驱逐；TUI 启动 prompt-history 导入只经 filtered 读请求 `user/message` + `working-directory/change`，按事件 seq 识别 inherited 前缀；filtered 读同样先探 total 后按 128 条分页并在 16MiB ceiling 时减半重试（旧 peer 忽略 `types` 时按原始页收齐后客户端过滤，legacy 无 total 回复的 `total` 仍报原始均衡日志长度）。
- storage-domain 重开 global 回植 MUST（2026-11-30 用户实测 web 启动报障根修，dsh storage-domain facility 1:1）：`Domain::open` 从 facility 拿到的已加载 global 必须回植内存态（dsh `index.ts` 的 `globalValue = snapshot.global === null ? spec.global.initial : parse(...)`）；单文件布局每次写整份重写，缺失 global 会把该槽清空——workspace 域 bootstrap 的 `initialized` 写因此清掉 `workspaceIds` 顺序表、第二次启动即 `absent from registry order` fail-closed。修复=`Domain::open` 增 `global` 入参并先注入 `MemoryState`，`PreparedDomain::commit` 传 `self.global`；回归钉测 `a_reopened_domain_seeds_the_stored_global_before_its_first_write`（域层）与 `a_reopened_domain_republishes_the_stored_global_after_a_record_write`（wire 层）。

## Boundaries

### Allowed Changes
- crates/fr-session/**
- crates/fr-approval/**（2026-11-06 18f Q1A 归属核对：approval/asked+decided+policy 触发面钉测）
- crates/fr-permission-presets/**（同上：approval/policy 直写面钉测）
- crates/fr-agent-loop/**（同上：投影三路由与 developer 门控绑定点归属）
- crates/fr-token-meter/**（同上：header_equals 副本删除改委托）
- crates/fr-session-projection-cache/**（REQ-FR-SESSION-23 新插件）
- crates/fr-session-title/**（REQ-FR-SESSION-24 服务插件，决策 50）
- crates/fr-session-title-llm/**（REQ-FR-SESSION-24 纯库，决策 50）
- crates/fr-session-title-first-prompt-llm/**（REQ-FR-SESSION-24 provider 插件，决策 50）
- crates/fr-storage/**（per-record 布局）
- crates/fr-wire/**
- crates/fr-acp/**、crates/fr-headless/**、crates/fr-tui/**、crates/fr-compaction/**（2026-11-17 已知事件 data `extra` 透传的机械级联：给 12 个 `*Data` 加 `#[serde(flatten)] extra` 后，编译器强制全部构造点补该字段；这些 crate 的改动只有构造点补 `extra`、`RawObject` 导入，以及 `fr-headless` `BusEvent::SessionEvent` 因事件体增大而必需的一处 `Box<SessionEvent>`）
- crates/fr-tools-builtin/**（per-session push 协议迁移）
- crates/fr-config/**（默认 bundle 缓存行；标题双 bundle 行 headless/tui 启用与 sdk/acp disabled）
- crates/fr-schema/**（缓存配置 rail；标题服务与 first-prompt 两 rail）
- crates/fr/**
- scripts/**（标题提示抽取脚本与 golden 物化脚本升级）
- crates/fr-shell/**
- crates/fr-agent-loop/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: v4 会话写入与读取回环
  Test: materialize_append_read_round_trips_plain_and_zstd
  假设 一个含 turn/step/消息/工具事件的会话被持久化为 session.v4.jsonl
  当 读取该文件重建会话时
  那么 全部事件逐条还原，无丢失与变形

Scenario: request/header reason 枚举
  Test: request_header_round_trips
  假设 同一会话经历新建、续用、配置变化与请求序列中段
  当 各情形生成 request/header 时
  那么 reason 分别为 initial、resume、change、series

Scenario: crash 孤儿 turn 的 interrupted 关闭
  Test: crash_orphan_turn_with_no_step_closes_with_interrupted_only
  假设 一份持久化日志的尾 turn 只有 turn/start 而无 turn/end（进程崩溃）
  当 resume 重建该会话时
  那么 追加合成 step/end（若 step 开）与 turn/end{kind: interrupted}，seq 连续、time 复用最后真实事件，且 loop 永不 live 发出 interrupted

Scenario: fork seed 的 forked 关闭
  Test: fork_seed_marks_cut_and_closes_open_turn_with_forked_closers
  假设 fork 边界落在源会话的开放 turn 内
  当 构造 fork seed 时
  那么 子会话在切点携带 tagged session/end-seed，开放 turn 以 turn/end{kind: forked} 关闭，合成 tool/result 文案取 forked CLOSER_TEXT

Scenario: fork seed 保留新写入者的事件 data 字段
  Test:
    Package: fr-session
    Filter: fork_seed_preserves_a_newer_writers_fields_on_inherited_events
  假设 源日志的一条 turn/start 事件 data 携带新写入者字段 newWriterField
  当 以该事件为边界构造 fork seed 并重新编码继承事件时
  那么 继承事件的 data 仍含 newWriterField（未知字段不因类型化往返被削）

Scenario: 已知事件 data 的新写入者字段逐类型往返保留
  Test:
    Package: fr-wire
    Filter: every_known_data_struct_retains_a_newer_writers_fields
  假设 12 个已知事件 data struct 各自的 data 对象携带一个未知字段
  当 解码该事件再重新编码时
  那么 未知字段原样保留，且不含未知字段的最小形态编码不变

Scenario: seq 与偏移量的反序列化准入与非负安全整数一致
  Test:
    Package: fr-wire
    Filter: session_seq_deserialize_admits_cap_and_rejects_beyond
  假设 线上的 seq / offset 数值恰为 2^53-1（dsh 安全整数上限）与 2^53（超限）
  当 反序列化为 SessionSeq / SessionLogOffset（含 SessionEvent 信封 seq 与 sourceEventSeqs 成员路径）时
  那么 上限值准入且超限值一律解码报错（值进入错误文本），不产生越界内存值

Scenario: user/message 直载形态
  Test: user_message_data_is_the_message_itself
  假设 一条 user/message 与一条 developer/message 事件落盘
  当 读取两事件的 data 字段时
  那么 user/message 的 data 即 UserMessage 本体（无 {turn,step,message} 包裹），developer/message 的 data 为 {turn,step,message,headerSeq?}

Scenario: 非 v4 文件被拒绝
  Test: foreign_versions_refuse_before_shape_checks
  假设 存在一个 version 不等于 4 的会话文件
  当 尝试加载时
  那么 返回明确错误且不产生任何写入

Scenario: zstd 压缩回环
  Test: materialize_append_read_round_trips_plain_and_zstd
  假设 启用 zstd 压缩
  当 写出并重新加载 session.v4.jsonl.zstd 时
  那么 事件序列逐条一致

Scenario: 写路径校验失败不发布后继文件
  Test: write_path_validation_failure_publishes_nothing
  假设 写路径中编码或校验失败
  当 走写路径时
  那么 不产生后继文件且已发布文件保持不变

Scenario: replace-op 后源事件永久留存
  Test: replace_shadowed_range_updates_nodes_and_both_generations
  假设 压缩以 op 为 replace、startSeq 与 endSeq 界定的区间结算
  当 重放读取该区间时
  那么 区间内原事件全部留存，表面显示引用 sourceEventSeqs 的新内容

Scenario: deriveMessages 两次重建逐字节一致
  Test: derive_messages_skips_empty_and_log_only_and_caches_tail_growth
  假设 同一份会话日志
  当 两次执行 deriveMessages 时
  那么 冻结请求逐字节一致

Scenario: ptc-dispatch 子调用不进请求
  Test: ptc_subcall_records_stay_out_of_derived_messages
  假设 日志含 tool/ptc-dispatch-start 与 tool/ptc-dispatch 事件
  当 deriveMessages 重建时
  那么 重建结果不含任何子调用消息

Scenario: fork 会话拒绝被续用
  Test: subagent_and_fork_lineages_are_refused
  假设 存在一个由 session/fork 派生的会话
  当 以 --session-id 采纳该会话时
  那么 拒绝并报明确错误

Scenario: abort 补合成 tool/result
  Test: unstarted_call_closes_with_not_started_error_and_no_source_seqs
  假设 流中断时存在未派发的工具调用
  当 abort 结算时
  那么 每个未派发调用补一条合成错误 tool/result，重放合法

Scenario: 未知必需事件拒绝重建
  Test: restore_gate_refuses_unknown_required_and_enforces_the_cut
  假设 日志被注入一个非 ignorable 的未知 type 事件
  当 重建时
  那么 拒绝并报明确错误

Scenario: SessionHeader 逻辑九字段与磁盘六必需键
  Test: header_round_trips_through_the_logical_shape
  假设 新建一个会话
  当 写出 v4 文件时
  那么 首行头恰含六必需键 type/version/id/createdAt/isSeeded/delegationDepth，逻辑头九字段齐备且 origin 仅接受 'subagent'

Scenario: 携带 seedLength 的头被拒绝
  Test: header_shape_guard_covers_the_whole_table
  假设 一个 v4 头含未知字段 seedLength
  当 加载或重建时
  那么 拒绝并报明确错误

Scenario: 五角色与七种 ContentBlock 往返无损
  Test: roles_and_blocks_round_trip
  假设 会话含 System/Developer/User/Assistant/ToolResult 五种角色与 text/reasoning/image/file/tool-call/tool-addition/tool-removal 七种 block
  当 写出并重载时
  那么 角色判别与 block 类型逐条还原

Scenario: in-history 增量追加
  Test: capable_series_appends_changed_text
  假设 同一请求世代内提示词增量变化
  当 提交 surface 时
  那么 以 in-history 增量追加节点，不重写既有节点

Scenario: 世代更替走 first-node 归一化
  Test: normalization_empties_tail_and_rewrites_head
  假设 请求世代更替
  当 提交 surface 时
  那么 system 节点按 first-node 归一化路由重写首节点

Scenario: 空渲染清空活跃尾部
  Test: normalization_empties_tail_and_rewrites_head
  假设 system prompt 渲染结果为空
  当 提交 surface 时
  那么 活跃尾部 system 节点被清空且 head 节点以 replace 落为空文本节点

Scenario: 扩展事件与 end-seed 参与回环
  Test: fork_seed_round_trips_with_the_inherited_cut
  假设 会话含 approval 扩展事件、tool/ptc 扩展事件与 session/end-seed
  当 写出并重载时
  那么 全部事件逐条还原

Scenario: 独占发布与回滚
  Test: republishing_identical_log_adopts_and_divergent_refuses
  假设 新会话首发与一次 append 失败
  当 观察发布路径时
  那么 首发走临时文件加 link 独占发布且逐级目录 fsync，append 失败时文件 truncate 回滚无半行

Scenario: 单元文件原子写的目录 fsync 失败向上传播
  Test: fsync_directory_refuses_a_missing_directory
  假设 JSON 单元后端完成 temp 写入与 rename 后要 fsync 父目录
  当 该目录无法打开时
  那么 返回错误而非静默跳过（「文件系统不支持目录 fsync」不是吞掉失败的借口，dsh fsyncDirectory 同样让 open 与 sync 抛错）

Scenario: 处置选择子在 dylib 入口可达
  Test: the_dispose_face_routes_through_the_shell
  假设 session-persistence 的 dylib 壳维护自己的方法准入白名单
  当 客户端发送 dispose 选择子
  那么 该选择子进入装配的服务 dispatch（未知 id 答 disposed:false），而非被壳的未知方法分支拒绝——服务层实现了但壳未列入的选择子永不可达

Scenario: 关机末次排水把尾记录派发到监听器
  Test: final_drain_dispatches_the_last_records_to_completion
  假设 镜像 lane 尾部仍有一条 turn/end 或 session/disposed 记录
  当 宿主关机执行末次排水
  那么 记录被真正派发到监听器（未 poll 的 future 丢弃等于永久丢记录，因为 drain 是破坏性的）；排水在投影 checkpoint flush 之前运行，且先停泵避免尾 tick 抢走记录

Scenario: 会话销毁释放写租约并配对处置边
  Test: dispose_releases_the_lease_so_resume_reopens_in_process
  假设 同一 session-persistence 服务内创建并 flush 一个会话
  当 对该会话调用 dispose 后再次 resume 同一 id
  那么 dispose 移除 store 条目并发布配对的 session/disposed（关闭写句柄、释放写租约），resume 成功重开；dispose 之前 resume 必然以 already owned 拒绝；未知 id 的 dispose 是无操作的 disposed:false

Scenario: 文件名世代与头版本不一致报错
  Test: filename_header_version_mismatch_refuses
  假设 磁盘文件名为 v4 但头内 version 为 5
  当 加载时
  那么 报错拒绝

Scenario: 非法 replace 被拒
  Test: illegal_replace_is_rejected
  假设 replace 的 sourceEventSeqs 遗漏某个被遮蔽节点或 assistant 消息携带它
  当 提交时
  那么 校验失败拒绝落盘

Scenario: 小数版本号按外来格式拒绝
  Test: fractional_versions_refuse_instead_of_decoding_as_the_current_format
  假设 会话文件首行头携带非整数的 version（5.5 或 3.5）
  当 加载该文件时
  那么 按 dsh `typeof version !== 'number'` 之外的判据即「是数字但不等于 4」拒绝，报升级/无升级路径两类明确错误，绝不作 v4 解码（旧实现把非 u64 当作字段缺失放行，随后形状检查用 as_f64 接受）

Scenario: 非 developer 消息禁带 tool-change 块
  Test: tool_change_blocks_outside_a_developer_message_are_rejected_at_write_time
  假设 活会话将追加一条 content 含 tool-addition 或 tool-removal 块的 user/message（含未知块形状但 type 判别式相同的形态）
  当 写入侧 admission 校验该事件时
  那么 拒绝（session event user/message tool-change blocks require developer role），事件不入日志——读侧 assert_tool_change 本就拒该形状，写入侧放行等于落一条本构建打不开的日志

Scenario: 头部帧扫描不读完整日志
  Test: the_header_scan_returns_before_the_writer_closes
  假设 会话日志首帧之后仍有事件帧，且写入方保持文件打开
  当 list/stat 路径读取首帧头时
  那么 读到首个完整帧即返回（成本 O(帧) 而非 O(日志)），不等待 EOF；旧实现 read_to_end 会把整份日志读进内存并在管道上永久阻塞

Scenario: 目录以原子模式创建
  Test: directories_are_created_at_the_requested_mode_in_one_step
  假设 会话根目录链需要创建
  当 创建目录时
  那么 模式交给 mkdir 原子生效（绝无 0777&~umask 中间态），不再事后 chmod——事后 chmod 既留窗口又会穿过被换入的符号链接；既有祖先目录保持原模式

Scenario: 有界并发门不丢唤醒
  Test: the_permit_gate_never_loses_a_wakeup_across_a_release_race
  假设 多个 worker 在 permits 上限处并发排空与归还
  当 归还许可时
  那么 计数变更全部在等待方 check-and-park 所持同一把锁内完成，通知不会被「判定 available==0 之后、park 之前」的归还消耗，list() 永不永久阻塞

Scenario: 单帧解压输出受限
  Test: a_frame_expanding_past_the_ceiling_is_refused
  假设 一条会话日志的 Zstandard 帧解压后超过 MAX_FRAME_PLAINTEXT_BYTES
  当 冷读或头帧扫描解压该帧时
  那么 在解码过程中即拒绝（帧解压后超过上限），不一次分配全文；上限内的帧照常完整解压（本项偏离 dsh 的无界解压，见 PRD 19.2 条 56）

Scenario: resume 追加普通 end-seed 标记
  Test: resume_appends_the_ordinary_end_seed_marker
  假设 一份已落盘、末尾不是 session/end-seed 的会话日志
  当 以 resume 重开它（构造器 restore 模式）
  那么 日志末尾追加一条 untagged session/end-seed（不带 inherited），供压缩锁陈旧属主判定与权限预设 seeded 判定消费；已有标记时不重复追加（resume_does_not_duplicate_an_existing_end_seed）

Scenario: tool/result 替换越权
  Test: tool_result_rewrite_may_change_only_content
  假设 对某 tool/result 的 replace 同时改动 content 以外字段
  当 提交时
  那么 拒绝

Scenario: 两级补偿错误码与文案
  Test: two_level_compensation_codes_and_wording
  假设 一次 abort 同时产生调度器跳过与步级未启动调用
  当 恢复落盘时
  那么 前者为 ABORTED_BEFORE_DISPATCH 加 AbortError，后者为 TOOL_NOT_STARTED 或 TOOL_OUTCOME_UNKNOWN 精确文案，seq 连续且 time 复用最后真实事件

Scenario: 折叠编码回环
  Test: decode_seq_ranges_expands_and_rejects
  假设 sourceEventSeqs 含长度 3 以上的连续段
  当 落盘并读回时
  那么 磁盘为折叠区间而内存还原为展开序列

Scenario: 事件 turn/start 触发
  Test: turn_start_round_trips
  假设 会话运行中满足条件：开启 turn 时
  当 结算时
  那么 日志追加 turn/start 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 turn/start 表面归属
  Test: turn_start_round_trips
  假设 事件 turn/start 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 turn/start 回环
  Test: turn_start_round_trips
  假设 含 turn/start 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 turn/end 触发
  Test: turn_end_round_trips
  假设 会话运行中满足条件：turn 结束时携带 reason 枚举
  当 结算时
  那么 日志追加 turn/end 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 turn/end 表面归属
  Test: turn_end_round_trips
  假设 事件 turn/end 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 turn/end 回环
  Test: turn_end_round_trips
  假设 含 turn/end 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 step/start 触发
  Test: step_start_round_trips
  假设 会话运行中满足条件：step 开启时
  当 结算时
  那么 日志追加 step/start 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 step/start 表面归属
  Test: step_start_round_trips
  假设 事件 step/start 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 step/start 回环
  Test: step_start_round_trips
  假设 含 step/start 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 step/end 触发
  Test: step_end_round_trips
  假设 会话运行中满足条件：step 收尾时
  当 结算时
  那么 日志追加 step/end 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 step/end 表面归属
  Test: step_end_round_trips
  假设 事件 step/end 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 step/end 回环
  Test: step_end_round_trips
  假设 含 step/end 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 user/message 触发
  Test: user_message_round_trips
  假设 会话运行中满足条件：用户输入提交时
  当 结算时
  那么 日志追加 user/message 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 user/message 表面归属
  Test: user_message_round_trips
  假设 事件 user/message 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 user/message 回环
  Test: user_message_round_trips
  假设 含 user/message 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 developer/message 触发
  Test: developer_message_round_trips
  假设 会话运行中满足条件：工具增删声明时
  当 结算时
  那么 日志追加 developer/message 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 developer/message 表面归属
  Test: developer_message_round_trips
  假设 事件 developer/message 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 developer/message 回环
  Test: developer_message_round_trips
  假设 含 developer/message 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 system/message 触发
  Test: system_message_round_trips
  假设 会话运行中满足条件：系统提示词入表面时
  当 结算时
  那么 日志追加 system/message 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 system/message 表面归属
  Test: system_message_round_trips
  假设 事件 system/message 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 system/message 回环
  Test: system_message_round_trips
  假设 含 system/message 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 assistant/message 触发
  Test: assistant_message_round_trips
  假设 会话运行中满足条件：成功结算时内嵌完整 stream
  当 结算时
  那么 日志追加 assistant/message 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 assistant/message 表面归属
  Test: assistant_message_round_trips
  假设 事件 assistant/message 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 assistant/message 回环
  Test: assistant_message_round_trips
  假设 含 assistant/message 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 assistant/attempt 触发
  Test: assistant_attempt_round_trips
  假设 会话运行中满足条件：失败尝试时且不进模型历史
  当 结算时
  那么 日志追加 assistant/attempt 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 assistant/attempt 表面归属
  Test: assistant_attempt_round_trips
  假设 事件 assistant/attempt 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 assistant/attempt 回环
  Test: assistant_attempt_round_trips
  假设 含 assistant/attempt 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 tool/call 触发
  Test: tool_call_round_trips
  假设 会话运行中满足条件：派发前追加且参数原始未解析
  当 结算时
  那么 日志追加 tool/call 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 tool/call 表面归属
  Test: tool_call_round_trips
  假设 事件 tool/call 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 tool/call 回环
  Test: tool_call_round_trips
  假设 含 tool/call 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 tool/result 触发
  Test: tool_result_round_trips
  假设 会话运行中满足条件：finalize 后按模型序提交且 cite callSeq
  当 结算时
  那么 日志追加 tool/result 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 tool/result 表面归属
  Test: tool_result_round_trips
  假设 事件 tool/result 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 tool/result 回环
  Test: tool_result_round_trips
  假设 含 tool/result 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 request/header 触发
  Test: request_header_round_trips
  假设 会话运行中满足条件：世代判定满足时
  当 结算时
  那么 日志追加 request/header 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 request/header 表面归属
  Test: request_header_round_trips
  假设 事件 request/header 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 request/header 回环
  Test: request_header_round_trips
  假设 含 request/header 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 request/context 触发
  Test: request_context_round_trips
  假设 会话运行中满足条件：四字段变化时
  当 结算时
  那么 日志追加 request/context 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 request/context 表面归属
  Test: request_context_round_trips
  假设 事件 request/context 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 request/context 回环
  Test: request_context_round_trips
  假设 含 request/context 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 session/end-seed 触发
  Test: session_end_seed_round_trips
  假设 会话运行中满足条件：继承标记时
  当 结算时
  那么 日志追加 session/end-seed 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 session/end-seed 表面归属
  Test: session_end_seed_round_trips
  假设 事件 session/end-seed 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 session/end-seed 回环
  Test: session_end_seed_round_trips
  假设 含 session/end-seed 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 approval/policy 触发
  Test: set_approval_policy_appends_the_bare_override
  假设 会话运行中满足条件：策略切换时且 log-only
  当 结算时
  那么 日志追加 approval/policy 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 approval/policy 表面归属
  Test: approval_events_carry_the_log_only_role
  假设 事件 approval/policy 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 approval/policy 回环
  Test: approval_events_round_trip_on_disk
  假设 含 approval/policy 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 approval/asked 触发
  Test: audit_pair_fields_match_dsh_verbatim
  假设 会话运行中满足条件：ask 发起时与 decided 配对
  当 结算时
  那么 日志追加 approval/asked 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 approval/asked 表面归属
  Test: approval_events_carry_the_log_only_role
  假设 事件 approval/asked 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 approval/asked 回环
  Test: approval_events_round_trip_on_disk
  假设 含 approval/asked 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 approval/decided 触发
  Test: audit_pair_fields_match_dsh_verbatim
  假设 会话运行中满足条件：应答结算时
  当 结算时
  那么 日志追加 approval/decided 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 approval/decided 表面归属
  Test: approval_events_carry_the_log_only_role
  假设 事件 approval/decided 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 approval/decided 回环
  Test: approval_events_round_trip_on_disk
  假设 含 approval/decided 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 tool/ptc-dispatch-start 触发
  Test: queued_calls_start_in_order
  假设 会话运行中满足条件：子调用获得槽位时
  当 结算时
  那么 日志追加 tool/ptc-dispatch-start 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 tool/ptc-dispatch-start 表面归属
  Test: ptc_subcall_records_stay_out_of_derived_messages
  假设 事件 tool/ptc-dispatch-start 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 tool/ptc-dispatch-start 回环
  Test: fork_seed_round_trips_with_the_inherited_cut
  假设 含 tool/ptc-dispatch-start 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: 事件 tool/ptc-dispatch 触发
  Test: dispatch_log_error_falls_back
  假设 会话运行中满足条件：子调用结算时配对
  当 结算时
  那么 日志追加 tool/ptc-dispatch 事件且字段与 dsh types.ts 逐字一致

Scenario: 事件 tool/ptc-dispatch 表面归属
  Test: ptc_subcall_records_stay_out_of_derived_messages
  假设 事件 tool/ptc-dispatch 落盘
  当 重放分类时
  那么 按类型正确判定 入表面 或 log-only

Scenario: 事件 tool/ptc-dispatch 回环
  Test: fork_seed_round_trips_with_the_inherited_cut
  假设 含 tool/ptc-dispatch 的会话持久化
  当 写出并重载时
  那么 事件逐字节还原

Scenario: contentGeneration 变化触发整表重建
  Test: replacement_bumps_generations_and_derive_rebuilds
  假设 某表面节点的 contentGeneration 发生变化
  当 deriveMessages 重建时
  那么 从该节点起整表重建而非尾增量投影

Scenario: 表面尾增长走增量投影
  Test: derive_messages_skips_empty_and_log_only_and_caches_tail_growth
  假设 仅在日志尾部追加了新表面节点
  当 deriveMessages 重建时
  那么 复用上次投影仅增量追加新节点

Scenario: 空 assistant 投影为 null
  Test: empty_assistant_projects_to_no_message
  假设 某 assistant 消息无内容块仅承载 max-tokens usage
  当 deriveMessages 投影时
  那么 该 assistant 投影为 null

Scenario: canonicalHeader 空 tools 省略
  Test: canonical_header_omits_empty_tools_and_adapter_defaults
  假设 世代内工具集合为空
  当 生成 canonicalHeader 时
  那么 tools 字段整体省略

Scenario: tool schema 比较顺序敏感
  Test: header_equals_pins_the_dsh_comparison
  假设 两个同名工具的 schema JSON 键序不同
  当 headerEquals 比较时
  那么 判定为不相等且 reason 升级为 change

Scenario: 工具增删 developer 声明门控
  Test: tool_changes_gate_the_developer_message
  假设 工具集合相对 baseline 的名字集合无差异
  当 结算新请求世代时
  那么 不追加 developer/message 且 headerSeq 不携带；有名字集合差且 baseline 存在时追加 developer/message，headerSeq 仅 additions>0 时携带

Scenario: zstd 撕裂尾恢复
  Test: zstd_torn_tail_keeps_the_committed_prefix_and_classifies_the_frame
  假设 session.v4.jsonl.zstd 尾部记录被截断
  当 加载时
  那么 丢弃不完整尾记录、完整记录全部还原且会话可继续追加

Scenario: 后继世代 EEXIST 逐字节比对
  Test: republishing_identical_log_adopts_and_divergent_refuses
  假设 发布后继世代时目标文件名已存在
  当 link 返回已存在时
  那么 与已有文件逐字节比对：一致则采纳，不一致则报错拒绝

Scenario: node-0 重写白名单
  Test: node_zero_system_head_rejects_non_system_rewrite
  假设 对 node-0 的 replace 携带非 system/message 类型的单节点
  当 提交时
  那么 拒绝；仅 system/message 单节点重写被接受

Scenario: 继承切点取最后一个 tagged end-seed
  Test: fork_seed_round_trips_with_the_inherited_cut
  假设 会话含多个 session/end-seed 事件
  当 计算继承切点时
  那么 切点为最后一个 tagged session/end-seed 所在 seq 且 isSeeded 头携带该继承事件数

Scenario: 激活期声明聚合为读路径已知集
  Test: dylib_artifact_loads_and_serves_the_vocabulary_service
  假设 fr-approval 在激活期声明 approval/asked、approval/decided、approval/policy
  当 fr-session 聚合词表并读取含这些类型的日志时
  那么 全部类型按已知事件正常重建，与内核静态类型并集一致

Scenario: 重复声明同类型装配失败
  Test: declare_accepts_new_types_and_refuses_duplicates
  假设 两个插件在各自激活期声明了同一持久事件类型名
  当 装配进行到第二个声明时
  那么 报装配错误终止启动（fail-closed），词表不含冲突类型

Scenario: 重激活 ensure 声明幂等
  Test: ensure_declare_skips_known_types_and_lands_fresh_ones
  假设 共享进程级词表的第二次激活（fiber_realm 父子对）经 ensure 通道声明已知名
  当 ensure 声明到达时
  那么 已知名跳过、新名按严格声明准入落地，不产生失败 require；严格 declare 拒重面不变

Scenario: plugin 记录写入读取回环
  Test: plugin_record_grammar_and_retention
  假设 插件经 append-record 入口写入类型 plugin:example/state 的记录
  当 读取该日志重建会话时
  那么 记录以 ignorable:true 保留跳过、不进模型表面，读回 API 返回原样 data

Scenario: 非 plugin: 语法类型拒绝
  Test: plugin_record_grammar_and_retention
  假设 append-record 收到类型名 example/state（无 plugin: 前缀）
  当 通道校验该类型名时
  那么 拒绝写入且日志不变（fail-closed）

Scenario: series 重置基线弃 prefix reuse
  Test: series_reset_drops_prefix_reuse
  假设 会话先落 baseline header 与若干 tool-addition updates，随后落 reason 为 series 的 header 且某同名工具定义已变更
  当 tools 投影消费该 header 时
  那么 基线重置为该 header 的 tools、updates 清空、declared 表重建

Scenario: tool-addition 经 headerSeq 解析进 updates
  Test: additions_resolve_through_header_seq_into_updates
  假设 developer/message 携带 tool-addition 且 headerSeq 指向既有 request/header
  当 tools 投影消费该事件时
  那么 additions 从该 header 解析定义并追加进 updates，快照为 {tools: 基线, updates}

Scenario: system/message turn 0 写侧即拒
  Test: system_message_zero_coordinates_are_rejected
  假设 活会话将追加 data.turn 为 0 的 system/message
  当 append 提交该事件时
  那么 写侧拒绝（session event system/message turn must be positive），事件不入日志

Scenario: developer/message step 0 写侧即拒
  Test: developer_message_zero_coordinates_are_rejected
  假设 活会话将追加 data.step 为 0 的 developer/message
  当 append 提交该事件时
  那么 写侧拒绝（session event developer/message step must be positive），事件不入日志

Scenario: 正坐标 step 消息照常接受
  Test: positive_coordinates_are_accepted
  假设 活会话将追加 turn 与 step 均为正的 system/message 与 developer/message
  当 append 依次提交这些事件时
  那么 写侧接受并照常入日志折叠

Scenario: 非保护头上的 system/message 写侧即拒
  Test: system_message_on_unprotected_head_is_rejected
  假设 活会话 surface 首节点为 user/message（保护头缺席）且 surface 非空
  当 append 提交 system/message 时
  那么 写侧拒绝（system/message requires a protected first surface head），事件不入日志

Scenario: 空 surface 首插 system/message 建保护头
  Test: first_system_message_becomes_protected_head
  假设 活会话 surface 为空
  当 append 提交 system/message 时
  那么 写侧接受且该节点成为保护头

Scenario: 保护头经单节点重写转移
  Test: protected_head_transfers_on_single_node_rewrite
  假设 保护头在位且新 system/message 以 replace 恰好只覆盖保护头节点
  当 append 提交该替换时
  那么 写侧接受且保护头转移为新节点

Scenario: turn/end 写 checkpoint
  Test: turn_end_reaches_a_durable_checkpoint_record
  假设 活会话已注册投影单元并提交 turn/end
  当 缓存收到该事件时
  那么 立即持久化该会话全部已注册单元 checkpoint，行含 ver/seq/val

Scenario: 创建与销毁写 checkpoint
  Test: created_and_disposed_mandatory_edges_write_through_the_worker
  假设 会话创建与销毁两个 mandatory 点到达
  当 缓存处理这些事件时
  那么 创建时写入 seed 派生切点，销毁时写入最终切点

Scenario: 事件数阈值触发写
  Test: worker_writes_on_the_count_and_interval_triggers_and_mandatory_edges
  假设 自上次写入后累计事件数达到 write-every-events
  当 下一事件到达时
  那么 触发一次 durable checkpoint 写

Scenario: 时间间隔触发写
  Test: worker_writes_on_the_count_and_interval_triggers_and_mandatory_edges
  假设 自首次脏事件后达到 write-interval-ms 且未达数量阈值
  当 定时器到期时
  那么 触发一次 durable checkpoint 写

Scenario: 写失败 fail-soft 自愈
  Test: worker_contains_a_failed_write_and_self_heals
  假设 一次 durable 写返回失败
  当 该写失败被报告时
  那么 只记录警告，事件路径不受影响，下一次写成功

Scenario: 身份不匹配丢弃记录
  Test: hydrate_and_cold_seed_only_the_identity_matching_rows
  假设 存储记录的 formatVersion/createdAt/cwd/isSeeded/inheritedEventCount 与当前会话不一致
  当 读取该记录时
  那么 记录被丢弃并按无缓存冷读

Scenario: 状态版本不匹配丢弃记录
  Test: hydrate_seeds_push_rows_and_advances_fold_units
  假设 记录行的 ver 与当前注册单元 stateVersion 不一致
  当 读取该行时
  那么 该行被丢弃，单元全量重折

Scenario: 冷读从 checkpoint 补尾并回写
  Test: hydrate_passes_the_seed_and_watermark_to_fold_units
  假设 冷读会话时存在身份匹配的 checkpoint
  当 执行 coldSnapshot 时
  那么 只对 checkpoint 水位之后的事件应用折叠，并把刷新后的 checkpoint 回写

Scenario: hydration 播种与回退
  Test: hydrate_seeds_a_matching_record_and_falls_back_on_malformed
  假设 已准备会话持有身份匹配的 checkpoint
  当 hydratePrepared 播种该记录时
  那么 返回该记录状态；记录 malformed 时回退全量日志折叠

Scenario: listing 最低水位视图
  Test: view_serves_only_version_matching_view_bearing_rows_at_the_lowest_watermark
  假设 记录的多个单元行水位不同且部分行版本不匹配
  当 读取 listing 视图时
  那么 只返回版本匹配的 wire 行，asOfSeq 取所服务行的最低水位

Scenario: 跨会话 checkpoint 隔离
  Test: checkpoint_answers_per_session_rows_and_keeps_sessions_isolated
  假设 两个会话各自注册同一投影键并产生不同状态
  当 分别 checkpoint 与读取时
  那么 两会话的记录与状态互不串扰

Scenario: 首条合格消息触发 fallback 标题
  Test: first_eligible_message_appends_the_fallback_title
  假设 会话收到首条 source.kind=user 且归一化非空的文本消息
  当 服务收到该 user/message 事件且尚无标题时
  那么 异步保底导出 fallback 标题（首 N 词再截字节帽）并 append session/title（source=fallback，messageSeqs=[首条 seq]）

Scenario: 归一化剥离控制序列并截断
  Test: normalize_strips_controls_and_caps_bytes
  假设 标题文本含 OSC/CSI/ESC/C0C1/方向控制字符
  当 服务归一化该文本时
  那么 剥离全部控制序列、折叠空白为单空格、UTF-8 码点安全截断到 max-title-bytes 并 trimEnd

Scenario: fallback 词数与字节双帽
  Test: fallback_takes_leading_words_within_both_caps
  假设 首条消息文本超过 fallbackMaxWords 或 fallbackMaxBytes
  当 服务导出 fallback 时
  那么 先取前 fallback-max-words 个空白词再截 fallback-max-bytes 字节，两帽取更严者

Scenario: rename 钉住标题
  Test: rename_pins_the_title_and_stops_scheduling
  假设 会话已有自动标题或尚无标题
  当 调 rename 写入合法文本时
  那么 supersede 在途自动生成并 append source=user 的 session/title（messageSeqs=[]），此后自动生成停止调度

Scenario: rename 空归一化拒绝
  Test: rename_refuses_an_empty_normalized_title
  假设 rename 收到归一化为空的输入（纯控制字符/空白）
  当 校验该输入时
  那么 拒绝并返回标题无效错误（SessionTitleInvalidError 语义）

Scenario: refresh 解钉
  Test: refresh_rederives_fallback_or_restarts_the_provider
  假设 有 standing user 钉且 refresh 到达
  当 无 provider 时 refresh
  那么 同步重导 fallback 覆盖用户钉；有 provider 时 supersede 后按 logged route 启动一次生成

Scenario: provider 启动双门
  Test: provider_starts_only_on_a_later_matching_header
  假设 pending 在册
  当 request/header 事件晚于该消息且 route 与主请求一致时
  那么 启动 provider 生成；header 不晚于消息的事件序不启动

Scenario: fork 不触发
  Test: forked_sessions_skip_provider_generation
  假设 会话由 fork 创建（parentSession 存在）
  当 首条合格用户消息到达时
  那么 不调度 provider 生成（fallback 仍可用）

Scenario: supersession 中止在途生成
  Test: supersession_cancels_and_refuses_stale_results
  假设 provider 生成在途且新合格消息到达（或 rename/refresh 竞入）
  当 服务 supersede 时
  那么 在途工作被中止（revision++），陈旧完成的四重校验（注册/revision/活跃槽/会话身份）拒绝提交

Scenario: provider 单槽注册
  Test: pending_req_fr_session_provider
  假设 已有一个 provider 在册且未开始 disposal
  当 第二个 provider 尝试注册时
  那么 拒绝并报已注册错误；首个 disposal 开始后允许新注册，closing provider 的迟到结果永不提交

Scenario: provider 结果校验拒绝畸形
  Test: malformed_provider_results_are_refused
  假设 provider 返回畸形结果（title 非串/空、messageSeqs 空/无序/越快照）
  当 服务校验该结果时
  那么 拒绝提交并保持既有标题不变

Scenario: 持久化往返 fold 最新胜
  Test: fold_title_takes_the_latest_event
  假设 会话日志含多个 session/title 事件
  当 折叠该日志时
  那么 返回最新事件快照（title/messageSeqs/source/eventSeq/updatedAt）

Scenario: titleInput 有界聚合
  Test: fold_title_input_stays_bounded
  假设 会话累计大量合格用户消息
  当 折叠 titleInput 投影时
  那么 状态保持 {first, count, lastSeq} 有界聚合，不随日志长度增长

Scenario: 字节上限在日志与派发之前抛
  Test: execute_refuses_oversized_input_before_logging
  假设 provider 准备的输入超过 max-input-bytes
  当 执行标题 LLM 请求时
  那么 在 append 日志与派发之前即拒绝

Scenario: route 解析三级
  Test: resolve_route_prefers_explicit_pair_then_logged_route
  假设 配置了显式 provider/model 对
  当 解析 route 时
  那么 显式对优先；未配对时用 logged route；两者皆无报错

Scenario: provider/model 成对校验
  Test: resolve_config_enforces_pairing_and_timeout_ceiling
  假设 配置只给 provider 或只给 model
  当 激活期校验该配置时
  那么 拒绝（provider and model must be supplied together）

Scenario: timeoutMs 上限
  Test: resolve_config_enforces_pairing_and_timeout_ceiling
  假设 timeoutMs 超过 MAX_TIMER_DELAY_MS
  当 激活期校验该配置时
  那么 拒绝（must not exceed 2^31-1）

Scenario: 先记录后派发
  Test: execute_logs_the_record_before_dispatch
  假设 标题 LLM 请求通过输入帽检查
  当 执行时
  那么 先 append session/title-llm-request（记录在失败时也存留）再流式

Scenario: 迟到成功拒绝
  Test: execute_refuses_a_late_success
  假设 流期间或完成后 deadline/abort 触发
  当 迟到的成功结算到达时
  那么 仍按取消拒绝，不提交

Scenario: finish 分类
  Test: execute_classifies_terminal_finishes
  假设 流正常结算
  当 分类 finish 时
  那么 stop/tool-calls/max-tokens 返回给 provider 解释；error/aborted 抛原消息与码

Scenario: first-prompt 解析七案
  Test: title_output_parses_and_gates_the_model_reply
  假设 模型输出含首非空行/星号整行强调/内部强调/多行
  当 provider 解析输出时
  那么 取首非空行；整行星号包裹剥离（inner 含 marker 则保留原行）；纯 reasoning 流与工具块拒绝

Scenario: first-prompt 只收 stop
  Test: title_response_refuses_tool_calls_and_max_tokens
  假设 模型以 tool-calls 或 max-tokens 结束
  当 provider 解释响应时
  那么 拒绝（逐字文案 'title output must contain text only'/'title output reached maxOutputTokens'）

Scenario: first-prompt 系统提示逐字
  Test: system_prompt_is_the_verbatim_five_lines
  假设 first-prompt provider 构造标题请求
  当 生成系统提示时
  那么 五行提示逐字等于 dsh 源（含 targetWords/targetCjkCharacters 插值），由脚本从 dsh 源文件抽取生成常量

Scenario: 装配默认双行启用
  Test: session_title_rows_enable_on_headless_and_tui_bundles
  假设 headless/tui 入口装载默认 bundle
  当 列举装配行时
  那么 session-title 行（5/40/80）与 session-title-llm 行（挂 first-prompt，5/10/4096/4096/60000）在册且启用

Scenario: sdk/acp 标题行禁用
  Test: sdk_acp_bundles_disable_only_the_title_llm_row
  假设 sdk/acp 入口装载默认 bundle
  当 列举装配行时
  那么 session-title-llm 行在册但 disabled:true，session-title 服务行保留启用（dsh sdk-app/acp-app 同型：两入口 patch 只禁 LLM 行，fallback 标题仍可用；本勘误 2026-11-11 经用户裁决，对勘真源 packages/bundle/{sdk-app,acp-app}/cordis.patch.yml:8-9）

Scenario: 跨字段校验拒绝
  Test: service_config_refuses_malformed_limits
  假设 fallback-max-bytes > max-title-bytes
  当 激活期再校验该行时
  那么 拒绝（must not exceed maxTitleBytes）

Scenario: golden 对拍含标题行
  Test: headless_session_log_matches_the_frozen_dsh_structure
  假设 22e golden fixture 已重生成（含标题行）
  当 headless 全流程对拍时
  那么 fr 会话日志与冻结 golden 结构 diff 为空（含 session/title 与 session/title-llm-request 两行）

Scenario: 导出文本是后端可读回的 canonical 会话日志
  Test:
    Package: fr-session
    Filter: the_exported_text_reads_back_as_a_canonical_log
  假设 一个已提交事件的持久会话
  当 经 canonical-text 选择子（1010）导出该会话
  那么 首行是由写侧 to_header_line 重建的物理 header（含 type=session、当前 format version、delegationDepth 缺省为 0），其后每事件一行、尾换行；整段文本经 strict 扫描可读回为同一会话日志

Scenario: 标题服务的 Debug 报告保留表规模
  Test: debug_reports_the_retention_table_sizes
  假设 标题服务跟踪两个会话且尚无在飞生成
  当 渲染其 Debug 时
  那么 输出包含 live/work/generations/disposed 计数：两张保留表（live、work）与生成长度正是「会话看起来卡住」时操作员需要的信息，旧 Debug 只打印 config 让该问题无法从日志回答

Scenario: 无 global 槽的域也能产出全量快照
  Test:
    Package: fr-storage
    Filter: load_all_reports_a_null_global_for_a_global_less_domain
  假设 一个 hasGlobal=false 的域（两个真实生产域 schedule 与 session_projcache 都是这一档）
  当 经 load_all 选择子读取全量快照时
  那么 global 成员存在且为 null、tables 照常携带记录；加载快照不得因缺席 global 槽整条失败（dsh loadAll 恒回 {tables, global}，只有 global 取/设两个选择子拒绝）

Scenario: 重开的域在首次写入前回植已存 global
  Test:
    Package: fr-storage
    Filter: a_reopened_domain_seeds_the_stored_global_before_its_first_write
  假设 一个 hasGlobal=true 的域在首次打开时写入了 global（initialized 与 registry 顺序）
  当 该域关闭后以同一存储根重新打开
  那么 重开的域在内存中即以已存 global 起步；此后任一记录写入（单文件布局整份重写）MUST 重新发布已存 global 而非清空该槽——顺序表在重开后的首写中必须保留（dsh facility 把 stored global 交给域构造，本场景即其 fr 等价）

Scenario: 重开的域记录写入后 global 槽经 wire 存活
  Test:
    Package: fr-storage
    Filter: a_reopened_domain_republishes_the_stored_global_after_a_record_write
  假设 经 wire 打开并提交一个 hasGlobal=true 的域，设置含 workspaceIds 的 global，随后关闭
  当 以同一 name 重新打开、提交，读取 global 后向其 workspaces 表写入一条记录
  那么 重开时的 prepare 快照携带已存 global，global_get 在写入前后都返回同一 workspaceIds——工作区第二次启动丢失 registry 顺序的缺陷即本场景的失败面

Scenario: 冷读分页与旧形兼容
  Test: persisted_cold_read_answers_balanced_log_and_absence
  假设 持久会话含均衡日志
  当 分别以旧 {id} 与 includeEvents:false/from-to 分页请求 PERSISTED_COLD_READ
  那么 旧请求回复不含 total 且为全量均衡日志；probe 回 total 与空 events；分页回对应切片并带 total，越界范围拒绝

Scenario: 分页读取 helper 支持旧回复与超限减半
  Test:
    Package: fr-wire
    Filter: live_read_pages_until_total_and_accepts_legacy_reply
  假设 调用方经共享分页 helper 读取 live 会话日志
  当 同时面对带 total 的多页回复与旧式无 total 全量回复时
  那么 多页按 from/to 拉全并校验 total 一致；旧回复按单页全量返回

Scenario: 分页读取 helper 对缺失与超限页收敛
  Test:
    Package: fr-wire
    Filter: live_read_returns_none_for_not_live_and_shrinks_on_ceiling
  假设 live 读取遇到 is not live in this store 或单页回复触发 ABI reply ceiling
  当 helper 处理该拒绝时
  那么 非存活返回 None（调用方转 cold 读）；超限页将实际跨度减半重试并收敛到完整事件

## Questions

- Source trace: doc/prd.md#7.1: SessionEvent 判别联合，字段与 dsh types.ts 逐字一致；durable 事件全集表, dsh packages/core/session/src/known-event-types.ts:22-85: 64 类型词表目录（构建期生成）；REQ-FR-SESSION-18 激活期声明为其 fr 运行期等价（Q34A）, dsh packages/core/session/src/tool-history.ts: tools 投影全实现（REQ-FR-SESSION-20 真源，Q36A）, dsh packages/core/session/src/surface.ts: live fold 的保护头不对称即 REQ-FR-SESSION-22 偏差的 dsh 侧事实（2026-10-24 裁决 B）, dsh core/session 校验层 assertV4SystemMessageFields / assertV4DeveloperData positivity 族: REQ-FR-SESSION-21 的镜像范围真源（2026-10-24 裁决 B）, dsh packages/core/session/src/types.ts:202-233/310-331: turn/end 七变体与 user/message 直载（E1/E2 勘误证据）, dsh packages/core/session/src/index.ts:492-512: appendPluginRecord/pluginRecordOf（REQ-FR-SESSION-19 真源，Q33A）, doc/prd.md#7.2: 只实现 v4；世代命名，永不改名/删除已发布文件；读到非 v4 报明确错误, doc/prd.md#7.3: surface 与 replace-op；旧内容永久留在日志, doc/prd.md#7.4: deriveMessages 冻结请求必须可逐字节重现——对照测试锚点, doc/prd.md#7.5: fork 与子代理会话不可被续用, doc/prd.md#7.6: abort 补合成 tool/result, dsh packages/session/session-title/{src,tests}: 服务/归一化/types 全实现（REQ-FR-SESSION-24 真源，决策 50）, dsh packages/session/session-title-llm/src/index.ts: 辅助 LLM 执行策略全实现（REQ-FR-SESSION-24 真源）, dsh packages/session/session-title-first-prompt-llm/src/index.ts: first-prompt provider 全实现（REQ-FR-SESSION-24 真源）, dsh packages/bundle/base/cordis.patch.yml:60-77: 装配双行真源（5/40/80 + 5/10/4096/4096/60000 含注释）, dsh packages/bundle/{sdk-app,acp-app}/cordis.patch.yml:8-9: disabled:true 覆盖行真源, doc/prd.md#19.1: 会话标题生成面排除行已随 2026-11-10 决策 50 删除（原 2026-11-04 用户裁决 6A 撤销）；「会话标题生成」Rule 场景随决策 50 回归并按 dsh 三包深读全量重建（27 场景）, confidence: high（PRD 第 7 节字段级规格）, doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- Replace pending test selectors with real test names before lifecycle verification.
