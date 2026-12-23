use super::{PreviewDrawInfo, apply_preview_search, preview_footer_text};
use super::{
    adaptive_overlay_rect, approval_overlay_rect, borrow_line, display_width, fg, filter_window,
    md_colors, picker_overlay_rect, place_focused_cursor, preview_overlay_rect, render_scrollbar,
    scroll_status, search_overlay_rect, search_snippet, selected_style, truncate_to_width,
};
use crate::env::ColorMode;
use crate::input_layout;
use crate::model::ApprovalDialog;
use crate::model::Model;
use crate::model::QuestionDialog;
use crate::model::QuestionHit;
use crate::model::QuestionHitRow;
use crate::render::markdown::render_markdown_with;
use crate::theme::Palette;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;
use ratatui::widgets::Block;
use ratatui::widgets::BorderType;
use ratatui::widgets::Borders;
use ratatui::widgets::Clear;
use ratatui::widgets::Paragraph;

/// Draws the interactive `/settings` overlay (searchable list, theme
/// submenu, value cycling) as a content-adaptive card.
#[expect(
    clippy::too_many_lines,
    reason = "the settings overlay draws its filter, rows, theme submenu and footer in one pass"
)]
pub(super) fn draw_settings(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
) {
    let Some(overlay) = model.settings.as_ref() else {
        return;
    };
    if let Some(selected) = overlay.theme_menu {
        let choices = crate::model::THEME_CHOICES;
        let inner_desired = u16::try_from(choices.len() * 2 + 1).unwrap_or(u16::MAX);
        let rect = adaptive_overlay_rect(area, 24, 80, inner_desired.saturating_add(2), 6, 20);
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Plain)
            .title(Span::styled(
                " Theme ",
                fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let width = usize::from(inner.width);
        let current = model.theme.spelling();
        let selected = selected.min(choices.len().saturating_sub(1));
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (index, choice) in choices.iter().enumerate() {
            let marker = if index == selected { "> " } else { "  " };
            let check = if *choice == current { " ✓" } else { "" };
            let style = if index == selected {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else {
                fg(palette.dim, mode)
            };
            lines.push(Line::from(Span::styled(
                truncate_to_width(&format!("{marker}{choice}{check}"), width),
                style,
            )));
            let description = match *choice {
                "auto" => "Theme created from your terminal's colors",
                "dark" => "Dark terminal palette",
                _ => "Light terminal palette",
            };
            lines.push(Line::from(Span::styled(
                truncate_to_width(&format!("    {description}"), width),
                fg(palette.dim, mode),
            )));
        }
        lines.push(Line::from(Span::styled(
            truncate_to_width("enter to select · escape/ctrl+c to go back", width),
            fg(palette.dim, mode),
        )));
        lines.truncate(usize::from(inner.height));
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }
    let entries = model.filtered_settings();
    let visible_rows = entries.len().clamp(1, 10);
    let body_lines = u16::try_from(visible_rows * 2).unwrap_or(u16::MAX);
    let inner_desired = 1u16.saturating_add(body_lines).saturating_add(1);
    let rect = adaptive_overlay_rect(area, 30, 80, inner_desired.saturating_add(2), 8, 24);
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            " Settings ",
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = usize::from(inner.width);
    let prefix = "filter ";
    let room = width.saturating_sub(display_width(prefix));
    let (shown, caret_col) = if overlay.filter.is_empty() {
        (truncate_to_width("type to search", room), 0)
    } else {
        filter_window(&overlay.filter, overlay.caret, room)
    };
    let filter_style = if overlay.filter.is_empty() {
        fg(palette.dim, mode)
    } else {
        fg(palette.accent, mode)
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(prefix, fg(palette.dim, mode)),
            Span::styled(shown, filter_style),
        ])),
        Rect {
            y: inner.y,
            height: 1,
            ..inner
        },
    );
    let cursor_x = inner.x
        + u16::try_from(display_width(prefix) + caret_col)
            .unwrap_or(u16::MAX)
            .min(inner.width.saturating_sub(1));
    place_focused_cursor(frame, model.show_hardware_cursor, cursor_x, inner.y);
    let footer_height = u16::from(inner.height >= 2);
    let body = Rect {
        y: inner.y.saturating_add(1),
        height: inner.height.saturating_sub(1 + footer_height),
        ..inner
    };
    if body.height > 0 {
        let visible = usize::from(body.height / 2).max(1);
        let selected = overlay.selected.min(entries.len().saturating_sub(1));
        let first = if selected >= visible {
            selected + 1 - visible
        } else {
            0
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        if entries.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No settings match.",
                fg(palette.dim, mode),
            )));
        }
        for (offset, entry) in entries.iter().enumerate().skip(first).take(visible) {
            let index = first + offset;
            let is_selected = index == selected;
            let marker = if is_selected { "> " } else { "  " };
            let style = if is_selected {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else {
                fg(palette.dim, mode)
            };
            lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), style),
                Span::styled(entry.label.to_owned(), style),
                Span::styled(
                    format!("  {}", entry.value),
                    if is_selected {
                        fg(palette.ok, mode).add_modifier(Modifier::BOLD)
                    } else {
                        fg(palette.dim, mode)
                    },
                ),
            ]));
            lines.push(Line::from(Span::styled(
                truncate_to_width(&format!("    {}", entry.description), width),
                fg(palette.dim, mode),
            )));
        }
        frame.render_widget(Paragraph::new(lines), body);
    }
    if footer_height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width("type to search · enter/space to change · esc cancel", width),
                fg(palette.dim, mode),
            ))),
            Rect {
                y: inner.y + inner.height.saturating_sub(1),
                height: 1,
                ..inner
            },
        );
    }
}

