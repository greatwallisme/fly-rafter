use super::{borrow_line, borrow_lines};
use crate::env::ColorMode;
use crate::input_layout;
use crate::model::CellRect;
use crate::theme::Palette;
use ratatui::Frame;
use ratatui::layout::Position;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use ratatui::widgets::Wrap;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Bold accent style for a selected row.
pub(super) fn selected_style(selected: bool, palette: &Palette, mode: ColorMode) -> Style {
    if selected {
        fg(palette.accent, mode).add_modifier(Modifier::BOLD)
    } else {
        fg(palette.dim, mode)
    }
}

/// One styled text fragment.
pub(super) fn fg(palette_color: ratatui::style::Color, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default()
    } else {
        Style::new().fg(palette_color)
    }
}

/// Display cells of one text fragment.
pub(super) fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Truncates `text` to at most `width` cells, reserving one cell for `…`.
pub fn truncate_to_width(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let limit = width.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0_usize;
    for ch in text.chars() {
        let cells = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cells > limit {
            break;
        }
        out.push(ch);
        used += cells;
    }
    out.push('…');
    out
}

/// Builds one composer rule line, optionally embedding a hidden-row hint
/// (`↑ N more` / `↓ N more`) at the left like pi's editor borders.
pub(super) fn rule_with_hint(width: usize, hint: Option<&str>) -> String {
    let Some(hint) = hint else {
        return "─".repeat(width);
    };
    if width == 0 {
        return String::new();
    }
    let prefix = format!("── {hint} ");
    let prefix_width = display_width(&prefix);
    if prefix_width >= width {
        truncate_to_width(&prefix, width)
    } else {
        format!("{prefix}{}", "─".repeat(width - prefix_width))
    }
}

/// Places the focused input caret.
///
/// The hardware cursor position is always reported (pi's `CURSOR_MARKER`
/// rule): even when the terminal cursor stays hidden and a reverse-video
/// block is drawn instead, terminals that anchor IME preedit and candidate
/// windows to the cursor need the real caret cell. `ui_loop` re-hides the
/// cursor after the frame when `show-hardware-cursor` is false.
pub(super) fn place_focused_cursor(frame: &mut Frame, hardware: bool, x: u16, y: u16) {
    frame.set_cursor_position(Position::new(x, y));
    if !hardware && let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
        cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
    }
}

/// Converts a ratatui rectangle into the model's plain cell rectangle.
pub(super) const fn cell(rect: Rect) -> CellRect {
    CellRect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

/// The rectangle inside a one-cell border.
pub(super) const fn bordered_inner(rect: Rect) -> Rect {
    Rect {
        x: rect.x.saturating_add(1),
        y: rect.y.saturating_add(1),
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(2),
    }
}

/// Centers a clipped rectangle inside the frame.
pub(super) fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

/// A centered card rectangle whose height follows the content, clamped to
/// the terminal and a preferred minimum/maximum (the shared overlay/list
/// geometry helper, G-09).
pub(super) fn adaptive_overlay_rect(
    area: Rect,
    min_width: u16,
    max_width: u16,
    desired_outer_height: u16,
    min_height: u16,
    max_height: u16,
) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area
        .width
        .saturating_sub(4)
        .clamp(min_width.min(area.width).max(1), max_width)
        .min(area.width);
    let available = area.height.saturating_sub(4).max(1).min(area.height);
    let height = desired_outer_height
        .clamp(min_height, max_height)
        .min(available);
    centered_rect(area, width, height)
}

/// The picker overlay's content-adaptive outer rectangle.
pub(super) fn picker_overlay_rect(area: Rect, row_count: usize) -> Rect {
    let visible_rows = if row_count == 0 { 1 } else { row_count.min(10) };
    let body_lines = if row_count == 0 {
        1
    } else {
        u16::try_from(visible_rows.saturating_mul(2)).unwrap_or(u16::MAX)
    };
    let desired_inner = 1u16.saturating_add(body_lines).saturating_add(1);
    adaptive_overlay_rect(area, 24, 100, desired_inner.saturating_add(2), 6, 24)
}

/// The approval card's outer rectangle.
pub(super) fn approval_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(20, 90).min(area.width);
    let height = area.height.saturating_sub(4).clamp(8, 20).min(area.height);
    centered_rect(area, width, height)
}

/// The question dialog's adaptive centered card rectangle (G-09: no
/// longer clears the whole transcript; long content scrolls inside).
pub(super) fn question_overlay_rect(area: Rect) -> Rect {
    adaptive_overlay_rect(area, 36, 100, 20, 10, 24)
}

