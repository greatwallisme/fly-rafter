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
use editor::{undo, redo, insert_newline, submit, submit_follow_up, jump_user_prompt, jump_to_char, previous_boundary, move_caret, next_boundary, move_vertical, move_to_line_edge, is_newline_enter, delete_at, kill_to_line_start, kill_to_line_end, delete_word_backward, yank, yank_pop, word_left, word_right, delete_before, delete_word_forward, history_previous, history_next, insert};
mod overlays;
use overlays::{search_step, handle_plan_preview_key, handle_question_key, handle_approval_key, handle_rename_prompt_key, handle_picker_key, handle_search_key, handle_settings_key, question_other_insert};
mod panels;
use panels::{handle_secret_prompt_key, handle_info_panel_key, handle_terminal_key, handle_file_preview_key, handle_subagent_prompt_key, handle_subagent_preview_key, handle_subagent_panel_key, secret_insert, subagent_prompt_insert, handle_preview_chrome_key};
mod jobs;
use jobs::{handle_workflow_overlay_key, handle_job_output_key, handle_job_panel_key};

#[cfg(test)]
mod tests;
