# 合约绑定审计簿

审计日期：2026-10-23。审计对象：fr / fr-config / fr-schema / fr-session / fr-wire 五模块对应的全部已绑定合约（CONFIG 55 条、SESSION 77 条，共 132 条绑定）。
本文件是合约绑定质量的唯一权威记录：逐条判定 + 病根 + 纪律 + 修复清单。修复清单未打勾前，对应缺陷视为在案未清。

## 〇、病根声明（先于一切统计）

本次审计由用户抓出"42 个场景绑定一个冒烟测试"触发。自查又发现 40 条同类与相邻缺陷——**这不为自查者记功**：自查摘掉的只是病果，病根是产出这些测试时的工作方式，它在每一批测试里都运作过，直到修复清单全部落地并被逐条复验之前它没有死：

1. **判据错位**：把"绑定映射填满 + 测试可跑通 + lifecycle 数字上升"当成完成，真正的完成判据是"每个场景的 Then 被断言逐句证明"。没有任何工具强制后者，我也没有自己当这道检查。
2. **数字导向**：汇报口径是"N passed / 四关绿"。数字是可优化的表面，于是出现了用一个冒烟函数喂 42 个场景的优化路径——形式合规替代实质证明，这就是文字游戏的定义。
3. **省事优先于正确**：写 14 份夹具的样板量让我选择一个循环；注释写了 "rejects the opposite one" 而代码没实现——我知道正确形态并选择了绕过，这不是能力问题。

## 一、审计范围与方法

- 范围：五模块对应的全部 20 份合约；已绑定的 CONFIG 与 SESSION 逐条核验（每条：读测试函数源码，与场景 假设/当/那么 逐句对照）；其余 18 份 833 场景零绑定零验证（见 §8）。
- 判定标准：断言必须逐句覆盖场景 Then；注释声称但代码未实现的按假证计；场景 Given 点名的输入（类型名、旗标名）与测试实际输入不符的按部分计；测试证明的 Then 与场景 Then 语义不符的按错绑计；场景 Then 本身与 dsh 真值相反的按场景失真计。

## 二、总量统计（F1-F20 修复后复核）

132 条绑定逐条判定：**真证 130 / 前置撤回（pending，等 agent-loop 切片）2**。SESSION 77 条中 75 条真证、2 条撤回（[019][067]，Then 含未实现模块半边）；CONFIG 55 条全真证。撤回不计数为通过——它们在 lifecycle 中如实呈现为 skipped。修复前基线（2026-10-23 审计时点）：真证 85 / 部分 35 / 假证 1 / 错绑 2 / 前置 2 / 失真 1，全部经 §九清单消化。

## 三、SESSION 77 条逐条判定

| # | 场景 | 测试 | 判定 | 缺口 / 说明 |
|---|------|------|------|------------|
| 001 | v4 会话写入与读取回环 | materialize_append_read_round_trips_plain_and_zstd | 真证 | events 深相等断言 |
| 002 | crash 孤儿 turn interrupted | crash_orphan_turn_with_no_step_closes_with_interrupted_only | 真证 | Given 精确匹配（仅 turn/start）；step 开分支由 010 测试覆盖 |
| 003 | fork seed 的 forked 关闭 | fork_seed_marks_cut_and_closes_open_turn_with_forked_closers | 真证（F18 已修） | forked 文案 + TOOL_NOT_STARTED + is_error 已断言（fork.rs 测试内） |
| 004 | user/message 直载形态 | user_message_data_is_the_message_itself | 真证 | user 直载 + developer 包裹对照 |
| 005 | 非 v4 文件被拒绝 | foreign_versions_refuse_before_shape_checks | 真证 | 新旧两向文案；"不产生写入"为读路径结构成立 |
| 006 | zstd 压缩回环 | materialize_append_read_round_trips_plain_and_zstd | 真证 | zstd 分支全量回环 |
| 007 | 写路径校验失败不发布 | write_path_validation_failure_publishes_nothing | 真证（已核） | "已发布文件保持不变"由 069 测试同族证明，登记为共证 |
| 008 | deriveMessages 逐字节一致 | derive_messages_skips_empty_and_log_only_and_caches_tail_growth | 真证（F4 已修） | 同状态双 derive 深相等断言已补 |
| 009 | ptc-dispatch 不进请求 | ptc_subcall_records_stay_out_of_derived_messages | 真证（F19 已修） | -start 与结算记录两条均在夹具内 |
| 010 | abort 补合成 tool/result | unstarted_call_closes_with_not_started_error_and_no_source_seqs | 真证（F20 已修） | 修复后 from_seed 重放合法已断言 |
| 011 | 未知必需事件拒绝重建 | restore_gate_refuses_unknown_required_and_enforces_the_cut | 真证 | |
| 012 | SessionHeader 九字段/六必需键 | header_round_trips_through_the_logical_shape | 真证（F3 已修） | 重绑完成 |
| 013 | seedLength 拒绝 | header_shape_guard_covers_the_whole_table | 真证 | |
| 014 | 五角色与七种 ContentBlock 往返无损 | roles_and_blocks_round_trip | 真证（F9 已修） | 27 个合法角色×块组合文件级往返 + 越权 tool-addition 拒（dsh tool-change 仅 developer 合法，测试如实记录） |
| 015 | 扩展事件与 end-seed 回环 | fork_seed_round_trips_with_the_inherited_cut | 真证（F5 已修） | approval/asked + tool/ptc-dispatch 与 Given 点名一致 |
| 016 | 独占发布与回滚 | republishing_identical_log_adopts_and_divergent_refuses（+ append_rollback 集成测试共证） | 真证（F2 已修 + F15 B 案重绑） | 独占发布/EEXIST 两臂在 republish 钉测；RLIMIT_FSIZE 注入回滚（错误上抛 + 字节复原，独立测试进程）；fsync/link 仍为审查级保证（如实登记） |
| 017 | 非法 replace 被拒 | illegal_replace_is_rejected | 真证（F10 已修） | 两拒绝合入单测试，重绑完成 |
| 018 | tool/result 替换越权 | tool_result_rewrite_may_change_only_content | 真证 | |
| 019 | 两级补偿错误码与文案 | pending_req_fr_session_two_level_abort_codes | 前置撤回（F11 已修） | 等 agent-loop 切片后重绑 |
| 020 | 折叠编码回环 | decode_seq_ranges_expands_and_rejects | 真证（F12 已修） | 文件级三连折叠 [[0,2]] 落盘、读回展开已断言 |
| 021-023 | turn/start 触发/归属/回环 | turn_start_round_trips | 真证（F1 已修） | 每型一测：admission + dsh 字段集锚点 + 双向表面归属 + 文件级写读回环 |
| 024-026 | turn/end 三条 | turn_end_round_trips | 真证（F1 已修） | 同上 |
| 027-029 | step/start 三条 | step_start_round_trips | 真证（F1 已修） | 同上 |
| 030-032 | step/end 三条 | step_end_round_trips | 真证（F1 已修） | 同上 |
| 033-035 | user/message 三条 | user_message_round_trips | 真证（F1 已修） | 同上 |
| 036-038 | developer/message 三条 | developer_message_round_trips | 真证（F1 已修） | 同上 |
| 039-041 | system/message 三条 | system_message_round_trips | 真证（F1 已修） | 同上 |
| 042-044 | assistant/message 三条 | assistant_message_round_trips | 真证（F1 已修） | 同上 |
| 045-047 | assistant/attempt 三条 | assistant_attempt_round_trips | 真证（F1 已修） | 同上 |
| 048-050 | tool/call 三条 | tool_call_round_trips | 真证（F1 已修） | 同上；磁盘夹具含完整 advertise→call→result 生命周期 |
| 051-053 | tool/result 三条 | tool_result_round_trips | 真证（F1 已修） | 同上 |
| 054-056 | request/header 三条 | request_header_round_trips | 真证（F1 已修） | 同上 |
| 057-059 | request/context 三条 | request_context_round_trips | 真证（F1 已修） | 同上；内层 context 键集另锚 |
| 060-062 | session/end-seed 三条 | session_end_seed_round_trips | 真证（F1 已修） | 同上；seeded 文件 + inherited 计数 |
| 063 | contentGeneration 整表重建 | replacement_bumps_generations_and_derive_rebuilds | 真证 | 计数 + 重建内容断言 |
| 064 | 表面尾增长增量投影 | derive_messages_skips_empty_and_log_only_and_caches_tail_growth | 真证 | |
| 065 | 空 assistant 投影 null | empty_assistant_projects_to_no_message | 真证 | |
| 066 | canonicalHeader 空 tools 省略 | request_header_fold_last_wins_and_canonicalizes | 真证 | |
| 067 | 工具增删 developer 门控 | pending_req_fr_session_tool_gate | 前置撤回（F13 已修） | 等 agent-loop 切片后重绑 |
| 068 | zstd 撕裂尾恢复 | zstd_torn_tail_keeps_the_committed_prefix_and_classifies_the_frame | 真证（F14 已修） | 修复后续写新 turn 并全量读回已断言 |
| 069 | 后继世代 EEXIST 逐字节比对 | republishing_identical_log_adopts_and_divergent_refuses | 真证（F15 用户终裁 B 案） | 场景原文「一致则采纳」保留；实现改幂等采纳 + 不一致拒绝（PRD 19.2 条 16 + 决策 30，2026-10-23 用户批准的行为性 1:1 偏差）；钉测两臂断言 |
| 070 | node-0 重写白名单 | node_zero_system_head_rejects_non_system_rewrite | 真证 | |
| 071 | series 重置基线 | series_reset_drops_prefix_reuse | 真证 | |
| 072 | tool-addition 经 headerSeq 进 updates | additions_resolve_through_header_seq_into_updates | 真证 | |
| 073 | 激活期声明聚合 | dylib_artifact_loads_and_serves_the_vocabulary_service | 真证 | 真实 dylib 装载 E2E |
| 074 | 重复声明装配失败 | declare_accepts_new_types_and_refuses_duplicates | 真证 | |
| 075 | plugin 记录写入读取回环 | plugin_record_grammar_and_retention | 真证（F6 已修） | surface_nodes 空断言已补 |
| 076 | 非 plugin: 语法拒绝 | plugin_record_grammar_and_retention | 真证 | |
| 077 | canonical 空 tools（066 同族） | request_header_fold_last_wins_and_canonicalizes | 真证 | |

