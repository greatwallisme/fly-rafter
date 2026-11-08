#!/usr/bin/env python3
"""Bind implemented fr-config scenarios in the CONFIG task contract to real
cargo test selectors (Q15A, 2026-10-22 user ruling).

Binding discipline (doc/binding-audit.md section 7 — binding every selector
through this script means accepting all eight rules):

1. One test bound to several scenarios must assert every clause of each
   scenario's Then; partial coverage stays pending.
2. Every input the scenario Given names must appear in the test fixtures —
   no "equivalent" stand-ins.
3. Comments claiming assertions never count; the audit judges code asserts.
4. No println / zero-assert probes in any commit.
5. Before committing, diff the per-file `#[test]` list against this map;
   names and counts must match.
6. Mappings above two scenarios need a verification entry in the audit book
   first.
7. A Then half-covered by an unimplemented module never binds (no premature
   bindings).
8. A Then conflicting with dsh truth goes to contract-errata ruling first;
   never bind the implementation side.

Idempotent: each pair asserts the current selector before replacing, so
re-running after `draft-specs` regeneration re-applies the binding map.
Scenarios whose behavior has no proving test yet are deliberately left
pending_* (never bind a selector that does not assert the scenario's Then).
"""

from pathlib import Path

SPEC = Path("specs/generated/task-req-fr-config-requirement.spec.md")

