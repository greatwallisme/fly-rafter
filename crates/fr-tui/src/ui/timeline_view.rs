use super::{
    command_lines, display_width, fg, normalize_job_detail, refresh_stream_cache,
    refresh_timeline_cache, render_bottom_rows, render_scrollbar, render_scrolled_rows, tool_lines,
    truncate_line_spans, truncate_to_width, wrap_styled_line,
};
use crate::env::ColorMode;
use crate::input_layout;
use crate::model::Block as TimelineBlock;
use crate::model::Level;
use crate::model::Model;
use crate::model::TaskNotification;
use crate::render::markdown::MdColors;
use crate::render::markdown::render_markdown_with;
use crate::theme::Palette;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;

/// Paints the active screen selection over already-rendered base cells.
pub(super) fn apply_selection_highlight(frame: &mut Frame, model: &Model) {
    let Some(selection) = model.selection else {
        return;
    };
    if !model.selection_allowed() {
        return;
    }
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (start, end) = selection.ordered();
    let last_row = area.y + area.height - 1;
    let last_column = area.x + area.width - 1;
    let start_row = start.row.max(area.y).min(last_row);
    let end_row = end.row.max(area.y).min(last_row);
    for row in start_row..=end_row {
        let first = if row == start.row {
            start.column
        } else {
            area.x
        }
        .max(area.x)
        .min(last_column);
        let last = if row == end.row {
            end.column
        } else {
            last_column
        }
        .max(area.x)
        .min(last_column);
        if last < first {
            continue;
        }
        for column in first..=last {
            if let Some(cell) = frame.buffer_mut().cell_mut((column, row)) {
                let style = cell.style().add_modifier(Modifier::REVERSED);
                cell.set_style(style);
            }
        }
    }
}

/// True when the text contains a markdown link reference definition
/// (`[label]: target`). Definitions are cross-block state, so the streaming
/// cache cannot seal blocks independently once one appears; the caller
/// falls back to a full render for that answer.
pub(super) fn contains_reference_definition(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with('[') && trimmed.contains("]:")
    })
}

/// The markdown color vocabulary for one color mode.
pub(super) fn md_colors(palette: &Palette, mode: ColorMode) -> MdColors {
    if mode == ColorMode::None {
        MdColors {
            code: ratatui::style::Color::Reset,
            quote: ratatui::style::Color::Reset,
            accent: ratatui::style::Color::Reset,
        }
    } else {
        MdColors {
            code: palette.accent,
            quote: palette.dim,
            accent: palette.accent,
        }
    }
}

