spec: task
name: "Phase 10.8：文档 / 合约文字 / 0.4 生成锚点与基线收口"
satisfies: [REQ-FR-QUALITY, REQ-FR-SCOPE, REQ-FR-ACP]
tags: [requirements, docs, anchors, dsh-0.4, phase10]
---

## Intent

将 PRD 锚点从 dsh v0.2.1-rc.2 升到 v0.4.0-rc.1，并用 0.4 checkout 重生成提示词/压缩提示词/headless help/工具目录/golden；删除已无用的手携 v4 模块，让 ACP 需求文本、旧 W4-b/W4-c 合约文字与生成目录同步到 0.4 语义，完成 Phase 10 文档与锚点收口。

## Decisions

- dsh 参照锚点迁到 `v0.4.0-rc.1`（commit `a27af8b2726eccfcbdbffc1c79b5100248bb81bc`），PRD 头/风险表、`AGENTS.md` 与 quality gate 版本钉测同步；历史来源记录保持原貌。
- `scripts/source/sync-from-dsh.py` 按 0.4 源结构调整：fs guidance 从 `ToolDefinition.guidance` 抽取（write 保留条件段）、`apply_patch` 入目录、worktree 改为 `enter_worktree`/`exit_worktree`、schedule 改为 `schedule_create/edit/list/view`、session-search 参数改 `fields`，不再生成已退役的 working_directory/cordis_inspect_list/cordis_inspect_query 与 fr 自有 workflow 文本。
- 删除 `prompts_v4.rs`、`help_text_v4.rs`、`session_search_v4.rs`、`tool_texts_v4.rs`（compaction/headless/tools-builtin/worktree）等过渡手携模块；生成的 `prompts.rs`、`orders.rs`、`help_text.rs`、`compaction/prompts.rs`、`catalog_gen.rs` 与 golden fixture 全部从 0.4 checkout 再生。
- `system-prompt` 服务新增 `METHOD_GET_SECTION_ORDER = 11`（`{name}` → `{order}`），`fr-terminal-panel` 用它解析 `TOOL_PTY_PANEL`（不再写字面量 1710）；未知 placement 与畸形回复 fail-closed。
- ACP 需求文本 `REQ-FR-ACP-4/7` 更新为 0.4 语义（记录 `modelSelection` 唯一状态、prompt 不整 turn pin、下一 model step 生效、resume 接受普通 fork 且按记录选择恢复），同步 `knowledge/requirements/req-fr-acp-acp.md` 与生成合约。
- 旧 W4-b/W4-c 合约文字更新为已交付的 0.4 wire 与 BrowserTerminals 直持现状；goal-round-driver 无配置行的 config-catalog section 与 headless 静态 inject `goals` 作为既有文档/源码检查记录。

## Boundaries

