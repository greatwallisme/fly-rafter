// Rust guideline compliant 2026-11-09
//! The single key router (PRD 18.2 key table).
//!
//! Modal precedence first (question, approval, masked credential prompt,
//! picker, info panel, terminal), then the global keys, then readline-style
//! editing and prompt history. The router mutates the model's local state and returns the actions that
//! need I/O (submit, command, interrupt, exit, answers, preset cycle).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::model::{Model, QuestionDialog};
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
    if model.subagent_panel {
        return handle_subagent_panel_key(model, key);
    }
    if model.job_output.is_some() {
        return handle_job_output_key(model, key);
    }
    if model.job_panel {
        return handle_job_panel_key(model, key);
    }
    if model.completion.is_some() {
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
            KeyCode::Tab => {
                // A stale menu answers an older query: applying one of its
                // rows would splice text from a query the operator already
                // left behind. Up/Down still browse, Esc still closes.
                if !model.completion_stale {
                    let _applied = model.apply_completion();
                }
                return KeyAction::None;
            }
            KeyCode::Esc => {
                model.close_completion();
                return KeyAction::None;
            }
            _ => {}
        }
    }
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if model.running {
                KeyAction::Interrupt
            } else if model.exit_armed {
                KeyAction::Exit(0)
            } else {
                KeyAction::ArmExit
            }
        }
        KeyCode::Esc => {
            if model.running {
                KeyAction::Interrupt
            } else {
                KeyAction::None
            }
        }
        KeyCode::BackTab if model.running => KeyAction::None,
        KeyCode::BackTab => KeyAction::CyclePreset,
        KeyCode::PageUp => {
            model.scroll_by(-5);
            KeyAction::None
        }
        KeyCode::PageDown => {
            model.scroll_by(5);
            KeyAction::None
        }
        KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            toggle_latest_tool(model);
            KeyAction::None
        }
        KeyCode::Char('t') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.task_panel = !model.task_panel;
            KeyAction::None
        }
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.subagent_panel = !model.subagent_panel;
            KeyAction::None
        }
        KeyCode::Char('?') if model.input.is_empty() => {
            model.help = !model.help;
            KeyAction::None
        }
        KeyCode::Enter if is_newline_enter(key) => {
            insert_newline(model, key.modifiers.contains(KeyModifiers::ALT), now_ms);
            KeyAction::None
        }
        KeyCode::Enter if model.caret == model.input.len() && model.input.ends_with('\\') => {
            insert_newline(model, true, now_ms);
            KeyAction::None
        }
        KeyCode::Enter => submit(model),
        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            insert(model, '\n', now_ms);
            KeyAction::None
        }
        KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.caret = 0;
            KeyAction::None
        }
        KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.caret = model.input.len();
            KeyAction::None
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let line_start = model.input[..model.caret]
                .rfind('\n')
                .map_or(0, |index| index + 1);
            model.input.replace_range(line_start..model.caret, "");
            model.caret = line_start;
            model.edit_invalidated_completion(now_ms);
            KeyAction::None
        }
        KeyCode::Backspace => {
            delete_before(model, now_ms);
            KeyAction::None
        }
        KeyCode::Delete => {
            delete_at(model, now_ms);
            KeyAction::None
        }
        KeyCode::Left => {
            model.caret = previous_boundary(&model.input, model.caret);
            KeyAction::None
        }
        KeyCode::Right => {
            model.caret = next_boundary(&model.input, model.caret);
            KeyAction::None
        }
        KeyCode::Home => {
            model.caret = model.input[..model.caret]
                .rfind('\n')
                .map_or(0, |index| index + 1);
            KeyAction::None
        }
        KeyCode::End => {
            model.caret = model.input[model.caret..]
                .find('\n')
                .map_or(model.input.len(), |index| model.caret + index);
            KeyAction::None
        }
        KeyCode::Up if model.input[..model.caret].contains('\n') => KeyAction::None,
        KeyCode::Up => {
            history_previous(model);
            KeyAction::None
        }
        KeyCode::Down if model.input[model.caret..].contains('\n') => KeyAction::None,
        KeyCode::Down => {
            history_next(model);
            KeyAction::None
        }
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            insert(model, ch, now_ms);
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// Inserts one plain-text paste chunk.
pub fn handle_paste(model: &mut Model, text: &str, now_ms: i64) {
    if let Some(prompt) = model.secret_prompt.as_mut() {
        prompt.value.push_str(text);
        return;
    }
    if model.question.is_some()
        || model.approval.is_some()
        || model.picker.is_some()
        || model.info_panel.is_some()
        || model.terminal.is_some()
    {
        return;
    }
    model.input.insert_str(model.caret, text);
    model.caret += text.len();
    model.edit_invalidated_completion(now_ms);
}

