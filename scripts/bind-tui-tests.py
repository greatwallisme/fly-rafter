#!/usr/bin/env python3
"""Bind the implemented M2 TUI and commands scenarios to real cargo test
selectors (the M2 seven-step close-out; the binding discipline in
doc/binding-audit.md section 7 applies unchanged).

Idempotent: each pair verifies the selector before replacing it, so a
`draft-specs` regeneration followed by this script re-applies the map.
Scenarios whose behavior has no proving test stay pending_*.
"""

import sys
from pathlib import Path

TUI = Path("specs/generated/task-req-fr-tui-tui.spec.md")
COMMANDS = Path("specs/generated/task-req-fr-commands-requirement.spec.md")

TUI_PAIRS = [
    ("事件 fold 进状态只读渲染", "event_fold_renders_only_from_the_event_sequence"),
    ("多事件源单循环汇聚", "ui_core_merges_every_source_through_the_loop_channels"),
    ("极矮终端按序降级", "short_terminal_degrades_in_order_without_panicking"),
    ("手动滚动暂停与恢复 auto-follow", "manual_scroll_pauses_and_resumes_auto_follow"),
    ("docked 卡不遮挡时间线", "docked_cards_do_not_cover_the_timeline"),
    ("footer 贪心打包", "footer_packs_segments_greedily_into_rows"),
    ("Ctrl+C 中断运行中会话", "ctrl_c_interrupts_while_running_and_double_tap_exits_idle"),
    ("idle 双击 Ctrl+C 退出", "double_ctrl_c_within_the_window_exits_and_expiry_rearms"),
    ("多行输入与整段粘贴", "multiline_keys_and_whole_paste"),
    ("Shift+Tab 循环权限模式", "shift_tab_cycles_through_the_three_presets"),
    ("上下方向翻 prompt 历史带 draft 保护", "up_and_down_browse_prompt_history"),
    ("PageUp PageDown 与滚轮滚动", "pageup_pagedown_page_by_five"),
    ("y a n 单键直判", "approval_y_a_n_are_single_key_decisions"),
    ("Esc 永远可退出审批 modal", "esc_and_ctrl_c_always_close_the_approval_modal"),
    ("超长命令全文标注", "long_approval_command_keeps_the_tail_visible"),
    ("数字直选与多选", "question_pages_space_and_review"),
    ("未闭合表格 holdback", "unclosed_table_is_held_back_until_closed"),
    ("NO_COLOR 降级", "no_color_mode_renders_without_any_foreground"),
    ("工具卡三态", "tool_card_renders_queued_running_and_settled_states"),
    ("TerminalGuard RAII 恢复", "terminal_guard_restores_every_mode_in_reverse_order"),
    ("CI 环境降级", "ci_and_non_tty_environments_degrade"),
    ("四搬运模块保留出处头注释", "ported_modules_keep_their_provenance_headers"),
    ("命令与文件补全 debounce", "completion_debounce_ranks_command_and_file_candidates"),
    ("Enter 发送与 ? 帮助", "enter_sends_and_question_mark_opens_help"),
    ("Ctrl+O T R 面板", "ctrl_o_t_r_toggle_the_three_panels"),
    ("kitty 协议探测降级", "kitty_probe_degrades_to_the_legacy_key_encoding"),
    ("不复刻 dsh pi-tui 交互形态", "dsh_pi_tui_controls_are_not_fr_acceptance"),
    ("键位 Enter", "enter_submits_the_input"),
    ("键位 Ctrl+Enter", "ctrl_enter_and_alt_enter_insert_newlines"),
    ("键位 Alt+Enter", "ctrl_enter_and_alt_enter_insert_newlines"),
    ("键位 Ctrl+J", "ctrl_j_inserts_a_newline"),
    ("键位 行尾反斜杠加 Enter", "trailing_backslash_enter_inserts_a_newline"),
    ("键位 Backspace", "backspace_and_delete_remove_characters"),
    ("键位 Delete", "backspace_and_delete_remove_characters"),
    ("键位 左方向", "left_and_right_move_the_caret"),
    ("键位 右方向", "left_and_right_move_the_caret"),
    ("键位 Home", "home_and_end_move_within_the_line"),
    ("键位 End", "home_and_end_move_within_the_line"),
    ("键位 Ctrl+A", "ctrl_a_and_e_move_the_caret"),
    ("键位 Ctrl+E", "ctrl_a_and_e_move_the_caret"),
    ("键位 Ctrl+U", "ctrl_u_clears_the_line"),
    ("键位 上方向", "up_and_down_browse_prompt_history"),
    ("键位 下方向", "up_and_down_browse_prompt_history"),
    ("键位 Ctrl+C", "ctrl_c_interrupts_or_arms_exit"),
    ("键位 Esc", "esc_interrupts_a_running_turn"),
    ("键位 PageUp", "pageup_pagedown_page_by_five"),
    ("键位 PageDown", "pageup_pagedown_page_by_five"),
    ("键位 Shift+Tab", "shift_tab_signals_the_preset_cycle"),
    ("键位 Ctrl+O", "ctrl_o_toggles_the_latest_tool"),
    ("键位 Ctrl+T", "ctrl_t_toggles_the_task_panel"),
    ("键位 Ctrl+R", "ctrl_r_toggles_the_subagent_panel"),
    ("键位 ?", "question_mark_toggles_help_on_empty_input"),
    ("键位 滚轮", "wheel_scrolls_one_row"),
    (
        "fr tui 启动 tui profile 并创建会话",
        "tmux_smoke_covers_approvals_questions_holdback_and_exit",
    ),
    ("fr tui --session-id 采纳持久会话", "adopt_session_preflight_rejections"),
    (
        "采纳会话的 resume 载荷携带当前配置路由",
        "adopt_session_resumes_with_the_configured_route",
    ),
    (
        "已认领预览行随 turn 终结消减",
        "claimed_preview_rows_clear_when_the_turn_ends_without_admission",
    ),
    ("fr tui --help 不启动 UI", "tui_help_prints_usage_and_exits_zero"),
    (
        "答案器端点注册与反注册",
        "setup_registers_and_teardown_unregisters_the_answerers",
    ),
    (
        "审批 ask 回 allowed-once 与 y/a/n 直判",
        "approval_answers_ride_the_endpoint_replies",
    ),
    (
        "a 的会话 allowlist 命中不再弹卡",
        "approval_subject_resolves_without_the_tool_card",
    ),
    (
        "问题 ask 回答案批与取消",
        "question_answers_and_cancellation_ride_the_endpoint_replies",
    ),
    ("plan-review intent 的 Approve 与拒绝", "plan_review_approve_and_reject"),
    ("命令执行经广播事件渲染", "command_results_render_once_from_the_done_event"),
    (
        "Enter 的 followup 与 steer 语义",
        "submit_targets_followup_when_idle_and_steer_when_running",
    ),
    ("非 TTY 明确报错", "tui_without_a_tty_fails_closed"),
    (
        "双击 Ctrl+C 退出与终端恢复",
        "tmux_smoke_covers_approvals_questions_holdback_and_exit",
    ),
    (
        "tmux 实机烟雾脚本",
        "tmux_smoke_covers_approvals_questions_holdback_and_exit",
    ),
    (
        "审批 ask 携带 command subject",
        "request_forwards_the_subject_to_the_answerer",
    ),
    ("失败 /details 不进入 commands 分支", "failed_details_stay_local"),
    (
        "裸 /model 打开可过滤模型选择器并标当前路由",
        "model_picker_offers_every_route_and_selects_the_current_one",
    ),
    (
        "/model <route> 切换当前模型路由",
        "select_model_applies_the_live_options_and_durable_pick",
    ),
    (
        "/model 选中声明 efforts 的模型后进入第二级 effort 选择器",
        "effort_picker_offers_declared_efforts_with_the_default_current",
    ),
    ("/status 输出只读诊断摘要", "status_notice_reports_the_authoritative_status_and_usage"),
    (
        "裸 /resume 打开可过滤会话选择器",
        "resume_picker_filters_subagents_and_titles_cold_rows_from_the_cache",
    ),
    (
        "/resume <id> 切换并处置旧会话",
        "switch_session_replays_the_target_before_disposing_the_current_one",
    ),
    (
        "/resume 选择器 Ctrl+V 预览候选会话",
        "session_preview_renders_the_selected_session_tail",
    ),
    (
        "选择器用键入过滤与 Enter 确认，无需输入 id",
        "a_picker_filters_and_confirms_without_typing_an_id",
    ),
    (
        "Esc 取消选择器且保留草稿",
        "esc_cancels_the_picker_and_keeps_the_draft",
    ),
    (
        "选择器覆盖层渲染标题、行、过滤行与按键提示",
        "the_picker_overlay_renders_rows_filter_and_hint",
    ),
    (
        "/schedule 无 id 的 delete/history 打开提醒选择器",
        "schedule_picker_offers_titles_instead_of_ids",
    ),
    (
        "/queue 无位置的 drop/steer 打开队列选择器",
        "queue_picker_carries_the_message_id_and_position",
    ),
    (
        "/queue edit 无位置时预填编辑行",
        "queue_edit_draft_prefills_the_command_with_the_selected_item",
    ),
    (
        "裸 /attach 打开文件浏览器并把选中文件写入草稿",
        "attach_picker_uses_the_attach_kind_and_title",
    ),
    (
        "裸 /fork 打开 checkpoint 选择器",
        "fork_picker_offers_the_end_and_each_user_prompt",
    ),
    (
        "裸 /files 打开可导航文件浏览器",
        "files_picker_browses_directories_and_opens_a_file_preview",
    ),
    ("/new 是 /clear 的本地别名", "session_commands_are_local_effects"),
    ("/rename <title> 重命名会话", "rename_updates_the_header_title"),
    (
        "/fork 建立 seeded 子会话并切换",
        "fork_creates_a_seeded_child_and_switches_to_it",
    ),
    ("采纳预检允许 seeded fork、拒绝 subagent", "adopt_session_preflight_rejections"),
    (
        "TUI 挂载 schedule 后 /schedule 管理提醒",
        "schedule_notice_lists_and_deletes_reminders",
    ),
    (
        "/queue 按位置删除、编辑或 steer 排队消息",
        "queue_notice_drops_edits_and_steers_by_position",
    ),
    (
        "@图片提及进入 image 内容块",
        "image_mentions_and_session_references_enter_the_user_content",
    ),
    (
        "@session 引用注入有界上下文",
        "image_mentions_and_session_references_enter_the_user_content",
    ),
    (
        "/pin 与 /archive 走 workspace 注册表",
        "pin_and_archive_call_the_workspace_registry",
    ),
    (
        "Shift+Tab 的权限循环读取 catalog",
        "permission_catalog_values_drive_the_shift_tab_cycle",
    ),
    ("footer 呈现 plan 与 goal 状态", "footer_shows_plan_and_goal_state"),
    (
        "/plan show 打开最近提交的计划",
        "the_latest_submitted_plan_wins_and_malformed_cards_are_ignored",
    ),
    (
        "plan-review 问题内 Ctrl+P 打开完整计划",
        "a_plan_review_question_opens_and_scrolls_the_full_plan_overlay",
    ),
    (
        "plan overlay 渲染 Markdown 且退化帧不 panic",
        "plan_overlay_renders_markdown_and_scrolls",
    ),
    (
        "Ctrl+R 子代理面板的打开/中断/发消息",
        "the_subagent_panel_opens_interrupts_and_composes_messages",
    ),
    (
        "子代理只读预览滚动且不切父会话",
        "a_child_preview_closes_and_scrolls_without_changing_the_session",
    ),
    (
        "子代理动作走真实服务面",
        "subagent_actions_open_preview_interrupt_and_send",
    ),
    (
        "子代理预览与消息编辑器渲染",
        "subagent_preview_and_message_overlays_render",
    ),
    (
        "/jobs 列出、预览并 kill 后台任务",
        "the_jobs_command_lists_previews_and_kills",
    ),
    (
        "jobs 面板的 Enter 与 k 键",
        "the_jobs_panel_opens_output_and_kills_without_the_input_line",
    ),
    (
        "jobs 面板与输出 overlay 渲染",
        "the_jobs_panel_and_output_preview_render",
    ),
    (
        "/files 列目录并预览文本",
        "the_files_command_lists_and_previews_text",
    ),
    ("文件预览滚动与关闭", "a_file_preview_scrolls_and_closes"),
    (
        "文件预览渲染与退化帧",
        "the_file_preview_renders_text_and_clips_degenerate_frames",
    ),
    ("turn 结束取消 pending 审批", "turn_end_cancels_pending_approval"),
    ("turn 结束取消 pending 提问", "turn_end_cancels_pending_question"),
    (
        "agent error 取消 pending 交互",
        "agent_error_cancels_pending_interactions",
    ),
    (
        "切会话取消 pending 交互",
        "session_switch_cancels_pending_interactions",
    ),
    (
        "ask lane 满时 fail-closed",
        "a_full_ask_lane_answers_the_fail_closed_delegate",
    ),
    ("/plugins 列出 profile 行", "plugins_picker_lists_the_profile_rows"),
    (
        "/mcp 列出当前会话 active server",
        "mcp_lists_active_servers_for_the_session",
    ),
    (
        "/config 列出 namespace 且不泄密",
        "config_picker_renders_namespaces_without_secrets",
    ),
    (
        "/key 掩码并写入 credential store",
        "key_prompt_masks_the_secret_and_writes_the_store",
    ),
    ("/key unset 删除引用", "key_unset_removes_the_reference"),
    ("/key 秘密不进历史", "key_never_records_the_secret"),
    (
        "/changes 打开最近 turn 摘要",
        "changes_summary_opens_the_latest_turn",
    ),
    (
        "/changes diff 查看选中文件",
        "changes_diff_opens_the_selected_file",
    ),
    (
        "/changes 无记录提示",
        "changes_without_a_marker_reports_no_changes",
    ),
    (
        "/terminal 列出 retained 会话",
        "terminal_picker_lists_retained_sessions",
    ),
    (
        "/terminal new 发送 create 文档",
        "terminal_new_sends_the_create_document",
    ),
    (
        "/terminal attach 折叠 snapshot",
        "terminal_attach_folds_the_snapshot",
    ),
    (
        "/terminal poll 追加输出与状态",
        "terminal_poll_appends_output_and_updates_state",
    ),
    (
        "/terminal 输入序列连续",
        "terminal_input_sequence_is_contiguous",
    ),
    (
        "/terminal overlay 独占按键与 Esc detach",
        "terminal_overlay_owns_keys_and_esc_detaches",
    ),
]

