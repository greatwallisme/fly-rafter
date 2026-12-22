use super::{
    block_lines, contains_reference_definition, md_colors, reasoning_style, wrapped_height,
};
use crate::env::ColorMode;
use crate::model::Block as TimelineBlock;
use crate::model::Model;
use crate::render::markdown::render_markdown_with;
use crate::render::markdown::top_level_block_ranges;
use crate::theme::Palette;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::text::Span;

/// Refreshes the settled-block render cache for one frame: a width/color/
/// reasoning-gate change forces a full rebuild, while a pure structure change
/// reuses every unchanged block's rendered lines (bug.md R6). Blocks are
/// strictly append-only between resyncs (every mutation is a push or a full
/// clear), so a reused entry's leading separator and emptiness stay correct
/// for its position; the reasoning gate (which can empty a block) rides the
/// global rebuild.
#[expect(
    clippy::too_many_lines,
    reason = "the band cache refresh keeps the cheap reuse fast path and the full rebuild in one ordered function"
)]
pub(super) fn refresh_timeline_cache(
    model: &mut Model,
    area: Rect,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
    live_clock_bucket: i64,
) {
    // Take the cache out of the model so `block_lines` can borrow the model
    // immutably while the cache is rebuilt.
    let mut cache = std::mem::take(&mut model.timeline_cache);
    let global_changed = !cache.valid
        || cache.width != area.width
        || cache.mode != mode
        || cache.show_reasoning != model.show_reasoning
        || cache.follow != model.follow;
    // The fast path: an unchanged block set with no live-clock bucket advance
    // reuses the cache verbatim instead of re-walking every block (the
    // streaming/scroll/tick hot path; bug.md R6 + R8b). Only a live tool card
    // (whose blink/duration is clock-dependent) forces a re-walk on a bucket
    // change even when `blocks_rev` is stable.
    let structure_unchanged = cache.valid
        && !global_changed
        && cache.blocks_rev == model.blocks_rev
        && cache.blocks_len == model.blocks.len();
    let live_advanced = cache.has_live && cache.live_bucket != live_clock_bucket;
    if structure_unchanged && !live_advanced {
        model.timeline_cache = cache;
        return;
    }
    let previous_total = cache.total_height;
    let left_follow_window = cache.windowed_blocks && !model.follow;
    if global_changed {
        cache.width = area.width;
        cache.mode = mode;
        cache.show_reasoning = model.show_reasoning;
        cache.follow = model.follow;
        cache.valid = true;
    }
    let mut entries: Vec<crate::model::TimelineCacheEntry> = Vec::with_capacity(model.blocks.len());
    let mut previous = std::mem::take(&mut cache.blocks).into_iter().peekable();
    let mut first = true;
    let mut previous_was_context = false;
    let mut has_live = false;
    let mut windowed_blocks = false;
    for (block_index, block) in model.blocks.iter().enumerate() {
        let block_live = matches!(block, TimelineBlock::Tool(card) if card.finished_ms.is_none());
        has_live |= block_live;
        let reused = if global_changed {
            None
        } else {
            while previous
                .peek()
                .is_some_and(|entry| entry.block_index < block_index)
            {
                previous.next();
            }
            let reuse = previous.peek().is_some_and(|entry| {
                (!block_live || entry.clock_bucket == live_clock_bucket)
                    && match block {
                        // Append-only transcript blocks are immutable until a
                        // resync (which resets the whole cache); their cached
                        // lines need no source clone or string comparison.
                        TimelineBlock::Assistant(_)
                        | TimelineBlock::Reasoning(_)
                        | TimelineBlock::User(_)
                        | TimelineBlock::IdeSummary(_) => entry.block_index == block_index,
                        _ => {
                            entry.block_index == block_index && entry.source.as_ref() == Some(block)
                        }
                    }
            });
            reuse.then(|| previous.next().expect("peeked entry is present"))
        };
        let entry = if let Some(mut entry) = reused {
            entry.block_index = block_index;
            entry
        } else {
            let window = stream_window_bytes(area.width);
            let windowed_block;
            let line_block = if model.follow {
                match block {
                    TimelineBlock::Assistant(text) if text.len() > window => {
                        windowed_blocks = true;
                        windowed_block = TimelineBlock::Assistant(
                            text[stream_suffix_start(text, window)..].to_owned(),
                        );
                        &windowed_block
                    }
                    TimelineBlock::Reasoning(text) if text.len() > window => {
                        windowed_blocks = true;
                        windowed_block = TimelineBlock::Reasoning(
                            text[stream_suffix_start(text, window)..].to_owned(),
                        );
                        &windowed_block
                    }
                    _ => block,
                }
            } else {
                block
            };
            let mut lines = block_lines(
                block_index,
                line_block,
                model,
                area.width,
                palette,
                mode,
                now_ms,
            );
            if lines.is_empty() {
                // An empty block (a hidden reasoning node) yields no row; it
                // never consumes the first-slot separator.
                continue;
            }
            // Consecutive context cards form one compact group: the injected
            // context burst would otherwise double in height with a blank row
            // between every header.
            let is_context = matches!(block, TimelineBlock::Context(_));
            if !(first
                || matches!(block, TimelineBlock::IdeSummary(_))
                || previous_was_context && is_context)
            {
                lines.insert(0, Line::default());
            }
            let height = wrapped_height(&lines, area.width);
            let source = match block {
                TimelineBlock::Tool(_)
                | TimelineBlock::Context(_)
                | TimelineBlock::TaskNotification(_)
                | TimelineBlock::Command { .. }
                | TimelineBlock::Notice(_)
                | TimelineBlock::Compaction(_)
                | TimelineBlock::Steer(_) => Some(block.clone()),
                TimelineBlock::Assistant(_)
                | TimelineBlock::Reasoning(_)
                | TimelineBlock::User(_)
                | TimelineBlock::IdeSummary(_) => None,
            };
            crate::model::TimelineCacheEntry {
                block_index,
                source,
                clock_bucket: if block_live { live_clock_bucket } else { 0 },
                lines,
                height,
            }
        };
        if entry.lines.is_empty() {
            continue;
        }
        first = false;
        previous_was_context = matches!(block, TimelineBlock::Context(_));
        entries.push(entry);
    }
    drop(previous);
    cache.total_height = entries
        .iter()
        .fold(0usize, |acc, entry| acc.saturating_add(entry.height));
    cache.blocks = entries;
    cache.blocks_rev = model.blocks_rev;
    cache.blocks_len = model.blocks.len();
    cache.has_live = has_live;
    cache.windowed_blocks = windowed_blocks;
    cache.live_bucket = live_clock_bucket;
    if left_follow_window {
        // Leaving follow mode expands windowed huge blocks back to their
        // exact full render; anchor the viewport by the height delta so a
        // PageUp doesn't jump to the top of the transcript.
        if cache.total_height >= previous_total {
            model.scroll = model
                .scroll
                .saturating_add(cache.total_height - previous_total);
        } else {
            model.scroll = model
                .scroll
                .saturating_sub(previous_total - cache.total_height);
        }
    }
    model.timeline_cache = cache;
}

