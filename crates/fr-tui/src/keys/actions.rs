use super::{
    delete_at, delete_before, delete_word_backward, delete_word_forward, handle_approval_key,
    handle_file_preview_key, handle_info_panel_key, handle_job_output_key, handle_job_panel_key,
    handle_picker_key, handle_plan_preview_key, handle_question_key, handle_rename_prompt_key,
    handle_search_key, handle_secret_prompt_key, handle_settings_key, handle_subagent_panel_key,
    handle_subagent_preview_key, handle_subagent_prompt_key, handle_terminal_key,
    handle_workflow_overlay_key, history_next, history_previous, insert, insert_newline,
    is_newline_enter, jump_to_char, jump_user_prompt, kill_to_line_end, kill_to_line_start,
    move_caret, move_to_line_edge, move_vertical, next_boundary, previous_boundary, redo,
    search_step, submit, submit_follow_up, undo, word_left, word_right, yank, yank_pop,
};
use crate::model::JumpDirection;
use crate::model::Model;
use crate::model::QueueMode;
use crate::picker::PickerChoice;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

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
    /// Discard the display-only IDE selection pill without touching input.
    DismissIdePill,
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
        /// Steering (Enter) or follow-up queueing (Alt+Enter).
        mode: QueueMode,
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
    /// Open an OSC 8 hyperlink URL clicked in the terminal overlay.
    OpenUrl(String),
    /// Paste a raster image from the system clipboard (Ctrl+V).
    PasteClipboardImage,
    /// Suspend the TUI process (Ctrl+Z, the pi `app.suspend` default).
    Suspend,
    /// Delete one stored session confirmed from the resume picker.
    DeleteSession(String),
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
pub(super) fn dispatch_keymap_action(
    model: &mut Model,
    action: &str,
    now_ms: i64,
) -> Option<KeyAction> {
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
pub(super) fn input_caret_point(model: &Model) -> Option<crate::model::SelectionPoint> {
    let input = model.frame.input;
    if input.width == 0 || input.height == 0 {
        return None;
    }
    let composer = crate::input_layout::layout_composer(
        &model.input,
        model.caret,
        model.input_width,
        model.ide_pill.as_deref(),
    );
    let layout = &composer.layout;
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
    // A read-only preview opened from a picker (Ctrl+V) leaves the picker
    // underneath; the preview owns the keyboard until it closes.
    if model.picker.is_some() && model.subagent_preview.is_none() {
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
        KeyCode::Backspace if model.input.is_empty() && model.ide_pill.is_some() => {
            KeyAction::DismissIdePill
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
pub(super) const PAGE_SCROLL_OVERLAP: usize = 4;

/// Scrolls the transcript by one viewport page (with overlap).
pub(super) fn scroll_page(model: &mut Model, direction: i8) {
    let viewport = usize::from(model.frame.timeline.height);
    let step = viewport.saturating_sub(PAGE_SCROLL_OVERLAP).max(1);
    scroll_by_step(model, step, direction);
}

/// Scrolls the transcript by half a viewport page.
pub(super) fn scroll_half_page(model: &mut Model, direction: i8) {
    let step = (usize::from(model.frame.timeline.height) / 2).max(1);
    scroll_by_step(model, step, direction);
}

/// Applies a signed scroll step to the model.
pub(super) fn scroll_by_step(model: &mut Model, step: usize, direction: i8) {
    let delta = i32::try_from(step).unwrap_or(i32::MAX);
    model.scroll_by(if direction < 0 { -delta } else { delta });
}
