// Rust guideline compliant 2026-11-09
//! The single key router (PRD 18.2 key table).
//!
//! Modal precedence first (question, approval, masked credential prompt,
//! picker, info panel, terminal), then the global keys, then readline-style
//! editing and prompt history. The router mutates the model's local state and returns the actions that
//! need I/O (submit, command, interrupt, exit, answers, preset cycle).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

use crate::input_layout;
use crate::model::{
    EditAction, InputSnapshot, JumpDirection, Model, QuestionDialog, QuestionOtherEdit,
};
use crate::paste;
use crate::picker::{PickerChoice, PickerKind};

/// One approval decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalChoice {
    /// The one-shot grant.
    AllowedOnce,
    /// The one-shot grant plus the session allowlist entry.
    AllowedSession,
    /// The fail-closed refusal.
    Rejected,
    /// Withdraw the ask without deciding it (the dsh `'cancelled'` outcome).
    ///
    /// The approval contract (Q3A) and the card's footer both promise
    /// "ctrl+c cancel request": the asker settles `cancelled`, which the
    /// tool pipeline turns into a cancellation rather than a denial.
    Cancelled,
}

/// An action the event loop must execute.
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "the answer batch carries serde_json::Value, whose number domain is not Eq"
)]
#[derive(Debug, Clone, PartialEq)]
pub enum KeyAction {
    /// Nothing to do.
    None,
    /// Submit the input buffer (plain prompt).
    Submit(String),
    /// Submit a follow-up prompt while a turn is running (Alt+Enter).
    FollowUp(String),
    /// Restore every unclaimed queued prompt to the editor (Alt+Up).
    RestoreQueue,
    /// Submit one slash command line.
    Command(String),
    /// Request the running turn's cancellation.
    Interrupt,
    /// Quit with the given code.
    Exit(u32),
    /// Arm the idle double-Ctrl+C exit window.
    ArmExit,
    /// Cycle the permission preset (Shift+Tab).
    CyclePreset,
    /// Answer the pending approval.
    AnswerApproval(ApprovalChoice),
    /// Answer the pending question batch.
    AnswerQuestion(serde_json::Value),
    /// Decline the pending question (the `ASK_CANCELLED` arm).
    CancelQuestion,
    /// Open the highlighted child session in the read-only preview.
    SubagentOpen(String),
    /// Interrupt the highlighted child session.
    SubagentInterrupt(String),
    /// Send one parent-to-child message.
    SubagentSend {
        /// The target child session.
        target: String,
        /// The message text.
        text: String,
    },
    /// Open one job's retained output preview.
    JobShow(String),
    /// Kill one background job.
    JobKill(String),
    /// Confirm the open picker's selected row (the host performs the
    /// action the picker kind names).
    PickerConfirm(PickerChoice),
    /// Preview the open picker's selected session (Ctrl+V; the host
    /// opens the read-only preview overlay and leaves the picker open).
    PickerPreview(PickerChoice),
    /// Submit the masked credential prompt (`/key <ref>`).
    SecretSubmit {
        /// The credential reference.
        reference: String,
        /// The secret value (the host clears it after the service call).
        value: String,
    },
    /// Send bytes to the open terminal attach stream.
    TerminalSend(String),
    /// Open the current composed text in `$VISUAL`/`$EDITOR`.
    EditExternal(String),
    /// Copy text to the system clipboard (Ctrl+X fallback to the last
    /// assistant message).
    CopyText(String),
    /// Copy the active screen selection to the clipboard (Ctrl+X or
    /// copy-on-select after a mouse drag).
    CopySelection(String),
    /// Copy the active read-only preview's contents to the clipboard.
    CopyPreview(String),
    /// Copy the active picker's selected row value to the clipboard.
    CopyPicker(String),
    /// Paste a raster image from the system clipboard (Ctrl+V).
    PasteClipboardImage,
    /// Suspend the TUI process (Ctrl+Z, the pi `app.suspend` default).
    Suspend,
    /// Rename one stored session from the resume picker (`Ctrl+R` submit).
    RenameSession {
        /// The session id to rename.
        target: String,
        /// The new title.
        title: String,
    },
    /// One interactive `/settings` value changed (the loop updates the
    /// palette and persists the value).
    SettingChanged {
        /// The config key.
        key: String,
        /// The effective typed value.
        value: serde_json::Value,
    },
}

/// Executes one configured key-binding action when the key is not consumed
/// by a modal overlay or the completion menu.
#[expect(
    clippy::too_many_lines,
    reason = "the action dispatch mirrors the keymap registry one arm per action"
)]
fn dispatch_keymap_action(model: &mut Model, action: &str, now_ms: i64) -> Option<KeyAction> {
    match action {
        "search" => {
            model.search = Some(crate::search::SearchState::default());
            Some(KeyAction::None)
        }
        "external-editor" => Some(KeyAction::EditExternal(model.expanded_input())),
        "copy-assistant" => model
            .blocks
            .iter()
            .rev()
            .find_map(|block| match block {
                crate::model::Block::Assistant(text) => Some(KeyAction::CopyText(text.clone())),
                _ => None,
            })
            .or(Some(KeyAction::None)),
        "paste-image" => Some(KeyAction::PasteClipboardImage),
        "undo" => {
            undo(model);
            Some(KeyAction::None)
        }
        "redo" => {
            redo(model);
            Some(KeyAction::None)
        }
        "newline" => {
            insert_newline(model, true, now_ms);
            Some(KeyAction::None)
        }
        "submit" => Some(submit(model)),
        "help" if model.input.is_empty() => {
            model.help = !model.help;
            if model.help {
                model.help_scroll = 0;
            }
            Some(KeyAction::None)
        }
        "task-panel" => {
            model.toggle_task_panel();
            Some(KeyAction::None)
        }
        "subagent-panel" => {
            model.subagent_panel = !model.subagent_panel;
            Some(KeyAction::None)
        }
        "toggle-card" => {
            if let Some(expanded) = model.toggle_tool_cards() {
                model.set_toast(
                    if expanded {
                        "Tool output: expanded"
                    } else {
                        "Tool output: collapsed"
                    },
                    now_ms,
                );
            }
            Some(KeyAction::None)
        }
        "scroll-half-page-up" => {
            scroll_half_page(model, -1);
            Some(KeyAction::None)
        }
        "scroll-half-page-down" => {
            scroll_half_page(model, 1);
            Some(KeyAction::None)
        }
        "scroll-line-up" => {
            model.scroll_by(-1);
            Some(KeyAction::None)
        }
        "scroll-line-down" => {
            model.scroll_by(1);
            Some(KeyAction::None)
        }
        "scroll-top" => {
            model.scroll_to_top();
            Some(KeyAction::None)
        }
        "scroll-bottom" => {
            model.scroll_to_bottom();
            Some(KeyAction::None)
        }
        "search-next" => {
            search_step(model, 1);
            Some(KeyAction::None)
        }
        "search-previous" => {
            search_step(model, -1);
            Some(KeyAction::None)
        }
        "follow-up" => Some(if model.running {
            submit_follow_up(model)
        } else {
            submit(model)
        }),
        "restore-queue" => Some(KeyAction::RestoreQueue),
        "previous-prompt" => {
            jump_user_prompt(model, -1);
            Some(KeyAction::None)
        }
        "next-prompt" => {
            jump_user_prompt(model, 1);
            Some(KeyAction::None)
        }
        "suspend" => Some(KeyAction::Suspend),
        _ => None,
    }
}

/// Maps the composer caret to its screen cell in the last drawn frame.
fn input_caret_point(model: &Model) -> Option<crate::model::SelectionPoint> {
    let input = model.frame.input;
    if input.width == 0 || input.height == 0 {
        return None;
    }
    let layout = crate::input_layout::layout(&model.input, model.caret, model.input_width);
    let visible = usize::from(input.height);
    let caret_row = usize::from(layout.caret_row);
    let max_scroll = layout.rows.len().saturating_sub(visible);
    let mut scroll = usize::from(model.input_scroll).min(max_scroll);
    if caret_row < scroll {
        scroll = caret_row;
    } else if caret_row >= scroll + visible {
        scroll = caret_row + 1 - visible;
    }
    let row = input.y + u16::try_from(caret_row.saturating_sub(scroll)).unwrap_or(u16::MAX);
    let column = input.x + layout.caret_col.min(input.width.saturating_sub(1));
    Some(crate::model::SelectionPoint { column, row })
}