COMMANDS_PAIRS = [
    ("正则与 rawInput 保真", "preserves_the_raw_remainder_verbatim"),
    ("重名与遮蔽", "registry_layers_shadow_and_refuse_duplicates"),
    ("run 与 done 配对", "run_and_done_pair_on_success_and_throw"),
    ("附件拒绝文案", "attachment_refusals_settle_after_the_run"),
    ("/goal 语法族", "goal_syntax_family_maps_every_branch"),
    ("/goal 附件规则", "goal_attachments_ride_exactly_one_followup"),
    ("/compact 全分支", "compact_branches_map_to_the_fixed_texts"),
    ("/feedback 与 /permission", "feedback_and_permission_map_the_service_replies"),
    ("/plan 文案族", "plan_command_maps_outcomes_and_steers_messages"),
    ("/help 未注册", "help_is_not_registered_and_non_command_lines_never_execute"),
    (
        "任务文本不触发命令分发",
        "help_is_not_registered_and_non_command_lines_never_execute",
    ),
    ("未命中保草稿", "command_results_render_once_from_the_done_event"),
    ("服务 list 描述符与排序", "service_list_returns_sorted_descriptors_without_handlers"),
    ("未命中不写日志", "admission_misses_write_nothing"),
    ("recordInput:false 省略 args", "record_input_false_omits_args_but_delivers_the_raw_input"),
    ("command/run 携带 source", "logs_a_paired_run_and_done_and_acknowledges_the_client"),
    ("commands/change 广播", "request_change_broadcast_is_one_per_registration"),
    ("command/executed 提交方 ack", "executed_ack_matches_the_done_settlement"),
    ("/feedback 成功文案无匿名行", "feedback_and_permission_map_the_service_replies"),
    ("/goal 经 goal 服务全分支", "goal_status_block_covers_every_phase"),
    ("/plan 控制器的 pending 与 narration", "plan_pending_and_narration"),
]


def bind(spec: Path, pairs: list[tuple[str, str]]) -> int:
    text = spec.read_text(encoding="utf-8")
    bound = 0
    for title, selector in pairs:
        header = f"Scenario: {title}\n  Test: "
        start = text.find(header)
        if start < 0:
            raise SystemExit(f"{spec}: scenario not found: {title}")
        value_start = start + len(header)
        value_end = text.find("\n", value_start)
        current = text[value_start:value_end]
        if current == selector:
            bound += 1
            continue
        if not current.startswith("pending_"):
            raise SystemExit(
                f"{spec}: scenario {title!r} carries an unexpected selector {current!r}"
            )
        text = text[:value_start] + selector + text[value_end:]
        bound += 1
    spec.write_text(text, encoding="utf-8")
    return bound


def main() -> None:
    tui = bind(TUI, TUI_PAIRS)
    commands = bind(COMMANDS, COMMANDS_PAIRS)
    sys.stdout.write(
        f"bound {tui} tui scenarios and {commands} commands scenarios\n"
    )


if __name__ == "__main__":
    main()
