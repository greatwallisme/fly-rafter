// Rust guideline compliant 2026-11-09
//! The band-stack renderer (PRD 18.2): header, timeline, docked task
//! panel, activity row, input, queued preview, help rows, and the greedy
//! footer, plus the approval and question overlays.
//!
//! `draw` never panics on degenerate frames: every band clamps and the
//! extreme-short-terminal ladder drops the optional bands in order.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::env::ColorMode;
use crate::model::{
    ApprovalDialog, Block as TimelineBlock, InfoPanel, Level, Model, QuestionDialog, SecretPrompt,
    ToolStatus,
};
use crate::render::diff::{DiffLineKind, minimal_line_diff};
use crate::render::markdown::{MdColors, render_markdown_with, top_level_block_ranges};
use crate::terminal_view::TerminalView;
use crate::theme::{Palette, tool_color};

/// The maximum input editor rows.
pub const MAX_INPUT_ROWS: u16 = 5;

/// The help rows (the PRD key table digest; the trailing command hints
/// include the reasoning toggle, Agent preset, model/status/resume and
/// schedule/queue pointers, PRD 19.2 item 52).
pub const HELP_ROWS: [&str; 11] = [
    "↑/↓  history / picker · PageUp/PageDown  page · wheel  scroll",
    "Ctrl+Enter / Alt+Enter / \\+Enter  newline · Ctrl+A/E/U  line edit",
    "Ctrl+C  interrupt · double to exit · Esc  interrupt / close / cancel",
    "Shift+Tab  permission · Ctrl+O/T/R card/task/subagent · panel enter/i/p",
    "/model · /status · /resume · /rename <title>  (bare = picker)",
    "/schedule · /jobs · /queue · /attach · /pin · /archive",
    "/config · /plugins · /mcp  read-only management",
    "/key [<ref>|unset <ref>] · /changes · /terminal [list|new|<id>]",
    "/details · /plan show · /files · /clear or /new · /export · /exit",
    "/preset  picker · /preset <id> switch agent preset",
    "?  close this help",
];

/// One styled text fragment.
fn fg(palette_color: ratatui::style::Color, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default()
    } else {
        Style::new().fg(palette_color)
    }
}

/// Draws one frame and refreshes the model's per-frame measured extent.
#[expect(
    clippy::too_many_lines,
    reason = "the band-stack draw is one ordered frame"
)]
pub fn draw(frame: &mut Frame, model: &mut Model, palette: &Palette, mode: ColorMode, now_ms: i64) {
    let area = frame.area();
    // No full-frame Clear: ratatui resets the incoming buffer each draw and
    // diffs it against the previous frame, so a band that shrinks already
    // repaints its vacated cells blank. Clearing the whole area first wrote
    // blanks over an already-blank buffer every frame (bug.md R8a) — pure
    // waste, and it defeated the diff for no correctness gain.
    // The extreme-short ladder (PRD 18.2): below 8 rows the optional
    // bands yield in order — queued preview, help, activity, input.
    let tight = area.height < 8;
    let short = tight;
    let queue_allowed = !(tight && area.height < 8);
    let help_allowed = !(tight && area.height < 7);
    let activity_allowed = !(tight && area.height < 6);
    let input_allowed = !(tight && area.height < 5);
    let help_height = if help_allowed && model.help {
        u16::try_from(HELP_ROWS.len()).unwrap_or(0)
    } else {
        0
    };
    let input_height = if input_allowed {
        measure_input_rows(&model.input, area.width).clamp(1, MAX_INPUT_ROWS)
    } else {
        0
    };
    let rule_height = u16::from(input_height > 0);
    let queue_height = u16::from(queue_allowed && !model.queue.is_empty());
    let activity_height = u16::from(activity_allowed);
    let footer_lines = footer_lines(model, area.width, palette, mode, now_ms);
    let footer_height = u16::try_from(footer_lines.len()).unwrap_or(1);
    let dock_height = if short || !model.task_panel || model.todos.is_empty() {
        0
    } else {
        u16::try_from(model.todos.len().min(6) + 2).unwrap_or(0)
    };
    let subagent_height = if short || !model.subagent_panel || model.subagents.is_empty() {
        0
    } else {
        u16::try_from(model.subagents.len().min(6) + 3).unwrap_or(0)
    };
    // The `/jobs` panel is a docked band, sibling to the subagent panel.
    let job_height = if short || !model.job_panel || model.jobs.is_empty() {
        0
    } else {
        u16::try_from(model.jobs.len().min(6) + 3).unwrap_or(0)
    };
    // The fixed subagent card rides above the input while delegations
    // are in flight; it hides itself the moment none run.
    let delegations = model.running_delegations();
    let delegation_height = if short || delegations.is_empty() {
        0
    } else {
        u16::try_from(delegations.len().min(6) + 2).unwrap_or(0)
    };
    // The completion menu is an OVERLAY above the input band, not a
    // band-stack row: a menu row in the chrome made the content band resize
    // twice per keystroke (wipe on edit, re-open after the debounce), which
    // bounced the whole frame. With the overlay the menu opens and closes
    // without moving any other band, so no completion constraint exists in
    // the stack at all.
    let chrome = 2
        + dock_height
        + subagent_height
        + job_height
        + delegation_height
        + activity_height
        + rule_height
        + input_height
        + rule_height
        + queue_height
        + help_height
        + footer_height;
    let content_height = area.height.saturating_sub(chrome).max(1);
    let constraints = [
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(content_height),
        Constraint::Length(dock_height),
        Constraint::Length(subagent_height),
        Constraint::Length(job_height),
        Constraint::Length(delegation_height),
        Constraint::Length(activity_height),
        Constraint::Length(rule_height),
        Constraint::Length(input_height),
        Constraint::Length(rule_height),
        Constraint::Length(queue_height),
        Constraint::Length(help_height),
        Constraint::Length(footer_height),
    ];
    let sections = Layout::vertical(constraints).split(area);
    let content_area = sections[2];
    let dock_area = sections[3];
    let subagent_area = sections[4];
    let job_area = sections[5];
    let delegation_area = sections[6];
    let activity_area = sections[7];
    let input_area = sections[9];
    let queue_area = sections[11];
    let help_area = sections[12];
    let footer_area = sections[13];

    // Header. The folded session title renders as the dim subtitle segment
    // between the brand and the session id (the dsh HeaderComponent
    // subtitle slot, realized inside the fr one-row header band).
    let mut header_spans = vec![Span::styled(
        " fly-rafter",
        fg(palette.accent, mode).add_modifier(Modifier::BOLD),
    )];
    if let Some(title) = &model.title {
        header_spans.push(Span::styled(format!("  {title}"), fg(palette.dim, mode)));
    }
    header_spans.push(Span::styled(
        format!("  {}", model.session_id),
        fg(palette.dim, mode),
    ));
    let header = Line::from(header_spans);
    frame.render_widget(
        Paragraph::new(header),
        Rect {
            height: 1,
            ..sections[0]
        },
    );
    // Header separator.
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(usize::from(area.width)),
            fg(palette.dim, mode),
        ))),
        sections[1],
    );

    // Timeline.
    render_timeline(frame, model, content_area, palette, mode, now_ms);

    // Docked task panel.
    if dock_height > 0 {
        render_task_panel(frame, dock_area, model, palette, mode);
    }

    // Docked subagent catalog (Ctrl+R).
    if subagent_height > 0 {
        render_subagent_panel(frame, subagent_area, model, palette, mode);
    }

    // Docked background jobs (`/jobs`).
    if job_height > 0 {
        render_job_panel(frame, job_area, model, palette, mode);
    }

    // Activity row.
    if activity_height > 0 {
        let (text, style) = if model.compacting {
            // A manual or automatic compaction runs a long LLM summarize with
            // no assistant stream of its own; the blinking dot reads as live
            // progress on the same 500ms phase as a running tool card.
            let dot = if (now_ms / 500).rem_euclid(2) == 0 {
                "●"
            } else {
                "◉"
            };
            (format!("{dot} compacting…"), fg(palette.accent, mode))
        } else if model.running {
            ("● running".to_owned(), fg(palette.accent, mode))
        } else {
            ("· idle".to_owned(), fg(palette.dim, mode))
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(text, style))),
            activity_area,
        );
    }

    // Input rules and editor.
    if rule_height > 0 {
        let rule = "─".repeat(usize::from(area.width));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                rule.clone(),
                fg(palette.dim, mode),
            ))),
            sections[8],
        );
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(rule, fg(palette.dim, mode)))),
            sections[10],
        );
    }
    if input_height > 0 {
        let input = Paragraph::new(model.input.clone())
            .style(fg(palette.accent, mode))
            .wrap(Wrap { trim: false });
        frame.render_widget(input, input_area);
        if model.picker.is_none() {
            let (row, column) = caret_position(&model.input, model.caret, input_area.width);
            let row = row.min(input_area.height.saturating_sub(1));
            let column = column.min(input_area.width.saturating_sub(1));
            frame.set_cursor_position(Position::new(input_area.x + column, input_area.y + row));
        }
    }

    // Completion menu (the `/` and `@` candidates) as an overlay directly
    // above the input band: at most eight rows, cleared background so the
    // timeline rows underneath do not bleed through, and the window follows
    // the selection (the catalog can be wider than the menu). A stale menu
    // keeps rendering — replacing its rows is what the debounce is for.
    if let Some(menu) = &model.completion
        && !short
    {
        let height = menu.items.len().min(8);
        let (first, end) = menu.viewport(height);
        let lines: Vec<Line> = menu.items[first..end]
            .iter()
            .enumerate()
            .map(|(offset, item)| {
                let index = first + offset;
                let marker = if index == menu.selected { "> " } else { "  " };
                let style = if index == menu.selected {
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD)
                } else {
                    fg(palette.dim, mode)
                };
                Line::from(vec![
                    Span::styled(format!("{marker}{}", item.label), style),
                    Span::styled(format!("  {}", item.description), fg(palette.dim, mode)),
                ])
            })
            .collect();
        let overlay_top = input_area
            .y
            .saturating_sub(u16::try_from(height).unwrap_or(8));
        let completion_area = Rect {
            y: overlay_top,
            height: u16::try_from(height).unwrap_or(8),
            ..input_area
        };
        frame.render_widget(Clear, completion_area);
        frame.render_widget(Paragraph::new(lines), completion_area);
    }

    // The fixed subagent card (above the input, while delegations run).
    if delegation_height > 0 {
        render_delegation_card(frame, delegation_area, &delegations, now_ms, palette, mode);
    }

    // Queued preview.
    if queue_height > 0 {
        let latest = model.queue.last().map_or("", |queued| queued.text.as_str());
        let text = format!(
            "{} queued · {}",
            model.queue.len(),
            latest.replace('\n', " | ")
        );
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(text, fg(palette.dim, mode)))),
            queue_area,
        );
    }

    // Help rows.
    if help_height > 0 {
        let lines: Vec<Line> = HELP_ROWS
            .iter()
            .map(|row| Line::from(Span::styled(*row, fg(palette.dim, mode))))
            .collect();
        frame.render_widget(Paragraph::new(lines), help_area);
    }

    // Footer.
    frame.render_widget(Paragraph::new(footer_lines), footer_area);

    // Overlays (the dialogs own the keyboard while open). The info panel
    // sits below the picker so a `/changes` summary can open its file
    // chooser on top.
    if let Some(panel) = &model.info_panel {
        draw_info_panel(frame, area, panel, palette, mode);
    }
    if let Some(picker) = &model.picker {
        draw_picker(frame, area, picker, palette, mode);
    }
    if let Some(question) = &model.question {
        draw_question(frame, area, question, palette, mode);
    } else if let Some(approval) = &model.approval {
        draw_approval(frame, area, approval, palette, mode);
    }
    if let Some(prompt) = &model.secret_prompt {
        draw_secret_prompt(frame, area, prompt, palette, mode);
    }
    if let Some(prompt) = &model.subagent_prompt {
        draw_subagent_prompt(frame, area, prompt, palette, mode);
    }
    if let Some(preview) = &model.subagent_preview {
        draw_subagent_preview(frame, area, preview, palette, mode);
    }
    if let Some(preview) = &model.job_output {
        draw_job_output(frame, area, preview, palette, mode);
    }
    if let Some(preview) = &model.file_preview {
        draw_file_preview(frame, area, preview, palette, mode);
    }
    if let Some(preview) = &model.plan_preview {
        draw_plan_preview(frame, area, preview, palette, mode);
    }
    if let Some(view) = &model.terminal {
        draw_terminal(frame, area, view, palette, mode);
    }
}