/// Routes one key press.
#[expect(
    clippy::too_many_lines,
    reason = "the single key router mirrors the PRD 18.2 table"
)]
pub fn handle_key(model: &mut Model, key: KeyEvent, now_ms: i64) -> KeyAction {
    if key.kind == crossterm::event::KeyEventKind::Release {
        return KeyAction::None;
    }
    if let Some(direction) = model.pending_jump.take() {
        if let KeyCode::Char(target) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            jump_to_char(model, target, direction);
        }
        return KeyAction::None;
    }
    if model.plan_preview.is_some() {
        return handle_plan_preview_key(model, key);
    }
    if model.question.is_some() {
        return handle_question_key(model, key);
    }
    if model.approval.is_some() {
        return handle_approval_key(model, key);
    }
    if model.secret_prompt.is_some() {
        return handle_secret_prompt_key(model, key);
    }
    if model.rename_prompt.is_some() {
        return handle_rename_prompt_key(model, key);
    }
    if model.picker.is_some() {
        return handle_picker_key(model, key);
    }
    if model.info_panel.is_some() {
        return handle_info_panel_key(model, key);
    }
    if model.terminal.is_some() {
        return handle_terminal_key(model, key);
    }
    if model.file_preview.is_some() {
        return handle_file_preview_key(model, key);
    }
    if model.subagent_prompt.is_some() {
        return handle_subagent_prompt_key(model, key);
    }
    if model.subagent_preview.is_some() {
        return handle_subagent_preview_key(model, key);
    }
    if model.workflow_overlay.is_some() {
        return handle_workflow_overlay_key(model, key);
    }
    if model.subagent_panel {
        return handle_subagent_panel_key(model, key);
    }
    if model.job_output.is_some() {
        return handle_job_output_key(model, key);
    }
    if model.job_panel {
        return handle_job_panel_key(model, key);
    }
    if model.help
        && !(key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
    {
        match key.code {
            KeyCode::Esc | KeyCode::Char('?' | 'q') => model.help = false,
            KeyCode::Up => model.help_scroll = model.help_scroll.saturating_sub(1),
            KeyCode::Down => model.help_scroll = model.help_scroll.saturating_add(1),
            KeyCode::PageUp => model.help_scroll = model.help_scroll.saturating_sub(10),
            KeyCode::PageDown => model.help_scroll = model.help_scroll.saturating_add(10),
            KeyCode::Home => model.help_scroll = 0,
            KeyCode::End => model.help_scroll = u16::MAX,
            _ => {}
        }
        return KeyAction::None;
    }
    if model.search.is_some() {
        return handle_search_key(model, key);
    }
    if model.settings.is_some() {
        return handle_settings_key(model, key);
    }
    let completion_visible = model.completion.is_some()
        || ((model.completion_loading || model.completion_empty)
            && model.completion_query.is_some());
    if completion_visible {
        match key.code {
            KeyCode::Up => {
                if let Some(menu) = model.completion.as_mut() {
                    menu.move_up();
                }
                return KeyAction::None;
            }
            KeyCode::Down => {
                if let Some(menu) = model.completion.as_mut() {
                    menu.move_down();
                }
                return KeyAction::None;
            }
            KeyCode::PageUp => {
                let page = usize::from(model.autocomplete_max_visible.max(3));
                if let Some(menu) = model.completion.as_mut() {
                    for _ in 0..page {
                        menu.move_up();
                    }
                }
                return KeyAction::None;
            }
            KeyCode::PageDown => {
                let page = usize::from(model.autocomplete_max_visible.max(3));
                if let Some(menu) = model.completion.as_mut() {
                    for _ in 0..page {
                        menu.move_down();
                    }
                }
                return KeyAction::None;
            }
            KeyCode::Tab => {
                // A stale menu answers an older query: applying one of its
                // rows would splice text from a query the operator already
                // left behind. Up/Down still browse, Esc still closes.
                if model.completion.is_some() && !model.completion_stale {
                    let _applied = model.apply_completion();
                }
                return KeyAction::None;
            }
            KeyCode::Enter => {
                if model.completion.is_some() {
                    if model.completion_stale {
                        // The stale rows answer a newer edit; consume the
                        // Enter rather than splicing them into the buffer.
                        return KeyAction::None;
                    }
                    // Enter confirms the selected completion. A slash-command
                    // name completion then falls through to submit the command
                    // (pi's `confirmAutocomplete` -> `submit` contract); file
                    // and path completions only insert the candidate.
                    let command = model
                        .completion_query
                        .as_ref()
                        .is_some_and(|query| query.kind == crate::model::CompletionKind::Command);
                    let _applied = model.apply_completion();
                    if !command {
                        return KeyAction::None;
                    }
                }
                // Loading/empty menu states have no candidate to confirm;
                // Enter still submits the current line.
            }
            KeyCode::Esc => {
                model.close_completion();
                return KeyAction::None;
            }
            _ => {}
        }
    }
    if let Some(action) = crate::keymap::action_for(&model.keybindings, key)
        && let Some(result) = dispatch_keymap_action(model, &action, now_ms)
    {
        return result;
    }
    let plain_edit = matches!(
        key.code,
        KeyCode::Char(_)
            | KeyCode::Backspace
            | KeyCode::Delete
            | KeyCode::Enter
            | KeyCode::Tab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
    ) && !key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
    if plain_edit && model.selection.is_some() {
        model.selection = None;
        model.selection_armed = None;
    }
    match key.code {
        KeyCode::Left
        | KeyCode::Right
        | KeyCode::Up
        | KeyCode::Down
        | KeyCode::Home
        | KeyCode::End
            if key.modifiers.contains(KeyModifiers::SHIFT)
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            let anchor = model
                .selection
                .map(|selection| selection.anchor)
                .or_else(|| input_caret_point(model));
            match key.code {
                KeyCode::Left => {
                    let caret = previous_boundary(&model.input, model.caret);
                    move_caret(model, caret);
                }
                KeyCode::Right => {
                    let caret = next_boundary(&model.input, model.caret);
                    move_caret(model, caret);
                }
                KeyCode::Up => {
                    let _ = move_vertical(model, -1);
                }
                KeyCode::Down => {
                    let _ = move_vertical(model, 1);
                }
                KeyCode::Home => move_to_line_edge(model, false),
                KeyCode::End => move_to_line_edge(model, true),
                _ => {}
            }
            if let Some(focus) = input_caret_point(model) {
                model.selection = anchor.filter(|anchor| *anchor != focus).map(|anchor| {
                    crate::model::Selection {
                        anchor,
                        focus,
                        dragging: false,
                    }
                });
            }
            KeyAction::None
        }
        KeyCode::Char('f' | 'F')
            if key
                .modifiers
                .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT) =>
        {
            model.search = Some(crate::search::SearchState::default());
            KeyAction::None
        }
        KeyCode::Char('g') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            KeyAction::EditExternal(model.expanded_input())
        }
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            KeyAction::PasteClipboardImage
        }
        KeyCode::Char('x') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if let Some(text) = model.selected_text() {
                KeyAction::CopySelection(text)
            } else {
                model
                    .blocks
                    .iter()
                    .rev()
                    .find_map(|block| match block {
                        crate::model::Block::Assistant(text) => {
                            Some(KeyAction::CopyText(text.clone()))
                        }
                        _ => None,
                    })
                    .unwrap_or(KeyAction::None)
            }
        }
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if model.running {
                KeyAction::Interrupt
            } else if !model.input.is_empty() {
                // A draft is never discarded by the exit gesture: the first
                // idle Ctrl+C clears the composer instead of arming exit.
                model.exit_armed = false;
                model.clear_input();
                KeyAction::None
            } else if model.exit_armed {
                KeyAction::Exit(0)
            } else {
                KeyAction::ArmExit
            }
        }
        KeyCode::Esc => {
            if model.running {
                KeyAction::Interrupt
            } else if !model.input.is_empty() {
                model.clear_input();
                KeyAction::None
            } else {
                KeyAction::None
            }
        }
        KeyCode::Char('d')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && !model.running
                && model.input.is_empty() =>
        {
            KeyAction::Exit(0)
        }
        KeyCode::BackTab => KeyAction::CyclePreset,
        KeyCode::PageUp => {
            scroll_page(model, -1);
            KeyAction::None
        }
        KeyCode::PageDown => {
            scroll_page(model, 1);
            KeyAction::None
        }
        KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if let Some(expanded) = model.toggle_tool_cards() {
                model.set_toast(
                    if expanded {
                        "Tool output: expanded"
                    } else {
                        "Tool output: collapsed"
                    },
                    now_ms,
                );
            }
            KeyAction::None
        }
        KeyCode::Char('t') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.toggle_task_panel();
            KeyAction::None
        }
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.subagent_panel = !model.subagent_panel;
            KeyAction::None
        }
        KeyCode::Char('?') if model.input.is_empty() => {
            model.help = !model.help;
            if model.help {
                model.help_scroll = 0;
            }
            KeyAction::None
        }
        KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) && model.running => {
            submit_follow_up(model)
        }
        KeyCode::Enter if is_newline_enter(key) => {
            insert_newline(model, true, now_ms);
            KeyAction::None
        }
        KeyCode::Enter if model.caret > 0 && model.input[..model.caret].ends_with('\\') => {
            insert_newline(model, true, now_ms);
            KeyAction::None
        }
        KeyCode::Enter => submit(model),
        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            insert_newline(model, true, now_ms);
            KeyAction::None
        }
        KeyCode::Char('z' | 'Z' | '-' | '_')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && key.modifiers.contains(KeyModifiers::SHIFT) =>
        {
            redo(model);
            KeyAction::None
        }
        KeyCode::Char('z' | 'Z') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            KeyAction::Suspend
        }
        KeyCode::Char('-' | '_') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            undo(model);
            KeyAction::None
        }
        KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            move_to_line_edge(model, false);
            KeyAction::None
        }
        KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            move_to_line_edge(model, true);
            KeyAction::None
        }
        KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let caret = previous_boundary(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let caret = next_boundary(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            delete_at(model, now_ms);
            KeyAction::None
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            kill_to_line_start(model, now_ms);
            KeyAction::None
        }
        KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            kill_to_line_end(model, now_ms);
            KeyAction::None
        }
        KeyCode::Char('w') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            delete_word_backward(model, now_ms);
            KeyAction::None
        }
        KeyCode::Char('y') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            yank(model, now_ms);
            KeyAction::None
        }
        KeyCode::Char('y') if key.modifiers.contains(KeyModifiers::ALT) => {
            yank_pop(model, now_ms);
            KeyAction::None
        }
        KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::ALT) => {
            let caret = word_left(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::ALT) => {
            let caret = word_right(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Char(']')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && key.modifiers.contains(KeyModifiers::ALT) =>
        {
            model.pending_jump = Some(JumpDirection::Backward);
            KeyAction::None
        }
        KeyCode::Char(']') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.pending_jump = Some(JumpDirection::Forward);
            KeyAction::None
        }
        KeyCode::Backspace
            if key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
        {
            delete_word_backward(model, now_ms);
            KeyAction::None
        }
        KeyCode::Backspace => {
            delete_before(model, now_ms);
            KeyAction::None
        }
        KeyCode::Char('d') | KeyCode::Delete if key.modifiers.contains(KeyModifiers::ALT) => {
            delete_word_forward(model, now_ms);
            KeyAction::None
        }
        KeyCode::Delete => {
            delete_at(model, now_ms);
            KeyAction::None
        }
        KeyCode::Left
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            let caret = word_left(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Left => {
            let caret = previous_boundary(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Right
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            let caret = word_right(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Right => {
            let caret = next_boundary(&model.input, model.caret);
            move_caret(model, caret);
            KeyAction::None
        }
        KeyCode::Home if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.scroll_to_top();
            KeyAction::None
        }
        KeyCode::Home => {
            move_to_line_edge(model, false);
            KeyAction::None
        }
        KeyCode::End if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.scroll_to_bottom();
            KeyAction::None
        }
        KeyCode::End => {
            move_to_line_edge(model, true);
            KeyAction::None
        }
        KeyCode::Up | KeyCode::Down if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let direction = if key.code == KeyCode::Up { -1 } else { 1 };
            jump_user_prompt(model, direction);
            KeyAction::None
        }
        KeyCode::Up if key.modifiers.contains(KeyModifiers::ALT) => KeyAction::RestoreQueue,
        KeyCode::Down if key.modifiers.contains(KeyModifiers::ALT) => KeyAction::None,
        KeyCode::F(3)
            if model.last_search.is_some()
                || model
                    .search
                    .as_ref()
                    .is_some_and(|state| !state.matches.is_empty()) =>
        {
            let direction = if key.modifiers.contains(KeyModifiers::SHIFT) {
                -1
            } else {
                1
            };
            search_step(model, direction);
            KeyAction::None
        }
        KeyCode::Up => {
            if !move_vertical(model, -1) {
                history_previous(model);
            }
            KeyAction::None
        }
        KeyCode::Down => {
            if !move_vertical(model, 1) {
                history_next(model);
            }
            KeyAction::None
        }
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            insert(model, ch, now_ms);
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// The overlap kept between two pages of transcript scrolling (pi
/// `PAGE_SCROLL_OVERLAP`, so a page flip never loses context lines).
const PAGE_SCROLL_OVERLAP: usize = 4;

/// Scrolls the transcript by one viewport page (with overlap).
fn scroll_page(model: &mut Model, direction: i8) {
    let viewport = usize::from(model.frame.timeline.height);
    let step = viewport.saturating_sub(PAGE_SCROLL_OVERLAP).max(1);
    scroll_by_step(model, step, direction);
}

/// Scrolls the transcript by half a viewport page.
fn scroll_half_page(model: &mut Model, direction: i8) {
    let step = (usize::from(model.frame.timeline.height) / 2).max(1);
    scroll_by_step(model, step, direction);
}

/// Applies a signed scroll step to the model.
fn scroll_by_step(model: &mut Model, step: usize, direction: i8) {
    let delta = i32::try_from(step).unwrap_or(i32::MAX);
    model.scroll_by(if direction < 0 { -delta } else { delta });
}

/// Normalizes pasted text (line endings, tabs, control bytes).
fn normalize_paste(text: &str) -> String {
    paste::normalize(text)
}

/// Routes one plain-text paste chunk to the focused text input (or the
/// attached terminal). Returns an action for the loop when the paste is not
/// a pure local edit.
pub fn handle_paste(model: &mut Model, text: &str, now_ms: i64) -> KeyAction {
    let text = normalize_paste(text);
    // Read-only / modal overlays never leak a paste into the hidden editor.
    if model.plan_preview.is_some()
        || model.help
        || model.settings.is_some()
        || model.rename_prompt.is_some()
    {
        return KeyAction::None;
    }
    if model.search.is_some() {
        if let Some(state) = model.search.as_mut() {
            let mut caret = state.caret.min(state.query.len());
            while caret > 0 && !state.query.is_char_boundary(caret) {
                caret -= 1;
            }
            let insert = text.replace('\n', " ");
            state.query.insert_str(caret, &insert);
            state.caret = caret + insert.len();
            state.selected = 0;
            state.invalidate();
        }
        crate::search::refresh(model);
        crate::search::reveal_selected(model);
        return KeyAction::None;
    }
    if let Some(view) = model.terminal.as_mut()
        && view.search().is_some()
    {
        view.search_insert(&text.replace('\n', " "));
        return KeyAction::None;
    }
    if let Some(view) = model.terminal.as_ref() {
        if view.writable && !view.closed && !text.is_empty() {
            return KeyAction::TerminalSend(text);
        }
        return KeyAction::None;
    }
    if let Some(dialog) = model.question.as_mut() {
        if !dialog.on_review() && dialog.editing_other {
            let page = dialog.page;
            question_other_insert(dialog, page, &text);
        }
        return KeyAction::None;
    }
    if model.approval.is_some() {
        return KeyAction::None;
    }
    if model.secret_prompt.is_some() {
        secret_insert(model, &text);
        return KeyAction::None;
    }
    if let Some(picker) = model.picker.as_mut() {
        picker.insert_filter(&text.replace('\n', " "));
        return KeyAction::None;
    }
    if model.info_panel.is_some() || model.file_preview.is_some() {
        return KeyAction::None;
    }
    if model.subagent_prompt.is_some() {
        subagent_prompt_insert(model, &text);
        return KeyAction::None;
    }
    if model.subagent_preview.is_some()
        || model.subagent_panel
        || model.job_output.is_some()
        || model.job_panel
        || model.workflow_overlay.is_some()
    {
        return KeyAction::None;
    }
    if text.is_empty() {
        return KeyAction::None;
    }
    push_undo(model);
    if paste::should_fold(&text) {
        model.paste_counter = model.paste_counter.saturating_add(1);
        let id = model.paste_counter;
        let marker = paste::marker_text(id, &text);
        model.pastes.insert(id, text);
        model.input.insert_str(model.caret, &marker);
        model.caret += marker.len();
    } else {
        model.input.insert_str(model.caret, &text);
        model.caret += text.len();
    }
    model.preferred_visual_col = None;
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
    model.edit_invalidated_completion(now_ms);
    KeyAction::None
}

/// Whether this Enter variant means a newline (Shift/Ctrl+Enter; Alt+Enter
/// is the running follow-up gesture, pi's `app.message.followUp`).
fn is_newline_enter(key: KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
}

/// Inserts a newline (a trailing backslash is consumed with it).
fn insert_newline(model: &mut Model, eat_backslash: bool, now_ms: i64) {
    push_undo(model);
    if eat_backslash && model.caret > 0 && model.input[..model.caret].ends_with('\\') {
        model.input.remove(model.caret - 1);
        model.caret -= 1;
    }
    model.input.insert(model.caret, '\n');
    model.caret += 1;
    model.preferred_visual_col = None;
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
    model.edit_invalidated_completion(now_ms);
}

/// Submits the buffer: a slash line becomes a command, plain text a prompt.
fn submit(model: &Model) -> KeyAction {
    if model.input.trim().is_empty() {
        return KeyAction::None;
    }
    let line = model.expanded_input();
    if line.starts_with('/') {
        KeyAction::Command(line)
    } else {
        KeyAction::Submit(line)
    }
}

/// Alt+Enter while running: queue a follow-up prompt (slash lines still
/// execute as commands rather than joining the inbox).
fn submit_follow_up(model: &Model) -> KeyAction {
    match submit(model) {
        KeyAction::Submit(text) => KeyAction::FollowUp(text),
        other => other,
    }
}

/// Clears the sticky column and last-action state after a non-vertical move.
const fn reset_edit_state(model: &mut Model) {
    model.preferred_visual_col = None;
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
}

/// Moves the caret and drops the vertical-navigation state.
fn move_caret(model: &mut Model, caret: usize) {
    model.caret = caret.min(model.input.len());
    reset_edit_state(model);
}

/// Pushes one undo snapshot (bounded stack, clears the redo stack).
fn push_undo(model: &mut Model) {
    const UNDO_LIMIT: usize = 1000;
    if model.undo_stack.len() >= UNDO_LIMIT {
        model.undo_stack.remove(0);
    }
    model.undo_stack.push(InputSnapshot {
        input: model.input.clone(),
        caret: model.caret,
        pastes: model.pastes.clone(),
        paste_counter: model.paste_counter,
    });
    model.redo_stack.clear();
}

/// Restores the most recent undo snapshot.
fn undo(model: &mut Model) {
    const UNDO_LIMIT: usize = 1000;
    let Some(snapshot) = model.undo_stack.pop() else {
        return;
    };
    if model.redo_stack.len() >= UNDO_LIMIT {
        model.redo_stack.remove(0);
    }
    model.redo_stack.push(InputSnapshot {
        input: model.input.clone(),
        caret: model.caret,
        pastes: model.pastes.clone(),
        paste_counter: model.paste_counter,
    });
    model.input = snapshot.input;
    model.caret = snapshot.caret.min(model.input.len());
    model.pastes = snapshot.pastes;
    model.paste_counter = snapshot.paste_counter;
    model.invalidate_completion();
    reset_edit_state(model);
}

/// Re-applies the most recently undone snapshot.
fn redo(model: &mut Model) {
    const UNDO_LIMIT: usize = 1000;
    let Some(snapshot) = model.redo_stack.pop() else {
        return;
    };
    if model.undo_stack.len() >= UNDO_LIMIT {
        model.undo_stack.remove(0);
    }
    model.undo_stack.push(InputSnapshot {
        input: model.input.clone(),
        caret: model.caret,
        pastes: model.pastes.clone(),
        paste_counter: model.paste_counter,
    });
    model.input = snapshot.input;
    model.caret = snapshot.caret.min(model.input.len());
    model.pastes = snapshot.pastes;
    model.paste_counter = snapshot.paste_counter;
    model.invalidate_completion();
    reset_edit_state(model);
}

/// Moves the caret to the start or end of its current visual row.
///
/// A caret sitting on a soft-wrap boundary renders at the end of the earlier
/// row; pressing End there advances to the end of the following continuation
/// row so repeated End presses walk to the logical line's end.
fn move_to_line_edge(model: &mut Model, end: bool) {
    let layout = input_layout::layout(&model.input, model.caret, model.input_width);
    let row_index = usize::from(layout.caret_row);
    let Some(row) = layout.rows.get(row_index).copied() else {
        return;
    };
    let caret = if end {
        let continuation = layout
            .rows
            .get(row_index + 1)
            .filter(|next| row.end == next.start);
        match continuation {
            Some(next) if model.caret == row.end => next.end,
            _ => row.end,
        }
    } else {
        row.start
    };
    move_caret(model, caret);
}

/// Moves the caret one visual row up or down, keeping a sticky column.
fn move_vertical(model: &mut Model, delta: i8) -> bool {
    let layout = input_layout::layout(&model.input, model.caret, model.input_width);
    let current = usize::from(layout.caret_row);
    let target_row = if delta < 0 {
        current.checked_sub(1)
    } else {
        let next = current + 1;
        (next < layout.rows.len()).then_some(next)
    };
    let Some(target_row) = target_row else {
        return false;
    };
    let Some(row) = layout.rows.get(target_row).copied() else {
        return false;
    };
    let target_col = if let Some(col) = model.preferred_visual_col {
        col
    } else {
        let col = layout.caret_col;
        model.preferred_visual_col = Some(col);
        col
    };
    model.caret = input_layout::caret_for_row(&model.input, row, usize::from(target_col));
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
    true
}

/// Jumps to the next/previous occurrence of `target`, skipping the caret cell.
fn jump_to_char(model: &mut Model, target: char, direction: JumpDirection) {
    let caret = model.caret.min(model.input.len());
    let found = match direction {
        JumpDirection::Forward => {
            let start = next_boundary(&model.input, caret);
            model.input[start..]
                .char_indices()
                .find(|(_, ch)| *ch == target)
                .map(|(offset, _)| start + offset)
        }
        JumpDirection::Backward => {
            let end = previous_boundary(&model.input, caret);
            model.input[..end]
                .char_indices()
                .rev()
                .find(|(_, ch)| *ch == target)
                .map(|(index, _)| index)
        }
    };
    if let Some(index) = found {
        move_caret(model, index);
    }
}

/// Inserts one character at the caret.
fn insert(model: &mut Model, ch: char, now_ms: i64) {
    if ch.is_whitespace() || model.last_edit_action != EditAction::TypeWord {
        push_undo(model);
    }
    model.input.insert(model.caret, ch);
    model.caret += ch.len_utf8();
    model.last_edit_action = EditAction::TypeWord;
    model.preferred_visual_col = None;
    model.last_yank = None;
    model.edit_invalidated_completion(now_ms);
}

/// Deletes the grapheme before the caret.
fn delete_before(model: &mut Model, now_ms: i64) {
    let previous = previous_boundary(&model.input, model.caret);
    if previous < model.caret {
        push_undo(model);
        model.input.replace_range(previous..model.caret, "");
        model.caret = previous;
        reset_edit_state(model);
        model.edit_invalidated_completion(now_ms);
    }
}

/// Deletes the grapheme at the caret.
fn delete_at(model: &mut Model, now_ms: i64) {
    let next = next_boundary(&model.input, model.caret);
    if next > model.caret {
        push_undo(model);
        model.input.replace_range(model.caret..next, "");
        reset_edit_state(model);
        model.edit_invalidated_completion(now_ms);
    }
}

/// Kills `start..end`, recording it on the kill ring.
fn kill_range(model: &mut Model, start: usize, end: usize, prepend: bool, now_ms: i64) {
    if start >= end {
        return;
    }
    push_undo(model);
    let killed = model.input[start..end].to_owned();
    model.input.replace_range(start..end, "");
    model.caret = start;
    push_kill(model, &killed, prepend);
    model.preferred_visual_col = None;
    model.last_yank = None;
    model.edit_invalidated_completion(now_ms);
}

/// Adds killed text to the ring (merging consecutive kills).
fn push_kill(model: &mut Model, text: &str, prepend: bool) {
    if text.is_empty() {
        return;
    }
    let accumulate = model.last_edit_action == EditAction::Kill;
    if accumulate && let Some(last) = model.kill_ring.pop() {
        let merged = if prepend {
            format!("{text}{last}")
        } else {
            format!("{last}{text}")
        };
        model.kill_ring.push(merged);
    } else {
        model.kill_ring.push(text.to_owned());
    }
    model.last_edit_action = EditAction::Kill;
}

/// Ctrl+U: kills from the careted logical line's start to the caret.
fn kill_to_line_start(model: &mut Model, now_ms: i64) {
    let start = model.input[..model.caret]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    kill_range(model, start, model.caret, true, now_ms);
}

/// Ctrl+K: kills from the caret to the end of the logical line.
fn kill_to_line_end(model: &mut Model, now_ms: i64) {
    let end = model.input[model.caret..]
        .find('\n')
        .map_or(model.input.len(), |offset| model.caret + offset);
    kill_range(model, model.caret, end, false, now_ms);
}

/// Ctrl+W / Alt+Backspace: kills the word before the caret.
fn delete_word_backward(model: &mut Model, now_ms: i64) {
    let start = word_left(&model.input, model.caret);
    kill_range(model, start, model.caret, true, now_ms);
}

/// Alt+D / Alt+Delete: kills the word after the caret.
fn delete_word_forward(model: &mut Model, now_ms: i64) {
    let end = word_right(&model.input, model.caret);
    kill_range(model, model.caret, end, false, now_ms);
}

/// Ctrl+Y: inserts the most recent kill at the caret.
fn yank(model: &mut Model, now_ms: i64) {
    let Some(text) = model.kill_ring.last().cloned() else {
        return;
    };
    push_undo(model);
    let start = model.caret;
    model.input.insert_str(start, &text);
    model.caret += text.len();
    model.last_yank = Some((start, model.caret));
    model.last_edit_action = EditAction::Yank;
    model.preferred_visual_col = None;
    model.edit_invalidated_completion(now_ms);
}

/// Alt+Y: replaces the last yank with the previous kill-ring entry.
fn yank_pop(model: &mut Model, now_ms: i64) {
    if model.last_edit_action != EditAction::Yank {
        return;
    }
    let Some((start, end)) = model.last_yank else {
        return;
    };
    if model.kill_ring.len() <= 1 || end > model.input.len() || start > end {
        return;
    }
    if let Some(last) = model.kill_ring.pop() {
        model.kill_ring.insert(0, last);
    }
    let Some(text) = model.kill_ring.last().cloned() else {
        return;
    };
    push_undo(model);
    model.input.replace_range(start..end, &text);
    let new_end = start + text.len();
    model.caret = new_end;
    model.last_yank = Some((start, new_end));
    model.last_edit_action = EditAction::Yank;
    model.preferred_visual_col = None;
    model.edit_invalidated_completion(now_ms);
}

/// The previous grapheme boundary.
fn previous_boundary(text: &str, caret: usize) -> usize {
    if caret == 0 {
        return 0;
    }
    if let Some((start, _)) = paste::marker_before(text, caret) {
        return start;
    }
    text[..caret]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index)
}

/// The next grapheme (or atomic paste-marker) boundary.
fn next_boundary(text: &str, caret: usize) -> usize {
    if caret >= text.len() {
        return text.len();
    }
    if let Some((_, end)) = paste::marker_after(text, caret) {
        return end;
    }
    text[caret..]
        .grapheme_indices(true)
        .nth(1)
        .map_or(text.len(), |(index, _)| caret + index)
}

/// Whether one grapheme counts as a word character (letters/digits/`_`).
fn is_word_grapheme(grapheme: &str) -> bool {
    paste::is_marker(grapheme)
        || grapheme
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

/// Moves left to the start of the previous word.
fn word_left(text: &str, caret: usize) -> usize {
    let mut index = caret.min(text.len());
    while index > 0 {
        let previous = previous_boundary(text, index);
        if !text[previous..index].chars().all(char::is_whitespace) {
            break;
        }
        index = previous;
    }
    if index == 0 {
        return 0;
    }
    let previous = previous_boundary(text, index);
    let word = is_word_grapheme(&text[previous..index]);
    while index > 0 {
        let start = previous_boundary(text, index);
        let grapheme = &text[start..index];
        if grapheme.chars().all(char::is_whitespace) || is_word_grapheme(grapheme) != word {
            break;
        }
        index = start;
    }
    index
}

/// Moves right to the end of the next word.
fn word_right(text: &str, caret: usize) -> usize {
    let mut index = caret.min(text.len());
    while index < text.len() {
        let next = next_boundary(text, index);
        if !text[index..next].chars().all(char::is_whitespace) {
            break;
        }
        index = next;
    }
    if index >= text.len() {
        return text.len();
    }
    let next = next_boundary(text, index);
    let word = is_word_grapheme(&text[index..next]);
    while index < text.len() {
        let end = next_boundary(text, index);
        let grapheme = &text[index..end];
        if grapheme.chars().all(char::is_whitespace) || is_word_grapheme(grapheme) != word {
            break;
        }
        index = end;
    }
    index
}

/// Moves to the previous history entry, saving the full draft state first.
fn history_previous(model: &mut Model) {
    if model.history.is_empty() {
        return;
    }
    match model.history_cursor {
        None => {
            model.draft = model.input.clone();
            model.draft_caret = model.caret;
            model.draft_pastes = model.pastes.clone();
            model.draft_paste_counter = model.paste_counter;
            model.history_cursor = Some(model.history.len() - 1);
        }
        Some(index) if index > 0 => model.history_cursor = Some(index - 1),
        Some(_) => {}
    }
    if let Some(index) = model.history_cursor {
        let entry = model.history[index].clone();
        if model.input != entry || !model.pastes.is_empty() {
            push_undo(model);
            model.input = entry;
            model.pastes.clear();
            model.paste_counter = 0;
            model.invalidate_completion();
            reset_edit_state(model);
        }
        model.caret = model.input.len();
    }
}

/// Moves to the next history entry, restoring the draft at the tail.
fn history_next(model: &mut Model) {
    match model.history_cursor {
        None => {}
        Some(index) if index + 1 < model.history.len() => {
            model.history_cursor = Some(index + 1);
            let entry = model.history[index + 1].clone();
            if model.input != entry || !model.pastes.is_empty() {
                push_undo(model);
                model.input = entry;
                model.pastes.clear();
                model.paste_counter = 0;
                model.invalidate_completion();
                reset_edit_state(model);
            }
            model.caret = model.input.len();
        }
        Some(_) => restore_history_draft(model),
    }
}

/// Restores the draft saved when history browsing started and ends navigation.
///
/// History reload paths call this before replacing the entry list so a
/// background import or workspace switch cannot leave the cursor pointing at
/// an old list and overwrite the operator's draft on the next ↑.
pub(crate) fn restore_history_draft(model: &mut Model) {
    if model.history_cursor.is_none() {
        return;
    }
    model.history_cursor = None;
    let draft = std::mem::take(&mut model.draft);
    if model.input != draft || model.pastes != model.draft_pastes {
        push_undo(model);
    }
    model.input = draft;
    model.caret = model.draft_caret.min(model.input.len());
    model.pastes = std::mem::take(&mut model.draft_pastes);
    model.paste_counter = model.draft_paste_counter;
    model.invalidate_completion();
    reset_edit_state(model);
}

/// Jumps the timeline viewport to the previous/next user prompt block.
fn jump_user_prompt(model: &mut Model, direction: i8) {
    let prompts: Vec<(usize, usize)> = model
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| matches!(block, crate::model::Block::User(text) if !text.trim().is_empty()))
        .map(|(index, _)| {
            let offset = model
                .timeline_cache
                .blocks
                .iter()
                .filter(|entry| entry.block_index < index)
                .fold(0_usize, |total, entry| total.saturating_add(entry.height));
            (index, offset)
        })
        .collect();
    if prompts.is_empty() {
        return;
    }
    let current = prompts
        .iter()
        .rposition(|&(_, offset)| offset <= model.scroll)
        .unwrap_or(0);
    let target = if direction < 0 {
        current.saturating_sub(1)
    } else {
        (current + 1).min(prompts.len() - 1)
    };
    let offset = prompts[target].1;
    model.scroll = offset.min(model.max_scroll);
    model.follow = model.scroll >= model.max_scroll;
}

/// Routes one key inside the `/jobs` panel.
fn handle_job_panel_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    match key.code {
        KeyCode::Esc => {
            model.job_panel = false;
            KeyAction::None
        }
        KeyCode::Up => {
            model.job_selected = model.job_selected.saturating_sub(1);
            KeyAction::None
        }
        KeyCode::Down => {
            if !model.jobs.is_empty() {
                model.job_selected = (model.job_selected + 1).min(model.jobs.len() - 1);
            }
            KeyAction::None
        }
        KeyCode::Enter => model
            .jobs
            .get(model.job_selected)
            .map_or_else(|| KeyAction::None, |row| KeyAction::JobShow(row.id.clone())),
        KeyCode::Char('k' | 'x') => match model.jobs.get(model.job_selected) {
            Some(row) if row.is_live() => KeyAction::JobKill(row.id.clone()),
            Some(row) => {
                model.notice(
                    format!("Job {} already finished ({}).", row.id, row.status),
                    crate::model::Level::Info,
                );
                KeyAction::None
            }
            None => KeyAction::None,
        },
        _ => KeyAction::None,
    }
}

/// Routes one key inside the modal `/workflows` overlay.
fn handle_workflow_overlay_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if model
        .workflow_overlay
        .as_ref()
        .is_some_and(|overlay| overlay.detail.is_some())
    {
        let Some(overlay) = model.workflow_overlay.as_mut() else {
            return KeyAction::None;
        };
        let Some(detail) = overlay.detail.as_mut() else {
            return KeyAction::None;
        };
        let delta: i32 = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                overlay.detail = None;
                return KeyAction::None;
            }
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => -10,
            KeyCode::PageDown => 10,
            KeyCode::Home => -i32::from(u16::MAX),
            KeyCode::End => i32::from(u16::MAX),
            _ => return KeyAction::None,
        };
        let next = i32::from(detail.scroll).saturating_add(delta).max(0);
        detail.scroll = u16::try_from(next).unwrap_or(u16::MAX);
        return KeyAction::None;
    }
    let sorted = model.workflow_sorted_indices();
    let selected = model
        .workflow_overlay
        .as_ref()
        .map_or(0, |overlay| overlay.selected);
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.workflow_overlay = None;
        }
        KeyCode::Up => {
            if let Some(overlay) = model.workflow_overlay.as_mut() {
                overlay.selected = overlay.selected.saturating_sub(1);
            }
        }
        KeyCode::Down => {
            if let Some(overlay) = model.workflow_overlay.as_mut()
                && !sorted.is_empty()
            {
                overlay.selected = (overlay.selected + 1).min(sorted.len() - 1);
            }
        }
        KeyCode::Enter => {
            let run_id = sorted
                .get(selected)
                .and_then(|index| model.workflows.get(*index))
                .map(|run| run.id.clone());
            if let Some(run_id) = run_id
                && let Some(overlay) = model.workflow_overlay.as_mut()
            {
                overlay.detail = Some(crate::model::WorkflowDetailView { run_id, scroll: 0 });
            }
        }
        _ => {}
    }
    KeyAction::None
}