### Allowed Changes
- scripts/source/sync-from-dsh.py
- crates/fr-system-prompt/**
- crates/fr-compaction/**
- crates/fr-headless/**
- crates/fr-tool-worktree/**
- crates/fr-tools-builtin/**
- crates/fr-terminal-panel/**
- crates/fr-subagent/**
- crates/fr-session/tests/**
- crates/fr-wire/src/services/agent.rs
- crates/fr/tests/quality_scope_gates.rs
- doc/prd.md
- doc/requirements-intake.md
- knowledge/requirements/req-fr-acp-acp.md
- specs/generated/task-req-fr-acp-acp.spec.md
- specs/generated/task-req-fr-phase10-acp-parity.spec.md
- specs/generated/task-req-fr-web-w4b-schedule.spec.md
- specs/generated/task-req-fr-web-w4c-terminal.spec.md
- specs/generated/task-req-fr-phase10-8-docs-anchor.spec.md
- AGENTS.md / crates/**/AGENTS.md
- doc/catalog/*.md / doc/*-baseline.json

### Forbidden
- 不得手抄提示词或工具目录常量；必须由 `sync-from-dsh.py` 从 `FR_DSH_SOURCE` 再生并用 `--check` 验证
- 不得放宽 lint、删除测试断言、用 `--test-threads=1` 掩盖失败
- 不得把 dsh 0.4 已移除的 `working_directory` / 旧 `cordis_inspect_*` / `create_worktree` / `schedule_delete|update` 常量重新引入
- 不得在 `fr-terminal-panel` 恢复 `TOOL_PTY_PANEL` 数字字面量
- 不得修改本合约 satisfies 指向的 knowledge 需求条款来规避验证

## Out of Scope

- Phase 11 Desktop（cpui）实现
- PRD 19.1/19.2 全量偏差汇总与 release notes（Phase 12 收口）
- dsh 0.4 新工具/新协议缺失功能的实现（已在 Phase 8–10.7 范围）

## Completion Criteria

场景: 锚点版本与 PRD 记录同步
  测试:
    Package: fr
    Filter: dsh_reference_pins_the_recorded_version
  假设 dsh checkout 为 v0.4.0-rc.1
  当 读取 package.json 与 PRD
  那么 版本钉测断言两处都为 0.4.0-rc.1

场景: 提示词与 section/context 序表从 0.4 再生无漂移
  测试:
    Package: fr-system-prompt
    Filter: generated_constants_match_the_dsh_sources
  假设 FR_DSH_SOURCE 指向 0.4 checkout
  当 运行 prompts --check
  那么 生成的 prompts.rs 与 orders.rs 与源一致且包含新增 TOOL_PTY_PANEL/TOOL_APPLY_PATCH/TOOL_SCHEDULE 与 CONTEXT_ORDER 项

场景: 压缩提示词从 0.4 再生无漂移
  测试:
    Package: fr-compaction
    Filter: compaction_constants_match_the_dsh_sources
  假设 FR_DSH_SOURCE 指向 0.4 checkout
  当 运行 compaction-prompts --check
  那么 prompts.rs 与 0.4 summarizer 源一致

场景: headless help 使用生成的 0.4 文本
  测试:
    Package: fr-headless
    Filter: help_text_is_the_branded_zero_four_block
  假设 help_text.rs 由 0.4 docs/cli-help.md 生成
  当 解析 --help 文本
  那么 包含 --permission-mode/--approval-policy/--add-dir 且无 dsh 字样

场景: 工具目录从 0.4 再生无漂移
  测试:
    Package: fr-tools-builtin
    Filter: generated_catalog_matches_the_dsh_sources
  假设 FR_DSH_SOURCE 指向 0.4 checkout
  当 运行 tool-catalog --check
  那么 catalog_gen 与 0.4 docs/tool-catalog.md 及源码 guidance 一致

场景: 未知 section placement 与畸形 order 回复被拒绝
  测试:
    Package: fr-system-prompt
    Filter: get_section_order_service_reads_generated_placement_and_rejects_unknown_names
  假设 请求一个不存在的 placement 名称
  当 调用 system-prompt#get-section-order
  那么 已知 TOOL_PTY_PANEL 返回 1710，未知名称返回错误

场景: terminal-panel 解析有限 order 并拒绝畸形回复
  测试:
    Package: fr-terminal-panel
    Filter: section_order_reply_parses_a_finite_number_and_refuses_malformed_shapes
  假设 order 回复缺字段、非数字或非法 JSON
  当 解析 section order 回复
  那么 合法数字返回有限 f64，其余形态拒绝

场景: golden 会话日志在 0.4 词汇下回放
  测试:
    Package: fr-session
    Filter: golden_dsh_log_rebuilds_the_frozen_request_messages
  假设 0.4 golden fixture 含 model/selection 事件与 sections 来源
  当 通过 stored-log 门重放并派生消息
  那么 日志加载成功且派生消息与 dsh 记录逐条一致

场景: 工作树工具注册与 0.4 目录一致
  测试:
    Package: fr-tool-worktree
    Filter: worktree_registrations_pin_the_rows
  假设 catalog_gen 从 0.4 enter/exit 条目生成
  当 校验两行注册
  那么 描述、参数与输出 schema 匹配且不再出现 create_worktree

场景: ACP prompt 不再整 turn pin 选择
  测试:
    Package: fr-acp
    Filter: prompt_followup_carries_no_pinned_selection
  假设 会话记录 pending 选择
  当 提交文本 prompt
  那么 followup 载荷不含 selection 字段且以 EndTurn 结算

场景: ACP resume 接受普通 fork 并拒绝活跃/子代理/cwd 不匹配
  测试:
    Package: fr-acp
    Filter: resume_refuses_active_sessions_and_subagents_but_admits_ordinary_forks
  假设 目标为普通 fork、活跃会话、子代理会话或 cwd 不匹配会话
  当 session/resume
  那么 只有普通 fork 成功，其余形态以对应错误拒绝

场景: ACP 中途模型变更在下一个 step 生效
  测试:
    Package: fr-agent-loop
    Filter: a_mid_turn_selection_switch_reaches_the_following_step
  假设 第一个 step 发出工具调用期间切换 live 选择
  当 同一 turn 执行后续 step
  那么 第一个请求保持原路由，后续 step 使用新选择

场景: 旧 W4-b schedule 合约文字与 0.4 装配一致
  测试:
    Package: fr
    Filter: web_assembly_serves_the_schedule_face
  假设 web profile 真实 boot
  当 访问 schedule/catalog、schedule/list、schedule/edit delete 与未知方法
  那么 回答裸 catalog 数组、空分页、not-found 值形与 owned-unknown

场景: 旧 W4-c terminal 合约文字与实际 browser 底座一致
  测试:
    Package: fr-shell
    Filter: the_web_band_selectors_bind_the_fr_wire_table
  假设 fr-shell browser band 已装配
  当 跑选择子等值钉测
  那么 4000-4009 与 wire 表逐值一致

场景: goal-round-driver 文档与源码检查
  测试:
    Package: fr-headless
    Filter: descriptor_declares_the_runner_surface
  假设 headless descriptor 与 config-catalog 生成物已更新
  当 检查 headless inject 与目录 section
  那么 inject 含 goals 且 fr-goal-round-driver section 存在且标注无 schema
