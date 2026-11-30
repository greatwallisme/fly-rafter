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
    ApprovalDialog, Block as TimelineBlock, Level, Model, QuestionDialog, ToolStatus,
};
use crate::render::diff::{DiffLineKind, minimal_line_diff};
use crate::render::markdown::{MdColors, render_markdown_with};
use crate::theme::{Palette, tool_color};

/// The maximum input editor rows.
pub const MAX_INPUT_ROWS: u16 = 5;

/// The seven help rows (the PRD key table digest; the trailing command hints
/// are the adjudicated reasoning-toggle and Agent-preset pointers, PRD 19.2
/// item 52).
pub const HELP_ROWS: [&str; 7] = [
    "↑/↓  history · PageUp/PageDown  page · wheel  scroll",
    "Ctrl+Enter / Alt+Enter / \\+Enter  newline · Ctrl+A/E/U  line edit",
    "Ctrl+C  interrupt · double to exit · Esc  interrupt / close",
    "Shift+Tab  permission mode · Ctrl+O/T/R  card/task/subagent",
    "/details · /clear new chat · /export log · /exit quit",
    "/preset list · /preset <id> switch agent preset",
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
        u16::try_from(model.subagents.len().min(6) + 2).unwrap_or(0)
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
    let delegation_area = sections[5];
    let activity_area = sections[6];
    let input_area = sections[8];
    let queue_area = sections[10];
    let help_area = sections[11];
    let footer_area = sections[12];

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

    // Activity row.
    if activity_height > 0 {
        let (text, style) = if model.running {
            ("● running", fg(palette.accent, mode))
        } else {
            ("· idle", fg(palette.dim, mode))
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
            sections[7],
        );
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(rule, fg(palette.dim, mode)))),
            sections[9],
        );
    }
    if input_height > 0 {
        let input = Paragraph::new(model.input.clone())
            .style(fg(palette.accent, mode))
            .wrap(Wrap { trim: false });
        frame.render_widget(input, input_area);
        let (row, column) = caret_position(&model.input, model.caret, input_area.width);
        let row = row.min(input_area.height.saturating_sub(1));
        let column = column.min(input_area.width.saturating_sub(1));
        frame.set_cursor_position(Position::new(input_area.x + column, input_area.y + row));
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

    // Overlays (the dialogs own the keyboard while open).
    if let Some(question) = &model.question {
        draw_question(frame, area, question, palette, mode);
    } else if let Some(approval) = &model.approval {
        draw_approval(frame, area, approval, palette, mode);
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

/// Builds the timeline lines for one frame.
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
    // tick and scrolls do not touch it); otherwise rebuild once (bug.md R7).
    if model.stream_cache.key.as_ref() != Some(&stream_key) {
        let lines = stream_lines(model, area.width, palette, mode, separator);
        let height = wrapped_height(&lines, area.width);
        model.stream_cache = crate::model::StreamCache {
            key: Some(stream_key),
            lines,
            height,
        };
    }
    let stream = &model.stream_cache.lines;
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
    let settled = model
        .timeline_cache
        .blocks
        .iter()
        .map(|entry| (entry.lines.as_slice(), entry.height))
        .chain(std::iter::once((stream.as_slice(), stream_height)));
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
        let paragraph = Paragraph::new(lines.to_vec())
            .wrap(Wrap { trim: false })
            .scroll((u16::try_from(skip).unwrap_or(u16::MAX), 0));
        frame.render_widget(
            paragraph,
            Rect {
                x: area.x,
                y,
                width: area.width,
                height: draw,
            },
        );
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

/// The live streaming tail (reasoning first, then the holdback
/// markdown); the inter-block separator is prepended when settled blocks
/// precede it.
fn stream_lines(
    model: &Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    separator: bool,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(reasoning) = model.stream_reasoning()
        && model.show_reasoning
    {
        push_stream_block(
            &mut lines,
            reasoning_lines(reasoning, palette, mode),
            separator,
        );
    }
    if let Some(text) = model.stream_text() {
        push_stream_block(
            &mut lines,
            markdown_lines(text, width, palette, mode),
            separator,
        );
    }
    lines
}

/// Appends one stream part with the inter-block separator.
fn push_stream_block(lines: &mut Vec<Line<'static>>, part: Vec<Line<'static>>, separator: bool) {
    if part.is_empty() {
        return;
    }
    if !lines.is_empty() || separator {
        lines.push(Line::default());
    }
    lines.extend(part);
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
    let colors = if mode == ColorMode::None {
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
    };
    render_markdown_with(text, colors, width).lines
}

/// Reasoning lines: one dim-italic `Reasoning` header followed by the
/// dim-italic body (the dsh transcript section shape, `transcript.ts:210-213`;
/// the old `… ` line prefix is retired).
fn reasoning_lines(text: &str, palette: &Palette, mode: ColorMode) -> Vec<Line<'static>> {
    let style = if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::ITALIC)
    } else {
        fg(palette.dim, mode).add_modifier(Modifier::ITALIC)
    };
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
    let lines: Vec<Line> = model
        .subagents
        .iter()
        .take(6)
        .map(|row| {
            let label = row.label.as_deref().unwrap_or("");
            Line::from(Span::styled(
                format!("{} · {} {}", row.id, row.mode, label),
                fg(palette.dim, mode),
            ))
        })
        .collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(" subagents ", fg(palette.accent, mode)));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The approval modal (bottom-anchored floating card, keyboard-exclusive).
fn draw_approval(
    frame: &mut Frame,
    area: Rect,
    dialog: &ApprovalDialog,
    palette: &Palette,
    mode: ColorMode,
) {
    let width = area.width.saturating_sub(4).clamp(20, 90);
    let height = area.height.saturating_sub(4).clamp(8, 20);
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
            "1-9 select · space toggle · enter activate · tab pages · esc reject",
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
        let first = model.stream_cache.lines.as_ptr();
        assert!(model.stream_cache.key.is_some(), "the tail is cached");
        // A second frame with the same stream and a different clock must reuse
        // the exact same lines allocation.
        draw_once(&mut model, 80, 24, 1_500);
        let second = model.stream_cache.lines.as_ptr();
        assert_eq!(first, second, "an unchanged stream reuses its cached lines");
        // Growing the stream invalidates and rebuilds the tail.
        if let Some(stream) = model.stream.as_mut() {
            stream.text.push_str(" more");
        }
        draw_once(&mut model, 80, 24, 2_000);
        assert_ne!(
            first,
            model.stream_cache.lines.as_ptr(),
            "a grown stream rebuilds the tail"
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