/// Whether this Enter variant means a newline.
fn is_newline_enter(key: KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

/// Inserts a newline (a trailing backslash is consumed with it).
fn insert_newline(model: &mut Model, eat_backslash: bool, now_ms: i64) {
    if eat_backslash && model.input[..model.caret].ends_with('\\') {
        model.input.remove(model.caret - 1);
        model.caret -= 1;
    }
    insert(model, '\n', now_ms);
}

/// Submits the buffer: a slash line becomes a command, plain text a prompt.
fn submit(model: &Model) -> KeyAction {
    if model.input.trim().is_empty() {
        return KeyAction::None;
    }
    let line = model.input.clone();
    if line.starts_with('/') {
        KeyAction::Command(line)
    } else {
        KeyAction::Submit(line)
    }
}

/// Inserts one character at the caret.
fn insert(model: &mut Model, ch: char, now_ms: i64) {
    model.input.insert(model.caret, ch);
    model.caret += ch.len_utf8();
    model.edit_invalidated_completion(now_ms);
}

/// Deletes the character before the caret (a grapheme boundary is enough).
fn delete_before(model: &mut Model, now_ms: i64) {
    let previous = previous_boundary(&model.input, model.caret);
    if previous < model.caret {
        model.input.replace_range(previous..model.caret, "");
        model.caret = previous;
        model.edit_invalidated_completion(now_ms);
    }
}

/// Deletes the character at the caret.
fn delete_at(model: &mut Model, now_ms: i64) {
    let next = next_boundary(&model.input, model.caret);
    if next > model.caret {
        model.input.replace_range(model.caret..next, "");
        model.edit_invalidated_completion(now_ms);
    }
}

/// The previous char boundary.
fn previous_boundary(text: &str, caret: usize) -> usize {
    text[..caret]
        .char_indices()
        .next_back()
        .map_or(0, |(index, _)| index)
}

/// The next char boundary.
fn next_boundary(text: &str, caret: usize) -> usize {
    text[caret..]
        .char_indices()
        .nth(1)
        .map_or(text.len(), |(index, _)| caret + index)
}

/// Moves to the previous history entry, saving the draft first.
fn history_previous(model: &mut Model) {
    if model.history.is_empty() {
        return;
    }
    match model.history_cursor {
        None => {
            model.draft = model.input.clone();
            model.history_cursor = Some(model.history.len() - 1);
        }
        Some(index) if index > 0 => model.history_cursor = Some(index - 1),
        Some(_) => {}
    }
    if let Some(index) = model.history_cursor {
        model.input = model.history[index].clone();
        model.caret = model.input.len();
        model.invalidate_completion();
    }
}

/// Moves to the next history entry, restoring the draft at the tail.
fn history_next(model: &mut Model) {
    match model.history_cursor {
        None => {}
        Some(index) if index + 1 < model.history.len() => {
            model.history_cursor = Some(index + 1);
            model.input = model.history[index + 1].clone();
            model.caret = model.input.len();
            model.invalidate_completion();
        }
        Some(_) => {
            model.history_cursor = None;
            model.input = std::mem::take(&mut model.draft);
            model.caret = model.input.len();
            model.invalidate_completion();
        }
    }
}
/// Toggles the latest tool card's expansion.
fn toggle_latest_tool(model: &mut Model) {
    for block in model.blocks.iter_mut().rev() {
        let expanded = match block {
            crate::model::Block::Tool(card) => &mut card.expanded,
            crate::model::Block::Context(card) => &mut card.expanded,
            _ => continue,
        };
        *expanded = !*expanded;
        model.mark_blocks_dirty();
        return;
    }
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
        KeyCode::Char('k') => model
            .jobs
            .get(model.job_selected)
            .map_or_else(|| KeyAction::None, |row| KeyAction::JobKill(row.id.clone())),
        _ => KeyAction::None,
    }
}

