spec: task
name: "会话事件 / fork / 查询 / 删除语义（Phase 4）"
tags: [requirements, session, events, fork, deletion, query, follow, preset, phase4]
satisfies: [REQ-FR-SESSION]
---

## Intent

按 dsh 0.4.0-rc.1 对齐会话事件词表与字段、fork 语义、会话历史查询、持久化删除成员、`session.follow` 激活与未记录 preset 的记录行为：新增 `environment/change`、`workspace-root/change` 事件与 `system/message` section admissions、`compaction/summary` 省略字段、`response` 标识、`max-tokens` 降低上限、新 user 消息来源与 Session `origin` 取值；fork 只继承父会话**已存储**的前缀并以 `parentSource.continuation` 承载子会话自身事件，普通 fork 为独立会话；`session/events` 取代 `session/page`；`SessionPersistence` 增加 `capabilities`/`reserveDeletion`；`session.follow` 需显式 `activate: true` 才恢复冷 Agent；无记录 preset 的会话在 Web 首次 turn 前记录 `agent-preset/selected`。格式版本保持 v4。

## Decisions

- 词表 MUST：`environment/change`（`{id}`，`id` 非空）进入 `EventVocabulary::core()` 并作为核心类型化事件解码；`workspace-root/change`（`{cwd, host?: {id, cwd}}`）由 `fr-working-directory` 声明并拥有类型化形状；`team/mode`、`action-cards/decision`、`im` 来源不实现。
- Session `origin` MUST 扩展为 `subagent`/`side`/`rewind`：头行编解码按取值映射（不再把任意 `origin` 字串读成 `subagent`），其他取值拒绝；只有 `subagent` 分类子代理，`side`/`rewind` 对读者是普通会话。
- 标识 MUST：`finish` 流 chunk 增加可选 `requestId`/`traceId`；`LlmFailure`（`Failure`）增加可选 `traceId`；`max-tokens` finish reason 增加可选 `maxTokens`（仅当 `LlmRuntime` 为适配上下文窗口把输出上限降到请求上限之下时出现），`turn/end` 的 `max-tokens` 原因保持无字段。
- 输出上限拟合 MUST 按 dsh `output-cap` 公式：`room = contextWindow - inputTokens`，`fitted = max(min(1024, maxTokens), min(maxTokens, floor(room - min(32768, room / 4))))`；缺少 `maxTokens` 或 `contextWindow` 时返回请求上限且 finish reason 不带 `maxTokens`。
- `system/message` 来源 MUST 接受 dsh section admissions：`complete`/`reset` 只能为 `true`，`reset` 必须携带 `sections`，`sections` 存在时内容只能为文本块；`name` 非空且唯一；`active` 需要有限 `order` 与 `contentIndex`，`retired` 不得携带 `contentIndex`；索引为 `[0, content.length)` 内不重复的安全整数。section 生命周期生产者与 `systemSections` 投影属 Phase 7。
- user 消息来源 MUST 原样保留：`{kind:'user', clientTimeZone?}`、`session-auto-resume`、`todo-reminder`（`form:'snapshot'` + `sections`）、`latest-reminder` 解码再编码逐字节一致；其生产者属 Phase 8/10。
- `compaction/summary` MUST 增加可选 `omittedSeqs` 与 `toolResultLimits {thresholdChars, headChars, tailChars}`，缺省时不序列化（既有记录逐字节不变）；省略循环生产者属 Phase 7。
- `subagent/catalog` MUST 接受 v3（`{version:3, name}` × `continuable{label}` | `external{label?}`），`name` 匹配 `^[a-z][a-z0-9-]{0,31}$` 且不为 `lead`，在同一创建者的子代中唯一；本地 continuable 子代写入 v3 并以 `agent-N` 作为默认名；v0/1/2 继续可读。
- 子代理结算 MUST 在 `subagent-settled` 来源上记录捕获的 `stopReason`（`completed|aborted|error|max-tokens|refusal`）；历史无字段记录保持可读。
- fork MUST：`SessionDataCreateOptions.parent_source` 仍为 `{sessionId, endSeq}`；provider 在任何存储访问前校验 `header.is_seeded ⇒ inheritedEventCount == endSeq`（否则 `SESSION_FORK_INHERITED_COUNT_MISMATCH`），等待打开的父写入者落盘，要求父会话存在且已存储事件数 ≥ `endSeq`（缺失父会话以 `SESSION_PERSISTENCE_NOT_FOUND` 拒绝、短前缀以 `SESSION_FORK_PREFIX_NOT_PERSISTED` 拒绝），并以父会话**已存储**前缀替换子会话内存前缀后再做重放校验；`at >= persistedEventCount` 继续 `INVALID_BOUNDARY`。
- 独立 fork MUST：普通 fork（无 `origin`）的头不写 `parentSession`；`subagent`/`side`/`rewind` 子代按调用方 meta 记录 `parentSession`；`session.fork` 不接受 `origin`；headless one-shot 可采纳普通 fork、拒绝分类子代。
- `session/events` MUST 取代 `session/page`：请求 `{address, throughSeq?, beforeSeq?, maxMessages?=50, turnWindow?}`，回复 `{records:[{type:'event',event}], cursor, hasMore}`，`cursor` 为给定 `throughSeq` 或读到的日志末尾；`throughSeq` 为 ≥ -1 的整数、`beforeSeq` 非负、`maxMessages` 正数、`turnWindow.minMessages` 正且 ≤ `maxMessages`、`minTurns` 正，否则 `gateway/bad-request`；cut 超过观察游标 → `gateway/bad-request`；`session/page` 描述符移除；访问角色按 `session/events` 判定。
- 删除成员 MUST：`session-persistence` 新增 `capabilities`（`{delete: bool}`，JSONL 为 `true`）、`reserveDeletion`（返回预留令牌；持有写入者/预留时拒绝）、预留 `delete`/`release`；预留期间该 id 的写打开与 create 拒绝、读/列表/stat 继续可用；`delete` 后 `list` 不含、`open` 为 not-found；`release` 幂等且保留会话；`capabilities.delete == false` 时 `SESSION_DELETE_UNSUPPORTED`；既有 `PERSISTED_DELETE` 在触碰存储前先检查 capabilities 并按子代优先删除。
- `session.follow` MUST 新增 `activate?: boolean`：省略或 `false` 为被动观察；`true` 时在算出开帧快照后、不等待就绪地恢复冷普通 Agent（已有 live Agent 不重复激活），`origin == subagent` 永不走普通激活。
- 未记录 preset MUST：组合 preset 的 profile 中 Agent 首次进入 running 时，若会话无记录 preset（头与 `agent-preset/selected` 均无）则在 `turn/start` 前追加 `agent-preset/selected {agentPreset}`；打开会话不记录；headless 拒绝消息保持 `session "<id>" runs under agent preset "<preset>", which the one-shot runner does not compose`。
- 格式 MUST 不变：`SESSION_FORMAT_VERSION = 4`；既有 golden 会话重放逐字节一致；新字段缺省时序列化逐字节不变。