/// Bounded source suffix rendered for a long follow-mode live stream: the
/// terminal only shows its bottom viewport, so re-parsing/wrapping a
/// multi-hundred-KiB block on every frame is wasted CPU (and grows until one
/// frame alone is a measurable spike). The bound scales with width so even a
/// wide terminal gets more than a screenful of source lines.
pub(super) const STREAM_WINDOW_MIN_BYTES: usize = 8 * 1024;

pub(super) const STREAM_WINDOW_MAX_BYTES: usize = 64 * 1024;

/// The source window size for one terminal width: enough source lines to
/// cover a bottom-anchored viewport without re-parsing an arbitrarily large
/// single markdown block on every frame.
pub(super) fn stream_window_bytes(width: u16) -> usize {
    usize::from(width)
        .saturating_mul(64)
        .clamp(STREAM_WINDOW_MIN_BYTES, STREAM_WINDOW_MAX_BYTES)
}

/// UTF-8-safe start of the tail window, preferring a nearby line boundary so
/// the truncated suffix still starts on a clean markdown source line.
pub(super) fn stream_suffix_start(text: &str, window: usize) -> usize {
    if text.len() <= window {
        return 0;
    }
    let mut start = text.len() - window;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    if let Some(relative) = text[start..].find('\n') {
        let candidate = start.saturating_add(relative).saturating_add(1);
        if relative <= 4096 && candidate < text.len() {
            start = candidate;
        }
    }
    start
}