/// The clipboard payload for the active read-only preview.
fn preview_copy_text(model: &Model) -> Option<String> {
    if let Some(preview) = &model.plan_preview {
        return Some(preview.markdown.clone());
    }
    if let Some(preview) = &model.file_preview {
        return Some(preview.lines.join("\n"));
    }
    if let Some(preview) = &model.subagent_preview {
        return Some(preview.lines.join("\n"));
    }
    if let Some(panel) = &model.info_panel {
        return Some(panel.lines.join("\n"));
    }
    model
        .job_output
        .as_ref()
        .map(|preview| preview.lines.join("\n"))
}

/// Scrolls the active preview so the selected search occurrence is visible.
fn reveal_preview_match(model: &mut Model) {
    let Some(search) = model.preview_search.as_ref() else {
        return;
    };
    let Some(&row) = search.match_rows.get(search.selected) else {
        return;
    };
    let viewport = usize::from(search.viewport_rows.max(1));
    let top = row.saturating_sub(viewport / 3);
    let scroll = u16::try_from(top).unwrap_or(u16::MAX);
    if let Some(preview) = model.plan_preview.as_mut() {
        preview.scroll = scroll;
    } else if let Some(preview) = model.file_preview.as_mut() {
        preview.scroll = scroll;
    } else if let Some(preview) = model.job_output.as_mut() {
        preview.follow_live = false;
        preview.scroll = scroll;
    } else if let Some(preview) = model.subagent_preview.as_mut() {
        preview.scroll = scroll;
    } else if let Some(panel) = model.info_panel.as_mut() {
        panel.scroll = scroll;
    }
}

/// Moves the active preview search selection by `direction` matches.
fn preview_match_step(model: &mut Model, direction: i32) {
    let Some(search) = model.preview_search.as_mut() else {
        return;
    };
    let count = search.match_rows.len();
    if count == 0 {
        return;
    }
    let current = search.selected.min(count - 1);
    search.selected = if direction < 0 {
        (current + count - 1) % count
    } else {
        (current + 1) % count
    };
    reveal_preview_match(model);
}

/// Routes preview-wide chrome keys: Ctrl+X copy, Ctrl+F or `/` search,
/// query editing and next/previous match while a read-only preview is open.
/// Returns `None` when the key belongs to the preview's navigation router.
#[expect(
    clippy::too_many_lines,
    reason = "one chrome router covers copy, search editing, match navigation and close precedence"
)]
fn handle_preview_chrome_key(model: &mut Model, key: KeyEvent) -> Option<KeyAction> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if key.code == KeyCode::Char('x') && ctrl {
        let action = preview_copy_text(model).map_or(KeyAction::None, KeyAction::CopyPreview);
        return Some(action);
    }
    let open_search = (key.code == KeyCode::Char('f') && ctrl)
        || (key.code == KeyCode::Char('/') && key.modifiers.is_empty());
    if model.preview_search.is_none() {
        if open_search {
            model.preview_search = Some(crate::model::PreviewSearch {
                editing: true,
                ..crate::model::PreviewSearch::default()
            });
            return Some(KeyAction::None);
        }
        return None;
    }
    if key.code == KeyCode::Char('f') && ctrl {
        if let Some(search) = model.preview_search.as_mut() {
            search.editing = true;
            search.caret = search.query.len();
        }
        return Some(KeyAction::None);
    }
    let editing = model
        .preview_search
        .as_ref()
        .is_some_and(|search| search.editing);
    if editing {
        let mut close = false;
        let mut finish = false;
        if let Some(search) = model.preview_search.as_mut() {
            let caret = search.caret.min(search.query.len());
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Enter => finish = true,
                KeyCode::Backspace => {
                    if caret > 0 {
                        let previous = previous_boundary(&search.query, caret);
                        search.query.replace_range(previous..caret, "");
                        search.caret = previous;
                    }
                }
                KeyCode::Delete => {
                    let next = next_boundary(&search.query, caret);
                    if next > caret {
                        search.query.replace_range(caret..next, "");
                    }
                }
                KeyCode::Left => {
                    search.caret = previous_boundary(&search.query, caret);
                }
                KeyCode::Right => {
                    search.caret = next_boundary(&search.query, caret);
                }
                KeyCode::Home => search.caret = 0,
                KeyCode::End => search.caret = search.query.len(),
                KeyCode::Char('u') if ctrl => {
                    search.query.clear();
                    search.caret = 0;
                    search.selected = 0;
                    search.match_rows.clear();
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    search.query.insert(caret, ch);
                    search.caret = caret + ch.len_utf8();
                    search.selected = 0;
                }
                _ => {}
            }
            if !close
                && !finish
                && !matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('u'))
            {
                search.selected = 0;
            }
            if matches!(key.code, KeyCode::Backspace | KeyCode::Delete) {
                search.selected = 0;
            }
        }
        if close {
            model.preview_search = None;
        } else if finish {
            if let Some(search) = model.preview_search.as_mut() {
                search.editing = false;
                search.selected = 0;
            }
            reveal_preview_match(model);
        }
        return Some(KeyAction::None);
    }
    match key.code {
        KeyCode::Esc => {
            model.preview_search = None;
            Some(KeyAction::None)
        }
        KeyCode::Char('/') if key.modifiers.is_empty() => {
            if let Some(search) = model.preview_search.as_mut() {
                search.editing = true;
                search.caret = search.query.len();
            }
            Some(KeyAction::None)
        }
        KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
            preview_match_step(model, -1);
            Some(KeyAction::None)
        }
        KeyCode::Enter | KeyCode::Char('n') if !key.modifiers.contains(KeyModifiers::SHIFT) => {
            preview_match_step(model, 1);
            Some(KeyAction::None)
        }
        KeyCode::Char('N') => {
            preview_match_step(model, -1);
            Some(KeyAction::None)
        }
        _ => None,
    }
}

/// Routes one key inside the read-only text-file preview.
fn handle_file_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(action) = handle_preview_chrome_key(model, key) {
        return action;
    }
    let Some(preview) = model.file_preview.as_mut() else {
        return KeyAction::None;
    };
    let delta: i32 = match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.file_preview = None;
            model.preview_search = None;
            return KeyAction::None;
        }
        KeyCode::Up => -1,
        KeyCode::Down => 1,
        KeyCode::PageUp => -10,
        KeyCode::PageDown => 10,
        KeyCode::Home => -i32::from(u16::MAX),
        KeyCode::End => i32::from(u16::MAX),
        _ => return KeyAction::None,
    };
    let next = i32::from(preview.scroll).saturating_add(delta).max(0);
    preview.scroll = u16::try_from(next).unwrap_or(u16::MAX);
    KeyAction::None
}

/// Routes one key inside the read-only job-output preview.
fn handle_job_output_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(action) = handle_preview_chrome_key(model, key) {
        return action;
    }
    let Some(preview) = model.job_output.as_mut() else {
        return KeyAction::None;
    };
    if key.code == KeyCode::End && key.modifiers.contains(KeyModifiers::CONTROL) {
        preview.follow_live = true;
        return KeyAction::None;
    }
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.job_output = None;
            model.preview_search = None;
            return KeyAction::None;
        }
        KeyCode::Up => {
            preview.follow_live = false;
            preview.scroll = preview.scroll.saturating_sub(1);
        }
        KeyCode::Down => {
            if !preview.follow_live {
                let max_scroll = if preview.max_scroll > 0 {
                    preview.max_scroll
                } else {
                    u16::try_from(preview.lines.len().saturating_sub(1)).unwrap_or(u16::MAX)
                };
                preview.scroll = preview.scroll.saturating_add(1).min(max_scroll);
            }
        }
        KeyCode::PageUp => {
            preview.follow_live = false;
            preview.scroll = preview.scroll.saturating_sub(10);
        }
        KeyCode::PageDown => {
            if !preview.follow_live {
                let max_scroll = if preview.max_scroll > 0 {
                    preview.max_scroll
                } else {
                    u16::try_from(preview.lines.len().saturating_sub(1)).unwrap_or(u16::MAX)
                };
                preview.scroll = preview.scroll.saturating_add(10).min(max_scroll);
            }
        }
        KeyCode::Home => {
            preview.follow_live = false;
            preview.scroll = 0;
        }
        KeyCode::End => {
            preview.follow_live = true;
        }
        _ => return KeyAction::None,
    }
    KeyAction::None
}

/// Routes one key inside the generic read-only management overlay.
fn handle_info_panel_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(action) = handle_preview_chrome_key(model, key) {
        return action;
    }
    let Some(panel) = model.info_panel.as_mut() else {
        return KeyAction::None;
    };
    let delta: i32 = match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.info_panel = None;
            model.preview_search = None;
            return KeyAction::None;
        }
        KeyCode::Up => -1,
        KeyCode::Down => 1,
        KeyCode::PageUp => -10,
        KeyCode::PageDown => 10,
        KeyCode::Home => -i32::from(u16::MAX),
        KeyCode::End => i32::from(u16::MAX),
        _ => return KeyAction::None,
    };
    let next = i32::from(panel.scroll).saturating_add(delta).max(0);
    panel.scroll = u16::try_from(next).unwrap_or(u16::MAX);
    KeyAction::None
}

/// Current caret byte offset inside the secret prompt value.
fn secret_caret(model: &Model) -> usize {
    let Some(prompt) = model.secret_prompt.as_ref() else {
        return 0;
    };
    let mut caret = model
        .secret_caret
        .unwrap_or(prompt.value.len())
        .min(prompt.value.len());
    while caret > 0 && !prompt.value.is_char_boundary(caret) {
        caret -= 1;
    }
    caret
}

/// Inserts text at the secret prompt's caret and advances it.
fn secret_insert(model: &mut Model, text: &str) {
    let caret = secret_caret(model);
    let Some(prompt) = model.secret_prompt.as_mut() else {
        return;
    };
    prompt.value.insert_str(caret, text);
    model.secret_caret = Some(caret + text.len());
}

/// Routes one key inside the masked credential prompt.
fn handle_secret_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if key.code == KeyCode::Esc {
        model.secret_prompt = None;
        model.secret_caret = None;
        model.secret_reveal = false;
        return KeyAction::None;
    }
    if key.code == KeyCode::Char('r') && key.modifiers.contains(KeyModifiers::CONTROL) {
        model.secret_reveal = !model.secret_reveal;
        return KeyAction::None;
    }
    if key.code == KeyCode::Enter {
        let Some(prompt) = model.secret_prompt.take() else {
            return KeyAction::None;
        };
        model.secret_caret = None;
        model.secret_reveal = false;
        return KeyAction::SecretSubmit {
            reference: prompt.reference,
            value: prompt.value,
        };
    }
    let mut caret = secret_caret(model);
    let Some(prompt) = model.secret_prompt.as_mut() else {
        return KeyAction::None;
    };
    match key.code {
        KeyCode::Backspace => {
            let previous = previous_boundary(&prompt.value, caret);
            if previous < caret {
                prompt.value.replace_range(previous..caret, "");
                caret = previous;
            }
        }
        KeyCode::Delete => {
            let next = next_boundary(&prompt.value, caret);
            if next > caret {
                prompt.value.replace_range(caret..next, "");
            }
        }
        KeyCode::Left => caret = previous_boundary(&prompt.value, caret),
        KeyCode::Right => caret = next_boundary(&prompt.value, caret),
        KeyCode::Home => caret = 0,
        KeyCode::End => caret = prompt.value.len(),
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            prompt.value.clear();
            caret = 0;
        }
        KeyCode::Char('w') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let start = word_left(&prompt.value, caret);
            if start < caret {
                prompt.value.replace_range(start..caret, "");
                caret = start;
            }
        }
        KeyCode::Char(character)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            prompt.value.insert(caret, character);
            caret += character.len_utf8();
        }
        _ => {}
    }
    model.secret_caret = Some(caret);
    KeyAction::None
}

