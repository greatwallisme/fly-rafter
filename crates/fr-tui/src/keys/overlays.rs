use super::{
    ApprovalChoice, KeyAction, handle_preview_chrome_key, next_boundary, previous_boundary,
    word_left, word_right,
};
use crate::model::Model;
use crate::model::QuestionDialog;
use crate::model::QuestionOtherEdit;
use crate::picker::PickerKind;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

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
pub(super) fn handle_picker_key(model: &mut Model, key: KeyEvent) -> KeyAction {
    if model
        .picker
        .as_ref()
        .is_some_and(|picker| picker.delete_confirm.is_some())
    {
        let Some(picker) = model.picker.as_mut() else {
            return KeyAction::None;
        };
        let confirm_mods = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::META);
        match key.code {
            KeyCode::Char('y' | 'Y') | KeyCode::Enter if confirm_mods => {
                if let Some(value) = picker.confirm_delete() {
                    return KeyAction::DeleteSession(value);
                }
            }
            KeyCode::Char('n' | 'N') if confirm_mods => picker.cancel_delete_confirm(),
            KeyCode::Esc if key.modifiers.is_empty() => picker.cancel_delete_confirm(),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                picker.cancel_delete_confirm();
            }
            _ => {}
        }
        return KeyAction::None;
    }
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
            let kind = picker.kind;
            match picker.selected_row() {
                Some(row) if kind != PickerKind::Tree || row.tree.is_some() || !row.disabled => {
                    KeyAction::CopyPicker(row.value.clone())
                }
                _ => KeyAction::None,
            }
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
                && matches!(picker.kind, PickerKind::Resume | PickerKind::Tree) =>
        {
            let kind = picker.kind;
            if let Some(row) = picker.selected_row()
                && (kind != PickerKind::Tree || row.tree.is_some() || !row.disabled)
            {
                let text = row.rename_seed();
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
            if picker.begin_delete_confirm().is_none() {
                model.notice(
                    "No stored session is selected to delete.",
                    crate::model::Level::Info,
                );
            }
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
        KeyCode::Char('o' | 'O')
            if key.modifiers.contains(KeyModifiers::CONTROL) && picker.kind == PickerKind::Tree =>
        {
            if key.modifiers.contains(KeyModifiers::SHIFT) || key.code == KeyCode::Char('O') {
                picker.cycle_tree_filter_backward();
            } else {
                picker.cycle_tree_filter_forward();
            }
            KeyAction::None
        }
        KeyCode::Left
            if key.modifiers.contains(KeyModifiers::CONTROL) && picker.kind == PickerKind::Tree =>
        {
            picker.collapse_tree_selected();
            KeyAction::None
        }
        KeyCode::Right
            if key.modifiers.contains(KeyModifiers::CONTROL) && picker.kind == PickerKind::Tree =>
        {
            picker.expand_tree_selected();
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
pub(super) fn apply_setting_action(
    model: &mut Model,
    key: &str,
    value: &serde_json::Value,
) -> KeyAction {
    model
        .apply_setting(key, value)
        .map_or(KeyAction::None, |applied| KeyAction::SettingChanged {
            key: key.to_owned(),
            value: applied,
        })
}

/// Routes one key inside the resume picker's inline rename prompt.
pub(super) fn handle_rename_prompt_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
pub(super) fn handle_settings_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
pub(super) fn handle_search_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
pub(super) fn search_step(model: &mut Model, direction: i8) {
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
pub(super) fn handle_plan_preview_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
        KeyCode::Home => {
            if let Some(preview) = model.plan_preview.as_mut() {
                preview.scroll = 0;
            }
        }
        KeyCode::End => {
            if let Some(preview) = model.plan_preview.as_mut() {
                preview.scroll = usize::MAX;
            }
        }
        _ => {}
    }
    KeyAction::None
}

/// Routes one key inside the approval modal (keyboard-exclusive).
pub(super) fn handle_approval_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
pub(super) fn handle_question_key(model: &mut Model, key: KeyEvent) -> KeyAction {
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
pub(super) fn ensure_question_other_edit(dialog: &mut QuestionDialog, page: usize) {
    while dialog.other_edit.len() <= page {
        dialog.other_edit.push(QuestionOtherEdit::default());
    }
}

/// Clears the Other answer and its editor history.
pub(super) fn clear_question_other(dialog: &mut QuestionDialog, page: usize) {
    if let Some(other) = dialog.other.get_mut(page) {
        other.clear();
    }
    if let Some(edit) = dialog.other_edit.get_mut(page) {
        *edit = QuestionOtherEdit::default();
    }
}

/// Inserts `text` at the Other field's caret (undoable).
pub(super) fn question_other_insert(dialog: &mut QuestionDialog, page: usize, text: &str) {
    question_other_insert_with(dialog, page, text, true);
}

/// Inserts `text` at the Other field's caret; `record_undo` lets a typed
/// word coalesce into one snapshot instead of one per character.
pub(super) fn question_other_insert_with(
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
pub(super) fn question_other_delete(
    dialog: &mut QuestionDialog,
    page: usize,
    start: usize,
    end: usize,
) {
    if start >= end || dialog.other.get(page).is_none() {
        return;
    }
    ensure_question_other_edit(dialog, page);
    dialog.other_edit[page].push_undo(&dialog.other[page], start);
    dialog.other[page].replace_range(start..end, "");
    dialog.other_edit[page].set_caret(&dialog.other[page], start);
}

/// The start of the logical line containing `caret`.
pub(super) fn other_line_start(text: &str, caret: usize) -> usize {
    text[..caret].rfind('\n').map_or(0, |index| index + 1)
}

/// The end of the logical line containing `caret`.
pub(super) fn other_line_end(text: &str, caret: usize) -> usize {
    text[caret..]
        .find('\n')
        .map_or(text.len(), |offset| caret + offset)
}

/// Routes one key to the question Other editor (readline-style editing,
/// word deletion, line kills, undo/redo, and grapheme movement).
pub(super) fn handle_question_other_key(dialog: &mut QuestionDialog, page: usize, key: KeyEvent) {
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
pub(super) fn plan_review_rejects(dialog: &QuestionDialog, page: usize, row: usize) -> bool {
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
pub(super) fn activate_row(model: &mut Model, row: usize) -> KeyAction {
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
pub(super) enum QuestionOutcome {
    /// The batch the answerer endpoint returns.
    Answer(serde_json::Value),
    /// The plan-review rejection (mapped to `{cancelled:true}`).
    Cancel,
}

impl QuestionOutcome {
    /// Maps the outcome onto the loop action.
    pub(super) fn into_action(self) -> KeyAction {
        match self {
            Self::Answer(batch) => KeyAction::AnswerQuestion(batch),
            Self::Cancel => KeyAction::CancelQuestion,
        }
    }
}

/// Advances to the next question, or the review page, or submits a single
/// question immediately (the dsh single-question submit-on-select rule).
pub(super) fn advance_after_other(model: &mut Model) -> Option<QuestionOutcome> {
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