/// Draws the resume picker's inline rename prompt as a small card.
pub(super) fn draw_rename_prompt(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
) {
    let Some(prompt) = model.rename_prompt.as_ref() else {
        return;
    };
    let rect = adaptive_overlay_rect(area, 30, 70, 5, 10, 20);
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            " Rename session ",
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = usize::from(inner.width);
    let prefix = "> ";
    let room = width.saturating_sub(display_width(prefix));
    let (shown, caret_col) = filter_window(&prompt.text, prompt.caret, room);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(prefix, fg(palette.accent, mode)),
            Span::styled(shown, fg(palette.footer, mode)),
        ])),
        Rect {
            y: inner.y,
            height: 1,
            ..inner
        },
    );
    let cursor_x = inner.x
        + u16::try_from(display_width(prefix) + caret_col)
            .unwrap_or(u16::MAX)
            .min(inner.width.saturating_sub(1));
    place_focused_cursor(frame, model.show_hardware_cursor, cursor_x, inner.y);
    if inner.height >= 2 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width("enter save · esc cancel · ctrl+u clear", width),
                fg(palette.dim, mode),
            ))),
            Rect {
                y: inner.y + 1,
                height: 1,
                ..inner
            },
        );
    }
}

/// Rendered approval-card facts: effective command scroll and option hit rows.
pub(super) struct ApprovalDraw {
    /// The effective scroll offset (rows from the top of the wrapped command).
    pub(super) scroll: u16,
    /// Screen row → option index for pointer clicks.
    pub(super) hits: Vec<(u16, usize)>,
}