/// Measures the input editor rows at one width (clamped by the caller).
#[must_use]
pub fn measure_input_rows(input: &str, width: u16) -> u16 {
    if width == 0 {
        return 1;
    }
    let mut rows = 0_u16;
    for line in input.split('\n') {
        let cells = u16::try_from(UnicodeWidthStr::width(line)).unwrap_or(u16::MAX);
        // Every logical line occupies at least one row; wrapped content
        // adds its full rows on top.
        rows = rows.saturating_add(1 + cells / width);
    }
    rows.max(1)
}

/// The caret's (row, column) inside the input area (display cells).
#[must_use]
pub fn caret_position(input: &str, caret: usize, width: u16) -> (u16, u16) {
    let caret = caret.min(input.len());
    let before = &input[..caret];
    let mut row = 0_u16;
    let mut column = 0_u16;
    for ch in before.chars() {
        if ch == '\n' {
            row = row.saturating_add(1);
            column = 0;
            continue;
        }
        let cells =
            u16::try_from(unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0)).unwrap_or(0);
        if width > 0 && column + cells >= width {
            row = row.saturating_add(1);
            column = 0;
        }
        column = column.saturating_add(cells);
    }
    (row, column)
}

/// Refreshes the settled-block render cache for one frame: a width/color/
/// reasoning-gate change forces a full rebuild, while a pure structure change
/// reuses every unchanged block's rendered lines (bug.md R6). Blocks are
/// strictly append-only between resyncs (every mutation is a push or a full
/// clear), so a reused entry's leading separator and emptiness stay correct
/// for its position; the reasoning gate (which can empty a block) rides the
/// global rebuild.
fn refresh_timeline_cache(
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
        || cache.show_reasoning != model.show_reasoning;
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
    if global_changed {
        cache.width = area.width;
        cache.mode = mode;
        cache.show_reasoning = model.show_reasoning;
        cache.valid = true;
    }
    let mut entries: Vec<crate::model::TimelineCacheEntry> = Vec::with_capacity(model.blocks.len());
    let mut previous = std::mem::take(&mut cache.blocks).into_iter().peekable();
    let mut first = true;
    let mut has_live = false;
    for block in &model.blocks {
        let block_live = matches!(block, TimelineBlock::Tool(card) if card.finished_ms.is_none());
        has_live |= block_live;
        let reused = if global_changed {
            None
        } else {
            let reuse = previous.peek().is_some_and(|entry| {
                entry.source == *block && (!block_live || entry.clock_bucket == live_clock_bucket)
            });
            reuse.then(|| previous.next().expect("peeked entry is present"))
        };
        let entry = if let Some(entry) = reused {
            entry
        } else {
            let mut lines = block_lines(block, model, area.width, palette, mode, now_ms);
            if lines.is_empty() {
                // An empty block (a hidden reasoning node) yields no row; it
                // never consumes the first-slot separator.
                continue;
            }
            if !first {
                lines.insert(0, Line::default());
            }
            let height = wrapped_height(&lines, area.width);
            crate::model::TimelineCacheEntry {
                source: block.clone(),
                clock_bucket: if block_live { live_clock_bucket } else { 0 },
                lines,
                height,
            }
        };
        if entry.lines.is_empty() {
            continue;
        }
        first = false;
        entries.push(entry);
    }
    drop(previous);
    cache.total_height = entries
        .iter()
        .fold(0u16, |acc, entry| acc.saturating_add(entry.height));
    cache.blocks = entries;
    cache.blocks_rev = model.blocks_rev;
    cache.blocks_len = model.blocks.len();
    cache.has_live = has_live;
    cache.live_bucket = live_clock_bucket;
    model.timeline_cache = cache;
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
fn refresh_stream_cache(
    model: &mut Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    separator: bool,
    key: crate::model::StreamKey,
) {
    let mut cache = std::mem::take(&mut model.stream_cache);
    let context_changed = cache.key.as_ref().is_none_or(|cached| {
        cached.attempt_id != key.attempt_id
            || cached.width != key.width
            || cached.mode != key.mode
            || cached.show_reasoning != key.show_reasoning
            || cached.separator != key.separator
    });
    if context_changed {
        cache = crate::model::StreamCache::default();
    }
    cache.key = Some(key);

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

    let between =
        u16::from(!cache.text_lines.is_empty() && (!cache.reasoning_lines.is_empty() || separator));
    cache.height = cache
        .reasoning_height
        .saturating_add(between)
        .saturating_add(cache.text_height);
    model.stream_cache = cache;
}

/// Advances the text half of the stream cache by sealing every completed
/// top-level block except the final (still-mutable) one.
fn refresh_stream_text(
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

/// True when the text contains a markdown link reference definition
/// (`[label]: target`). Definitions are cross-block state, so the streaming
/// cache cannot seal blocks independently once one appears; the caller
/// falls back to a full render for that answer.
fn contains_reference_definition(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with('[') && trimmed.contains("]:")
    })
}