/// Routes one key inside the read-only text-file preview.
fn handle_file_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    let Some(preview) = model.file_preview.as_mut() else {
        return KeyAction::None;
    };
    let delta: i32 = match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.file_preview = None;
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
    let Some(preview) = model.job_output.as_mut() else {
        return KeyAction::None;
    };
    let delta: i32 = match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.job_output = None;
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

/// Routes one key inside the generic read-only management overlay.
fn handle_info_panel_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    let Some(panel) = model.info_panel.as_mut() else {
        return KeyAction::None;
    };
    let delta: i32 = match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.info_panel = None;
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

/// Routes one key inside the masked credential prompt.
fn handle_secret_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if key.code == KeyCode::Esc {
        model.secret_prompt = None;
        return KeyAction::None;
    }
    if key.code == KeyCode::Enter {
        let Some(prompt) = model.secret_prompt.take() else {
            return KeyAction::None;
        };
        return KeyAction::SecretSubmit {
            reference: prompt.reference,
            value: prompt.value,
        };
    }
    let Some(prompt) = model.secret_prompt.as_mut() else {
        return KeyAction::None;
    };
    match key.code {
        KeyCode::Backspace => {
            prompt.value.pop();
            KeyAction::None
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            prompt.value.clear();
            KeyAction::None
        }
        KeyCode::Char(character)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            prompt.value.push(character);
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// Routes one key inside the terminal attach overlay. The terminal owns
/// printable/Ctrl bytes; `Esc` is the only detach key.
fn handle_terminal_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if key.code == KeyCode::Esc {
        model.terminal = None;
        return KeyAction::None;
    }
    let Some(view) = model.terminal.as_mut() else {
        return KeyAction::None;
    };
    match key.code {
        KeyCode::Up => {
            view.scroll = view.scroll.saturating_sub(1);
            KeyAction::None
        }
        KeyCode::Down => {
            view.scroll = view.scroll.saturating_add(1);
            KeyAction::None
        }
        KeyCode::PageUp => {
            view.scroll = view.scroll.saturating_sub(10);
            KeyAction::None
        }
        KeyCode::PageDown => {
            view.scroll = view.scroll.saturating_add(10);
            KeyAction::None
        }
        _ if !view.writable => KeyAction::None,
        KeyCode::Enter => KeyAction::TerminalSend("\r".to_owned()),
        KeyCode::Backspace => KeyAction::TerminalSend("\u{7f}".to_owned()),
        KeyCode::Tab => KeyAction::TerminalSend("\t".to_owned()),
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            KeyAction::TerminalSend("\u{3}".to_owned())
        }
        KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            KeyAction::TerminalSend("\u{4}".to_owned())
        }
        KeyCode::Char(character)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            KeyAction::TerminalSend(character.to_string())
        }
        _ => KeyAction::None,
    }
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
        KeyCode::Enter => model.subagents.get(model.subagent_selected).map_or_else(
            || KeyAction::None,
            |row| KeyAction::SubagentOpen(row.id.clone()),
        ),
        KeyCode::Char('i') => model.subagents.get(model.subagent_selected).map_or_else(
            || KeyAction::None,
            |row| KeyAction::SubagentInterrupt(row.id.clone()),
        ),
        KeyCode::Char('p') => {
            if let Some(row) = model.subagents.get(model.subagent_selected) {
                model.subagent_prompt = Some(crate::model::SubagentPrompt {
                    target: row.id.clone(),
                    text: String::new(),
                });
            }
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// Routes one key inside the parent-to-child message composer.
fn handle_subagent_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    match key.code {
        KeyCode::Esc => {
            model.subagent_prompt = None;
            KeyAction::None
        }
        KeyCode::Enter => {
            let Some(prompt) = model.subagent_prompt.take() else {
                return KeyAction::None;
            };
            if prompt.text.trim().is_empty() {
                return KeyAction::None;
            }
            KeyAction::SubagentSend {
                target: prompt.target,
                text: prompt.text,
            }
        }
        KeyCode::Backspace => {
            if let Some(prompt) = model.subagent_prompt.as_mut() {
                prompt.text.pop();
            }
            KeyAction::None
        }
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            if let Some(prompt) = model.subagent_prompt.as_mut() {
                prompt.text.push(ch);
            }
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// Routes one key inside the read-only child-session preview.
fn handle_subagent_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    let Some(preview) = model.subagent_preview.as_mut() else {
        return KeyAction::None;
    };
    let delta: i32 = match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.subagent_preview = None;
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
        KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            match picker.confirm() {
                Some(choice) if choice.kind == PickerKind::Resume => {
                    KeyAction::PickerPreview(choice)
                }
                _ => KeyAction::None,
            }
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
            picker.select_first();
            KeyAction::None
        }
        KeyCode::End => {
            picker.select_last();
            KeyAction::None
        }
        KeyCode::Backspace => {
            picker.pop_char();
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

/// Routes one key inside the read-only plan preview overlay.
fn handle_plan_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.plan_preview = None;
        }
        KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.plan_preview = None;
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
    let Some(dialog) = model.approval.as_ref() else {
        return KeyAction::None;
    };
    let selected = dialog.selected;
    let choice = match key.code {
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
        match key.code {
            KeyCode::Esc if dialog.editing_other => {
                dialog.editing_other = false;
                KeyAction::None
            }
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
                KeyAction::None
            }
            KeyCode::BackTab | KeyCode::Left => {
                dialog.prev_page();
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
            KeyCode::Char(ch @ '1'..='9') if !dialog.editing_other => {
                let row = usize::from(u8::try_from(ch).unwrap_or(b'1') - b'1');
                dialog.cursor = row.min(option_count);
                activate_row(model, row)
            }
            KeyCode::Char(' ') if !dialog.editing_other => {
                if dialog.cursor < option_count && dialog.questions[page].multi_select {
                    let selected = &mut dialog.selected[page];
                    selected[dialog.cursor] = !selected[dialog.cursor];
                }
                KeyAction::None
            }
            KeyCode::Enter if dialog.editing_other => {
                dialog.editing_other = false;
                advance_after_other(model).map_or(KeyAction::None, QuestionOutcome::into_action)
            }
            KeyCode::Char(ch) if dialog.editing_other => {
                dialog.other[page].push(ch);
                KeyAction::None
            }
            KeyCode::Backspace if dialog.editing_other => {
                dialog.other[page].pop();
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
                        dialog.other[page].clear();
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
    dialog.other[page].clear();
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
    use super::{ApprovalChoice, KeyAction, handle_key};
    use crate::model::{ApprovalDialog, Model};
    use crate::picker::{Picker, PickerChoice, PickerKind, PickerRow};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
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
            },
            crate::model::JobRow {
                id: "bash-2".to_owned(),
                kind: "bash".to_owned(),
                label: "test".to_owned(),
                status: "completed".to_owned(),
                progress: None,
                detail: Some("exit 0".to_owned()),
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
            KeyAction::JobKill("bash-2".to_owned())
        );
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Esc), 0),
            KeyAction::None
        );
        assert!(!model.job_panel);
        model.job_output = Some(crate::model::JobOutputPreview {
            id: "bash-2".to_owned(),
            title: "test".to_owned(),
            lines: (0..30).map(|index| format!("line {index}")).collect(),
            scroll: 0,
        });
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
}