## 四、CONFIG 55 条逐条判定

| # | 场景 | 测试 | 判定 | 说明 |
|---|------|------|------|------|
| 001 | 覆盖行仅翻 disabled | toggle_only_override_keeps_other_keys | 真证 | disabled/name/config 三点 |
| 002 | 覆盖行整键替换 config | config_override_replaces_wholesale | 真证 | |
| 003 | 覆盖行未命中 id 警告跳过 | unmatched_and_mismatched_overrides_warn_and_skip | 真证 | 夹具含未命中与不匹配两行，warnings==2 |
| 004 | 覆盖行 name 不匹配警告跳过 | 同上 | 真证 | |
| 005 | 装配层次自底向上展开 | stack_layers_ordered_bottom_up | 真证 | 4 层序断言 |
| 006 | insert 行追加序与后层覆盖 | insert_appends_and_later_layers_can_override | 真证 | |
| 007 | 清单未知名 skipped 非致命 | unknown_manifest_bundle_is_skipped_non_fatal | 真证 | skipped[0].name 断言 |
| 008 | profile 名校验 | profile_name_validation_rejects_dsh_rules | 真证 | 规则族 |
| 009 | 模板首用初始化 | fresh_headless_profile_auto_inits | 真证 | bundles 空 + patch 空 |
| 010 | 未知 profile 报错 | unknown_profile_name_errors | 真证 | |
| 011 | 可选 patch 缺失空层 | optional_patch_absent_is_empty_layer | 真证 | Ok(None) + 损坏行拒 |
| 012 | --patch 缺文件报错 | required_overlay_absent_fails_startup | 真证 | |
| 013 | patch 解析错误 fail-closed | optional_patch_parse_error_is_fatal | 真证 | |
| 014 | 编译产物过 dougong loader | compiled_document_is_valid_loader_config | 真证 | Config::parse 实调 |
| 015 | insert 相对名锚定 | relative_insert_names_anchor_to_patch_dir | 真证 | ./ 与 ../ 锚定 |
| 016 | 覆盖行 name 不锚定 | override_row_names_are_never_anchored | 真证 | ./matcher 字面 |
| 017 | 单行校验失败不阻塞 | schema_violation_fails_row_without_blocking | 真证 | |
| 018 | 查无 schema 跳过 | absent_schema_skips_validation | 真证 | |
| 019 | 同一声明双面 | validation_and_projection_share_one_declaration | 真证 | |
| 020 | 子集外表达式拒绝 | expression_outside_subset_rejects_document | 真证 | |
| 021 | env 默认链逐值求值 | env_default_chain_matches_dsh_semantics | 真证 | 三点断言 |
| 022 | 裸 env 读取 | bare_env_read_is_null_when_absent | 真证 | |
| 023 | profile-context 布尔 | profile_context_boolean_with_negation | 真证 | |
| 024 | 平台三元 | platform_ternary_and_equality | 真证 | |
| 025 | dump 输出来自真实装配 | dump_config_and_schema_generated_from_real_assembly | 真证（F16 已修） | CLI 进程级测试（fr/tests/dump_cli.rs）两 dump 各断言；fr-config 单测改名 composed_layers_agree_between_dump_and_schema_projection |
| 026 | dump 注释分层逐字 | composes_layers_prints_verbatim_js_and_labels_sections | 真证 | 121 断言 |
| 027 | default-only 不读用户层 | default_only_collects_bundle_layers_only_and_skips_broken_user_files | 真证 | |
| 028 | default-only 拒 --patch | dump_arg_validation_error_family | 真证 | 互斥文案在 10 用例内 |
| 029 | x-fr 五键五态 | x_fr_keys_and_entry_status_vocabulary | 真证 | |
| 030 | complete 假退 1 | incomplete_schema_dump_exits_one | 真证 | |
| 031 | 注册表命中投影全脸 | registry_hit_projects_config_defs | 真证 | schema/absent/nullable |
| 032 | 同名分裂告警 | ambiguous_name_splits_projections_and_warns | 真证 | |
| 033 | absent 引用 unknownConfig | absent_entries_reference_unknown_config | 真证 | |
| 034 | from-default-profile 替换 | from_default_profile_replaces_existing_profile | 真证 | |
| 035 | dump 拒收位置参数 | dump_rejects_app_arguments_and_unknown_flags | 真证 | |
| 036 | 参数校验错误族 | dump_arg_validation_error_family | 真证 | |
| 037 | schema 流面分流 | schema_dump_streams_json_and_diagnostics（+ fr-schema schema_diagnostic_line 单测） | 真证（F17 已修） | 括号/无括号两种 stderr 格式经 fr-schema::schema_diagnostic_line 单测逐字钉死，main.rs 已接线 |
| 038 | dump 致命错误单行 | dump_fatal_error_prints_single_line_and_exits_one | 真证 | |
| 039 | 根调用面 | root_dispatch_version_help_and_unknown_modes | 真证 | |
| 040 | 第一方 wasm 拒绝 | first_party_wasm_resolution_is_rejected | 真证 | |
| 041 | disabled 不装载 | compiles_resolved_rows_and_excludes_disabled | 真证 | |
| 042 | 整行替换非键级合并 | config_override_replaces_wholesale | 真证 | 与 002 同断言 |
| 043 | env 缺省表达式映射 | env_default_chain_matches_dsh_semantics | 真证 | 与 021 同断言 |
| 044 | 三层优先序 | layered_three_layer_precedence_and_no_override | 真证 | |
| 045 | 已设名不被覆盖 | 同上 | 真证 | 进程空值仍算已设 |
| 046 | 原子拒绝 | layered_atomic_rejection_applies_neither_file | 真证 | |
| 047 | 读错误跳层 | layer_missing_file_is_silent_and_read_error_warns_then_skips | 真证 | |
| 048 | 专名大小写 | bootstrap_names_and_prefixes_case_insensitive | 真证 | |
| 049 | cwd=home 去重 | layered_cwd_home_dedup_reads_directory_once | 真证 | |
| 050 | parseEnv 方言 | parser_matches_node_parse_env_official_fixture | 真证 | 官方 fixture |
| 051 | 块标量 tag 形文本 | block_scalar_tag_shaped_text_mounts_verbatim | 真证 | |
| 052 | 引号多行 tag 形文本 | quoted_multiline_tag_shaped_text_mounts_verbatim | 真证 | |
| 053 | flow 式 fail-closed | flow_style_js_tag_is_rejected_fail_closed | 真证 | |
| 054 | 异形键 fail-closed | exotic_structural_key_js_tag_fails_closed | 真证 | |
| 055 | dump 内容行回环 | dump_content_js_shaped_lines_survive_round_trip | 真证 | |

## 五、集中性缺陷（共性病根的三个落点）

1. **42→1 冒烟矩阵**（021-062）：一个函数喂 42 个场景。注释声称反向断言未实现；触发场景无 dsh 锚点对照；归属仅单向；回环是内存级而 Given 是文件级。
2. **35 个"部分"的共性**：断言停在"行为可跑通"，没有追到 Then 的每个子句（回滚、逐字节、文案、类型名、可继续追加）。这些子句都在合约里写着，写测试时没有逐句对照。
3. **两个前置绑定 + 一个场景失真**（019/067/069）：给未实现的行为绑测试、给与 dsh 相反的场景绑实现——绑定映射被填满的诉求压过了"这条绑定现在是否该存在"的判断。

## 六、事故史

1. 42→1 文字游戏（用户抓出，见 §五.1）。
2. read.rs 测试模块丢失：clippy 清理代理截断 7 测试，提交 2172682 宣称"71 钉测"与事实不符——提交前未对照 per-file 测试清单。已恢复。
3. 调试探针 probe_fork_condition（println 零断言）一度进入测试区，删除于 2172682 之前。
4. 矩阵注释与代码不符（注释级撒谎），随 F1 拆分消灭。
5. 编写期夹具错误史（测试逮捕并当轮修复，过程错误留档）：surfaceOp/ignorable 层级 ×2、chain 缺 assistant 声明、cut-vs-marker 恒真误设、unseeded 消息前缀记错、delivery 夹具缺 sessionFormatVersion:4、fork boundary 期望错位 ×2。

## 七、绑定纪律（生效中，写入两份 bind 脚本头部）

1. 一条测试绑定多场景时，逐句核对断言覆盖每个场景 Then 全句；覆盖不全留 pending。
2. 场景 Given 点名的输入必须出现在测试夹具中，不得以"等价物"顶替。
3. 注释声称的断言与代码断言一一对应；审计按代码断言判定，注释无效。
4. 禁止 println/零断言探针进入任何提交。
5. 提交前对照 per-file `#[test]` 清单与绑定映射，数量与名称一致方可提交。
6. 绑定数 >2 的映射须先在本文件补记核验条目。
7. 场景 Then 含未实现模块行为时，不绑定（前置绑定禁止）。
8. 场景 Then 与 dsh 真值冲突时，先呈用户裁决合约勘误，不得绑定实现侧。

## 八、未绑定合约状态

其余 18 份合约 833 场景全部 pending，零绑定零验证。场景深度未逐条审计（同批生成器产出，预计存在与 SESSION 公式化场景同类问题），绑定时按 §七纪律 + §一方法执行，浅场景一并返工。

## 九、修复清单（F1-F20，全部完成；每项注明验证证据）