/// The markdown color vocabulary for one color mode.
fn md_colors(palette: &Palette, mode: ColorMode) -> MdColors {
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
fn render_timeline(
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
    model.max_scroll = total.saturating_sub(area.height);
    if model.follow {
        model.scroll = model.max_scroll;
    } else {
        model.scroll = model.scroll.min(model.max_scroll);
    }
    let mut skip = usize::from(model.scroll);
    let mut y = area.y;
    let mut remaining = area.height;
    // The stream is rendered as its three cached pieces (reasoning, the
    // inter-block separator, and the text) instead of one concatenated
    // vector, so an unchanged piece is never copied. In follow mode every
    // rendered piece ends at (or above) the viewport bottom, so only its
    // bottom rows need laying out — this keeps a 1 MiB answer or a long
    // reasoning prefix from being re-wrapped on every frame.
    let blank = Line::default();
    let mut stream_parts: Vec<(&[Line<'static>], u16)> = Vec::with_capacity(3);
    if !model.stream_cache.reasoning_lines.is_empty() {
        stream_parts.push((
            model.stream_cache.reasoning_lines.as_slice(),
            model.stream_cache.reasoning_height,
        ));
    }
    if !model.stream_cache.text_lines.is_empty() {
        if !model.stream_cache.reasoning_lines.is_empty() || separator {
            stream_parts.push((std::slice::from_ref(&blank), 1));
        }
        stream_parts.push((
            model.stream_cache.text_lines.as_slice(),
            model.stream_cache.text_height,
        ));
    }
    let settled = model
        .timeline_cache
        .blocks
        .iter()
        .map(|entry| (entry.lines.as_slice(), entry.height))
        .chain(stream_parts);
    for (lines, height) in settled {
        if remaining == 0 {
            break;
        }
        let height = usize::from(height);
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
            render_bottom_rows(frame, lines, draw, target, area.width);
        } else {
            let paragraph = Paragraph::new(lines.to_vec())
                .wrap(Wrap { trim: false })
                .scroll((u16::try_from(skip).unwrap_or(u16::MAX), 0));
            frame.render_widget(paragraph, target);
        }
        y = y.saturating_add(draw);
        remaining = remaining.saturating_sub(draw);
        skip = 0;
    }
}

/// The styled lines of one settled block.
fn block_lines(
    block: &TimelineBlock,
    model: &Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) -> Vec<Line<'static>> {
    match block {
        TimelineBlock::User(text) => user_lines(text, palette, mode),
        TimelineBlock::Assistant(text) => markdown_lines(text, width, palette, mode),
        // The reasoning gate is render-time: toggling `/details
        // reasoning` re-triages already-settled blocks with no rebuild.
        TimelineBlock::Reasoning(text) if model.show_reasoning => {
            reasoning_lines(text, palette, mode)
        }
        TimelineBlock::Reasoning(_) => Vec::new(),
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
        TimelineBlock::Tool(card) => tool_lines(model, card, now_ms, palette, mode),
        TimelineBlock::Context(card) => context_lines(card, palette, mode),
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
    }
}

/// The wrapped height of one line set at `width` (the renderer's own
/// wrap measure, so heights and rendering cannot drift).
fn wrapped_height(lines: &[Line<'static>], width: u16) -> u16 {
    if lines.is_empty() {
        return 0;
    }
    let count = Paragraph::new(lines.to_vec())
        .wrap(Wrap { trim: false })
        .line_count(width);
    u16::try_from(count).unwrap_or(u16::MAX)
}

/// Renders only the bottom `rows` rows of one line set (the follow-mode
/// stream tail). Selecting from the end costs O(viewport) line measures;
/// laying out the whole set with `Paragraph::scroll` costs O(transcript) per
/// frame and is what made a long answer pin a core.
fn render_bottom_rows(
    frame: &mut Frame,
    lines: &[Line<'static>],
    rows: u16,
    area: Rect,
    width: u16,
) {
    if rows == 0 || lines.is_empty() {
        return;
    }
    let mut selected: Vec<&Line<'static>> = Vec::new();
    let mut height = 0_usize;
    for line in lines.iter().rev() {
        height = height.saturating_add(usize::from(wrapped_height(
            std::slice::from_ref(line),
            width,
        )));
        selected.push(line);
        if height >= usize::from(rows) {
            break;
        }
    }
    selected.reverse();
    let local_scroll = height.saturating_sub(usize::from(rows));
    let visible: Vec<Line<'static>> = selected.into_iter().cloned().collect();
    let paragraph = Paragraph::new(visible)
        .wrap(Wrap { trim: false })
        .scroll((u16::try_from(local_scroll).unwrap_or(u16::MAX), 0));
    frame.render_widget(paragraph, area);
}

/// A user block (the user background).
fn user_lines(text: &str, palette: &Palette, mode: ColorMode) -> Vec<Line<'static>> {
    let style = if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::new()
            .bg(palette.user_bg)
            .add_modifier(Modifier::BOLD)
    };
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let prefix = if index == 0 { "› " } else { "  " };
            Line::from(Span::styled(format!("{prefix}{line}"), style))
        })
        .collect()
}