## Boundaries

### Allowed Changes
- crates/fr-wire/**
- crates/fr-session/**
- crates/fr-session-data/**
- crates/fr-session-data-persisted/**
- crates/fr-session-store/**
- crates/fr-working-directory/**
- crates/fr-compaction/**
- crates/fr-subagent/**
- crates/fr-agent-preset/**
- crates/fr-llm/**
- crates/fr-llm-deepseek/**
- crates/fr-llm-openai/**
- crates/fr-llm-anthropic/**
- crates/fr-llm-retry/**
- crates/fr-agent-loop/**
- crates/fr-headless/**
- crates/fr-session-title-llm/**
- crates/fr-web-api/**
- crates/fr-web-gateway/**
- crates/fr-tui/**
- crates/fr-acp/**
- web/src/api/session-actions.ts
- web/src/api/history-walk.ts
- web/src/api/stream.ts
- web/src/api/rpc.ts
- doc/catalog/**
- doc/size-baseline.json
- AGENTS.md
- crates/*/AGENTS.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目或 `team/mode`、`action-cards/decision`、`im` 来源
- 不得增长 `doc/size-baseline.json` 的任何条目（只允许下降）
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: Session origin 取值编解码
  Test:
    Package: fr-wire
    Filter: header_round_trips_side_and_rewind_origins_and_refuses_unknown
  假设 三个 v4 会话头，origin 分别为 subagent、side、rewind
  当 序列化再反序列化
  那么 origin 取值逐一保持，缺省时不出现 origin 键，未知取值 "other" 反序列化失败

Scenario: 头行按取值映射 origin
  Test:
    Package: fr-session
    Filter: header_line_maps_side_and_rewind_origins_and_refuses_other_values
  假设 头行 JSON 的 origin 为 side 与 rewind
  当 校验形状并投影为 SessionHeader，再写回头行
  那么 形状校验通过、Origin 分别为 Side 与 Rewind、写回取值逐字相同；origin 为 "other" 时形状校验拒绝

