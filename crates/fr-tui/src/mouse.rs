// Rust guideline compliant 2026-12-14
//! Pointer routing for the TUI.
//!
//! Wheel events are hit-tested against the topmost open overlay (or the
//! transcript when no overlay is under the pointer); clicks place the editor
//! caret or activate the overlay row under the pointer by synthesizing the
//! same Enter key the keyboard router already owns.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::input_layout;
use crate::model::{EditAction, FrameGeometry, Model, QuestionHit, Selection, SelectionPoint};

/// The result of routing one pointer event.
#[derive(Debug, Clone, PartialEq)]
pub enum MouseOutcome {
    /// A synthetic key the loop feeds through the normal key router.
    Key(KeyEvent),
    /// An action the loop executes directly (terminal mouse forwarding).
    Action(crate::keys::KeyAction),
    /// Nothing to do.
    None,
}

/// Routes one crossterm mouse event. Returns a synthetic key when a click
/// activates a row (the event loop feeds it through the normal key router).
pub fn handle_mouse(model: &mut Model, mouse: MouseEvent) -> Option<KeyEvent> {
    match handle_mouse_outcome(model, mouse) {
        MouseOutcome::Key(key) => Some(key),
        _ => None,
    }
}

/// Routes one pointer event, including terminal attach mouse forwarding.
#[expect(
    clippy::too_many_lines,
    reason = "pointer routing covers terminal forwarding, wheel, clicks, scrollbar drag, selection drag and hover"
)]
pub fn handle_mouse_outcome(model: &mut Model, mouse: MouseEvent) -> MouseOutcome {
    if model.terminal.is_some() {
        return handle_terminal_mouse(model, mouse);
    }
    match mouse.kind {
        MouseEventKind::ScrollUp => {
            scroll_at(model, -1, mouse.column, mouse.row);
            MouseOutcome::None
        }
        MouseEventKind::ScrollDown => {
            scroll_at(model, 1, mouse.column, mouse.row);
            MouseOutcome::None
        }
        MouseEventKind::Down(MouseButton::Left) => {
            let selectable = model.selection_allowed()
                && (model.frame.timeline.contains(mouse.column, mouse.row)
                    || model.frame.input.contains(mouse.column, mouse.row));
            model.selection = None;
            model.pending_block_click = None;
            model.selection_armed = selectable.then_some(SelectionPoint {
                column: mouse.column,
                row: mouse.row,
            });
            click_at(model, mouse.column, mouse.row).map_or(MouseOutcome::None, MouseOutcome::Key)
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            model.pending_block_click = None;
            if model.scrollbar_drag && model.max_scroll > 0 {
                let rect = model.frame.timeline_scrollbar;
                if rect.height > 0 {
                    scrollbar_to_row(model, mouse.row.saturating_sub(rect.y), rect.height);
                }
            } else if model.selection_allowed() {
                let point = SelectionPoint {
                    column: mouse.column,
                    row: mouse.row,
                };
                if model.selection.is_none()
                    && let Some(anchor) = model.selection_armed.take()
                {
                    model.selection = Some(Selection {
                        anchor,
                        focus: point,
                        dragging: true,
                    });
                }
                if let Some(selection) = model.selection.as_mut() {
                    selection.focus = point;
                    selection.dragging = true;
                }
                let timeline = model.frame.timeline;
                if timeline.contains(mouse.column, mouse.row) && timeline.height > 1 {
                    if mouse.row <= timeline.y {
                        model.scroll_by(-1);
                    } else if mouse.row >= timeline.y.saturating_add(timeline.height - 1) {
                        model.scroll_by(1);
                    }
                }
            }
            MouseOutcome::None
        }
        MouseEventKind::Up(MouseButton::Left) => {
            model.scrollbar_drag = false;
            let pending_click = model.pending_block_click.take();
            if let Some(mut selection) = model.selection
                && selection.dragging
            {
                selection.dragging = false;
                model.selection = Some(selection);
                model.selection_armed = None;
                if let Some(text) = model.selected_text() {
                    return MouseOutcome::Action(crate::keys::KeyAction::CopySelection(text));
                }
            }
            let clicked_same_cell = model
                .selection_armed
                .is_some_and(|anchor| anchor.column == mouse.column && anchor.row == mouse.row);
            model.selection_armed = None;
            if clicked_same_cell
                && model.selection.is_none()
                && let Some(block_index) = pending_click
            {
                model.toggle_timeline_block(block_index);
            }
            MouseOutcome::None
        }
        MouseEventKind::Moved => {
            if model.approval.is_some() {
                model.approval_hover = model
                    .approval_hits
                    .iter()
                    .find(|&&(hit_row, _)| hit_row == mouse.row)
                    .map(|&(_, index)| index);
            }
            if model.question.is_some() {
                model.question_hover = if model.frame.question.contains(mouse.column, mouse.row) {
                    model
                        .question_hits
                        .iter()
                        .find(|entry| entry.row == mouse.row)
                        .map(|entry| entry.hit)
                } else {
                    None
                };
            }
            if model.picker.is_some() {
                model.picker_hover = picker_row_at(model, mouse.column, mouse.row);
            }
            if model.completion.is_some()
                && let Some(index) = model
                    .completion_hits
                    .iter()
                    .find(|&&(hit_row, _)| hit_row == mouse.row)
                    .map(|&(_, index)| index)
                && let Some(menu) = model.completion.as_mut()
                && index < menu.items.len()
            {
                menu.selected = index;
            }
            MouseOutcome::None
        }
        _ => MouseOutcome::None,
    }
}

