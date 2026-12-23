use super::{
    PreviewDrawInfo, apply_preview_search, borrow_line, display_width, draw_inline_spans,
    draw_inline_text, draw_preview_card, fg, format_elapsed, md_colors, place_focused_cursor,
    preview_footer_text, preview_overlay_rect, render_scrollbar, scroll_status,
    subagent_prompt_rect, subagent_prompt_rows, subagent_status_label, subagent_status_marker,
    subagent_status_style, subagent_tree_prefix, subagent_usage_text, truncate_line_spans,
    truncate_to_width, wrap_styled_line, wrapped_plain_preview,
};
use crate::env::ColorMode;
use crate::input_layout;
use crate::model::Model;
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

/// A short display identifier for a subagent row (label wins elsewhere).
pub(super) fn short_subagent_id(id: &str) -> String {
    if id.chars().count() <= 8 {
        id.to_owned()
    } else {
        let tail: String = id
            .chars()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("…{tail}")
    }
}

pub(super) const SUBAGENT_PANEL_ROWS: usize = 4;

pub(super) fn subagent_panel_bounds(model: &Model) -> (usize, usize, usize) {
    let total = model.subagents.len();
    let start = model
        .subagent_selected
        .saturating_sub(SUBAGENT_PANEL_ROWS.saturating_sub(1));
    let shown = total.saturating_sub(start).min(SUBAGENT_PANEL_ROWS);
    let hidden = total.saturating_sub(start.saturating_add(shown));
    (start, shown, hidden)
}

/// Height of the docked subagent panel (two lines per row).
pub(super) fn subagent_panel_height(model: &Model) -> u16 {
    let total = model.subagents.len();
    if total == 0 {
        return 4;
    }
    let (_, shown, _) = subagent_panel_bounds(model);
    let overflow = usize::from(total > SUBAGENT_PANEL_ROWS);
    u16::try_from(shown.saturating_mul(2) + overflow + 2).unwrap_or(u16::MAX)
}

