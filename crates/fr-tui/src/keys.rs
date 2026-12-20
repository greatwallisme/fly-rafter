// Rust guideline compliant 2026-11-09
//! The single key router (PRD 18.2 key table).
//!
//! Modal precedence first (question, approval, masked credential prompt,
//! picker, info panel, terminal), then the global keys, then readline-style
//! editing and prompt history. The router mutates the model's local state and returns the actions that
//! need I/O (submit, command, interrupt, exit, answers, preset cycle).

mod actions;
pub use actions::{ApprovalChoice, KeyAction, handle_key};
mod editor;
pub use editor::handle_paste;
pub(crate) use editor::restore_history_draft;
use editor::{
    delete_at, delete_before, delete_word_backward, delete_word_forward, history_next,
    history_previous, insert, insert_newline, is_newline_enter, jump_to_char, jump_user_prompt,
    kill_to_line_end, kill_to_line_start, move_caret, move_to_line_edge, move_vertical,
    next_boundary, previous_boundary, redo, submit, submit_follow_up, undo, word_left, word_right,
    yank, yank_pop,
};
mod overlays;
use overlays::{
    handle_approval_key, handle_picker_key, handle_plan_preview_key, handle_question_key,
    handle_rename_prompt_key, handle_search_key, handle_settings_key, question_other_insert,
    search_step,
};
mod panels;
use panels::{
    handle_file_preview_key, handle_info_panel_key, handle_preview_chrome_key,
    handle_secret_prompt_key, handle_subagent_panel_key, handle_subagent_preview_key,
    handle_subagent_prompt_key, handle_terminal_key, secret_insert, subagent_prompt_insert,
};
mod jobs;
use jobs::{handle_job_output_key, handle_job_panel_key, handle_workflow_overlay_key};

#[cfg(test)]
mod tests;