/// The credential prompt's outer rectangle.
pub(super) fn secret_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(24, 72).min(area.width);
    let height = 7.min(area.height);
    centered_rect(area, width, height)
}

/// The shared read-only preview overlay rectangle: centered floating card
/// with a bounded size instead of clearing the whole terminal.
pub(super) fn preview_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(20, 100).min(area.width);
    let height = area.height.saturating_sub(4).clamp(8, 28).min(area.height);
    centered_rect(area, width, height)
}

/// Draws a one-column vertical scrollbar over the right edge of `body`.
pub(super) fn render_scrollbar(
    frame: &mut Frame,
    body: Rect,
    scroll: usize,
    total: usize,
    palette: &Palette,
    mode: ColorMode,
) {
    let height = usize::from(body.height);
    if height == 0 || body.width == 0 || total <= height {
        return;
    }
    let max_scroll = total.saturating_sub(height);
    let thumb_len =
        ((height.saturating_mul(height)).saturating_add(total - 1) / total).clamp(1, height);
    let thumb_start = scroll
        .min(max_scroll)
        .saturating_mul(height.saturating_sub(thumb_len))
        / max_scroll;
    let column = body.x + body.width.saturating_sub(1);
    for row in 0..height {
        let is_thumb = row >= thumb_start && row < thumb_start + thumb_len;
        let (symbol, color) = if is_thumb {
            ("█", palette.accent)
        } else {
            ("│", palette.dim)
        };
        // The scrollbar rides the timeline's last column; an explicit bg
        // reset keeps the tool card background underneath from bleeding
        // through the transparent track cell.
        let style = if mode == ColorMode::None {
            Style::reset()
        } else {
            Style::reset().fg(color)
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(symbol, style))),
            Rect {
                x: column,
                y: body.y + u16::try_from(row).unwrap_or(u16::MAX),
                width: 1,
                height: 1,
            },
        );
    }
}

/// The wrapped height of one line set at `width` (the renderer's own
/// wrap measure, so heights and rendering cannot drift).
pub fn wrapped_height(lines: &[Line<'_>], width: u16) -> usize {
    if lines.is_empty() {
        return 0;
    }
    Paragraph::new(borrow_lines(lines))
        .wrap(Wrap { trim: false })
        .line_count(width)
}

/// Grapheme count of one logical line (style spans summed).
pub(super) fn line_grapheme_count(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| span.content.graphemes(true).count())
        .sum()
}

/// One logical line with its first `skip` graphemes removed, borrowing the
/// remaining span text from the cached line.
pub(super) fn slice_line_from_grapheme<'a>(line: &'a Line<'_>, skip: usize) -> Line<'a> {
    let mut remaining = skip;
    let mut spans = Vec::with_capacity(line.spans.len());
    for span in &line.spans {
        let text: &'a str = span.content.as_ref();
        if remaining == 0 {
            spans.push(Span::styled(text, span.style));
            continue;
        }
        let mut offset = 0_usize;
        let mut count = 0_usize;
        for grapheme in text.graphemes(true) {
            if count == remaining {
                break;
            }
            offset += grapheme.len();
            count += 1;
        }
        if count < remaining {
            remaining -= count;
            continue;
        }
        remaining = 0;
        if offset < text.len() {
            spans.push(Span::styled(&text[offset..], span.style));
        }
    }
    let mut sliced = Line::from(spans).style(line.style);
    if let Some(alignment) = line.alignment {
        sliced = sliced.alignment(alignment);
    }
    sliced
}