/// Routes one key inside the terminal attach overlay.
///
/// Plain keys and arrows are forwarded to the PTY (vi/less/full-screen
/// programs stay usable); `Esc` detaches (closing an open search first) and
/// `Ctrl+]` also detaches per the PRD contract, while `Ctrl+Shift+C` copies
/// the local selection. Shift+arrows/PageUp/PageDown scroll the local view on
/// the main screen.
#[expect(
    clippy::too_many_lines,
    reason = "terminal key routing owns detach, selection copy, search, scrolling and forwarding in precedence order"
)]
fn handle_terminal_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if matches!(key.code, KeyCode::Char(']' | '5')) && key.modifiers.contains(KeyModifiers::CONTROL)
    {
        model.terminal = None;
        return KeyAction::None;
    }
    if key.code == KeyCode::Esc
        && model
            .terminal
            .as_ref()
            .is_some_and(|view| view.search().is_none())
    {
        model.terminal = None;
        return KeyAction::None;
    }
    let Some(view) = model.terminal.as_mut() else {
        return KeyAction::None;
    };
    if matches!(key.code, KeyCode::Char(ch) if ch.eq_ignore_ascii_case(&'c'))
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && key.modifiers.contains(KeyModifiers::SHIFT)
    {
        return view
            .selected_text()
            .map_or(KeyAction::None, KeyAction::CopySelection);
    }
    if view.search().is_some() {
        return handle_terminal_search_key(view, key);
    }
    if matches!(key.code, KeyCode::Char(ch) if ch.eq_ignore_ascii_case(&'f'))
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && key.modifiers.contains(KeyModifiers::SHIFT)
    {
        view.clear_selection();
        view.open_search();
        return KeyAction::None;
    }
    if view.closed {
        return KeyAction::None;
    }
    if key.modifiers.contains(KeyModifiers::SHIFT)
        && !view.alt_screen()
        && let Some(delta) = match key.code {
            KeyCode::Up => Some(1),
            KeyCode::Down => Some(-1),
            KeyCode::PageUp => Some(10),
            KeyCode::PageDown => Some(-10),
            KeyCode::Home => Some(i32::from(u16::MAX)),
            KeyCode::End => Some(-i32::from(u16::MAX)),
            _ => None,
        }
    {
        view.scroll_by(delta);
        return KeyAction::None;
    }
    if !view.writable {
        if let Some(delta) = match key.code {
            KeyCode::Up => Some(1),
            KeyCode::Down => Some(-1),
            KeyCode::PageUp => Some(10),
            KeyCode::PageDown => Some(-10),
            _ => None,
        } {
            view.scroll_by(delta);
        }
        return KeyAction::None;
    }
    let bytes = match key.code {
        KeyCode::Enter => Some("\r".to_owned()),
        KeyCode::Backspace => Some("\u{7f}".to_owned()),
        KeyCode::Tab => Some("\t".to_owned()),
        KeyCode::BackTab => Some("\u{1b}[Z".to_owned()),
        KeyCode::Up => Some("\u{1b}[A".to_owned()),
        KeyCode::Down => Some("\u{1b}[B".to_owned()),
        KeyCode::Right => Some("\u{1b}[C".to_owned()),
        KeyCode::Left => Some("\u{1b}[D".to_owned()),
        KeyCode::Home => Some("\u{1b}[H".to_owned()),
        KeyCode::End => Some("\u{1b}[F".to_owned()),
        KeyCode::Delete => Some("\u{1b}[3~".to_owned()),
        KeyCode::Insert => Some("\u{1b}[2~".to_owned()),
        KeyCode::PageUp => Some("\u{1b}[5~".to_owned()),
        KeyCode::PageDown => Some("\u{1b}[6~".to_owned()),
        KeyCode::F(number) => Some(format!("\u{1b}[{number}~")),
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some("\u{3}".to_owned())
        }
        KeyCode::Char(character) if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let lower = character.to_ascii_lowercase();
            if lower.is_ascii_alphabetic() {
                u8::try_from(u32::from(lower) - u32::from('a') + 1)
                    .ok()
                    .map(|code| char::from(code).to_string())
            } else if character == '\\' {
                Some("\u{1c}".to_owned())
            } else {
                None
            }
        }
        KeyCode::Char(character) if key.modifiers.contains(KeyModifiers::ALT) => {
            Some(format!("\u{1b}{character}"))
        }
        KeyCode::Char(character) => Some(character.to_string()),
        _ => None,
    };
    if bytes.is_some() {
        view.clear_selection();
    }
    bytes.map_or(KeyAction::None, KeyAction::TerminalSend)
}

/// Routes one key while the terminal scrollback search bar is open.
fn handle_terminal_search_key(
    view: &mut crate::terminal_view::TerminalView,
    key: KeyEvent,
) -> KeyAction {
    match key.code {
        KeyCode::Esc => view.close_search(),
        KeyCode::Enter | KeyCode::Tab | KeyCode::Down => view.search_step(true),
        KeyCode::BackTab | KeyCode::Up => view.search_step(false),
        KeyCode::Backspace => view.search_backspace(),
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => view.search_clear(),
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            view.search_push(ch);
        }
        _ => {}
    }
    KeyAction::None
}

/// Routes one key inside the Ctrl+R subagent catalog (docked, not modal:
/// Esc closes it; the rest of the panel vocabulary is local).
fn handle_subagent_panel_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    match key.code {
        KeyCode::Esc => {
            model.subagent_panel = false;
            KeyAction::None
        }
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.subagent_panel = false;
            KeyAction::None
        }
        KeyCode::Up => {
            model.subagent_selected = model.subagent_selected.saturating_sub(1);
            KeyAction::None
        }
        KeyCode::Down => {
            if !model.subagents.is_empty() {
                model.subagent_selected =
                    (model.subagent_selected + 1).min(model.subagents.len() - 1);
            }
            KeyAction::None
        }
        KeyCode::PageUp => {
            model.subagent_selected = model.subagent_selected.saturating_sub(5);
            KeyAction::None
        }
        KeyCode::PageDown => {
            if !model.subagents.is_empty() {
                model.subagent_selected =
                    (model.subagent_selected + 5).min(model.subagents.len() - 1);
            }
            KeyAction::None
        }
        KeyCode::Home => {
            model.subagent_selected = 0;
            KeyAction::None
        }
        KeyCode::End => {
            if !model.subagents.is_empty() {
                model.subagent_selected = model.subagents.len() - 1;
            }
            KeyAction::None
        }
        KeyCode::Enter => model.subagents.get(model.subagent_selected).map_or_else(
            || KeyAction::None,
            |row| KeyAction::SubagentOpen(row.id.clone()),
        ),
        KeyCode::Char('i') => {
            let Some(row) = model.subagents.get(model.subagent_selected) else {
                return KeyAction::None;
            };
            if !model.subagent_is_running(&row.id) {
                model.notice(
                    format!("Subagent {} is not running; nothing to interrupt.", row.id),
                    crate::model::Level::Info,
                );
                return KeyAction::None;
            }
            KeyAction::SubagentInterrupt(row.id.clone())
        }
        KeyCode::Char('p') => {
            if let Some(id) = model
                .subagents
                .get(model.subagent_selected)
                .map(|row| row.id.clone())
            {
                open_subagent_prompt(model, &id);
            }
            KeyAction::None
        }
        KeyCode::Char('x') => {
            if let Some(id) = model
                .subagents
                .get(model.subagent_selected)
                .map(|row| row.id.clone())
                && !model.clear_finished_subagent(&id)
            {
                model.notice(
                    format!(
                        "Subagent {id} or one of its descendants is still running; interrupt it first."
                    ),
                    crate::model::Level::Info,
                );
            }
            KeyAction::None
        }
        KeyCode::Char('X') => {
            model.clear_finished_subagents();
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// Opens the message composer for one subagent, restoring a saved draft.
fn open_subagent_prompt(model: &mut Model, target: &str) {
    let draft = model
        .subagent_prompt_draft
        .take()
        .filter(|(saved, _)| saved == target)
        .map(|(_, text)| text)
        .unwrap_or_default();
    model.subagent_prompt = Some(crate::model::SubagentPrompt {
        target: target.to_owned(),
        text: draft,
    });
    model.subagent_prompt_caret = None;
}

/// Current caret byte offset inside the subagent prompt text.
fn subagent_prompt_caret(model: &Model) -> usize {
    let Some(prompt) = model.subagent_prompt.as_ref() else {
        return 0;
    };
    let mut caret = model
        .subagent_prompt_caret
        .unwrap_or(prompt.text.len())
        .min(prompt.text.len());
    while caret > 0 && !prompt.text.is_char_boundary(caret) {
        caret -= 1;
    }
    caret
}

/// Inserts text at the subagent prompt's caret and advances it.
fn subagent_prompt_insert(model: &mut Model, text: &str) {
    let caret = subagent_prompt_caret(model);
    let Some(prompt) = model.subagent_prompt.as_mut() else {
        return;
    };
    prompt.text.insert_str(caret, text);
    model.subagent_prompt_caret = Some(caret + text.len());
}

/// Routes one key inside the parent-to-child message composer.
fn handle_subagent_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    match key.code {
        KeyCode::Esc => {
            if let Some(prompt) = model.subagent_prompt.take()
                && !prompt.text.trim().is_empty()
            {
                model.notice(
                    "Message draft kept; press p to resume.",
                    crate::model::Level::Info,
                );
                model.subagent_prompt_draft = Some((prompt.target, prompt.text));
            }
            model.subagent_prompt_caret = None;
            return KeyAction::None;
        }
        KeyCode::Enter if is_newline_enter(key) => {
            subagent_prompt_insert(model, "\n");
            return KeyAction::None;
        }
        KeyCode::Enter => {
            let Some(prompt) = model.subagent_prompt.as_ref() else {
                return KeyAction::None;
            };
            if prompt.text.trim().is_empty() {
                return KeyAction::None;
            }
            let Some(prompt) = model.subagent_prompt.take() else {
                return KeyAction::None;
            };
            model.subagent_prompt_caret = None;
            return KeyAction::SubagentSend {
                target: prompt.target,
                text: prompt.text,
            };
        }
        _ => {}
    }
    let mut caret = subagent_prompt_caret(model);
    let Some(prompt) = model.subagent_prompt.as_mut() else {
        return KeyAction::None;
    };
    match key.code {
        KeyCode::Backspace => {
            let previous = previous_boundary(&prompt.text, caret);
            if previous < caret {
                prompt.text.replace_range(previous..caret, "");
                caret = previous;
            }
        }
        KeyCode::Delete => {
            let next = next_boundary(&prompt.text, caret);
            if next > caret {
                prompt.text.replace_range(caret..next, "");
            }
        }
        KeyCode::Left => caret = previous_boundary(&prompt.text, caret),
        KeyCode::Right => caret = next_boundary(&prompt.text, caret),
        KeyCode::Home => caret = 0,
        KeyCode::End => caret = prompt.text.len(),
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            prompt.text.clear();
            caret = 0;
        }
        KeyCode::Char('w') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let start = word_left(&prompt.text, caret);
            if start < caret {
                prompt.text.replace_range(start..caret, "");
                caret = start;
            }
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            prompt.text.insert(caret, ch);
            caret += ch.len_utf8();
        }
        _ => {}
    }
    model.subagent_prompt_caret = Some(caret);
    KeyAction::None
}

/// Routes one key inside the read-only child-session preview.
fn handle_subagent_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(action) = handle_preview_chrome_key(model, key) {
        return action;
    }
    let target = model
        .subagent_preview
        .as_ref()
        .map(|preview| (preview.id.clone(), preview.heading == "Subagent"));
    if let Some((target, true)) = target {
        match key.code {
            KeyCode::Char('p') => {
                open_subagent_prompt(model, &target);
                return KeyAction::None;
            }
            KeyCode::Char('i') => {
                if model.subagent_is_running(&target) {
                    return KeyAction::SubagentInterrupt(target);
                }
                model.notice(
                    format!("Subagent {target} is not running; nothing to interrupt."),
                    crate::model::Level::Info,
                );
                return KeyAction::None;
            }
            _ => {}
        }
    }
    let Some(preview) = model.subagent_preview.as_mut() else {
        return KeyAction::None;
    };
    let delta: i32 = match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.subagent_preview = None;
            model.preview_search = None;
            return KeyAction::None;
        }
        KeyCode::Up => -1,
        KeyCode::Down => 1,
        KeyCode::PageUp => -10,
        KeyCode::PageDown => 10,
        KeyCode::Home => -i32::from(u16::MAX),
        KeyCode::End => i32::from(u16::MAX),
        _ => return KeyAction::None,
    };
    let next = i32::from(preview.scroll).saturating_add(delta).max(0);
    preview.scroll = u16::try_from(next).unwrap_or(u16::MAX);
    KeyAction::None
}

/// Routes one key inside an open picker (keyboard-exclusive).
///
/// Type-to-filter uses plain printable characters; Up/Down and
/// PageUp/PageDown move the cursor, Enter confirms, Esc/Ctrl+C cancel.
/// Ctrl+U clears the filter. Unlisted keys are swallowed so a picker never
/// leaks keystrokes into the editor behind it.
#[expect(
    clippy::too_many_lines,
    reason = "the picker key router covers navigation, filter editing and resume toggles in one table"
)]
fn handle_picker_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    let closes = key.code == KeyCode::Esc
        || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL));
    if closes {
        model.close_picker();
        return KeyAction::None;
    }
    let Some(picker) = model.picker.as_mut() else {
        return KeyAction::None;
    };
    match key.code {
        KeyCode::Char('y') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            picker.selected_row().map_or(KeyAction::None, |row| {
                KeyAction::CopyPicker(row.value.clone())
            })
        }
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            match picker.confirm() {
                Some(choice) if matches!(choice.kind, PickerKind::Resume | PickerKind::Tree) => {
                    KeyAction::PickerPreview(choice)
                }
                _ => KeyAction::None,
            }
        }
        KeyCode::Char('r')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && picker.kind == PickerKind::Resume =>
        {
            if let Some(row) = picker.selected_row() {
                let text = if row.label == "(untitled)" {
                    String::new()
                } else {
                    row.label.clone()
                };
                let caret = text.len();
                model.rename_prompt = Some(crate::model::RenamePrompt {
                    target: row.value.clone(),
                    text,
                    caret,
                });
            }
            KeyAction::None
        }
        KeyCode::Char('d')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && picker.kind == PickerKind::Resume =>
        {
            model.notice(
                "Deleting stored sessions is not supported by session-persistence.",
                crate::model::Level::Info,
            );
            KeyAction::None
        }
        KeyCode::Tab if picker.kind == PickerKind::Resume => {
            picker.toggle_resume_scope();
            KeyAction::None
        }
        KeyCode::Char('s')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && picker.kind == PickerKind::Resume =>
        {
            picker.toggle_resume_sort();
            KeyAction::None
        }
        KeyCode::Char('n')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && picker.kind == PickerKind::Resume =>
        {
            picker.toggle_resume_named();
            KeyAction::None
        }
        KeyCode::Char('p')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && picker.kind == PickerKind::Resume =>
        {
            picker.toggle_resume_path();
            KeyAction::None
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            picker.clear_filter();
            KeyAction::None
        }
        KeyCode::Up => {
            picker.move_up();
            KeyAction::None
        }
        KeyCode::Down => {
            picker.move_down();
            KeyAction::None
        }
        KeyCode::PageUp => {
            for _ in 0..5 {
                picker.move_up();
            }
            KeyAction::None
        }
        KeyCode::PageDown => {
            for _ in 0..5 {
                picker.move_down();
            }
            KeyAction::None
        }
        KeyCode::Home => {
            picker.filter_home();
            KeyAction::None
        }
        KeyCode::End => {
            picker.filter_end();
            KeyAction::None
        }
        KeyCode::Left => {
            picker.filter_left();
            KeyAction::None
        }
        KeyCode::Right => {
            picker.filter_right();
            KeyAction::None
        }
        KeyCode::Backspace => {
            picker.pop_char();
            KeyAction::None
        }
        KeyCode::Delete => {
            picker.delete_filter_at();
            KeyAction::None
        }
        KeyCode::Enter => {
            let choice = picker.confirm();
            choice.map_or_else(
                || KeyAction::None,
                |choice| {
                    model.close_picker();
                    KeyAction::PickerConfirm(choice)
                },
            )
        }
        KeyCode::Char(character)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && !key.modifiers.contains(KeyModifiers::META) =>
        {
            picker.push_char(character);
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// Applies one setting and returns the loop-facing action with the effective
/// typed value.
fn apply_setting_action(model: &mut Model, key: &str, value: &serde_json::Value) -> KeyAction {
    model
        .apply_setting(key, value)
        .map_or(KeyAction::None, |applied| KeyAction::SettingChanged {
            key: key.to_owned(),
            value: applied,
        })
}

/// Routes one key inside the resume picker's inline rename prompt.
fn handle_rename_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let mut submit: Option<(String, String)> = None;
    let mut close = false;
    if let Some(prompt) = model.rename_prompt.as_mut() {
        let mut caret = prompt.caret.min(prompt.text.len());
        while caret > 0 && !prompt.text.is_char_boundary(caret) {
            caret -= 1;
        }
        match key.code {
            KeyCode::Esc => close = true,
            KeyCode::Char('c') if ctrl => close = true,
            KeyCode::Enter => {
                submit = Some((prompt.target.clone(), prompt.text.trim().to_owned()));
                close = true;
            }
            KeyCode::Left => prompt.caret = previous_boundary(&prompt.text, caret),
            KeyCode::Right => prompt.caret = next_boundary(&prompt.text, caret),
            KeyCode::Home => prompt.caret = 0,
            KeyCode::End => prompt.caret = prompt.text.len(),
            KeyCode::Backspace => {
                let previous = previous_boundary(&prompt.text, caret);
                if previous < caret {
                    prompt.text.replace_range(previous..caret, "");
                    prompt.caret = previous;
                }
            }
            KeyCode::Delete => {
                let next = next_boundary(&prompt.text, caret);
                if next > caret {
                    prompt.text.replace_range(caret..next, "");
                }
            }
            KeyCode::Char('u') if ctrl => {
                prompt.text.clear();
                prompt.caret = 0;
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::META) =>
            {
                prompt.text.insert(caret, ch);
                prompt.caret = caret + ch.len_utf8();
            }
            _ => {}
        }
    }
    if close {
        model.rename_prompt = None;
    }
    if let Some((target, title)) = submit {
        if title.is_empty() {
            model.notice(
                "A session title cannot be empty.",
                crate::model::Level::Error,
            );
            return KeyAction::None;
        }
        return KeyAction::RenameSession { target, title };
    }
    KeyAction::None
}