/// Renders the timeline band: the cached settled blocks plus the live
/// stream tail. Only blocks intersecting the viewport are cloned into a
/// Paragraph, so a frame costs one tail rebuild instead of a full
/// transcript re-render (the token-stream hot path).
#[expect(
    clippy::too_many_lines,
    reason = "the timeline renderer lays out cached blocks, stream tail, hit regions and scrollbar in one pass"
)]
pub(super) fn render_timeline(
    frame: &mut Frame,
    model: &mut Model,
    area: Rect,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) {
    // A running tool card renders a live duration and the 500ms blink
    // phase: its entry is keyed to that phase so the clock cannot rebuild
    // every frame, while settled blocks never touch the clock.
    let live_clock_bucket = now_ms.div_euclid(500);
    refresh_timeline_cache(model, area, palette, mode, now_ms, live_clock_bucket);
    let separator = !model.timeline_cache.blocks.is_empty();
    let stream_key = crate::model::StreamKey {
        text_len: model.stream.as_ref().map_or(0, |stream| stream.text.len()),
        reasoning_len: model
            .stream
            .as_ref()
            .map_or(0, |stream| stream.reasoning.len()),
        attempt_id: model
            .stream
            .as_ref()
            .map_or_else(String::new, |stream| stream.attempt_id.clone()),
        width: area.width,
        mode,
        show_reasoning: model.show_reasoning,
        separator,
    };
    // Reuse the cached tail when the stream did not advance (the running-clock
    // tick and scrolls do not touch it); otherwise extend it block by block
    // (bug.md R7: the full-tail re-parse is quadratic in answer length).
    refresh_stream_cache(model, area.width, palette, mode, separator, stream_key);
    let stream_height = model.stream_cache.height;
    let total = model
        .timeline_cache
        .total_height
        .saturating_add(stream_height);
    model.max_scroll = total.saturating_sub(usize::from(area.height));
    if model.follow {
        model.scroll = model.max_scroll;
    } else {
        model.scroll = model.scroll.min(model.max_scroll);
    }
    // Record the visible block rectangles so pointer clicks can toggle the
    // block under the pointer (not only the newest card).
    model.block_hits.clear();
    let viewport = usize::from(area.height);
    let view_start = model.scroll;
    let view_end = view_start.saturating_add(viewport);
    let mut block_offset = 0_usize;
    for entry in &model.timeline_cache.blocks {
        let start = block_offset;
        let end = block_offset.saturating_add(entry.height);
        block_offset = end;
        if entry.height == 0 || end <= view_start || start >= view_end {
            continue;
        }
        let visible_start = start.max(view_start);
        let visible_end = end.min(view_end);
        if visible_end <= visible_start {
            continue;
        }
        let y = area
            .y
            .saturating_add(u16::try_from(visible_start - view_start).unwrap_or(u16::MAX));
        let height = u16::try_from(visible_end - visible_start).unwrap_or(u16::MAX);
        model.block_hits.push(crate::model::BlockHit {
            block_index: entry.block_index,
            rect: crate::model::CellRect {
                x: area.x,
                y,
                width: area.width,
                height,
            },
        });
    }
    let mut skip = model.scroll;
    let mut y = area.y;
    let mut remaining = area.height;
    // Each rendered piece borrows its cached lines unless the active search
    // has matches in it (then an owning highlighted copy is rendered).
    let search_state = model
        .search
        .as_ref()
        .map(|state| (state.matches.clone(), state.selected));
    let stream_block = model.blocks.len();
    let blank = Line::default();
    let mut pieces: Vec<(std::borrow::Cow<'_, [Line<'static>]>, usize)> = Vec::new();
    for entry in &model.timeline_cache.blocks {
        let owned = search_state.as_ref().and_then(|(matches, selected)| {
            let any = matches.iter().any(|entry_match| {
                !entry_match.stream && entry_match.block_index == entry.block_index
            });
            any.then(|| {
                entry
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(line_index, line)| {
                        let ranges = search_ranges_for(
                            matches,
                            *selected,
                            entry.block_index,
                            false,
                            false,
                            line_index,
                        );
                        if ranges.is_empty() {
                            own_line(line)
                        } else {
                            highlight_search_line(line, &ranges, palette, mode)
                        }
                    })
                    .collect::<Vec<_>>()
            })
        });
        match owned {
            Some(lines) => pieces.push((std::borrow::Cow::Owned(lines), entry.height)),
            None => pieces.push((
                std::borrow::Cow::Borrowed(entry.lines.as_slice()),
                entry.height,
            )),
        }
    }
    let highlighted_stream = |reasoning: bool| -> Option<Vec<Line<'static>>> {
        let (matches, selected) = search_state.as_ref()?;
        let any = matches
            .iter()
            .any(|entry_match| entry_match.stream && entry_match.reasoning == reasoning);
        if !any {
            return None;
        }
        let lines = if reasoning {
            &model.stream_cache.reasoning_lines
        } else {
            &model.stream_cache.text_lines
        };
        Some(
            lines
                .iter()
                .enumerate()
                .map(|(line_index, line)| {
                    let ranges = search_ranges_for(
                        matches,
                        *selected,
                        stream_block,
                        true,
                        reasoning,
                        line_index,
                    );
                    if ranges.is_empty() {
                        own_line(line)
                    } else {
                        highlight_search_line(line, &ranges, palette, mode)
                    }
                })
                .collect(),
        )
    };
    if !model.stream_cache.reasoning_lines.is_empty() {
        let highlighted = highlighted_stream(true);
        let height = model.stream_cache.reasoning_height;
        match highlighted {
            Some(lines) => pieces.push((std::borrow::Cow::Owned(lines), height)),
            None => pieces.push((
                std::borrow::Cow::Borrowed(model.stream_cache.reasoning_lines.as_slice()),
                height,
            )),
        }
    }
    if !model.stream_cache.text_lines.is_empty() {
        if !model.stream_cache.reasoning_lines.is_empty() || separator {
            pieces.push((std::borrow::Cow::Borrowed(std::slice::from_ref(&blank)), 1));
        }
        let highlighted = highlighted_stream(false);
        let height = model.stream_cache.text_height;
        match highlighted {
            Some(lines) => pieces.push((std::borrow::Cow::Owned(lines), height)),
            None => pieces.push((
                std::borrow::Cow::Borrowed(model.stream_cache.text_lines.as_slice()),
                height,
            )),
        }
    }
    for (lines, height) in pieces {
        if remaining == 0 {
            break;
        }
        if skip >= height {
            skip -= height;
            continue;
        }
        let draw = (height - skip).min(usize::from(remaining));
        if draw == 0 {
            break;
        }
        let draw = u16::try_from(draw).unwrap_or(remaining);
        let target = Rect {
            x: area.x,
            y,
            width: area.width,
            height: draw,
        };
        if model.follow {
            render_bottom_rows(frame, lines.as_ref(), draw, target, area.width);
        } else {
            render_scrolled_rows(frame, lines.as_ref(), skip, target, area.width);
        }
        y = y.saturating_add(draw);
        remaining = remaining.saturating_sub(draw);
        skip = 0;
    }
    render_scrollbar(frame, area, model.scroll, total, palette, mode);
}