Scenario: finish chunk 与 Failure 的响应标识
  Test:
    Package: fr-wire
    Filter: finish_chunk_and_failure_carry_optional_response_identifiers
  假设 一个 finish chunk 带 requestId 与 traceId、一个 Failure 只带 traceId
  当 序列化再反序列化，并与不带标识的记录比较
  那么 键名为 requestId/traceId、取值逐一保持；不带标识时键缺席且字节与变更前一致

Scenario: max-tokens 原因仅在降低上限时携带 maxTokens
  Test:
    Package: fr-wire
    Filter: max_tokens_reason_carries_the_lowered_cap_only_when_present
  假设 FinishReasonKind::MaxTokens 分别带 Some(8192) 与 None
  当 序列化
  那么 输出分别为 {"kind":"max-tokens","maxTokens":8192} 与 {"kind":"max-tokens"}

Scenario: 输出上限按 dsh 公式拟合
  Test:
    Package: fr-llm
    Filter: fit_output_cap_lowers_the_cap_to_the_context_room_with_the_dsh_margins
  假设 请求上限 256000、上下文窗口 128000
  当 输入分别为 1000、100000、127500 token；以及上限 8192 输入 1000；以及缺少 maxTokens 或 contextWindow
  那么 拟合值分别为 95250、21000、1024（均降低）；8192 未降低；缺省时返回 None

Scenario: 输出上限降低后 finish reason 携带拟合上限
  Test:
    Package: fr-llm
    Filter: a_lowered_output_cap_is_reported_on_the_max_tokens_finish_reason
  假设 一次输出被拟合上限截断的请求
  当 流以 max-tokens 结束
  那么 finish chunk 的 reason.maxTokens 等于拟合上限；请求上限未降低时 reason 无 maxTokens

Scenario: system/message section admissions 准入规则
  Test:
    Package: fr-session
    Filter: system_message_sections_follow_the_dsh_admission_rules
  假设 system/message 的来源携带 sections
  当 分别提交合法 active/retired 记录、retired 带 contentIndex、reset 无 sections、complete 为 false、索引越界或重复、name 为空
  那么 合法记录准入；其余每一项以 dsh 校验消息拒绝

Scenario: environment/change 为核心事件
  Test:
    Package: fr-session
    Filter: environment_change_is_a_core_event_whose_id_must_be_non_empty
  假设 核心词汇与一条 environment/change 事件
  当 读取含该事件的日志并以空 id 解码
  那么 核心词汇知道该类型、`{id}` 类型化往返；空 id 在准入时拒绝

Scenario: 新 user 消息来源原样保留
  Test:
    Package: fr-session
    Filter: new_user_message_sources_round_trip_verbatim
  假设 四条 user/message，来源分别为 {kind:"user",clientTimeZone}、session-auto-resume、todo-reminder 快照与 latest-reminder 快照
  当 解码再编码
  那么 四条记录逐字节一致且派生模型历史保留为用户输入

Scenario: fork 头仅为分类子代记录 parentSession
  Test:
    Package: fr-session-data
    Filter: fork_header_records_parent_session_only_for_a_classified_child
  假设 同一来源分别以无 meta、origin=subagent+parentSession、origin=side+parentSession 做 fork
  当 构造 fork 创建
  那么 普通子头无 parentSession 与 origin 且 isSeeded 为 true；另两个子头保留给定 origin 与 parentSession

Scenario: fork 从父会话已存储日志复制前缀
  Test:
    Package: fr-session-data-persisted
    Filter: fork_copies_the_inherited_prefix_from_the_parents_stored_log
  假设 父会话已存储 6 个事件
  当 以 at=3 创建 fork 并读回子会话
  那么 子日志前 4 个事件等于父会话已存储前缀，后续为 continuation（end-seed 与 forked closers），inheritedEventCount 为 4

Scenario: fork 拒绝缺失或过短的父会话且不落盘
  Test:
    Package: fr-session-data-persisted
    Filter: fork_refuses_a_missing_or_short_parent_before_writing
  假设 parentSource 分别指向不存在的会话与只存储 2 个事件但 endSeq 为 4 的会话
  当 创建 fork
  那么 缺失父会话以 SESSION_PERSISTENCE_NOT_FOUND 拒绝、过短父会话以 SESSION_FORK_PREFIX_NOT_PERSISTED 拒绝，且两种情况下子会话均无工件