/// The approval modal (bottom-anchored floating card, keyboard-exclusive).
#[expect(
    clippy::too_many_lines,
    reason = "the approval card lays out its command budget, options and hits in one pass"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the approval card receives its frame, dialog, palette, scroll/hover state, keymap hints and waiting seconds"
)]
pub(super) fn draw_approval(
    frame: &mut Frame,
    area: Rect,
    dialog: &ApprovalDialog,
    palette: &Palette,
    mode: ColorMode,
    scroll_up: u16,
    hover: Option<usize>,
    bindings: &crate::keymap::Bindings,
    waiting_secs: Option<u64>,
    timeout_remaining: Option<u64>,
) -> ApprovalDraw {
    // The card prefers a readable floor, but a floor larger than the frame
    // must be clipped: a 2-row terminal (a pane mid-resize) used to build a
    // rect taller than the buffer, and `Clear`'s walk panicked at the first
    // row past the frame.
    let rect = approval_overlay_rect(area);
    if rect.width == 0 || rect.height == 0 {
        return ApprovalDraw {
            scroll: 0,
            hits: Vec::new(),
        };
    }
    frame.render_widget(Clear, rect);
    let title = if dialog.queued > 1 {
        format!(" {} ({}) · 1/{} ", dialog.tool, dialog.kind, dialog.queued)
    } else {
        format!(" {} ({}) ", dialog.tool, dialog.kind)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(title, fg(palette.accent, mode)));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return ApprovalDraw {
            scroll: 0,
            hits: Vec::new(),
        };
    }
    let inner_width = inner.width.max(1);
    let inner_height = usize::from(inner.height);
    let mut top: Vec<Line<'static>> = Vec::new();
    let _ = push_wrapped_line(
        &mut top,
        &format!("tool: {}", dialog.tool),
        fg(palette.accent, mode),
        inner_width,
    );
    let _ = push_wrapped_line(
        &mut top,
        &format!("kind: {}", dialog.kind),
        fg(palette.dim, mode),
        inner_width,
    );
    let options = [
        "Yes, proceed (y)",
        "Yes, and don't ask again this session (a)",
        "No, don't run it (n)",
    ];
    let mut bottom: Vec<(Line<'static>, Option<usize>)> = Vec::new();
    for (index, option) in options.iter().enumerate() {
        let selected = index == dialog.selected;
        let hovered = index == hover.unwrap_or(usize::MAX);
        let marker = if selected {
            "> "
        } else if hovered {
            "› "
        } else {
            "  "
        };
        let style = if selected {
            let mut style = fg(palette.accent, mode).add_modifier(Modifier::BOLD);
            if mode != ColorMode::None {
                style = style.bg(palette.user_bg);
            }
            style
        } else if hovered {
            fg(palette.ok, mode).add_modifier(Modifier::UNDERLINED)
        } else {
            fg(palette.dim, mode)
        };
        let wrapped = input_layout::wrap_line(&format!("{marker}{option}"), inner_width);
        for part in wrapped {
            bottom.push((Line::from(Span::styled(part, style)), Some(index)));
        }
    }
    let key_hints = crate::keymap::approval_hints(bindings);
    let decide = if key_hints.custom {
        format!("{}/{} decide", key_hints.allow, key_hints.deny)
    } else {
        "y/a/n decide".to_owned()
    };
    let waiting = waiting_secs.map_or_else(String::new, |secs| format!(" · waiting {secs}s"));
    let mut hint_lines: Vec<Line<'static>> = Vec::new();
    let _ = push_wrapped_line(
        &mut hint_lines,
        &format!("{} confirm · up/down select · {decide}", key_hints.confirm),
        fg(palette.dim, mode),
        inner_width,
    );
    let _ = push_wrapped_line(
        &mut hint_lines,
        &format!("esc deny · ctrl+c cancel request · waiting for decision{waiting}"),
        fg(palette.dim, mode),
        inner_width,
    );
    if let Some(remaining) = timeout_remaining {
        let _ = push_wrapped_line(
            &mut hint_lines,
            &format!("auto-delegate in {remaining}s if unanswered"),
            fg(palette.dim, mode),
            inner_width,
        );
    }
    let _ = push_wrapped_line(
        &mut hint_lines,
        "a = this TUI session only (not persisted, not shared with other clients)",
        fg(palette.dim, mode),
        inner_width,
    );
    for line in &hint_lines {
        bottom.push((line.clone(), None));
    }
    let mut command_rows: Vec<String> = Vec::new();
    for logical in dialog
        .command
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
    {
        command_rows.extend(input_layout::wrap_line(logical, inner_width));
    }
    // Reserve the fixed top and bottom rows first: the options and hint
    // must never be pushed out by command overflow (OV-04).
    let top_rows = top.len();
    let reserved = top.len().saturating_add(bottom.len());
    let capacity = inner_height.saturating_sub(reserved);
    let overflow = command_rows.len() > capacity;
    let labelled = overflow && capacity > 1;
    let view_height = if labelled { capacity - 1 } else { capacity };
    let max_offset = command_rows.len().saturating_sub(view_height);
    let offset = max_offset.saturating_sub(usize::from(scroll_up));
    let mut lines: Vec<Line<'static>> = top;
    if labelled {
        let hidden_below = command_rows
            .len()
            .saturating_sub(offset.saturating_add(view_height));
        let label = if offset > 0 {
            format!("… +{offset} more lines · {offset}/{}", command_rows.len())
        } else {
            format!(
                "… +{hidden_below} more lines below · 0/{}",
                command_rows.len()
            )
        };
        lines.push(Line::from(Span::styled(label, fg(palette.dim, mode))));
    }
    for row in command_rows.iter().skip(offset).take(view_height) {
        lines.push(Line::from(Span::styled(row.clone(), fg(palette.dim, mode))));
    }
    let mut hits = Vec::new();
    for (line, option) in bottom {
        if lines.len() >= inner_height {
            break;
        }
        let row = inner.y + u16::try_from(lines.len()).unwrap_or(u16::MAX);
        if let Some(index) = option {
            hits.push((row, index));
        }
        lines.push(line);
    }
    lines.truncate(inner_height);
    frame.render_widget(Paragraph::new(lines), inner);
    if command_rows.len() > view_height && view_height > 0 && inner.width > 1 {
        let body_y = inner
            .y
            .saturating_add(u16::try_from(top_rows + usize::from(labelled)).unwrap_or(u16::MAX));
        let body = Rect {
            x: inner.x,
            y: body_y,
            width: inner.width,
            height: u16::try_from(view_height).unwrap_or(u16::MAX),
        };
        render_scrollbar(frame, body, offset, command_rows.len(), palette, mode);
    }
    ApprovalDraw {
        scroll: u16::try_from(offset).unwrap_or(u16::MAX),
        hits,
    }
}