/// Context-card lines (the dsh historical TUI `ContextCardComponent`
/// treatment: one dim `Context · <label>` header; the body joins it as
/// dim prose when expanded via the shared Ctrl+O toggle).
fn context_lines(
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

/// Markdown-styled lines (the ported renderer, table holdback included).
fn markdown_lines(
    text: &str,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    render_markdown_with(text, md_colors(palette, mode), width).lines
}

/// Refreshes the reasoning prefix incrementally.
///
/// Reasoning is plain text, so its source lines are immutable once a newline
/// arrives: only the live trailing line has to be restyled per frame. The
/// previous shape rebuilt every line (and re-measured the whole prefix) on
/// every reasoning token, which made a long thinking stream O(n) per frame —
/// the CPU hotspot the user sees while the model is thinking.
fn refresh_reasoning_cache(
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
    let last_start = reasoning.rfind('\n').map_or(0, |at| at + 1);
    // Drop the previous live tail before appending newly completed lines;
    // otherwise the old tail would be sealed twice.
    cache.reasoning_lines.truncate(1 + previous_complete);
    if cache.reasoning_complete > previous_complete {
        // The previous live line (and any lines appended after it) is now
        // newline-terminated: style it once and seal its measured height.
        for line in reasoning[cache.reasoning_tail_start..last_start].lines() {
            let line = Line::from(Span::styled(line.to_owned(), style));
            cache.reasoning_stable_height = cache
                .reasoning_stable_height
                .saturating_add(wrapped_height(std::slice::from_ref(&line), width));
            cache.reasoning_lines.push(line);
        }
        cache.reasoning_tail_start = last_start;
    }
    // Drop the previous live line and restyle the current one.
    cache.reasoning_lines.truncate(1 + cache.reasoning_complete);
    let tail = &reasoning[last_start..];
    let tail_height = if tail.is_empty() {
        0
    } else {
        let line = Line::from(Span::styled(tail.to_owned(), style));
        let height = wrapped_height(std::slice::from_ref(&line), width);
        cache.reasoning_lines.push(line);
        height
    };
    cache.reasoning_height = cache.reasoning_stable_height.saturating_add(tail_height);
    cache.reasoning_len = reasoning.len();
}

/// The one style every reasoning line carries.
fn reasoning_style(palette: &Palette, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::ITALIC)
    } else {
        fg(palette.dim, mode).add_modifier(Modifier::ITALIC)
    }
}

/// Reasoning lines: one dim-italic `Reasoning` header followed by the
/// dim-italic body (the dsh transcript section shape, `transcript.ts:210-213`;
/// the old `… ` line prefix is retired).
fn reasoning_lines(text: &str, palette: &Palette, mode: ColorMode) -> Vec<Line<'static>> {
    let style = reasoning_style(palette, mode);
    let mut lines = vec![Line::from(Span::styled("Reasoning", style))];
    lines.extend(
        text.lines()
            .map(|line| Line::from(Span::styled(line.to_owned(), style))),
    );
    lines
}

/// One tool card (head plus the expanded/diff body).
fn tool_lines(
    model: &Model,
    card: &crate::model::ToolCard,
    now_ms: i64,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let status = model.tool_status(card, now_ms);
    let (marker, tail, color) = match status {
        ToolStatus::Queued => ("◌", String::new(), palette.dim),
        // PRD 18.2 "running 闪烁": a 500ms on/off phase flips the glyph.
        ToolStatus::Running => (
            if (now_ms / 500).rem_euclid(2) == 0 {
                "●"
            } else {
                "◉"
            },
            String::new(),
            palette.accent,
        ),
        ToolStatus::Ok(elapsed) => ("✓", format!(" · {}", format_elapsed(elapsed)), palette.ok),
        ToolStatus::Err(elapsed) => (
            "✗",
            format!(" · {}", format_elapsed(elapsed)),
            palette.error,
        ),
    };
    let name_color = tool_color(palette, &card.name);
    let mut head = vec![
        Span::styled(format!("{marker} "), fg(color, mode)),
        Span::styled(
            card.name.clone(),
            fg(name_color, mode).add_modifier(Modifier::BOLD),
        ),
    ];
    if !card.arguments.is_empty() {
        let summary = first_line(&card.arguments);
        head.push(Span::styled(format!(" {summary}"), fg(palette.dim, mode)));
    }
    head.push(Span::styled(tail, fg(palette.dim, mode)));
    let mut lines = vec![Line::from(head)];
    if card.expanded {
        if let Some(diff) = edit_diff_lines(card, palette, mode) {
            lines.extend(diff);
        } else if let Some(result) = &card.result {
            lines.extend(result_body(result, palette, mode, 200));
        }
    } else if card.error == Some(true)
        && let Some(result) = &card.result
    {
        lines.extend(result_body(result, palette, mode, 3));
    }
    lines
}

/// The command row.
fn command_lines(
    name: &str,
    done: Option<&crate::model::Notice>,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec![
        Span::styled("/", fg(palette.accent, mode)),
        Span::styled(
            name.to_owned(),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ),
    ])];
    if let Some(done) = done
        && !done.text.is_empty()
    {
        let color = match done.level {
            Level::Info => palette.dim,
            Level::Warn => palette.warn,
            Level::Error => palette.error,
        };
        lines.push(Line::from(Span::styled(done.text.clone(), fg(color, mode))));
    }
    lines
}

/// The edit/write diff body, when the arguments carry both sides.
fn edit_diff_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
) -> Option<Vec<Line<'static>>> {
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    let old = parsed
        .get("old_string")
        .and_then(serde_json::Value::as_str)?;
    let new = parsed
        .get("new_string")
        .and_then(serde_json::Value::as_str)?;
    let diff = minimal_line_diff(old, new);
    Some(
        diff.into_iter()
            .map(|line| {
                let (text, color) = match line.kind {
                    DiffLineKind::Add => (format!("+{}", line.text), palette.add),
                    DiffLineKind::Remove => (format!("-{}", line.text), palette.remove),
                    DiffLineKind::HunkHeader => (line.text, palette.accent),
                    DiffLineKind::Context => (format!(" {}", line.text), palette.dim),
                    DiffLineKind::Other => (line.text, palette.dim),
                };
                Line::from(Span::styled(text, fg(color, mode)))
            })
            .collect(),
    )
}

/// A result body capped at a number of lines.
fn result_body(text: &str, palette: &Palette, mode: ColorMode, cap: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = text
        .lines()
        .take(cap)
        .map(|line| Line::from(Span::styled(format!("  {line}"), fg(palette.dim, mode))))
        .collect();
    let hidden = text.lines().count().saturating_sub(cap);
    if hidden > 0 {
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines"),
            fg(palette.dim, mode),
        )));
    }
    lines
}

/// The first line of a tool argument/result summary.
fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() > 80 {
        let head: String = line.chars().take(79).collect();
        format!("{head}…")
    } else {
        line.to_owned()
    }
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

/// The greedy footer rows.
///
/// The project segment shows only the project's folder name (the user's
/// request, 2026-11-29): the full working directory is noise in the
/// footer, and an operator reads the leaf as the project identity. The
/// model keeps the full path — the `@` mention resolver needs it.
fn project_label(cwd: &str) -> String {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return cwd.to_owned();
    }
    let leaf = trimmed
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())
        .unwrap_or(trimmed);
    leaf.to_owned()
}

fn footer_lines(
    model: &Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) -> Vec<Line<'static>> {
    let mut segments = vec![project_label(&model.cwd)];
    if let Some(model_name) = &model.model {
        let provider = model.provider.as_deref().unwrap_or("");
        segments.push(format!("{model_name}·{provider}"));
    }
    segments.push(format!("mode {}", model.preset));
    if let Some(agent_preset) = &model.agent_preset {
        segments.push(format!("agent {agent_preset}"));
    }
    if model.plan_active {
        segments.push("plan on".to_owned());
    }
    if let Some(phase) = &model.goal_phase {
        segments.push(format!("goal {phase}"));
    }
    segments.push(format!("↑{} ↓{}", model.usage_in, model.usage_out));
    if let Some(rate) = model.tok_per_sec(now_ms) {
        segments.push(format_rate_segment(rate));
    }
    if let Some(percent) = model.context_percent() {
        segments.push(format!("ctx {percent:.0}%"));
    }
    if let Some(hit) = model.cache_hit_percent() {
        segments.push(format!("hit {hit:.1}%"));
    }
    let separator = "  ·  ";
    let mut rows: Vec<Line<'static>> = Vec::new();
    let mut current = String::new();
    for segment in segments {
        let candidate = if current.is_empty() {
            segment.clone()
        } else {
            format!("{current}{separator}{segment}")
        };
        if UnicodeWidthStr::width(candidate.as_str()) > usize::from(width) && !current.is_empty() {
            rows.push(Line::from(Span::styled(current, fg(palette.footer, mode))));
            current = segment;
        } else {
            current = candidate;
        }
    }
    if !current.is_empty() {
        rows.push(Line::from(Span::styled(current, fg(palette.footer, mode))));
    }
    rows
}