/// The styled lines of one settled block.
pub(super) fn block_lines(
    block_index: usize,
    block: &TimelineBlock,
    model: &Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) -> Vec<Line<'static>> {
    let mut lines = match block {
        TimelineBlock::User(text) => user_lines(text, palette, mode, width),
        TimelineBlock::Assistant(text) => markdown_lines(text, width, palette, mode),
        // The reasoning gate is render-time: toggling `/details
        // reasoning` re-triages already-settled blocks with no rebuild.
        TimelineBlock::Reasoning(text)
            if model
                .reasoning_overrides
                .get(&block_index)
                .copied()
                .unwrap_or(model.show_reasoning) =>
        {
            reasoning_markdown_lines(text, width, palette, mode)
        }
        TimelineBlock::Reasoning(_) => vec![Line::from(Span::styled(
            "Thinking...",
            reasoning_style(palette, mode),
        ))],
        TimelineBlock::Notice(notice) => {
            let color = match notice.level {
                Level::Info => palette.accent,
                Level::Warn => palette.warn,
                Level::Error => palette.error,
            };
            // Notices may be multi-line (the `/preset` roster lists one row
            // per preset); render each physical line so the separators are
            // not collapsed into a single run by the terminal.
            notice
                .text
                .lines()
                .map(|line| Line::from(Span::styled(line.to_owned(), fg(color, mode))))
                .collect()
        }
        TimelineBlock::Tool(card) => tool_lines(model, card, now_ms, palette, mode, width),
        TimelineBlock::Context(card) => context_lines(card, palette, mode),
        TimelineBlock::TaskNotification(notice) => {
            task_notification_lines(notice, width, palette, mode)
        }
        TimelineBlock::Command { name, done, .. } => {
            command_lines(name, done.as_ref(), palette, mode)
        }
        TimelineBlock::Compaction(text) => {
            vec![Line::from(Span::styled(
                text.clone(),
                fg(palette.dim, mode),
            ))]
        }
        TimelineBlock::Steer(text) => vec![Line::from(Span::styled(
            format!("Steer: {text}"),
            fg(palette.accent, mode),
        ))],
        TimelineBlock::IdeSummary(text) => vec![Line::from(Span::styled(
            format!("  {text}"),
            fg(palette.dim, mode),
        ))],
    };
    crate::render::sanitize_styled_lines(&mut lines);
    lines
}

