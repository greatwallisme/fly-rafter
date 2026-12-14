#!/usr/bin/env python3
"""Bind implemented fr-session scenarios in the SESSION task contract to real
cargo test selectors (slice E/F, 2026-10-23).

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

Idempotent CONFIG-pattern binding: each pair asserts the current selector
before replacing, so re-running after `draft-specs` regeneration re-applies
the binding map. Scenarios whose behavior has no proving test yet are
deliberately left pending_* (never bind a selector that does not assert the
scenario's Then): title/session store, title LLM, system-prompt routing,
filename/header generation mismatch, request/header reason enumeration,
tool-schema order sensitivity, the plugin-owned event types awaiting their
owning plugins (approval/*, tool/ptc-dispatch*), the two-level abort codes
and the tool gate (agent-loop halves, withdrawn by F11/F13).
"""

from pathlib import Path

SPEC = Path("specs/generated/task-req-fr-session-v4.spec.md")

# (scenario title, new selector)
PAIRS = [
    ("v4 会话写入与读取回环", "materialize_append_read_round_trips_plain_and_zstd"),
    ("zstd 压缩回环", "materialize_append_read_round_trips_plain_and_zstd"),
    ("crash 孤儿 turn 的 interrupted 关闭", "crash_orphan_turn_with_no_step_closes_with_interrupted_only"),
    ("fork seed 的 forked 关闭", "fork_seed_marks_cut_and_closes_open_turn_with_forked_closers"),
    ("fork 会话拒绝被续用", "subagent_and_fork_lineages_are_refused"),  # Phase 19：fr-headless adopt.rs 四拒之 subagent/fork 臂
    ("user/message 直载形态", "user_message_data_is_the_message_itself"),
    ("非 v4 文件被拒绝", "foreign_versions_refuse_before_shape_checks"),
    ("写路径校验失败不发布后继文件", "write_path_validation_failure_publishes_nothing"),
    ("独占发布与回滚", "republishing_identical_log_adopts_and_divergent_refuses"),
    ("后继世代 EEXIST 逐字节比对", "republishing_identical_log_adopts_and_divergent_refuses"),
    ("zstd 撕裂尾恢复", "zstd_torn_tail_keeps_the_committed_prefix_and_classifies_the_frame"),
    ("abort 补合成 tool/result", "unstarted_call_closes_with_not_started_error_and_no_source_seqs"),
    ("两级补偿错误码与文案", "two_level_compensation_codes_and_wording"),  # 18f：双腿组合测试取代单腿 started_call 钉测
    ("未知必需事件拒绝重建", "restore_gate_refuses_unknown_required_and_enforces_the_cut"),
    ("扩展事件与 end-seed 参与回环", "fork_seed_round_trips_with_the_inherited_cut"),
    ("SessionHeader 逻辑九字段与磁盘六必需键", "header_round_trips_through_the_logical_shape"),
    ("携带 seedLength 的头被拒绝", "header_shape_guard_covers_the_whole_table"),
    ("非法 replace 被拒", "illegal_replace_is_rejected"),
    ("小数版本号按外来格式拒绝", "fractional_versions_refuse_instead_of_decoding_as_the_current_format"),
    ("非 developer 消息禁带 tool-change 块", "tool_change_blocks_outside_a_developer_message_are_rejected_at_write_time"),
    ("头部帧扫描不读完整日志", "the_header_scan_returns_before_the_writer_closes"),
    ("目录以原子模式创建", "directories_are_created_at_the_requested_mode_in_one_step"),
    ("有界并发门不丢唤醒", "the_permit_gate_never_loses_a_wakeup_across_a_release_race"),
    ("单帧解压输出受限", "a_frame_expanding_past_the_ceiling_is_refused"),
    ("resume 追加普通 end-seed 标记", "resume_appends_the_ordinary_end_seed_marker"),
    ("tool/result 替换越权", "tool_result_rewrite_may_change_only_content"),
    ("折叠编码回环", "decode_seq_ranges_expands_and_rejects"),
    ("继承切点取最后一个 tagged end-seed", "fork_seed_round_trips_with_the_inherited_cut"),
    ("激活期声明聚合为读路径已知集", "dylib_artifact_loads_and_serves_the_vocabulary_service"),
    ("重复声明同类型装配失败", "declare_accepts_new_types_and_refuses_duplicates"),
    ("plugin 记录写入读取回环", "plugin_record_grammar_and_retention"),
    ("非 plugin: 语法类型拒绝", "plugin_record_grammar_and_retention"),
    ("series 重置基线弃 prefix reuse", "series_reset_drops_prefix_reuse"),
    ("tool-addition 经 headerSeq 解析进 updates", "additions_resolve_through_header_seq_into_updates"),
    ("deriveMessages 两次重建逐字节一致", "derive_messages_skips_empty_and_log_only_and_caches_tail_growth"),
    ("表面尾增长走增量投影", "derive_messages_skips_empty_and_log_only_and_caches_tail_growth"),
    ("contentGeneration 变化触发整表重建", "replacement_bumps_generations_and_derive_rebuilds"),
    ("空 assistant 投影为 null", "empty_assistant_projects_to_no_message"),
    ("canonicalHeader 空 tools 省略", "canonical_header_omits_empty_tools_and_adapter_defaults"),  # Phase 19：原测试被 Phase 11 改造为写侧拒绝，改绑直测
    ("工具增删 developer 声明门控", "tool_changes_gate_the_developer_message"),  # 18f：driver 钉测取代 surface admission 钉测
    ("node-0 重写白名单", "node_zero_system_head_rejects_non_system_rewrite"),
    ("ptc-dispatch 子调用不进请求", "ptc_subcall_records_stay_out_of_derived_messages"),
    ("五角色与七种 ContentBlock 往返无损", "roles_and_blocks_round_trip"),
    ("文件名世代与头版本不一致报错", "filename_header_version_mismatch_refuses"),
    ("system/message turn 0 写侧即拒", "system_message_zero_coordinates_are_rejected"),
    ("developer/message step 0 写侧即拒", "developer_message_zero_coordinates_are_rejected"),
    ("正坐标 step 消息照常接受", "positive_coordinates_are_accepted"),
    ("非保护头上的 system/message 写侧即拒", "system_message_on_unprotected_head_is_rejected"),
    ("空 surface 首插 system/message 建保护头", "first_system_message_becomes_protected_head"),
    ("保护头经单节点重写转移", "protected_head_transfers_on_single_node_rewrite"),
    # Phase 22a：全量重生成后补录（此前为内联维护绑定，脚本图不全；
    # 18f 归属核对批 15 枚——approval 9+杂 6，来源 HEAD 对账）
    ("request/header reason 枚举", "request_header_round_trips"),
    ("replace-op 后源事件永久留存", "replace_shadowed_range_updates_nodes_and_both_generations"),
    ("in-history 增量追加", "capable_series_appends_changed_text"),
    ("世代更替走 first-node 归一化", "normalization_empties_tail_and_rewrites_head"),
    ("空渲染清空活跃尾部", "normalization_empties_tail_and_rewrites_head"),
    ("事件 approval/policy 触发", "set_approval_policy_appends_the_bare_override"),
    ("事件 approval/policy 表面归属", "approval_events_carry_the_log_only_role"),
    ("事件 approval/policy 回环", "approval_events_round_trip_on_disk"),
    ("事件 approval/asked 触发", "audit_pair_fields_match_dsh_verbatim"),
    ("事件 approval/asked 表面归属", "approval_events_carry_the_log_only_role"),
    ("事件 approval/asked 回环", "approval_events_round_trip_on_disk"),
    ("事件 approval/decided 触发", "audit_pair_fields_match_dsh_verbatim"),
    ("事件 approval/decided 表面归属", "approval_events_carry_the_log_only_role"),
    ("事件 approval/decided 回环", "approval_events_round_trip_on_disk"),
    ("tool schema 比较顺序敏感", "header_equals_pins_the_dsh_comparison"),
    # Phase 22b：ptc 子调用事件六枚（触发=fr-ptc lane 钉测/表面归属=fr-session
    # log-only 投影钉测/回环=fr-session 持久化重载钉测扩 ptc-dispatch-start）
    ("事件 tool/ptc-dispatch-start 触发", "queued_calls_start_in_order"),
    ("事件 tool/ptc-dispatch-start 表面归属", "ptc_subcall_records_stay_out_of_derived_messages"),
    ("事件 tool/ptc-dispatch-start 回环", "fork_seed_round_trips_with_the_inherited_cut"),
    ("事件 tool/ptc-dispatch 触发", "dispatch_log_error_falls_back"),
    ("事件 tool/ptc-dispatch 表面归属", "ptc_subcall_records_stay_out_of_derived_messages"),
    ("事件 tool/ptc-dispatch 回环", "fork_seed_round_trips_with_the_inherited_cut"),
    # REQ-FR-SESSION-23 projection cache: precise single-test bindings; the
    # turn/end durable write, created/disposed pair, hydration fallback and
    # cold-tail seeding stay pending until their exact tests land.
    ("turn/end 写 checkpoint", "turn_end_reaches_a_durable_checkpoint_record"),
    ("创建与销毁写 checkpoint", "created_and_disposed_mandatory_edges_write_through_the_worker"),
    ("hydration 播种与回退", "hydrate_seeds_a_matching_record_and_falls_back_on_malformed"),
    ("冷读从 checkpoint 补尾并回写", "hydrate_passes_the_seed_and_watermark_to_fold_units"),
    ("事件数阈值触发写", "worker_writes_on_the_count_and_interval_triggers_and_mandatory_edges"),
    ("时间间隔触发写", "worker_writes_on_the_count_and_interval_triggers_and_mandatory_edges"),
    ("写失败 fail-soft 自愈", "worker_contains_a_failed_write_and_self_heals"),
    ("身份不匹配丢弃记录", "hydrate_and_cold_seed_only_the_identity_matching_rows"),
    ("状态版本不匹配丢弃记录", "hydrate_seeds_push_rows_and_advances_fold_units"),
    ("listing 最低水位视图", "view_serves_only_version_matching_rows_at_the_lowest_watermark"),
    ("跨会话 checkpoint 隔离", "checkpoint_answers_per_session_rows_and_keeps_sessions_isolated"),
    # Phase 28b: the session-title family (decision 50). Scenario
    # provider 单槽注册 stays pending per the 2026-11-11 ruling: the dsh
    # closing window folds to zero width in the fr carrier (provider-gone
    # is a transport failure), so the "allowed once disposal starts"
    # clause has no observable state — revisit when a mid-run provider
    # replacement mechanism exists. Scenario sdk/acp 标题行禁用 bound
    # after the 2026-11-11 contract erratum (the Then now matches the dsh
    # sdk-app/acp-app truth: only the title-llm row disables). golden
    # 对拍含标题行 stays pending for the golden-regeneration slice.
    ("首条合格消息触发 fallback 标题", "first_eligible_message_appends_the_fallback_title"),
    ("归一化剥离控制序列并截断", "normalize_strips_controls_and_caps_bytes"),
    ("fallback 词数与字节双帽", "fallback_takes_leading_words_within_both_caps"),
    ("rename 钉住标题", "rename_pins_the_title_and_stops_scheduling"),
    ("rename 空归一化拒绝", "rename_refuses_an_empty_normalized_title"),
    ("refresh 解钉", "refresh_rederives_fallback_or_restarts_the_provider"),
    ("provider 启动双门", "provider_starts_only_on_a_later_matching_header"),
    ("fork 不触发", "forked_sessions_skip_provider_generation"),
    ("supersession 中止在途生成", "supersession_cancels_and_refuses_stale_results"),
    ("provider 结果校验拒绝畸形", "malformed_provider_results_are_refused"),
    ("持久化往返 fold 最新胜", "fold_title_takes_the_latest_event"),
    ("titleInput 有界聚合", "fold_title_input_stays_bounded"),
    ("字节上限在日志与派发之前抛", "execute_refuses_oversized_input_before_logging"),
    ("route 解析三级", "resolve_route_prefers_explicit_pair_then_logged_route"),
    ("provider/model 成对校验", "resolve_config_enforces_pairing_and_timeout_ceiling"),
    ("timeoutMs 上限", "resolve_config_enforces_pairing_and_timeout_ceiling"),
    ("先记录后派发", "execute_logs_the_record_before_dispatch"),
    ("迟到成功拒绝", "execute_refuses_a_late_success"),
    ("finish 分类", "execute_classifies_terminal_finishes"),
    ("first-prompt 解析七案", "title_output_parses_and_gates_the_model_reply"),
    ("first-prompt 只收 stop", "title_response_refuses_tool_calls_and_max_tokens"),
    ("first-prompt 系统提示逐字", "system_prompt_is_the_verbatim_five_lines"),
    ("装配默认双行启用", "session_title_rows_enable_on_headless_and_tui_bundles"),
    ("跨字段校验拒绝", "service_config_refuses_malformed_limits"),
    ("sdk/acp 标题行禁用", "sdk_acp_bundles_disable_only_the_title_llm_row"),
    # Bound with the golden regeneration (decision 50): the structural
    # comparison now includes the two title events, and the e2e mock
    # errors the auxiliary title request so the live log mirrors the dsh
    # snapshot shape (record logged, provider work cancelled).
    ("golden 对拍含标题行", "headless_session_log_matches_the_frozen_dsh_structure"),
    # Phase 7 (2026-11-19 review-leftover remediation): seq/offset
    # deserialization admission (foundation.md item 9). Multi-line Test
    # block (Package: fr-wire). The scenario's extra inline Test lines
    # (offset / envelope pin tests) stay inline per the CLAUDE.md rule;
    # this pair keeps the primary Filter durable across regeneration.
    ("seq 与偏移量的反序列化准入与非负安全整数一致", "session_seq_deserialize_admits_cap_and_rejects_beyond"),
    # Phase 36e legacy: the wire extra-passthrough scenario was added with
    # a multi-line Test block and never entered this map; registering it
    # now so regeneration restores its Filter too (gap found while wiring
    # the Phase 7 pair).
    ("已知事件 data 的新写入者字段逐类型往返保留", "every_known_data_struct_retains_a_newer_writers_fields"),
]