/// The token-rate segment: one decimal keeps low rates readable, whole
/// tokens suffice once the stream is moving.
fn format_rate_segment(rate: f64) -> String {
    if rate >= 10.0 {
        format!("{rate:.0} tokens/s")
    } else {
        format!("{rate:.1} tokens/s")
    }
}

/// The fixed subagent card (the in-flight delegations, one row each):
/// the model-written name, the delegated task, and the running duration.
fn render_delegation_card(
    frame: &mut Frame,
    area: Rect,
    delegations: &[crate::model::DelegationRow],
    now_ms: i64,
    palette: &Palette,
    mode: ColorMode,
) {
    let lines: Vec<Line> = delegations
        .iter()
        .take(6)
        .map(|row| {
            let name = if row.label.is_empty() {
                "subagent"
            } else {
                row.label.as_str()
            };
            let task = row.task.replace('\n', " ");
            let task = if task.chars().count() > 60 {
                let clipped: String = task.chars().take(60).collect();
                format!("{clipped}…")
            } else {
                task
            };
            // The duration segment needs an observable anchor; a row
            // without one renders name and task only.
            let text = if row.started_ms > 0 {
                let elapsed =
                    u64::try_from(now_ms.saturating_sub(row.started_ms).max(0)).unwrap_or(u64::MAX);
                format!("{name} · {task} · {}", format_elapsed(elapsed))
            } else if task.is_empty() {
                name.to_owned()
            } else {
                format!("{name} · {task}")
            };
            Line::from(Span::styled(text, fg(palette.dim, mode)))
        })
        .collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(" subagents ", fg(palette.accent, mode)));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The docked task panel.
fn render_task_panel(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
) {
    let lines: Vec<Line> = model
        .todos
        .iter()
        .take(6)
        .map(|row| {
            let marker = match row.status.as_str() {
                "completed" => "✓",
                "in_progress" => "●",
                _ => "○",
            };
            Line::from(Span::styled(
                format!("{marker} {}", row.content),
                fg(palette.dim, mode),
            ))
        })
        .collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(" tasks ", fg(palette.accent, mode)));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The docked subagent catalog (Ctrl+R).
fn render_subagent_panel(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
) {
    let start = model.subagent_selected.saturating_sub(5);
    let mut lines: Vec<Line> = model
        .subagents
        .iter()
        .enumerate()
        .skip(start)
        .take(6)
        .map(|(index, row)| {
            let selected = index == model.subagent_selected;
            let label = row.label.as_deref().unwrap_or("");
            let marker = if selected { "> " } else { "  " };
            let style = if selected {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else {
                fg(palette.dim, mode)
            };
            Line::from(Span::styled(
                format!("{marker}{} · {} {label}", row.id, row.mode),
                style,
            ))
        })
        .collect();
    lines.push(Line::from(Span::styled(
        "↑/↓ select · enter open · i interrupt · p message · esc close",
        fg(palette.dim, mode),
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" subagents ({}) ", model.subagents.len()),
            fg(palette.accent, mode),
        ));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The docked `/jobs` panel: selected row plus the panel vocabulary.
fn render_job_panel(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
) {
    let start = model.job_selected.saturating_sub(5);
    let mut lines: Vec<Line> = model
        .jobs
        .iter()
        .enumerate()
        .skip(start)
        .take(6)
        .map(|(index, row)| {
            let selected = index == model.job_selected;
            let marker = if selected { "> " } else { "  " };
            let style = if selected {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else {
                fg(palette.dim, mode)
            };
            let progress = row
                .progress
                .as_deref()
                .or(row.detail.as_deref())
                .unwrap_or("");
            Line::from(Span::styled(
                format!(
                    "{marker}{} · {} · {} {progress}",
                    row.id, row.status, row.label
                ),
                style,
            ))
        })
        .collect();
    lines.push(Line::from(Span::styled(
        "↑/↓ select · enter output · k kill · esc close",
        fg(palette.dim, mode),
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" jobs ({}) ", model.jobs.len()),
            fg(palette.accent, mode),
        ));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The read-only job-output preview overlay.
fn draw_job_output(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::JobOutputPreview,
    palette: &Palette,
    mode: ColorMode,
) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" Job · {} ", preview.title),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let max_scroll = preview.lines.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(preview.scroll).min(max_scroll);
    let lines: Vec<Line> = preview
        .lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(|line| Line::from(Span::styled(line.clone(), fg(palette.dim, mode))))
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "↑/↓ scroll · page up/down · esc close",
            fg(palette.dim, mode),
        ))),
        Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        },
    );
}

/// The read-only text-file preview overlay.
fn draw_file_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::FilePreview,
    palette: &Palette,
    mode: ColorMode,
) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" File · {} ", preview.path),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let max_scroll = preview.lines.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(preview.scroll).min(max_scroll);
    let lines: Vec<Line> = preview
        .lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(|line| Line::from(Span::styled(line.clone(), fg(palette.dim, mode))))
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "↑/↓ scroll · page up/down · esc close",
            fg(palette.dim, mode),
        ))),
        Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        },
    );
}

/// The generic read-only management overlay (`/plugins`, `/mcp`,
/// `/config`, `/changes`).
fn draw_info_panel(
    frame: &mut Frame,
    area: Rect,
    panel: &InfoPanel,
    palette: &Palette,
    mode: ColorMode,
) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" {} ", panel.title),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let max_scroll = panel.lines.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(panel.scroll).min(max_scroll);
    let lines: Vec<Line> = panel
        .lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(|line| Line::from(Span::styled(line.clone(), fg(palette.dim, mode))))
        .collect();
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "↑/↓ scroll · page up/down · esc close",
            fg(palette.dim, mode),
        ))),
        Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        },
    );
}

/// The masked credential prompt (`/key <ref>`).
fn draw_secret_prompt(
    frame: &mut Frame,
    area: Rect,
    prompt: &SecretPrompt,
    palette: &Palette,
    mode: ColorMode,
) {
    let width = area.width.saturating_sub(4).clamp(24, 72);
    let height = 7.min(area.height);
    let overlay = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            " Credential ",
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let masked = "•".repeat(prompt.value.chars().count());
    let lines = vec![
        Line::from(Span::styled(
            format!("ref: {}", prompt.reference),
            fg(palette.dim, mode),
        )),
        Line::from(Span::styled(masked, fg(palette.ok, mode))),
        Line::from(Span::styled(
            "enter store · esc cancel · value is masked",
            fg(palette.dim, mode),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// The terminal attach overlay (`/terminal <id>`).
fn draw_terminal(
    frame: &mut Frame,
    area: Rect,
    view: &TerminalView,
    palette: &Palette,
    mode: ColorMode,
) {
    frame.render_widget(Clear, area);
    let title = if view.closed {
        format!(" Terminal · {} · closed ", view.title)
    } else if view.writable {
        format!(" Terminal · {} · attached ", view.title)
    } else {
        format!(" Terminal · {} · read-only ", view.title)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            title,
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let lines = view.lines();
    let max_scroll = lines.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(view.scroll).min(max_scroll);
    let visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(|line| Line::from(Span::raw(line.clone())))
        .collect();
    frame.render_widget(Paragraph::new(visible), body);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "type to send · esc detach · ↑/↓ scroll · ctrl+c sends ^C",
            fg(palette.dim, mode),
        ))),
        Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        },
    );
}