/// The filterable picker overlay (the opaque-id commands).
///
/// Every row is two display lines: the host-computed label and detail.
/// The cursor follows the selection; the viewport scrolls so the selected
/// row stays visible. Degenerate frames render an empty bordered box
/// rather than panicking.
#[expect(
    clippy::too_many_lines,
    reason = "the picker overlay draws its search, viewport and footer in one frame pass"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the picker renderer receives its frame, picker, palette, focus and hover state"
)]
pub(super) fn draw_picker(
    frame: &mut Frame,
    area: Rect,
    picker: &crate::picker::Picker,
    palette: &Palette,
    mode: ColorMode,
    focused: bool,
    hardware: bool,
    hover: Option<usize>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let overlay = picker_overlay_rect(area, picker.rows.len());
    frame.render_widget(Clear, overlay);
    let title_text = if picker.kind == crate::picker::PickerKind::Resume {
        let scope = if picker.resume_scope_all {
            "All"
        } else {
            "Current Folder"
        };
        let sort = if picker.resume_sort_name {
            "Name"
        } else {
            "Threaded"
        };
        let mut parts = vec![
            format!("{} ({scope})", picker.title),
            format!("Sort: {sort}"),
        ];
        if picker.resume_named_only {
            parts.push("Named".to_owned());
        }
        if picker.resume_show_path {
            parts.push("Path".to_owned());
        }
        parts.join(" · ")
    } else if picker.kind == crate::picker::PickerKind::Tree {
        format!("{} · Filter: {}", picker.title, picker.tree_filter.label())
    } else {
        picker.title.clone()
    };
    let title_shown = truncate_to_width(&title_text, usize::from(area.width.saturating_sub(4)));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" {title_shown} "),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let search_style = if picker.filter.is_empty() {
        fg(palette.dim, mode)
    } else {
        fg(palette.accent, mode)
    };
    let filter_prefix = "filter ";
    let filter_room = usize::from(inner.width).saturating_sub(display_width(filter_prefix));
    let (filter_shown, filter_caret_col) = if picker.filter.is_empty() {
        (truncate_to_width("(type to narrow)", filter_room), 0)
    } else {
        filter_window(&picker.filter, picker.filter_caret(), filter_room)
    };
    let filter_column = display_width(filter_prefix) + filter_caret_col;
    let mut search = vec![
        Span::styled(filter_prefix, fg(palette.dim, mode)),
        Span::styled(filter_shown, search_style),
    ];
    if !picker.filter.is_empty() {
        search.push(Span::styled(
            format!("  ({} of {})", picker.rows.len(), picker.total_rows()),
            fg(palette.dim, mode),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(search)),
        Rect {
            y: inner.y,
            height: 1,
            ..inner
        },
    );
    if focused {
        let column = u16::try_from(filter_column)
            .unwrap_or(u16::MAX)
            .min(inner.width.saturating_sub(1));
        place_focused_cursor(frame, hardware, inner.x + column, inner.y);
    }
    let footer_height = u16::from(inner.height >= 2);
    let body = Rect {
        y: inner.y.saturating_add(1),
        height: inner.height.saturating_sub(1 + footer_height),
        ..inner
    };
    if body.height > 0 {
        let visible = usize::from(body.height / 2).max(1);
        let first = if picker.selected >= visible {
            picker.selected + 1 - visible
        } else {
            0
        };
        let mut lines: Vec<Line> = Vec::new();
        if picker.rows.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No matches.",
                fg(palette.dim, mode),
            )));
        }
        for (index, row) in picker.rows.iter().enumerate().skip(first).take(visible) {
            let selected = index == picker.selected;
            let hovered = !selected && index == hover.unwrap_or(usize::MAX);
            let marker = if selected {
                "> "
            } else if hovered {
                "› "
            } else {
                "  "
            };
            let current = if row.current { " *" } else { "" };
            let fold = if picker.kind == crate::picker::PickerKind::Tree
                && picker.tree_has_children(&row.value)
            {
                if picker.is_tree_collapsed(&row.value) {
                    " ▸"
                } else {
                    " ▾"
                }
            } else {
                ""
            };
            let label_style = if row.disabled {
                fg(palette.dim, mode)
            } else if selected {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else if hovered {
                fg(palette.ok, mode).add_modifier(Modifier::UNDERLINED)
            } else {
                Style::default()
            };
            let detail_style = if row.disabled {
                fg(palette.dim, mode).add_modifier(Modifier::ITALIC)
            } else if selected {
                fg(palette.accent, mode)
            } else if hovered {
                fg(palette.ok, mode).add_modifier(Modifier::UNDERLINED)
            } else {
                fg(palette.dim, mode)
            };
            lines.push(Line::from(Span::styled(
                truncate_to_width(
                    &format!("{marker}{}{fold}{current}", row.label),
                    usize::from(inner.width),
                ),
                label_style,
            )));
            let detail_text = if picker.kind == crate::picker::PickerKind::Resume
                && picker.resume_show_path
                && !row.cwd.is_empty()
            {
                format!("  {} · {}", row.detail, row.cwd)
            } else {
                format!("  {}", row.detail)
            };
            lines.push(Line::from(Span::styled(
                truncate_to_width(&detail_text, usize::from(inner.width)),
                detail_style,
            )));
        }
        frame.render_widget(Paragraph::new(lines), body);
        if picker.rows.len() > visible {
            render_scrollbar(
                frame,
                body,
                first.saturating_mul(2),
                picker.rows.len().saturating_mul(2),
                palette,
                mode,
            );
        }
    }
    if footer_height > 0 {
        let confirming = picker
            .delete_confirm_label()
            .or(picker.delete_confirm.as_deref());
        let (hint, hint_color) = match confirming {
            Some(label) => (
                format!("Delete session \"{label}\"? y confirm · n/esc cancel"),
                palette.error,
            ),
            None if picker.rows.is_empty() => (picker.kind.hint().to_owned(), palette.dim),
            None => (
                format!(
                    "{} · {}/{}",
                    picker.kind.hint(),
                    picker.selected + 1,
                    picker.rows.len()
                ),
                palette.dim,
            ),
        };
        let hint = truncate_to_width(&hint, usize::from(inner.width));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, fg(hint_color, mode)))),
            Rect {
                y: inner.y + inner.height.saturating_sub(1),
                height: 1,
                ..inner
            },
        );
    }
}