/// Borrows a cached styled line for rendering/measuring without cloning
/// its span strings (a multi-hundred-KiB streaming line must not be copied
/// per frame). The cached line stays the owner; the borrow lives only for
/// the widget call.
pub(super) fn borrow_line<'a>(line: &'a Line<'_>) -> Line<'a> {
    let spans: Vec<Span<'a>> = line
        .spans
        .iter()
        .map(|span| Span::styled(span.content.as_ref(), span.style))
        .collect();
    let mut borrowed = Line::from(spans).style(line.style);
    if let Some(alignment) = line.alignment {
        borrowed = borrowed.alignment(alignment);
    }
    borrowed
}

/// Borrows a cached line slice for one `Paragraph` render or measure.
pub(super) fn borrow_lines<'a>(lines: &'a [Line<'_>]) -> Vec<Line<'a>> {
    lines.iter().map(borrow_line).collect()
}

/// Owns one styled line (for search-highlighted copies of cached lines).
pub(super) fn own_line(line: &Line<'_>) -> Line<'static> {
    let spans: Vec<Span<'static>> = line
        .spans
        .iter()
        .map(|span| Span::styled(span.content.to_string(), span.style))
        .collect();
    let mut owned = Line::from(spans).style(line.style);
    if let Some(alignment) = line.alignment {
        owned = owned.alignment(alignment);
    }
    owned
}

/// The search ranges for one rendered logical line.
pub(super) fn search_ranges_for(
    matches: &[crate::search::SearchMatch],
    selected: usize,
    block_index: usize,
    stream: bool,
    reasoning: bool,
    line_index: usize,
) -> Vec<(usize, usize, bool)> {
    matches
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.block_index == block_index
                && entry.stream == stream
                && (!stream || entry.reasoning == reasoning)
                && entry.line_index == line_index
        })
        .map(|(index, entry)| (entry.start, entry.end, index == selected))
        .collect()
}

/// Highlight style for non-selected search matches.
pub(super) fn search_match_style(palette: &Palette, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::new()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    }
}

/// Highlight style for the selected search match.
pub(super) fn search_current_style(palette: &Palette, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::new()
            .fg(ratatui::style::Color::Black)
            .bg(palette.warn)
            .add_modifier(Modifier::BOLD)
    }
}

/// Splits one rendered line at the search-match byte ranges and applies the
/// match styles, preserving every non-matched span's style.
pub(super) fn highlight_search_line(
    line: &Line<'_>,
    ranges: &[(usize, usize, bool)],
    palette: &Palette,
    mode: ColorMode,
) -> Line<'static> {
    let match_style = search_match_style(palette, mode);
    let current_style = search_current_style(palette, mode);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut offset = 0_usize;
    for span in &line.spans {
        let content = span.content.as_ref();
        let len = content.len();
        let span_start = offset;
        let span_end = offset.saturating_add(len);
        offset = span_end;
        if len == 0 {
            continue;
        }
        let mut cuts = vec![0_usize, len];
        for &(start, end, _) in ranges {
            if end <= span_start || start >= span_end {
                continue;
            }
            let a = start.saturating_sub(span_start).min(len);
            let b = end.saturating_sub(span_start).min(len);
            if content.is_char_boundary(a) {
                cuts.push(a);
            }
            if content.is_char_boundary(b) {
                cuts.push(b);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a == b {
                continue;
            }
            let abs_start = span_start.saturating_add(a);
            let abs_end = span_start.saturating_add(b);
            let matched = ranges
                .iter()
                .find(|&&(start, end, _)| abs_start >= start && abs_end <= end);
            let style = match matched {
                Some(&(_, _, current)) => {
                    span.style
                        .patch(if current { current_style } else { match_style })
                }
                None => span.style,
            };
            spans.push(Span::styled(content[a..b].to_owned(), style));
        }
    }
    let mut out = Line::from(spans).style(line.style);
    if let Some(alignment) = line.alignment {
        out = out.alignment(alignment);
    }
    out
}