/// Cuts one logical line so its first rendered row starts at wrapped row
/// `skip`. Returns the borrowed suffix and the residual row offset inside it
/// (bounded by one grapheme's wrap delta, hence representable as `u16`).
/// This is the escape hatch for a single logical line that wraps past the
/// `u16` Paragraph scroll ceiling.
pub(super) fn slice_line_rows_from_top<'a>(
    line: &'a Line<'_>,
    width: u16,
    skip: usize,
) -> (Line<'a>, u16) {
    if let Ok(scroll) = u16::try_from(skip) {
        return (borrow_line(line), scroll);
    }
    let total = wrapped_height(std::slice::from_ref(line), width);
    let target = total.saturating_sub(skip);
    if target == 0 {
        return (Line::default(), 0);
    }
    // First grapheme boundary whose suffix wraps into at most `target`
    // rows: that boundary is where the original line's last `target` rows
    // begin, before any re-wrap shift from starting mid-row.
    let mut lo = 0_usize;
    let mut hi = line_grapheme_count(line);
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        let suffix = slice_line_from_grapheme(line, mid);
        let height = wrapped_height(std::slice::from_ref(&suffix), width);
        if height <= target {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let suffix = slice_line_from_grapheme(line, hi);
    let height = wrapped_height(std::slice::from_ref(&suffix), width);
    if height < target && hi > 0 {
        // One grapheme removal skipped a row; keep the previous boundary
        // and scroll the excess so the row count still matches.
        let previous = slice_line_from_grapheme(line, hi - 1);
        let previous_height = wrapped_height(std::slice::from_ref(&previous), width);
        let scroll = previous_height.saturating_sub(target);
        return (previous, u16::try_from(scroll).unwrap_or(u16::MAX));
    }
    (suffix, 0)
}

/// Renders one non-follow block starting at wrapped `skip` rows. Paragraph
/// takes a `u16` scroll offset, so a block taller than 65,535 rows (or a
/// single logical line wrapping that far) would otherwise stick at the u16
/// ceiling; locate the first visible logical line first and slice within it.
pub(super) fn render_scrolled_rows(
    frame: &mut Frame,
    lines: &[Line<'static>],
    skip: usize,
    area: Rect,
    width: u16,
) {
    if let Ok(scroll) = u16::try_from(skip) {
        let paragraph = Paragraph::new(borrow_lines(lines))
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0));
        frame.render_widget(paragraph, area);
        return;
    }
    let mut start = 0;
    let mut remaining = skip;
    while start < lines.len() {
        let height = wrapped_height(std::slice::from_ref(&lines[start]), width);
        if remaining < height {
            break;
        }
        remaining = remaining.saturating_sub(height);
        start += 1;
    }
    let Some(visible_lines) = lines.get(start..) else {
        return;
    };
    if let Ok(scroll) = u16::try_from(remaining) {
        let paragraph = Paragraph::new(borrow_lines(visible_lines))
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0));
        frame.render_widget(paragraph, area);
        return;
    }
    let (sliced, scroll) = slice_line_rows_from_top(&lines[start], width, remaining);
    let mut visible = Vec::with_capacity(visible_lines.len());
    visible.push(sliced);
    visible.extend(borrow_lines(&visible_lines[1..]));
    let paragraph = Paragraph::new(visible)
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(paragraph, area);
}

/// Renders only the bottom `rows` rows of one line set (the follow-mode
/// stream tail). Each logical line is at least one wrapped row, so the last
/// `rows` logical lines always cover the viewport: one batch wrap measure
/// replaces the per-line `line_count` loop (which made every streaming frame
/// pay dozens of tiny Paragraph layouts). If a degenerate line wraps to zero
/// rows, widen the suffix until it covers `rows` or reaches the start.
pub(super) fn render_bottom_rows(
    frame: &mut Frame,
    lines: &[Line<'static>],
    rows: u16,
    area: Rect,
    width: u16,
) {
    if rows == 0 || lines.is_empty() {
        return;
    }
    let wanted = usize::from(rows);
    let mut count = wanted.min(lines.len());
    loop {
        let start = lines.len() - count;
        let suffix = &lines[start..];
        let height = wrapped_height(suffix, width);
        if height >= wanted || start == 0 {
            let local_scroll = height.saturating_sub(wanted);
            if local_scroll > usize::from(u16::MAX) {
                // One logical line wraps past the Paragraph scroll ceiling:
                // locate it and slice its suffix so the bottom rows render.
                let mut index = 0;
                let mut remaining = local_scroll;
                while index < suffix.len() {
                    let line_height = wrapped_height(std::slice::from_ref(&suffix[index]), width);
                    if remaining < line_height {
                        break;
                    }
                    remaining = remaining.saturating_sub(line_height);
                    index += 1;
                }
                if index < suffix.len() {
                    let (sliced, scroll) =
                        slice_line_rows_from_top(&suffix[index], width, remaining);
                    let mut visible = Vec::with_capacity(suffix.len() - index);
                    visible.push(sliced);
                    visible.extend(borrow_lines(&suffix[index + 1..]));
                    let paragraph = Paragraph::new(visible)
                        .wrap(Wrap { trim: false })
                        .scroll((scroll, 0));
                    frame.render_widget(paragraph, area);
                    return;
                }
            }
            let visible = borrow_lines(suffix);
            let paragraph = Paragraph::new(visible)
                .wrap(Wrap { trim: false })
                .scroll((u16::try_from(local_scroll).unwrap_or(u16::MAX), 0));
            frame.render_widget(paragraph, area);
            return;
        }
        let next = count.saturating_mul(2).max(count.saturating_add(1));
        count = next.min(lines.len());
    }
}

/// Wraps one styled markdown line into visual rows at `width` display
/// cells, preserving every span's style.
pub(super) fn wrap_styled_line(line: &Line<'static>, width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut column = 0_usize;
    for span in &line.spans {
        let mut chunk = String::new();
        let chunk_style = span.style;
        for grapheme in span.content.as_ref().graphemes(true) {
            let cells = display_width(grapheme);
            if column > 0 && column + cells > width {
                if !chunk.is_empty()
                    && let Some(row) = rows.last_mut()
                {
                    row.push(Span::styled(std::mem::take(&mut chunk), chunk_style));
                }
                rows.push(Vec::new());
                column = 0;
            }
            chunk.push_str(grapheme);
            column += cells;
        }
        if !chunk.is_empty()
            && let Some(row) = rows.last_mut()
        {
            row.push(Span::styled(chunk, chunk_style));
        }
    }
    rows
}

/// The elapsed formatter (`870ms`/`1.5s`).
#[must_use]
pub fn format_elapsed(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!(
            "{:.1}s",
            f64::from(u32::try_from(ms).unwrap_or(u32::MAX)) / 1000.0
        )
    }
}

