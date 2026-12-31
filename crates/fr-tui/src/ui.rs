// Rust guideline compliant 2026-11-09
//! The band-stack renderer (PRD 18.2): header, timeline, docked task
//! panel, activity row, input, queued preview, help rows, and the greedy
//! footer, plus the approval and question overlays.
//!
//! `draw` never panics on degenerate frames: every band clamps and the
//! extreme-short-terminal ladder drops the optional bands in order.

mod frame;
mod view_view;
pub use frame::{MIN_INPUT_ROWS, caret_position, draw, max_input_rows, measure_input_rows};
use frame::{
    format_activity_duration, format_relative_ms, format_token_count, permission_preset_label,
};
use view_view::draw_tui_view;
mod text_layout;
pub use text_layout::format_elapsed;
use text_layout::{
    adaptive_overlay_rect, approval_overlay_rect, bordered_inner, cell, display_width, fg,
    filter_window, picker_overlay_rect, place_focused_cursor, preview_overlay_rect,
    question_overlay_rect, render_bottom_rows, render_scrollbar, render_scrolled_rows,
    rule_with_hint, scroll_status, search_overlay_rect, search_snippet, secret_overlay_rect,
    selected_style, split_boundary, wrap_styled_line, wrapped_plain_preview,
};
pub(crate) use text_layout::{truncate_to_width, wrapped_height};
mod timeline_cache;
use timeline_cache::{refresh_stream_cache, refresh_timeline_cache};
mod composer_view;
#[cfg(test)]
use composer_view::input_row_spans;
use composer_view::{activity_text, completion_label_spans, queue_band_lines, queue_band_rows};
mod timeline_view;
mod tool_view;
use timeline_view::{
    apply_selection_highlight, block_lines, borrow_line, borrow_lines,
    contains_reference_definition, highlight_search_line, md_colors, reasoning_style,
    render_timeline,
};
use tool_view::{command_lines, language_for_path, tool_lines};
mod sidebar_view;
pub use sidebar_view::{HELP_ROWS, help_lines};
use sidebar_view::{
    format_bytes, format_job_duration, job_panel_height, normalize_job_detail,
    render_delegation_card, render_goal_strip, render_job_panel, render_jobs_strip,
    render_task_panel, render_task_strip, running_summary_rows, subagent_progress_suffix,
    subagent_prompt_rect, subagent_prompt_rows, subagent_status_label, subagent_status_marker,
    subagent_status_style, subagent_tree_prefix, subagent_usage_text, todo_panel_height,
};
mod subagent_view;
use subagent_view::{
    draw_subagent_preview, draw_subagent_prompt, render_subagent_panel, subagent_panel_height,
};
mod overlay_view;
use overlay_view::{
    draw_approval, draw_picker, draw_plan_preview, draw_question, draw_rename_prompt,
    draw_search_panel, draw_settings,
};
mod panel_view;
use panel_view::{
    PreviewDrawInfo, apply_preview_search, draw_file_preview, draw_info_panel, draw_inline_spans,
    draw_inline_text, draw_job_output, draw_preview_card, draw_secret_prompt, draw_terminal,
    preview_footer_text, sync_preview_search, truncate_line_spans,
};

#[cfg(test)]
use frame::{InputFocus, footer_lines, input_focus, permission_footer_state};
#[cfg(test)]
use panel_view::file_preview_lines;
#[cfg(test)]
use timeline_cache::refresh_reasoning_cache;
#[cfg(test)]
use timeline_view::{reasoning_lines, user_lines};
#[cfg(test)]
use tool_view::{
    bash_lines, edit_diff_lines, first_line, read_lines, tool_argument_summary, write_lines,
};

#[cfg(test)]
mod notice_render_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod read_image_tests;

#[cfg(test)]
mod present_tests;

#[cfg(test)]
mod render_input_tests;

#[cfg(test)]
mod ide_tests;

#[cfg(test)]
mod render_overlay_tests;