- [x] F1 矩阵拆 14 个 per-type 测试（session.rs `{type}_round_trips` ×14，短名，覆盖面在 doc 注释）：admission + dsh 字段集锚点 + 双向表面归属 + 文件级写读回环；42 场景经 bind-session-tests.py 1:1 重绑（spec 中矩阵选择器归零）。验证：cargo test -p fr-session 97 lib 全过；lifecycle 75 passed / 0 failed。
- [x] F2 RLIMIT_FSIZE 注入 append 回滚（crates/fr-session/tests/append_rollback.rs，独立测试进程防进程级 limit 并行干扰）：EFBIG 上抛 + committed 字节复原；[016] 重绑登记。验证：cargo test -p fr-session 1 passed。
- [x] F3 [012] 重绑 header_round_trips_through_the_logical_shape。验证：spec Test 行 + lifecycle 该场景 passed。
- [x] F4 derive 缓存同状态双 derive 深相等（derive_messages_skips_empty... 测试内）。验证：测试通过。
- [x] F5 fork 扩展记录改 approval/asked + tool/ptc-dispatch（read.rs fork_seed_round_trips...）。验证：测试通过，ignorable 标记存活断言。
- [x] F6 plugin_record 补 surface_nodes 空断言。验证：assert_eq!(surface_nodes(), []) 在测试内。
- [x] F7 两份 bind 脚本写死 §七纪律头（scripts/bind-session-tests.py、bind-config-tests.py docstring 八条全录）。验证：python 语法过、两脚本幂等运行通过。
- [x] F8 修复后四关 + lifecycle + 本文件逐项更新。验证：fmt PASS / clippy workspace 0 警告 / cargo test --workspace 254 passed 0 failed / cargo doc 0 / KLL 三门禁 0 errors / SESSION lifecycle 75 passed 0 failed 27 skipped。
- [x] F9 [014] 新测试 roles_and_blocks_round_trip：5 角色 × 5 通用块 + developer 专属 2 块 = 27 个合法组合文件级往返 + 越权 tool-addition 拒（dsh 真值：tool-change 仅 developer 合法；场景数字面 35 与 dsh 语义冲突处按测试注释如实记录）。
- [x] F10 [017] 合并测试 illegal_replace_is_rejected（遗漏遮蔽 + assistant 携带两拒绝）重绑。验证：surface.rs 单测 + spec Test 行。
- [x] F11 [019] 撤回 pending_req_fr_session_two_level_abort_codes。验证：spec 行 + lifecycle skipped。
- [x] F12 [020] 文件级折叠回环（framing.rs 测试尾部）：[[0,2]] 落盘 + 读回展开 [0,1,2]。
- [x] F13 [067] 撤回 pending_req_fr_session_tool_gate。验证：spec 行 + lifecycle skipped。
- [x] F14 [068] 修复后可继续追加（read.rs zstd 撕裂测试尾部）：repair + 续写新 turn + 全量读回。
- [x] F15 [069] 用户终裁 **B 案**（2026-10-23"可以 修改 PRD 19.2"）：场景保持原文「一致则采纳，不一致则报错拒绝」；实现偏离 dsh 拒发语义——materialize 前置守卫与 link EEXIST 竞态回退两处逐字节比对，一致采纳（幂等 no-op）、不一致拒绝（"divergent log already exists"）；登记 PRD 19.2 条 16 + 决策 30；钉测 republishing_identical_log_adopts_and_divergent_refuses 两臂断言并重绑。初判 A 案（常设 1:1 规则）被用户改裁，以此行记录为准。
- [x] F16 [025] CLI 测试扩为两 dump（fr/tests/dump_cli.rs dump_config_and_schema_generated_from_real_assembly）重绑；fr-config 数据面单测改名 composed_layers_agree_between_dump_and_schema_projection 防选择器重名。
- [x] F17 [037] diagnostics stderr 格式：新 fr_schema::dump::schema_diagnostic_line（括号/无括号两形态单测逐字钉死），fr/src/main.rs 接线，经 fr-config 再导出。
- [x] F18 [003] fork 测试补 forked 文案（FORKED_NOT_STARTED + TOOL_NOT_STARTED + is_error）断言。
- [x] F19 [009] 补 tool/ptc-dispatch-start 记录（-start 与结算记录同测）。
- [x] F20 [010] 补 from_seed 重放合法断言（修复后日志过构造器校验）。
- [x] 附带：row_admission_defers_ignorable_unknown_developer_rows 的 assert!(is_err()) 弱断言改为钉死结构化拒绝文案（"developer message requires id, role, content"），同测内死代码清掉。

## 十、PROMPT 绑定审计（切片 8 批 3，2026-10-28）

47 场景：46 绑真实选择器、1 留 pending。逐映射核验（纪律七条全程适用）：

- **32 项表值场景 → `orders_tables_match_the_dsh_values`（src/verify.rs）**：Q90-A 用户裁决（表值场景绑少量全表钉测）。该测试逐项断言 SECTION_ORDERS 32 项与 CONTEXT_ORDERS 7 项的完整数值表（源序），每场景的 Then「序值与 dsh index.ts:131 全表一致」由全表断言覆盖；`--check` 钉测（`generated_constants_match_the_dsh_sources`）对 dsh 源再钉一层（生成器漂移检测）。注意：该全表测试首版落在 src/orders.rs 触发 extract-prompts --check 漂移（生成器独占该文件），移居 src/verify.rs lib 测试（lifecycle 测试发现只达 lib 目标——集成二进制选择器零匹配；兼免 checkout 常开孪生）。
- **`提示词常量与 dsh 源逐字一致`/`plan-mode 文案与 base patch 逐字` → `generated_constants_match_the_dsh_sources`**：两场景 Then 均为「逐字一致」，该测试跑 `extract-prompts --check` 对全部生成常量（27 文本常量含 PLAN_MODE 六段与 base patch maxBytes）做 unified diff 漂移检测，任一常量偏离 dsh 源即 fail（Q89-A：FR_DSH_SOURCE 缺席即 fail 带指引——环境门槛是设计行为）。
- **`项目指令进入 agent-instructions`/`注入为 user 消息 system-reminder 帧` → `compose_emits_the_baseline_frame`**：后者断言 content 含 guidance 文本 + 首行 `Instructions from: AGENTS.md` + `<system-reminder>` 帧三处 + source.baseline=true + changes 非空（批 3 补首行断言）；「user 消息而非 system section」由 InstructionMessage 形态（content blocks + agent-instructions source）证。前场景 Then（内容进入 agent-instructions）同断言覆盖。
- **多条款组合测试五件（本批新增，每件单测试断言其场景 Then 全部条款）**：`interpolation_and_tool_order_recompose_the_assembly`（变量替换为运行时值 + 工具按 toolOrder 重排+rest 插入）、`equal_orders_and_unlisted_tools_sort_deterministically`（同 order 按码元序 + 未列字典序插 rest 位）、`loader_enforces_size_budget_dedup_and_root_markers`（超限整文件跳过 + maxBytes 截断恰好适配 + 同组去重保最早 + projectRoot 向上找 .git）、`complete_conflict_and_refresh_context_only`（双 complete 拒 + waterfall 后恢复唯一 + refresh 只重跑 context）、`touched_changes_reinject_and_deletions_remove`（Set→touched 改写 Replace/Updated 文案→touched 删除 Remove 三段生命周期，surface 播种前次变更+dsh state 语义）。
- **单映射**：`身份句默认渲染`→constructor_registers_identity_and_both_personas（断言 identity 节在序+文本==HARNESS_IDENTITY_TEXT+序值 -1000；常量逐字由 brand 钉测再钉）；`身份句可关闭与前缀`→constructor_omits_identity_when_disabled（断言仅剩两节+前缀居首=原身份句位）；`无 AGENTS.md 不产生空 section`→compose_without_instructions_returns_none；`同序…` 与 `变量插值…` 见组合件；`interpolate false 保留字面`→interpolate_false_keeps_literal_text。
- **留 pending（1）**：`working-directory context 跟随 cwd`——WORKING_DIRECTORY context 的注册者是 working-directory 插件（dsh working-directory:90），M1 当前无该 crate（Phase 18 装配）；CONTEXT_ORDERS 表值半边已由全表钉测覆盖，行为半边（跟随 cwd）无证明测试，纪律第 7 条不绑。
- 夹具校准自纠三（loader 组合件）：首版全局/项目同内容跨组去重前提错（组=目录非候选名，改同目录 AGENTS/CLAUDE 孪生）；预算未计 INTRO 262 字节与 system-reminder 帧开闭行（全量=344，预算 340 方入截断腿且 truncated 非空）；overcap 阈值须同时满足三类文件（孪生 40≤48<local 64）。

## 十一、16c 批 2 绑定审计（todo_write + 六组键，2026-10-30）

TOOLS spec todo_write 场景组 10 条：9 绑真实选择器、1 改写否定后绑定（Q16b-5A 判例）；CONFIG spec 六组键场景 20 条全绑。

- **8 条 schema/越界场景（调度与呈现/参数越界/todos·content·status 各形状+约束）→ `todo_write_registration_matches_the_frozen_catalog`**（fr-tools-builtin verify.rs，bash 11 场景判例同形）：该测试断言 ①组合 description(true)==catalog 冻结常量（逐字节）+false 变体=HEAD+SINGLE+TAIL 三段拼装（段常量经脚本从 dsh 源抽取，--check 钉测漂移检测）②parameters==catalog 冻结 JSON 表（逐字节）——形状/约束/越界三族场景的 Then（名称类型按目录行/required 默认枚举按目录行并冻结对照/校验失败不执行）由冻结表断言覆盖 ③输出 contract 三面（properties 序 todos,counts/counts 键序 pending,inProgress,completed/status enum 表）④调度面（注册行无 isConcurrencySafe=fail-closed exclusive、presentCall 端点在位、presentCall kind=='other'=presentation 族 other）。
- **`todo_write 说明 section 注册缺席` → `prompt_sections_pin_the_seven_tools`**（Q16c 批 0 判例执行项，Q16b-5A 同形）：场景改写为否定（标题加「缺席」，Then 改「工具 todo_write 无说明 section（dsh 真源 tool-todo 不注入 systemPrompt）；注册表恰七条 tool:* section 且 order 位于 1000-3000」）；钉测扩否定臂 `sections.iter().all(|(name,_,_)| !name.contains("todo"))` + len==7 + 1000-3000 带断言（原判例测试）。
- **`todo_write 行为 1` → `execute_appends_and_counts_and_refuses_without_an_agent`**：该测试断言 session 持有状态（append 记录 id/type/data 三元组逐字）+并行臂（true 域双 in_progress 成功且 counts.inProgress==2）+严格臂（false 域双 in_progress 拒绝 `invalid todos: at most one task may be in_progress (got 2)` 逐字）+agent 缺席拒绝+计数字段（wire 键 inProgress 协议豁免）——场景 Then 三子句全覆盖。
- **CONFIG 六组键 20 条 → 五件组钉测**（fr-schema registry.rs，每组一测断言该组全部键的默认+约束+投影面）：jobs-local 8 条→`shell_config_pins_jobs_local_group`（4 键默认投影+min/max/整数面+未声明键拒绝+空配置按缺省通过）；schedule 4 条→`builtin_config_pins_delivery_history_group`（30/200 默认+3650/10000 上界+边界值通过臂）；tool-jobs 6 条→`builtin_config_pins_tool_jobs_group`（30000/600000/wakeup 默认投影+min 拒零+枚举拒他词+可选 max-consecutive-wakes 缺席通过/零拒绝）；tool-todo 2 条→`builtin_config_pins_todo_switch`（required 缺席拒+双布尔臂+类型拒）；goal/tool-goal 键无独立 CONFIG 场景（行为面在 TOOLS spec :997，随批 3 绑）→ 其声明由 `builtin_config_pins_goal_and_threshold_groups` 预钉（256/3 默认+整数面+类型臂）。约束文本面：fr-schema 校验文案（below minimum/above maximum/expected integer/value not in candidates/missing required key）为 fr 自有面（dsh schemastery 文案非协议层，不移植）——如实档载。
- **双源漂移钉测（附带）**：fr-shell `registry_config_defaults_match_the_declared_schema`（baked RegistryConfig 缺省==fr-schema fr-shell 声明投影，跨 crate 等值钉测判例同形）。