/// Finds the nearest char boundary at or before `max_bytes`.
pub(super) fn split_boundary(text: &str, max_bytes: usize) -> usize {
    let mut index = max_bytes.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// The footer status for a scrollable preview: visible line range and
/// distance to the bottom as a percentage.
pub(super) fn scroll_status(scroll: usize, total: usize, height: usize) -> String {
    if total == 0 || height == 0 {
        return "0/0".to_owned();
    }
    let first = scroll.min(total - 1) + 1;
    let last = scroll.saturating_add(height).min(total);
    let percent = if total <= height {
        100
    } else {
        (scroll.saturating_mul(100) / (total - height)).min(100)
    };
    format!("{first}-{last}/{total} {percent}%")
}

/// Wraps plain preview lines to the card width in the dim voice.
pub(super) fn wrapped_plain_preview(
    lines: &[String],
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    input_layout::wrap_lines(lines, width.max(1))
        .into_iter()
        .map(|line| Line::from(Span::styled(line, fg(palette.dim, mode))))
        .collect()
}

/// The visible window of the picker filter and the caret's display column
/// inside it. The window scrolls horizontally so the caret stays visible.
pub(super) fn filter_window(filter: &str, caret: usize, room: usize) -> (String, usize) {
    if room == 0 {
        return (String::new(), 0);
    }
    let mut caret = caret.min(filter.len());
    while caret > 0 && !filter.is_char_boundary(caret) {
        caret -= 1;
    }
    if display_width(filter) <= room {
        return (filter.to_owned(), display_width(&filter[..caret]));
    }
    let mut boundaries: Vec<usize> = filter.char_indices().map(|(index, _)| index).collect();
    boundaries.push(filter.len());
    let allowed = room.saturating_sub(1);
    let start = boundaries
        .iter()
        .copied()
        .filter(|&boundary| boundary <= caret)
        .find(|&boundary| display_width(&filter[boundary..caret]) <= allowed)
        .unwrap_or(caret);
    let mut shown = String::new();
    let mut used = 0_usize;
    for ch in filter[start..].chars() {
        let cells = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cells > room {
            break;
        }
        shown.push(ch);
        used += cells;
    }
    (shown, display_width(&filter[start..caret]))
}

/// The transcript search overlay's outer rectangle.
pub(super) fn search_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(20, 80).min(area.width);
    let height = area.height.saturating_sub(4).clamp(6, 16).min(area.height);
    centered_rect(area, width, height)
}

/// A snippet window around one match: the full match stays visible when it
/// fits, with optional context before and after.
pub(super) fn search_snippet(
    line: &str,
    start: usize,
    end: usize,
    width: usize,
) -> (String, String, String) {
    let width = width.max(1);
    let matched = line.get(start..end).unwrap_or("").to_owned();
    let match_width = display_width(&matched);
    if match_width >= width {
        return (
            String::new(),
            truncate_to_width(&matched, width),
            String::new(),
        );
    }
    let mut window_start = start;
    while window_start > 0 {
        let previous = line[..window_start]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index);
        if display_width(&line[previous..end]) > width {
            break;
        }
        window_start = previous;
    }
    let before = line[window_start..start].to_owned();
    let mut used = display_width(&before).saturating_add(match_width);
    let mut after = String::new();
    for ch in line[end..].chars() {
        let cells = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used.saturating_add(cells) > width {
            break;
        }
        after.push(ch);
        used += cells;
    }
    (before, matched, after)
}