/// A user block: Markdown rendered over the user background with the `› `
/// gutter, wrapped rows padded to the full band width, and attachment
/// placeholders decorated as cards (G-14/G-15).
pub(super) fn user_lines(
    text: &str,
    palette: &Palette,
    mode: ColorMode,
    width: u16,
) -> Vec<Line<'static>> {
    let total_width = usize::from(width).max(1);
    let content_width = total_width.saturating_sub(2).max(1);
    let content_u16 = u16::try_from(content_width).unwrap_or(u16::MAX);
    let rendered = render_markdown_with(text, md_colors(palette, mode), content_u16);
    let style = if mode == ColorMode::None {
        Style::default()
    } else {
        Style::new().bg(palette.user_bg)
    };
    let prefix_style = if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::new()
            .bg(palette.user_bg)
            .add_modifier(Modifier::BOLD)
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut first = true;
    for line in &rendered.lines {
        for row in wrap_styled_line(line, content_width) {
            let prefix = if first { "› " } else { "  " };
            first = false;
            let mut spans = vec![Span::styled(prefix.to_owned(), prefix_style)];
            let mut used = 2_usize;
            for mut span in row {
                span.style = style.patch(span.style);
                used += display_width(&span.content);
                spans.push(span);
            }
            if mode != ColorMode::None && used < total_width {
                spans.push(Span::styled(" ".repeat(total_width - used), style));
            }
            lines.push(Line::from(spans));
        }
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled("› ".to_owned(), prefix_style)));
    }
    decorate_attachment_lines(lines, palette, mode)
}

/// Context-card lines (the dsh historical TUI `ContextCardComponent`
/// treatment: one dim `Context · <label>` header; the body joins it as
/// dim prose when expanded via the shared Ctrl+O toggle).
pub(super) fn context_lines(
    card: &crate::model::ContextCard,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::styled(
        format!("Context · {}", card.label),
        fg(palette.dim, mode),
    ))];
    if card.expanded {
        lines.extend(
            card.text
                .lines()
                .map(|line| Line::from(Span::styled(line.to_owned(), fg(palette.dim, mode)))),
        );
    }
    lines
}

/// Renders one job-completion notice as the frozen 2-line task card.
pub(super) fn task_notification_lines(
    notice: &TaskNotification,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let (word, marker, status_color) = match notice.status.as_str() {
        "failed" => ("failed", "✕", palette.error),
        "killed" => ("killed", "■", palette.warn),
        _ => ("completed", "✓", palette.ok),
    };
    let duration = notice.duration_ms.map(|ms| {
        let secs = ms / 1000;
        if secs >= 60 {
            format!("{}m", secs / 60)
        } else {
            format!("{secs}s")
        }
    });
    let detail = notice.detail.as_deref().map(normalize_job_detail);
    let mut head = vec![Span::styled(
        format!("{marker} Task {word}"),
        fg(status_color, mode).add_modifier(Modifier::BOLD),
    )];
    head.push(Span::styled(
        format!(" · {}", notice.kind),
        fg(palette.dim, mode),
    ));
    if !notice.label.trim().is_empty() {
        head.push(Span::styled(
            format!(" \"{}\"", notice.label),
            fg(palette.footer, mode),
        ));
    }
    if let Some(duration) = duration {
        head.push(Span::styled(
            format!(" · {duration}"),
            fg(palette.dim, mode),
        ));
    }
    if let Some(detail) = detail {
        head.push(Span::styled(format!(" · {detail}"), fg(palette.dim, mode)));
    }
    let mut lines = vec![Line::from(truncate_line_spans(head, usize::from(width)))];
    let mut second = String::from("  ctrl+o expand");
    if let Some(id) = notice.id.as_deref() {
        second.push_str(" · /jobs show ");
        second.push_str(id);
    }
    lines.push(Line::from(Span::styled(
        truncate_to_width(&second, usize::from(width)),
        fg(palette.dim, mode),
    )));
    if notice.expanded {
        for raw in notice.text.lines() {
            for part in input_layout::wrap_line(raw, width.max(1)) {
                lines.push(Line::from(Span::styled(part, fg(palette.dim, mode))));
            }
        }
    }
    lines
}