/// The search overlay: query line, match list and a count/keys footer.
#[expect(
    clippy::too_many_lines,
    reason = "the search overlay draws its query, match window and footer in one pass"
)]
pub(super) fn draw_search_panel(
    frame: &mut Frame,
    area: Rect,
    state: &crate::search::SearchState,
    palette: &Palette,
    mode: ColorMode,
    focused: bool,
    hardware: bool,
) {
    let overlay = search_overlay_rect(area);
    if overlay.width == 0 || overlay.height == 0 {
        return;
    }
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            " Search ",
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let prefix = "find ";
    let room = usize::from(inner.width).saturating_sub(display_width(prefix));
    let (shown, caret_col) = if state.query.is_empty() {
        (truncate_to_width("type to search transcript", room), 0)
    } else {
        filter_window(&state.query, state.caret, room)
    };
    let query_style = if state.query.is_empty() {
        fg(palette.dim, mode)
    } else {
        fg(palette.accent, mode)
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(prefix, fg(palette.dim, mode)),
            Span::styled(shown, query_style),
        ])),
        Rect {
            y: inner.y,
            height: 1,
            ..inner
        },
    );
    if focused {
        let column = display_width(prefix) + caret_col;
        let column = u16::try_from(column)
            .unwrap_or(u16::MAX)
            .min(inner.width.saturating_sub(1));
        place_focused_cursor(frame, hardware, inner.x + column, inner.y);
    }
    let footer_height = u16::from(inner.height >= 2);
    let body = Rect {
        y: inner.y.saturating_add(1),
        height: inner.height.saturating_sub(1 + footer_height),
        ..inner
    };
    if body.height > 0 {
        let mut lines: Vec<Line> = Vec::new();
        if state.matches.is_empty() {
            lines.push(Line::from(Span::styled(
                truncate_to_width("  No matches.", usize::from(inner.width)),
                fg(palette.dim, mode),
            )));
        } else {
            let visible = usize::from(body.height).max(1);
            let selected = state.selected.min(state.matches.len().saturating_sub(1));
            let first = selected
                .saturating_sub(visible.saturating_sub(1))
                .min(state.matches.len().saturating_sub(visible));
            let width = usize::from(inner.width);
            for (index, entry) in state.matches.iter().enumerate().skip(first).take(visible) {
                let is_selected = index == selected;
                let marker = if is_selected { "> " } else { "  " };
                let marker_style = if is_selected {
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD)
                } else {
                    fg(palette.dim, mode)
                };
                let text_style = fg(palette.dim, mode);
                let (before, matched, after) =
                    search_snippet(&entry.line, entry.start, entry.end, width.saturating_sub(2));
                let highlight =
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD | Modifier::REVERSED);
                lines.push(Line::from(vec![
                    Span::styled(marker, marker_style),
                    Span::styled(before, text_style),
                    Span::styled(matched, highlight),
                    Span::styled(after, text_style),
                ]));
            }
        }
        frame.render_widget(Paragraph::new(lines), body);
    }
    if footer_height > 0 {
        let count = if state.query.trim().is_empty() {
            "type to search".to_owned()
        } else if state.matches.is_empty() {
            "0 matches".to_owned()
        } else {
            format!(
                "{}/{} matches{}",
                state.selected.min(state.matches.len().saturating_sub(1)) + 1,
                state.matches.len(),
                if state.truncated { " (truncated)" } else { "" }
            )
        };
        let hint = format!("↑/↓ match · enter jump · esc close · {count}");
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(&hint, usize::from(inner.width)),
                fg(palette.dim, mode),
            ))),
            Rect {
                y: inner.y + inner.height.saturating_sub(1),
                height: 1,
                ..inner
            },
        );
    }
}

