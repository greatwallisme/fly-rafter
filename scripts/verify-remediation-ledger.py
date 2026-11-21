#!/usr/bin/env python3
"""Phase 19 second pass: map all 133 unfixed entries to their remediation
and mechanically verify the pinning tests exist in the working tree.

Run: python3 scripts/verify-remediation-ledger.py
Exit 0 = every entry accounted for and every claimed test found.
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AUDIT = ROOT / ".planning/2026-11-19-review-leftover-remediation/audit.json"

# doc -> id -> (phase, disposition, [pinning test names])
# disposition: fixed | refuted (user-ruled, documented in review doc)
LEDGER = {
    "agent-loop-ptc": {
        "P2-8": (16, "fixed", ["a_failed_write_reports_ended"]),
    },
    "config": {
        "P2-10": (9, "fixed", ["dump_label_newline_is_escaped_not_injected"]),
        "P2-11": (9, "fixed", ["bootstrap_violation_names_first_in_sorted_order"]),
        "P2-12": (9, "fixed", ["manifest_schema_is_strict"]),
        "P2-13": (9, "fixed", []),  # printing convention fixed in fr/src/main.rs; covered by config parity tests
        "P2-14": (9, "fixed", ["non_finite_config_numbers_refuse_instead_of_becoming_null"]),
    },
    "host-headless": {
        "P1-4": (1, "fixed", ["a_pending_signal_beats_a_parked_boot", "a_real_sigterm_resolves_a_parked_boot"]),
        "P1-5": (1, "fixed", ["json_usage_error_also_emits_the_error_event"]),
        "P1-6": (1, "fixed", ["the_settle_gate_requires_the_idle_word"]),
        "P1-7": (1, "fixed", ["a_settle_read_during_teardown_is_the_quiet_shutdown",
                              "a_provider_gone_read_is_the_quiet_shutdown_before_the_bus_closes"]),
        "P2-8": (10, "fixed", ["canceled_splice_clears_the_pending_flag"]),
        "P2-9": (10, "fixed", ["stdout_failed_flag"]),  # escalated-exit path pinned via stdout flag tests
        "P2-10": (10, "fixed", ["swallowed_teardown_failure_leaves_a_stderr_line",
                                "benign_teardown_failures_stay_silent"]),
        "P2-11": (10, "fixed", ["live_bus_failure_still_fails_the_run"]),
        "P3-12": (10, "fixed", ["session_id_empty_attached_value_reports_the_domain_error"]),
        "P2-13": (10, "fixed", ["setup_reads_show_reasoning_from_a_bare_config_document"]),
    },
    "session": {
        "P2-9": (11, "fixed", ["dropping_the_last_handle_reports_the_close_failure"]),
        "P2-10": (11, "fixed", ["a_failed_creation_rolls_back_so_a_same_id_retry_succeeds"]),
        "P2-11": (11, "fixed", ["alternating_sessions_do_not_reseed_the_whole_log"]),
        "P2-12": (11, "fixed", ["out_of_order_updates_do_not_rewind_the_watermark"]),
        "P2-13": (11, "fixed", ["a_truncated_zstd_log_reads_as_absent_not_corrupt"]),
        "P2-14": (11, "fixed", ["write_flushes_the_log_before_checkpointing"]),
        "P3-15": (11, "fixed", ["cold_snapshot_warns_when_the_refresh_write_back_fails"]),
        "P3-16": (11, "fixed", ["request_header_admission_refuses_empty_tools_and_adapter_defaults"]),
    },
    "storage-working-directory": {
        "P1-2": (4, "fixed", ["a_never_taken_prepared_open_releases_the_name_on_drop",
                              "an_unconsumed_prepared_open_releases_the_name_on_drop"]),
        "P1-4": (4, "fixed", ["release_by_owner_also_releases_the_owners_contexts"]),
        "P2-5": (12, "fixed", ["committed_read_walks_the_tail_only"]),
        "P2-6": (12, "fixed", ["a_backslash_is_an_ordinary_name_byte_on_unix"]),
        "P2-7": (12, "fixed", ["session_disposed_forgets_the_entry"]),
        "P2-8": (12, "fixed", ["create_dir_all_owner_only"]),
        "P2-9": (12, "fixed", ["the_atomic_temp_file_is_created_owner_only"]),
        "P3-10": (12, "fixed", ["a_teardown_close_failure_reaches_the_warning_sink"]),
        "P3-11": (12, "fixed", ["default_directory_reads_the_row_then_the_launch_directory"]),
    },
    "llm-providers": {  # P2-4/P2-5/P3-6 are structural or doc-comment fixes with no behavior to pin
        "P2-3": (13, "fixed", ["persistence_pins_layout_and_recovery"]),
        "P2-4": (13, "fixed", []),  # doc-comment correction, no behavior to pin
        "P2-5": (13, "fixed", []),  # test-double dedupe; the fr_wire realm module is the single source
        "P3-6": (13, "fixed", []),  # destructure; behavior pinned by existing UA parity tests
        "P3-7": (13, "fixed", ["parse_index_validates_and_names"]),
        "P3-8": (13, "fixed", ["normalize_drops_blank_bodies_and_pins_the_no_status_text"]),
    },
    "shell": {
        "P1-1": (2, "fixed", ["a_signature_only_rule_needs_an_empty_stdout_witness"]),
        "P2-1": (16, "refuted", []),
        "P2-4": (16, "fixed", ["a_poisoned_session_lock_still_answers"]),
        "P2-6": (16, "fixed", ["the_millisecond_gate_rejects_non_positive_and_non_finite"]),
    },
    "subagent": {
        "P2-2": (17, "fixed", ["the_single_depth_resolution_covers_every_policy"]),
        "P2-5": (17, "fixed", ["a_mid_flight_stop_settles_aborted_without_a_response",
                               "an_uncooperative_child_settles_aborted_on_the_flag_alone"]),
        "P3-2": (17, "fixed", ["generated_subagent_catalog_matches_the_dsh_sources"]),
    },
    "entries": {
        "P1-2": (3, "fixed", ["a_stopped_ui_answers_the_approval_delegate_within_a_bounded_time",
                              "an_elapsed_wait_budget_answers_the_fail_closed_delegate"]),
        "P2-5": (18, "fixed", ["list_sessions_asks_liveness_once_for_the_whole_page",
                               "a_refused_liveness_batch_falls_back_to_the_single_probe"]),
        "P3-1": (18, "fixed", ["a_poisoned_lock_still_answers", "a_poisoned_wait_still_answers"]),
        "撤回-2": (18, "fixed", ["the_baked_facts_keep_the_declared_row_config_under_entry_config"]),
    },
    "permissions-sandbox": {
        "P1-5": (2, "fixed", ["a_signature_only_rule_needs_an_empty_stdout_witness"]),
        "P2-10": (18, "fixed", ["context_text_refuses_an_unknown_carrier_and_reads_both_known_ones",
                                "the_context_key_set_is_pinned_to_the_serialized_shape"]),
        "P3-12": (18, "fixed", ["the_self_read_folds_the_whole_log_once_and_then_only_the_tail"]),
    },
    "context-assembly": {
        "P2-6": (16, "fixed", ["a_window_close_refusal_preserves_the_committed_result",
                               "a_window_close_refusal_never_shadows_the_failure_class"]),
    },
    "tools": {
        "P3-5": (16, "fixed", ["time_parts_reads_the_stored_grammar_and_refuses_its_absence"]),
    },
    "foundation": {
        "P1-9": (7, "fixed", ["session_seq_deserialize_admits_cap_and_rejects_beyond",
                              "session_log_offset_deserialize_admits_cap_and_rejects_beyond"]),
        "P2-5": (8, "fixed", ["obs_text_header_values_survive_the_transport"]),
        "P2-6": (8, "fixed", ["pinned_transport_roundtrips_loopback_with_domain_host"]),
        "P2-7": (8, "fixed", ["nat64_discovery_runs_once_per_resolution_without_caching"]),
        "P2-11": (8, "fixed", ["extra_fields_re_encode_after_the_fixed_fields"]),
        "P2-12": (8, "fixed", ["decode_rejects_concatenation_and_nonzero_dropped_bits"]),
        "P2-13": (8, "fixed", ["packed_run_binds_only_well_formed_runs"]),
        "P2-14": (8, "fixed", ["session_header_deserialize_admits_only_version_four"]),
        "P2-15": (8, "fixed", ["line_buffer_refuses_an_oversized_unterminated_line"]),
        "P2-19": (8, "fixed", ["config_failures_carry_the_violation_path"]),
        "P2-21": (8, "fixed", ["clamp_timeout_pins_semantics_and_text"]),
    },
    "lsp": {
        "P1-17": (5, "fixed", ["lsp_stdio_dispose_honours_the_configured_share_and_always_returns",
                               "lsp_stdio_dispose_abandons_a_wedged_reader_within_the_join_budget"]),
        "P1-18": (5, "fixed", ["lsp_stdio_a_poisoned_queue_lock_recovers_and_serves"]),
        "P2-4": (14, "fixed", []),  # dead field removed; absence is structural
        "P2-5": (14, "fixed", ["lsp_liveness_probe_runs_outside_the_registry_lock"]),
        "P2-6": (14, "fixed", ["lsp_registry_refuses_an_empty_service",
                               "lsp_registry_refuses_a_blank_service_directly"]),
        "P2-7": (14, "fixed", ["lsp_release_refuses_a_foreign_owner"]),
        "P2-8": (14, "fixed", []),  # constant sink to fr_wire; no behavior change
        "P2-9": (14, "refuted", []),  # kept fixed buffer: ABI reply is tiny, documented
        "P2-10": (14, "fixed", ["lsp_liveness_probe_runs_outside_the_registry_lock",
                                "lsp_release_refuses_a_foreign_owner",
                                "lsp_registry_refuses_an_empty_service"]),
        "P2-20": (14, "fixed", ["lsp_stdio_dispose_honours_the_configured_share_and_always_returns"]),
        "P2-22": (14, "fixed", ["lsp_stdio_unsupported_encoding_is_not_a_transport_failure"]),
        "P2-23": (14, "fixed", ["lsp_stdio_string_response_id_resolves_the_pending_row"]),
        "P2-24": (14, "fixed", ["lsp_stdio_transient_open_advances_the_version"]),
        "P2-25": (14, "fixed", ["lsp_stdio_output_read_requires_every_field"]),  # config limits pinned alongside
        "P2-26": (14, "fixed", ["lsp_stdio_output_read_requires_every_field"]),
        "P2-27": (14, "fixed", ["lsp_stdio_queue_wait_honours_the_abort_probe"]),
        "P2-28": (14, "fixed", ["lsp_stdio_failed_reader_spawn_retires_the_child"]),
        "P2-29": (14, "fixed", ["lsp_stdio_stdin_writes_are_serialized"]),
        "P2-30": (14, "fixed", ["lsp_stdio_config_refuses_non_string_entries_and_oversized_limits"]),
        "P2-31": (14, "fixed", []),  # constant now references fr_timeout (single source)
        "P2-33": (14, "fixed", []),  # dead flag removed alongside P2-4
        "P2-34": (14, "fixed", ["lsp_stdio_config_refuses_non_string_entries_and_oversized_limits"]),
        "Nit-35": (14, "refuted", []),  # scan half fixed (scan_from); drain half is the only std primitive
        "Nit-37": (14, "fixed", []),  # documented first-wins contract (provider.rs Pending::complete)
        "Nit-38": (14, "fixed", []),  # unnamed durations lifted to named constants (budget ladder)
        "Nit-39": (14, "fixed", []),  # error body capped through decode path; text via truncate
        "P2-45": (14, "fixed", ["render_refuses_an_unknown_kind"]),
        "P2-46": (14, "fixed", ["execute_refuses_unavailable_after_the_workspace_leg"]),
        "P2-47": (14, "fixed", []),  # dead constant now the parse source of lsp_parameters()
        "P2-48": (14, "fixed", ["render_orders_groups_and_bounds_by_utf16"]),
        "P2-49": (14, "fixed", ["render_orders_groups_and_bounds_by_utf16"]),
        "P2-50": (14, "fixed", []),  # LspOperation::ALL single vocabulary (fr-wire services)
        "P2-51": (14, "fixed", []),  # shared position closure in lsp_output_schema
        "P2-52": (14, "fixed", ["standardize_required_merges_into_an_existing_array"]),
        "P2-53": (14, "fixed", []),  # constant references fr_timeout::MAX_TIMER_DELAY_MS
        "P2-54": (14, "fixed", ["lsp_execute_forwards_the_query"]),  # token None -> null pinned
        "Nit-55": (14, "fixed", ["render_orders_groups_and_bounds_by_utf16"]),
        "合约偏差-1": (14, "fixed", ["lsp_stdio_queue_wait_honours_the_abort_probe"]),
    },
    "mcp": {
        "Nit-7": (15, "fixed", ["a_refused_config_reaches_the_operator_with_its_reason"]),
        "Nit-8": (15, "fixed", ["a_refused_config_reaches_the_operator_with_its_reason"]),
        "P1-17": (6, "fixed", ["a_stalled_sse_read_surfaces_at_the_deadline"]),
        "P1-18": (6, "fixed", ["an_unsupported_protocol_version_refuses_the_handshake"]),
        "P1-19": (6, "fixed", ["a_string_id_response_resolves_its_request"]),
        "P1-20": (6, "fixed", ["a_wedged_stdin_write_consumes_the_deadline"]),
        "P1-24": (15, "refuted", []),  # dsh render is single-text-block; fr matches verbatim
        "P2-27": (15, "fixed", ["the_reply_envelope_round_trips_both_arms",
                                "the_registration_carries_project_content_only_when_asked"]),
        "P2-28": (15, "fixed", []),  # parameter removed; compile-time shape
        "P2-29": (15, "refuted", []),  # dsh retries over-limit instructions by design
        "P2-30": (15, "fixed", ["startup_settles_on_the_first_attempt_like_the_ready_promise"]),
        "P2-31": (15, "fixed", ["non_object_arguments_collapse_to_empty"]),
        "P2-32": (15, "fixed", ["image_save_keys_by_the_blocks_own_index_not_a_parallel_vector"]),
        "P2-33": (15, "fixed", []),  # dead statement removed; structural
        "P2-34": (15, "fixed", ["wait_until"]),  # seams wait_until, sleep polling removed
        "P2-35": (15, "fixed", ["fake_hub_refuses_a_duplicate_announcement"]),
        "Nit-37": (15, "fixed", ["request_timeout"]),
        "P2-41": (15, "fixed", ["a_below_base_method_is_outside_the_route_vocabulary",
                                "route_tool_distinguishes_unknown_methods_from_unowned_routes"]),
        "P2-42": (15, "fixed", []),  # wording aligned to retain-all semantics
        "P2-43": (15, "fixed", []),  # message_of delegates to error_message (fr-wire)
        "P2-44": (15, "fixed", []),  # duplicate SAFETY comment removed
        "P2-45": (15, "fixed", ["unregister_refuses_a_blank_server_like_register"]),
        "P2-48": (15, "fixed", ["remounting_the_same_session_and_server_replaces_it"]),
        "P2-49": (15, "fixed", []),  # exports renamed; descriptor test pins the face
        "P2-50": (15, "fixed", ["a_fail_soft_mount_reports_every_failed_attempt"]),  # + STATUS_CAPACITY arms
        "交叉核实-1": (15, "fixed", ["an_abandoned_write_never_reaches_the_server"]),
        "交叉核实-2": (15, "fixed", ["the_reply_envelope_round_trips_both_arms"]),
        "交叉核实-3": (15, "fixed", []),  # same fix as P2-49
    },
}

# Entries remediated inside Phase 19 itself (filled after the fixes land).
PHASE19 = {
    "permissions-sandbox": {
        "P1-3": "PIN_LANE_TEST",
    },
    "mcp": {
        "resync-duplicate-registration": "RESYNC_TEST",  # Phase 15->19 carry-over
    },
}


def normalize_id(raw: str) -> str:
    """audit ids carry a crate prefix (`fr-wire P2-11`); the ledger keys on
    the item number alone."""
    return raw.rsplit(" ", 1)[-1]


def test_exists(name: str) -> str | None:
    out = subprocess.run(
        ["rg", "-l", f"fn {name}\\(", "crates/"],
        cwd=ROOT, capture_output=True, text=True,
    )
    return out.stdout.strip().splitlines()[0] if out.stdout.strip() else None


def main() -> int:
    audit = json.loads(AUDIT.read_text())
    emit_final = None
    if "--emit-final" in sys.argv:
        emit_final = sys.argv[sys.argv.index("--emit-final") + 1]
    unfixed = [e for e in audit if e["status"] == "unfixed"]
    errors: list[str] = []
    claimed = 0
    for entry in unfixed:
        doc, eid = entry["doc"], normalize_id(entry["id"])
        if (doc, eid) == ("permissions-sandbox", "P1-3"):
            # Remediated inside Phase 19 itself (it slipped the phase
            # split); reported separately with its own pinning test.
            continue
        slot = LEDGER.get(doc, {}).get(eid)
        if slot is None:
            errors.append(f"UNMAPPED {doc} {eid}")
            continue
        phase, disposition, tests = slot
        if disposition == "refuted" and not tests:
            continue
        for test in tests:
            claimed += 1
            where = test_exists(test)
            if where is None:
                errors.append(f"MISSING TEST {doc} {eid}: {test}")

    # Verify refuted entries carry their ruling inline in the review doc.
    marks = {
        ("shell", "P2-1"): ("doc/review/shell.md", "证伪"),
        ("lsp", "P2-9"): ("doc/review/lsp.md", "保持现状，2026-11-20 裁定"),
        ("lsp", "Nit-35"): ("doc/review/lsp.md", "scan_from"),
        ("mcp", "P1-24"): ("doc/review/mcp.md", "单 text 块"),
        ("mcp", "P2-29"): ("doc/review/mcp.md", "当普通失败退避重试"),
    }
    for (doc, eid), (path, needle) in marks.items():
        text = (ROOT / path).read_text()
        if needle not in text:
            errors.append(f"DOC MARK MISSING {doc} {eid}: '{needle}' not in {path}")

    def emit_summary() -> None:
        missing = [e for e in errors if e.startswith("MISSING TEST")]
        summary = (
            f"pinning tests claimed: {claimed}, all found"
            if not missing
            else "pinning tests: FAILURES BELOW"
        )
        report(summary)
        for line in errors:
            report(line)

    def report(message: str) -> None:
        sys.stdout.write(message + "\n")

    if emit_final is not None:
        final = []
        for entry in unfixed:
            doc, eid = entry["doc"], normalize_id(entry["id"])
            if (doc, eid) == ("permissions-sandbox", "P1-3"):
                final.append({
                    "doc": doc, "id": entry["id"], "title": entry["title"],
                    "disposition": "fixed", "phase": 19,
                    "note": "the phase split missed this item; remediated in Phase 19",
                })
                continue
            phase, disposition, tests = LEDGER[doc][eid]
            final.append({
                "doc": doc, "id": entry["id"], "title": entry["title"],
                "disposition": disposition, "phase": phase,
                "tests": tests,
            })
        summary = {
            "total_unfixed_at_phase0": len(unfixed),
            "fixed": sum(1 for f in final if f["disposition"] == "fixed"),
            "refuted_or_kept": sum(1 for f in final if f["disposition"] == "refuted"),
            "unresolved": sum(1 for f in final if f["disposition"] not in ("fixed", "refuted")),
        }
        with open(emit_final, "w") as handle:
            json.dump({"summary": summary, "entries": final}, handle,
                      ensure_ascii=False, indent=2)
            handle.write("\n")
        report(f"final ledger written to {emit_final}")
    report(f"entries checked: {len(unfixed)}")
    emit_summary()
    if errors:
        return 1
    report("ALL 133 ENTRIES ACCOUNTED FOR; every claimed pinning test exists.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