/// Refreshes the live-stream cache incrementally.
///
/// The markdown parser has no resumable state, so a full re-parse of the
/// whole tail on every token is quadratic in the answer length (a 500 KiB
/// answer costs ~26 ms per frame, which saturates a core at the frame
/// budget). Top-level markdown blocks are independent: everything except the
/// final block is immutable once a later block starts. The cache therefore
/// renders each sealed block once and re-parses only the current last block
/// (the paragraph, list, fence, or table still receiving tokens).
pub(super) fn refresh_stream_cache(
    model: &mut Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    separator: bool,
    key: crate::model::StreamKey,
) {
    let mut cache = std::mem::take(&mut model.stream_cache);
    let previous_windowed = cache.windowed;
    let previous_height = cache.height;
    let text = model
        .stream
        .as_ref()
        .map_or("", |stream| stream.text.as_str());
    let reasoning = if model.show_reasoning {
        model
            .stream
            .as_ref()
            .map_or("", |stream| stream.reasoning.as_str())
    } else {
        ""
    };
    let window = stream_window_bytes(width);
    // Only the markdown text needs the bounded suffix window (a single
    // multi-hundred-KiB paragraph would otherwise be re-parsed per frame).
    // Reasoning is line-sealing incremental on the full buffer: O(new bytes)
    // per frame regardless of its length, so it must never reset to a fresh
    // window on every token (the long-thinking CPU regression).
    let windowed = model.follow && text.len() > window;
    let context_changed = cache.key.as_ref().is_none_or(|cached| {
        cached.attempt_id != key.attempt_id
            || cached.width != key.width
            || cached.mode != key.mode
            || cached.show_reasoning != key.show_reasoning
            || cached.separator != key.separator
            || cache.windowed != windowed
    });
    if windowed && !context_changed && cache.key.as_ref() == Some(&key) {
        model.stream_cache = cache;
        return;
    }
    if context_changed {
        cache = crate::model::StreamCache::default();
    }
    cache.key = Some(key);
    cache.windowed = windowed;
    if windowed {
        // The bounded text suffix is rendered from scratch, while the
        // reasoning half keeps its incremental cache across frames.
        cache.text_lines.clear();
        cache.tail_start = 0;
        cache.stable_len = 0;
        cache.stable_height = 0;
        cache.text_height = 0;
        let text_suffix = &text[stream_suffix_start(text, window)..];
        if !text_suffix.is_empty() {
            refresh_stream_text(&mut cache, text_suffix, 0, width, palette, mode);
        }
        cache.text_len = text.len();
        if reasoning.len() != cache.reasoning_len {
            refresh_reasoning_cache(&mut cache, reasoning, width, palette, mode);
        }
        let between = usize::from(
            !cache.text_lines.is_empty() && (!cache.reasoning_lines.is_empty() || separator),
        );
        cache.height = cache
            .reasoning_height
            .saturating_add(between)
            .saturating_add(cache.text_height);
        model.stream_cache = cache;
        return;
    }
    if text.len() < cache.text_len {
        // A new attempt or a rewritten buffer: the sealed offsets no longer
        // describe this text. The key normally catches this, but the reset
        // keeps the invariant local and total.
        cache.text_lines.clear();
        cache.tail_start = 0;
        cache.stable_len = 0;
        cache.stable_height = 0;
        cache.text_height = 0;
        cache.text_len = 0;
    }
    if text.len() != cache.text_len {
        let previous_len = cache.text_len;
        refresh_stream_text(&mut cache, text, previous_len, width, palette, mode);
        cache.text_len = text.len();
    }
    if reasoning.len() != cache.reasoning_len {
        refresh_reasoning_cache(&mut cache, reasoning, width, palette, mode);
    }

    let between = usize::from(
        !cache.text_lines.is_empty() && (!cache.reasoning_lines.is_empty() || separator),
    );
    cache.height = cache
        .reasoning_height
        .saturating_add(between)
        .saturating_add(cache.text_height);
    if previous_windowed && !windowed {
        // Leaving follow mode rebuilds the exact full transcript. Keep the
        // user's viewport anchored relative to the stream's bottom instead of
        // letting the old bounded-window height jump them to the top.
        if cache.height >= previous_height {
            model.scroll = model.scroll.saturating_add(cache.height - previous_height);
        } else {
            model.scroll = model.scroll.saturating_sub(previous_height - cache.height);
        }
    }
    model.stream_cache = cache;
}