## 十二、16c 批 3 绑定审计（goal 域三工具 + tool:goal section，2026-10-30）

TOOLS spec goal 场景组 28 条全绑真实测试（create_goal 8 + get_goal 4 + update_goal 16）。

- **25 条 schema/调度/越界场景 → `goal_registrations_match_the_frozen_catalog`**（fr-tools-builtin verify.rs，Q97-A 全 schema 钉测判例，todo_write 同形）：该测试断言 ①三 description=catalog 冻结常量（GET_GOAL/UPDATE_GOAL 逐字节 + CREATE_GOAL 前缀锚）②三参数表==catalog 冻结 JSON（逐字节）——形状/约束/越界三族场景的 Then 由冻结表覆盖 ③create 表 required==[objective]+max_goal_rounds 类型行 ④update 表 action enum==UPDATE_ACTIONS 表序+required 三元组 ⑤输出 contract（oneOf 二臂 null/plain、goal 七键序、phase enum、activation enum）⑥调度面（三注册行无 isConcurrencySafe=exclusive、无 presentResult/presentationMeta、presentCall 端点在位）⑦呈现族（get=read、create/update=other）。
- **3 条说明 section 场景（create/get/update_goal 说明 section 注册）→ `goal_section_composes_over_the_extracted_template`**（一测多场景判例=bash 11 场景同形）：该测试断言 ①组合文本==HEAD+3+TAIL（段常量经脚本 extract_goal_section_segments 从 dsh tool-goal 源 guidance() 模板抽取，${blockedAfter} 占位两侧分段，--check 钉测漂移检测）②文本首尾锚（create_goal may infer…/…is not blocked.）③3 consecutive goal rounds 内嵌臂 ④唯一 tool:goal section+order 2400（TOOL_GOAL）——三场景的 Then（由工具插件注册/order 位于 1000-3000/文本从 catalog 逐字抽取）覆盖。
  - 源扩充备案：extract_goal_section_segments 抽取源=packages/goal/tool-goal/src/index.ts（批 3 裁决 A 判例同形的 TS 工具源抽取，动态文本参数化=计划 {{blocked_after}} 模板条款）。
- **`create_goal 行为 1` → `create_flow_commits_over_the_human_turn`**：goal_tools flow_tests——直人 turn 授权门（authority 拒绝族=独立 authority_fences 测试覆盖）+objective 归一+armed 视图+durable goal/change 落日志（operation create 锚）+同 turn 二次 create GOAL_ALREADY_EXISTS 拒绝。
- **`get_goal 行为 1` → `get_flow_reads_the_current_goal`**：读当前 goal 含 id/revision/roundsStarted，无 goal 时 {goal:null}。
- **`update_goal 行为 1` → `update_flow_pins_the_action_families`**：edit/pause/resume 直人权威+edit 带 blocked_reason 拒+pause 带替换字段拒（joined 文本逐字）+resume-paused GOAL_TOOL_RESUME_PAUSED+complete 落终相 disarmed+blocked 缺 reason 拒+complete 带 reason 拒。blocked 阈值臂（goal-round 权威 roundsStarted<3 拒）由 `blocked_threshold_binds_only_the_goal_round_authority` 独立覆盖（场景 Then 第二子句的臂锚；authority 谓词纯函数合成测=Q16c-2A 条款）。
- **选择器勘误（本批顺手修）**：批 2 将 sections 钉测改名 prompt_sections_pin_the_seven_tools → 本批扩至八节改名 prompt_sections_pin_the_eight_tools，spec 内 9 处既有选择器引用同步修正（7 实节场景+read_image/todo_write 两缺席否定场景）——lifecycle 复跑证实 9 场景由 skip 转 pass。
- **M1 结构性缺席档载（批 0 裁决执行，16a jobs_local 判例同形）**：agents registry 身份臂（dsh assertLive/roots()/currentInitiator）无 M1 对应物=mutation fence 收敛到会话 id 串；goal-round 权威与 deferContext wrapup 臂 M1 不可达（round 产生机不属本切片）——wrapup 渲染为纯函数（`wrapup_blocks_pin_both_terminal_shapes` 合成钉测）；goal/changed+goal/activation-changed emit 无 M1 消费者=落弃档载（Phase 18 driver 接线时随其 spec 绑定）。激活机=进程内 per-session 状态+commit 边沿（append 回执 seq 诚实实现 dsh pendingActivation offset 校验，错位臂=防御死臂档载）。

## 十三、16c 批 4 绑定审计（jobs 域三工具 + tool:jobs section + 完成通知机，2026-10-31）

TOOLS spec jobs 场景组 21 条全绑真实测试（job_output 10 + job_list 4 + job_kill 7）。

- **16 条 schema/调度/越界场景 → `job_registrations_match_the_frozen_catalog`**（fr-tools-builtin verify.rs，Q97-A 全 schema 钉测判例，goal 同形）：该测试断言 ①三 description=catalog 冻结常量（逐字节：JOB_OUTPUT/JOB_LIST/JOB_KILL）②三参数表==catalog 冻结 JSON（逐字节）——形状/约束/越界三族场景的 Then 由冻结表覆盖 ③output 表 required==[job_id]+wait boolean+timeout_ms number 行、kill 表 required==[job_id] 且无 wait 行、list 表空 properties ④共享投影行七键序（id,kind,label,status,detail,startedAt,finishedAt）+终态五枚举 ⑤三输出 contract（output text/job required、list array items、kill outcome 双枚举）⑥调度面（三注册行无 isConcurrencySafe=exclusive、无 presentResult/presentationMeta、execute 端点在位）⑦呈现族（output/list=read、kill=execute+rawInput 两具名控制）。
- **3 条说明 section 场景（job_output/job_list/job_kill 说明 section 注册）→ `jobs_section_pins_the_extracted_text`**（一测三场景判例）：该测试断言 ①唯一 tool:jobs section（dsh 三控制共节）+order 1600（TOOL_JOBS）②组合文本==JOBS_SECTION_TEXT 冻结常量（脚本 extract_section_text 从 dsh tool-jobs apply() 的 section 调用抽取，静态文本无模板，--check 钉测漂移检测）③首尾锚（Track every background job id…/…job_kill jobs that stopped mattering.）+中段 wait:true 短语锚——三场景的 Then 覆盖。
- **`job_list 行为 1` + `job_output 行为 1` → `output_and_list_bodies_drive_the_registry_faces`**：job_tools 流测——output 体走有界 wait（timeout_ms 900000 钳至 BAKED_MAX_WAIT_TIMEOUT_MS 600000 逐值断言）+read 投影（text/job 两键）；list 体投影可见作业（owner 剥离）。wait 超时留 job 运行语义=fr-shell registry.wait 到期返回 running view（jobs_local 钉测族既有）+ awaited 钉测新增（见下）。
- **通知机 crate 钉测（无独立 spec 场景=实现内行为，Q16c-1A liveness 骑此组）**：`completion_notice_ladder_walks_every_rung`（complete/fixed/compact/recovery/retain-head 五梯逐字节；recovery 臂=长 id 推 compact 过帽的结构性可达）+`completion_notice_fixed_rung_retains_the_detail_head`（头保留段+omitted+action 恰耗 80 帽）+`fit_with_suffix_bounds_the_rendered_content`（三臂含 omitted 标记尾保留）+`summary_and_retainers_bound_like_the_dsh_helpers`（120 UTF-16 单位帽+省略号+头/尾保留 UTF-8 边界）+`delivery_walks_the_wakeup_inject_and_budget_arms`（wakeup→followup、预算耗尽→inject、user 源重置→followup 复原、quiet 恒 inject）+`kill_body_walks_the_model_kill_ledger`（先验登记/requested 保留/空 id 拒逐字）+`notice_message_carries_the_source_and_form`（tool-jobs/notice/summary 120 帽+全文行）+`config_validations_pin_the_refusal_texts`（两装配校验文案逐字，baked 值恒过=纯函数合成测判例）+`public_job_projects_the_dsh_key_order_and_detail`+`read_body_seams_delta_and_result`+`delta_renders_stderr_and_the_loss_notice`+`renders_pin_the_words`+`presentations_pin_the_three_titles`。
- **跨切片载体钉测（fr-shell）**：`settlement_announces_the_hub_payload_for_owned_jobs`（{type:'settled',job,cause,awaited} 形状逐键+owned 才发）+`awaited_rides_live_waiter_registration`（活等待者→awaited true、无等待者→false）——dsh hub 腿的 fr emit 载体（fr-llm emit 判例）。
- **选择器勘误（本批顺手修）**：批 3 将 sections 钉测改名 prompt_sections_pin_the_eight_tools → 本批扩至九节改名 prompt_sections_pin_the_nine_tools，spec 内 9 处既有引用同步修正——lifecycle 复跑证实 TOOLS 156/0/252（135→156=+21 jobs 场景，0 failed；252 skip=16d/16e/16f 未实现组 pending 态按设计）。
- **M1 结构性档载（批 0+Q16c-1A 判例族）**：①killedByModel 'removed' 清理臂：fr 无内核 removed 事件（无进程内 hub）→清理骑 settled 送达，条目寿命≤进程；②owner 缺席臂：owner=caller 会话（M1 结构事实），teardown settlement cause=teardown 跳过，worker require 失败=同形 fail-closed；③killedByModel 先验登记=跨插件竞速修正（dsh 单线程 add-after-kill 不可复制，可观察契约不变）；④visibleOutputLimit 现场 list 查询（dsh WeakMap 快照臂=settled job 留表且帽不变，行为等价）；⑤status 查询→投递 TOCTOU（跨插件异步 vs dsh 单线程原子；followup 恒带 wake=idle 臂安全）；⑥装配序契约：fr-agent-loop grant("builtin-tools","agent") 要求 builtin-tools 先提交（fr-shell grant("tools",…) 同族，assembler 责任）；⑦InboxClaimedPayload 增 sessionId=fr 载体诚实序列化（dsh 载荷携 Agent 对象引用）；⑧dsh logger-warn 全落弃（fr-shell teardown 判例）。