/// Routes one mouse event while the terminal attach overlay is open.
fn handle_terminal_mouse(model: &mut Model, mouse: MouseEvent) -> MouseOutcome {
    let body = model.frame.terminal_body;
    let scrollbar = model.frame.terminal_scrollbar;
    let Some(view) = model.terminal.as_ref() else {
        return MouseOutcome::None;
    };
    let writable = view.writable && !view.closed;
    let alt_screen = view.alt_screen();
    let mouse_mode = view.mouse_reporting();
    let mouse_drag = view.mouse_drag();
    let mouse_motion = view.mouse_motion();
    let app_cursor = view.application_cursor();
    let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left)
            if scrollbar.height > 0 && scrollbar.contains(mouse.column, mouse.row) =>
        {
            model.scrollbar_drag = true;
            terminal_scrollbar_to_row(model, mouse.row);
            return MouseOutcome::None;
        }
        MouseEventKind::Drag(MouseButton::Left) if model.scrollbar_drag => {
            terminal_scrollbar_to_row(model, mouse.row);
            return MouseOutcome::None;
        }
        MouseEventKind::Up(MouseButton::Left) if model.scrollbar_drag => {
            model.scrollbar_drag = false;
            return MouseOutcome::None;
        }
        _ => {}
    }
    let requested = match mouse.kind {
        MouseEventKind::Moved => mouse_motion,
        MouseEventKind::Drag(_) => mouse_drag,
        _ => true,
    };
    if writable && mouse_mode && !shift && requested {
        return MouseOutcome::Action(crate::keys::KeyAction::TerminalSend(
            terminal_mouse_sequence(mouse),
        ));
    }
    match mouse.kind {
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
            let up = mouse.kind == MouseEventKind::ScrollUp;
            if alt_screen {
                if writable {
                    let sequence = match (app_cursor, up) {
                        (true, true) => "\u{1b}OA",
                        (true, false) => "\u{1b}OB",
                        (false, true) => "\u{1b}[A",
                        (false, false) => "\u{1b}[B",
                    };
                    return MouseOutcome::Action(crate::keys::KeyAction::TerminalSend(
                        sequence.to_owned(),
                    ));
                }
                return MouseOutcome::None;
            }
            if let Some(view) = model.terminal.as_mut() {
                view.scroll_by(if up { 1 } else { -1 });
            }
            MouseOutcome::None
        }
        MouseEventKind::Down(MouseButton::Left) if body.contains(mouse.column, mouse.row) => {
            if let Some((line, column)) = terminal_point(model, mouse.column, mouse.row)
                && let Some(view) = model.terminal.as_mut()
            {
                view.start_selection(line, column);
            }
            MouseOutcome::None
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            if let Some((line, column)) = terminal_point(model, mouse.column, mouse.row)
                && let Some(view) = model.terminal.as_mut()
            {
                view.update_selection(line, column);
            }
            MouseOutcome::None
        }
        MouseEventKind::Up(MouseButton::Left) => {
            if let Some(view) = model.terminal.as_mut()
                && let Some(url) = view.finish_selection_with_link()
            {
                return MouseOutcome::Action(crate::keys::KeyAction::OpenUrl(url));
            }
            MouseOutcome::None
        }
        _ => MouseOutcome::None,
    }
}