/// The docked subagent catalog (Ctrl+R): tree rows with status, mode,
/// activity/usage, selection highlight, overflow and an empty state.
#[expect(
    clippy::too_many_lines,
    reason = "the two-line tree rows, selection highlight, border title and hints render in one ordered pass"
)]
pub(super) fn render_subagent_panel(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) {
    let total = model.subagents.len();
    let (start, shown, hidden) = subagent_panel_bounds(model);
    let width = usize::from(area.width.saturating_sub(2));
    let mut lines: Vec<Line<'static>> = Vec::new();
    if total == 0 {
        lines.push(Line::from(Span::styled(
            truncate_to_width("No subagents — use the subagent tool to delegate.", width),
            fg(palette.dim, mode),
        )));
    } else {
        for index in start..start + shown {
            let row = &model.subagents[index];
            let selected = index == model.subagent_selected;
            let status = model.subagent_effective_status(&row.id);
            let status_style = subagent_status_style(&status, palette, mode);
            let status_text = subagent_status_label(model, &row.id, now_ms);
            let marker = if selected { "› " } else { "  " };
            let prefix = subagent_tree_prefix(model, index);
            let name = model.subagent_display_name(&row.id);
            let short_id = short_subagent_id(&row.id);
            let descendants = model.subagent_descendant_count(&row.id);
            let label_style = if selected || status == "running" {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else if status == "failed" {
                fg(palette.error, mode)
            } else {
                fg(palette.dim, mode)
            };
            let mut first_spans = vec![
                Span::styled(
                    format!("{marker}{prefix}{} ", subagent_status_marker(&status)),
                    status_style,
                ),
                Span::styled(name.clone(), label_style),
                Span::styled(format!(" · {}", row.mode), fg(palette.dim, mode)),
                Span::styled(format!(" · {status_text}"), status_style),
            ];
            if descendants > 0 {
                first_spans.push(Span::styled(
                    format!(" (+{descendants})"),
                    fg(palette.dim, mode),
                ));
            }
            let first = truncate_line_spans(first_spans, width);
            let mut line = Line::from(first);
            if selected && mode != ColorMode::None {
                line = line.style(Style::new().bg(palette.user_bg));
            }
            lines.push(line);

            let mut details = Vec::new();
            if let Some(progress) = model.subagent_progress(&row.id) {
                if !progress.activity.trim().is_empty() {
                    details.push(progress.activity.trim().to_owned());
                }
                let usage = subagent_usage_text(progress);
                if !usage.is_empty() {
                    details.push(usage);
                }
                if progress.turns > 0 {
                    details.push(format!("{} turns", progress.turns));
                }
            }
            if let Some(lineage) = model.subagent_lineage(&row.id)
                && matches!(status.as_str(), "failed" | "stopped")
                && let Some(detail) = lineage.detail.as_deref()
                && !detail.is_empty()
            {
                details.push(detail.to_owned());
            }
            let latest_delivery = model.subagent_delivery(&row.id);
            let failed_delivery = model.failed_subagent_delivery(&row.id);
            let deliveries: Vec<&crate::model::SubagentDelivery> =
                match (latest_delivery, failed_delivery) {
                    (Some(latest), Some(failed))
                        if latest.state != "failed" || latest.sent_ms != failed.sent_ms =>
                    {
                        vec![failed, latest]
                    }
                    (_, Some(failed)) => vec![failed],
                    (Some(latest), None) => vec![latest],
                    (None, None) => Vec::new(),
                };
            for delivery in deliveries {
                let label = delivery.label();
                details.push(match delivery.detail.as_deref() {
                    Some(detail) if !detail.trim().is_empty() => {
                        format!("{label} ({})", truncate_to_width(detail.trim(), 48))
                    }
                    _ => label,
                });
            }
            if short_id != name {
                details.push(short_id);
            }
            let indent = format!("  {prefix}  ");
            let second_text = if details.is_empty() {
                String::new()
            } else {
                format!("{indent}{}", details.join(" · "))
            };
            let second_style = if selected && mode != ColorMode::None {
                Style::new().bg(palette.user_bg).fg(palette.dim)
            } else {
                fg(palette.dim, mode)
            };
            lines.push(Line::from(Span::styled(
                truncate_to_width(&second_text, width),
                second_style,
            )));
        }
        if total > SUBAGENT_PANEL_ROWS {
            let overflow = if hidden > 0 {
                format!("  … +{hidden} more subagents")
            } else {
                String::new()
            };
            lines.push(Line::from(Span::styled(
                truncate_to_width(&overflow, width),
                fg(palette.dim, mode),
            )));
        }
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if mode != ColorMode::None && total > 0 && model.subagent_selected >= start {
        let selected_row = model.subagent_selected.saturating_sub(start);
        if let Ok(offset) = u16::try_from(selected_row.saturating_mul(2))
            && offset < inner.height
        {
            let y = inner.y + offset;
            for x in inner.x..inner.x + inner.width {
                if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                    let style = cell.style().patch(Style::new().bg(palette.user_bg));
                    cell.set_style(style);
                }
            }
        }
    }
    let running_count = model
        .subagents
        .iter()
        .filter(|row| model.subagent_is_running(&row.id))
        .count();
    let failed_count = model
        .subagents
        .iter()
        .filter(|row| model.subagent_effective_status(&row.id) == "failed")
        .count();
    let (dot, dot_style) = if running_count > 0 {
        ("●", fg(palette.ok, mode).add_modifier(Modifier::BOLD))
    } else if failed_count > 0 {
        ("●", fg(palette.error, mode).add_modifier(Modifier::BOLD))
    } else {
        ("○", fg(palette.dim, mode))
    };
    let title = if total == 0 {
        format!(" {dot} subagents (0) ")
    } else {
        let mut title = format!(
            " {dot} subagents ({}/{total}) · {running_count} running",
            model.subagent_selected.min(total - 1) + 1
        );
        if failed_count > 0 {
            title.push_str(" · ");
            title.push_str(&failed_count.to_string());
            title.push_str(" failed");
        }
        title.push(' ');
        title
    };
    draw_inline_text(
        frame,
        area.x.saturating_add(1),
        area.y,
        inner.width,
        &truncate_to_width(&title, usize::from(inner.width)),
        dot_style,
    );
    let confirming = model
        .subagent_interrupt_confirm
        .as_deref()
        .is_some_and(|target| {
            model
                .subagents
                .get(model.subagent_selected)
                .is_some_and(|row| row.id == target)
        });
    let (hint, hint_color) = if confirming {
        (
            "Interrupt subagent? i/y/enter confirm · n/esc cancel".to_owned(),
            palette.error,
        )
    } else {
        (
            "↑/↓ select · enter transcript · p message · i interrupt · x clear · esc close"
                .to_owned(),
            palette.dim,
        )
    };
    let hint_shown = truncate_to_width(&hint, usize::from(inner.width));
    draw_inline_text(
        frame,
        area.x.saturating_add(1),
        area.y.saturating_add(area.height.saturating_sub(1)),
        inner.width,
        &hint_shown,
        fg(hint_color, mode),
    );
}

/// The read-only child-session preview overlay.
#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the preview renderer receives the overlay, palette, search state and subagent chrome metadata"
)]
pub(super) fn draw_subagent_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::SubagentPreview,
    search: Option<&crate::model::PreviewSearch>,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
    meta: Option<(&str, &str, i64)>,
    interrupt_confirm: bool,
) -> Option<PreviewDrawInfo> {
    if preview.heading != "Subagent" {
        let width = preview_overlay_rect(area).width.saturating_sub(2).max(1);
        let lines = wrapped_plain_preview(&preview.lines, width, palette, mode);
        return draw_preview_card(
            frame,
            area,
            format!(" {} · {} ", preview.heading, preview.title),
            lines,
            usize::from(preview.scroll),
            search,
            palette,
            mode,
        );
    }
    let overlay = preview_overlay_rect(area);
    if overlay.width == 0 || overlay.height == 0 {
        return None;
    }
    let width = overlay.width.saturating_sub(2).max(1);
    let rendered = render_markdown_with(&preview.lines.join("\n"), md_colors(palette, mode), width);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for line in &rendered.lines {
        for spans in wrap_styled_line(line, usize::from(width)) {
            lines.push(Line::from(spans));
        }
    }
    let match_rows = apply_preview_search(&mut lines, search, palette, mode);
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let max_scroll = lines.len().saturating_sub(usize::from(inner.height));
    let scroll = if preview.follow_tail {
        max_scroll
    } else {
        usize::from(preview.scroll).min(max_scroll)
    };
    let status = scroll_status(scroll, lines.len(), usize::from(inner.height));
    let visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(usize::from(inner.height))
        .map(borrow_line)
        .collect();
    frame.render_widget(Paragraph::new(visible), inner);
    render_scrollbar(frame, inner, scroll, lines.len(), palette, mode);

    let (mode_word, status_word, started_ms) = meta.unwrap_or(("unknown", "inactive", 0));
    let status_style = subagent_status_style(status_word, palette, mode);
    let dot = subagent_status_marker(status_word);
    let elapsed = if status_word == "running" && started_ms > 0 {
        let elapsed = u64::try_from(now_ms.saturating_sub(started_ms).max(0)).unwrap_or(u64::MAX);
        format!(" {}", format_elapsed(elapsed))
    } else {
        String::new()
    };
    let short_id = short_subagent_id(&preview.id);
    let mut title_spans = vec![
        Span::styled(
            format!(" {dot} "),
            status_style.add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("Subagent · {}", preview.title),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ),
    ];
    if !matches!(mode_word, "" | "unknown" | "nested") {
        title_spans.push(Span::styled(
            format!(" · {mode_word}"),
            fg(palette.dim, mode),
        ));
    }
    title_spans.push(Span::styled(
        format!(" · {status_word}{elapsed}"),
        status_style,
    ));
    title_spans.push(Span::styled(
        format!(" · {short_id} "),
        fg(palette.dim, mode),
    ));
    let right_hint = if interrupt_confirm {
        "interrupt? i/y confirm · n/esc cancel"
    } else {
        "p msg · i int"
    };
    let right_width = u16::try_from(display_width(right_hint)).unwrap_or(0);
    let title_total: usize = title_spans
        .iter()
        .map(|span| display_width(&span.content))
        .sum();
    let show_right =
        usize::from(inner.width) >= title_total.saturating_add(usize::from(right_width) + 2);
    let title_max = if show_right {
        inner.width.saturating_sub(right_width.saturating_add(1))
    } else {
        inner.width
    };
    draw_inline_spans(
        frame,
        overlay.x.saturating_add(1),
        overlay.y,
        title_max,
        &truncate_line_spans(title_spans, usize::from(title_max)),
    );
    if show_right {
        draw_inline_text(
            frame,
            overlay
                .x
                .saturating_add(overlay.width.saturating_sub(1))
                .saturating_sub(right_width),
            overlay.y,
            right_width,
            right_hint,
            fg(
                if interrupt_confirm {
                    palette.error
                } else {
                    palette.dim
                },
                mode,
            ),
        );
    }
    let bottom_y = overlay.y.saturating_add(overlay.height.saturating_sub(1));
    let esc_hint = if interrupt_confirm {
        "esc cancel"
    } else {
        "esc close"
    };
    let esc_width = u16::try_from(display_width(esc_hint)).unwrap_or(0);
    let show_esc = inner.width >= esc_width.saturating_add(16);
    let status_max = if show_esc {
        inner.width.saturating_sub(esc_width.saturating_add(1))
    } else {
        inner.width
    };
    let footer = if interrupt_confirm {
        "interrupt? i/y confirm · n/esc cancel".to_owned()
    } else if search.is_some() {
        preview_footer_text(&status, search, match_rows.len())
    } else {
        status
    };
    draw_inline_text(
        frame,
        overlay.x.saturating_add(1),
        bottom_y,
        status_max,
        &truncate_to_width(&footer, usize::from(status_max)),
        fg(
            if interrupt_confirm {
                palette.error
            } else {
                palette.dim
            },
            mode,
        ),
    );
    if show_esc {
        draw_inline_text(
            frame,
            overlay
                .x
                .saturating_add(overlay.width.saturating_sub(1))
                .saturating_sub(esc_width),
            bottom_y,
            esc_width,
            esc_hint,
            fg(palette.dim, mode),
        );
    }
    Some(PreviewDrawInfo {
        match_rows,
        viewport_rows: inner.height,
        effective_scroll: u16::try_from(scroll).unwrap_or(u16::MAX),
        max_scroll: u16::try_from(max_scroll).unwrap_or(u16::MAX),
    })
}