/// Markdown-styled lines (the ported renderer, table holdback included).
pub(super) fn markdown_lines(
    text: &str,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    decorate_attachment_lines(
        render_markdown_with(text, md_colors(palette, mode), width).lines,
        palette,
        mode,
    )
}

/// Turns `[image: ...]` / `[file: ...]` placeholder lines into a visibly
/// distinct metadata card row (an inline graphic protocol is not required).
pub(super) fn decorate_attachment_lines(
    lines: Vec<Line<'static>>,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .map(|line| {
            let plain: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            let trimmed = plain.trim();
            let candidate = trimmed.strip_prefix("› ").unwrap_or(trimmed).trim_start();
            if candidate.starts_with("[image:") || candidate.starts_with("[file:") {
                let color = if candidate.starts_with("[image:") {
                    palette.accent
                } else {
                    palette.dim
                };
                let close = candidate
                    .find(']')
                    .map_or(candidate.len(), |index| index + 1);
                let (tag, metadata) = candidate.split_at(close);
                let mut spans = vec![Span::styled(
                    format!("▣ {tag}"),
                    fg(color, mode).add_modifier(Modifier::BOLD),
                )];
                let metadata = metadata.trim();
                if !metadata.is_empty() {
                    spans.push(Span::styled(format!(" {metadata}"), fg(palette.dim, mode)));
                }
                Line::from(spans)
            } else {
                line
            }
        })
        .collect()
}

/// The one style every reasoning line carries.
pub(super) fn reasoning_style(palette: &Palette, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::ITALIC)
    } else {
        fg(palette.dim, mode).add_modifier(Modifier::ITALIC)
    }
}

/// Reasoning lines: one dim-italic `Reasoning` header followed by the
/// dim-italic body (the streaming cache's incremental renderer).
#[cfg(test)]
pub(super) fn reasoning_lines(
    text: &str,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let style = reasoning_style(palette, mode);
    let mut lines = vec![Line::from(Span::styled("Reasoning", style))];
    lines.extend(
        text.lines()
            .map(|line| Line::from(Span::styled(line.to_owned(), style))),
    );
    lines
}

/// Settled reasoning lines rendered through the Markdown renderer in the
/// dim-italic thinking style (pi thinking blocks render through Markdown).
/// Hidden blocks render a clickable `Thinking...` label instead of vanishing
/// (G-13).
pub(super) fn reasoning_markdown_lines(
    text: &str,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let style = reasoning_style(palette, mode);
    let mut lines = vec![Line::from(Span::styled("Reasoning", style))];
    let colors = if mode == ColorMode::None {
        MdColors {
            code: ratatui::style::Color::Reset,
            quote: ratatui::style::Color::Reset,
            accent: ratatui::style::Color::Reset,
        }
    } else {
        MdColors {
            code: palette.dim,
            quote: palette.dim,
            accent: palette.dim,
        }
    };
    let mut body = render_markdown_with(text, colors, width.max(1)).lines;
    for line in &mut body {
        line.style = line.style.add_modifier(Modifier::ITALIC);
        for span in &mut line.spans {
            span.style = span.style.add_modifier(Modifier::ITALIC);
        }
    }
    lines.extend(body);
    lines
}