# The 14 core types x 触发/表面归属/回环 map to their per-type pin test
# (admission + dsh field set + both surface directions + disk round trip).
CORE_TYPES = [
    "turn/start", "turn/end", "step/start", "step/end", "user/message",
    "developer/message", "system/message", "assistant/message",
    "assistant/attempt", "tool/call", "tool/result", "request/header",
    "request/context", "session/end-seed",
]
for core in CORE_TYPES:
    per_type = core.replace("/", "_").replace("-", "_") + "_round_trips"
    PAIRS.append((f"事件 {core} 触发", per_type))
    PAIRS.append((f"事件 {core} 表面归属", per_type))
    PAIRS.append((f"事件 {core} 回环", per_type))


# Authorised outgoing selectors: a pair may replace a binding only when the
# current selector is listed here (the F1 matrix split and the F3/F9/F10
# rebinds). Anything else bound refuses, so accidental overwrites stay loud.
AUTHORISED_OUTGOING = {
    "every_core_event_type_admits_and_round_trips_with_its_surface_role",
    "replace_bounds_not_earlier_are_rejected",
    "header_shape_guard_covers_the_whole_table",
    "text_block_round_trips_with_verbatim_type_key",
    "republishing_an_existing_log_refuses_and_keeps_bytes_identical",
    # Phase 11 (de2fc27) repurposed this test from "fold last-wins and
    # canonicalize" to the write-side refusal of empty tools/defaults, so
    # the canonical-omission scenario moved to its own direct test.
    "request_header_fold_last_wins_and_canonicalizes",
}