/// The read-only child-session preview overlay.
fn draw_subagent_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::SubagentPreview,
    palette: &Palette,
    mode: ColorMode,
) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" {} · {} ", preview.heading, preview.title),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let max_scroll = preview.lines.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(preview.scroll).min(max_scroll);
    let lines: Vec<Line> = preview
        .lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(|line| Line::from(Span::styled(line.clone(), fg(palette.dim, mode))))
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "↑/↓ scroll · page up/down · esc close",
            fg(palette.dim, mode),
        ))),
        Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        },
    );
}

/// The parent-to-child message composer (bottom-anchored overlay).
fn draw_subagent_prompt(
    frame: &mut Frame,
    area: Rect,
    prompt: &crate::model::SubagentPrompt,
    palette: &Palette,
    mode: ColorMode,
) {
    let height = 3_u16.min(area.height);
    let rect = Rect {
        y: area.y + area.height.saturating_sub(height),
        height,
        ..area
    };
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" message {} · enter send · esc cancel ", prompt.target),
            fg(palette.accent, mode),
        ));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    frame.render_widget(
        Paragraph::new(prompt.text.clone()).style(fg(palette.accent, mode)),
        inner,
    );
}

/// The approval modal (bottom-anchored floating card, keyboard-exclusive).
fn draw_approval(
    frame: &mut Frame,
    area: Rect,
    dialog: &ApprovalDialog,
    palette: &Palette,
    mode: ColorMode,
) {
    // The card prefers a readable floor, but a floor larger than the frame
    // must be clipped: a 2-row terminal (a pane mid-resize) used to build a
    // rect taller than the buffer, and `Clear`'s walk panicked at the first
    // row past the frame.
    let width = area.width.saturating_sub(4).clamp(20, 90).min(area.width);
    let height = area.height.saturating_sub(4).clamp(8, 20).min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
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
    let mut lines = vec![
        Line::from(Span::styled(
            format!("tool: {}", dialog.tool),
            fg(palette.accent, mode),
        )),
        Line::from(Span::styled(
            format!("kind: {}", dialog.kind),
            fg(palette.dim, mode),
        )),
    ];
    let capacity = usize::from(inner.height).saturating_sub(8);
    let mut command_rows: Vec<String> = Vec::new();
    for logical in dialog
        .command
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
    {
        command_rows.push(logical.to_owned());
    }
    if command_rows.len() > capacity && capacity > 1 {
        // The command tail must stay visible (PRD 18.2): keep the last
        // rows and elide the head above them.
        let kept = capacity - 1;
        let hidden = command_rows.len() - kept;
        let tail = command_rows.split_off(command_rows.len() - kept);
        command_rows = vec![format!("… +{hidden} more lines")];
        command_rows.extend(tail);
    }
    for row in command_rows {
        lines.push(Line::from(Span::styled(row, fg(palette.dim, mode))));
    }
    let options = [
        "Yes, proceed (y)",
        "Yes, and don't ask again this session (a)",
        "No, don't run it (n)",
    ];
    for (index, option) in options.iter().enumerate() {
        let selected = index == dialog.selected;
        let marker = if selected { "> " } else { "  " };
        let style = if selected {
            let mut style = fg(palette.accent, mode).add_modifier(Modifier::BOLD);
            if mode != ColorMode::None {
                style = style.bg(palette.user_bg);
            }
            style
        } else {
            fg(palette.dim, mode)
        };
        lines.push(Line::from(Span::styled(format!("{marker}{option}"), style)));
    }
    lines.push(Line::from(Span::styled(
        "enter confirm · up/down select · y/a/n decide · esc deny · ctrl+c cancel request",
        fg(palette.dim, mode),
    )));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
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
fn draw_picker(
    frame: &mut Frame,
    area: Rect,
    picker: &crate::picker::Picker,
    palette: &Palette,
    mode: ColorMode,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = area.width.saturating_sub(4).clamp(1, 100).min(area.width);
    let height = area.height.saturating_sub(4).clamp(1, 24).min(area.height);
    let overlay = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" {} ", picker.title),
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
    let mut search = vec![
        Span::styled("filter ", fg(palette.dim, mode)),
        Span::styled(
            if picker.filter.is_empty() {
                "(type to narrow)".to_owned()
            } else {
                picker.filter.clone()
            },
            search_style,
        ),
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
            let marker = if selected { "> " } else { "  " };
            let current = if row.current { " *" } else { "" };
            let label_style = if row.disabled {
                fg(palette.dim, mode)
            } else if selected {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let detail_style = if row.disabled {
                fg(palette.dim, mode).add_modifier(Modifier::ITALIC)
            } else {
                fg(palette.dim, mode)
            };
            lines.push(Line::from(Span::styled(
                format!("{marker}{}{current}", row.label),
                label_style,
            )));
            lines.push(Line::from(Span::styled(
                format!("  {}", row.detail),
                detail_style,
            )));
        }
        frame.render_widget(Paragraph::new(lines), body);
    }
    if footer_height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                picker.kind.hint(),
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
fn draw_plan_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::PlanPreview,
    palette: &Palette,
    mode: ColorMode,
) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            format!(" Plan · {} ", preview.title),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let lines =
        render_markdown_with(&preview.markdown, md_colors(palette, mode), inner.width).lines;
    let max_scroll = lines.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(preview.scroll).min(max_scroll);
    let visible: Vec<Line> = lines
        .into_iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .collect();
    frame.render_widget(Paragraph::new(visible), body);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "↑/↓ scroll · page up/down · esc close",
            fg(palette.dim, mode),
        ))),
        Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        },
    );
}