/// The read-only plan preview overlay (the complete submitted plan or the
/// plan-review document). The renderer clamps the stored scroll to the
/// wrapped extent, so a resize cannot leave the view past the end.
pub(super) fn draw_plan_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::PlanPreview,
    search: Option<&crate::model::PreviewSearch>,
    palette: &Palette,
    mode: ColorMode,
) -> Option<PreviewDrawInfo> {
    let overlay = preview_overlay_rect(area);
    if overlay.width == 0 || overlay.height == 0 {
        return None;
    }
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" Plan · {} ", preview.title),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.height == 0 || inner.width == 0 {
        return None;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let mut lines =
        render_markdown_with(&preview.markdown, md_colors(palette, mode), inner.width).lines;
    let match_rows = apply_preview_search(&mut lines, search, palette, mode);
    let total = lines.len();
    let max_scroll = total.saturating_sub(usize::from(body.height));
    let scroll = usize::from(preview.scroll).min(max_scroll);
    let status = scroll_status(scroll, total, usize::from(body.height));
    let visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(borrow_line)
        .collect();
    frame.render_widget(Paragraph::new(visible), body);
    render_scrollbar(frame, body, scroll, total, palette, mode);
    let footer = if search.is_some() {
        preview_footer_text(&status, search, match_rows.len())
    } else {
        format!("{status} · ctrl+f find · ctrl+x copy · esc close")
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate_to_width(&footer, usize::from(inner.width)),
            fg(palette.dim, mode),
        ))),
        Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        },
    );
    Some(PreviewDrawInfo {
        match_rows,
        viewport_rows: body.height,
        effective_scroll: u16::try_from(scroll).unwrap_or(u16::MAX),
        max_scroll: u16::try_from(max_scroll).unwrap_or(u16::MAX),
    })
}

