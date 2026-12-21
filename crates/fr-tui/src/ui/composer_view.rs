use super::{fg, format_activity_duration, format_elapsed, truncate_to_width};
use crate::env::ColorMode;
use crate::model::Block as TimelineBlock;
use crate::model::Model;
use crate::model::QueueMode;
use crate::theme::Palette;
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;

/// Splits a completion label into base/matched spans for the fuzzy query's
/// matched characters (case-insensitive subsequence), keeping unmatched text
/// in the base style.
pub(super) fn completion_label_spans(
    text: &str,
    filter: &str,
    base: Style,
    matched: Style,
) -> Vec<Span<'static>> {
    let query: Vec<char> = filter.chars().flat_map(char::to_lowercase).collect();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut query_index = 0_usize;
    let mut current = String::new();
    let mut current_matched = false;
    for ch in text.chars() {
        let is_match =
            query_index < query.len() && ch.to_lowercase().next() == Some(query[query_index]);
        if is_match {
            query_index += 1;
        }
        if is_match != current_matched && !current.is_empty() {
            spans.push(Span::styled(
                std::mem::take(&mut current),
                if current_matched { matched } else { base },
            ));
        }
        current_matched = is_match;
        current.push(ch);
    }
    if !current.is_empty() {
        spans.push(Span::styled(
            current,
            if current_matched { matched } else { base },
        ));
    }
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

/// One input visual row's styled spans: a leading `/command` and `@mention`
/// tokens get distinct visual weight while ordinary text stays in the accent
/// colour.
pub(super) fn input_row_spans(
    text: &str,
    first_row: bool,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Span<'static>> {
    let base = fg(palette.accent, mode);
    let mut ranges: Vec<(usize, usize, Style)> = Vec::new();
    if first_row && text.starts_with('/') {
        let end = text
            .char_indices()
            .find(|(_, ch)| ch.is_whitespace())
            .map_or(text.len(), |(index, _)| index);
        if end > 0 {
            ranges.push((
                0,
                end,
                fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            ));
        }
    }
    for mention in crate::complete::mentions_in(text) {
        ranges.push((
            mention.start,
            mention.end,
            fg(palette.ok, mode).add_modifier(Modifier::BOLD),
        ));
    }
    ranges.sort_by_key(|&(start, _, _)| start);
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    for (start, end, style) in ranges {
        if start < cursor || end <= start || end > text.len() {
            continue;
        }
        if start > cursor {
            spans.push(Span::styled(text[cursor..start].to_owned(), base));
        }
        spans.push(Span::styled(text[start..end].to_owned(), style));
        cursor = end;
    }
    if cursor < text.len() {
        spans.push(Span::styled(text[cursor..].to_owned(), base));
    }
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

/// One composer row's spans with the optional display-only IDE pill prefix.
///
/// The pill occupies the leading cells of the first row(s) in a dim style;
/// the input text keeps the normal row highlighting and is never altered by
/// the prefix.
pub(super) fn composer_row_spans(
    composer: &crate::input_layout::ComposerLayout,
    row: crate::input_layout::VisualRow,
    first_row: bool,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Span<'static>> {
    let display = &composer.display;
    if composer.prefix_len == 0 {
        return input_row_spans(&display[row.start..row.end], first_row, palette, mode);
    }
    let pill_style = fg(palette.dim, mode);
    if row.end <= composer.prefix_len {
        return vec![Span::styled(
            display[row.start..row.end].to_owned(),
            pill_style,
        )];
    }
    if row.start < composer.prefix_len {
        let mut spans = vec![Span::styled(
            display[row.start..composer.prefix_len].to_owned(),
            pill_style,
        )];
        spans.extend(input_row_spans(
            &display[composer.prefix_len..row.end],
            first_row,
            palette,
            mode,
        ));
        return spans;
    }
    input_row_spans(
        &display[row.start..row.end],
        row.start == composer.prefix_len,
        palette,
        mode,
    )
}

/// The pending-queue band's visible row count (up to four rows, an overflow
/// summary row, and the restore hint row).
pub(super) fn queue_band_rows(model: &Model) -> usize {
    if model.queue.is_empty() {
        return 0;
    }
    let shown = model.queue.len().min(4);
    shown + usize::from(model.queue.len() > 4) + 1
}

/// The pending queue rows: per-item `Steering:` / `Follow-up:` labels with
/// full-text previews, overflow count, and the Alt+Up restore hint.
pub(super) fn queue_band_lines(
    model: &Model,
    width: usize,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for queued in model.queue.iter().take(4) {
        let preview_source = if queued.full_text.is_empty() {
            queued.text.as_str()
        } else {
            queued.full_text.as_str()
        };
        let preview = preview_source
            .lines()
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" | ");
        let claimed = if queued.claimed { " (claimed)" } else { "" };
        let text = format!("{}: {preview}{claimed}", queued.mode.label());
        let color = if queued.claimed {
            palette.dim
        } else {
            match queued.mode {
                QueueMode::Steer => palette.accent,
                QueueMode::FollowUp => palette.warn,
            }
        };
        lines.push(Line::from(Span::styled(
            truncate_to_width(&text, width),
            fg(color, mode),
        )));
    }
    let hidden = model.queue.len().saturating_sub(4);
    if hidden > 0 {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&format!("… +{hidden} more queued"), width),
            fg(palette.dim, mode),
        )));
    }
    let hint = if model.queue.iter().any(|queued| !queued.claimed) {
        "↳ Alt+Up to edit all queued messages"
    } else {
        "↳ queued messages are being processed"
    };
    lines.push(Line::from(Span::styled(
        truncate_to_width(hint, width),
        fg(palette.dim, mode),
    )));
    lines
}