Scenario: fork 继承计数不匹配在任何存储访问前拒绝
  Test:
    Package: fr-session-data-persisted
    Filter: fork_refuses_an_inherited_count_mismatch_before_storage_access
  假设 seeded 头 inheritedEventCount 为 3 而 parentSource.endSeq 为 4，父会话不存在
  当 创建 fork
  那么 以 SESSION_FORK_INHERITED_COUNT_MISMATCH 拒绝（而非父会话缺失）

Scenario: fork 等待打开的父写入者落盘
  Test:
    Package: fr-session-data-persisted
    Filter: fork_flushes_an_open_parent_writer_before_reading_the_prefix
  假设 父会话有打开的写入者且已接受但未落盘的事件
  当 以这些事件之后的位置创建 fork
  那么 provider 先 flush 父会话再读前缀，fork 成功且子前缀包含这些事件

Scenario: capabilities 报告 JSONL 支持删除
  Test:
    Package: fr-session-store
    Filter: capabilities_report_jsonl_deletion_support
  假设 session-persistence 服务
  当 调用 capabilities
  那么 回复 {"delete":true}

Scenario: 删除预留阻止写入者而读取继续
  Test:
    Package: fr-session-store
    Filter: reserve_deletion_blocks_writers_while_reads_continue_and_releases_idempotently
  假设 一个已存储会话被预留删除
  当 写打开、再次预留、读打开与列表，然后 release 两次
  那么 写打开与再次预留拒绝、读打开与列表成功、release 幂等且会话仍可读

Scenario: 预留后删除移除会话
  Test:
    Package: fr-session-store
    Filter: reserve_then_delete_removes_the_session_for_readers
  假设 一个已存储会话被预留删除
  当 调用 delete 后 stat/list/open
  那么 stat 为无、list 不含、open 为 not-found

Scenario: 持久化删除先检查 capabilities 并子代优先
  Test:
    Package: fr-session-store
    Filter: persisted_delete_checks_capabilities_before_descendants_first_removal
  假设 一个带子代理子代的已存储会话
  当 调用 PERSISTED_DELETE
  那么 先读 capabilities，子代先于根被删除，回复 deleted 为 true

Scenario: session/events 返回 records/cursor/hasMore
  Test:
    Package: fr-web-api
    Filter: session_events_returns_records_cursor_and_has_more
  假设 一个含 3 条 user/message 的存储会话
  当 以 throughSeq 省略、maxMessages=2 调用 session/events
  那么 回复 records 按时间顺序、cursor 等于日志末尾 seq、hasMore 为 true

Scenario: session/events 校验游标与窗口
  Test:
    Package: fr-web-api
    Filter: session_events_validates_cursors_and_windows_as_bad_request
  假设 throughSeq=-2、beforeSeq=-1、maxMessages=0、turnWindow.minMessages 大于 maxMessages、minTurns=0
  当 分别调用 session/events
  那么 每次均为 gateway/bad-request

Scenario: session/events 拒绝超过观察游标的 cut
  Test:
    Package: fr-web-api
    Filter: session_events_refuses_a_cut_above_the_observed_cursor
  假设 会话日志末尾 seq 为 5
  当 以 throughSeq=9 调用 session/events
  那么 gateway/bad-request

Scenario: session/page 描述符已移除
  Test:
    Package: fr-web-api
    Filter: session_page_is_no_longer_a_descriptor
  假设 导出方法描述符表
  当 查找 page 与 events
  那么 page 缺席，events 存在且属 W2B 一元方法

Scenario: follow 显式 activate 恢复冷普通会话
  Test:
    Package: fr-web-api
    Filter: follow_activate_resumes_a_cold_ordinary_session_after_the_snapshot
  假设 一个冷普通会话
  当 以 activate=true 调用 session/follow
  那么 开帧快照照常返回，快照之后调用一次 Agent 恢复；激活失败不影响快照

Scenario: follow 省略 activate 保持被动
  Test:
    Package: fr-web-api
    Filter: follow_without_activate_stays_passive
  假设 一个冷普通会话
  当 省略 activate 或传 false 调用 session/follow
  那么 快照返回且不调用 Agent 恢复

Scenario: follow 永不激活子代理会话
  Test:
    Package: fr-web-api
    Filter: follow_activate_never_targets_a_subagent_session
  假设 一个 origin=subagent 的冷会话
  当 以 activate=true 调用 session/follow
  那么 快照返回且不调用 Agent 恢复

Scenario: 普通 fork 的 Web 面不记录 parentSession
  Test:
    Package: fr-web-api
    Filter: session_fork_records_no_parent_session_for_an_ordinary_fork
  假设 一个存储会话
  当 调用 session/fork
  那么 Agent CREATE 的 meta 不含 parentSession、isSeeded 为 true