/// Maps one pointer coordinate to terminal content `(line, display column)`.
fn terminal_point(model: &Model, column: u16, row: u16) -> Option<(usize, usize)> {
    let view = model.terminal.as_ref()?;
    let body = model.frame.terminal_body;
    if body.width == 0 || body.height == 0 {
        return None;
    }
    let col = usize::from(
        column
            .saturating_sub(body.x)
            .min(body.width.saturating_sub(1)),
    );
    let row_in = usize::from(
        row.saturating_sub(body.y)
            .min(body.height.saturating_sub(1)),
    );
    let top = view.scroll_top(usize::from(body.height));
    Some((top + row_in, col))
}

/// Maps one scrollbar row onto the terminal scroll offset.
fn terminal_scrollbar_to_row(model: &mut Model, row: u16) {
    let body = model.frame.terminal_body;
    if body.height < 2 {
        return;
    }
    let Some(view) = model.terminal.as_ref() else {
        return;
    };
    let cursor_line = view.cursor().map_or(0, |(line, _)| line.saturating_add(1));
    let total = view.line_count().max(cursor_line);
    let max_scroll = total.saturating_sub(usize::from(body.height));
    if max_scroll == 0 {
        if let Some(view) = model.terminal.as_mut() {
            view.scroll_to(0);
        }
        return;
    }
    let pos = usize::from(row.saturating_sub(body.y).min(body.height - 1));
    let travel = usize::from(body.height - 1).max(1);
    let top = pos.saturating_mul(max_scroll) / travel;
    let back = max_scroll.saturating_sub(top);
    if let Some(view) = model.terminal.as_mut() {
        view.scroll_to(u16::try_from(back).unwrap_or(u16::MAX));
    }
}

/// Encodes one crossterm mouse event as an SGR 1006 terminal mouse report.
fn terminal_mouse_sequence(mouse: MouseEvent) -> String {
    use crossterm::event::MouseEventKind as Kind;
    let (button, release) = match mouse.kind {
        Kind::Down(MouseButton::Left) => (0, false),
        Kind::Up(MouseButton::Left) => (0, true),
        Kind::Down(MouseButton::Middle) => (1, false),
        Kind::Up(MouseButton::Middle) => (1, true),
        Kind::Down(MouseButton::Right) => (2, false),
        Kind::Up(MouseButton::Right) => (2, true),
        Kind::Drag(MouseButton::Left) => (32, false),
        Kind::Drag(MouseButton::Middle) => (33, false),
        Kind::Drag(MouseButton::Right) => (34, false),
        Kind::Moved => (35, false),
        Kind::ScrollUp => (64, false),
        Kind::ScrollDown => (65, false),
        Kind::ScrollLeft => (66, false),
        Kind::ScrollRight => (67, false),
    };
    let mut code = button;
    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
        code += 4;
    }
    if mouse.modifiers.contains(KeyModifiers::ALT) {
        code += 8;
    }
    if mouse.modifiers.contains(KeyModifiers::CONTROL) {
        code += 16;
    }
    let column = mouse.column.saturating_add(1);
    let row = mouse.row.saturating_add(1);
    let suffix = if release { 'm' } else { 'M' };
    format!("\u{1b}[<{code};{column};{row}{suffix}")
}