/// The spinner frame for the current 100ms animation tick.
pub(super) fn spinner_frame(now_ms: i64) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let frame_count = i64::try_from(FRAMES.len()).unwrap_or(10);
    let tick = now_ms.div_euclid(100).rem_euclid(frame_count);
    let index = usize::try_from(tick).unwrap_or(0).min(FRAMES.len() - 1);
    FRAMES[index]
}

/// Formats the active retry wait with its countdown and cancel hint.
pub(super) fn retry_status_text(
    retry: crate::model::RetryStatus,
    now_ms: i64,
    spinner: &str,
) -> String {
    let remaining =
        u64::try_from(retry.retry_at_ms.saturating_sub(now_ms).max(0)).unwrap_or(u64::MAX);
    let seconds = remaining.saturating_add(999) / 1_000;
    let attempt = retry.max.map_or_else(
        || format!("Retrying ({})", retry.attempt),
        |max| format!("Retrying ({}/{max})", retry.attempt),
    );
    format!("{spinner} {attempt} in {seconds}s... (esc to cancel)")
}

/// The non-retry activity text: compaction, working tool, exit hint or idle.
pub(super) fn activity_base_text(model: &Model, now_ms: i64, spinner: &str) -> String {
    let elapsed = model.activity_elapsed_ms(now_ms).unwrap_or(0);
    if model.compacting {
        model.compaction_reason.as_ref().map_or_else(
            || {
                format!(
                    "{spinner} compacting · {}",
                    format_activity_duration(elapsed)
                )
            },
            |reason| {
                format!(
                    "{spinner} compacting · {reason} · {}",
                    format_activity_duration(elapsed)
                )
            },
        )
    } else if model.running {
        let detail = model.blocks.iter().rev().find_map(|block| {
            let TimelineBlock::Tool(card) = block else {
                return None;
            };
            if card.finished_ms.is_some() || card.started_ms.is_none() {
                return None;
            }
            let started = card.started_ms.unwrap_or(card.created_ms);
            let tool_elapsed =
                u64::try_from(now_ms.saturating_sub(started).max(0)).unwrap_or(u64::MAX);
            Some(format!("{} · {}", card.name, format_elapsed(tool_elapsed)))
        });
        detail.map_or_else(
            || format!("{spinner} running · {}", format_activity_duration(elapsed)),
            |detail| {
                format!(
                    "{spinner} running · {} · {detail}",
                    format_activity_duration(elapsed)
                )
            },
        )
    } else if model.exit_armed {
        "· idle · press Ctrl+C again to exit".to_owned()
    } else {
        "· idle".to_owned()
    }
}

/// The whole activity/status text embedded in the composer's top border:
/// retry countdown, compaction, working tool, exit hint and idle marker,
/// plus the scrolled-up and reasoning-hidden cues.
pub(super) fn activity_text(model: &Model, now_ms: i64) -> String {
    let spinner = spinner_frame(now_ms);
    let mut text = model.retry.map_or_else(
        || activity_base_text(model, now_ms, spinner),
        |retry| retry_status_text(retry, now_ms, spinner),
    );
    if !model.follow {
        text.push_str(" · scrolled up · PageDown to follow");
    }
    if !model.show_reasoning {
        text.push_str(" · reasoning hidden (/details reasoning on)");
    }
    text
}
