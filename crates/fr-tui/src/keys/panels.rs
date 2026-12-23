use super::{KeyAction, is_newline_enter, next_boundary, previous_boundary, word_left};
use crate::model::Model;
use crate::model::QueueMode;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

/// The clipboard payload for the active read-only preview.
pub(super) fn preview_copy_text(model: &Model) -> Option<String> {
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
pub(super) fn reveal_preview_match(model: &mut Model) {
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
        preview.follow_tail = false;
        preview.scroll = top;
    } else if let Some(panel) = model.info_panel.as_mut() {
        panel.scroll = scroll;
    }
}

/// Moves the active preview search selection by `direction` matches.
pub(super) fn preview_match_step(model: &mut Model, direction: i32) {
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
pub(super) fn handle_preview_chrome_key(model: &mut Model, key: KeyEvent) -> Option<KeyAction> {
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
pub(super) fn handle_file_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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

/// Routes one key inside the generic read-only management overlay.
pub(super) fn handle_info_panel_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
pub(super) fn secret_caret(model: &Model) -> usize {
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
pub(super) fn secret_insert(model: &mut Model, text: &str) {
    let caret = secret_caret(model);
    let Some(prompt) = model.secret_prompt.as_mut() else {
        return;
    };
    prompt.value.insert_str(caret, text);
    model.secret_caret = Some(caret + text.len());
}

/// Routes one key inside the masked credential prompt.
pub(super) fn handle_secret_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
pub(super) fn handle_terminal_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
    let app_cursor = view.application_cursor();
    let bytes = match key.code {
        KeyCode::Enter => Some("\r".to_owned()),
        KeyCode::Backspace => Some("\u{7f}".to_owned()),
        KeyCode::Tab => Some("\t".to_owned()),
        KeyCode::BackTab => Some("\u{1b}[Z".to_owned()),
        KeyCode::Up => Some(if app_cursor { "\u{1b}OA" } else { "\u{1b}[A" }.to_owned()),
        KeyCode::Down => Some(if app_cursor { "\u{1b}OB" } else { "\u{1b}[B" }.to_owned()),
        KeyCode::Right => Some(if app_cursor { "\u{1b}OC" } else { "\u{1b}[C" }.to_owned()),
        KeyCode::Left => Some(if app_cursor { "\u{1b}OD" } else { "\u{1b}[D" }.to_owned()),
        KeyCode::Home => Some(if app_cursor { "\u{1b}OH" } else { "\u{1b}[H" }.to_owned()),
        KeyCode::End => Some(if app_cursor { "\u{1b}OF" } else { "\u{1b}[F" }.to_owned()),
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
pub(super) fn handle_terminal_search_key(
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

/// Arms a subagent interrupt after checking the target is still running.
fn arm_subagent_interrupt(model: &mut Model, target: &str) -> KeyAction {
    if !model.subagent_is_running(target) {
        model.subagent_interrupt_confirm = None;
        model.notice(
            format!("Subagent {target} is not running; nothing to interrupt."),
            crate::model::Level::Info,
        );
        return KeyAction::None;
    }
    model.subagent_interrupt_confirm = Some(target.to_owned());
    KeyAction::None
}

/// Handles keys while a subagent interrupt confirmation is armed: `i`/`y`/
/// Enter confirms, `n`/Esc/Ctrl+C cancels, every other key is swallowed.
fn handle_subagent_interrupt_confirm_key(
    model: &mut Model,
    key: KeyEvent,
    target: &str,
) -> KeyAction {
    let plain = !key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::META);
    match key.code {
        KeyCode::Char('i' | 'I' | 'y' | 'Y') | KeyCode::Enter if plain => {
            model.subagent_interrupt_confirm = None;
            if model.subagent_is_running(target) {
                KeyAction::SubagentInterrupt(target.to_owned())
            } else {
                model.notice(
                    format!("Subagent {target} is not running; nothing to interrupt."),
                    crate::model::Level::Info,
                );
                KeyAction::None
            }
        }
        KeyCode::Char('n' | 'N') if plain => {
            model.subagent_interrupt_confirm = None;
            KeyAction::None
        }
        KeyCode::Esc => {
            model.subagent_interrupt_confirm = None;
            KeyAction::None
        }
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.subagent_interrupt_confirm = None;
            KeyAction::None
        }
        _ => KeyAction::None,
    }
}

/// Routes one key inside the Ctrl+R subagent catalog (docked, not modal:
/// Esc closes it; the rest of the panel vocabulary is local).
pub(super) fn handle_subagent_panel_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(target) = model.subagent_interrupt_confirm.clone() {
        let selected = model
            .subagents
            .get(model.subagent_selected)
            .is_some_and(|row| row.id == target);
        if selected {
            return handle_subagent_interrupt_confirm_key(model, key, &target);
        }
        // The panel list reordered under an armed confirmation: the
        // highlighted row is no longer the confirmation target, so drop
        // the stale arm and route this key against the visible row.
        model.subagent_interrupt_confirm = None;
    }
    match key.code {
        KeyCode::Esc => {
            model.subagent_panel = false;
            model.subagent_interrupt_confirm = None;
            KeyAction::None
        }
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            model.subagent_panel = false;
            model.subagent_interrupt_confirm = None;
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
            let target = row.id.clone();
            arm_subagent_interrupt(model, &target)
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
pub(super) fn open_subagent_prompt(model: &mut Model, target: &str) {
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
pub(super) fn subagent_prompt_caret(model: &Model) -> usize {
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
pub(super) fn subagent_prompt_insert(model: &mut Model, text: &str) {
    let caret = subagent_prompt_caret(model);
    let Some(prompt) = model.subagent_prompt.as_mut() else {
        return;
    };
    prompt.text.insert_str(caret, text);
    model.subagent_prompt_caret = Some(caret + text.len());
}

/// Routes one key inside the parent-to-child message composer.
pub(super) fn handle_subagent_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
        KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) => {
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
                mode: QueueMode::FollowUp,
            };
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
                mode: QueueMode::Steer,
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
pub(super) fn handle_subagent_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if let Some(target) = model.subagent_interrupt_confirm.clone() {
        return handle_subagent_interrupt_confirm_key(model, key, &target);
    }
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
                return arm_subagent_interrupt(model, &target);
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
            model.subagent_interrupt_confirm = None;
            return KeyAction::None;
        }
        KeyCode::Up => -1,
        KeyCode::Down => 1,
        KeyCode::PageUp => -10,
        KeyCode::PageDown => 10,
        KeyCode::Home => {
            preview.follow_tail = false;
            preview.scroll = 0;
            return KeyAction::None;
        }
        KeyCode::End => {
            if preview.heading == "Subagent" {
                preview.follow_tail = true;
                preview.scroll = 0;
            } else {
                preview.follow_tail = false;
                preview.scroll = usize::MAX;
            }
            return KeyAction::None;
        }
        _ => return KeyAction::None,
    };
    if delta < 0 {
        preview.follow_tail = false;
    }
    preview.scroll = if delta < 0 {
        preview
            .scroll
            .saturating_sub(usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        preview
            .scroll
            .saturating_add(usize::try_from(delta).unwrap_or(usize::MAX))
    };
    KeyAction::None
}