# Withdrawals: bindings whose Then carries an unimplemented module half go
# back to pending until the owning slice lands (F11/F13).
# 18f 已把下列两枚有意改绑为真测（双腿组合测试/driver 工具门控钉测），
# 原 WITHDRAW 项删除——保留会让重放把改绑撤回到 pending（本次事故根因）。
WITHDRAW = [
]


# Phase 30 (decision 51): the projections-split contract. The relay e2e
# asserts all three clauses of the provide scenario (the cold-read leg
# succeeding proves the inject declaration at runtime; the retired-band
# refusal proves fr-session only serves persistence), so it legitimately
# pins three scenarios (rule 6 verification entry: binding-audit 二十三).
PROJECTIONS_SPEC = Path("specs/generated/task-req-fr-session-projections-requirement.spec.md")
PROJECTIONS_PAIRS = [
    ("投影服务缝由独立激活 provide", "projections_relay_resolves_over_real_dylibs"),
    ("注册族 grant 落新激活", "projections_relay_resolves_over_real_dylibs"),
    ("sp 投影方法带退役", "projections_relay_resolves_over_real_dylibs"),
    ("relay 冷读走 persistence 读面", "state_of_relay_routes_the_cold_read_through_the_persistence_face"),
    ("bundle 行解析到投影工件", "headless_assembly_boots_real_dylibs"),
    # Phase 36c: the six-fold serial receipt is automated by the
    # projections_serial_streak e2e, which drives the already-built
    # acp_delegate binary serially and fails on any non-green run or
    # pump-lane/reentrancy failure signature.
    ("serial 反环连绿", "serial_streak_runs_acp_delegate_six_times_green"),
    ("checkpoint 从已折叠水位续读并只折新事件", "checkpoint_resumes_from_the_folded_watermark_and_only_folds_new_rows"),
    ("fold 请求只携 fromSeq 之后的行", "wire_fold_caller_sends_only_rows_past_from_seq"),
    ("state-of 复用覆盖 cell 并只请求尾部", "state_of_reuses_the_folded_cell_and_requests_only_the_tail"),
]


