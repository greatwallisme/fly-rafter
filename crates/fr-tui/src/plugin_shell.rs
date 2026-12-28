// Rust guideline compliant 2026-11-09
//! The C-ABI dylib shell and the TUI entry loop.
//!
//! The shell carries the `tui-startup` facts relay, the
//! `tui-interaction` approval/question answerer endpoints, the event bus,
//! the crossterm polling thread, and the tokio select loop that owns the
//! terminal.
//!
//! Answerer endpoints are registered with the approval and user-questions
//! services at activation; the shell grants them the `tui-interaction`
//! capability (the D31 pattern). The serve arms park on the UI thread and
//! reply with the user's decision.

mod host_link;
pub(crate) use host_link::HostLink;
use host_link::{FRAME, MAX_FRAME_SPACING};
mod activation;
use activation::writeln_console;
pub(crate) use activation::writeln_stderr;
pub use activation::{
    DOUGONG_PLUGIN_EXPORTS, INTERACTION_METHOD_APPROVAL, INTERACTION_METHOD_DESCRIBE,
    INTERACTION_METHOD_QUESTION, PLUGIN_NAME, PROVIDED_INTERACTION, PROVIDED_STARTUP,
    STARTUP_METHOD_ADOPT_FACTS, STARTUP_METHOD_DESCRIBE, STARTUP_METHOD_FACTS,
};
mod state;
pub use state::{Ask, AskKind, BusEvent, ShellState};
use state::{
    COMMAND_CAPACITY, COMPLETION_CAPACITY, CONTEXT_PRESSURE_CAPACITY, CommandReply,
    CompletionReply, ContextPressureReply, ExitOutput, INTERACTION_WAIT_SLICE, InFlightGuard,
    KEY_CAPACITY, PROJECTION_CACHE_GET_PROJECTIONS_FROM_CACHE, PROJECTION_CACHE_SERVICE, UiCore,
    UiEvent, coalesce_bus, decode_event, fold_bus_pop, frame_spacing, resolve_alternate_screen,
    resolve_autocomplete_max_visible, resolve_editor_padding_x, resolve_exit_output,
    resolve_output_pad, resolve_show_hardware_cursor, resolve_show_reasoning,
    resolve_terminal_scrollback, resolve_theme,
};
mod dispatch;
use dispatch::call;
mod session_ops;
use session_ops::{
    adopt_session, clear_session, create_session_with_preset, delete_session, export_session,
    fork_picker, fork_session, listed_title, observe_session_via_persistence, relative_age,
    rename_session, rename_session_for, resume_picker, resumed_notice, set_session_archive,
    set_session_pin, switch_session,
};
mod presets_and_models;
use presets_and_models::{
    current_epoch_ms, cycle_preset, effort_picker, fetch_disabled_modules, fetch_preset_rows,
    host_preset_lister, model_picker, read_default_model, resolve_default_agent_preset,
    select_agent_preset, select_model, status_notice,
};
mod prompt_and_queue;
use prompt_and_queue::{
    allowlist_hit, apply_tui_mode, attach_path, dismiss_ide_pill, execute_command, interrupt_turn,
    persist_tui_setting, queue_notice, queue_picker, refresh_ide_state, resolve_command_card,
    restore_queue, restore_queue_item, submit_prompt, submit_prompt_mode,
};
mod completion;
pub use completion::file_completion_items_for_tests;
use completion::{completion_hints, completion_items, read_git_branch};
mod changes_and_preview;
mod panel_ops;
use changes_and_preview::{
    copy_text, interrupt_subagent, open_files_picker, open_session_preview, open_subagent_preview,
    paste_clipboard_image, read_file_preview, refresh_subagent_tree, run_changes,
    run_files_command, send_subagent_message, show_changes_diff, tree_picker,
};
use panel_ops::{
    begin_job_follow, fetch_changes_total, fetch_jobs_list, fetch_schedule_snapshot,
    kill_job_with_session, lifecycle_rows, lifecycle_subscribe, open_job_follow, poll_job_follow,
    remove_job_with_session, request_kill_job, request_remove_jobs, run_config, run_key,
    schedule_notice, schedule_picker, show_config_namespace, show_mcp, show_plugins,
    store_credential,
};

mod terminal_ops;
use terminal_ops::{
    attach_terminal, create_terminal, dispatch_terminal_send, fetch_terminal_count, open_terminal,
    open_url, poll_terminal, run_external_editor, run_terminal, suspend_terminal,
    sync_terminal_resize, take_open_url_failures,
};
mod ui_loop;
mod ui_loop_context;
mod ui_loop_handlers;
mod ui_loop_key_handlers;
mod ui_loop_local_effect_handlers;
use ui_loop::{EXIT_WINDOW_MS, run_ui};
mod worker_reply;
use worker_reply::{
    AuxWorkerGuard, FollowBatch, HistoryImport, WorkerReport, WorkerRequest, apply_worker_reply,
    spawn_aux_worker, spawn_history_import,
};
mod allocator;
use allocator::trim_allocator;

#[cfg(test)]
use activation::{DESCRIPTOR, setup, teardown};
#[cfg(test)]
use changes_and_preview::{base64_encode, message_preview_lines, show_changes_summary};
#[cfg(test)]
use completion::{
    CompletionHints, LOCAL_COMMANDS, collect_project_paths, command_completion_items,
    command_completion_items_with_hints, decorate_command_descriptions, file_completion_items,
    local_command_row, path_completion_items,
};
#[cfg(test)]
use dispatch::serve_interaction;
#[cfg(test)]
use panel_ops::{parse_utc_instant_ms, run_jobs_command};
#[cfg(test)]
use presets_and_models::{permission_catalog, preset_roster};
#[cfg(test)]
use prompt_and_queue::{
    resolve_mention_path, session_references, sync_queue_from_inbox, user_content_blocks,
};
#[cfg(test)]
use state::{ASK_CAPACITY, resolve_exit_transcript};
#[cfg(test)]
use terminal_ops::{
    close_terminal, rename_terminal, resume_terminal_after_editor, send_terminal_deposit,
    suspend_terminal_for_editor, terminal_picker,
};
#[cfg(test)]
use ui_loop::{
    Args, handle_context_pressure_reply, map_poll_event, parse_args, refresh_after_mode_switch,
    request_context_pressure,
};
#[cfg(test)]
use worker_reply::{WorkerReply, send_worker_report};

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests_lifecycle;

#[cfg(test)]
mod tests_interactions;

#[cfg(test)]
mod tests_presets;

#[cfg(test)]
mod tests_completion;

#[cfg(test)]
mod tests_queue;

#[cfg(test)]
mod tests_panels;

#[cfg(test)]
mod tests_rendering;

#[cfg(test)]
mod tests_terminal_ops;