Scenario: workspace-root/change 写入与折叠
  Test:
    Package: fr-working-directory
    Filter: set_records_workspace_root_change_and_the_fold_ignores_working_directory_change
  假设 一个会话
  当 设置工作目录并折叠一条旧 working-directory/change 与一条 workspace-root/change
  那么 写入 workspace-root/change {cwd}；折叠取 workspace-root/change 的 cwd 而忽略 working-directory/change

Scenario: workspace-root/change 可选 host 往返
  Test:
    Package: fr-working-directory
    Filter: workspace_root_change_round_trips_an_optional_host
  假设 两条 workspace-root/change，一条带 host {id, cwd}
  当 解码再编码
  那么 host 逐字保持，无 host 时不出现 host 键

Scenario: 真实移动追加 working-directory 用户提示
  Test:
    Package: fr-working-directory
    Filter: a_real_move_appends_the_working_directory_user_notice
  假设 会话当前目录为 /a
  当 提交新目录 /b
  那么 追加一条 source.kind 为 working-directory 的 user/message；目录不变时不追加

Scenario: compaction/summary 省略字段仅在存在时序列化
  Test:
    Package: fr-compaction
    Filter: summary_omissions_round_trip_only_when_present
  假设 两条 compaction/summary，一条带 omittedSeqs 与 toolResultLimits，一条不带
  当 序列化再反序列化
  那么 字段逐一保持；不带时键缺席且字节与变更前一致

Scenario: catalog v3 名称校验与恢复
  Test:
    Package: fr-subagent
    Filter: catalog_v3_rows_require_a_valid_unique_name_and_restore_names
  假设 v3 行 name 分别为 reviewer、Lead、agent-1 与 agent-1（同创建者）
  当 校验并恢复目录投影
  那么 reviewer 通过并在投影中带名；Lead 与重复名拒绝；v0/1/2 行继续恢复为无名子代

Scenario: catalog v3 行通过原生 V4 存储校验
  Test:
    Package: fr-session
    Filter: native_catalog_facts_accept_named_v3_rows_and_refuse_bad_ones
  假设 原生 V4 会话日志含 `subagent/catalog` 行（v3 continuable/external 带 name、v2 历史行、以及畸形 v3 行与重复兄弟名）
  当 以已知词汇重放存储校验
  那么 带 name 的 v3 行与 v2 历史行通过；v3 的 one-shot 模式、不合规 name、保留名 `lead`、缺 label、缺 name 均以 dsh `requires a supported versioned catalog fact` 拒绝；重复兄弟名以 `duplicate catalog child name` 拒绝

Scenario: catalog 写入 v3 与默认名
  Test:
    Package: fr-subagent
    Filter: catalog_writer_emits_version_three_with_a_sibling_unique_default_name
  假设 同一父会话先后创建两个本地 continuable 子代
  当 写入目录
  那么 两条记录均为 version 3，name 分别为 agent-1 与 agent-2

Scenario: 结算通知记录 stopReason
  Test:
    Package: fr-subagent
    Filter: settlement_notice_records_the_captured_stop_reason
  假设 一次以 max-tokens 结束的子代理运行
  当 投递结算通知
  那么 user/message 来源为 subagent-settled 且 stopReason 为 max-tokens

Scenario: 未记录 preset 在首次 turn 前记录一次
  Test:
    Package: fr-agent-preset
    Filter: record_composition_appends_agent_preset_selected_before_the_first_turn_once
  假设 一个无记录 preset 的会话由已组合 preset 的 Agent 进入 running
  当 再次进入 running 并尝试选择
  那么 只追加一条 agent-preset/selected {agentPreset}；已有记录或未组合时不追加

Scenario: headless 采纳普通 fork 并拒绝分类子代
  Test:
    Package: fr-headless
    Filter: adopt_accepts_an_ordinary_fork_and_refuses_a_classified_child
  假设 三个无 preset 的会话头：普通 fork（无 parentSession）、subagent 子代、rewind 子代
  当 执行采纳检查
  那么 普通 fork 通过；另两个以 subagent_or_fork 拒绝

Scenario: v4 golden 重放不变
  Test:
    Package: fr-session
    Filter: golden_dsh_log_rebuilds_the_frozen_request_messages
  假设 dsh golden v4 会话文件
  当 重建派生请求消息
  那么 与冻结消息逐字节一致

## Questions

- [x] Source trace: doc/prd.md (resolved: REQ-FR-SESSION)
- [x] Test selectors bound to real tests (resolved: all selectors name existing tests)