/// The parent-to-child message composer (bottom-anchored overlay).
#[expect(
    clippy::too_many_arguments,
    reason = "the overlay renderer receives its frame, model slice, palette and focus flags"
)]
pub(super) fn draw_subagent_prompt(
    frame: &mut Frame,
    area: Rect,
    prompt: &crate::model::SubagentPrompt,
    target_name: &str,
    target_status: &str,
    palette: &Palette,
    mode: ColorMode,
    focused: bool,
    caret: usize,
    hardware: bool,
) {
    let caret = caret.min(prompt.text.len());
    let rows = subagent_prompt_rows(&prompt.text, area.width, caret);
    let rect = subagent_prompt_rect(area, rows + 2);
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let layout = input_layout::layout(&prompt.text, caret, inner.width);
    let visible = usize::from(inner.height);
    let caret_row = usize::from(layout.caret_row);
    let scroll = if caret_row >= visible {
        caret_row + 1 - visible
    } else {
        0
    };
    let lines: Vec<Line> = layout
        .rows
        .iter()
        .skip(scroll)
        .take(visible)
        .map(|row| {
            Line::from(Span::styled(
                prompt.text[row.start..row.end].to_owned(),
                fg(palette.accent, mode),
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
    if focused {
        let row = layout
            .caret_row
            .saturating_sub(u16::try_from(scroll).unwrap_or(u16::MAX))
            .min(inner.height.saturating_sub(1));
        let column = layout.caret_col.min(inner.width.saturating_sub(1));
        place_focused_cursor(frame, hardware, inner.x + column, inner.y + row);
    }
    let status_style = subagent_status_style(target_status, palette, mode);
    let dot = subagent_status_marker(target_status);
    let title_spans = vec![
        Span::styled(
            format!(" {dot} "),
            status_style.add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("message → {target_name}"),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" · {target_status} "), status_style),
    ];
    draw_inline_spans(
        frame,
        rect.x.saturating_add(1),
        rect.y,
        inner.width,
        &truncate_line_spans(title_spans, usize::from(inner.width)),
    );
    let hint = "enter send · alt+enter follow-up · shift+enter newline · esc cancel";
    let bottom_y = rect.y.saturating_add(rect.height.saturating_sub(1));
    draw_inline_text(
        frame,
        rect.x.saturating_add(1),
        bottom_y,
        inner.width,
        &truncate_to_width(hint, usize::from(inner.width)),
        fg(palette.dim, mode),
    );
}