def bind(spec: Path, pairs: list[tuple[str, str]]) -> int:
    lines = spec.read_text(encoding="utf-8").splitlines(keepends=True)
    bound = 0
    for title, new in pairs:
        hits = [i for i, line in enumerate(lines) if line.rstrip("\n") == f"Scenario: {title}"]
        if len(hits) != 1:
            raise SystemExit(f"scenario title not unique: {title} ({len(hits)} hits)")
        index = hits[0] + 1
        if lines[index].rstrip("\n") == "  Test:":
            # Multi-line Test block (Package:/Filter: shape): the selector
            # lives on the Filter line two lines below (Package sits
            # between the Test: line and the Filter: line).
            filter_index = index + 2
            if not lines[filter_index].startswith("    Filter: "):
                raise SystemExit(f"no Filter line under multi-line Test block: {title}")
            current = lines[filter_index].removeprefix("    Filter: ").strip()
            if current == new:
                continue
            if current and not current.startswith("pending_req_fr_session"):
                raise SystemExit(f"{title}: already bound to {current}, refusing to rebind")
            lines[filter_index] = f"    Filter: {new}\n"
            bound += 1
            continue
        if not lines[index].startswith("  Test: "):
            raise SystemExit(f"no Test line under: {title}")
        current = lines[index].removeprefix("  Test: ").strip()
        if current == new:
            continue
        bound_to_real = not current.startswith("pending_req_fr_session")
        if bound_to_real and current not in AUTHORISED_OUTGOING:
            raise SystemExit(f"{title}: already bound to {current}, refusing to rebind")
        lines[index] = f"  Test: {new}\n"
        bound += 1
    for title, pending in WITHDRAW:
        hits = [i for i, line in enumerate(lines) if line.rstrip("\n") == f"Scenario: {title}"]
        if len(hits) != 1:
            raise SystemExit(f"scenario title not unique: {title} ({len(hits)} hits)")
        index = hits[0] + 1
        current = lines[index].removeprefix("  Test: ").strip()
        if current == pending:
            continue
        if current.startswith("pending_req_"):
            raise SystemExit(f"{title}: already pending ({current}), refusing to double-withdraw")
        lines[index] = f"  Test: {pending}\n"
        bound += 1
    spec.write_text("".join(lines), encoding="utf-8")
    return bound


def main() -> None:
    session_bound = bind(SPEC, PAIRS)
    projections_bound = bind(PROJECTIONS_SPEC, PROJECTIONS_PAIRS)
    total = len(PAIRS) + len(WITHDRAW) + len(PROJECTIONS_PAIRS)
    print(f"applied {session_bound + projections_bound} changes ({total} total in map, rest already bound)")


if __name__ == "__main__":
    main()