/// Routes one key inside the interactive `/settings` overlay.
#[expect(
    clippy::too_many_lines,
    reason = "the settings key router handles filter editing, value cycling and the theme submenu in one table"
)]
fn handle_settings_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    use crate::model::THEME_CHOICES;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if let Some(selected) = model
        .settings
        .as_ref()
        .and_then(|overlay| overlay.theme_menu)
    {
        match key.code {
            KeyCode::Esc => {
                if let Some(overlay) = model.settings.as_mut() {
                    overlay.theme_menu = None;
                }
                return KeyAction::None;
            }
            KeyCode::Up => {
                let len = THEME_CHOICES.len();
                if let Some(overlay) = model.settings.as_mut() {
                    overlay.theme_menu = Some((selected + len - 1) % len);
                }
                return KeyAction::None;
            }
            KeyCode::Down => {
                let len = THEME_CHOICES.len();
                if let Some(overlay) = model.settings.as_mut() {
                    overlay.theme_menu = Some((selected + 1) % len);
                }
                return KeyAction::None;
            }
            KeyCode::Enter => {
                let choice = THEME_CHOICES[selected.min(THEME_CHOICES.len() - 1)];
                if let Some(overlay) = model.settings.as_mut() {
                    overlay.theme_menu = None;
                }
                return apply_setting_action(model, "theme", &serde_json::json!(choice));
            }
            _ => return KeyAction::None,
        }
    }
    if key.code == KeyCode::Esc || (key.code == KeyCode::Char('c') && ctrl) {
        model.settings = None;
        return KeyAction::None;
    }
    let len = model.filtered_settings().len();
    let mut edited = false;
    let mut activate = false;
    if let Some(overlay) = model.settings.as_mut() {
        let mut caret = overlay.caret.min(overlay.filter.len());
        while caret > 0 && !overlay.filter.is_char_boundary(caret) {
            caret -= 1;
        }
        match key.code {
            KeyCode::Up => {
                if len > 0 {
                    overlay.selected = if overlay.selected == 0 {
                        len - 1
                    } else {
                        overlay.selected - 1
                    };
                }
            }
            KeyCode::Down => {
                if len > 0 && overlay.selected + 1 < len {
                    overlay.selected += 1;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => activate = true,
            KeyCode::Left => overlay.caret = previous_boundary(&overlay.filter, caret),
            KeyCode::Right => overlay.caret = next_boundary(&overlay.filter, caret),
            KeyCode::Home => overlay.caret = 0,
            KeyCode::End => overlay.caret = overlay.filter.len(),
            KeyCode::Backspace => {
                let previous = previous_boundary(&overlay.filter, caret);
                if previous < caret {
                    overlay.filter.replace_range(previous..caret, "");
                    overlay.caret = previous;
                    overlay.selected = 0;
                    edited = true;
                }
            }
            KeyCode::Delete => {
                let next = next_boundary(&overlay.filter, caret);
                if next > caret {
                    overlay.filter.replace_range(caret..next, "");
                    overlay.caret = caret;
                    overlay.selected = 0;
                    edited = true;
                }
            }
            KeyCode::Char('u') if ctrl => {
                overlay.filter.clear();
                overlay.caret = 0;
                overlay.selected = 0;
                edited = true;
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::META) =>
            {
                overlay.filter.insert(caret, ch);
                overlay.caret = caret + ch.len_utf8();
                overlay.selected = 0;
                edited = true;
            }
            _ => {}
        }
    }
    if edited {
        let len = model.filtered_settings().len();
        if let Some(overlay) = model.settings.as_mut() {
            overlay.selected = overlay.selected.min(len.saturating_sub(1));
        }
    }
    if activate {
        let entries = model.filtered_settings();
        let selected = model
            .settings
            .as_ref()
            .map_or(0, |overlay| overlay.selected);
        let Some(entry) = entries.get(selected) else {
            return KeyAction::None;
        };
        return match entry.key {
            "theme" => {
                let index = THEME_CHOICES
                    .iter()
                    .position(|choice| *choice == entry.value)
                    .unwrap_or(0);
                if let Some(overlay) = model.settings.as_mut() {
                    overlay.theme_menu = Some(index);
                }
                KeyAction::None
            }
            "tui-mode" => {
                let value = if model.tui_mode == "regular" {
                    "fullscreen"
                } else {
                    "regular"
                };
                apply_setting_action(model, "tui-mode", &serde_json::json!(value))
            }
            "show-reasoning" => {
                let value = !model.show_reasoning;
                apply_setting_action(model, "show-reasoning", &serde_json::json!(value))
            }
            "show-hardware-cursor" => {
                let value = !model.show_hardware_cursor;
                apply_setting_action(model, "show-hardware-cursor", &serde_json::json!(value))
            }
            "editor-padding-x" => {
                let value = (model.editor_padding_x + 1) % 4;
                apply_setting_action(model, "editor-padding-x", &serde_json::json!(value))
            }
            "output-pad" => {
                let value = 1 - model.output_pad.min(1);
                apply_setting_action(model, "output-pad", &serde_json::json!(value))
            }
            "autocomplete-max-visible" => {
                const CHOICES: [u16; 5] = [3, 5, 8, 12, 20];
                let next = CHOICES
                    .iter()
                    .copied()
                    .find(|choice| *choice > model.autocomplete_max_visible)
                    .unwrap_or(CHOICES[0]);
                apply_setting_action(model, "autocomplete-max-visible", &serde_json::json!(next))
            }
            _ => KeyAction::None,
        };
    }
    KeyAction::None
}

/// Routes one key inside the transcript search overlay.
fn handle_search_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    let closes = key.code == KeyCode::Esc
        || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL));
    if closes {
        if let Some(state) = model.search.as_ref()
            && !state.query.trim().is_empty()
        {
            model.last_search = Some((state.query.clone(), state.selected));
        }
        model.search = None;
        return KeyAction::None;
    }
    crate::search::refresh(model);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let mut edited = false;
    let mut moved: i8 = 0;
    if let Some(state) = model.search.as_mut() {
        let mut caret = state.caret.min(state.query.len());
        while caret > 0 && !state.query.is_char_boundary(caret) {
            caret -= 1;
        }
        let direction = match key.code {
            KeyCode::Up => Some(-1_i8),
            KeyCode::Down => Some(1),
            KeyCode::Enter | KeyCode::F(3) => Some(if shift { -1 } else { 1 }),
            KeyCode::Char('g') if ctrl => Some(if shift { -1 } else { 1 }),
            _ => None,
        };
        if let Some(direction) = direction {
            moved = direction;
        } else {
            match key.code {
                KeyCode::Left => {
                    state.caret = previous_boundary(&state.query, caret);
                }
                KeyCode::Right => {
                    state.caret = next_boundary(&state.query, caret);
                }
                KeyCode::Home => state.caret = 0,
                KeyCode::End => state.caret = state.query.len(),
                KeyCode::Backspace => {
                    let previous = previous_boundary(&state.query, caret);
                    if previous < caret {
                        state.query.replace_range(previous..caret, "");
                        state.caret = previous;
                        state.selected = 0;
                        state.invalidate();
                        edited = true;
                    }
                }
                KeyCode::Delete => {
                    let next = next_boundary(&state.query, caret);
                    if next > caret {
                        state.query.replace_range(caret..next, "");
                        state.caret = caret;
                        state.selected = 0;
                        state.invalidate();
                        edited = true;
                    }
                }
                KeyCode::Char('u') if ctrl => {
                    state.query.clear();
                    state.caret = 0;
                    state.selected = 0;
                    state.invalidate();
                    edited = true;
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && !key.modifiers.contains(KeyModifiers::META) =>
                {
                    state.query.insert(caret, ch);
                    state.caret = caret + ch.len_utf8();
                    state.selected = 0;
                    state.invalidate();
                    edited = true;
                }
                _ => {}
            }
        }
    }
    if edited {
        crate::search::refresh(model);
        crate::search::reveal_selected(model);
    } else if moved != 0 {
        search_step(model, moved);
    }
    KeyAction::None
}

/// Advances the search selection by one match in `direction` (wrapping).
/// When the overlay is closed, the last saved query reopens with its next
/// (or previous) match so jumping can continue without retyping.
fn search_step(model: &mut Model, direction: i8) {
    if model.search.is_none()
        && let Some((query, selected)) = model.last_search.clone()
    {
        model.search = Some(crate::search::SearchState {
            caret: query.len(),
            query,
            selected,
            ..crate::search::SearchState::default()
        });
    }
    crate::search::refresh(model);
    let len = model.search.as_ref().map_or(0, |state| state.matches.len());
    if len == 0 {
        return;
    }
    if let Some(state) = model.search.as_mut() {
        let current = state.selected.min(len - 1);
        state.selected = if direction < 0 {
            (current + len - 1) % len
        } else {
            (current + 1) % len
        };
    }
    crate::search::reveal_selected(model);
}

/// Routes one key inside the read-only plan preview overlay.
fn handle_plan_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(action) = handle_preview_chrome_key(model, key) {
        return action;
    }
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.plan_preview = None;
            model.preview_search = None;
        }
        KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.plan_preview = None;
            model.preview_search = None;
        }
        KeyCode::Up => model.scroll_plan_preview(-1),
        KeyCode::Down => model.scroll_plan_preview(1),
        KeyCode::PageUp => model.scroll_plan_preview(-10),
        KeyCode::PageDown => model.scroll_plan_preview(10),
        KeyCode::Home => model.scroll_plan_preview(-i32::from(u16::MAX)),
        KeyCode::End => model.scroll_plan_preview(i32::from(u16::MAX)),
        _ => {}
    }
    KeyAction::None
}

/// Routes one key inside the approval modal (keyboard-exclusive).
fn handle_approval_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    match key.code {
        KeyCode::PageUp => {
            model.approval_scroll = model.approval_scroll.saturating_add(10);
            return KeyAction::None;
        }
        KeyCode::PageDown => {
            model.approval_scroll = model.approval_scroll.saturating_sub(10);
            return KeyAction::None;
        }
        _ => {}
    }
    let Some(dialog) = model.approval.as_ref() else {
        return KeyAction::None;
    };
    let selected = dialog.selected;
    let custom_choice = match crate::keymap::action_for(&model.keybindings, key).as_deref() {
        Some("approval-confirm") => Some(ApprovalChoice::AllowedOnce),
        Some("approval-allow-session") => Some(ApprovalChoice::AllowedSession),
        Some("approval-deny") => Some(ApprovalChoice::Rejected),
        _ => None,
    };
    let choice = if custom_choice.is_some() {
        custom_choice
    } else {
        match key.code {
            KeyCode::Char('y') => Some(ApprovalChoice::AllowedOnce),
            KeyCode::Char('a') => Some(ApprovalChoice::AllowedSession),
            KeyCode::Char('n') | KeyCode::Esc => Some(ApprovalChoice::Rejected),
            // Ctrl+C withdraws the ask instead of denying it (Q3A + the card
            // footer: "ctrl+c cancel request"); the asker answers `cancelled`
            // so the tool pipeline records a cancellation, not a refusal.
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some(ApprovalChoice::Cancelled)
            }
            KeyCode::Up => {
                if let Some(dialog) = model.approval.as_mut() {
                    dialog.selected = (dialog.selected + 2) % 3;
                }
                None
            }
            KeyCode::Down => {
                if let Some(dialog) = model.approval.as_mut() {
                    dialog.selected = (dialog.selected + 1) % 3;
                }
                None
            }
            KeyCode::Enter => Some(match selected {
                0 => ApprovalChoice::AllowedOnce,
                1 => ApprovalChoice::AllowedSession,
                _ => ApprovalChoice::Rejected,
            }),
            _ => None,
        }
    };
    let Some(choice) = choice else {
        return KeyAction::None;
    };
    if choice == ApprovalChoice::AllowedSession
        && let Some(dialog) = model.approval.as_ref()
        && !model.allow_session.contains(&dialog.command)
    {
        model.allow_session.push(dialog.command.clone());
    }
    model.approval = None;
    model.approval_hover = None;
    model.approval_opened_ms = 0;
    KeyAction::AnswerApproval(choice)
}

/// Routes one key inside the question modal.
#[expect(
    clippy::too_many_lines,
    reason = "the question dialog state machine mirrors PRD 18.2"
)]
fn handle_question_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    // A plan-review question carries the complete plan in its detail; the
    // overlay is the full document, not the dialog's clipped preview.
    if key.code == KeyCode::Char('p')
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && let Some(dialog) = model.question.as_ref()
        && !dialog.on_review()
    {
        let question = &dialog.questions[dialog.page];
        if question.plan_review
            && let Some(detail) = question.detail.clone()
        {
            model.plan_preview = Some(crate::model::PlanPreview {
                title: question.header.clone().unwrap_or_else(|| "Plan".to_owned()),
                markdown: detail,
                scroll: 0,
            });
            return KeyAction::None;
        }
    }
    match key.code {
        KeyCode::PageUp => {
            model.question_scroll = model.question_scroll.saturating_sub(10);
            return KeyAction::None;
        }
        KeyCode::PageDown => {
            model.question_scroll = model.question_scroll.saturating_add(10);
            return KeyAction::None;
        }
        _ => {}
    }
    let Some(dialog) = model.question.as_mut() else {
        return KeyAction::None;
    };
    if dialog.on_review() {
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                dialog.review_selected = 1 - dialog.review_selected;
                KeyAction::None
            }
            KeyCode::Enter => {
                if dialog.review_selected == 0 {
                    let batch = dialog.answer_batch();
                    model.question = None;
                    KeyAction::AnswerQuestion(batch)
                } else {
                    model.question = None;
                    KeyAction::CancelQuestion
                }
            }
            KeyCode::Esc => {
                model.question = None;
                KeyAction::CancelQuestion
            }
            _ => KeyAction::None,
        }
    } else {
        let page = dialog.page;
        let option_count = dialog.questions[page].options.len();
        if dialog.editing_other {
            match key.code {
                KeyCode::Esc => {
                    dialog.editing_other = false;
                    return KeyAction::None;
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    model.question = None;
                    return KeyAction::CancelQuestion;
                }
                KeyCode::Enter => {
                    dialog.editing_other = false;
                    return advance_after_other(model)
                        .map_or(KeyAction::None, QuestionOutcome::into_action);
                }
                KeyCode::Tab => {
                    dialog.next_page();
                    model.question_scroll = 0;
                    return KeyAction::None;
                }
                KeyCode::BackTab => {
                    dialog.prev_page();
                    model.question_scroll = 0;
                    return KeyAction::None;
                }
                _ => {
                    handle_question_other_key(dialog, page, key);
                    return KeyAction::None;
                }
            }
        }
        match key.code {
            KeyCode::Esc => {
                model.question = None;
                KeyAction::CancelQuestion
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                model.question = None;
                KeyAction::CancelQuestion
            }
            KeyCode::Tab | KeyCode::Right => {
                dialog.next_page();
                model.question_scroll = 0;
                KeyAction::None
            }
            KeyCode::BackTab | KeyCode::Left => {
                dialog.prev_page();
                model.question_scroll = 0;
                KeyAction::None
            }
            KeyCode::Up => {
                dialog.cursor = if dialog.cursor == 0 {
                    option_count
                } else {
                    dialog.cursor - 1
                };
                KeyAction::None
            }
            KeyCode::Down => {
                dialog.cursor = if dialog.cursor >= option_count {
                    0
                } else {
                    dialog.cursor + 1
                };
                KeyAction::None
            }
            KeyCode::Char(ch @ '1'..='9') => {
                let row = usize::from(u8::try_from(ch).unwrap_or(b'1') - b'1');
                dialog.cursor = row.min(option_count);
                activate_row(model, row)
            }
            KeyCode::Char(' ') => {
                if dialog.cursor < option_count && dialog.questions[page].multi_select {
                    let selected = &mut dialog.selected[page];
                    selected[dialog.cursor] = !selected[dialog.cursor];
                }
                KeyAction::None
            }
            KeyCode::Enter => {
                if dialog.cursor < option_count {
                    if dialog.questions[page].multi_select {
                        let selected = &mut dialog.selected[page];
                        selected[dialog.cursor] = !selected[dialog.cursor];
                        KeyAction::None
                    } else {
                        let rejects = plan_review_rejects(dialog, page, dialog.cursor);
                        if rejects {
                            model.question = None;
                            return KeyAction::CancelQuestion;
                        }
                        let selected = &mut dialog.selected[page];
                        for flag in selected.iter_mut() {
                            *flag = false;
                        }
                        selected[dialog.cursor] = true;
                        clear_question_other(dialog, page);
                        advance_after_other(model)
                            .map_or(KeyAction::None, QuestionOutcome::into_action)
                    }
                } else {
                    dialog.editing_other = true;
                    KeyAction::None
                }
            }
            _ => KeyAction::None,
        }
    }
}

/// Ensures the per-question Other editor state exists for `page`.
fn ensure_question_other_edit(dialog: &mut QuestionDialog, page: usize) {
    while dialog.other_edit.len() <= page {
        dialog.other_edit.push(QuestionOtherEdit::default());
    }
}

/// Clears the Other answer and its editor history.
fn clear_question_other(dialog: &mut QuestionDialog, page: usize) {
    if let Some(other) = dialog.other.get_mut(page) {
        other.clear();
    }
    if let Some(edit) = dialog.other_edit.get_mut(page) {
        *edit = QuestionOtherEdit::default();
    }
}

/// Inserts `text` at the Other field's caret (undoable).
fn question_other_insert(dialog: &mut QuestionDialog, page: usize, text: &str) {
    question_other_insert_with(dialog, page, text, true);
}

/// Inserts `text` at the Other field's caret; `record_undo` lets a typed
/// word coalesce into one snapshot instead of one per character.
fn question_other_insert_with(
    dialog: &mut QuestionDialog,
    page: usize,
    text: &str,
    record_undo: bool,
) {
    if dialog.other.get(page).is_none() {
        return;
    }
    ensure_question_other_edit(dialog, page);
    let caret = dialog.other_edit[page].caret_in(&dialog.other[page]);
    if record_undo {
        dialog.other_edit[page].push_undo(&dialog.other[page], caret);
    }
    dialog.other[page].insert_str(caret, text);
    dialog.other_edit[page].set_caret(&dialog.other[page], caret + text.len());
}