/// The full-screen question dialog.
#[expect(
    clippy::too_many_lines,
    reason = "the dialog renders its per-question and review pages in one ordered pass"
)]
fn draw_question(
    frame: &mut Frame,
    area: Rect,
    dialog: &QuestionDialog,
    palette: &Palette,
    mode: ColorMode,
) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(" AskUserQuestion ", fg(palette.accent, mode)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines: Vec<Line> = Vec::new();
    if dialog.on_review() {
        lines.push(Line::from(Span::styled(
            "Review answers",
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        )));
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
            lines.push(Line::from(Span::styled(
                format!("{header}: - {answer}"),
                fg(palette.dim, mode),
            )));
        }
        let buttons = ["> Submit", "  Cancel"];
        for (index, button) in buttons.iter().enumerate() {
            let selected = index == dialog.review_selected;
            let style = if selected {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else {
                fg(palette.dim, mode)
            };
            lines.push(Line::from(Span::styled(*button, style)));
        }
    } else {
        let question = &dialog.questions[dialog.page];
        if let Some(header) = &question.header {
            lines.push(Line::from(Span::styled(
                header.clone(),
                fg(palette.accent, mode),
            )));
        }
        lines.push(Line::from(Span::styled(
            question.question.clone(),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        )));
        if let Some(detail) = &question.detail {
            for line in detail.lines().take(8) {
                lines.push(Line::from(Span::styled(
                    format!("  {line}"),
                    fg(palette.dim, mode),
                )));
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
            let marker = if row == dialog.cursor { "> " } else { "  " };
            let check = if question.multi_select {
                if selected { "[x] " } else { "[ ] " }
            } else {
                ""
            };
            lines.push(Line::from(Span::styled(
                format!("{marker}{}. {check}{}", index + 1, option.label),
                fg(palette.accent, mode),
            )));
            row += 1;
        }
        let other = dialog.other.get(dialog.page).map_or("", String::as_str);
        let other_marker = if row == dialog.cursor { "> " } else { "  " };
        let other_text = if other.is_empty() {
            "Type something."
        } else {
            other
        };
        lines.push(Line::from(Span::styled(
            format!(
                "{other_marker}{}. Other: {other_text}",
                question.options.len() + 1
            ),
            fg(palette.dim, mode),
        )));
        lines.push(Line::from(Span::styled(
            if question.plan_review {
                "1-9 select · space toggle · enter activate · tab pages · esc reject · ctrl+p full plan"
            } else {
                "1-9 select · space toggle · enter activate · tab pages · esc reject"
            },
            fg(palette.dim, mode),
        )));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

#[cfg(test)]
mod notice_render_tests {
    use super::*;
    use crate::model::Notice;

    /// A multi-line notice (the `/preset` roster) renders one styled line
    /// per physical line, so the separators are not collapsed into a single
    /// run by the terminal (the 2026-11-29 garbled-roster defect).
    #[test]
    fn a_multi_line_notice_renders_one_line_per_row() {
        let model = Model::new("session-x", "/work");
        let palette = Palette::default();
        let block = TimelineBlock::Notice(Notice {
            text: "Agent presets (the current session runs one):\n  standard — standard *\n  minimal — minimal\nSelect one with /preset <id>.".to_owned(),
            level: Level::Info,
        });
        let lines = block_lines(&block, &model, 80, &palette, ColorMode::Sixteen, 0);
        assert_eq!(lines.len(), 4, "one rendered line per physical notice line");
        let text: Vec<String> = lines
            .iter()
            .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(text[0], "Agent presets (the current session runs one):");
        assert_eq!(text[1], "  standard — standard *");
        assert_eq!(text[2], "  minimal — minimal");
        assert_eq!(text[3], "Select one with /preset <id>.");
    }

    /// A single-line notice still renders as exactly one line; the empty
    /// case renders nothing (`.lines()` on "" is empty, never a blank row).
    #[test]
    fn a_single_line_notice_renders_one_line_and_empty_renders_none() {
        let model = Model::new("session-x", "/work");
        let palette = Palette::default();
        let one = TimelineBlock::Notice(Notice {
            text: "Agent preset: minimal".to_owned(),
            level: Level::Info,
        });
        assert_eq!(
            block_lines(&one, &model, 80, &palette, ColorMode::Sixteen, 0).len(),
            1
        );
        let empty = TimelineBlock::Notice(Notice {
            text: String::new(),
            level: Level::Info,
        });
        assert_eq!(
            block_lines(&empty, &model, 80, &palette, ColorMode::Sixteen, 0).len(),
            0
        );
    }

    fn draw_once(model: &mut Model, width: u16, height: u16, now_ms: i64) {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| draw(frame, model, &Palette::default(), ColorMode::None, now_ms))
            .expect("draw");
    }

    /// An unchanged stream must reuse its cached tail lines across frames (the
    /// running-clock tick and scrolls must not re-parse the tail markdown —
    /// bug.md R7). Mutation: re-rendering every frame would allocate a fresh
    /// lines vector, breaking the pointer identity assertion.
    #[test]
    fn the_stream_tail_cache_is_reused_across_unchanged_frames() {
        let mut model = Model::new("session-x", "/work");
        model.stream = Some(crate::model::StreamBuffer {
            attempt_id: "attempt-1".to_owned(),
            text: "streaming answer that keeps growing".to_owned(),
            reasoning: "some reasoning".to_owned(),
        });
        draw_once(&mut model, 80, 24, 1_000);
        let first = model.stream_cache.text_lines.as_ptr();
        assert!(model.stream_cache.key.is_some(), "the tail is cached");
        // A second frame with the same stream and a different clock must reuse
        // the exact same lines allocation.
        draw_once(&mut model, 80, 24, 1_500);
        let second = model.stream_cache.text_lines.as_ptr();
        assert_eq!(first, second, "an unchanged stream reuses its cached lines");
        // Growing the stream must refresh the tail content. The incremental
        // cache mutates its line buffer in place, so pointer identity is no
        // longer the invariant here; the rendered text is.
        if let Some(stream) = model.stream.as_mut() {
            stream.text.push_str(" more");
        }
        draw_once(&mut model, 80, 24, 2_000);
        let rendered: String = model
            .stream_cache
            .text_lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            rendered.contains("more"),
            "a grown stream refreshes the tail: {rendered:?}"
        );
    }

    /// The incremental stream cache must be byte-for-byte equivalent to a
    /// full re-render at every growth step: sealing a completed block must
    /// never change its lines, and the live tail (including a half table's
    /// holdback) must still render from the unsealed source.
    #[test]
    fn the_incremental_stream_cache_matches_a_full_render_while_growing() {
        let chunks = [
            "Intro paragraph ",
            "with **bold** text.",
            "\n\nSecond paragraph.",
            "\n\n- one\n- two",
            "\n\n```rust\nfn main() {}\n```",
            "\n\n| a | b |\n| - | - |\n| 1 | 2 |",
            "\n\nTail paragraph",
            "\n| half | table",
        ];
        let mut model = Model::new("session-x", "/work");
        model.stream = Some(crate::model::StreamBuffer {
            attempt_id: "attempt-1".to_owned(),
            text: String::new(),
            reasoning: "first thought".to_owned(),
        });
        let palette = Palette::default();
        let mut text = String::new();
        for chunk in chunks {
            text.push_str(chunk);
            if let Some(stream) = model.stream.as_mut() {
                stream.text.clone_from(&text);
            }
            draw_once(&mut model, 80, 24, 0);
            let expected =
                render_markdown_with(&text, md_colors(&palette, ColorMode::None), 80).lines;
            assert_eq!(
                model.stream_cache.text_lines, expected,
                "incremental render diverged after {chunk:?}"
            );
            assert_eq!(
                model.stream_cache.text_height,
                wrapped_height(&expected, 80),
                "incremental height diverged after {chunk:?}"
            );
        }
        // A width change invalidates every sealed measurement, not just the
        // live tail.
        draw_once(&mut model, 40, 24, 0);
        let expected = render_markdown_with(&text, md_colors(&palette, ColorMode::None), 40).lines;
        assert_eq!(
            model.stream_cache.text_lines, expected,
            "width change re-renders"
        );
        assert_eq!(
            model.stream_cache.text_height,
            wrapped_height(&expected, 40),
            "width change re-measures"
        );
    }

    /// The reasoning prefix is plain text, so its completed lines are
    /// immutable. The incremental cache must match a full rebuild at every
    /// growth step, including newlines split across chunks.
    #[test]
    fn the_incremental_reasoning_cache_matches_a_full_render_while_growing() {
        let palette = Palette::default();
        let mut cache = crate::model::StreamCache::default();
        let chunks = [
            "first thought",
            " continues",
            "\nsecond line",
            "\n\nthird",
            " line\n",
            "fourth",
            "\n",
        ];
        let mut text = String::new();
        for chunk in chunks {
            text.push_str(chunk);
            refresh_reasoning_cache(&mut cache, &text, 40, &palette, ColorMode::None);
            assert_eq!(
                cache.reasoning_lines,
                reasoning_lines(&text, &palette, ColorMode::None),
                "incremental reasoning diverged after {chunk:?}"
            );
            assert_eq!(
                cache.reasoning_height,
                wrapped_height(&cache.reasoning_lines, 40),
                "incremental reasoning height diverged after {chunk:?}"
            );
        }
    }

    /// Sealing must be real, not just correct: growing the live last line may
    /// not re-render a completed line. Mutation: rebuilding every reasoning
    /// line per frame (the pre-fix shape) allocates fresh strings and breaks
    /// the pointer identity.
    #[test]
    fn growing_the_reasoning_tail_reuses_the_sealed_lines() {
        let palette = Palette::default();
        let mut cache = crate::model::StreamCache::default();
        refresh_reasoning_cache(
            &mut cache,
            "first line\nsecond",
            80,
            &palette,
            ColorMode::None,
        );
        let sealed = cache.reasoning_lines[1].spans[0].content.as_ptr();
        refresh_reasoning_cache(
            &mut cache,
            "first line\nsecond grows",
            80,
            &palette,
            ColorMode::None,
        );
        assert_eq!(
            cache.reasoning_lines[1].spans[0].content.as_ptr(),
            sealed,
            "the completed reasoning line keeps its allocation"
        );
    }

    /// A shorter reasoning buffer is a new attempt or a rewrite: the cache
    /// must drop every sealed line and rebuild from the new text.
    #[test]
    fn a_shorter_reasoning_buffer_rebuilds_the_cache() {
        let palette = Palette::default();
        let mut cache = crate::model::StreamCache::default();
        refresh_reasoning_cache(&mut cache, "aaa\nbbb", 80, &palette, ColorMode::None);
        refresh_reasoning_cache(&mut cache, "x", 80, &palette, ColorMode::None);
        assert_eq!(
            cache.reasoning_lines,
            reasoning_lines("x", &palette, ColorMode::None)
        );
        assert_eq!(
            cache.reasoning_height,
            wrapped_height(&cache.reasoning_lines, 80)
        );
    }

    /// In follow mode a long stream draws only its bottom viewport. The
    /// backend assertion is the behavior the CPU fix preserves: content
    /// above the viewport must not be laid out, but the newest lines must
    /// still be on screen.
    #[test]
    fn follow_mode_draws_the_bottom_of_a_long_stream() {
        let text = (0..100)
            .map(|index| format!("stream line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut model = Model::new("session-x", "/work");
        model.stream = Some(crate::model::StreamBuffer {
            attempt_id: "attempt-1".to_owned(),
            text,
            reasoning: String::new(),
        });
        let backend = ratatui::backend::TestBackend::new(40, 12);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let screen: String = buffer
            .content
            .chunks(usize::from(buffer.area.width))
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            screen.contains("stream line 99"),
            "the newest line is visible: {screen:?}"
        );
        assert!(
            !screen.contains("stream line 0"),
            "the oldest line is above the viewport: {screen:?}"
        );
    }

    #[test]
    fn secret_prompt_masks_the_value() {
        let mut model = Model::new("session-x", "/work");
        model.secret_prompt = Some(crate::model::SecretPrompt {
            reference: "DEEPSEEK_API_KEY".to_owned(),
            value: "sk-secret".to_owned(),
        });
        let backend = ratatui::backend::TestBackend::new(60, 20);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let screen: String = buffer
            .content
            .chunks(usize::from(buffer.area.width))
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(screen.contains("DEEPSEEK_API_KEY"), "{screen:?}");
        assert!(screen.contains('•'), "{screen:?}");
        assert!(!screen.contains("sk-secret"), "{screen:?}");
    }

    /// The same bottom-viewport rule applies to the reasoning prefix: a long
    /// thinking stream must not lay out its whole history per frame, and the
    /// newest thought must stay visible.
    #[test]
    fn follow_mode_draws_the_bottom_of_a_long_reasoning_prefix() {
        let reasoning = (0..100)
            .map(|index| format!("thought {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut model = Model::new("session-x", "/work");
        model.stream = Some(crate::model::StreamBuffer {
            attempt_id: "attempt-1".to_owned(),
            text: String::new(),
            reasoning,
        });
        let backend = ratatui::backend::TestBackend::new(40, 12);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let screen: String = buffer
            .content
            .chunks(usize::from(buffer.area.width))
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            screen.contains("thought 99"),
            "the newest thought is visible: {screen:?}"
        );
        assert!(
            !screen.contains("thought 0"),
            "the oldest thought is above the viewport: {screen:?}"
        );
    }

    /// Sealing must be real, not just correct: growing the final paragraph
    /// may not re-render an earlier block. Mutation: rebuilding the whole
    /// tail on every growth (the pre-fix shape) allocates new span strings
    /// for the sealed block, breaking the pointer identity.
    #[test]
    fn growing_the_tail_reuses_sealed_block_allocations() {
        let mut model = Model::new("session-x", "/work");
        model.stream = Some(crate::model::StreamBuffer {
            attempt_id: "attempt-1".to_owned(),
            text: "first paragraph with **bold**\n\nsecond paragraph".to_owned(),
            reasoning: String::new(),
        });
        draw_once(&mut model, 80, 24, 0);
        assert!(
            model.stream_cache.stable_len > 0,
            "the first block is sealed once a second block starts"
        );
        let sealed = model.stream_cache.text_lines[0].spans[0].content.as_ptr();
        if let Some(stream) = model.stream.as_mut() {
            stream.text.push_str(" grows");
        }
        draw_once(&mut model, 80, 24, 1_000);
        assert_eq!(
            model.stream_cache.text_lines[0].spans[0].content.as_ptr(),
            sealed,
            "the sealed block keeps its rendered allocation across tail growth"
        );
    }

    /// Link reference definitions are cross-block state: sealing the block
    /// that carries `[a]: url` would leave a later `[a]` unresolved. The
    /// cache must detect one (even when split across chunks) and fall back to
    /// the full render.
    #[test]
    fn a_link_reference_definition_forces_a_full_stream_render() {
        let mut model = Model::new("session-x", "/work");
        model.stream = Some(crate::model::StreamBuffer {
            attempt_id: "attempt-1".to_owned(),
            text: String::new(),
            reasoning: String::new(),
        });
        let palette = Palette::default();
        let mut text = String::new();
        for chunk in ["[a]:", " https://example.com\n\nsee [a]"] {
            text.push_str(chunk);
            if let Some(stream) = model.stream.as_mut() {
                stream.text.clone_from(&text);
            }
            draw_once(&mut model, 80, 24, 0);
            let expected =
                render_markdown_with(&text, md_colors(&palette, ColorMode::None), 80).lines;
            assert_eq!(
                model.stream_cache.text_lines, expected,
                "reference definition falls back to the full render"
            );
        }
        let rendered: String = model
            .stream_cache
            .text_lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            rendered.contains("see a") && !rendered.contains("https://example.com"),
            "the definition resolves and is not printed as prose: {rendered:?}"
        );
    }

    /// Appending a block must reuse the unchanged blocks' rendered lines
    /// instead of re-rendering the whole transcript (bug.md R6). Mutation:
    /// a full rebuild every structure change would allocate fresh line
    /// vectors for the untouched blocks, breaking the pointer identity.
    #[test]
    fn appending_a_block_reuses_the_unchanged_blocks_lines() {
        let mut model = Model::new("session-x", "/work");
        model
            .blocks
            .push(crate::model::Block::User("first".to_owned()));
        model.blocks.push(crate::model::Block::Assistant(
            "an assistant answer".to_owned(),
        ));
        draw_once(&mut model, 80, 24, 0);
        assert_eq!(model.timeline_cache.blocks.len(), 2);
        let first_ptr = model.timeline_cache.blocks[0].lines.as_ptr();
        let second_ptr = model.timeline_cache.blocks[1].lines.as_ptr();
        // Append a third block; the first two must keep their cached lines.
        model.blocks.push(crate::model::Block::Notice(Notice {
            text: "a notice".to_owned(),
            level: Level::Info,
        }));
        draw_once(&mut model, 80, 24, 0);
        assert_eq!(model.timeline_cache.blocks.len(), 3);
        assert_eq!(
            model.timeline_cache.blocks[0].lines.as_ptr(),
            first_ptr,
            "the first block's lines are reused"
        );
        assert_eq!(
            model.timeline_cache.blocks[1].lines.as_ptr(),
            second_ptr,
            "the second block's lines are reused"
        );
    }
}