/// Appends one styled logical line, wrapped at `width`, and returns its last
/// visual row's width.
pub(super) fn push_wrapped_line(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    style: Style,
    width: u16,
) -> usize {
    let parts = input_layout::wrap_line(text, width);
    let mut last_width = 0_usize;
    for part in parts {
        last_width = display_width(&part);
        lines.push(Line::from(Span::styled(part, style)));
    }
    last_width
}

/// Rendered question-dialog facts: effective scroll and row hit map.
pub(super) struct QuestionDraw {
    /// The effective scroll offset (rows).
    pub(super) scroll: u16,
    /// Screen row → action for pointer clicks.
    pub(super) hits: Vec<QuestionHitRow>,
}

/// Records all visual rows of one logical target as clickable.
pub(super) fn record_question_hit(
    hits: &mut Vec<QuestionHitRow>,
    start: usize,
    end: usize,
    hit: QuestionHit,
) {
    for row in start..end {
        hits.push(QuestionHitRow {
            row: u16::try_from(row).unwrap_or(u16::MAX),
            hit,
        });
    }
}

/// The adaptive question dialog card.
#[expect(
    clippy::too_many_lines,
    reason = "the dialog renders its per-question and review pages in one ordered pass"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the question renderer receives its frame, dialog, palette and focus/scroll flags"
)]
pub(super) fn draw_question(
    frame: &mut Frame,
    overlay: Rect,
    dialog: &QuestionDialog,
    palette: &Palette,
    mode: ColorMode,
    focused: bool,
    user_scroll: u16,
    hardware: bool,
    hover: Option<QuestionHit>,
) -> QuestionDraw {
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(" AskUserQuestion ", fg(palette.accent, mode)));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return QuestionDraw {
            scroll: 0,
            hits: Vec::new(),
        };
    }
    let width = inner.width.max(1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut hits: Vec<QuestionHitRow> = Vec::new();
    let mut other_cursor: Option<(usize, usize)> = None;
    if dialog.on_review() {
        let _ = push_wrapped_line(
            &mut lines,
            "Review answers",
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            width,
        );
        for (index, question) in dialog.questions.iter().enumerate() {
            let selected: Vec<&str> = question
                .options
                .iter()
                .enumerate()
                .filter(|(option, _)| {
                    dialog
                        .selected
                        .get(index)
                        .and_then(|flags| flags.get(*option))
                        .copied()
                        .unwrap_or(false)
                })
                .map(|(_, option)| option.label.as_str())
                .collect();
            let custom = dialog.other.get(index).map_or("", String::as_str);
            let answer = if !selected.is_empty() {
                selected.join(", ")
            } else if custom.is_empty() {
                "(No answer provided)".to_owned()
            } else {
                custom.to_owned()
            };
            let header = question.header.as_deref().unwrap_or(question.id.as_str());
            let _ = push_wrapped_line(
                &mut lines,
                &format!("{header}: - {answer}"),
                fg(palette.dim, mode),
                width,
            );
        }
        let buttons = [
            ("Submit", QuestionHit::Submit),
            ("Cancel", QuestionHit::Cancel),
        ];
        for (index, (button, hit)) in buttons.iter().enumerate() {
            let selected = index == dialog.review_selected;
            let hovered = hover == Some(*hit);
            let marker = if selected {
                "> "
            } else if hovered {
                "› "
            } else {
                "  "
            };
            let style = if hovered && !selected {
                fg(palette.ok, mode).add_modifier(Modifier::UNDERLINED)
            } else {
                selected_style(selected, palette, mode)
            };
            let start = lines.len();
            let _ = push_wrapped_line(&mut lines, &format!("{marker}{button}"), style, width);
            record_question_hit(&mut hits, start, lines.len(), *hit);
        }
    } else {
        let question = &dialog.questions[dialog.page];
        if let Some(header) = &question.header {
            let _ = push_wrapped_line(&mut lines, header, fg(palette.accent, mode), width);
        }
        let _ = push_wrapped_line(
            &mut lines,
            &question.question,
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            width,
        );
        if let Some(detail) = &question.detail {
            for line in detail.lines() {
                let _ = push_wrapped_line(
                    &mut lines,
                    &format!("  {line}"),
                    fg(palette.dim, mode),
                    width,
                );
            }
        }
        let mut row = 0_usize;
        for (index, option) in question.options.iter().enumerate() {
            let selected = dialog
                .selected
                .get(dialog.page)
                .and_then(|flags| flags.get(index))
                .copied()
                .unwrap_or(false);
            let hovered = hover == Some(QuestionHit::Option(index));
            let marker = if row == dialog.cursor {
                "> "
            } else if hovered {
                "› "
            } else {
                "  "
            };
            let check = if question.multi_select {
                if selected { "[x] " } else { "[ ] " }
            } else {
                ""
            };
            let start = lines.len();
            let option_style = if hovered && row != dialog.cursor {
                fg(palette.ok, mode).add_modifier(Modifier::UNDERLINED)
            } else {
                fg(palette.accent, mode)
            };
            let _ = push_wrapped_line(
                &mut lines,
                &format!("{marker}{}. {check}{}", index + 1, option.label),
                option_style,
                width,
            );
            record_question_hit(&mut hits, start, lines.len(), QuestionHit::Option(index));
            row += 1;
        }
        let other = dialog.other.get(dialog.page).map_or("", String::as_str);
        let other_marker = if row == dialog.cursor { "> " } else { "  " };
        let other_prefix = format!("{other_marker}{}. Other: ", question.options.len() + 1);
        let other_text = if other.is_empty() {
            "Type something."
        } else {
            other
        };
        let other_start = lines.len();
        // Reserve one cell for the caret while editing the Other field so
        // an end-of-row caret stays inside the dialog.
        let other_width = if focused {
            inner.width.saturating_sub(1).max(1)
        } else {
            width
        };
        let _ = push_wrapped_line(
            &mut lines,
            &format!("{other_prefix}{other_text}"),
            fg(palette.dim, mode),
            other_width,
        );
        record_question_hit(&mut hits, other_start, lines.len(), QuestionHit::Other);
        if focused {
            let edit_caret = dialog
                .other_edit
                .get(dialog.page)
                .map_or(other.len(), |edit| edit.caret_in(other));
            let caret_text = if other.is_empty() {
                other_prefix.clone()
            } else {
                format!("{other_prefix}{other}")
            };
            let caret_byte = if other.is_empty() {
                other_prefix.len()
            } else {
                other_prefix.len() + edit_caret
            };
            let placed =
                input_layout::layout(&caret_text, caret_byte, other_width.saturating_add(1));
            other_cursor = Some((
                other_start + usize::from(placed.caret_row),
                usize::from(placed.caret_col),
            ));
        }
        let hint = if question.plan_review {
            "1-9 select · space toggle · enter activate · tab pages · esc reject · ctrl+p plan · pgup/pgdn scroll"
        } else {
            "1-9 select · space toggle · enter activate · tab pages · esc reject · pgup/pgdn scroll"
        };
        let _ = push_wrapped_line(&mut lines, hint, fg(palette.dim, mode), width);
    }
    let inner_height = usize::from(inner.height);
    let total_lines = lines.len();
    let max_scroll = lines.len().saturating_sub(inner_height);
    let scroll = usize::from(user_scroll).min(max_scroll);
    let visible: Vec<Line<'static>> = lines.into_iter().skip(scroll).take(inner_height).collect();
    frame.render_widget(Paragraph::new(visible), inner);
    render_scrollbar(frame, inner, scroll, total_lines, palette, mode);
    let hits = hits
        .into_iter()
        .filter(|entry| {
            usize::from(entry.row) >= scroll && usize::from(entry.row) < scroll + inner_height
        })
        .map(|entry| QuestionHitRow {
            row: inner.y + u16::try_from(usize::from(entry.row) - scroll).unwrap_or(u16::MAX),
            hit: entry.hit,
        })
        .collect();
    if let Some((row, column)) = other_cursor {
        let row = row
            .saturating_sub(scroll)
            .min(inner_height.saturating_sub(1));
        let row = u16::try_from(row).unwrap_or(u16::MAX);
        let column = u16::try_from(column)
            .unwrap_or(u16::MAX)
            .min(inner.width.saturating_sub(1));
        place_focused_cursor(frame, hardware, inner.x + column, inner.y + row);
    }
    QuestionDraw {
        scroll: u16::try_from(scroll).unwrap_or(u16::MAX),
        hits,
    }
}