const fn press_enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
}

fn adjust_u16(value: u16, delta: i32) -> u16 {
    let next = i32::from(value).saturating_add(delta).max(0);
    u16::try_from(next).unwrap_or(u16::MAX)
}

/// Applies one wheel delta to the child preview, leaving tail-follow on
/// wheel-up so the earlier rows become visible.
fn scroll_subagent_preview(preview: &mut crate::model::SubagentPreview, delta: i32) {
    if delta < 0 {
        preview.follow_tail = false;
    }
    if !preview.follow_tail || delta < 0 {
        preview.scroll = if delta < 0 {
            preview
                .scroll
                .saturating_sub(usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX))
        } else {
            preview
                .scroll
                .saturating_add(usize::try_from(delta).unwrap_or(usize::MAX))
        };
    }
}

fn scroll_at(model: &mut Model, delta: i32, column: u16, row: u16) {
    let frame = model.frame;
    if model.terminal.is_some() {
        if frame.full.contains(column, row)
            && let Some(view) = model.terminal.as_mut()
        {
            // Terminal scroll is measured back from the bottom: a wheel up
            // moves one line into history, a wheel down toward the newest row.
            view.scroll = adjust_u16(view.scroll, -delta);
        }
        return;
    }
    if model.plan_preview.is_some() {
        if frame.full.contains(column, row) {
            model.scroll_plan_preview(delta);
        }
        return;
    }
    if model.file_preview.is_some() {
        if frame.full.contains(column, row)
            && let Some(preview) = model.file_preview.as_mut()
        {
            preview.scroll = adjust_u16(preview.scroll, delta);
        }
        return;
    }
    if model.job_output.is_some() {
        if frame.full.contains(column, row)
            && let Some(preview) = model.job_output.as_mut()
        {
            preview.scroll = adjust_u16(preview.scroll, delta);
        }
        return;
    }
    if model.subagent_preview.is_some() {
        if frame.full.contains(column, row)
            && let Some(preview) = model.subagent_preview.as_mut()
        {
            scroll_subagent_preview(preview, delta);
        }
        return;
    }
    if model.subagent_prompt.is_some() {
        return;
    }
    if model.secret_prompt.is_some() {
        return;
    }
    if model.question.is_some() {
        if frame.question.contains(column, row) {
            model.question_scroll = adjust_u16(model.question_scroll, delta);
        }
        return;
    }
    if model.approval.is_some() {
        if frame.approval.contains(column, row) {
            model.approval_scroll = if delta < 0 {
                model
                    .approval_scroll
                    .saturating_add(u16::try_from(delta.unsigned_abs()).unwrap_or(u16::MAX))
            } else {
                model
                    .approval_scroll
                    .saturating_sub(u16::try_from(delta).unwrap_or(u16::MAX))
            };
        }
        return;
    }
    if let Some(picker) = model.picker.as_mut() {
        if frame.picker.contains(column, row) {
            for _ in 0..delta.unsigned_abs().max(1) {
                if delta < 0 {
                    picker.move_up();
                } else {
                    picker.move_down();
                }
            }
        }
        return;
    }
    if model.info_panel.is_some() {
        if frame.full.contains(column, row)
            && let Some(panel) = model.info_panel.as_mut()
        {
            panel.scroll = adjust_u16(panel.scroll, delta);
        }
        return;
    }
    if let Some(overlay) = model.workflow_overlay.as_mut() {
        if frame.full.contains(column, row)
            && let Some(detail) = overlay.detail.as_mut()
        {
            detail.scroll = adjust_u16(detail.scroll, delta);
        }
        return;
    }
    if frame.timeline.contains(column, row) {
        model.scroll_by(delta);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "pointer routing walks the modal precedence chain before timeline and composer hits"
)]
fn click_at(model: &mut Model, column: u16, row: u16) -> Option<KeyEvent> {
    let frame = model.frame;
    if model.terminal.is_some()
        || model.plan_preview.is_some()
        || model.file_preview.is_some()
        || model.job_output.is_some()
        || model.subagent_preview.is_some()
        || model.info_panel.is_some()
        || model.workflow_overlay.is_some()
    {
        return None;
    }
    if model.subagent_prompt.is_some() {
        click_subagent_prompt(model, column, row, frame);
        return None;
    }
    if model.secret_prompt.is_some() {
        click_secret_prompt(model, column, row, frame);
        return None;
    }
    if model.question.is_some() {
        if !frame.question.contains(column, row) {
            return None;
        }
        let hit = model
            .question_hits
            .iter()
            .find(|entry| entry.row == row)
            .map(|entry| entry.hit);
        let hit = hit?;
        let dialog = model.question.as_mut()?;
        match hit {
            QuestionHit::Option(index) => {
                dialog.cursor = index;
                dialog.editing_other = false;
                return Some(press_enter());
            }
            QuestionHit::Other => {
                let count = dialog
                    .questions
                    .get(dialog.page)
                    .map_or(0, |question| question.options.len());
                dialog.cursor = count;
                if !dialog.editing_other {
                    return Some(press_enter());
                }
            }
            QuestionHit::Submit => {
                dialog.review_selected = 0;
                return Some(press_enter());
            }
            QuestionHit::Cancel => {
                dialog.review_selected = 1;
                return Some(press_enter());
            }
        }
        return None;
    }
    if model.approval.is_some() {
        let index = model
            .approval_hits
            .iter()
            .find(|&&(hit_row, _)| hit_row == row)
            .map(|&(_, index)| index);
        if let Some(index) = index
            && let Some(dialog) = model.approval.as_mut()
        {
            dialog.selected = index;
            return Some(press_enter());
        }
        return None;
    }
    if model.picker.is_some() {
        return click_picker(model, column, row, frame);
    }
    if let Some(index) = model
        .completion_hits
        .iter()
        .find(|&&(hit_row, _)| hit_row == row)
        .map(|&(_, index)| index)
        && let Some(menu) = model.completion.as_mut()
        && index < menu.items.len()
    {
        menu.selected = index;
        return Some(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    }
    if model.max_scroll > 0 && frame.jump_latest.contains(column, row) {
        model.scroll_to_bottom();
        return None;
    }
    if model.max_scroll > 0 && frame.timeline_scrollbar.contains(column, row) {
        model.scrollbar_drag = true;
        scrollbar_to_row(
            model,
            row.saturating_sub(frame.timeline_scrollbar.y),
            frame.timeline_scrollbar.height,
        );
        return None;
    }
    if model.search.is_none()
        && let Some(hit) = model
            .block_hits
            .iter()
            .find(|hit| hit.rect.contains(column, row))
            .copied()
    {
        // Defer until mouse-up so a drag starting inside a card selects text
        // instead of collapsing the card on mouse-down.
        model.pending_block_click = Some(hit.block_index);
        return None;
    }
    if frame.input.contains(column, row) {
        click_input(model, column, row, frame);
    }
    None
}

/// Maps a scrollbar row inside the timeline track onto the scroll range.
fn scrollbar_to_row(model: &mut Model, row: u16, height: u16) {
    let span = height.saturating_sub(1);
    let offset = row.min(span);
    model.scroll_to_fraction(usize::from(offset), usize::from(span));
}

fn click_input(model: &mut Model, column: u16, row: u16, frame: FrameGeometry) {
    let width = model.input_width;
    let composer =
        input_layout::layout_composer(&model.input, model.caret, width, model.ide_pill.as_deref());
    let layout = &composer.layout;
    let visible = usize::from(frame.input.height);
    let scroll = usize::from(model.input_scroll).min(layout.rows.len().saturating_sub(visible));
    let clicked_row = usize::from(row.saturating_sub(frame.input.y)) + scroll;
    if let Some(visible_row) = layout.rows.get(clicked_row) {
        let target_col = usize::from(column.saturating_sub(frame.input.x));
        model.caret = input_layout::composer_caret_for_row(
            &composer,
            *visible_row,
            target_col,
            model.input.len(),
        );
        model.preferred_visual_col = None;
        model.last_edit_action = EditAction::None;
        model.last_yank = None;
    }
}

/// Maps a screen cell inside the picker's inner rect to a filtered row index.
fn picker_row_at(model: &Model, column: u16, row: u16) -> Option<usize> {
    let inner = model.frame.picker_inner;
    if !inner.contains(column, row) {
        return None;
    }
    let picker = model.picker.as_ref()?;
    let relative_row = row.saturating_sub(inner.y);
    let footer = u16::from(inner.height >= 2);
    let body_height = inner.height.saturating_sub(1 + footer);
    if relative_row == 0 || body_height == 0 {
        return None;
    }
    if footer > 0 && relative_row > body_height {
        return None;
    }
    let body_row = relative_row - 1;
    if body_row >= body_height {
        return None;
    }
    let visible = usize::from((body_height / 2).max(1));
    let first = if picker.selected >= visible {
        picker.selected + 1 - visible
    } else {
        0
    };
    let index = first + usize::from(body_row / 2);
    (index < picker.rows.len()).then_some(index)
}

fn click_picker(
    model: &mut Model,
    column: u16,
    row: u16,
    _frame: FrameGeometry,
) -> Option<KeyEvent> {
    let index = picker_row_at(model, column, row)?;
    let picker = model.picker.as_mut()?;
    if picker.delete_confirm.is_some() {
        return None;
    }
    let row_data = picker.rows.get(index)?;
    if row_data.disabled {
        return None;
    }
    picker.selected = index;
    Some(press_enter())
}

fn click_subagent_prompt(model: &mut Model, column: u16, row: u16, frame: FrameGeometry) {
    let inner = frame.subagent_prompt_inner;
    if !inner.contains(column, row) {
        return;
    }
    let Some(prompt) = model.subagent_prompt.as_ref() else {
        return;
    };
    let caret = model
        .subagent_prompt_caret
        .unwrap_or(prompt.text.len())
        .min(prompt.text.len());
    let layout = input_layout::layout(&prompt.text, caret, inner.width);
    let visible = usize::from(inner.height);
    let caret_row = usize::from(layout.caret_row);
    let scroll = if caret_row >= visible {
        caret_row + 1 - visible
    } else {
        0
    };
    let clicked_row = usize::from(row.saturating_sub(inner.y)) + scroll;
    if let Some(visible_row) = layout.rows.get(clicked_row) {
        let target_col = usize::from(column.saturating_sub(inner.x));
        model.subagent_prompt_caret = Some(input_layout::caret_for_row(
            &prompt.text,
            *visible_row,
            target_col,
        ));
    }
}

fn click_secret_prompt(model: &mut Model, column: u16, row: u16, frame: FrameGeometry) {
    let inner = frame.secret_inner;
    if !inner.contains(column, row) || inner.height < 2 {
        return;
    }
    let Some(prompt) = model.secret_prompt.as_ref() else {
        return;
    };
    let total = prompt.value.chars().count();
    let room = usize::from(inner.width.saturating_sub(1));
    let start = if total <= room {
        0
    } else {
        total.saturating_sub(room)
    };
    let relative_column = usize::from(column.saturating_sub(inner.x));
    let target = start.saturating_add(relative_column.min(room));
    let caret_chars = target.min(total);
    let byte = prompt
        .value
        .char_indices()
        .nth(caret_chars)
        .map_or(prompt.value.len(), |(index, _)| index);
    model.secret_caret = Some(byte);
}