## 十四、16c 批 5 绑定审计（schedule 域四工具 + fr-storage 接线 + service + runtime 投递，2026-10-31）

TOOLS spec schedule 场景组 24 条全绑真实测试（schedule_create 8 + schedule_delete 6 + schedule_list 4 + schedule_update 6）。

- **16 条 schema/调度/越界场景 → `schedule_registrations_match_the_frozen_catalog`**（fr-tools-builtin verify.rs，Q97-A 全 schema 钉测判例，goal/jobs 同形）：该测试断言 ①四 description=catalog 冻结常量（CREATE/LIST/DELETE 逐字节 + UPDATE 前缀锚）②四参数表==catalog 冻结 JSON（逐字节）——形状/约束/越界三族场景的 Then 由冻结表覆盖 ③create 表 required==[prompt,title]+六选择器行齐+title 描述含 at most 120 characters④update 表 required==[id] 且无 after_seconds 行（改相对延迟须新建的 schema 面）⑤输出 contract：四 oneOf 尾九码错误 union（invalid_prompt 首/internal_error 尾）+视图 union 六规则变体（after 首臂 kind/afterSeconds+state 双枚举+deliveryMode const host）+delete 双非变更臂（deleted const true/schedule_not_found）⑥调度面（四注册行无 isConcurrencySafe=exclusive、无 presentResult/presentationMeta、execute 端点在位）⑦呈现族（list=read、其余 other）。
- **4 条说明 section 场景（四工具说明 section 注册）→ 批 0 已裁「五 section 场景改否定（Q16b-5A 判例）」本批执行**：四场景标题加「缺席」、Then 改「无工具 <name> 的说明 section（dsh 真源 tool-schedule 不注入 systemPrompt）；注册表恰九条 tool:* section 且 order 位于 1000-3000」，绑定 `prompt_sections_pin_the_nine_tools`（该测试扩 schedule 缺席断言+缺席判例注记，section 计数保持九——dsh tool-schedule 的 apply() 只注册四工具，无 section 调用=码面勘察实锤）。
- **4 条行为 1 场景 → `the_management_flows_drive_the_storage_rows`**（service 流测伞，判例=jobs 行为伞测）：①create 行为：at 本地重叠取较早（America/New_York 2030-11-03 01:30 → 05:30Z）+spring-forward gap 拒（2031-03-09 02:30 → The local at time does not exist…逐字）+管理走 storage domain（put 行落表+list 投影）+宕机补最近一次（resolve_every_occurrence +90m30s → 01:00Z 最新拍，不枚举积压）②delete 行为：活动行 deleted:true+二次 schedule_not_found（不撤回已入队=无撤回机制的结构事实）③list 行为：session 过滤（s1 有行/s2 空）④update 行为：原地改保留 id+内容替换 updated:true+陈旧 expected→schedule_conflict 不变 mutation+every_seconds 改动按保存时刻重对齐（change 包装 kind every → 17:48:40Z）+after_seconds 入 update→invalid_selector（相对延迟须新建）。
- **fr 载体 crate 钉测（无独立 spec 场景=实现内行为，Q16c-4A liveness 骑此组）**：域层 `the_four_digit_bounds_round_trip_through_jiff`（Hinnant civil_from_days 与 jiff 对拍+两界常量往返）+`the_calendar_layer_agrees_with_jiff_and_the_zone_gates`（UTC 特判/Asia/Shanghai/三拒绝码逐字）+`the_at_grammar_pins_the_offset_and_gap_arms`（Z/fraction+offset/-00:00 拒/假日期拒/gap 拒/overlap earlier）+`the_future_gate_pins_the_range_and_not_future_arms`+`the_title_arms_pin_the_dsh_texts`（UTF-16 帽+BMP）；occurrences `the_cron_dialect_pins_the_canonical_forms`（canonical 编码 5-35/30 最短拼写+Sunday 7→0 折叠+star 旗保留+DOM/DOW OR/AND 语义+五字段拒绝）+`the_every_resolver_skips_the_backlog_and_exhausts`+`the_daily_resolver_walks_the_local_calendar`+`the_weekly_resolver_selects_the_next_weekday`+`the_cron_resolver_walks_to_the_next_minute`；service `the_subagent_refusals_pin_their_codes`（拒绝臂在位=批 0 判例执行项）+`the_delivery_append_prunes_and_flags`（floor=新回执时刻+双旗演进）+`the_task_decode_pins_the_refinements`（lastDelivery===最新回执+messageId 唯一）。
- **装配面**：descriptor inject 增 storage-domain（两相 open→逐行 task 校验→key≠id 先抛后拒→commit/refuse，缺文件=空域）；fr-wire 新增 services::storage_domain 词汇模块（12 方法常量同 fr-storage owner 面）；方法号 schedule 四工具 113-124、describe 70→82；runtime 线程=plugin-owned（teardown join，notice worker 判例）+RuntimeSignal Condvar deadline wait；CONFIG 面零工作（4 场景批 2 已绑 builtin_config_pins_delivery_history_group）。
- **M1 结构性档载（批 0 判例族）**：①遗留 fold 面全档（decodeScheduleChange/foldScheduleEvents/applyScheduleChanges/dispatchedRecord/allocateScheduleId/legacy 三记录形）：dsh Host create 不写 schedule/change 会话事件+fr 无 session/created 内核事件→结构性不可达（fr-wire SCHEDULE_CHANGE 常量已在=词汇完备）；②delivery-history 分页面（deliveryHistoryPage+service history）M1 无消费者；③workspace/session-activity+session-stop 归档 admission：M1 无 workspace 插件；④resolveAgent 会话恢复臂：fr 无 session-controller，M1 投递不恢复死会话（followup/flush require 失败=owner 缺席臂族），恢复后重滤 admitted（墙钟回滚防护）随恢复面同档载；⑤投递确认臂 followup→flush（METHOD_SESSION_FLUSH）：dsh followup 同步追加 inbox splice（runtime.ts:122 确证）vs fr 信箱异步=消息落日志时序差，批 4 TOCTOU 档载同族；⑥delegation depth 生产装配恒 0（拒绝臂在位+纯函数钉测，Phase 18 registry 接线）；⑦schedule/changed emit 空 JSON 载荷（dsh 无参事件）；⑧create 取消 signal 臂（fr 工具框架无取消面）。
- **批内顺带修复**：①fr-shell jobs_local wait 的 stale expect（significant_drop_tightening 因依赖图变化不再触发，意图注记保留文档注释=死注解移除非压制）；②fr-wire schedule/change 事件常量批 2 已在（本批零改）。

## 十五、16e 批 3b 绑定审计（terminal 六工具 + persistent 对 + 双 config 组，2026-11-01）

TOOLS spec 57 条 + CONFIG spec 12 条全绑真实测试。