# (scenario title, expected current selector prefix, new selector)
PAIRS = [
    ("config dsh-tool-lsp maxLocations 默认", "pending_req_fr_config", "builtin_config_pins_tool_lsp_group"),
    ("config dsh-tool-lsp maxLocations 约束", "pending_req_fr_config", "builtin_config_pins_tool_lsp_group"),
    ("config dsh-tool-lsp maxResultChars 默认", "pending_req_fr_config", "builtin_config_pins_tool_lsp_group"),
    ("config dsh-tool-lsp maxResultChars 约束", "pending_req_fr_config", "builtin_config_pins_tool_lsp_group"),
    ("config dsh-tool-lsp timeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_tool_lsp_group"),
    ("config dsh-tool-lsp timeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_tool_lsp_group"),
    ("默认值 web searchProvider", "pending_req_fr_config", "baked_composition_pins_the_base_patch"),
    ("默认值 web fetchProvider", "pending_req_fr_config", "baked_composition_pins_the_base_patch"),
    ("默认值 tool-web searchTimeoutMs", "pending_req_fr_config", "baked_composition_pins_the_base_patch"),
    ("config dsh-tool-web search 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web search 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web fetch 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web fetch 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web fetchTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web fetchTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web searchTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web searchTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web fetchMaxOutputChars 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-tool-web fetchMaxOutputChars 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-web-deepseek-api / dsh-web-fetch-http count 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-web-deepseek-api / dsh-web-fetch-http count 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-web-deepseek-api / dsh-web-fetch-http sendOriginalQuestion 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("config dsh-web-deepseek-api / dsh-web-fetch-http sendOriginalQuestion 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
    ("覆盖行仅翻转 disabled", "pending_req_fr_config", "toggle_only_override_keeps_other_keys"),
    ("覆盖行整键替换 config", "pending_req_fr_config", "config_override_replaces_wholesale"),
    ("覆盖行未命中 id 警告跳过", "pending_req_fr_config", "unmatched_and_mismatched_overrides_warn_and_skip"),
    ("覆盖行 name 不匹配警告跳过", "pending_req_fr_config", "unmatched_and_mismatched_overrides_warn_and_skip"),
    ("装配层次自底向上展开", "pending_req_fr_config", "stack_layers_ordered_bottom_up"),
    ("insert 行向根插入并保持首插序", "pending_req_fr_config", "insert_appends_and_later_layers_can_override"),
    ("profile 清单未知名 skipped 警告非致命", "pending_req_fr_config", "unknown_manifest_bundle_is_skipped_non_fatal"),
    ("profile 名校验拒绝非法名", "pending_req_fr_config", "invalid_profile_name_pins_dsh_text"),
    ("profile 模板首用自动初始化", "pending_req_fr_config", "fresh_headless_profile_auto_inits"),
    ("未知 profile 名报错", "pending_req_fr_config", "unknown_profile_pins_dsh_text"),
    ("profile 清单读失败与非对象文案逐字对齐", "pending_req_fr_config", "manifest_read_diagnostics_pins_dsh_texts"),
    ("可选 patch 缺文件为空层", "pending_req_fr_config", "optional_patch_absent_is_empty_layer"),
    ("--patch 缺文件报错", "pending_req_fr_config", "required_overlay_absent_fails_startup"),
    ("patch 解析错误 fail-closed", "pending_req_fr_config", "optional_patch_parse_error_is_fatal"),
    ("可选 patch 读失败文案逐字对齐", "pending_req_fr_config", "optional_patch_read_failure_pins_dsh_text"),
    ("--patch 读失败文案逐字对齐", "pending_req_fr_config", "overlay_read_failure_pins_dsh_text"),
    ("patch 文档形态错误文案逐字对齐", "pending_req_fr_config", "patch_document_shape_errors_pin_dsh_texts"),
    ("from-default-profile 缺 profile 拒绝装载", "pending_req_fr_config", "from_default_profile_without_profile_rejected"),
    ("编译产物为合法 loader 文档", "pending_req_fr_config", "compiled_document_is_valid_loader_config"),
    ("insert 行相对路径锚定到补丁文件目录", "pending_req_fr_config", "relative_insert_names_anchor_to_patch_dir"),
    ("覆盖行 name 与无前缀相对 name 不锚定", "pending_req_fr_config", "override_row_names_are_never_anchored"),
    ("单行 config 校验失败不阻塞其余槽位", "pending_req_fr_config", "schema_violation_fails_row_without_blocking"),
    ("查无 schema 的行跳过校验", "pending_req_fr_config", "absent_schema_skips_validation"),
    ("同一声明派生校验与 JSON Schema 投影", "pending_req_fr_config", "validation_and_projection_share_one_declaration"),
    ("超出受限子集的条件表达式 fail-closed", "pending_req_fr_config", "expression_outside_subset_rejects_document"),
    ("env 默认链与相等比较逐值求值", "pending_req_fr_config", "env_default_chain_matches_dsh_semantics"),
    ("裸 env 值读取作为配置值", "pending_req_fr_config", "bare_env_read_is_null_when_absent"),
    ("profile-context 布尔门控", "pending_req_fr_config", "profile_context_boolean_with_negation"),
    ("平台三元按字面语义求值", "pending_req_fr_config", "platform_ternary_and_equality"),
    ("第一方名解析为 wasm 被拒", "pending_req_fr_config", "first_party_wasm_resolution_is_rejected"),
    ("disabled 行使插件不装载", "pending_req_fr_config", "compiles_resolved_rows_and_excludes_disabled"),
    ("整行替换非键级合并", "pending_req_fr_config", "config_override_replaces_wholesale"),
    ("env 缺省表达式映射", "pending_req_fr_config", "env_default_chain_matches_dsh_semantics"),
    ("三层优先序", "pending_req_fr_config", "layered_three_layer_precedence_and_no_override"),
    ("已设名不被覆盖", "pending_req_fr_config", "layered_three_layer_precedence_and_no_override"),
    ("任一层违例两文件均不应用", "pending_req_fr_config", "layered_atomic_rejection_applies_neither_file"),
    ("读错误非 ENOENT 警告跳层", "pending_req_fr_config", "layer_missing_file_is_silent_and_read_error_warns_then_skips"),
    ("专名检查大小写不敏感", "pending_req_fr_config", "bootstrap_names_and_prefixes_case_insensitive"),
    ("cwd 即家目录时家层不读", "pending_req_fr_config", "layered_cwd_home_dedup_reads_directory_once"),
    ("env 解析方言对齐 Node util.parseEnv", "pending_req_fr_config", "parser_matches_node_parse_env_official_fixture"),
    ("dump 输出注释分层逐字同型", "pending_req_fr_config", "composes_layers_prints_verbatim_js_and_labels_sections"),
    ("default-only 恢复诊断不读不解析用户层", "pending_req_fr_config", "default_only_collects_bundle_layers_only_and_skips_broken_user_files"),
    ("from-default-profile 以出厂模板替换", "pending_req_fr_config", "from_default_profile_replaces_existing_profile"),
    ("块标量字符串含 tag 形文本逐字装载", "pending_req_fr_config", "block_scalar_tag_shaped_text_mounts_verbatim"),
    ("引号多行标量含 tag 形文本逐字装载", "pending_req_fr_config", "quoted_multiline_tag_shaped_text_mounts_verbatim"),
    ("识别位外结构值位 fail-closed（flow 式）", "pending_req_fr_config", "flow_style_js_tag_is_rejected_fail_closed"),
    ("异形键结构值位真实标签 fail-closed", "pending_req_fr_config", "exotic_structural_key_js_tag_fails_closed"),
    ("dump 内容行单叹号 js 逐字且整篇再 parse 等于挂载", "pending_req_fr_config", "dump_content_js_shaped_lines_survive_round_trip"),
    ("dump 命令输出来自真实装配", "pending_req_fr_config", "dump_config_and_schema_generated_from_real_assembly"),
    ("x-fr 扩展键与 entry 五态", "pending_req_fr_config", "x_fr_keys_and_entry_status_vocabulary"),
    ("complete 为假退出码 1", "pending_req_fr_config", "incomplete_schema_dump_exits_one"),
    ("default-only 不接受 --patch", "pending_req_fr_config", "dump_arg_validation_error_family"),
    ("dump 拒收 app 位置参数与未知旗标", "pending_req_fr_config", "dump_rejects_app_arguments_and_unknown_flags"),
    ("dump 参数校验错误族", "pending_req_fr_config", "dump_arg_validation_error_family"),
    ("dump-config-schema 流面分流", "pending_req_fr_config", "schema_dump_streams_json_and_diagnostics"),
    ("dump 致命错误单行诊断退出码 1", "pending_req_fr_config", "dump_fatal_error_prints_single_line_and_exits_one"),
    ("dump 之外的根调用面", "pending_req_fr_config", "root_dispatch_version_help_and_unknown_modes"),
    ("注册表命中投影 configN", "pending_req_fr_config", "registry_hit_projects_config_defs"),
    ("同名异 schema 投影分裂告警", "pending_req_fr_config", "ambiguous_name_splits_projections_and_warns"),
    ("查无 schema 标注 absent", "pending_req_fr_config", "absent_entries_reference_unknown_config"),
    # 16c batch 2: the six config groups land as the fr-shell and
    # fr-tools-builtin fr-schema declarations; each group's 默认+约束
    # scenario pair binds to the group's declaration pin test (one test
    # per group asserts every key's default and constraint face).
    ("config dsh-jobs-local maxConcurrentJobsPerOwner 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-jobs-local maxConcurrentJobsPerOwner 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-jobs-local retainBytes 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-jobs-local retainBytes 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-jobs-local settledRetainBytes 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-jobs-local settledRetainBytes 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-jobs-local pumpPollMs 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-jobs-local pumpPollMs 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
    ("config dsh-schedule deliveryHistoryDays 默认", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
    ("config dsh-schedule deliveryHistoryDays 约束", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
    ("config dsh-schedule deliveryHistoryRecords 默认", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
    ("config dsh-schedule deliveryHistoryRecords 约束", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
    ("config dsh-tool-jobs waitTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
    ("config dsh-tool-jobs waitTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
    ("config dsh-tool-jobs maxWaitTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
    ("config dsh-tool-jobs maxWaitTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
    ("config dsh-tool-jobs completionDelivery 默认", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
    ("config dsh-tool-jobs completionDelivery 约束", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
    ("config dsh-tool-todo allowParallelInProgress 默认", "pending_req_fr_config", "builtin_config_pins_todo_switch"),
    ("config dsh-tool-todo allowParallelInProgress 约束", "pending_req_fr_config", "builtin_config_pins_todo_switch"),
    # 16e batch 3b: the terminal-bash group rides the fr-shell row
    # (the two scenario-carried keys; the whole 16-key face is pinned
    # by the group test), the merged persistent family and the
    # tool-terminal group ride the fr-tools-builtin row.
    ("config dsh-terminal-bash backendType 默认", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
    ("config dsh-terminal-bash backendType 约束", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
    ("config dsh-terminal-bash shellDialect 默认", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
    ("config dsh-terminal-bash shellDialect 约束", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
    ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent backendType 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent backendType 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent timeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent timeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent maxOutputChars 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent maxOutputChars 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    ("config dsh-tool-terminal enableRunInBackground 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    ("config dsh-tool-terminal enableRunInBackground 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
    # Phase 22a：全量重生成后补录（此前为内联维护绑定，脚本图不全；
    # ask-user/plan-mode/session-query-sqlite/skill-filesystem 24 枚，来源 HEAD 对账）
    ("config dsh-plan-mode section 默认", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-plan-mode section 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-session-query-sqlite journalMode 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-session-query-sqlite journalMode 约束", "pending_req_fr_config", "builtin_config_pins_session_query_probes"),
    ("config dsh-session-query-sqlite defaultLimit 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-session-query-sqlite defaultLimit 约束", "pending_req_fr_config", "builtin_config_pins_session_query_boundaries"),
    ("config dsh-session-query-sqlite maxLimit 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-session-query-sqlite maxLimit 约束", "pending_req_fr_config", "builtin_config_pins_session_query_boundaries"),
    ("config dsh-session-query-sqlite snippetChars 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-session-query-sqlite snippetChars 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-session-query-sqlite persistedReadConcurrency 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-session-query-sqlite persistedReadConcurrency 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-session-query-sqlite preparedSessionCacheSize 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-session-query-sqlite preparedSessionCacheSize 约束", "pending_req_fr_config", "builtin_config_pins_session_query_boundaries"),
    ("config dsh-skill-filesystem providerName 默认", "pending_req_fr_config", "builtin_config_pins_skill_groups"),
    ("config dsh-skill-filesystem providerName 约束", "pending_req_fr_config", "builtin_config_pins_skill_groups"),
    ("config dsh-tool-ask-user mode 默认", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-tool-ask-user mode 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-tool-ask-user timeout 默认", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-tool-ask-user timeout 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
    ("config dsh-tool-session-query maxSearchResults 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-tool-session-query maxSearchResults 约束", "pending_req_fr_config", "builtin_config_pins_session_query_probes"),
    ("config dsh-tool-session-query searchTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
    ("config dsh-tool-session-query searchTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_session_query_probes"),
]


def main() -> None:
    lines = SPEC.read_text(encoding="utf-8").splitlines(keepends=True)
    bound = 0
    for title, expected, new in PAIRS:
        hits = [i for i, l in enumerate(lines) if l.startswith(f"Scenario: {title}\n")]
        if len(hits) != 1:
            raise SystemExit(f"scenario title not unique: {title!r} -> {len(hits)} hits")
        si = hits[0]
        ti = next(i for i in range(si + 1, len(lines)) if lines[i].startswith("  Test: "))
        current = lines[ti].removeprefix("  Test: ").strip()
        if current == new:
            continue
        if not current.startswith(expected):
            raise SystemExit(f"{title!r}: expected selector {expected!r}, found {current!r}")
        lines[ti] = f"  Test: {new}\n"
        bound += 1
    if bound == 0 and len(PAIRS) > 0:
        return
    SPEC.write_text("".join(lines), encoding="utf-8")


if __name__ == "__main__":
    main()