/// Deletes `start..end` from the Other field (undoable).
fn question_other_delete(dialog: &mut QuestionDialog, page: usize, start: usize, end: usize) {
    if start >= end || dialog.other.get(page).is_none() {
        return;
    }
    ensure_question_other_edit(dialog, page);
    dialog.other_edit[page].push_undo(&dialog.other[page], start);
    dialog.other[page].replace_range(start..end, "");
    dialog.other_edit[page].set_caret(&dialog.other[page], start);
}

/// The start of the logical line containing `caret`.
fn other_line_start(text: &str, caret: usize) -> usize {
    text[..caret].rfind('\n').map_or(0, |index| index + 1)
}

/// The end of the logical line containing `caret`.
fn other_line_end(text: &str, caret: usize) -> usize {
    text[caret..]
        .find('\n')
        .map_or(text.len(), |offset| caret + offset)
}

/// Routes one key to the question Other editor (readline-style editing,
/// word deletion, line kills, undo/redo, and grapheme movement).
fn handle_question_other_key(dialog: &mut QuestionDialog, page: usize, key: KeyEvent) {
    if dialog.other.get(page).is_none() {
        return;
    }
    ensure_question_other_edit(dialog, page);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let text = dialog.other[page].clone();
    let caret = dialog.other_edit[page].caret_in(&text);
    match key.code {
        KeyCode::Left if ctrl || alt => {
            let target = word_left(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::Left => {
            let target = previous_boundary(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::Right if ctrl || alt => {
            let target = word_right(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::Right => {
            let target = next_boundary(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::Home if ctrl => dialog.other_edit[page].set_caret(&text, 0),
        KeyCode::Home => {
            let target = other_line_start(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::End if ctrl => dialog.other_edit[page].set_caret(&text, text.len()),
        KeyCode::End => {
            let target = other_line_end(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::Backspace if alt || ctrl => {
            let start = word_left(&text, caret);
            question_other_delete(dialog, page, start, caret);
        }
        KeyCode::Backspace => {
            let start = previous_boundary(&text, caret);
            question_other_delete(dialog, page, start, caret);
        }
        KeyCode::Delete if alt => {
            let end = word_right(&text, caret);
            question_other_delete(dialog, page, caret, end);
        }
        KeyCode::Delete => {
            let end = next_boundary(&text, caret);
            question_other_delete(dialog, page, caret, end);
        }
        KeyCode::Char('a') if ctrl => {
            let target = other_line_start(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::Char('e') if ctrl => {
            let target = other_line_end(&text, caret);
            dialog.other_edit[page].set_caret(&text, target);
        }
        KeyCode::Char('w') if ctrl => {
            let start = word_left(&text, caret);
            question_other_delete(dialog, page, start, caret);
        }
        KeyCode::Char('u') if ctrl => {
            let start = other_line_start(&text, caret);
            question_other_delete(dialog, page, start, caret);
        }
        KeyCode::Char('k') if ctrl => {
            let end = other_line_end(&text, caret);
            question_other_delete(dialog, page, caret, end);
        }
        KeyCode::Char('z' | 'Z') if ctrl && shift => {
            let mut text = dialog.other[page].clone();
            let _ = dialog.other_edit[page].redo(&mut text);
            dialog.other[page] = text;
        }
        KeyCode::Char('z' | '-' | '_') if ctrl => {
            let mut text = dialog.other[page].clone();
            let _ = dialog.other_edit[page].undo(&mut text);
            dialog.other[page] = text;
        }
        KeyCode::Char(ch) if !ctrl => {
            // Keep the same undo granularity as the main editor: a run of
            // word characters coalesces into one snapshot.
            let coalesce = !ch.is_whitespace()
                && caret > 0
                && text[..caret]
                    .chars()
                    .next_back()
                    .is_some_and(|previous| !previous.is_whitespace());
            question_other_insert_with(dialog, page, &ch.to_string(), !coalesce);
        }
        _ => {}
    }
}

/// Whether a plan-review selection is a rejection (anything but the
/// intent's approve label, including the Other row).
fn plan_review_rejects(dialog: &QuestionDialog, page: usize, row: usize) -> bool {
    let Some(question) = dialog.questions.get(page) else {
        return false;
    };
    if !question.plan_review {
        return false;
    }
    let label = question
        .options
        .get(row)
        .map(|option| option.label.as_str());
    question.approve.as_deref() != label
}

/// Activates one numbered row.
fn activate_row(model: &mut Model, row: usize) -> KeyAction {
    let Some(dialog) = model.question.as_mut() else {
        return KeyAction::None;
    };
    let page = dialog.page;
    let option_count = dialog.questions[page].options.len();
    if row >= option_count {
        dialog.editing_other = true;
        return KeyAction::None;
    }
    if plan_review_rejects(dialog, page, row) {
        model.question = None;
        return KeyAction::CancelQuestion;
    }
    if dialog.questions[page].multi_select {
        let selected = &mut dialog.selected[page];
        selected[row] = !selected[row];
        return KeyAction::None;
    }
    let selected = &mut dialog.selected[page];
    for flag in selected.iter_mut() {
        *flag = false;
    }
    selected[row] = true;
    clear_question_other(dialog, page);
    advance_after_other(model).map_or(KeyAction::None, QuestionOutcome::into_action)
}

/// One question submission outcome (an answer batch or a rejection).
enum QuestionOutcome {
    /// The batch the answerer endpoint returns.
    Answer(serde_json::Value),
    /// The plan-review rejection (mapped to `{cancelled:true}`).
    Cancel,
}

impl QuestionOutcome {
    /// Maps the outcome onto the loop action.
    fn into_action(self) -> KeyAction {
        match self {
            Self::Answer(batch) => KeyAction::AnswerQuestion(batch),
            Self::Cancel => KeyAction::CancelQuestion,
        }
    }
}

/// Advances to the next question, or the review page, or submits a single
/// question immediately (the dsh single-question submit-on-select rule).
fn advance_after_other(model: &mut Model) -> Option<QuestionOutcome> {
    let cancel = {
        let dialog = model.question.as_mut()?;
        if dialog.page + 1 < dialog.questions.len() {
            dialog.page += 1;
            dialog.cursor = 0;
            dialog.editing_other = false;
            return None;
        }
        dialog.page = dialog.questions.len();
        dialog.cursor = 0;
        dialog.review_selected = 0;
        if dialog.questions.len() != 1 {
            return None;
        }
        let question = &dialog.questions[0];
        question.plan_review && {
            let approve_index = question
                .options
                .iter()
                .position(|option| question.approve.as_deref() == Some(option.label.as_str()));
            let approved = approve_index.is_some_and(|index| {
                dialog
                    .selected
                    .first()
                    .and_then(|flags| flags.get(index))
                    .copied()
                    .unwrap_or(false)
            });
            let custom = dialog
                .other
                .first()
                .is_some_and(|text| !text.trim().is_empty());
            !approved || custom
        }
    };
    if cancel {
        model.question = None;
        return Some(QuestionOutcome::Cancel);
    }
    let batch = model.question.as_ref()?.answer_batch();
    model.question = None;
    Some(QuestionOutcome::Answer(batch))
}

#[cfg(test)]
mod tests {
    use super::{ApprovalChoice, KeyAction, handle_key, handle_paste};
    use crate::model::{ApprovalDialog, Model, SubagentPrompt};
    use crate::paste;
    use crate::picker::{Picker, PickerChoice, PickerKind, PickerRow};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    #[test]
    fn enter_submits_and_slash_lines_become_commands() {
        let mut model = Model::new("s", "/w");
        model.input = "hello".to_owned();
        model.caret = 5;
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::Submit("hello".to_owned())
        );
        model.input = "/compact".to_owned();
        model.caret = 8;
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::Command("/compact".to_owned())
        );
    }

    #[test]
    fn idle_ctrl_c_arms_then_exits_and_running_ctrl_c_interrupts() {
        let mut model = Model::new("s", "/w");
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::ArmExit);
        model.exit_armed = true;
        assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::Exit(0));
        model.running = true;
        assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::Interrupt);
    }

    #[test]
    fn approval_y_a_n_are_single_key_decisions() {
        let mut model = Model::new("s", "/w");
        model.approval = Some(ApprovalDialog {
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            command: "cargo test".to_owned(),
            selected: 0,
            queued: 1,
            agent: "s".to_owned(),
        });
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Char('a')), 0),
            KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
        );
        assert_eq!(model.allow_session, vec!["cargo test".to_owned()]);
        assert!(model.approval.is_none());
    }

    #[test]
    fn history_restores_the_draft() {
        let mut model = Model::new("s", "/w");
        model.history = vec!["one".to_owned(), "two".to_owned()];
        model.input = "draft".to_owned();
        model.caret = 5;
        handle_key(&mut model, key(KeyCode::Up), 0);
        assert_eq!(model.input, "two");
        handle_key(&mut model, key(KeyCode::Up), 0);
        assert_eq!(model.input, "one");
        handle_key(&mut model, key(KeyCode::Down), 0);
        handle_key(&mut model, key(KeyCode::Down), 0);
        assert_eq!(model.input, "draft");
    }

    #[test]
    fn a_plan_review_question_opens_and_scrolls_the_full_plan_overlay() {
        let mut model = Model::new("s", "/w");
        model.question = Some(crate::model::QuestionDialog {
            questions: vec![crate::model::QuestionView {
                id: "plan-review".to_owned(),
                header: Some("Plan review".to_owned()),
                question: "Approve this plan?".to_owned(),
                detail: Some("# Plan\n\nline one\nline two".to_owned()),
                options: vec![
                    crate::model::QuestionOptionView {
                        label: "Approve".to_owned(),
                        description: None,
                    },
                    crate::model::QuestionOptionView {
                        label: "Keep planning".to_owned(),
                        description: None,
                    },
                ],
                multi_select: false,
                approve: Some("Approve".to_owned()),
                plan_review: true,
            }],
            page: 0,
            cursor: 0,
            selected: vec![vec![false, false]],
            other: vec![String::new()],
            other_edit: Vec::new(),
            editing_other: false,
            review_selected: 0,
            agent: "s".to_owned(),
            call_id: None,
        });
        let ctrl_p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_p, 0), KeyAction::None);
        let preview = model.plan_preview.as_ref().expect("overlay opens");
        assert_eq!(preview.title, "Plan review");
        assert!(preview.markdown.contains("line two"));
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(model.plan_preview.as_ref().expect("still open").scroll, 1);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(model.plan_preview.is_none(), "esc closes the overlay");
        assert!(
            model.question.is_some(),
            "the question survives the overlay"
        );
    }

    #[test]
    fn the_subagent_panel_opens_interrupts_and_composes_messages() {
        let mut model = Model::new("s", "/w");
        model.subagents = vec![
            crate::model::SubagentRow {
                id: "child-1".to_owned(),
                label: Some("first".to_owned()),
                mode: "continuable".to_owned(),
                created_at: 1,
            },
            crate::model::SubagentRow {
                id: "child-2".to_owned(),
                label: Some("second".to_owned()),
                mode: "one-shot".to_owned(),
                created_at: 2,
            },
        ];
        model.subagent_panel = true;
        model.apply_subagent_start(&serde_json::json!({
            "id": "child-2",
            "parent": "s",
            "local": true,
        }));
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(model.subagent_selected, 1);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::SubagentOpen("child-2".to_owned())
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Char('i')), 0),
            KeyAction::SubagentInterrupt("child-2".to_owned())
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Char('p')), 0),
            KeyAction::None
        );
        assert_eq!(
            model.subagent_prompt.as_ref().expect("composer").target,
            "child-2"
        );
        for ch in "hello".chars() {
            handle_key(&mut model, key(KeyCode::Char(ch)), 0);
        }
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::SubagentSend {
                target: "child-2".to_owned(),
                text: "hello".to_owned(),
            }
        );
        assert!(model.subagent_prompt.is_none());
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(!model.subagent_panel);
    }

    #[test]
    fn picker_ctrl_y_copies_the_selected_row_value() {
        let mut model = Model::new("s", "/work");
        model.picker = Some(crate::picker::Picker::new(
            crate::picker::PickerKind::Tree,
            "Session tree",
            vec![
                crate::picker::PickerRow::new("s-parent", "Parent *", "1s ago"),
                crate::picker::PickerRow::new("s-child", "Child", "1s ago · [fork]"),
            ],
        ));
        let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_y, 0),
            KeyAction::CopyPicker("s-parent".to_owned())
        );
        handle_key(&mut model, key(KeyCode::Down), 0);
        assert_eq!(
            handle_key(&mut model, ctrl_y, 0),
            KeyAction::CopyPicker("s-child".to_owned())
        );
    }

    #[test]
    fn a_child_preview_closes_and_scrolls_without_changing_the_session() {
        let mut model = Model::new("s", "/w");
        model.subagent_preview = Some(crate::model::SubagentPreview {
            heading: "Subagent".to_owned(),
            id: "child-1".to_owned(),
            title: "first".to_owned(),
            lines: (0..30).map(|index| format!("line {index}")).collect(),
            scroll: 0,
        });
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(model.subagent_preview.as_ref().expect("open").scroll, 1);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::PageDown), 0),
            KeyAction::None
        );
        assert_eq!(model.subagent_preview.as_ref().expect("open").scroll, 11);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(model.subagent_preview.is_none());
        assert_eq!(model.session_id, "s");
    }

    #[test]
    fn the_jobs_panel_opens_output_and_kills_without_the_input_line() {
        let mut model = Model::new("s", "/w");
        model.jobs = vec![
            crate::model::JobRow {
                id: "bash-1".to_owned(),
                kind: "bash".to_owned(),
                label: "build".to_owned(),
                status: "running".to_owned(),
                progress: Some("50%".to_owned()),
                detail: None,
                started_at: None,
                finished_at: None,
                output_total: 0,
            },
            crate::model::JobRow {
                id: "bash-2".to_owned(),
                kind: "bash".to_owned(),
                label: "test".to_owned(),
                status: "completed".to_owned(),
                progress: None,
                detail: Some("exit 0".to_owned()),
                started_at: None,
                finished_at: None,
                output_total: 0,
            },
        ];
        model.job_panel = true;
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(model.job_selected, 1);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::JobShow("bash-2".to_owned())
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Char('k')), 0),
            KeyAction::None,
            "settled rows only report the already-finished notice"
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(!model.job_panel);
        model.job_output = Some(crate::model::JobOutputPreview::snapshot(
            "bash-2",
            "test",
            (0..30).map(|index| format!("line {index}")).collect(),
        ));
        assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::PageDown), 0),
            KeyAction::None
        );
        assert_eq!(model.job_output.as_ref().expect("open").scroll, 10);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(model.job_output.is_none());
    }

    #[test]
    fn a_file_preview_scrolls_and_closes() {
        let mut model = Model::new("s", "/w");
        model.file_preview = Some(crate::model::FilePreview {
            path: "/w/README.md".to_owned(),
            lines: (0..30).map(|index| format!("line {index}")).collect(),
            scroll: 0,
        });
        assert_eq!(
            handle_key(&mut model, key(KeyCode::PageDown), 0),
            KeyAction::None
        );
        assert_eq!(model.file_preview.as_ref().expect("open").scroll, 10);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(model.file_preview.is_none());
    }

    #[test]
    fn paste_routes_to_the_focused_input_and_normalizes_newlines() {
        let mut model = Model::new("s", "/work");
        model.input = "keep".to_owned();
        model.caret = 4;

        model.subagent_panel = true;
        model.subagent_prompt = Some(SubagentPrompt {
            target: "child".to_owned(),
            text: String::new(),
        });
        handle_paste(&mut model, "one\r\ntwo\rthree", 0);
        assert_eq!(model.input, "keep", "the hidden editor is untouched");
        assert_eq!(
            model.subagent_prompt.as_ref().expect("prompt").text,
            "one\ntwo\nthree"
        );
        model.subagent_prompt = None;
        model.subagent_panel = false;

        model.info_panel = Some(crate::model::InfoPanel {
            title: "Info".to_owned(),
            lines: vec!["row".to_owned()],
            scroll: 0,
        });
        handle_paste(&mut model, "ignored", 0);
        assert_eq!(model.input, "keep", "read-only overlays swallow paste");
        model.info_panel = None;

        model.secret_prompt = Some(crate::model::SecretPrompt {
            reference: "ref".to_owned(),
            value: String::new(),
        });
        handle_paste(&mut model, "sec\r\nret", 0);
        assert_eq!(
            model.secret_prompt.as_ref().expect("secret").value,
            "sec\nret"
        );
        assert_eq!(model.input, "keep");
        model.secret_prompt = None;

        model.question = Some(crate::model::QuestionDialog {
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Q".to_owned(),
                detail: None,
                options: vec![crate::model::QuestionOptionView {
                    label: "A".to_owned(),
                    description: None,
                }],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
            page: 0,
            cursor: 1,
            selected: vec![vec![false]],
            other: vec![String::new()],
            other_edit: Vec::new(),
            editing_other: true,
            review_selected: 0,
            agent: "s".to_owned(),
            call_id: None,
        });
        handle_paste(&mut model, "free\r\ntext", 0);
        assert_eq!(
            model.question.as_ref().expect("question").other[0],
            "free\ntext"
        );
        assert_eq!(model.input, "keep");
        if let Some(question) = model.question.as_mut() {
            question.editing_other = false;
        }
        handle_paste(&mut model, "not the other field", 0);
        assert_eq!(
            model.question.as_ref().expect("question").other[0],
            "free\ntext"
        );
        assert_eq!(model.input, "keep");
        model.question = None;

        model.plan_preview = Some(crate::model::PlanPreview {
            title: "Plan".to_owned(),
            markdown: "# plan".to_owned(),
            scroll: 0,
        });
        handle_paste(&mut model, "ignored too", 0);
        assert_eq!(model.input, "keep");
        model.plan_preview = None;

        model.input = "ac".to_owned();
        model.caret = 1;
        handle_paste(&mut model, "b\r\nd", 0);
        assert_eq!(model.input, "ab\ndc");
        assert_eq!(model.caret, 4);
    }

    #[test]
    fn shift_enter_inserts_a_newline_instead_of_submitting() {
        let mut model = Model::new("s", "/work");
        model.input = "line".to_owned();
        model.caret = 4;
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(handle_key(&mut model, shift_enter, 0), KeyAction::None);
        assert_eq!(model.input, "line\n");
    }

    #[test]
    fn vertical_moves_track_visual_rows_with_a_sticky_column() {
        let mut model = Model::new("s", "/work");
        model.input_width = 10;
        model.input = "abcdefghij\nklmnopqrst".to_owned();
        model.caret = 2;
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(model.caret, 10, "clamped on the short wrapped row");
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(model.caret, 13, "the preferred column is restored");
        assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
        assert_eq!(model.caret, 10);
        assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
        assert_eq!(model.caret, 2);
        // A fresh horizontal move drops the sticky column.
        handle_key(&mut model, key(KeyCode::Right), 0);
        assert_eq!(model.preferred_visual_col, None);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(
            model.caret, 10,
            "row 1 with target column 3 clamps to its end"
        );
    }

    #[test]
    fn up_and_down_only_switch_history_at_the_visual_edges() {
        let mut model = Model::new("s", "/work");
        model.input_width = 10;
        model.input = "abcdefghij".to_owned();
        model.caret = 2;
        model.history = vec!["old".to_owned()];
        // Row 1 exists below, so Down moves the caret instead of history.
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
        assert_eq!(model.input, "abcdefghij");
        // Back on the first row, Up switches to history.
        handle_key(&mut model, key(KeyCode::Up), 0);
        handle_key(&mut model, key(KeyCode::Up), 0);
        assert_eq!(model.input, "old");
    }

    #[test]
    fn home_and_end_use_the_visual_row() {
        let mut model = Model::new("s", "/work");
        model.input_width = 10;
        model.input = "0123456789".to_owned();
        model.caret = 10;
        handle_key(&mut model, key(KeyCode::Home), 0);
        assert_eq!(model.caret, 9, "start of the second visual row");
        handle_key(&mut model, key(KeyCode::End), 0);
        assert_eq!(model.caret, 10);
        handle_key(&mut model, ctrl('a'), 0);
        assert_eq!(model.caret, 9);
        handle_key(&mut model, ctrl('e'), 0);
        assert_eq!(model.caret, 10);
        // Ctrl+Home/Ctrl+End belong to the transcript viewport (pi
        // `tui.altScreen.top/bottom`); caret buffer edges stay Ctrl+A/E.
    }

    #[test]
    fn left_right_and_delete_use_grapheme_boundaries() {
        let mut model = Model::new("s", "/work");
        // "a" + combining acute is one grapheme; the flag is one grapheme.
        model.input = "a\u{301}x🇨🇳y".to_owned();
        model.caret = 0;
        handle_key(&mut model, key(KeyCode::Right), 0);
        assert_eq!(model.caret, 3, "a + combining acute");
        handle_key(&mut model, key(KeyCode::Right), 0);
        assert_eq!(model.caret, 4);
        handle_key(&mut model, key(KeyCode::Right), 0);
        assert_eq!(model.caret, 12, "the flag is one grapheme");
        handle_key(&mut model, key(KeyCode::Left), 0);
        assert_eq!(model.caret, 4);
        handle_key(&mut model, key(KeyCode::Left), 0);
        assert_eq!(model.caret, 3);
        handle_key(&mut model, key(KeyCode::Backspace), 0);
        assert_eq!(model.input, "x🇨🇳y");
        model.caret = 1;
        handle_key(&mut model, key(KeyCode::Delete), 0);
        assert_eq!(model.input, "xy");
    }

    #[test]
    fn word_moves_kills_yank_and_yank_pop() {
        let mut model = Model::new("s", "/work");
        model.input = "hello world foo".to_owned();
        model.caret = model.input.len();
        let alt_left = KeyEvent::new(KeyCode::Left, KeyModifiers::ALT);
        let alt_right = KeyEvent::new(KeyCode::Right, KeyModifiers::ALT);
        let ctrl_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL);
        handle_key(&mut model, alt_left, 0);
        assert_eq!(model.caret, 12);
        handle_key(&mut model, ctrl_left, 0);
        assert_eq!(model.caret, 6);
        handle_key(&mut model, alt_right, 0);
        assert_eq!(model.caret, 11);
        handle_key(&mut model, ctrl('w'), 0);
        assert_eq!(model.input, "hello  foo");
        handle_key(&mut model, ctrl('y'), 0);
        assert_eq!(model.input, "hello world foo");

        let mut pop = Model::new("s", "/work");
        pop.input = "aaa bbb ccc".to_owned();
        pop.caret = pop.input.len();
        handle_key(&mut pop, ctrl('w'), 0);
        assert_eq!(pop.input, "aaa bbb ");
        pop.caret = 0;
        handle_key(&mut pop, key(KeyCode::End), 0);
        // Home/End reset state, so the second kill is a fresh ring entry.
        pop.caret = pop.input.len();
        handle_key(&mut pop, ctrl('w'), 0);
        assert_eq!(pop.input, "aaa ");
        assert_eq!(pop.caret, 4);
        handle_key(&mut pop, ctrl('y'), 0);
        assert_eq!(pop.input, "aaa bbb ");
        let alt_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT);
        handle_key(&mut pop, alt_y, 0);
        assert_eq!(pop.input, "aaa ccc");

        let mut end = Model::new("s", "/work");
        end.input = "first line\nsecond line".to_owned();
        end.caret = 6;
        handle_key(&mut end, ctrl('k'), 0);
        assert_eq!(end.input, "first \nsecond line");
        handle_key(&mut end, ctrl('y'), 0);
        assert_eq!(end.input, "first line\nsecond line");
    }

    #[test]
    fn undo_coalesces_words_and_redo_restores_them() {
        let mut model = Model::new("s", "/work");
        for ch in "abc".chars() {
            handle_key(&mut model, key(KeyCode::Char(ch)), 0);
        }
        assert_eq!(model.input, "abc");
        let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_minus, 0);
        assert_eq!(model.input, "", "the whole word is one undo unit");
        let mut redo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        redo.modifiers.insert(KeyModifiers::SHIFT);
        handle_key(&mut model, redo, 0);
        assert_eq!(model.input, "abc");
        for ch in " d".chars() {
            handle_key(&mut model, key(KeyCode::Char(ch)), 0);
        }
        assert_eq!(model.input, "abc d");
        handle_key(&mut model, ctrl_minus, 0);
        assert_eq!(
            model.input, "abc",
            "space and the following word undo together"
        );
        handle_key(&mut model, key(KeyCode::Backspace), 0);
        assert_eq!(model.input, "ab");
        handle_key(&mut model, ctrl_minus, 0);
        assert_eq!(model.input, "abc", "undo restores a deletion");
    }

    #[test]
    fn ctrl_plus_bracket_jumps_to_the_typed_character() {
        let mut model = Model::new("s", "/work");
        model.input = "abcabc".to_owned();
        model.caret = 0;
        let ctrl_close = KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_close, 0);
        assert_eq!(model.caret, 0);
        handle_key(&mut model, key(KeyCode::Char('b')), 0);
        assert_eq!(model.caret, 1);
        handle_key(&mut model, ctrl_close, 0);
        handle_key(&mut model, key(KeyCode::Char('b')), 0);
        assert_eq!(model.caret, 4);
        let mut backward = ctrl_close;
        backward.modifiers = KeyModifiers::CONTROL | KeyModifiers::ALT;
        model.caret = 5;
        handle_key(&mut model, backward, 0);
        handle_key(&mut model, key(KeyCode::Char('a')), 0);
        assert_eq!(model.caret, 3);
    }

    #[test]
    fn secret_prompt_edits_at_its_caret_and_clears_on_submit() {
        let mut model = Model::new("s", "/work");
        model.secret_prompt = Some(crate::model::SecretPrompt {
            reference: "openai".to_owned(),
            value: "abc".to_owned(),
        });
        handle_key(&mut model, key(KeyCode::Left), 0);
        handle_key(&mut model, key(KeyCode::Char('X')), 0);
        assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "abXc");
        handle_key(&mut model, key(KeyCode::Delete), 0);
        assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "abX");
        handle_key(&mut model, key(KeyCode::Home), 0);
        handle_key(&mut model, key(KeyCode::Char('Z')), 0);
        assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "ZabX");
        handle_key(&mut model, key(KeyCode::Backspace), 0);
        assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "abX");
        handle_key(&mut model, ctrl('u'), 0);
        assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "");
        let action = handle_key(&mut model, key(KeyCode::Enter), 0);
        assert!(matches!(action, KeyAction::SecretSubmit { value, .. } if value.is_empty()));
        assert!(model.secret_prompt.is_none());
        assert_eq!(model.secret_caret, None);
    }

    #[test]
    fn subagent_prompt_edits_at_its_caret_with_multiline_input() {
        let mut model = Model::new("s", "/work");
        model.subagent_panel = true;
        model.subagent_prompt = Some(SubagentPrompt {
            target: "child".to_owned(),
            text: "hello".to_owned(),
        });
        handle_key(&mut model, key(KeyCode::Home), 0);
        handle_key(&mut model, key(KeyCode::Char('X')), 0);
        assert_eq!(
            model.subagent_prompt.as_ref().expect("prompt").text,
            "Xhello"
        );
        handle_key(&mut model, key(KeyCode::End), 0);
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        handle_key(&mut model, shift_enter, 0);
        assert_eq!(
            model.subagent_prompt.as_ref().expect("prompt").text,
            "Xhello\n"
        );
        handle_key(&mut model, key(KeyCode::Backspace), 0);
        handle_key(&mut model, key(KeyCode::Left), 0);
        handle_key(&mut model, key(KeyCode::Delete), 0);
        assert_eq!(
            model.subagent_prompt.as_ref().expect("prompt").text,
            "Xhell"
        );
        let action = handle_key(&mut model, key(KeyCode::Enter), 0);
        assert_eq!(
            action,
            KeyAction::SubagentSend {
                target: "child".to_owned(),
                text: "Xhell".to_owned(),
            }
        );
        assert!(model.subagent_prompt.is_none());
        assert_eq!(model.subagent_prompt_caret, None);
    }

    #[test]
    fn approval_page_keys_scroll_the_command_preview() {
        let mut model = Model::new("s", "/work");
        model.approval = Some(ApprovalDialog {
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            command: (1..=30)
                .map(|index| format!("cmd-{index}"))
                .collect::<Vec<_>>()
                .join("\n"),
            selected: 0,
            queued: 1,
            agent: "s".to_owned(),
        });
        assert_eq!(
            handle_key(&mut model, key(KeyCode::PageUp), 0),
            KeyAction::None
        );
        assert_eq!(model.approval_scroll, 10);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::PageDown), 0),
            KeyAction::None
        );
        assert_eq!(model.approval_scroll, 0);
        handle_key(&mut model, key(KeyCode::PageDown), 0);
        assert_eq!(model.approval_scroll, 0, "never underflows at the tail");
    }

    #[test]
    fn ctrl_v_in_the_resume_picker_requests_a_preview_and_keeps_the_picker() {
        let mut model = Model::new("s", "/w");
        model.open_picker(Picker::new(
            PickerKind::Resume,
            "Resume",
            vec![PickerRow::new("session-1", "One", "2m ago")],
        ));
        let ctrl_v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_v, 0),
            KeyAction::PickerPreview(PickerChoice {
                kind: PickerKind::Resume,
                value: "session-1".to_owned(),
                target: None,
            })
        );
        assert!(model.picker.is_some(), "preview leaves the picker open");

        let mut other = Model::new("s", "/w");
        other.open_picker(Picker::new(
            PickerKind::Model,
            "Models",
            vec![PickerRow::new("p/m", "Model", "")],
        ));
        assert_eq!(handle_key(&mut other, ctrl_v, 0), KeyAction::None);
    }
    #[test]
    fn large_paste_folds_into_an_atomic_marker_and_expands_on_submit() {
        let mut model = Model::new("s", "/work");
        let large = (1..=12)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        handle_paste(&mut model, &large, 0);
        let marker = paste::marker_text(1, &large);
        assert_eq!(model.input, marker);
        assert_eq!(model.caret, marker.len());
        assert_eq!(model.pastes.len(), 1);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::Submit(large)
        );

        let mut small = Model::new("s", "/work");
        handle_paste(&mut small, "one\r\ntwo", 0);
        assert_eq!(small.input, "one\ntwo");
        assert!(small.pastes.is_empty(), "short pastes stay inline");
    }

    #[test]
    fn paste_marker_moves_and_deletes_as_one_atom() {
        let mut model = Model::new("s", "/work");
        let large = (1..=12)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        handle_paste(&mut model, &large, 0);
        let marker = paste::marker_text(1, &large);
        handle_key(&mut model, key(KeyCode::Left), 0);
        assert_eq!(model.caret, 0, "left jumps over the whole marker");
        handle_key(&mut model, key(KeyCode::Right), 0);
        assert_eq!(model.caret, marker.len());
        handle_key(&mut model, key(KeyCode::Left), 0);
        handle_key(&mut model, key(KeyCode::Delete), 0);
        assert_eq!(model.input, "");
        let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_minus, 0);
        assert_eq!(model.input, marker, "undo restores the marker");
        assert_eq!(model.pastes.len(), 1, "undo restores the paste registry");
        model.caret = model.input.len();
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::Submit(large)
        );
    }

    #[test]
    fn history_navigation_restores_draft_caret_and_paste_state() {
        let mut model = Model::new("s", "/work");
        model.history = vec!["older".to_owned()];
        let large = (1..=12)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        model.input = "draft ".to_owned();
        model.caret = 6;
        handle_paste(&mut model, &large, 0);
        let marker = paste::marker_text(1, &large);
        let full = format!("draft {marker}");
        assert_eq!(model.input, full);
        model.caret = 6;
        handle_key(&mut model, key(KeyCode::Up), 0);
        assert_eq!(model.input, "older");
        assert_eq!(model.pastes.len(), 0);
        handle_key(&mut model, key(KeyCode::Down), 0);
        assert_eq!(model.input, full);
        assert_eq!(model.caret, 6, "the draft caret is restored");
        assert_eq!(
            model.pastes.len(),
            1,
            "the draft paste registry is restored"
        );
        let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_minus, 0);
        assert_eq!(model.input, "older", "history switching is undoable");
    }

    #[test]
    fn picker_filter_edits_at_the_caret_and_accepts_paste() {
        let mut model = Model::new("s", "/work");
        model.input = "keep".to_owned();
        model.caret = 4;
        model.open_picker(Picker::new(
            PickerKind::Resume,
            "Resume",
            vec![PickerRow::new("s-1", "abc", "")],
        ));
        for character in "ac".chars() {
            handle_key(&mut model, key(KeyCode::Char(character)), 0);
        }
        handle_key(&mut model, key(KeyCode::Left), 0);
        handle_key(&mut model, key(KeyCode::Char('b')), 0);
        let picker = model.picker.as_ref().expect("picker");
        assert_eq!(picker.filter, "abc");
        assert_eq!(picker.filter_caret(), 2);
        assert_eq!(picker.rows.len(), 1);
        handle_key(&mut model, key(KeyCode::Delete), 0);
        handle_paste(&mut model, "XY", 0);
        let picker = model.picker.as_ref().expect("picker");
        assert_eq!(picker.filter, "abXY");
        assert_eq!(picker.filter_caret(), 4);
        assert_eq!(picker.rows.len(), 0);
        handle_key(&mut model, key(KeyCode::Home), 0);
        handle_key(&mut model, key(KeyCode::Delete), 0);
        handle_key(&mut model, key(KeyCode::Char('z')), 0);
        let picker = model.picker.as_ref().expect("picker");
        assert_eq!(picker.filter, "zbXY");
        assert_eq!(model.input, "keep", "the hidden editor is untouched");
    }
    #[test]
    fn terminal_overlay_forwards_paste_and_keys_while_shift_scrolls() {
        let mut model = Model::new("s", "/work");
        model.input = "keep".to_owned();
        model.caret = 4;
        model.terminal = Some(
            crate::terminal_view::TerminalView::from_open(
                "term-1",
                &serde_json::json!({"stream":{"streamId":"s-1","open":{
                    "sequence":1,"screen":"","writable":true
                }}}),
            )
            .expect("view"),
        );
        assert_eq!(
            handle_paste(&mut model, "ls\r\n", 0),
            KeyAction::TerminalSend("ls\n".to_owned())
        );
        assert_eq!(
            model.input, "keep",
            "terminal paste never touches the editor"
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Up), 0),
            KeyAction::TerminalSend("\u{1b}[A".to_owned())
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::PageUp), 0),
            KeyAction::TerminalSend("\u{1b}[5~".to_owned())
        );
        let shift_up = KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT);
        assert_eq!(handle_key(&mut model, shift_up, 0), KeyAction::None);
        assert_eq!(
            model.terminal.as_ref().expect("terminal").scroll,
            1,
            "shift+up scrolls the local view back"
        );
        let ctrl_x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_x, 0),
            KeyAction::TerminalSend("\u{18}".to_owned())
        );
    }
    #[test]
    fn completion_pages_navigate_and_path_tokens_apply() {
        let mut model = Model::new("s", "/work");
        model.input = "/".to_owned();
        model.caret = 1;
        model.refresh_completion(0);
        let _ = model.poll_completion(120).expect("query due");
        let items = (0..10)
            .map(|index| crate::complete::CompletionItem {
                label: format!("/cmd{index}"),
                description: String::new(),
            })
            .collect();
        model.set_completion(items);
        handle_key(&mut model, key(KeyCode::PageDown), 0);
        assert_eq!(
            model.completion.as_ref().expect("menu").selected,
            5,
            "PageDown moves one configured page (default 5 rows)"
        );
        handle_key(&mut model, key(KeyCode::PageUp), 0);
        assert_eq!(model.completion.as_ref().expect("menu").selected, 0);
        model.autocomplete_max_visible = 4;
        handle_key(&mut model, key(KeyCode::PageDown), 0);
        assert_eq!(
            model.completion.as_ref().expect("menu").selected,
            4,
            "PageDown follows the configured visible-row count"
        );
        model.autocomplete_max_visible = 5;

        let mut path = Model::new("s", "/work");
        path.input = "./".to_owned();
        path.caret = 2;
        path.refresh_completion(0);
        let query = path.poll_completion(120).expect("path query due");
        assert_eq!(query.kind, crate::model::CompletionKind::Path);
        assert_eq!((query.start, query.end), (0, 2));
        path.set_completion(vec![crate::complete::CompletionItem {
            label: "./src/".to_owned(),
            description: String::new(),
        }]);
        handle_key(&mut path, key(KeyCode::Tab), 0);
        assert_eq!(path.input, "./src/", "a directory keeps the trailing slash");

        path.input = "./src/ma".to_owned();
        path.caret = path.input.len();
        path.refresh_completion(200);
        let _ = path.poll_completion(320).expect("path query due");
        path.set_completion(vec![crate::complete::CompletionItem {
            label: "./src/main.rs".to_owned(),
            description: String::new(),
        }]);
        handle_key(&mut path, key(KeyCode::Tab), 0);
        assert_eq!(path.input, "./src/main.rs ");
    }
    #[test]
    fn backslash_enter_continues_at_the_caret_in_the_middle_of_a_line() {
        let mut model = Model::new("s", "/work");
        model.input = "ab\\cd".to_owned();
        model.caret = 3;
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::None
        );
        assert_eq!(model.input, "ab\ncd");
        assert_eq!(model.caret, 3);
    }
    #[test]
    fn idle_ctrl_c_and_esc_clear_a_draft_and_ctrl_d_exits_when_empty() {
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut model = Model::new("s", "/work");
        model.input = "draft".to_owned();
        model.caret = 5;
        assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::None);
        assert_eq!(model.input, "", "idle Ctrl+C clears the draft first");
        assert!(!model.exit_armed);
        assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::ArmExit);
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_d, 0), KeyAction::Exit(0));

        model.input = "draft".to_owned();
        model.caret = 5;
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert_eq!(model.input, "", "idle Esc clears a non-empty draft");
    }

    #[test]
    fn secret_prompt_reveal_toggles_and_resets_on_submit() {
        let mut model = Model::new("s", "/work");
        model.secret_prompt = Some(crate::model::SecretPrompt {
            reference: "ref".to_owned(),
            value: "hunter2".to_owned(),
        });
        assert!(!model.secret_reveal);
        let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
        assert!(model.secret_reveal);
        assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
        assert!(!model.secret_reveal);
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::SecretSubmit {
                reference: "ref".to_owned(),
                value: "hunter2".to_owned(),
            }
        );
        assert!(!model.secret_reveal);
    }
    #[test]
    fn search_overlay_edits_query_and_selects_matches() {
        let mut model = Model::new("s", "/work");
        model
            .blocks
            .push(crate::model::Block::User("needle one".to_owned()));
        model
            .blocks
            .push(crate::model::Block::Assistant("other needle".to_owned()));
        let open = KeyEvent::new(
            KeyCode::Char('f'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        assert_eq!(handle_key(&mut model, open, 0), KeyAction::None);
        assert!(model.search.is_some());
        for ch in "needle".chars() {
            handle_key(&mut model, key(KeyCode::Char(ch)), 0);
        }
        assert_eq!(model.search.as_ref().expect("search").matches.len(), 2);
        handle_key(&mut model, key(KeyCode::Down), 0);
        assert_eq!(model.search.as_ref().expect("search").selected, 1);
        handle_key(&mut model, key(KeyCode::Backspace), 0);
        assert_eq!(
            model.search.as_ref().expect("search").query,
            "needl",
            "backspace edits the query at the caret"
        );
        handle_paste(&mut model, "e", 0);
        assert_eq!(model.search.as_ref().expect("search").query, "needle");
        handle_key(&mut model, key(KeyCode::Enter), 0);
        assert!(
            model.search.is_some(),
            "Enter advances and keeps search open"
        );
        assert_eq!(model.search.as_ref().expect("search").selected, 1);
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        handle_key(&mut model, shift_enter, 0);
        assert_eq!(model.search.as_ref().expect("search").selected, 0);
        let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_g, 0);
        assert_eq!(
            model.search.as_ref().expect("search").selected,
            1,
            "Ctrl+G selects the next match"
        );
        handle_key(&mut model, key(KeyCode::Esc), 0);
        assert!(model.search.is_none(), "Esc closes search");
        assert_eq!(
            model.last_search,
            Some(("needle".to_owned(), 1)),
            "the closed search remembers its query and position"
        );
        let f3 = KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE);
        assert_eq!(handle_key(&mut model, f3, 0), KeyAction::None);
        assert!(model.search.is_some(), "F3 reopens the last search");
        assert_eq!(
            model.search.as_ref().expect("search").selected,
            0,
            "F3 continues to the next match after closing (wrapping)"
        );
        let shift_f3 = KeyEvent::new(KeyCode::F(3), KeyModifiers::SHIFT);
        handle_key(&mut model, shift_f3, 0);
        assert_eq!(model.search.as_ref().expect("search").selected, 1);
    }
    #[test]
    fn external_editor_and_copy_assistant_actions() {
        let mut model = Model::new("s", "/work");
        model.input = "draft text".to_owned();
        model.caret = model.input.len();
        let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_g, 0),
            KeyAction::EditExternal("draft text".to_owned())
        );
        let ctrl_x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_x, 0), KeyAction::None);
        model
            .blocks
            .push(crate::model::Block::Assistant("first answer".to_owned()));
        model
            .blocks
            .push(crate::model::Block::Assistant("last answer".to_owned()));
        assert_eq!(
            handle_key(&mut model, ctrl_x, 0),
            KeyAction::CopyText("last answer".to_owned())
        );
    }
    #[test]
    fn question_other_editor_supports_caret_movement_delete_undo_and_paste() {
        let mut model = Model::new("s", "/work");
        let dialog = crate::model::QuestionDialog {
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Q".to_owned(),
                detail: None,
                options: vec![crate::model::QuestionOptionView {
                    label: "A".to_owned(),
                    description: None,
                }],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
            page: 0,
            cursor: 1,
            selected: vec![vec![false]],
            other: vec!["alpha beta".to_owned()],
            other_edit: vec![crate::model::QuestionOtherEdit {
                caret: Some(5),
                ..crate::model::QuestionOtherEdit::default()
            }],
            editing_other: true,
            review_selected: 0,
            agent: "s".to_owned(),
            call_id: None,
        };
        model.question = Some(dialog);
        // Ctrl+W deletes the word before the caret.
        assert_eq!(handle_key(&mut model, ctrl('w'), 0), KeyAction::None);
        assert_eq!(model.question.as_ref().expect("q").other[0], " beta");
        // Typing a word coalesces into one undo snapshot.
        for ch in "one".chars() {
            handle_key(&mut model, key(KeyCode::Char(ch)), 0);
        }
        assert_eq!(model.question.as_ref().expect("q").other[0], "one beta");
        handle_key(&mut model, ctrl('z'), 0);
        assert_eq!(model.question.as_ref().expect("q").other[0], " beta");
        let redo = KeyEvent::new(
            KeyCode::Char('z'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        handle_key(&mut model, redo, 0);
        assert_eq!(model.question.as_ref().expect("q").other[0], "one beta");
        // Home/End and Left/Right move by grapheme boundaries.
        handle_key(&mut model, key(KeyCode::Home), 0);
        assert_eq!(
            model.question.as_ref().expect("q").other_edit[0]
                .caret_in(&model.question.as_ref().expect("q").other[0]),
            0
        );
        handle_key(&mut model, key(KeyCode::End), 0);
        handle_key(&mut model, key(KeyCode::Left), 0);
        handle_key(&mut model, key(KeyCode::Char('!')), 0);
        assert_eq!(model.question.as_ref().expect("q").other[0], "one bet!a");
        // Paste inserts at the caret instead of appending at the end.
        handle_key(&mut model, key(KeyCode::Home), 0);
        handle_key(&mut model, key(KeyCode::Right), 0);
        handle_paste(&mut model, "XY", 0);
        assert_eq!(model.question.as_ref().expect("q").other[0], "oXYne bet!a");
        // Delete removes the character after the caret.
        handle_key(&mut model, key(KeyCode::Delete), 0);
        assert_eq!(model.question.as_ref().expect("q").other[0], "oXYe bet!a");
        // Esc leaves the field without cancelling the dialog.
        handle_key(&mut model, key(KeyCode::Esc), 0);
        assert!(!model.question.as_ref().expect("q").editing_other);
        assert!(model.question.is_some());
        assert_eq!(model.question.as_ref().expect("q").other[0], "oXYe bet!a");
    }

    #[test]
    fn viewport_paging_ctrl_home_end_and_optional_scroll_bindings() {
        let mut model = Model::new("s", "/w");
        model.max_scroll = 100;
        model.scroll = 100;
        model.follow = true;
        model.frame.timeline = crate::model::CellRect {
            x: 0,
            y: 0,
            width: 40,
            height: 13,
        };
        handle_key(&mut model, key(KeyCode::PageUp), 0);
        assert_eq!(
            model.scroll, 91,
            "one page is viewport height minus 4 overlap"
        );
        assert!(!model.follow);
        handle_key(&mut model, key(KeyCode::PageDown), 0);
        assert_eq!(model.scroll, 100);
        assert!(model.follow);
        handle_key(&mut model, key(KeyCode::PageUp), 0);
        let ctrl_home = KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_home, 0), KeyAction::None);
        assert_eq!(model.scroll, 0);
        assert!(!model.follow, "Ctrl+Home pauses auto-follow");
        let ctrl_end = KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_end, 0), KeyAction::None);
        assert_eq!(model.scroll, 100);
        assert!(model.follow);

        // The optional half-page/line/top/bottom actions are bindable.
        let bind = [
            ("scroll-half-page-up", KeyCode::Char('1')),
            ("scroll-half-page-down", KeyCode::Char('2')),
            ("scroll-line-up", KeyCode::Char('3')),
            ("scroll-line-down", KeyCode::Char('4')),
            ("scroll-top", KeyCode::Char('5')),
            ("scroll-bottom", KeyCode::Char('6')),
        ];
        for (action, code) in bind {
            model
                .keybindings
                .insert(action.to_owned(), KeyEvent::new(code, KeyModifiers::ALT));
        }
        let alt = |code| KeyEvent::new(code, KeyModifiers::ALT);
        model.scroll = 50;
        model.follow = false;
        handle_key(&mut model, alt(KeyCode::Char('1')), 0);
        assert_eq!(model.scroll, 44, "half a 13-row page is 6 rows");
        handle_key(&mut model, alt(KeyCode::Char('2')), 0);
        assert_eq!(model.scroll, 50);
        handle_key(&mut model, alt(KeyCode::Char('3')), 0);
        assert_eq!(model.scroll, 49);
        handle_key(&mut model, alt(KeyCode::Char('4')), 0);
        assert_eq!(model.scroll, 50);
        handle_key(&mut model, alt(KeyCode::Char('5')), 0);
        assert_eq!(model.scroll, 0);
        handle_key(&mut model, alt(KeyCode::Char('6')), 0);
        assert_eq!(model.scroll, 100);
        assert!(model.follow);
    }

    #[test]
    fn running_alt_enter_queues_follow_up_and_idle_alt_enter_submits() {
        let mut model = Model::new("s", "/work");
        model.input = "next task".to_owned();
        model.caret = model.input.len();
        let alt_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
        assert_eq!(
            handle_key(&mut model, alt_enter, 0),
            KeyAction::Submit("next task".to_owned()),
            "idle Alt+Enter equals Enter"
        );
        model.running = true;
        assert_eq!(
            handle_key(&mut model, alt_enter, 0),
            KeyAction::FollowUp("next task".to_owned()),
            "running Alt+Enter queues a follow-up"
        );
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            handle_key(&mut model, enter, 0),
            KeyAction::Submit("next task".to_owned()),
            "running Enter remains steer"
        );
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(handle_key(&mut model, shift_enter, 0), KeyAction::None);
        assert_eq!(
            model.input, "next task\n",
            "Shift+Enter still inserts a newline"
        );
        let alt_up = KeyEvent::new(KeyCode::Up, KeyModifiers::ALT);
        assert_eq!(handle_key(&mut model, alt_up, 0), KeyAction::RestoreQueue);
    }

    #[test]
    fn resume_picker_ctrl_r_edits_and_submits_rename() {
        let mut model = Model::new("s", "/work");
        let mut picker = Picker::new(
            PickerKind::Resume,
            "Resume Session",
            vec![PickerRow::new("s1", "Old title", "2m").with_cwd("/work")],
        );
        picker.set_resume_cwd("/work");
        model.open_picker(picker);
        let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
        let prompt = model.rename_prompt.as_ref().expect("rename prompt");
        assert_eq!(prompt.target, "s1");
        assert_eq!(prompt.text, "Old title");
        assert_eq!(prompt.caret, "Old title".len());
        handle_key(&mut model, key(KeyCode::Char('!')), 0);
        assert_eq!(
            model.rename_prompt.as_ref().expect("prompt").text,
            "Old title!"
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::RenameSession {
                target: "s1".to_owned(),
                title: "Old title!".to_owned()
            }
        );
        assert!(model.rename_prompt.is_none());
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_d, 0), KeyAction::None);
        assert!(model.blocks.iter().any(|block| matches!(
            block,
            crate::model::Block::Notice(notice)
                if notice.text.contains("Deleting stored sessions is not supported")
        )));
        // Esc cancels the prompt and leaves the picker open.
        assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
        assert!(model.rename_prompt.is_some());
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(model.rename_prompt.is_none());
        assert!(model.picker.is_some());
        // An all-whitespace title is refused in place (prompt closed, notice).
        model.rename_prompt = Some(crate::model::RenamePrompt {
            target: "s1".to_owned(),
            text: "   ".to_owned(),
            caret: 3,
        });
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Enter), 0),
            KeyAction::None
        );
        assert!(model.rename_prompt.is_none());
        assert!(model.blocks.iter().any(|block| matches!(
            block,
            crate::model::Block::Notice(notice)
                if notice.text.contains("cannot be empty")
        )));
    }

    #[test]
    fn resume_picker_keys_toggle_scope_sort_named_and_path() {
        let mut model = Model::new("s", "/work");
        model.open_picker(Picker::new(
            PickerKind::Resume,
            "Resume Session",
            vec![PickerRow::new("s1", "One", "2m").with_cwd("/work")],
        ));
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        handle_key(&mut model, tab, 0);
        assert!(model.picker.as_ref().expect("picker").resume_scope_all);
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_s, 0);
        assert!(model.picker.as_ref().expect("picker").resume_sort_name);
        let ctrl_n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_n, 0);
        assert!(model.picker.as_ref().expect("picker").resume_named_only);
        let ctrl_p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        handle_key(&mut model, ctrl_p, 0);
        assert!(model.picker.as_ref().expect("picker").resume_show_path);
    }

    #[test]
    fn approval_custom_keymap_chord_decides() {
        let mut model = Model::new("s", "/work");
        model.approval = Some(crate::model::ApprovalDialog {
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            command: "ls".to_owned(),
            selected: 0,
            queued: 1,
            agent: "s".to_owned(),
        });
        model.keybindings.insert(
            "approval-allow-session".to_owned(),
            KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL),
        );
        let ctrl_l = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_l, 0),
            KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
        );
        assert!(model.approval.is_none());
        assert_eq!(model.approval_opened_ms, 0);
    }

    #[test]
    fn ctrl_z_suspends_and_ctrl_minus_undoes_with_redo() {
        let mut model = Model::new("s", "/work");
        model.input = "abc".to_owned();
        model.caret = 3;
        handle_key(&mut model, key(KeyCode::Char('d')), 0);
        assert_eq!(model.input, "abcd");
        let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_minus, 0), KeyAction::None);
        assert_eq!(model.input, "abc", "Ctrl+- undoes");
        let ctrl_shift_z = KeyEvent::new(
            KeyCode::Char('z'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        assert_eq!(handle_key(&mut model, ctrl_shift_z, 0), KeyAction::None);
        assert_eq!(model.input, "abcd", "Ctrl+Shift+Z redoes");
        let ctrl_z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_z, 0),
            KeyAction::Suspend,
            "Ctrl+Z suspends the process (pi app.suspend)"
        );
    }

    #[test]
    fn subagent_panel_keeps_draft_and_interrupt_requires_running() {
        let mut model = Model::new("s", "/work");
        model.subagents.push(crate::model::SubagentRow {
            id: "child-1".to_owned(),
            label: Some("research".to_owned()),
            mode: "continuable".to_owned(),
            created_at: 1,
        });
        model.subagent_panel = true;
        handle_key(&mut model, key(KeyCode::Char('p')), 0);
        for ch in "hello".chars() {
            handle_key(&mut model, key(KeyCode::Char(ch)), 0);
        }
        assert_eq!(
            model.subagent_prompt.as_ref().expect("prompt").text,
            "hello"
        );
        handle_key(&mut model, key(KeyCode::Esc), 0);
        assert!(model.subagent_prompt.is_none());
        assert_eq!(
            model.subagent_prompt_draft,
            Some(("child-1".to_owned(), "hello".to_owned()))
        );
        handle_key(&mut model, key(KeyCode::Char('p')), 0);
        assert_eq!(
            model.subagent_prompt.as_ref().expect("resumed").text,
            "hello",
            "reopening the composer restores the kept draft"
        );
        model.subagent_prompt = None;
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Char('i')), 0),
            KeyAction::None,
            "an idle subagent cannot be interrupted"
        );
        assert!(model.blocks.iter().any(|block| matches!(
            block,
            crate::model::Block::Notice(notice) if notice.text.contains("not running")
        )));
        model.apply_subagent_start(&serde_json::json!({
            "id": "child-1",
            "parent": "s",
            "local": true,
        }));
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Char('i')), 0),
            KeyAction::SubagentInterrupt("child-1".to_owned())
        );
        // PageDown/Home move the panel selection.
        model.subagents.push(crate::model::SubagentRow {
            id: "child-2".to_owned(),
            label: None,
            mode: "one-shot".to_owned(),
            created_at: 2,
        });
        handle_key(&mut model, key(KeyCode::End), 0);
        assert_eq!(model.subagent_selected, 1);
        handle_key(&mut model, key(KeyCode::Home), 0);
        assert_eq!(model.subagent_selected, 0);
    }

    #[test]
    fn ctrl_v_requests_clipboard_image_paste() {
        let mut model = Model::new("s", "/work");
        let ctrl_v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_v, 0),
            KeyAction::PasteClipboardImage
        );
    }
    #[test]
    fn configured_keybinding_triggers_search_and_external_editor() {
        let mut model = Model::new("s", "/work");
        model.input = "draft".to_owned();
        model.caret = 5;
        model.keybindings.insert(
            "search".to_owned(),
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        );
        model.keybindings.insert(
            "external-editor".to_owned(),
            KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        );
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(handle_key(&mut model, ctrl_s, 0), KeyAction::None);
        assert!(model.search.is_some());
        model.search = None;
        let ctrl_e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(
            handle_key(&mut model, ctrl_e, 0),
            KeyAction::EditExternal("draft".to_owned())
        );
    }
}