/// Advances the text half of the stream cache by sealing every completed
/// top-level block except the final (still-mutable) one.
pub(super) fn refresh_stream_text(
    cache: &mut crate::model::StreamCache,
    text: &str,
    previous_len: usize,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) {
    let colors = md_colors(palette, mode);
    if text.is_empty() {
        cache.text_lines.clear();
        cache.tail_start = 0;
        cache.stable_len = 0;
        cache.stable_height = 0;
        cache.text_height = 0;
        return;
    }
    if !cache.full_render {
        // A definition line may have been split across the previous frame;
        // rescan its whole line.
        let scan_from = previous_len.min(text.len());
        let line_start = text[..scan_from].rfind('\n').map_or(0, |at| at + 1);
        if contains_reference_definition(&text[line_start..]) {
            cache.full_render = true;
        }
    }
    if cache.full_render {
        let full = render_markdown_with(text, colors, width);
        cache.text_lines = full.lines;
        cache.tail_start = 0;
        cache.stable_len = 0;
        cache.stable_height = 0;
        cache.text_height = wrapped_height(&cache.text_lines, width);
        return;
    }
    if cache.tail_start > text.len() || cache.stable_len > cache.text_lines.len() {
        cache.text_lines.clear();
        cache.tail_start = 0;
        cache.stable_len = 0;
        cache.stable_height = 0;
        cache.text_height = 0;
    }
    let base = cache.tail_start;
    let ranges = top_level_block_ranges(&text[base..]);
    if ranges.is_empty() {
        cache.text_lines.truncate(cache.stable_len);
        cache.text_height = cache.stable_height;
        return;
    }
    // Every block but the last is complete: a later token can only extend
    // the final block, never reopen an earlier one. Seal those once.
    cache.text_lines.truncate(cache.stable_len);
    for range in &ranges[..ranges.len() - 1] {
        let start = base.saturating_add(range.start);
        let end = base.saturating_add(range.end);
        let rendered = render_markdown_with(&text[start..end], colors, width);
        cache.stable_height = cache
            .stable_height
            .saturating_add(wrapped_height(&rendered.lines, width));
        cache.text_lines.extend(rendered.lines);
        cache.stable_len = cache.text_lines.len();
    }
    let last_start = base.saturating_add(ranges[ranges.len() - 1].start);
    cache.tail_start = last_start;
    cache.text_lines.truncate(cache.stable_len);
    let rendered = render_markdown_with(&text[last_start..], colors, width);
    if rendered.table_open {
        // The table holdback is a source-level rule: while a half table is
        // streaming, a full render may truncate from the last table it saw
        // (including an earlier, completed one). Reproduce that exact view
        // instead of splicing an incremental prefix; tables are short-lived,
        // so this fallback stays bounded.
        let full = render_markdown_with(text, colors, width);
        cache.text_lines = full.lines;
        cache.tail_start = 0;
        cache.stable_len = 0;
        cache.stable_height = 0;
        cache.text_height = wrapped_height(&cache.text_lines, width);
        return;
    }
    cache.text_lines.extend(rendered.lines);
    let tail_height = wrapped_height(&cache.text_lines[cache.stable_len..], width);
    cache.text_height = cache.stable_height.saturating_add(tail_height);
}