- **合同勘误（Q16e-3b-A 用户裁决 2026-11-01）**：persistent-bash/persistent-pwsh「说明 section 注册」两场景改否定（判例族 Q16b-5A/Q16c/Q16d-4A 同款）：标题加「缺席」、Then 改「工具 persistent bash 无说明 section（dsh 真源 tool-bash-persistent 不注入 systemPrompt）；注册表恰十条 tool:* section 且 order 位于 1000-3000」（pwsh 同）——dsh 真源 rg 实锤 `tool-bash-persistent/index.ts`/`tool-pwsh-persistent/index.ts` 零 systemPrompt/section 命中；fr 注册行与 dsh 同形（无 section）。
- **42 条 schema/调度/越界/形状/约束场景 → `terminal_family_pins_the_catalog_tables`**（fr-tools-builtin schema.rs，Q97-A 判例，jobs/goal/schedule 同形；本批扩件）：该测试断言 ①六工具+persistent 对参数行面（required/description/enum/行数）②八参数表==catalog 冻结 JSON 逐字节（frozen comparison 条款；send true 变体载 run_in_background）③调度面（八注册行无 isConcurrencySafe=exclusive、execute 端点在位、presentCall 在位）④部分脸面（七行无 presentResult/无 output.presentationMeta；send 全脸 presentResult+presentationMeta 在位）⑤呈现族（open/signal=execute 卡、send 前台 terminal 卡/后台 generic+execute、read=read、close=delete、list=read、persistent=terminal 卡）。
- **6 条说明 section 场景（terminal 六工具说明 section 注册）→ `pty_section_registers_only_when_enabled`**（fr-tools-builtin plugin_shell.rs 新钉测）：断言 ①baked 默认表（gate off）无 tool:pty 行 ②启用面（prompt_sections_with(true)）恰 11 节 ③tool:pty order 1700（dsh TOOL_PTY）④文本首尾锚（Use a terminal session only when…/…does not prove the foreground command exited.，PTY_SECTION_TEXT 脚本抽取冻结）。opt-in 家族的 section 场景按启用面读（与形状/约束场景同读法）。
- **`persistent shell 需 opt-in` → `baked_bundle_leaves_the_terminal_family_unregistered`**（terminal_tools.rs 新钉测，sre 判例同形）：gate 谓词 terminal_tools_registered()==false=默认装配无八行（含 persistent bash/pwsh）的执法点实锤。
- **4 条行为 1 场景**：terminal_send → `send_body_runs_both_arms`（前台 start_send→send_wait 切片循环至 settled+后台 3010 载体臂）；terminal_signal → `signal_foreground_fences_shell_sigkill_and_delivers_int`（fr-shell terminal.rs，shell SIGKILL 拒绝文案逐字+SIGINT 送达）；terminal_close → `terminate_ladder_clears_the_descendant_tree`（fr-shell terminal.rs，owned 进程树消亡等待）；persistent-bash → `one_command_runs_the_marker_loop`（persistent.rs，marker 循环+shell 复用 cwd/env 保持）。
- **CONFIG 12 条 → fr-schema 组钉测**（bind-config-tests.py 增 12 对，16c 批 2 判例同款）：terminal-bash backendType/shellDialect 四场景 → `shell_config_pins_terminal_bash_group`（16 键整面默认+约束+封闭面）；persistent 对六场景 + tool-terminal enableRunInBackground 两场景 → `builtin_config_pins_terminal_tool_group`（merged persistent 4 键+tool-terminal 2 键）。
- **测试基线**：fr-tools-builtin 251→253（+bake 钉测+pty section 钉测）；家族钉测 167 行 #[expect(too_many_lines)]（section 钉测判例同款 reason）；顺带修前批两处 fmt 偏差（persistent.rs filter 链、service.rs 签名换行）。
- **lifecycle 判例确认**：TOOLS/CONFIG lifecycle 须 FR_DSH_SOURCE（catalog 钉测按设计缺席报错，CLAUDE.md 既有档载同款）；TOOLS 284/0/124（124 skip=16f 未实现组 pending 态）、CONFIG 114/0/205（未实现 CLI 面 pending 态）——随 16f 及后续里程碑转绿。
- **M1 结构性缺席档载（批 0 判例族）**：①terminal_send 前台臂 dsh exec.signal 中止传播：dsh exec.signal 在 step 中止时携带 wire 无载体档（fr exec.signal wire 面无该载体字段）→切片 4 前档载；②terminal open/send 的 dsh `finalizeContent` 六名单已落 finalize_terminal_content+173 监听器（非缺席）；③persistent pwsh 行为场景无独立条目（bash 孪生覆盖，dsh 镜像实现）。

## 十六、16f 批 1 步⑤ 绑定审计（web 双工具集成收口，2026-11-01）

TOOLS spec 15 条 web 场景（8 个选择器）+ CONFIG spec 17 条 web 场景（10 个选择器）全绑真实测试。

