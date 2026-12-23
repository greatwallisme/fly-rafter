use super::{KeyAction, question_other_insert, secret_insert, subagent_prompt_insert};
use crate::input_layout;
use crate::model::EditAction;
use crate::model::InputSnapshot;
use crate::model::JumpDirection;
use crate::model::Model;
use crate::paste;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use unicode_segmentation::UnicodeSegmentation;

/// Normalizes pasted text (line endings, tabs, control bytes).
pub(super) fn normalize_paste(text: &str) -> String {
    paste::normalize(text)
}

/// Inserts a paste into the active preview search query while it is editing.
fn insert_preview_search(model: &mut Model, text: &str) {
    let Some(search) = model.preview_search.as_mut() else {
        return;
    };
    if !search.editing {
        return;
    }
    let mut caret = search.caret.min(search.query.len());
    while caret > 0 && !search.query.is_char_boundary(caret) {
        caret -= 1;
    }
    let insert = text.replace('\n', " ");
    search.query.insert_str(caret, &insert);
    search.caret = caret + insert.len();
    search.selected = 0;
}

/// Routes one plain-text paste chunk to the focused text input (or the
/// attached terminal). Returns an action for the loop when the paste is not
/// a pure local edit.
pub fn handle_paste(model: &mut Model, text: &str, now_ms: i64) -> KeyAction {
    let text = normalize_paste(text);
    // Read-only / modal overlays never leak a paste into the hidden editor.
    if model.plan_preview.is_some() {
        insert_preview_search(model, &text);
        return KeyAction::None;
    }
    if model.help || model.settings.is_some() || model.rename_prompt.is_some() {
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
            if view.bracketed_paste() {
                return KeyAction::TerminalSend(format!("\u{1b}[200~{text}\u{1b}[201~"));
            }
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
    if model.picker.is_some() && model.subagent_preview.is_none() {
        let Some(picker) = model.picker.as_mut() else {
            return KeyAction::None;
        };
        if picker.delete_confirm.is_none() {
            picker.insert_filter(&text.replace('\n', " "));
        }
        return KeyAction::None;
    }
    if model.info_panel.is_some() || model.file_preview.is_some() {
        insert_preview_search(model, &text);
        return KeyAction::None;
    }
    if model.subagent_prompt.is_some() {
        subagent_prompt_insert(model, &text);
        return KeyAction::None;
    }
    if model.subagent_preview.is_some() || model.job_output.is_some() {
        insert_preview_search(model, &text);
        return KeyAction::None;
    }
    if model.subagent_panel || model.job_panel || model.workflow_overlay.is_some() {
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
pub(super) fn is_newline_enter(key: KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
}

/// Inserts a newline (a trailing backslash is consumed with it).
pub(super) fn insert_newline(model: &mut Model, eat_backslash: bool, now_ms: i64) {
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
pub(super) fn submit(model: &Model) -> KeyAction {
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
pub(super) fn submit_follow_up(model: &Model) -> KeyAction {
    match submit(model) {
        KeyAction::Submit(text) => KeyAction::FollowUp(text),
        other => other,
    }
}

/// Clears the sticky column and last-action state after a non-vertical move.
pub(super) const fn reset_edit_state(model: &mut Model) {
    model.preferred_visual_col = None;
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
}

/// Moves the caret and drops the vertical-navigation state.
pub(super) fn move_caret(model: &mut Model, caret: usize) {
    model.caret = caret.min(model.input.len());
    reset_edit_state(model);
}

/// Pushes one undo snapshot (bounded stack, clears the redo stack).
pub(super) fn push_undo(model: &mut Model) {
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
pub(super) fn undo(model: &mut Model) {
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
pub(super) fn redo(model: &mut Model) {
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
pub(super) fn move_to_line_edge(model: &mut Model, end: bool) {
    let composer = input_layout::layout_composer(
        &model.input,
        model.caret,
        model.input_width,
        model.ide_pill.as_deref(),
    );
    let layout = &composer.layout;
    let row_index = usize::from(layout.caret_row);
    let Some(row) = layout.rows.get(row_index).copied() else {
        return;
    };
    let map = |combined: usize| {
        combined
            .saturating_sub(composer.prefix_len)
            .min(model.input.len())
    };
    let caret = if end {
        let continuation = layout
            .rows
            .get(row_index + 1)
            .filter(|next| row.end == next.start);
        let combined_end = match continuation {
            Some(next)
                if composer
                    .prefix_len
                    .saturating_add(model.caret.min(model.input.len()))
                    == row.end =>
            {
                next.end
            }
            _ => row.end,
        };
        map(combined_end)
    } else {
        map(row.start)
    };
    move_caret(model, caret);
}

/// Moves the caret one visual row up or down, keeping a sticky column.
pub(super) fn move_vertical(model: &mut Model, delta: i8) -> bool {
    let composer = input_layout::layout_composer(
        &model.input,
        model.caret,
        model.input_width,
        model.ide_pill.as_deref(),
    );
    let layout = &composer.layout;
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
    model.caret = input_layout::composer_caret_for_row(
        &composer,
        row,
        usize::from(target_col),
        model.input.len(),
    );
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
    true
}

/// Jumps to the next/previous occurrence of `target`, skipping the caret cell.
pub(super) fn jump_to_char(model: &mut Model, target: char, direction: JumpDirection) {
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
pub(super) fn insert(model: &mut Model, ch: char, now_ms: i64) {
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
pub(super) fn delete_before(model: &mut Model, now_ms: i64) {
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
pub(super) fn delete_at(model: &mut Model, now_ms: i64) {
    let next = next_boundary(&model.input, model.caret);
    if next > model.caret {
        push_undo(model);
        model.input.replace_range(model.caret..next, "");
        reset_edit_state(model);
        model.edit_invalidated_completion(now_ms);
    }
}

/// Kills `start..end`, recording it on the kill ring.
pub(super) fn kill_range(model: &mut Model, start: usize, end: usize, prepend: bool, now_ms: i64) {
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
pub(super) fn push_kill(model: &mut Model, text: &str, prepend: bool) {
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

/// Ctrl+U: kills from the careted logical line's start to the caret. When
/// the caret is already at a line start, kills the preceding line (including
/// its newline) so repeated presses clear a multi-line draft line by line.
pub(super) fn kill_to_line_start(model: &mut Model, now_ms: i64) {
    let line_start = model.input[..model.caret]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let start = if line_start == model.caret && model.caret > 0 {
        // `line_start == caret` means the byte before the caret is the
        // newline that ended the previous line.
        model.input[..model.caret - 1]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    } else {
        line_start
    };
    kill_range(model, start, model.caret, true, now_ms);
}

/// Ctrl+K: kills from the caret to the end of the logical line.
pub(super) fn kill_to_line_end(model: &mut Model, now_ms: i64) {
    let end = model.input[model.caret..]
        .find('\n')
        .map_or(model.input.len(), |offset| model.caret + offset);
    kill_range(model, model.caret, end, false, now_ms);
}

/// Ctrl+W / Alt+Backspace: kills the word before the caret.
pub(super) fn delete_word_backward(model: &mut Model, now_ms: i64) {
    let start = word_left(&model.input, model.caret);
    kill_range(model, start, model.caret, true, now_ms);
}

/// Alt+D / Alt+Delete: kills the word after the caret.
pub(super) fn delete_word_forward(model: &mut Model, now_ms: i64) {
    let end = word_right(&model.input, model.caret);
    kill_range(model, model.caret, end, false, now_ms);
}

/// Ctrl+Y: inserts the most recent kill at the caret.
pub(super) fn yank(model: &mut Model, now_ms: i64) {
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
pub(super) fn yank_pop(model: &mut Model, now_ms: i64) {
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
pub(super) fn previous_boundary(text: &str, caret: usize) -> usize {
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
pub(super) fn next_boundary(text: &str, caret: usize) -> usize {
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
pub(super) fn is_word_grapheme(grapheme: &str) -> bool {
    paste::is_marker(grapheme)
        || grapheme
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

/// Moves left to the start of the previous word.
pub(super) fn word_left(text: &str, caret: usize) -> usize {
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
pub(super) fn word_right(text: &str, caret: usize) -> usize {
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
pub(super) fn history_previous(model: &mut Model) {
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
pub(super) fn history_next(model: &mut Model) {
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
pub fn restore_history_draft(model: &mut Model) {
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
pub(super) fn jump_user_prompt(model: &mut Model, direction: i8) {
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