/// Refreshes the reasoning prefix incrementally.
///
/// Reasoning is plain text, so its source lines are immutable once a newline
/// arrives: only the live trailing line has to be restyled per frame. The
/// previous shape rebuilt every line (and re-measured the whole prefix) on
/// every reasoning token, which made a long thinking stream O(n) per frame —
/// the CPU hotspot the user sees while the model is thinking.
pub(super) fn refresh_reasoning_cache(
    cache: &mut crate::model::StreamCache,
    reasoning: &str,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) {
    if reasoning.is_empty() {
        cache.reasoning_lines.clear();
        cache.reasoning_height = 0;
        cache.reasoning_len = 0;
        cache.reasoning_complete = 0;
        cache.reasoning_tail_start = 0;
        cache.reasoning_stable_height = 0;
        return;
    }
    let style = reasoning_style(palette, mode);
    // A shorter buffer is a new attempt or a rewrite, not an append. The
    // first render and a stale tail offset rebuild from scratch as well.
    let reset = reasoning.len() < cache.reasoning_len
        || cache.reasoning_lines.is_empty()
        || cache.reasoning_tail_start > reasoning.len();
    let previous_complete = if reset { 0 } else { cache.reasoning_complete };
    if reset {
        cache.reasoning_lines.clear();
        cache
            .reasoning_lines
            .push(Line::from(Span::styled("Reasoning", style)));
        cache.reasoning_complete = reasoning.matches('\n').count();
        cache.reasoning_tail_start = 0;
        cache.reasoning_stable_height = wrapped_height(&cache.reasoning_lines, width);
    } else {
        // The buffer is append-only within an attempt: count the newlines in
        // the appended suffix instead of rescanning the whole prefix.
        cache.reasoning_complete += reasoning[cache.reasoning_len..].matches('\n').count();
    }
    // Appending to an unterminated live line is the hot path for long
    // thinking: grow the existing styled tail in place instead of
    // reallocating/copying the whole line every frame. The sealed prefix
    // and line set stay byte-for-byte identical to a full rebuild.
    if !reset
        && cache.reasoning_complete == previous_complete
        && cache.reasoning_lines.len() == 2 + cache.reasoning_complete
        && !reasoning[cache.reasoning_len..].contains('\n')
        && !reasoning[cache.reasoning_len..]
            .chars()
            .any(char::is_control)
    {
        let delta = &reasoning[cache.reasoning_len..];
        if let Some(line) = cache.reasoning_lines.last_mut()
            && let Some(span) = line.spans.first_mut()
        {
            if let std::borrow::Cow::Owned(content) = &mut span.content {
                content.push_str(delta);
            } else {
                let mut owned = span.content.to_string();
                owned.push_str(delta);
                span.content = std::borrow::Cow::Owned(owned);
            }
            let tail_height = wrapped_height(std::slice::from_ref(&*line), width);
            cache.reasoning_height = cache.reasoning_stable_height.saturating_add(tail_height);
            cache.reasoning_len = reasoning.len();
            return;
        }
    }
    let last_start = reasoning.rfind('\n').map_or(0, |at| at + 1);
    // Drop the previous live tail before appending newly completed lines;
    // otherwise the old tail would be sealed twice.
    cache.reasoning_lines.truncate(1 + previous_complete);
    if cache.reasoning_complete > previous_complete {
        // The previous live line (and any lines appended after it) is now
        // newline-terminated: style the batch and measure its wrapped height
        // in one Paragraph pass (per-line line_count calls dominated the
        // reasoning streaming frame).
        let sealed: Vec<Line<'static>> = reasoning[cache.reasoning_tail_start..last_start]
            .lines()
            .map(|line| {
                Line::from(Span::styled(
                    crate::render::sanitize_multiline_text(line),
                    style,
                ))
            })
            .collect();
        cache.reasoning_stable_height = cache
            .reasoning_stable_height
            .saturating_add(wrapped_height(&sealed, width));
        cache.reasoning_lines.extend(sealed);
        cache.reasoning_tail_start = last_start;
    }
    // Drop the previous live line and restyle the current one.
    cache.reasoning_lines.truncate(1 + cache.reasoning_complete);
    let tail = &reasoning[last_start..];
    let tail_height = if tail.is_empty() {
        0
    } else {
        let line = Line::from(Span::styled(
            crate::render::sanitize_multiline_text(tail),
            style,
        ));
        let height = wrapped_height(std::slice::from_ref(&line), width);
        cache.reasoning_lines.push(line);
        height
    };
    cache.reasoning_height = cache.reasoning_stable_height.saturating_add(tail_height);
    cache.reasoning_len = reasoning.len();
}