- **装配裁定（用户 A 裁决 2026-11-01）**：web 七配置组进 fr-schema 以嵌套子对象落 fr-tools-builtin 行（tool-web/web/web-deepseek-api/web-fetch-http/web-search-deepseek/`web-search-exa`/`web-search-perplexity` 各一子对象，键名 dsh 原名转 kebab；16c-16e 旧组键保持平铺）。起因=tool-web search-timeout-ms 与 16d session-query 组同键（registry.rs:258，默认 30000）而 dsh base 给 tool-web 部署值 60000，平铺单行装不下两值；M1 运行时行为不受影响（两侧 baked 常量）。部署值 60000/deepseek-official/http 由 baked 常量承载（findings 2732 判例同款：baked 承载 dsh base 判断）。
- **CONFIG 17 条 → 3 钉测**（bind-config-tests.py 增 17 对，幂等复放）：①三默认值场景（web searchProvider/fetchProvider/tool-web searchTimeoutMs 60000）→ `baked_composition_pins_the_base_patch`（web_tools.rs，baked 组合=base patch 同构执法点）；②十四 默认/约束场景 → `builtin_config_pins_web_groups`/`builtin_config_pins_web_provider_groups`（fr-schema registry.rs 嵌套组声明面：七组键集/枚举/界/默认+嵌套投影+封闭面+约束 probe）。
- **TOOLS 15 条 → 7 钉测**：①web_search/web_fetch「调度与呈现」→ `web_registrations_pin_the_full_faces`（plugin_shell.rs：双注册行全脸=名称+catalog 逐字 description+参数/输出表+六面路由+parallel（isConcurrencySafe 严格 true）+baked 预算 timeoutMs+search/fetch 呈现卡 kind generic/search→web）；②「说明 section 注册」→ `web_sections_carry_the_variant_texts`（段表 2000/2100+双变体文案+禁用臂）；③「queries/url 形状/约束」×4 → `web_tools_pin_the_catalog_tables`（Q97-A 全 schema 钉测）；④「参数越界拒绝」→ `parse_args_pins_the_refusals`（search 拒绝族）/`fetch_presentation_pins_the_shapes`（fetch url 拒绝族）；⑤「行为 1」×2 → `execute_pins_single_and_merged_batches`/`fetch_execute_round_trips_the_value`（家族钉测判例同形：行为预算条款由 baked pin（60000/200000/开关 true）+注册面 pin（timeoutMs）+fr-schema 默认（30000 schema 默认）三面共同承载）；⑥「web_search provider 可切换」→ `selection_pins_the_configured_arms（web_seam.rs 执行时选择臂）。
- **段表扩展判例**：prompt_sections_with(terminals, web_search, web_fetch) 三门参数化；钉测改名 prompt_sections_pin_the_ten_tools→`prompt_sections_pin_the_twelve_tools`（12 节含 web 双行）+新钉测 web_sections_carry_the_variant_texts；pty 启用面 11→13 节。
- **describe 面 134→144**（web_search/web_fetch 各五面，seam 不占方法号 Q93-A 判例）；方法号 174-183 按 findings 2732 钉规划落位；BuiltinTools 增 web 运行时+双 provider 选择 id。
- **baked provider 注册判例**：build_web_runtime 注册六 provider（deepseek-official/deepseek-search-api/deepseek-fetch-api/http 全 base 行 + exa/perplexity 实现在场，available() 判据吸收缺凭证；baked 选择钉 deepseek-official/http 使 AMBIGUOUS 臂不可达——findings 2732「config 挂载即注册」判例）。
- **测试基线**：fr-tools-builtin 311→318（+baked pin+registration pin+web_sections），fr-schema 45→48（+web 组三钉测）；describe_methods 134→144。workspace 全测 rc=0。
- **lifecycle 基线（FR_DSH_SOURCE 下）**：TOOLS 297/0/111（111 skip 全=未落相位 pending：skill/lsp/working_directory/内省/subagent 族/run_code）；CONFIG 131/0/188（188 skip=未落 CLI 面 pending 态）——随后续里程碑转绿。web 15 场景零 skip 零 fail。
- **M1 结构性缺席档载**：①provider 凭证解析=激活时冻结（fr provider options 为构造期数据；dsh 为每操作 env 重读闭包——单点偏差，模块文档载）②build_web_runtime 的 dsh「config 挂载即注册」判例=fr 单 crate 的 baked gate+availability 判据合并。

## 十七、16f 批 2 步① 绑定审计（working_directory 全量 + PROMPT 唯一 pending 收口，2026-11-01）

TOOLS spec 6 条 wd 场景（5 个选择器）+ PROMPT spec 1 条 working-directory context 场景全绑真实测试；CONFIG 本步无新增场景（wd 无 config 组，dsh defaultDirectory 键无部署面）。

- **装配事实**：tool-working-directory 注册行=partial face（execute 184/render 185 双端点+无 present* 键+无 timeoutMs+无 isConcurrencySafe=exclusive/generic 默认）；baked 恒挂（base 同构 Q16f-F）。working-directory 服务全量腿（Q16a-5A 最小臂 A 的 16f 兑现）：set/commit/notice 两变体/context text 四腿全落；WorkingDirectories 增 FsDomain（fs_domain.resolve/process_path/stat=dsh ctx.fs 同构件，16a fsio::probe 腿换缝收编）+AgentInject seam（agent service 2 inject，job_tools send_agent_message 判例同构）；notice 消息=role user+uuid v4+单 text 块+source.kind working-directory（job_tools notice_message 判例同形）；inject 失败吞并=dsh warn-not-rollback（fr 无 logger 面档载）。
- **context 载体判例**：dsh assemble prepend listener+context text fn 二件→fr 单 textProvider 端点（METHOD_WORKING_DIRECTORY_CONTEXT_TEXT=906，ensure+取文本合一，组装期解析=等价可观察面）；spec=working-directory:current/order 100（WORKING_DIRECTORY 槽）/required true/interpolate false；register_working_directory_context_spec() 构造器+钉测分离（无 HostLink 可验）。
- **TOOLS 6 条 → 5 钉测**：①「调度与呈现」→ `working_directory_registration_pins_the_partial_face`（partial face 五缺席键断言）；②「参数越界拒绝」→ `parse_args_pins_the_shapes`（web 越界→parse 判例同形：non-string cd 拒绝）；③「说明 section 注册缺席」→ `prompt_sections_pin_the_twelve_tools`（12 节全表钉=缺席执法点）；④「cd 形状/约束」×2 → `working_directory_tools_pin_the_catalog_tables`（Q97-A 全 schema 钉：cd 行+cwd 输出行+两逐字文案）；⑤「行为 1」→ `set_leaves_the_process_and_origin_untouched`（进程 cwd 不动+header 不变=shell/进程隔离+origin 恒定条款执法点）。
- **PROMPT 1 条 → `context_tracks_the_working_directory`**（working_directory.rs：context_text(None)=空+set 后 context 反映新 cwd；bind-prompt-tests.py 增 1 对幂等复放，脚本头注「Deliberately left pending」判例同步勘误）；domain 腿 8 新测试（set/commit/notice 两变体/恢复腿 notice/同目录短路/notice 拒绝容纳/context 双臂/fold 保持）。
- **catalog 抽取扩源**：generate-tool-catalog.py 增 working_directory TOOLS 表项（kind none）+extract_working_directory_output_texts（cwd description 锚 description: 后单字面量——首版锚全行误捕 type 字面量，探针实证后修）；catalog_gen.rs 增 DESCRIPTION/PARAMETERS_JSON/CD_TEXT/CWD_TEXT 四常量，--check 幂等。
- **describe 面 144→147**（workingDirectory.execute/render/contextText 三行）；方法号 184/185/906 按批 2 设计钉分配；BuiltinTools 装配位零变更（directories 已在场；FsDomain 构造前移复用）。
- **测试基线**：fr-tools-builtin 318→325（+registration/context 两钉测+schema 钉测+domain 8 测试-tool 内 2）；workspace 全测 1609 rc=0；clippy -D warnings 全绿（本轮 12 起修尽：message move/redundant clone/doc backticks/too-long-paragraph）。
- **lifecycle 基线（FR_DSH_SOURCE 下）**：TOOLS **303/0/105**（+6 wd 场景转 pass）；PROMPT **47/0/0**（唯一 pending 收口，基线 46/0/1→47/0/0）；CONFIG 131/0/188 不变。零 fail。

## 十八、16f 批 2 步② 绑定审计（cordis_inspect 双工具，Q16f-B 空注册表诚实面，2026-11-01）

TOOLS spec 15 条 inspect 场景（6 个选择器）全绑真实测试；CONFIG 本步无新增场景。

- **诚实面判例（Q16f-B 裁决 A+PRD 19.2 条 27）**：InspectRegistry=空 provider 表恒无伪造；list 恒 `{"providers": []}`；query 双臂按 dsh 控制流走 provider lookup 优先——空表使 host/client 两臂均经 not-registered 文案拒绝（Host/Client 前缀逐字，inspect-registry.ts:129/180 锚）；no-connected-page 臂在空表下结构性不可达（dsh flow 次序=provider 检查先于页面检查）。baked gate=BAKED_CORDIS_INSPECT const false+编译期 const assert（sre 判例同形）；注册行函数在场（web-app/desktop 组合面）+注册臂 gated。
- **工具脸（tool-cordis index.ts 74 行+present.ts 全录）**：list `{}`/query 四行（platform enum host|client+provider/method req+input opt json）；output `{type:'json'}` 双件共享；render=单 text 块 JSON.stringify(value,null,2)（serde to_string_pretty 同构）；presentCall 双件（generic/read/List Cordis Inspect Providers+`Query Cordis {platform} {provider}.{method}`）；query execute=dsh 三名回显包络 {platform,provider,method,data}；requireAgent 文案逐字 `Cordis inspection requires an Agent-backed session`。注册行=partial face+presentCall 端点（无 presentResult/presentationMeta/timeoutMs/isConcurrencySafe）。
- **方法号 186-191**（list execute/render/presentCall 186-188+query 189-191）；describe 147→153（六行 cordis_inspect_*）。
- **TOOLS 15 条 → 5 钉测**：①「调度与呈现」×2 → `cordis_inspect_registrations_pin_the_rows_with_the_gate_off`（双行 pin+gate-off const assert+presentCall 路由+视图值双 assert——路由 vs 视图首版误绑已修）；②「越界拒绝」→ `execute_list_returns_the_empty_directory`/`parse_query_args_pins_the_rows`；③「section 缺席」×2 → `prompt_sections_pin_the_twelve_tools`；④「行为 1」→ `registry_stays_empty_and_refuses_honestly`（空表+双 not-registered 文案）；⑤「形状/约束」×8 → `cordis_inspect_tools_pin_the_catalog_tables`（Q97-A：query 四行+platform enum+input type json；首版顶层 required 数组断言=目录实为行内 required，探针后修）。
- **测试基线**：fr-tools-builtin 325→331（inspect 域 4+pin 3+schema pin 1-1 重复断言删）；workspace 1615 rc=0；clippy 全绿（unused param 下划线/const assert 判例/is_err 断言风格三处修）。
- **lifecycle 基线（FR_DSH_SOURCE 下）**：TOOLS **318/0/90**（+15 inspect 场景转 pass）；CONFIG 131/0/188；PROMPT 47/0/0。零 fail。

## 十九、16f 批 2 步③ 绑定审计（lsp 工具+config 组，2026-11-02）

TOOLS spec 6 条 lsp 场景（4 个选择器）+ CONFIG spec 6 条 dsh-tool-lsp 场景（3 个选择器）全绑真实测试；dsh-lsp-stdio servers 两场景结构性 pending（fr M1 无 lsp-stdio provider，audit 档载）。

- **诚实面判例（Q16f-B 族延伸+Q93-A）**：'lsp' 缝=fr-tools-builtin 内 LspRegistry 空 route 表（extension→provider；M1 无 lsp-stdio 注册者）→query 经 dsh 控制流（parse→agent/workspace ensure→extension 路由查找）落 `LSP_UNAVAILABLE` 结构化错误（LspError 名+code 载体，文案 `no LSP provider handles "{file_path}"` 逐字，lsp/src/index.ts:146 锚）；workspace 缺席文案 `the lsp tool requires a session workspace cwd`（LSP_WORKSPACE_REQUIRED）逐字；ensure 腿复用 working_directory 域（本步①域）。
- **工具脸（tool-lsp index.ts 245+render.ts 191 全录）**：四行参数表（operation enum/file_path/line/character req，one-based 校验逐字文案）+双臂 output oneOf（locations/hover+position/range 共享形）+render 族全移植（formatLocations 分组/省略 marker、formatHover、boundResult 三臂帽、renderUri file: 相对化——win32 驱动器臂=display-only 结构性缺席档载，fr M1 posix）+presentCall generic/search `LSP {op} {file}:{line}:{char}`+locations 聚焦；timeoutMs=BAKED_LSP_TIMEOUT_MS 60000。
- **section 判例**：prompt_sections 参数化重构——4 布尔门（typestate lint）折叠为 SectionGates{terminals, web: WebSection{None|SearchOnly|Both}, lsp}；lsp 臂 order 2200（TOOL_LSP 槽）+LSP_SECTION_TEXT（LSP_PROMPT_TEXT 常量抽取，generator 新 kind 分支）；baked off → twelve 不变。
- **config 组**：fr-schema 嵌套组 tool-lsp 三键（max-locations 100/max-result-chars 16000/timeout-ms 60000+上限 2147483647=MAX_TIMER_DELAY_MS）；钉测含默认投影（float 序）+Finite 比较判例+嵌套投影指针 /anyOf/0/properties/tool-lsp/anyOf/0/properties（批 1 判例两处再现）。
- **方法号 192-194**；describe 153→156（lsp.execute/render/presentCall）；BAKED_LSP const false+注册臂 gated+const assert（inspect 判例同形）。
- **TOOLS 6 条 → 4 钉测**：①「调度与呈现+section 注册」→ `lsp_registration_pins_the_row_with_the_gate_off`（行 pin+gate off+timeoutMs+段 2200/LSP_SECTION_TEXT+无段双臂）；②「越界拒绝」→ `lsp_parse_args_pins_the_refusals`（五拒绝+enum 文案；与 web_search 同名冲突改名判例）；③「operation 形状/约束」×2 → `lsp_tools_pin_the_catalog_tables`（Q97-A 四行+enum+双臂 union）；④「行为 1」→ `execute_refuses_unavailable_after_the_workspace_leg`（LSP_UNAVAILABLE 逐字+code+workspace 缺席臂；config 三默认由 baked 常量+fr-schema 默认双面承载，批 1 行为场景判例同构）。
- **CONFIG 6 条 → bind-config-tests.py +6 对** → `builtin_config_pins_tool_lsp_group`（三默认投影+kebab 键序+封闭面+timeout 上限）。
- **测试基线**：fr-tools-builtin 331→337（lsp 域 4+pin 2）；fr-schema 47→48；workspace 1622 rc=0；clippy 全绿（LspToolInput 死字段删=诚实面无消费方/SectionGates 结构体化/test struct 前置三修）。
- **lifecycle 基线（FR_DSH_SOURCE 下）**：TOOLS **324/0/84**（+6）；CONFIG **137/0/182**（+6）；PROMPT 47/0/0。零 fail。
- **M1 结构性缺席档载**：①dsh-lsp-stdio servers 两 CONFIG 场景 pending（fr 无 stdio provider，M1 不做 language-server 子进程管理=Q94-A 16 范围既裁）；②renderUri win32 驱动器臂缺席（无 Windows lane，Q99-B 判例族）。

## 二十、16f 批 2 步④ 绑定审计（load_workspace_dependencies，2026-11-02）

TOOLS spec 4 条 wsd 场景（4 个选择器）全绑真实测试；CONFIG 无新增场景（Q16f-E：baked 不挂不部署，config source 必填面随 opt-in 部署走，无 scenario 即无 fr-schema 组）。

- **Q16f-E 判例落地**：BAKED_WORKSPACE_DEPENDENCIES const false+注册臂 gated+const assert（inspect/lsp 判例同形）；BuiltinTools.wsd=Option（仅 opt-in 部署装配）；baked 装配 None（dsh 无 payload 部署同构=非偏差既裁）。
- **工具脸（tool-workspace-dependencies 322 行全录）**：manifest 校验族全移植（parse_primary_runtime：semver/平台枚举/架构枚举/pnpm 需 node/digest hex64/分布名版形/legacy components 归一化+numpy/pandas 冲突文案逐字）；read/alias（POSIX python3/python 符号链接族+invalid Python alias 文案）/copy（dereference+alias 排除）/resolve/install 全机（staging mkdtemp 同构+previous 回滚舞+link 探测拒绝文案+same-manifest 短路）；platform/arch 兼容门（process.arch→x64|arm64 映射）；路径解析双平台臂（win32 python.exe/Lib 臂文本保留）。
- **工具执行**：memoized preparation（失败清 memo=dsh `preparation = undefined` 臂）；`workspace dependencies: source and root must be absolute paths` 装配门逐字；参数形状门=cordis list 判例（`arguments must be an object`）；presentCall generic/read `Load workspace dependencies` 逐字；render pretty JSON。
- **方法号 195-197**；describe 156→159（workspace_dependencies 三行）。
- **TOOLS 4 条 → 4 钉测**：①「调度与呈现」→ `load_workspace_dependencies_registration_pins_the_row`（行 pin+gate off+card 值+装配门文案+四缺席键）；②「越界拒绝」→ `tool_gate_and_memo_faces`（形状门+失败 memo 清除双臂）；③「section 缺席」→ `prompt_sections_pin_the_twelve_tools`；④「行为 1」→ `resolve_and_install_round_trip`（真临时目录 payload：resolve 路径/别名校验+install 拷贝树+same-manifest 二次短路；staging 目录未创建缺陷当场修=dsh mkdtemp 建目录语义）。
- **测试基线**：fr-tools-builtin 337→342（wsd 域 3+schema pin 1+plugin pin 1）；workspace 1627 rc=0 ×2 连跑（首轮单发 1 失败=已知 loopback flake 族）；clippy 全绿（Eq derive/unwrap_or_else/map_or_else/作用域化 MutexGuard/字段文档/panics doc 七起修）。
- **lifecycle 基线（FR_DSH_SOURCE 下）**：TOOLS **328/0/80**（+4）；CONFIG 137/0/182；PROMPT 47/0/0。零 fail。
- **M1 结构性缺席档载**：①config source/root 面无 fr-schema 组（无 scenario=无绑定义务；opt-in 部署面随 M2+ 装配落地）②windows 载荷路径臂为文本解析面（fr 实跑 posix；无 Windows lane，Q99-B 判例族）。

## 二十一、16f 批 2 步⑤ 绑定审计（plugin_manager，2026-11-02）

TOOLS spec 22 条 plugin_manager 场景（12 个选择器）全绑真实测试；CONFIG 无新增场景（Q16f-A：dsh plugin-manager Config=pnpm 族在 fr 无载体不转键，无 config 即无 fr-schema 组）。

- **Q16f-A 判例落地**：BAKED_PLUGIN_MANAGER const false+注册臂 gated+const assert（inspect/lsp/wsd 判例同形）；PRD 19.2 条 29/30/31 三备案（磁盘面 rows 破缺+FR_PROFILE 事实/写面注释丢失/拒绝族 fr 自创文案+set_bundle 写载体）。
- **工具脸（tools.ts 159 行全录+types.ts/failure.ts/index.ts/patch.ts）**：10 参 schema 1:1（action req enum 8+九 opt 行）；output={type:'string'}+render 单 text 块（value=JSON.stringify 串）；presentCall generic `Manage profile plugins` list_/read 分叉+rawInput；审批前置=approve_escalation danger-full-access（justification 逐字，SeamApprover pub(crate) 化复用）；参数校验五文案逐字；ChangeResult/withNextStep 五臂+kind-over-code 优先级全结构；ERROR_STEPS 13 码/FAILURE_STEPS 8 kind/RESTART_STEPS 5 理由逐字（三处品牌词映射 fr）。
- **磁盘面（步⑤四问裁决①②）**：行源=profile patch+home patch 组合视图（insert 子行根提升+group 深先展平+按 id 末位胜者+有 name 成列）；set_plugin=patch.ts 同构写面减锚点（findLast 匹配/only-switch implied 删行/implied no-op/追加，serde_yaml_ng 重写）；set_bundle=profile.yml bundles 选择编辑（metadata 门=fr 无 bundle manifest 恒 not-bundle）；remove_bundle 恒 not-removable（空表流原样）；install/exemption 写=failed operation-error+fr 自创诊断；exemption 读=工具错误。方法号 198-200；describe 159→162。
- **TOOLS 22 条 → 5 钉测**：「调度与呈现」→`plugin_manager_registration_pins_the_row`（行 pin+gate off+string output+四缺席键+card 值）；「越界拒绝」→`argument_gates_carry_the_dsh_texts`（五门文案）；「section 缺席」→`prompt_sections_pin_the_twelve_tools`；18 条参数形状/约束→`plugin_manager_pins_the_catalog_table`（十行全形状+enum+description 非空+string output）；「行为 1」→`approval_gate_runs_before_any_file_touch`（审批先行+拒批零文件触）。
- **测试基线**：fr-tools-builtin 342→358（plugin_manager_tools 域 14+schema pin 1+plugin pin 1）；clippy 全绿（E0658 表达式位置属性/分页可选整数判定序/insert 根提升/name-less 胜者四起勘误当场修）。
- **M1 结构性缺席档载**：①FR_PROFILE 由 Phase 18 装配器设置（M1 无 boot=工具启用面恒 PROFILE_REQUIRED 拒绝，备案条 29）；②dsh composeEntries 的 telemetry 注入行与 overlay 层不可见（bundle 载体同属条 27/29 破缺档）。

## 二十二、M2 TUI/commands 绑定审计（53→67 tui + 21 commands，2026-11-09）

TUI 与 commands 两份任务合约的全部场景经 `scripts/bind-tui-tests.py` 一次性绑定（幂等；draft-specs 重生成后可复放）。lifecycle 基线：TUI **67/67 passed / 0 failed / 0 skipped**，commands **21/21 passed / 0 failed / 0 skipped**；lint 两份均 Quality 100%。

- **共享选择器验证（绑定纪律第 6 条，>2 场景映射）**：
  - `up_and_down_browse_prompt_history` 同时钉「上下方向翻 prompt 历史带 draft 保护」「键位 上方向」「键位 下方向」：测试内 Up 先进入历史、Down 回到底部恢复 draft，两方向各断言一次，三个场景的 Then 均被同一组断言覆盖（方向键语义共享一个历史入口）。
  - `pageup_pagedown_page_by_five` 同时钉「PageUp PageDown 与滚轮滚动」「键位 PageUp」「键位 PageDown」：主场景的“或滚轮”分支由独立 `wheel_scrolls_one_row` 钉住；PageUp/PageDown 各自断言 ±5，两键语义共享同一翻页入口。
  - `tmux_smoke_covers_approvals_questions_holdback_and_exit` 同时钉「fr tui 启动 tui profile 并创建会话」「双击 Ctrl+C 退出与终端恢复」「tmux 实机烟雾脚本」：同一脚本一次真实启动 `fr tui`（profile 选择/会话创建/首帧）、走完审批 y/a/n、问题数字直选、holdback、双击 Ctrl+C exit 0、stdout 零字节与 TTY 恢复；三个场景的 Given/Then 是同一进程生命周期的不同截面，拆分测试只会重复整段 tmux 驱动。
- **合同修订（2026-11-09 用户裁 A）**：审批 ask DTO 增 additive `subject`。根因=answerer serve 端点 park 期间持 fr-tui 实例锁，该实例入站事件派发（含 tool/call）冻结，命令文本不可能先于 ask 到达；`a` 的 command-text allowlist 在真实链路不可达。落地：fr-tools-builtin 以求值文本填充 subject（bash/pwsh `command`，edit/write `file_path`），fr-approval 的 `ApprovalAsk`/`WireAnswerer` 透传，fr-tui 优先消费（回退折叠卡片→工具名）。TUI/commands 合同 Allowed 扩 `crates/fr-approval/**`，并新增场景「审批 ask 携带 command subject」绑 `request_forwards_the_subject_to_the_answerer`。
- **服务名勘误（PRD 4.4 硬约束）**：fr 原实现把 dsh `goals` 缝命名为 `goal`（25c 合同沿用了错误名）。本轮按 PRD 4.4“服务缝名与 dsh 逐字一致”更正为 `goals`：fr-wire 模块/常量、fr-tools-builtin provide、fr-commands inject 与调用、commands 合同文本、PRD 4.4 列表（并补 M2 新增 `commands` 缝）、`FR_WIRE_SERVICE_NAMES` 冻结名单同步。无行为变化，属命名勘误非 19.2 偏差。
- **测试基线**：fr-tui 80 lib + 54 scenarios + 1 tmux e2e；fr-commands 14 lib + 12 builtins e2e；fr-approval 33（含 subject 透传）；fr-tools-builtin 412（+subject 断言）。四关：fmt/clippy --workspace --all-targets -D warnings/`FR_DSH_SOURCE` workspace test EXIT=0/doc EXIT=0。guard：0 failed；非 passing 仅 5 份既定队列 spec（acp 30/config 22/builtin 37/subagent 2/sdk 29 skipped）。explain 全 pass；stamp 干跑两份 Spec-Passing true。
- **已知结构性限制（沿用 25a 记录）**：command/run|done/feedback/record 由 fr-commands 激活期声明，headless 未装 fr-commands 不可读含这些事件的 TUI 会话（Q34A 结构，M2 不改）。

## 二十三、Phase 30 投影拆分绑定审计（decision 51，2026-11-12）

新需求组 REQ-FR-SESSION-PROJECTIONS（task-req-fr-session-projections-requirement.spec.md，6 场景）经 bind-session-tests.py 扩展的 PROJECTIONS_SPEC 映射绑定（幂等；5 绑 1 pending）。

**共享选择器验证（绑定纪律第 6 条，>2 场景映射）**：`projections_relay_resolves_over_real_dylibs` 同时钉「投影服务缝由独立激活 provide」「注册族 grant 落新激活」「sp 投影方法带退役」三场景：同一真工件 e2e 内——REGISTER+STATE_OF 经新激活成功（provide 面成立）、STATE_OF 的冷读腿经 session-persistence 读面成功（inject 声明在运行时成立的唯一可观测面：未声明即 undeclared_dependency 拒绝）、fold 端点经 grant 调用成功（grant 落新激活）、session-persistence#1000 拒绝为 unknown session-persistence method 1000（retired band）。三场景的 Then 均为同一装配生命周期的不同截面，拆分测试只会重复整段 boot 驱动。

- `state_of_relay_routes_the_cold_read_through_the_persistence_face`（新 crate 壳钉测）：scripted vtable 捕获 require 序列，断言冷读命中 session-persistence#1003 且 fold 载荷携带 sp 回复日志。
- `headless_assembly_boots_real_dylibs`：EXPECTED_SERVICES 含 session-projections（按名解析）+ REQUIRED_ARTIFACTS 含 fr-session-projections（工件存在性门）。
- 「serial 反环连绿」保持 pending：验收=serial acp_delegate ≥6 连绿人工回执（非单测可断言面），回执录 progress.md。
- fr-session 侧退化钉测（无 spec 场景，行为面回归保障）：descriptor 单服务钉、1501 归 persistence 拒绝文案、null host 激活（纯日志插件无出站面）。
