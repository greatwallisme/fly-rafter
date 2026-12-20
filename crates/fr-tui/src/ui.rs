// Rust guideline compliant 2026-11-09
//! The band-stack renderer (PRD 18.2): header, timeline, docked task
//! panel, activity row, input, queued preview, help rows, and the greedy
//! footer, plus the approval and question overlays.
//!
//! `draw` never panics on degenerate frames: every band clamps and the
//! extreme-short-terminal ladder drops the optional bands in order.

use std::fmt::Write as _;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::env::ColorMode;
use crate::input_layout;
use crate::model::{
    ApprovalDialog, Block as TimelineBlock, CellRect, FrameGeometry, InfoPanel, JobOutputPreview,
    JobRow, Level, Model, QuestionDialog, QuestionHit, QuestionHitRow, QueueMode, SecretPrompt,
    TaskNotification, TodoRow, ToolStatus, WorkflowRun,
};
use crate::render::diff::{DiffLineKind, minimal_line_diff};
use crate::render::markdown::{
    MdColors, code_line_spans, render_markdown_with, top_level_block_ranges,
};
use crate::terminal_view::TerminalView;
use crate::theme::{Palette, thinking_border_color, tool_color};

/// The minimum composer rows (pi's `Math.max(5, floor(terminalRows * 0.3))`).
pub const MIN_INPUT_ROWS: u16 = 5;

/// The dynamic composer row ceiling for a terminal of `terminal_height` rows:
/// at least five rows, growing with the terminal (pi editor `maxVisibleLines`).
#[must_use]
pub fn max_input_rows(terminal_height: u16) -> u16 {
    // floor(rows * 0.3) without floating point; height is u16 so u32 cannot
    // overflow when multiplied by 3.
    let scaled = u32::from(terminal_height) * 3 / 10;
    let scaled = u16::try_from(scaled).unwrap_or(u16::MAX);
    if scaled > MIN_INPUT_ROWS {
        scaled
    } else {
        MIN_INPUT_ROWS
    }
}

/// The help rows (the PRD key table digest; the trailing command hints
/// include the reasoning toggle, Agent preset, model/status/resume and
/// schedule/queue pointers, PRD 19.2 item 52).
pub const HELP_ROWS: [&str; 11] = [
    "↑/↓ history/picker · Ctrl+↑/↓ prompt · PgUp/PgDn page · wheel scroll",
    "Enter send/steer · Alt+Enter follow-up · Shift/Ctrl+Enter or Ctrl+J newline · Ctrl+- undo",
    "Ctrl+C interrupt/clear · Esc close/clear · Ctrl+D exit · Ctrl+W/K/U/Y kill/yank",
    "Shift+Tab permission · Ctrl+O/T/R card/task/subagent · Ctrl+Home/End top/bottom · Alt+Up restore queue · Ctrl+Shift+F search",
    "/model · /status · /resume · /rename <title> · /hotkeys · /settings · /theme",
    "/schedule · /jobs · /workflows · /queue · /attach · /pin · /archive",
    "/config · /plugins · /mcp  read-only management",
    "/key [<ref>|unset <ref>] · /changes · /terminal [list|new|<id>]",
    "/details · /plan show · /files · /clear or /new · /export · /exit",
    "/preset  picker · /preset <id> switch agent preset",
    "?  close this help",
];

/// Builds the dynamic help panel rows: the key hints, the keymap registry
/// with current overrides, the command digest and the active session route.
#[must_use]
pub fn help_lines(model: &Model) -> Vec<String> {
    let mut lines: Vec<String> = HELP_ROWS.iter().map(|row| (*row).to_owned()).collect();
    lines.push(String::new());
    lines.push(
        "Key bindings (custom bindings honored; /hotkeys lists the full registry):".to_owned(),
    );
    lines.extend(crate::keymap::hotkey_lines(&model.keybindings));
    lines.push(String::new());
    let route = model
        .provider
        .as_ref()
        .zip(model.model.as_ref())
        .map_or_else(
            || "route (unresolved)".to_owned(),
            |(provider, model_name)| {
                model.reasoning_effort.as_ref().map_or_else(
                    || format!("{provider}/{model_name}"),
                    |effort| format!("{provider}/{model_name} ({effort})"),
                )
            },
        );
    lines.push(format!(
        "Session: {} · cwd {} · perm {} · theme {} · tui {}",
        model.session_id,
        model.cwd,
        permission_preset_label(&model.preset),
        model.theme.spelling(),
        model.tui_mode
    ));
    lines.push(format!(
        "Route: {route} · preset {} · ctx {}/{}",
        model.agent_preset.as_deref().unwrap_or("native"),
        format_token_count(model.context_used_tokens().unwrap_or(0)),
        format_token_count(model.ctx_window)
    ));
    lines
}

/// Bold accent style for a selected row.
fn selected_style(selected: bool, palette: &Palette, mode: ColorMode) -> Style {
    if selected {
        fg(palette.accent, mode).add_modifier(Modifier::BOLD)
    } else {
        fg(palette.dim, mode)
    }
}

/// One styled text fragment.
fn fg(palette_color: ratatui::style::Color, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default()
    } else {
        Style::new().fg(palette_color)
    }
}

/// Display cells of one text fragment.
fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Truncates `text` to at most `width` cells, reserving one cell for `…`.
pub(crate) fn truncate_to_width(text: &str, width: usize) -> String {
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
fn rule_with_hint(width: usize, hint: Option<&str>) -> String {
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
fn place_focused_cursor(frame: &mut Frame, hardware: bool, x: u16, y: u16) {
    frame.set_cursor_position(Position::new(x, y));
    if !hardware && let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
        cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
    }
}

/// Splits a completion label into base/matched spans for the fuzzy query's
/// matched characters (case-insensitive subsequence), keeping unmatched text
/// in the base style.
fn completion_label_spans(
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
fn input_row_spans(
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

/// Converts a ratatui rectangle into the model's plain cell rectangle.
const fn cell(rect: Rect) -> CellRect {
    CellRect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

/// The rectangle inside a one-cell border.
const fn bordered_inner(rect: Rect) -> Rect {
    Rect {
        x: rect.x.saturating_add(1),
        y: rect.y.saturating_add(1),
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(2),
    }
}

/// Centers a clipped rectangle inside the frame.
fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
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
fn adaptive_overlay_rect(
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
fn picker_overlay_rect(area: Rect, row_count: usize) -> Rect {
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
fn approval_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(20, 90).min(area.width);
    let height = area.height.saturating_sub(4).clamp(8, 20).min(area.height);
    centered_rect(area, width, height)
}

/// The credential prompt's outer rectangle.
fn secret_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(24, 72).min(area.width);
    let height = 7.min(area.height);
    centered_rect(area, width, height)
}

/// The shared read-only preview overlay rectangle: centered floating card
/// with a bounded size instead of clearing the whole terminal.
fn preview_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(20, 100).min(area.width);
    let height = area.height.saturating_sub(4).clamp(8, 28).min(area.height);
    centered_rect(area, width, height)
}

/// Draws a one-column vertical scrollbar over the right edge of `body`.
fn render_scrollbar(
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
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(symbol, fg(color, mode)))),
            Rect {
                x: column,
                y: body.y + u16::try_from(row).unwrap_or(u16::MAX),
                width: 1,
                height: 1,
            },
        );
    }
}

/// Maximum visible content rows of the subagent message composer.
const MAX_SUBAGENT_PROMPT_ROWS: u16 = 5;

/// The visual row count of the subagent prompt at one frame width.
fn subagent_prompt_rows(text: &str, width: u16, caret: usize) -> u16 {
    let inner_width = width.saturating_sub(2).max(1);
    let rows = input_layout::layout(text, caret, inner_width).rows.len();
    u16::try_from(rows.max(1))
        .unwrap_or(u16::MAX)
        .clamp(1, MAX_SUBAGENT_PROMPT_ROWS)
}

/// The bottom-anchored subagent message composer's outer rectangle.
fn subagent_prompt_rect(area: Rect, height: u16) -> Rect {
    let height = height.min(area.height);
    Rect {
        y: area.y + area.height.saturating_sub(height),
        height,
        ..area
    }
}

/// The pending-queue band's visible row count (up to four rows, an overflow
/// summary row, and the restore hint row).
fn queue_band_rows(model: &Model) -> usize {
    if model.queue.is_empty() {
        return 0;
    }
    let shown = model.queue.len().min(4);
    shown + usize::from(model.queue.len() > 4) + 1
}

/// The pending queue rows: per-item `Steering:` / `Follow-up:` labels with
/// full-text previews, overflow count, and the Alt+Up restore hint.
fn queue_band_lines(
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
fn spinner_frame(now_ms: i64) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let frame_count = i64::try_from(FRAMES.len()).unwrap_or(10);
    let tick = now_ms.div_euclid(100).rem_euclid(frame_count);
    let index = usize::try_from(tick).unwrap_or(0).min(FRAMES.len() - 1);
    FRAMES[index]
}

/// Formats the active retry wait with its countdown and cancel hint.
fn retry_status_text(retry: crate::model::RetryStatus, now_ms: i64, spinner: &str) -> String {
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
fn activity_base_text(model: &Model, now_ms: i64, spinner: &str) -> String {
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
fn activity_text(model: &Model, now_ms: i64) -> String {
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

/// Paints the active screen selection over already-rendered base cells.
fn apply_selection_highlight(frame: &mut Frame, model: &Model) {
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

/// Captures the final frame's cell symbols so a selection can be copied from
/// the exact on-screen text without re-implementing ratatui word wrapping.
fn capture_frame_rows(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    let buffer = frame.buffer_mut();
    let mut rows = Vec::with_capacity(usize::from(area.height));
    for y in area.y..area.y + area.height {
        let mut row = Vec::with_capacity(usize::from(area.width));
        for x in area.x..area.x + area.width {
            row.push(buffer[(x, y)].symbol().to_owned());
        }
        rows.push(row);
    }
    model.frame_rows = rows;
}

/// Draws one frame and refreshes the model's per-frame measured extent.
#[expect(
    clippy::too_many_lines,
    reason = "the band-stack draw is one ordered frame"
)]
pub fn draw(frame: &mut Frame, model: &mut Model, palette: &Palette, mode: ColorMode, now_ms: i64) {
    let area = frame.area();
    frame.buffer_mut().reset();
    if model
        .toast
        .as_ref()
        .is_some_and(|(_, expires)| now_ms >= *expires)
    {
        model.toast = None;
    }
    // No full-frame Clear widget: normal frames receive an already-blank
    // buffer from `swap_buffers`, so writing blanks would only defeat the
    // diff (bug.md R8a). Reset the incoming buffer in memory instead to
    // guarantee every frame renders from a blank canvas regardless of the
    // terminal bookkeeping path that preceded it.
    // The extreme-short ladder (PRD 18.2): below 8 rows the optional
    // bands yield in order — queued preview, help, activity, input.
    let tight = area.height < 8;
    let short = tight;
    let queue_allowed = !(tight && area.height < 8);
    let help_allowed = !(tight && area.height < 7);
    let input_allowed = !(tight && area.height < 5);
    let help_rows = if model.help {
        help_lines(model)
    } else {
        Vec::new()
    };
    let help_height = if help_allowed && model.help {
        let cap = usize::from((area.height / 2).clamp(4, 12));
        u16::try_from(help_rows.len().min(cap)).unwrap_or(0)
    } else {
        0
    };
    // pi's `editorPaddingX` (0..=3) shrinks the editable width and indents
    // the composer; the padding never consumes the whole terminal width.
    let input_pad = if input_allowed {
        usize::from(model.editor_padding_x.min(3))
            .min(usize::from(area.width.saturating_sub(1)) / 2)
    } else {
        0
    };
    let input_pad = u16::try_from(input_pad).unwrap_or(0);
    let input_width = area
        .width
        .saturating_sub(input_pad.saturating_mul(2))
        .max(1);
    model.input_width = input_width;
    let input_layout = input_layout::layout(&model.input, model.caret, input_width);
    let input_height = if input_allowed {
        u16::try_from(input_layout.rows.len())
            .unwrap_or(u16::MAX)
            .clamp(1, max_input_rows(area.height))
    } else {
        0
    };
    let focus = input_focus(model);
    let rule_height = u16::from(input_height > 0);
    let bottom_rule_height = if tight && area.height <= 6 {
        0
    } else {
        rule_height
    };
    let queue_height = if queue_allowed {
        u16::try_from(queue_band_rows(model)).unwrap_or(0)
    } else {
        0
    };
    // The activity band is retired: status lives in the composer's top
    // border, so idle no longer costs a permanent row.
    let activity_height = 0_u16;
    let compact = !tight && area.height < 12;
    let footer_lines = footer_lines(model, area.width, palette, mode, now_ms);
    let footer_height = u16::try_from(footer_lines.len()).unwrap_or(1);
    let subagent_height = if short || !model.subagent_panel {
        0
    } else {
        subagent_panel_height(model)
    };
    // The running-subagent summary rides below the input while any
    // subagent runs (hidden while the expanded Ctrl+R panel is open).
    let running_summaries = running_summary_rows(model, now_ms);
    let delegation_height = if short || running_summaries.is_empty() || model.subagent_panel {
        0
    } else {
        let cap = 4_usize;
        let overflow = usize::from(running_summaries.len() > cap);
        u16::try_from(running_summaries.len().min(cap) + overflow + 2).unwrap_or(0)
    };
    let base_chrome = 2
        + subagent_height
        + delegation_height
        + activity_height
        + rule_height
        + input_height
        + bottom_rule_height
        + queue_height
        + help_height
        + footer_height;
    let goal_visible = !tight
        && model
            .goal_phase
            .as_deref()
            .is_some_and(|phase| phase != "complete");
    let task_panel_height = if !tight && model.task_panel && !model.todos.is_empty() {
        if area.width < 24 {
            1
        } else {
            todo_panel_height(model, compact)
        }
    } else {
        0
    };
    let job_panel_height = if !tight && model.job_panel {
        if area.width < 24 {
            1
        } else {
            job_panel_height(model, compact)
        }
    } else {
        0
    };
    let mut goal_height = u16::from(goal_visible);
    let mut task_height = if task_panel_height > 0 {
        task_panel_height
    } else {
        u16::from(!tight && !model.task_panel && !model.todos.is_empty())
    };
    let mut job_height = if job_panel_height > 0 {
        job_panel_height
    } else {
        u16::from(!tight && !model.job_panel && model.active_job_count() > 0)
    };
    // Compact terminals prefer explicit panels over auto strips; auto strips
    // yield in the frozen order goal -> todo -> job when the frame overflows.
    while base_chrome + 1 + goal_height + task_height + job_height > area.height {
        if goal_height > 0 {
            goal_height = 0;
        } else if task_panel_height == 0 && task_height > 0 {
            task_height = 0;
        } else if job_panel_height == 0 && job_height > 0 {
            job_height = 0;
        } else {
            break;
        }
    }
    // The completion menu is an OVERLAY above the input band, not a
    // band-stack row: a menu row in the chrome made the content band resize
    // twice per keystroke (wipe on edit, re-open after the debounce), which
    // bounced the whole frame. With the overlay the menu opens and closes
    // without moving any other band, so no completion constraint exists in
    // the stack at all.
    let chrome = base_chrome + goal_height + task_height + job_height;
    let content_height = area.height.saturating_sub(chrome).max(1);
    let constraints = [
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(content_height),
        Constraint::Length(goal_height),
        Constraint::Length(task_height),
        Constraint::Length(subagent_height),
        Constraint::Length(job_height),
        Constraint::Length(activity_height),
        Constraint::Length(rule_height),
        Constraint::Length(input_height),
        Constraint::Length(bottom_rule_height),
        Constraint::Length(delegation_height),
        Constraint::Length(queue_height),
        Constraint::Length(help_height),
        Constraint::Length(footer_height),
    ];
    let sections = Layout::vertical(constraints).split(area);
    let content_area = sections[2];
    let goal_area = sections[3];
    let dock_area = sections[4];
    let subagent_area = sections[5];
    let job_area = sections[6];
    let input_band = sections[9];
    let input_area = Rect {
        x: input_band.x.saturating_add(input_pad),
        y: input_band.y,
        width: input_width,
        height: input_band.height,
    };
    let delegation_area = sections[11];
    let queue_area = sections[12];
    let help_area = sections[13];
    let footer_area = sections[14];
    let picker_rect = model.picker.as_ref().map_or_else(
        || Rect::new(area.x, area.y, 0, 0),
        |picker| picker_overlay_rect(area, picker.rows.len()),
    );
    let approval_rect = approval_overlay_rect(area);
    let secret_rect = secret_overlay_rect(area);
    let subagent_prompt_height = model.subagent_prompt.as_ref().map_or(3, |prompt| {
        let caret = model
            .subagent_prompt_caret
            .unwrap_or(prompt.text.len())
            .min(prompt.text.len());
        subagent_prompt_rows(&prompt.text, area.width, caret) + 2
    });
    let subagent_prompt_box = subagent_prompt_rect(area, subagent_prompt_height);
    model.frame = FrameGeometry {
        full: cell(area),
        input: cell(input_area),
        timeline: cell(content_area),
        timeline_content: CellRect::default(),
        timeline_scrollbar: CellRect::default(),
        jump_latest: CellRect::default(),
        picker: cell(picker_rect),
        picker_inner: cell(bordered_inner(picker_rect)),
        question: cell(area),
        question_inner: cell(bordered_inner(area)),
        approval: cell(approval_rect),
        approval_inner: cell(bordered_inner(approval_rect)),
        secret: cell(secret_rect),
        secret_inner: cell(bordered_inner(secret_rect)),
        subagent_prompt: cell(subagent_prompt_box),
        subagent_prompt_inner: cell(bordered_inner(subagent_prompt_box)),
        terminal_body: CellRect::default(),
        terminal_scrollbar: CellRect::default(),
        question_scroll: 0,
        approval_scroll: 0,
    };
    model.question_hits.clear();
    model.approval_hits.clear();

    // Header. Brand, workspace (branch), and the session identity (title,
    // else first user prompt): the workspace moved up from the footer, and
    // the identity stays absent before a conversation starts so the project
    // label cannot repeat the workspace. The opaque session id stays in
    // `/status` and the resume picker.
    let brand = concat!(" fly-rafter v", env!("CARGO_PKG_VERSION"));
    let mut header_spans = vec![Span::styled(
        brand,
        fg(palette.accent, mode).add_modifier(Modifier::BOLD),
    )];
    let header_style = fg(palette.footer, mode);
    let mut remaining = usize::from(area.width).saturating_sub(display_width(brand));
    if remaining > 0 {
        let workspace = truncate_to_width(&workspace_label(model), HEADER_WORKSPACE_WIDTH);
        append_header_segment(&mut header_spans, &mut remaining, &workspace, header_style);
    }
    if remaining > 0
        && let Some(identity) = header_identity(model)
    {
        let identity = truncate_to_width(&identity, HEADER_IDENTITY_WIDTH);
        append_header_segment(&mut header_spans, &mut remaining, &identity, header_style);
    }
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

    // Search matches must be current before the timeline cache renders the
    // highlighted rows (the overlay itself is drawn after the timeline).
    if model.search.is_some() {
        crate::search::refresh(model);
    }
    // Timeline. The output padding is a 0/1 cell gutter per side (pi
    // `outputPad`); degenerate widths fall back to the full band.
    let timeline_pad = u16::from(content_area.width > 2 && model.output_pad > 0);
    let timeline_area = Rect {
        x: content_area.x.saturating_add(timeline_pad),
        y: content_area.y,
        width: content_area
            .width
            .saturating_sub(timeline_pad.saturating_mul(2)),
        height: content_area.height,
    };
    render_timeline(frame, model, timeline_area, palette, mode, now_ms);
    model.frame.timeline_content = cell(timeline_area);
    if timeline_area.width > 0 && timeline_area.height > 0 {
        model.frame.timeline_scrollbar = cell(Rect {
            x: timeline_area
                .x
                .saturating_add(timeline_area.width.saturating_sub(1)),
            y: timeline_area.y,
            width: 1,
            height: timeline_area.height,
        });
    }
    // The bottom-centre clickable "jump to latest" pill while scrolled up.
    if model.max_scroll > 0 && !model.follow && content_area.width > 2 && content_area.height > 0 {
        let label = "↓ Jump to latest message · Ctrl+End";
        let available = usize::from(content_area.width.saturating_sub(2));
        let shown = truncate_to_width(label, available);
        let width = u16::try_from(display_width(&shown)).unwrap_or(u16::MAX);
        if width > 0 {
            let x = content_area.x + content_area.width.saturating_sub(width) / 2;
            let rect = Rect {
                x,
                y: content_area.y + content_area.height.saturating_sub(1),
                width,
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    shown,
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD),
                ))),
                rect,
            );
            model.frame.jump_latest = cell(rect);
        }
    }

    // Goal strip (P-05), above the tasks dock.
    if goal_height > 0 {
        render_goal_strip(frame, goal_area, model, palette, mode);
    }

    // Docked task panel or its compact strip (P-01).
    if task_height > 0 {
        if task_panel_height > 0 {
            render_task_panel(frame, dock_area, model, palette, mode, compact);
        } else {
            render_task_strip(frame, dock_area, model, palette, mode);
        }
    }

    // Docked subagent catalog (Ctrl+R).
    if subagent_height > 0 {
        render_subagent_panel(frame, subagent_area, model, palette, mode, now_ms);
    }

    // Docked background jobs (`/jobs`) or its compact strip (P-02).
    if job_height > 0 {
        if job_panel_height > 0 {
            render_job_panel(frame, job_area, model, palette, mode, now_ms, compact);
        } else {
            render_jobs_strip(frame, job_area, model, palette, mode, now_ms);
        }
    }

    // Input rules and editor. The window follows the caret while keeping a
    // stable scroll offset (pi editor `scrollOffset`); the borders embed the
    // hidden-row counts and use the thinking-level colour.
    let visible = usize::from(input_height);
    let caret_row = usize::from(input_layout.caret_row);
    let (scroll, hidden_above, hidden_below) = if input_height > 0 {
        let max_scroll = input_layout.rows.len().saturating_sub(visible);
        let mut scroll = usize::from(model.input_scroll).min(max_scroll);
        if caret_row < scroll {
            scroll = caret_row;
        } else if caret_row >= scroll + visible {
            scroll = caret_row + 1 - visible;
        }
        scroll = scroll.min(max_scroll);
        model.input_scroll = u16::try_from(scroll).unwrap_or(u16::MAX);
        let below = input_layout.rows.len().saturating_sub(scroll + visible);
        (scroll, scroll, below)
    } else {
        (0, 0, 0)
    };
    if rule_height > 0 {
        let border_style = fg(
            thinking_border_color(model.reasoning_effort.as_deref(), palette),
            mode,
        );
        // Tight terminals (the degrade ladder) keep the bare rule; normal
        // frames embed the status text in the top border (pi custom-editor).
        let status = (!tight).then(|| activity_text(model, now_ms));
        // Hidden-row hints win the border when the composer is scrolled: they
        // must never be truncated away by the status toast text.
        let top_label = if hidden_above > 0 {
            format!("↑ {hidden_above} more")
        } else {
            status.unwrap_or_default()
        };
        let toast = model.toast_text(now_ms).map(str::to_owned);
        let bottom_label = if hidden_below > 0 {
            format!("↓ {hidden_below} more")
        } else {
            toast.unwrap_or_default()
        };
        let width = usize::from(area.width);
        let top = rule_with_hint(width, (!top_label.is_empty()).then_some(top_label.as_str()));
        let bottom = rule_with_hint(
            width,
            (!bottom_label.is_empty()).then_some(bottom_label.as_str()),
        );
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(top, border_style))),
            sections[8],
        );
        if bottom_rule_height > 0 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(bottom, border_style))),
                sections[10],
            );
        }
    }
    if input_height > 0 {
        let lines: Vec<Line> = if model.input.is_empty() && focus == InputFocus::Main {
            vec![Line::from(Span::styled(
                truncate_to_width(
                    "Type a message… (/ commands, @ files)",
                    usize::from(input_area.width),
                ),
                fg(palette.dim, mode).add_modifier(Modifier::ITALIC),
            ))]
        } else {
            input_layout
                .rows
                .iter()
                .enumerate()
                .skip(scroll)
                .take(visible)
                .map(|(index, row)| {
                    Line::from(input_row_spans(
                        &model.input[row.start..row.end],
                        index == 0,
                        palette,
                        mode,
                    ))
                })
                .collect()
        };
        frame.render_widget(Paragraph::new(lines), input_area);
        if focus == InputFocus::Main {
            let row = input_layout
                .caret_row
                .saturating_sub(u16::try_from(scroll).unwrap_or(u16::MAX))
                .min(input_area.height.saturating_sub(1));
            let column = input_layout
                .caret_col
                .min(input_area.width.saturating_sub(1));
            place_focused_cursor(
                frame,
                model.show_hardware_cursor,
                input_area.x + column,
                input_area.y + row,
            );
        }
    }

    // Completion menu (the `/`, `@` and ordinary path candidates) as an
    // overlay directly above the input band: at most `autocomplete-max-visible`
    // candidate rows plus a `(selected/total)` counter, cleared background,
    // width-truncated rows, and a loading / no-match status row. A stale menu
    // keeps rendering — replacing its rows is what the debounce is for — with
    // a searching status so the old rows are not deceptive.
    let completion_visible = model.completion.is_some()
        || ((model.completion_loading || model.completion_empty)
            && model.completion_query.is_some());
    let mut completion_hits: Vec<(u16, usize)> = Vec::new();
    if completion_visible && !short && input_area.width > 0 {
        let width = usize::from(input_area.width);
        let searching = model.completion_loading || model.completion_stale;
        let max_visible = usize::from(model.autocomplete_max_visible.clamp(3, 20)).max(1);
        let mut lines: Vec<Line> = Vec::new();
        let mut hit_indices: Vec<usize> = Vec::new();
        if let Some(menu) = &model.completion {
            let height = menu.items.len().min(max_visible);
            let (first, end) = menu.viewport(height);
            for (offset, item) in menu.items[first..end].iter().enumerate() {
                let index = first + offset;
                hit_indices.push(index);
                let selected = index == menu.selected;
                let marker = if selected { "> " } else { "  " };
                let marker_style = if selected {
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD)
                } else {
                    fg(palette.dim, mode)
                };
                let base_style = if selected {
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD)
                } else {
                    fg(palette.dim, mode)
                };
                let match_style =
                    fg(palette.ok, mode).add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
                // File/path rows carry their path as both label and description;
                // display them as basename + full path (pi's two columns) while
                // the applied value stays the full path.
                let (display_label, display_desc) =
                    if !item.description.is_empty() && item.description == item.label {
                        let trimmed = item.label.trim_end_matches('/');
                        let base = trimmed.rsplit('/').next().unwrap_or(trimmed);
                        let label = if item.label.ends_with('/') {
                            format!("{base}/")
                        } else {
                            base.to_owned()
                        };
                        (label, item.label.clone())
                    } else {
                        (item.label.clone(), item.description.clone())
                    };
                let label_budget = width.saturating_sub(2);
                let label_shown = truncate_to_width(&display_label, label_budget);
                let label_width = display_width(&label_shown).saturating_add(2);
                let truncated = display_width(&display_label) > label_budget;
                let desc_room = width.saturating_sub(label_width.saturating_add(2));
                let mut spans = vec![Span::styled(marker.to_owned(), marker_style)];
                spans.extend(completion_label_spans(
                    &label_shown,
                    &model.completion_filter,
                    base_style,
                    base_style.patch(match_style),
                ));
                if !truncated && !display_desc.is_empty() && desc_room > 0 {
                    spans.push(Span::styled(
                        format!("  {}", truncate_to_width(&display_desc, desc_room)),
                        fg(palette.dim, mode),
                    ));
                }
                lines.push(Line::from(spans));
            }
            if searching {
                lines.push(Line::from(Span::styled(
                    truncate_to_width("  … searching", width),
                    fg(palette.dim, mode),
                )));
            }
            let selected = menu.selected.min(menu.items.len().saturating_sub(1)) + 1;
            lines.push(Line::from(Span::styled(
                truncate_to_width(&format!("  ({selected}/{})", menu.items.len()), width),
                fg(palette.dim, mode),
            )));
        } else if model.completion_loading {
            lines.push(Line::from(Span::styled(
                truncate_to_width("  searching…", width),
                fg(palette.dim, mode),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                truncate_to_width("  No matches.", width),
                fg(palette.dim, mode),
            )));
        }
        let available = input_area.y.saturating_sub(2);
        let height = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .min(available);
        if height > 0 {
            lines.truncate(usize::from(height));
            let completion_area = Rect {
                y: input_area.y.saturating_sub(height),
                height,
                ..input_area
            };
            for (row, index) in hit_indices
                .into_iter()
                .take(usize::from(height))
                .enumerate()
            {
                completion_hits.push((
                    completion_area.y + u16::try_from(row).unwrap_or(u16::MAX),
                    index,
                ));
            }
            frame.render_widget(Clear, completion_area);
            frame.render_widget(Paragraph::new(lines), completion_area);
        }
    }
    model.completion_hits = completion_hits;

    // The fixed subagent card (above the input, while delegations run).
    if delegation_height > 0 {
        render_delegation_card(frame, delegation_area, model, now_ms, palette, mode);
    }

    // Queued pending preview.
    if queue_height > 0 {
        let lines = queue_band_lines(model, usize::from(queue_area.width), palette, mode);
        frame.render_widget(Paragraph::new(lines), queue_area);
    }

    // Help rows.
    if help_height > 0 {
        let visible = usize::from(help_height);
        let max_scroll = help_rows.len().saturating_sub(visible);
        let scroll = usize::from(model.help_scroll).min(max_scroll);
        model.help_scroll = u16::try_from(scroll).unwrap_or(u16::MAX);
        let lines: Vec<Line> = help_rows
            .iter()
            .skip(scroll)
            .take(visible)
            .map(|row| {
                Line::from(Span::styled(
                    truncate_to_width(row, usize::from(help_area.width)),
                    fg(palette.dim, mode),
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), help_area);
    }

    // Footer.
    frame.render_widget(Paragraph::new(footer_lines), footer_area);

    // Screen selection highlight over the base bands (before overlays so a
    // stray selection never tints a modal card).
    apply_selection_highlight(frame, model);

    // Overlays (the dialogs own the keyboard while open). The info panel
    // sits below the picker so a `/changes` summary can open its file
    // chooser on top.
    if let Some(panel) = &model.info_panel {
        let info = draw_info_panel(
            frame,
            area,
            panel,
            model.preview_search.as_ref(),
            palette,
            mode,
        );
        sync_preview_search(model, info);
    }
    if let Some(picker) = &model.picker {
        draw_picker(
            frame,
            area,
            picker,
            palette,
            mode,
            focus == InputFocus::Picker,
            model.show_hardware_cursor,
            model.picker_hover,
        );
    }
    if let Some(question) = &model.question {
        let rendered = draw_question(
            frame,
            area,
            question,
            palette,
            mode,
            focus == InputFocus::QuestionOther,
            model.question_scroll,
            model.show_hardware_cursor,
            model.question_hover,
        );
        model.frame.question_scroll = rendered.scroll;
        model.question_hits = rendered.hits;
    } else if let Some(approval) = &model.approval {
        let elapsed_ms = now_ms.saturating_sub(model.approval_opened_ms).max(0);
        let waiting_secs = (model.approval_opened_ms > 0 && now_ms > model.approval_opened_ms)
            .then(|| u64::try_from(elapsed_ms / 1000).unwrap_or(u64::MAX));
        let timeout_remaining = (model.approval_opened_ms > 0 && model.interaction_timeout_ms > 0)
            .then(|| {
                let budget_secs = model.interaction_timeout_ms / 1000;
                budget_secs.saturating_sub(waiting_secs.unwrap_or(0))
            });
        let rendered = draw_approval(
            frame,
            area,
            approval,
            palette,
            mode,
            model.approval_scroll,
            model.approval_hover,
            &model.keybindings,
            waiting_secs,
            timeout_remaining,
        );
        model.frame.approval_scroll = rendered.scroll;
        model.approval_hits = rendered.hits;
    }
    if let Some(prompt) = &model.secret_prompt {
        let caret = model.secret_caret.unwrap_or(prompt.value.len());
        draw_secret_prompt(
            frame,
            area,
            prompt,
            palette,
            mode,
            focus == InputFocus::Secret,
            caret,
            model.secret_reveal,
            model.show_hardware_cursor,
        );
    }
    let preview_meta = model
        .subagent_preview
        .as_ref()
        .filter(|preview| preview.heading == "Subagent")
        .map(|preview| {
            let mode = model
                .subagents
                .iter()
                .find(|row| row.id == preview.id)
                .map_or_else(|| "unknown".to_owned(), |row| row.mode.clone());
            (
                mode,
                model.subagent_effective_status(&preview.id),
                model.subagent_started_ms(&preview.id),
            )
        });
    if let Some(preview) = &model.subagent_preview {
        let meta = preview_meta
            .as_ref()
            .map(|(mode, status, started)| (mode.as_str(), status.as_str(), *started));
        let info = draw_subagent_preview(
            frame,
            area,
            preview,
            model.preview_search.as_ref(),
            palette,
            mode,
            now_ms,
            meta,
        );
        sync_preview_search(model, info);
    }
    let lower_overlay_blocked = model.plan_preview.is_some()
        || model.question.is_some()
        || model.approval.is_some()
        || model.secret_prompt.is_some()
        || model.rename_prompt.is_some()
        || model.picker.is_some()
        || model.info_panel.is_some()
        || model.terminal.is_some()
        || model.file_preview.is_some()
        || model.subagent_prompt.is_some()
        || model.subagent_preview.is_some();
    if !lower_overlay_blocked
        && model.workflow_overlay.is_none()
        && let Some(preview) = &model.job_output
    {
        let info = draw_job_output(
            frame,
            area,
            preview,
            model.preview_search.as_ref(),
            palette,
            mode,
            now_ms,
        );
        if let Some(info) = &info
            && let Some(preview) = model.job_output.as_mut()
        {
            preview.viewport_rows = info.viewport_rows;
            preview.max_scroll = info.max_scroll;
            if preview.follow_live {
                preview.scroll = info.effective_scroll;
            }
        }
        sync_preview_search(model, info);
    }
    if let Some(preview) = &model.file_preview {
        let info = draw_file_preview(
            frame,
            area,
            preview,
            model.preview_search.as_ref(),
            palette,
            mode,
        );
        sync_preview_search(model, info);
    }
    if let Some(preview) = &model.plan_preview {
        let info = draw_plan_preview(
            frame,
            area,
            preview,
            model.preview_search.as_ref(),
            palette,
            mode,
        );
        sync_preview_search(model, info);
    }
    if !lower_overlay_blocked && let Some(overlay_state) = &model.workflow_overlay {
        draw_workflow_overlay(frame, area, model, overlay_state, palette, mode, now_ms);
    }
    if let Some(prompt) = &model.subagent_prompt {
        let caret = model.subagent_prompt_caret.unwrap_or(prompt.text.len());
        let target_name = model.subagent_display_name(&prompt.target);
        let target_status = model.subagent_effective_status(&prompt.target);
        draw_subagent_prompt(
            frame,
            area,
            prompt,
            &target_name,
            &target_status,
            palette,
            mode,
            focus == InputFocus::SubagentPrompt,
            caret,
            model.show_hardware_cursor,
        );
    }
    if let Some(view) = &model.terminal {
        let inner = Rect {
            x: area.x.saturating_add(1),
            y: area.y.saturating_add(1),
            width: area.width.saturating_sub(2),
            height: area.height.saturating_sub(2),
        };
        model.frame.terminal_body = cell(inner);
        model.frame.terminal_scrollbar = cell(Rect {
            x: area.x.saturating_add(area.width.saturating_sub(1)),
            y: inner.y,
            width: u16::from(area.width > 0 && inner.height > 0),
            height: inner.height,
        });
        draw_terminal(
            frame,
            area,
            view,
            palette,
            mode,
            model.show_hardware_cursor,
            now_ms,
        );
    }
    if model.search.is_some() {
        crate::search::refresh(model);
        let focused = focus == InputFocus::Search;
        if let Some(state) = model.search.as_ref() {
            draw_search_panel(
                frame,
                area,
                state,
                palette,
                mode,
                focused,
                model.show_hardware_cursor,
            );
        }
    }
    if model.settings.is_some() {
        draw_settings(frame, area, model, palette, mode);
    }
    if model.rename_prompt.is_some() {
        draw_rename_prompt(frame, area, model, palette, mode);
    }
    capture_frame_rows(frame, model);
}

/// Draws the interactive `/settings` overlay (searchable list, theme
/// submenu, value cycling) as a content-adaptive card.
#[expect(
    clippy::too_many_lines,
    reason = "the settings overlay draws its filter, rows, theme submenu and footer in one pass"
)]
fn draw_settings(frame: &mut Frame, area: Rect, model: &Model, palette: &Palette, mode: ColorMode) {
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
fn draw_rename_prompt(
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

/// Which text input owns the keyboard focus this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputFocus {
    /// The main composer editor.
    Main,
    /// The picker's filter line.
    Picker,
    /// The question dialog's free-text `Other` field.
    QuestionOther,
    /// The masked credential prompt.
    Secret,
    /// The parent-to-child message composer.
    SubagentPrompt,
    /// The transcript search overlay.
    Search,
    /// The interactive settings overlay's filter.
    Settings,
    /// The resume picker's inline rename prompt.
    Rename,
    /// No editable input is focused (read-only modal or overlay).
    None,
}

/// Resolves the focused input using the same precedence as the key router.
const fn input_focus(model: &Model) -> InputFocus {
    if model.plan_preview.is_some() {
        return InputFocus::None;
    }
    if model.settings.is_some() {
        return InputFocus::Settings;
    }
    if model.rename_prompt.is_some() {
        return InputFocus::Rename;
    }
    if model.search.is_some() {
        return InputFocus::Search;
    }
    if let Some(dialog) = &model.question {
        return if dialog.editing_other && !dialog.on_review() {
            InputFocus::QuestionOther
        } else {
            InputFocus::None
        };
    }
    if model.approval.is_some() {
        return InputFocus::None;
    }
    if model.secret_prompt.is_some() {
        return InputFocus::Secret;
    }
    if model.picker.is_some() {
        return InputFocus::Picker;
    }
    if model.info_panel.is_some()
        || model.terminal.is_some()
        || model.file_preview.is_some()
        || model.workflow_overlay.is_some()
    {
        return InputFocus::None;
    }
    if model.subagent_prompt.is_some() {
        return InputFocus::SubagentPrompt;
    }
    if model.subagent_preview.is_some()
        || model.subagent_panel
        || model.job_output.is_some()
        || model.job_panel
    {
        return InputFocus::None;
    }
    InputFocus::Main
}

/// Measures the input editor rows at one width (clamped by the caller).
#[must_use]
pub fn measure_input_rows(input: &str, width: u16) -> u16 {
    let rows = input_layout::layout(input, input.len(), width).rows.len();
    u16::try_from(rows.max(1)).unwrap_or(u16::MAX)
}

/// The caret's (row, column) inside the input area (display cells).
#[must_use]
pub fn caret_position(input: &str, caret: usize, width: u16) -> (u16, u16) {
    let layout = input_layout::layout(input, caret, width);
    (layout.caret_row, layout.caret_col)
}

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
                        | TimelineBlock::User(_) => entry.block_index == block_index,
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
            if !(first || previous_was_context && is_context) {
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
                | TimelineBlock::User(_) => None,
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
const STREAM_WINDOW_MIN_BYTES: usize = 8 * 1024;
const STREAM_WINDOW_MAX_BYTES: usize = 64 * 1024;

/// The source window size for one terminal width: enough source lines to
/// cover a bottom-anchored viewport without re-parsing an arbitrarily large
/// single markdown block on every frame.
fn stream_window_bytes(width: u16) -> usize {
    usize::from(width)
        .saturating_mul(64)
        .clamp(STREAM_WINDOW_MIN_BYTES, STREAM_WINDOW_MAX_BYTES)
}

/// UTF-8-safe start of the tail window, preferring a nearby line boundary so
/// the truncated suffix still starts on a clean markdown source line.
fn stream_suffix_start(text: &str, window: usize) -> usize {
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
fn refresh_stream_cache(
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
#[expect(
    clippy::too_many_lines,
    reason = "the timeline renderer lays out cached blocks, stream tail, hit regions and scrollbar in one pass"
)]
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
fn block_lines(
    block_index: usize,
    block: &TimelineBlock,
    model: &Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) -> Vec<Line<'static>> {
    match block {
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
        TimelineBlock::Tool(card) => tool_lines(model, card, now_ms, palette, mode),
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
    }
}

/// Borrows a cached styled line for rendering/measuring without cloning
/// its span strings (a multi-hundred-KiB streaming line must not be copied
/// per frame). The cached line stays the owner; the borrow lives only for
/// the widget call.
fn borrow_line<'a>(line: &'a Line<'_>) -> Line<'a> {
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
fn borrow_lines<'a>(lines: &'a [Line<'_>]) -> Vec<Line<'a>> {
    lines.iter().map(borrow_line).collect()
}

/// Owns one styled line (for search-highlighted copies of cached lines).
fn own_line(line: &Line<'_>) -> Line<'static> {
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
fn search_ranges_for(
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
fn search_match_style(palette: &Palette, mode: ColorMode) -> Style {
    if mode == ColorMode::None {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::new()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    }
}

/// Highlight style for the selected search match.
fn search_current_style(palette: &Palette, mode: ColorMode) -> Style {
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
fn highlight_search_line(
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

/// The wrapped height of one line set at `width` (the renderer's own
/// wrap measure, so heights and rendering cannot drift).
pub(crate) fn wrapped_height(lines: &[Line<'_>], width: u16) -> usize {
    if lines.is_empty() {
        return 0;
    }
    Paragraph::new(borrow_lines(lines))
        .wrap(Wrap { trim: false })
        .line_count(width)
}

/// Grapheme count of one logical line (style spans summed).
fn line_grapheme_count(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| span.content.graphemes(true).count())
        .sum()
}

/// One logical line with its first `skip` graphemes removed, borrowing the
/// remaining span text from the cached line.
fn slice_line_from_grapheme<'a>(line: &'a Line<'_>, skip: usize) -> Line<'a> {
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
fn slice_line_rows_from_top<'a>(line: &'a Line<'_>, width: u16, skip: usize) -> (Line<'a>, u16) {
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
fn render_scrolled_rows(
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
fn wrap_styled_line(line: &Line<'static>, width: usize) -> Vec<Vec<Span<'static>>> {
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

/// A user block: Markdown rendered over the user background with the `› `
/// gutter, wrapped rows padded to the full band width, and attachment
/// placeholders decorated as cards (G-14/G-15).
fn user_lines(text: &str, palette: &Palette, mode: ColorMode, width: u16) -> Vec<Line<'static>> {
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

/// Renders one job-completion notice as the frozen 2-line task card.
fn task_notification_lines(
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
fn markdown_lines(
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
fn decorate_attachment_lines(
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
    // Appending to an unterminated live line is the hot path for long
    // thinking: grow the existing styled tail in place instead of
    // reallocating/copying the whole line every frame. The sealed prefix
    // and line set stay byte-for-byte identical to a full rebuild.
    if !reset
        && cache.reasoning_complete == previous_complete
        && cache.reasoning_lines.len() == 2 + cache.reasoning_complete
        && !reasoning[cache.reasoning_len..].contains('\n')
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
            .map(|line| Line::from(Span::styled(line.to_owned(), style)))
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
/// dim-italic body (the streaming cache's incremental renderer).
#[cfg(test)]
fn reasoning_lines(text: &str, palette: &Palette, mode: ColorMode) -> Vec<Line<'static>> {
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
fn reasoning_markdown_lines(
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

/// A human-readable one-line argument summary for the common tool shapes,
/// falling back to the first string value in the argument object.
fn tool_argument_summary(card: &crate::model::ToolCard) -> Option<String> {
    if card.arguments.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    let keyed = match card.name.as_str() {
        "bash" | "bash_command" => parsed.get("command"),
        "read" | "write" | "edit" | "read_image" => {
            parsed.get("path").or_else(|| parsed.get("file_path"))
        }
        "grep" | "glob" => parsed.get("pattern"),
        "web_fetch" | "web_search" => parsed.get("url").or_else(|| parsed.get("query")),
        _ => None,
    };
    let text = keyed
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            parsed
                .as_object()
                .and_then(|object| object.values().find_map(serde_json::Value::as_str))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| first_line(&card.arguments));
    let summary = text.lines().next().unwrap_or("").trim();
    (!summary.is_empty()).then(|| truncate_to_width(summary, 80))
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
    if let Some(summary) = tool_argument_summary(card) {
        head.push(Span::styled(format!(" {summary}"), fg(palette.dim, mode)));
    }
    head.push(Span::styled(tail, fg(palette.dim, mode)));
    let mut lines = vec![Line::from(head)];
    if let Some(progress) = model.subagent_progress_for_card(card) {
        let suffix = subagent_progress_suffix(Some(progress));
        if !suffix.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("  ↳{suffix}"),
                fg(palette.dim, mode),
            )));
        }
    }
    let body = if card.expanded {
        expanded_tool_body(card, palette, mode)
    } else {
        collapsed_tool_body(card, palette, mode)
    };
    if let Some(body) = body {
        lines.extend(body);
    }
    if mode != ColorMode::None {
        let bg = tool_status_bg(status, palette);
        for line in &mut lines {
            for span in &mut line.spans {
                span.style = bg.patch(span.style);
            }
        }
    }
    lines
}

/// The tool card background for one lifecycle status.
const fn tool_status_bg(status: ToolStatus, palette: &Palette) -> Style {
    let bg = match status {
        ToolStatus::Queued | ToolStatus::Running => palette.tool_pending_bg,
        ToolStatus::Ok(_) => palette.tool_success_bg,
        ToolStatus::Err(_) => palette.tool_error_bg,
    };
    Style::new().bg(bg)
}

/// Language hint for the lightweight code highlighter from a file path.
fn language_for_path(path: &str) -> Option<&'static str> {
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "rs" => Some("rust"),
        "py" => Some("python"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "ts" | "tsx" => Some("typescript"),
        "sh" | "bash" | "zsh" => Some("bash"),
        "toml" => Some("toml"),
        "yml" | "yaml" => Some("yaml"),
        "json" => Some("json"),
        _ => None,
    }
}

/// One line parsed from a `read` tool result.
struct ReadEntry {
    /// The source line number, when the line belongs to the file body.
    number: Option<u64>,
    /// The line text.
    text: String,
}

/// Extracts the numbered file lines from a read tool result's `<content>`
/// envelope (falling back to enumerating plain text results).
fn parse_read_result(result: &str) -> Vec<ReadEntry> {
    let mut entries = Vec::new();
    let body = result
        .find("<content>\n")
        .map_or(result, |start| &result[start + "<content>\n".len()..]);
    let body = body.split("</content>").next().unwrap_or(body);
    for raw in body.lines() {
        if raw.is_empty() && result.contains("<content>") {
            continue;
        }
        if let Some((number, text)) = raw.split_once(": ")
            && let Ok(number) = number.trim().parse::<u64>()
        {
            entries.push(ReadEntry {
                number: Some(number),
                text: text.to_owned(),
            });
            continue;
        }
        entries.push(ReadEntry {
            number: None,
            text: raw.to_owned(),
        });
    }
    entries
}

/// Renders numbered source lines with the shared code highlighter.
fn numbered_source_lines(
    entries: &[ReadEntry],
    lang: Option<&str>,
    expanded: bool,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let limit = if expanded { 400 } else { 10 };
    let width = entries
        .iter()
        .filter_map(|entry| entry.number.map(|number| number.to_string().len()))
        .max()
        .unwrap_or(1)
        .max(2);
    let colors = md_colors(palette, mode);
    let mut lines = Vec::new();
    for entry in entries.iter().take(limit) {
        match entry.number {
            Some(number) => {
                let mut spans = vec![Span::styled(
                    format!("  {number:>width$} │ "),
                    fg(palette.dim, mode),
                )];
                spans.extend(code_line_spans(&entry.text, lang, colors));
                lines.push(Line::from(spans));
            }
            None => lines.push(Line::from(Span::styled(
                format!("  {}", entry.text),
                fg(palette.dim, mode),
            ))),
        }
    }
    let hidden = entries.len().saturating_sub(limit);
    if hidden > 0 {
        let suffix = if expanded { "" } else { " · ctrl+o expand" };
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    lines
}

/// The `read` renderer: numbered lines with syntax highlighting; collapsed
/// cards show a 10-line window with an expand hint.
fn read_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    let entries = parse_read_result(result);
    if entries.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    let path = parsed
        .get("file_path")
        .or_else(|| parsed.get("path"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    Some(numbered_source_lines(
        &entries,
        language_for_path(path),
        expanded,
        palette,
        mode,
    ))
}

/// Styles a shell output line: error results are red, truncation notices
/// warn, and ordinary output stays dim.
fn bash_output_style(line: &str, error: bool, palette: &Palette, mode: ColorMode) -> Style {
    if error {
        fg(palette.error, mode)
    } else if line.contains("response clipped") || line.contains("truncated") {
        fg(palette.warn, mode)
    } else {
        fg(palette.dim, mode)
    }
}

/// The `bash` renderer: `$ command` plus output; collapsed cards preview the
/// last five output lines with an earlier-lines hint.
fn bash_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    let command = parsed.get("command").and_then(serde_json::Value::as_str);
    let error = card.error == Some(true);
    let output: Vec<&str> = result.lines().collect();
    let mut lines = Vec::new();
    if expanded {
        if let Some(command) = command {
            lines.push(Line::from(vec![
                Span::styled(
                    "  $ ",
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    command.to_owned(),
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD),
                ),
            ]));
        }
        let cap = 400;
        let shown = output.len().min(cap);
        for line in &output[..shown] {
            lines.push(Line::from(Span::styled(
                format!("  {line}"),
                bash_output_style(line, error, palette, mode),
            )));
        }
        let hidden = output.len().saturating_sub(cap);
        if hidden > 0 {
            lines.push(Line::from(Span::styled(
                format!("  … +{hidden} more lines"),
                fg(palette.dim, mode),
            )));
        }
    } else {
        let tail = 5;
        if output.len() > tail {
            lines.push(Line::from(Span::styled(
                format!(
                    "  ... ({} earlier lines, ctrl+o to expand)",
                    output.len() - tail
                ),
                fg(palette.dim, mode),
            )));
        }
        let start = output.len().saturating_sub(tail);
        for line in &output[start..] {
            lines.push(Line::from(Span::styled(
                format!("  {line}"),
                bash_output_style(line, error, palette, mode),
            )));
        }
    }
    Some(lines)
}

/// The `write` renderer: the written content as added lines with line numbers
/// and code highlighting.
fn write_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    let path = parsed
        .get("file_path")
        .or_else(|| parsed.get("path"))
        .and_then(serde_json::Value::as_str)?;
    let content = parsed.get("content").and_then(serde_json::Value::as_str)?;
    let lang = language_for_path(path);
    let colors = md_colors(palette, mode);
    let entries: Vec<&str> = content.lines().collect();
    let limit = if expanded { 400 } else { 5 };
    let mut lines = vec![Line::from(Span::styled(
        format!("  file {path}"),
        fg(palette.dim, mode),
    ))];
    for (index, text) in entries.iter().take(limit).enumerate() {
        let mut spans = vec![Span::styled(
            format!("  + {:>4} │ ", index + 1),
            fg(palette.add, mode),
        )];
        spans.extend(code_line_spans(text, lang, colors));
        lines.push(Line::from(spans));
    }
    let hidden = entries.len().saturating_sub(limit);
    if hidden > 0 {
        let suffix = if expanded { "" } else { " · ctrl+o expand" };
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    Some(lines)
}

/// The expanded body of one tool card (specialized renderers first, generic
/// result text as the fallback).
fn expanded_tool_body(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
) -> Option<Vec<Line<'static>>> {
    if card.error != Some(true) {
        match card.name.as_str() {
            "bash" | "bash_command" => {
                if let Some(lines) = bash_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            "read" => {
                if let Some(lines) = read_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            "write" => {
                if let Some(lines) = write_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            "edit" => {
                if let Some(lines) = edit_diff_lines(card, palette, mode) {
                    return Some(lines);
                }
            }
            "grep" => {
                if let Some(lines) = grep_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            "glob" => {
                if let Some(lines) = glob_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            "web_search" => {
                if let Some(lines) = web_search_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            "web_fetch" => {
                if let Some(lines) = web_fetch_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            "read_image" => {
                if let Some(lines) = read_image_lines(card, palette, mode, true) {
                    return Some(lines);
                }
            }
            _ => {}
        }
    }
    if matches!(card.name.as_str(), "bash" | "bash_command")
        && let Some(lines) = bash_lines(card, palette, mode, true)
    {
        return Some(lines);
    }
    card.result
        .as_ref()
        .map(|result| result_body(result, palette, mode, 200, "", card.error == Some(true)))
}

/// The collapsed body of one tool card (the pi-style previews and hints).
fn collapsed_tool_body(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
) -> Option<Vec<Line<'static>>> {
    if card.error != Some(true) {
        match card.name.as_str() {
            "bash" | "bash_command" => {
                if let Some(lines) = bash_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            "read" => {
                if let Some(lines) = read_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            "write" => {
                if let Some(lines) = write_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            "grep" => {
                if let Some(lines) = grep_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            "glob" => {
                if let Some(lines) = glob_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            "web_search" => {
                if let Some(lines) = web_search_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            "web_fetch" => {
                if let Some(lines) = web_fetch_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            "read_image" => {
                if let Some(lines) = read_image_lines(card, palette, mode, false) {
                    return Some(lines);
                }
            }
            _ => {}
        }
    }
    if matches!(card.name.as_str(), "bash" | "bash_command")
        && let Some(lines) = bash_lines(card, palette, mode, false)
    {
        return Some(lines);
    }
    let result = card.result.as_ref()?;
    if card.error == Some(true) {
        return Some(result_body(
            result,
            palette,
            mode,
            3,
            " · ctrl+o expand",
            true,
        ));
    }
    let lines_count = result.lines().count();
    if lines_count > 1 {
        Some(vec![Line::from(Span::styled(
            format!("  … {lines_count} lines · ctrl+o expand"),
            fg(palette.dim, mode),
        ))])
    } else {
        Some(Vec::new())
    }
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

/// Byte ranges of a pattern in one result line: regex when it compiles,
/// otherwise folded literal matching.
fn result_pattern_ranges(
    text: &str,
    pattern: &str,
    regex: Option<&regex::Regex>,
) -> Vec<(usize, usize)> {
    if pattern.is_empty() {
        return Vec::new();
    }
    if let Some(regex) = regex {
        return regex
            .find_iter(text)
            .filter(|matched| matched.start() < matched.end())
            .map(|matched| (matched.start(), matched.end()))
            .collect();
    }
    crate::search::find_folded(text, &pattern.to_lowercase())
}

/// Splits plain text into base/highlight spans at sorted byte ranges.
fn styled_match_spans(
    text: &str,
    ranges: &[(usize, usize)],
    base: Style,
    highlight: Style,
) -> Vec<Span<'static>> {
    if ranges.is_empty() {
        return vec![Span::styled(text.to_owned(), base)];
    }
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    for &(start, end) in ranges {
        let start = start.max(cursor).min(text.len());
        let end = end.max(start).min(text.len());
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if start > cursor {
            spans.push(Span::styled(text[cursor..start].to_owned(), base));
        }
        if end > start {
            spans.push(Span::styled(text[start..end].to_owned(), highlight));
        }
        cursor = end;
    }
    if cursor < text.len() {
        spans.push(Span::styled(text[cursor..].to_owned(), base));
    }
    if spans.is_empty() {
        spans.push(Span::styled(text.to_owned(), base));
    }
    spans
}

/// Renders a `grep` result as per-file headers and numbered, pattern-
/// highlighted match lines.
fn grep_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    if !result
        .lines()
        .any(|line| line.trim_start().starts_with("Line "))
    {
        return None;
    }
    let pattern = serde_json::from_str::<serde_json::Value>(&card.arguments)
        .ok()
        .and_then(|parsed| {
            parsed
                .get("pattern")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let regex = regex::RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .build()
        .ok();
    let limit = if expanded { 240 } else { 30 };
    let total = result.lines().count();
    let base = fg(palette.dim, mode);
    let header = fg(palette.accent, mode).add_modifier(Modifier::BOLD);
    let highlight = fg(palette.warn, mode).add_modifier(Modifier::BOLD);
    let mut lines = Vec::new();
    for raw in result.lines().take(limit) {
        if raw.trim().is_empty() {
            continue;
        }
        if let Some(rest) = raw.strip_prefix("Line ")
            && let Some((number, text)) = rest.split_once(": ")
        {
            let mut spans = vec![Span::styled(
                format!("  {number:>4} │ "),
                fg(palette.dim, mode),
            )];
            let ranges = result_pattern_ranges(text, &pattern, regex.as_ref());
            spans.extend(styled_match_spans(text, &ranges, base, highlight));
            lines.push(Line::from(spans));
            continue;
        }
        lines.push(Line::from(Span::styled(format!("  {raw}"), header)));
    }
    let hidden = total.saturating_sub(limit);
    if hidden > 0 {
        let suffix = if expanded { "" } else { " · ctrl+o expand" };
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    (!lines.is_empty()).then_some(lines)
}

/// Renders a `glob` result as bullets with the directory dimmed and the
/// basename emphasized.
fn glob_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    let limit = if expanded { 240 } else { 10 };
    let total = result.lines().count();
    let mut lines = Vec::new();
    for raw in result.lines().take(limit) {
        if raw.trim().is_empty() {
            continue;
        }
        let split = raw.rfind(['/', '\\']).map(|index| index + 1);
        let (dir, name) = split.map_or(("", raw), |index| raw.split_at(index));
        let mut spans = vec![Span::styled("  • ", fg(palette.accent, mode))];
        if !dir.is_empty() {
            spans.push(Span::styled(dir.to_owned(), fg(palette.dim, mode)));
        }
        spans.push(Span::styled(
            name.to_owned(),
            fg(palette.footer, mode).add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::from(spans));
    }
    let hidden = total.saturating_sub(limit);
    if hidden > 0 {
        let suffix = if expanded { "" } else { " · ctrl+o expand" };
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    (!lines.is_empty()).then_some(lines)
}

/// Renders a `web_search` result as headers, source bullets and warnings.
fn web_search_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    let limit = if expanded { 120 } else { 12 };
    let total = result.lines().count();
    let mut lines = Vec::new();
    for raw in result.lines().take(limit) {
        if raw.trim().is_empty() {
            lines.push(Line::from(""));
            continue;
        }
        if raw.starts_with("- [") {
            lines.push(Line::from(Span::styled(
                format!("  {raw}"),
                fg(palette.accent, mode),
            )));
        } else if raw.starts_with("Sources:") || raw.starts_with("Cite the relevant") {
            lines.push(Line::from(Span::styled(
                format!("  {raw}"),
                fg(palette.dim, mode).add_modifier(Modifier::BOLD),
            )));
        } else if raw.starts_with("(Showing the first") || raw.starts_with("No results") {
            lines.push(Line::from(Span::styled(
                format!("  {raw}"),
                fg(palette.warn, mode),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                format!("  {raw}"),
                fg(palette.dim, mode),
            )));
        }
    }
    let hidden = total.saturating_sub(limit);
    if hidden > 0 {
        let suffix = if expanded { "" } else { " · ctrl+o expand" };
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    (!lines.is_empty()).then_some(lines)
}

/// Renders a `web_fetch` result as a highlighted header, warning and body.
fn web_fetch_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    let limit = if expanded { 200 } else { 12 };
    let total = result.lines().count();
    let mut lines = Vec::new();
    for (index, raw) in result.lines().take(limit).enumerate() {
        let style = if index == 0 && raw.starts_with("Fetched ") {
            fg(palette.accent, mode).add_modifier(Modifier::BOLD)
        } else if raw.starts_with("External web content follows")
            || raw.starts_with("(Content truncated")
        {
            fg(palette.warn, mode)
        } else {
            fg(palette.dim, mode)
        };
        lines.push(Line::from(Span::styled(
            if raw.is_empty() {
                String::new()
            } else {
                format!("  {raw}")
            },
            style,
        )));
    }
    let hidden = total.saturating_sub(limit);
    if hidden > 0 {
        let suffix = if expanded { "" } else { " · ctrl+o expand" };
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    (!lines.is_empty()).then_some(lines)
}

/// Renders a `read_image` result as an attachment-style card line.
fn read_image_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    let limit = if expanded { 40 } else { 3 };
    let total = result.lines().count();
    let mut lines = Vec::new();
    for raw in result.lines().take(limit) {
        if raw.trim().is_empty() {
            continue;
        }
        let text = if raw.starts_with("[image:") {
            format!("  ▣ {raw}")
        } else {
            format!("  {raw}")
        };
        lines.push(Line::from(Span::styled(
            text,
            if raw.starts_with("[image:") {
                fg(palette.accent, mode).add_modifier(Modifier::BOLD)
            } else {
                fg(palette.dim, mode)
            },
        )));
    }
    let hidden = total.saturating_sub(limit);
    if hidden > 0 {
        let suffix = if expanded { "" } else { " · ctrl+o expand" };
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    (!lines.is_empty()).then_some(lines)
}

/// One edit's old/new pair from the arguments (`edits` array or a single
/// `old_string`/`new_string` pair).
fn edit_pairs(parsed: &serde_json::Value) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if let Some(edits) = parsed.get("edits").and_then(serde_json::Value::as_array) {
        for edit in edits {
            let old = edit
                .get("old_string")
                .or_else(|| edit.get("oldText"))
                .and_then(serde_json::Value::as_str);
            let new = edit
                .get("new_string")
                .or_else(|| edit.get("newText"))
                .and_then(serde_json::Value::as_str);
            if let (Some(old), Some(new)) = (old, new) {
                pairs.push((old.to_owned(), new.to_owned()));
            }
        }
    } else if let (Some(old), Some(new)) = (
        parsed.get("old_string").and_then(serde_json::Value::as_str),
        parsed.get("new_string").and_then(serde_json::Value::as_str),
    ) {
        pairs.push((old.to_owned(), new.to_owned()));
    }
    pairs
}

/// The edit diff body, when the arguments carry one old/new pair or an
/// `edits` array of multiple replacements.
fn edit_diff_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
) -> Option<Vec<Line<'static>>> {
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    let pairs = edit_pairs(&parsed);
    if pairs.is_empty() {
        return None;
    }
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(path) = parsed
        .get("path")
        .or_else(|| parsed.get("file_path"))
        .and_then(serde_json::Value::as_str)
    {
        lines.push(Line::from(Span::styled(
            format!("  file {path}"),
            fg(palette.dim, mode),
        )));
    }
    for (index, (old, new)) in pairs.iter().enumerate() {
        if pairs.len() > 1 {
            lines.push(Line::from(Span::styled(
                format!("  edit {}", index + 1),
                fg(palette.accent, mode),
            )));
        }
        lines.extend(render_edit_pair(old, new, palette, mode));
    }
    Some(lines)
}

/// Renders one old/new replacement as a unified line diff with line numbers
/// and word-level highlight on paired remove/add lines.
fn render_edit_pair(
    old: &str,
    new: &str,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let diff = minimal_line_diff(old, new);
    let expanded: Vec<String> = diff
        .iter()
        .map(|line| line.text.replace('\t', "   "))
        .collect();
    let mut old_no = 1_usize;
    let mut new_no = 1_usize;
    for (index, line) in diff.iter().enumerate() {
        let text = expanded.get(index).map_or("", String::as_str);
        let color = match line.kind {
            DiffLineKind::Add => palette.add,
            DiffLineKind::Remove => palette.remove,
            DiffLineKind::HunkHeader => palette.accent,
            DiffLineKind::Context | DiffLineKind::Other => palette.dim,
        };
        let prefix = match line.kind {
            DiffLineKind::Add => {
                let prefix = format!("  + {new_no:>4} + ");
                new_no += 1;
                prefix
            }
            DiffLineKind::Remove => {
                let prefix = format!("  - {old_no:>4} - ");
                old_no += 1;
                prefix
            }
            DiffLineKind::Context => {
                let prefix = format!("    {old_no:>4}   ");
                old_no += 1;
                new_no += 1;
                prefix
            }
            DiffLineKind::HunkHeader | DiffLineKind::Other => "  ".to_owned(),
        };
        let style = fg(color, mode);
        let paired = match line.kind {
            DiffLineKind::Remove => diff
                .get(index + 1)
                .filter(|next| next.kind == DiffLineKind::Add)
                .and_then(|_| expanded.get(index + 1))
                .map(String::as_str),
            DiffLineKind::Add if index > 0 && diff[index - 1].kind == DiffLineKind::Remove => {
                expanded.get(index - 1).map(String::as_str)
            }
            _ => None,
        };
        if let Some(other) = paired {
            let (prefix_bytes, suffix_bytes) = common_affixes(other, text);
            let middle_end = text.len().saturating_sub(suffix_bytes);
            if prefix_bytes < middle_end {
                let highlight = style.add_modifier(Modifier::BOLD | Modifier::REVERSED);
                let mut spans = vec![Span::styled(prefix, style)];
                spans.push(Span::styled(text[..prefix_bytes].to_owned(), style));
                spans.push(Span::styled(
                    text[prefix_bytes..middle_end].to_owned(),
                    highlight,
                ));
                spans.push(Span::styled(text[middle_end..].to_owned(), style));
                lines.push(Line::from(spans));
                continue;
            }
        }
        lines.push(Line::from(Span::styled(format!("{prefix}{text}"), style)));
    }
    lines
}

/// Byte lengths of the common character prefix and suffix of two strings.
fn common_affixes(left: &str, right: &str) -> (usize, usize) {
    let left_chars: Vec<(usize, char)> = left.char_indices().collect();
    let right_chars: Vec<(usize, char)> = right.char_indices().collect();
    let prefix_chars = left_chars
        .iter()
        .zip(right_chars.iter())
        .take_while(|((_, a), (_, b))| a == b)
        .count();
    let max_suffix = left_chars
        .len()
        .min(right_chars.len())
        .saturating_sub(prefix_chars);
    let suffix_chars = left_chars
        .iter()
        .rev()
        .zip(right_chars.iter().rev())
        .take_while(|((_, a), (_, b))| a == b)
        .count()
        .min(max_suffix);
    let prefix_bytes = left_chars
        .get(prefix_chars)
        .map_or(left.len(), |(index, _)| *index);
    let suffix_bytes = if suffix_chars == 0 {
        0
    } else {
        left_chars
            .get(left_chars.len() - suffix_chars)
            .map_or(0, |(index, _)| left.len() - *index)
    };
    (prefix_bytes, suffix_bytes)
}

/// A result body capped at a number of lines; error results use the error
/// colour while ordinary output stays dim.
fn result_body(
    text: &str,
    palette: &Palette,
    mode: ColorMode,
    cap: usize,
    suffix: &str,
    error: bool,
) -> Vec<Line<'static>> {
    let color = if error { palette.error } else { palette.dim };
    let mut lines: Vec<Line<'static>> = text
        .lines()
        .take(cap)
        .map(|line| Line::from(Span::styled(format!("  {line}"), fg(color, mode))))
        .collect();
    let hidden = text.lines().count().saturating_sub(cap);
    if hidden > 0 {
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more lines{suffix}"),
            fg(palette.dim, mode),
        )));
    }
    lines
}

/// The first line of a tool argument/result summary.
fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    truncate_to_width(line, 80)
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

/// Maximum display width of the header's session identity.
const HEADER_IDENTITY_WIDTH: usize = 40;

/// Maximum display width of the header's workspace segment.
const HEADER_WORKSPACE_WIDTH: usize = 40;

/// Appends one two-space-separated header segment, clipped to the remaining
/// width.
fn append_header_segment(
    header_spans: &mut Vec<Span<'static>>,
    remaining: &mut usize,
    text: &str,
    style: Style,
) {
    if *remaining == 0 || text.is_empty() {
        return;
    }
    let prefixed = format!("  {text}");
    let shown = truncate_to_width(&prefixed, *remaining);
    let used = display_width(&shown);
    if used == 0 {
        return;
    }
    header_spans.push(Span::styled(shown, style));
    *remaining = remaining.saturating_sub(used);
}

/// The header session identity: the title, else the first user prompt.
/// Before a conversation starts there is no identity segment: the old
/// project-label fallback only repeated the workspace now shown beside the
/// brand.
fn header_identity(model: &Model) -> Option<String> {
    if let Some(title) = model
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        return Some(title.to_owned());
    }
    model.blocks.iter().find_map(|block| match block {
        TimelineBlock::User(text) => {
            let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
            (!collapsed.is_empty()).then_some(collapsed)
        }
        _ => None,
    })
}

/// The workspace segment: the project's leaf folder name plus the Git
/// branch, when the repository has one. The full working directory stays
/// in `model.cwd` for the `@` mention resolver.
fn workspace_label(model: &Model) -> String {
    model.git_branch.as_ref().map_or_else(
        || project_label(&model.cwd),
        |branch| format!("{} ({branch})", project_label(&model.cwd)),
    )
}

/// The project leaf label (the workspace segment shows only the project's
/// folder name, the user's 2026-11-29 request; `2026-12-19`: the segment
/// moved from the footer to the header).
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

/// Compact elapsed duration for the activity row: `*s` under a minute,
/// `*min*s` under an hour, then `*h*min*s`.
fn format_activity_duration(ms: u64) -> String {
    let total_seconds = ms / 1_000;
    let hours = total_seconds / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}h{minutes}min{seconds}s")
    } else if minutes > 0 {
        format!("{minutes}min{seconds}s")
    } else {
        format!("{seconds}s")
    }
}

/// Human-readable token count for the context footer segment.
fn format_token_count(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let tenths = tokens / 100_000;
        format!("{}.{}M", tenths / 10, tenths % 10)
    } else if tokens >= 1_000 {
        let tenths = tokens / 100;
        format!("{}.{}k", tenths / 10, tenths % 10)
    } else {
        tokens.to_string()
    }
}

/// Packs footer segments greedily into rows of at most `width` cells.
fn pack_footer_segments(
    segments: Vec<(String, Style)>,
    width: usize,
    separator: &str,
    separator_style: Style,
) -> Vec<(Vec<Span<'static>>, usize)> {
    let separator_width = display_width(separator);
    let mut rows: Vec<(Vec<Span<'static>>, usize)> = Vec::new();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut row_width = 0_usize;
    for (segment, style) in segments {
        let clipped = truncate_to_width(&segment, width);
        let segment_width = display_width(&clipped);
        let needed = if spans.is_empty() {
            segment_width
        } else {
            separator_width + segment_width
        };
        if !spans.is_empty() && row_width + needed > width {
            rows.push((std::mem::take(&mut spans), row_width));
            row_width = 0;
        }
        if !spans.is_empty() {
            spans.push(Span::styled(separator.to_owned(), separator_style));
            row_width += separator_width;
        }
        spans.push(Span::styled(clipped, style));
        row_width += segment_width;
    }
    if !spans.is_empty() {
        rows.push((spans, row_width));
    }
    rows
}

/// Formats a positive millisecond delta in the frozen compact relative style.
fn format_relative_ms(delta_ms: i64) -> String {
    let secs = delta_ms.max(0) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3_600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

/// Lowercase display label for one durable permission preset.
fn permission_preset_label(preset: &str) -> String {
    match preset {
        "read-only" => "read only".to_owned(),
        "workspace-write" => "workspace write".to_owned(),
        "danger-full-access" => "full access".to_owned(),
        "custom" => "custom".to_owned(),
        other => lowercase_words(other),
    }
}

/// Lowercase display label for one durable sandbox mode.
fn sandbox_mode_label(mode: &str) -> String {
    match mode {
        "read-only" => "read only".to_owned(),
        "workspace-write" => "workspace write".to_owned(),
        "danger-full-access" => "full access".to_owned(),
        other => lowercase_words(other),
    }
}

/// Kebab/snake identifier emitted as lowercase words for footer display.
fn lowercase_words(raw: &str) -> String {
    let label = raw.replace(['-', '_'], " ").trim().to_ascii_lowercase();
    if label.is_empty() {
        "custom".to_owned()
    } else {
        label
    }
}

/// The sandbox mode a built-in permission preset bundles.
fn preset_sandbox_mode(preset: &str) -> Option<&'static str> {
    match preset {
        "read-only" => Some("read-only"),
        "workspace-write" => Some("workspace-write"),
        "danger-full-access" => Some("danger-full-access"),
        _ => None,
    }
}

/// The `perm` value and an optional diverging `sandbox` value for the footer.
///
/// A built-in preset that matches its bundled sandbox needs only the
/// permission segment; a diverging sandbox or an unknown/custom preset
/// also names the actual sandbox mode.
fn permission_footer_state(preset: &str, sandbox: Option<&str>) -> (String, Option<String>) {
    let expected = preset_sandbox_mode(preset);
    match (expected, sandbox) {
        (Some(expected), Some(actual)) if expected == actual => {
            (permission_preset_label(preset), None)
        }
        (Some(_), Some(actual)) => ("custom".to_owned(), Some(sandbox_mode_label(actual))),
        (None, Some(actual)) => (
            permission_preset_label(preset),
            Some(sandbox_mode_label(actual)),
        ),
        (_, None) => (permission_preset_label(preset), None),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "the footer segments and greedy wrapping are one ordered layout pass"
)]
fn footer_lines(
    model: &Model,
    width: u16,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) -> Vec<Line<'static>> {
    let footer_style = fg(palette.footer, mode);
    let (permission, sandbox) =
        permission_footer_state(&model.preset, model.sandbox_mode.as_deref());
    let mut left: Vec<(String, Style)> = vec![(format!("perm {permission}"), footer_style)];
    if let Some(sandbox) = sandbox {
        left.push((format!("sandbox {sandbox}"), footer_style));
    }
    if let Some(policy) = &model.approval_policy {
        let style = if policy == "never" {
            fg(palette.warn, mode)
        } else {
            footer_style
        };
        left.push((format!("approval {policy}"), style));
    }
    if let Some(agent_preset) = &model.agent_preset {
        left.push((format!("preset {agent_preset}"), footer_style));
    }
    if model.plan_active {
        left.push(("plan on".to_owned(), footer_style));
    }
    if let Some(phase) = &model.goal_phase
        && phase != "complete"
    {
        left.push((format!("goal {phase}"), footer_style));
    }
    if model.schedule_count > 0 {
        let mut text = format!("schedule {}", model.schedule_count);
        let mut style = footer_style;
        if let Some(next_ms) = model.schedule_next_ms {
            let delta = next_ms.saturating_sub(now_ms);
            if delta > 0 && delta <= 300_000 {
                text.push_str(" · next ");
                text.push_str(&format_relative_ms(delta));
                style = fg(palette.warn, mode);
            }
        }
        left.push((text, style));
    }
    let active_jobs = model.active_job_count();
    if active_jobs > 0 {
        let any_running = model.jobs.iter().any(|job| job.status == "running");
        let style = if any_running {
            fg(palette.ok, mode).add_modifier(Modifier::BOLD)
        } else {
            fg(palette.warn, mode)
        };
        left.push((format!("jobs {active_jobs}"), style));
    }
    if model.terminal_count > 0 {
        left.push((format!("terminals {}", model.terminal_count), footer_style));
    }
    if let Some(total) = model.changes_total
        && total > 0
    {
        left.push((format!("changes {total}"), footer_style));
    }
    if let Some(percent) = model.context_percent() {
        let style = if mode == ColorMode::None {
            footer_style
        } else if percent >= 90.0 {
            fg(palette.error, mode)
        } else if percent >= 70.0 {
            fg(palette.warn, mode)
        } else {
            footer_style
        };
        left.push((
            format!(
                "ctx {percent:.0}%{}",
                if model.auto_compact { " (auto)" } else { "" }
            ),
            style,
        ));
    }
    left.push((
        format!(
            "↑{} ↓{}",
            format_token_count(model.usage_in),
            format_token_count(model.usage_out)
        ),
        footer_style,
    ));
    if model.usage_cache_read > 0 || model.usage_cache_write > 0 {
        left.push((
            format!(
                "R{} W{}",
                format_token_count(model.usage_cache_read),
                format_token_count(model.usage_cache_write)
            ),
            footer_style,
        ));
    }
    if let Some(cost) = model.usage_cost {
        left.push((format!("${cost:.3}"), footer_style));
    }
    if let Some(rate) = model.tok_per_sec(now_ms) {
        left.push((format_rate_segment(rate), footer_style));
    }
    if let Some(hit) = model.cache_hit_percent() {
        left.push((format!("hit {hit:.1}%"), footer_style));
    }
    let mut right: Option<String> = model.model.as_ref().map(|model_name| {
        let provider = model.provider.as_deref().unwrap_or("");
        model.reasoning_effort.as_ref().map_or_else(
            || format!("{provider}·{model_name}"),
            |effort| format!("{provider}·{model_name}·{effort}"),
        )
    });
    let separator = "  ·  ";
    let width = usize::from(width).max(1);
    let mut packed = pack_footer_segments(left, width, separator, footer_style);
    let right_text = right
        .take()
        .map(|text| truncate_to_width(&text, width))
        .filter(|text| !text.is_empty());
    if let Some(right_text) = right_text {
        let right_width = display_width(&right_text);
        let appended = packed.last_mut().is_some_and(|(spans, row_width)| {
            if *row_width + 2 + right_width <= width {
                let pad = width - *row_width - right_width;
                if pad > 0 {
                    spans.push(Span::raw(" ".repeat(pad)));
                }
                spans.push(Span::styled(right_text.clone(), footer_style));
                *row_width = width;
                true
            } else {
                false
            }
        });
        if !appended {
            let pad = width.saturating_sub(right_width);
            let mut spans = Vec::new();
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(pad)));
            }
            spans.push(Span::styled(right_text, footer_style));
            packed.push((spans, width));
        }
    }
    packed
        .into_iter()
        .map(|(spans, _)| Line::from(spans))
        .collect()
}

/// The token-rate segment: one decimal keeps low rates readable, whole
/// tokens suffice once the stream is moving.
fn format_rate_segment(rate: f64) -> String {
    if rate >= 10.0 {
        format!("{rate:.0} t/s")
    } else {
        format!("{rate:.1} t/s")
    }
}

/// One compact child usage segment (`↑in ↓out R caches`); empty until
/// the child reports a usage-bearing assistant message.
fn subagent_usage_text(progress: &crate::model::SubagentProgress) -> String {
    let mut parts = Vec::new();
    if progress.input_tokens > 0 || progress.output_tokens > 0 {
        parts.push(format!(
            "↑{} ↓{}",
            format_token_count(progress.input_tokens),
            format_token_count(progress.output_tokens)
        ));
    }
    if progress.cache_read_tokens > 0 {
        parts.push(format!(
            "R{}",
            format_token_count(progress.cache_read_tokens)
        ));
    }
    if progress.cache_write_tokens > 0 {
        parts.push(format!(
            "W{}",
            format_token_count(progress.cache_write_tokens)
        ));
    }
    parts.join(" ")
}

/// The renderer suffix for one child's live activity and usage.
fn subagent_progress_suffix(progress: Option<&crate::model::SubagentProgress>) -> String {
    let Some(progress) = progress else {
        return String::new();
    };
    let mut parts = Vec::new();
    let activity = progress.activity.trim();
    if !activity.is_empty() {
        parts.push(activity.to_owned());
    }
    let usage = subagent_usage_text(progress);
    if !usage.is_empty() {
        parts.push(usage);
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" · {}", parts.join(" · "))
    }
}

/// One compact running-subagent summary row for the auto card.
struct RunningSummaryRow {
    name: String,
    depth: usize,
    activity: String,
    elapsed: String,
}

fn running_summary_rows(model: &Model, now_ms: i64) -> Vec<RunningSummaryRow> {
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in &model.subagents {
        if model.subagent_effective_status(&row.id) != "running" {
            continue;
        }
        seen.insert(row.id.clone());
        let progress = model.subagent_progress(&row.id);
        let activity = progress
            .map(|progress| progress.activity.clone())
            .filter(|activity| !activity.trim().is_empty() && activity != "starting")
            .or_else(|| {
                model
                    .running_delegations()
                    .into_iter()
                    .find(|delegation| delegation.id == row.id)
                    .map(|delegation| delegation.task)
                    .filter(|task| !task.trim().is_empty())
            })
            .unwrap_or_else(|| "running".to_owned());
        let started = model.subagent_started_ms(&row.id);
        let elapsed = if started > 0 {
            let elapsed = u64::try_from(now_ms.saturating_sub(started).max(0)).unwrap_or(u64::MAX);
            format!(" · {}", format_elapsed(elapsed))
        } else {
            String::new()
        };
        let depth = model
            .subagent_lineage(&row.id)
            .map_or(1, |lineage| lineage.depth.max(1));
        rows.push(RunningSummaryRow {
            name: model.subagent_display_name(&row.id),
            depth,
            activity,
            elapsed,
        });
    }
    for delegation in model.running_delegations() {
        if !seen.insert(delegation.id.clone()) {
            continue;
        }
        let progress = model.subagent_progress(&delegation.id);
        let activity = progress
            .map(|progress| progress.activity.clone())
            .filter(|activity| !activity.trim().is_empty())
            .unwrap_or_else(|| delegation.task.clone());
        let elapsed = if delegation.started_ms > 0 {
            let elapsed = u64::try_from(now_ms.saturating_sub(delegation.started_ms).max(0))
                .unwrap_or(u64::MAX);
            format!(" · {}", format_elapsed(elapsed))
        } else {
            String::new()
        };
        rows.push(RunningSummaryRow {
            name: if delegation.label.is_empty() {
                "subagent".to_owned()
            } else {
                delegation.label.clone()
            },
            depth: 1,
            activity,
            elapsed,
        });
    }
    rows
}

fn subagent_tree_prefix(model: &Model, index: usize) -> String {
    let row = &model.subagents[index];
    let Some(lineage) = model.subagent_lineage(&row.id) else {
        return String::new();
    };
    if lineage.depth <= 1 {
        return String::new();
    }
    let has_next_sibling = model.subagents[index + 1..].iter().any(|next| {
        model
            .subagent_lineage(&next.id)
            .is_some_and(|next_lineage| {
                next_lineage.parent == lineage.parent && next_lineage.depth == lineage.depth
            })
    });
    let branch = if has_next_sibling {
        "├─ "
    } else {
        "└─ "
    };
    format!("{}{branch}", "  ".repeat(lineage.depth.saturating_sub(1)))
}

fn subagent_status_style(status: &str, palette: &Palette, mode: ColorMode) -> Style {
    match status {
        "running" => fg(palette.ok, mode).add_modifier(Modifier::BOLD),
        "failed" => fg(palette.error, mode),
        "stopped" => fg(palette.warn, mode),
        _ => fg(palette.dim, mode),
    }
}

fn subagent_status_marker(status: &str) -> &'static str {
    match status {
        "running" => "●",
        "failed" => "✕",
        "stopped" => "■",
        "done" => "✓",
        _ => "○",
    }
}

fn subagent_status_label(model: &Model, id: &str, now_ms: i64) -> String {
    let status = model.subagent_effective_status(id);
    if status == "running" {
        let started = model.subagent_started_ms(id);
        if started > 0 {
            let elapsed = u64::try_from(now_ms.saturating_sub(started).max(0)).unwrap_or(u64::MAX);
            format!("running {}", format_elapsed(elapsed))
        } else {
            "running".to_owned()
        }
    } else if let Some(lineage) = model.subagent_lineage(id)
        && !lineage.status.is_empty()
    {
        lineage.status.clone()
    } else {
        "inactive".to_owned()
    }
}

/// The fixed running-subagent card below the input (auto-visible while runs exist).
fn render_delegation_card(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    now_ms: i64,
    palette: &Palette,
    mode: ColorMode,
) {
    let rows = running_summary_rows(model, now_ms);
    let width = usize::from(area.width.saturating_sub(2));
    let cap = 4_usize;
    let mut lines: Vec<Line<'static>> = rows
        .iter()
        .take(cap)
        .map(|row| {
            let indent = "  ".repeat(row.depth.saturating_sub(1));
            let activity = truncate_to_width(&row.activity.replace('\n', " "), 48);
            let text = truncate_to_width(
                &format!("{indent}● {} · {activity}{}", row.name, row.elapsed),
                width,
            );
            Line::from(Span::styled(
                text,
                fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            ))
        })
        .collect();
    if rows.len() > cap {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&format!("  … +{} more running", rows.len() - cap), width),
            fg(palette.dim, mode),
        )));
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
    let title = format!(" ● subagents · {} running ", rows.len());
    draw_inline_text(
        frame,
        area.x.saturating_add(1),
        area.y,
        inner.width,
        &truncate_to_width(&title, usize::from(inner.width)),
        fg(palette.ok, mode).add_modifier(Modifier::BOLD),
    );
    let hint = "ctrl+r expand";
    let hint_width = u16::try_from(display_width(hint)).unwrap_or(0);
    if inner.width >= hint_width.saturating_add(16) {
        draw_inline_text(
            frame,
            area.x
                .saturating_add(area.width.saturating_sub(1))
                .saturating_sub(hint_width),
            area.y,
            hint_width,
            hint,
            fg(palette.dim, mode),
        );
    }
}

/// Chooses the visible task rows for a panel of at most `max_rows`: active
/// rows always win, then the remaining rows keep their original order.
fn todo_panel_rows(todos: &[TodoRow], max_rows: usize) -> (Vec<usize>, usize) {
    let total = todos.len();
    if total <= max_rows {
        return ((0..total).collect(), 0);
    }
    let mut chosen: Vec<usize> = todos
        .iter()
        .enumerate()
        .filter(|(_, row)| row.status == "in_progress")
        .map(|(index, _)| index)
        .collect();
    for index in 0..total {
        if chosen.len() >= max_rows {
            break;
        }
        if !chosen.contains(&index) {
            chosen.push(index);
        }
    }
    chosen.truncate(max_rows);
    chosen.sort_unstable();
    let hidden = total.saturating_sub(chosen.len());
    (chosen, hidden)
}

/// Height of the expanded task panel (borders + visible rows + overflow).
fn todo_panel_height(model: &Model, compact: bool) -> u16 {
    let max_rows = if compact { 2 } else { 5 };
    let (rows, hidden) = todo_panel_rows(&model.todos, max_rows);
    u16::try_from(rows.len() + usize::from(hidden > 0) + 2).unwrap_or(u16::MAX)
}

/// The one-line goal strip (P-05) above the tasks dock.
fn render_goal_strip(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
) {
    let Some(phase) = model.goal_phase.as_deref() else {
        return;
    };
    if phase == "complete" || area.width == 0 || area.height == 0 {
        return;
    }
    let phase_color = if phase == "active" {
        palette.accent
    } else {
        palette.warn
    };
    let rounds = model
        .goal_rounds_started
        .zip(model.goal_max_rounds)
        .map(|(started, max)| format!(" · round {started}/{max}"))
        .unwrap_or_default();
    let width = usize::from(area.width);
    let objective = model.goal_objective.as_deref().unwrap_or("");
    let phase_style = fg(phase_color, mode).add_modifier(Modifier::BOLD);
    let footer_style = fg(palette.footer, mode);
    let mut spans = vec![Span::styled(
        if phase == "blocked" {
            "◆ Goal · blocked".to_owned()
        } else {
            format!("◆ Goal · {phase}")
        },
        phase_style,
    )];
    if width < 40 {
        if !rounds.is_empty() {
            spans.push(Span::styled(rounds, footer_style));
        }
    } else if phase == "blocked" {
        let message = model.goal_blocked_message.as_deref().unwrap_or("blocked");
        let code = model.goal_blocked_code.as_deref().unwrap_or("blocked");
        spans.push(Span::styled(format!(" · {message} ({code})"), footer_style));
        if !objective.is_empty() {
            spans.push(Span::styled(format!(" · {objective}"), footer_style));
        }
    } else {
        if !rounds.is_empty() {
            spans.push(Span::styled(rounds, footer_style));
        }
        if phase == "active" && model.goal_disarmed {
            spans.push(Span::styled(
                " · disarmed".to_owned(),
                fg(palette.warn, mode),
            ));
        }
        if !objective.is_empty() {
            spans.push(Span::styled(format!(" · {objective}"), footer_style));
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(truncate_line_spans(spans, width))),
        area,
    );
}

/// The compact todo strip (`task_panel == false` with a non-empty list).
fn render_task_strip(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
) {
    if area.width == 0 || area.height == 0 || model.todos.is_empty() {
        return;
    }
    let width = usize::from(area.width);
    let total = model.todos.len();
    let done = model
        .todos
        .iter()
        .filter(|row| row.status == "completed")
        .count();
    let active = model.todos.iter().find(|row| row.status == "in_progress");
    let all_done = done == total;
    let (marker, marker_color, current) = if all_done {
        ("✓", palette.ok, "all tasks done".to_owned())
    } else if let Some(row) = active {
        ("●", palette.accent, row.content.clone())
    } else if let Some(row) = model.todos.iter().find(|row| row.status == "pending") {
        ("○", palette.dim, row.content.clone())
    } else {
        ("○", palette.dim, "(no active task)".to_owned())
    };
    if width < 24 {
        let line = format!("{marker} {done}/{total}");
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(&line, width),
                fg(marker_color, mode).add_modifier(Modifier::BOLD),
            ))),
            area,
        );
        return;
    }
    let prefix = format!("{marker} ");
    let full_suffix = format!("  ·  {done}/{total} tasks  ·  ctrl+t expand");
    let short_suffix = format!("  ·  {done}/{total}  ·  ctrl+t");
    let minimal = format!("{marker} {done}/{total} · ctrl+t");
    let full_fits = width >= display_width(&format!("{prefix}{current}{full_suffix}"));
    if full_fits {
        let line = Line::from(vec![
            Span::styled(prefix, fg(marker_color, mode).add_modifier(Modifier::BOLD)),
            Span::styled(
                current,
                if active.is_some() {
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD)
                } else {
                    fg(palette.footer, mode)
                },
            ),
            Span::styled(full_suffix, fg(palette.dim, mode)),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        return;
    }
    if width >= display_width(&prefix) + display_width(&short_suffix) + 2 {
        let current_width =
            width.saturating_sub(display_width(&prefix) + display_width(&short_suffix));
        let current_shown = truncate_to_width(&current, current_width.max(1));
        let line = Line::from(truncate_line_spans(
            vec![
                Span::styled(prefix, fg(marker_color, mode).add_modifier(Modifier::BOLD)),
                Span::styled(
                    current_shown,
                    if active.is_some() {
                        fg(palette.accent, mode).add_modifier(Modifier::BOLD)
                    } else {
                        fg(palette.footer, mode)
                    },
                ),
                Span::styled(short_suffix, fg(palette.dim, mode)),
            ],
            width,
        ));
        frame.render_widget(Paragraph::new(line), area);
        return;
    }
    if width >= display_width(&minimal) {
        let (head, tail) = minimal.split_at(marker.len());
        let line = Line::from(vec![
            Span::styled(
                head.to_owned(),
                fg(marker_color, mode).add_modifier(Modifier::BOLD),
            ),
            Span::styled(tail.to_owned(), fg(palette.dim, mode)),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        return;
    }
    let compact = format!("{marker} {done}/{total}");
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate_to_width(&compact, width),
            fg(marker_color, mode).add_modifier(Modifier::BOLD),
        ))),
        area,
    );
}

/// The docked task panel.
fn render_task_panel(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
    compact: bool,
) {
    let total = model.todos.len();
    let done = model
        .todos
        .iter()
        .filter(|row| row.status == "completed")
        .count();
    let active = model
        .todos
        .iter()
        .filter(|row| row.status == "in_progress")
        .count();
    if area.width < 24 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(&format!("tasks {done}/{total}"), usize::from(area.width)),
                fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            ))),
            area,
        );
        return;
    }
    let max_rows = if compact { 2 } else { 5 };
    let (chosen, hidden) = todo_panel_rows(&model.todos, max_rows);
    let inner_width = usize::from(area.width.saturating_sub(2));
    let mut lines: Vec<Line<'static>> = Vec::new();
    for index in chosen {
        let row = &model.todos[index];
        let (marker, marker_style, content_style) = match row.status.as_str() {
            "completed" => ("✓", fg(palette.ok, mode), fg(palette.dim, mode)),
            "in_progress" => (
                "●",
                fg(palette.accent, mode).add_modifier(Modifier::BOLD),
                fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            ),
            _ => ("○", fg(palette.dim, mode), fg(palette.footer, mode)),
        };
        let content = truncate_to_width(
            &row.content.replace('\n', " "),
            inner_width.saturating_sub(2),
        );
        lines.push(Line::from(truncate_line_spans(
            vec![
                Span::styled(format!("{marker} "), marker_style),
                Span::styled(content, content_style),
            ],
            inner_width,
        )));
    }
    if hidden > 0 {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&format!("… +{hidden} more tasks"), inner_width),
            fg(palette.dim, mode),
        )));
    }
    let title_full = if active > 0 {
        format!(" tasks · {done}/{total} done · {active} in progress ")
    } else {
        format!(" tasks · {done}/{total} done ")
    };
    let title = if display_width(&title_full) <= usize::from(area.width) {
        title_full
    } else if active > 0
        && display_width(&format!(" tasks · {done}/{total} done ")) <= usize::from(area.width)
    {
        format!(" tasks · {done}/{total} done ")
    } else {
        format!(" tasks {done}/{total} ")
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode))
        .title(Span::styled(
            truncate_to_width(&title, usize::from(area.width)),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// A short display identifier for a subagent row (label wins elsewhere).
fn short_subagent_id(id: &str) -> String {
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

const SUBAGENT_PANEL_ROWS: usize = 4;

fn subagent_panel_bounds(model: &Model) -> (usize, usize, usize) {
    let total = model.subagents.len();
    let start = model
        .subagent_selected
        .saturating_sub(SUBAGENT_PANEL_ROWS.saturating_sub(1));
    let shown = total.saturating_sub(start).min(SUBAGENT_PANEL_ROWS);
    let hidden = total.saturating_sub(start.saturating_add(shown));
    (start, shown, hidden)
}

/// Height of the docked subagent panel (two lines per row).
fn subagent_panel_height(model: &Model) -> u16 {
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
fn render_subagent_panel(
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
    let hint = "↑/↓ select · enter transcript · p message · i interrupt · x clear · esc close";
    let hint_shown = truncate_to_width(hint, usize::from(inner.width));
    draw_inline_text(
        frame,
        area.x.saturating_add(1),
        area.y.saturating_add(area.height.saturating_sub(1)),
        inner.width,
        &hint_shown,
        fg(palette.dim, mode),
    );
}

/// Formats a byte count compactly (`1.2k`, `3.4M`, `512b`).
fn format_bytes(bytes: u64) -> String {
    let scaled = |divisor: u128| -> (u128, u128) {
        let tenths = (u128::from(bytes) * 10 + divisor / 2) / divisor;
        (tenths / 10, tenths % 10)
    };
    if bytes >= 1_048_576 {
        let (whole, tenth) = scaled(1_048_576);
        format!("{whole}.{tenth}M")
    } else if bytes >= 1_024 {
        let (whole, tenth) = scaled(1_024);
        format!("{whole}.{tenth}k")
    } else {
        format!("{bytes}b")
    }
}

/// The job lifecycle glyph and colour.
fn job_status_marker(status: &str, palette: &Palette, mode: ColorMode) -> (&'static str, Style) {
    match status {
        "running" => ("●", fg(palette.ok, mode).add_modifier(Modifier::BOLD)),
        "stopping" => ("◐", fg(palette.warn, mode)),
        "completed" => ("✓", fg(palette.ok, mode)),
        "failed" => ("✕", fg(palette.error, mode)),
        "killed" => ("■", fg(palette.warn, mode)),
        _ => ("○", fg(palette.dim, mode)),
    }
}

/// Formats a job duration in the frozen integer-second style (`12s`, `1m`).
fn format_job_duration(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h{}m", seconds / 3_600, (seconds % 3_600) / 60)
    }
}

/// Normalizes the bash producer's `exit code: N` detail to `exit N`.
fn normalize_job_detail(detail: &str) -> String {
    detail
        .strip_prefix("exit code: ")
        .map_or_else(|| detail.to_owned(), |code| format!("exit {code}"))
}

/// Formats a job's elapsed duration from its live start.
fn job_live_elapsed(row: &JobRow, now_ms: i64) -> String {
    row.started_at.map_or_else(String::new, |started| {
        let elapsed = u64::try_from(now_ms.saturating_sub(started).max(0)).unwrap_or(u64::MAX);
        format_job_duration(elapsed)
    })
}

/// Bounds for the jobs panel window: the selected row is always visible.
fn job_panel_bounds(model: &Model, max_rows: usize) -> (usize, usize, usize) {
    let total = model.jobs.len();
    let start = model
        .job_selected
        .saturating_sub(max_rows.saturating_sub(1));
    let shown = total.saturating_sub(start).min(max_rows);
    let hidden = total.saturating_sub(shown);
    (start, shown, hidden)
}

/// Height of the expanded jobs panel (borders + rows + overflow + hint).
fn job_panel_height(model: &Model, compact: bool) -> u16 {
    if model.jobs.is_empty() {
        return if compact { 4 } else { 5 };
    }
    let max_rows = if compact { 2 } else { 6 };
    let (_, shown, hidden) = job_panel_bounds(model, max_rows);
    u16::try_from(shown + usize::from(hidden > 0) + 3).unwrap_or(u16::MAX)
}

/// The compact live-jobs strip (`job_panel == false` with active jobs).
fn render_jobs_strip(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let live: Vec<&JobRow> = model.jobs.iter().filter(|row| row.is_live()).collect();
    if live.is_empty() {
        return;
    }
    let width = usize::from(area.width);
    let has_stopping = live.iter().any(|row| row.status == "stopping");
    let marker = if has_stopping { "◐" } else { "●" };
    let marker_color = if has_stopping {
        palette.warn
    } else {
        palette.ok
    };
    let word = if has_stopping { "active" } else { "running" };
    let count = live.len();
    if width < 24 {
        let text = format!("{marker} {count} {word}");
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(&text, width),
                fg(marker_color, mode).add_modifier(Modifier::BOLD),
            ))),
            area,
        );
        return;
    }
    let job_token = |row: &JobRow| {
        let elapsed = job_live_elapsed(row, now_ms);
        if elapsed.is_empty() {
            format!("{} {}", row.kind, row.display_label())
        } else {
            format!("{} {} {elapsed}", row.kind, row.display_label())
        }
    };
    let mut plain = format!("{marker} {count} {word}");
    if let Some(first) = live.first() {
        plain.push_str(" · ");
        plain.push_str(&job_token(first));
    }
    let show_second = live.len() > 1 && width >= 72;
    if show_second && let Some(second) = live.get(1) {
        plain.push_str(" · ");
        plain.push_str(&job_token(second));
    }
    let shown_tokens = if show_second { 2 } else { 1 };
    let hidden = live.len().saturating_sub(shown_tokens);
    if live.len() > 2 && hidden > 0 && width >= 48 {
        let _ = write!(plain, " · +{hidden}");
    }
    if width >= 40 {
        plain.push_str(" · /jobs manage");
    }
    let shown = truncate_to_width(&plain, width);
    let marker_end = split_boundary(&shown, marker.len());
    let (head, tail) = shown.split_at(marker_end);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                head.to_owned(),
                fg(marker_color, mode).add_modifier(Modifier::BOLD),
            ),
            Span::styled(tail.to_owned(), fg(palette.dim, mode)),
        ])),
        area,
    );
}

/// Finds the nearest char boundary at or before `max_bytes`.
fn split_boundary(text: &str, max_bytes: usize) -> usize {
    let mut index = max_bytes.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// The expanded `/jobs` panel (P-02): sorted rows, selection, hint, empty
/// state and stale marker.
#[expect(
    clippy::too_many_lines,
    reason = "the jobs row formatting, selection styling, overflow and empty state render in one ordered pass"
)]
fn render_job_panel(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
    compact: bool,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let total = model.jobs.len();
    let active = model.active_job_count();
    if area.width < 24 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_to_width(&format!("jobs {total}"), usize::from(area.width)),
                fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            ))),
            area,
        );
        return;
    }
    let inner_width = usize::from(area.width.saturating_sub(2));
    let mut lines: Vec<Line<'static>> = Vec::new();
    if total == 0 {
        lines.push(Line::from(Span::styled(
            truncate_to_width("No jobs for this session.", inner_width),
            fg(palette.dim, mode),
        )));
        lines.push(Line::from(Span::styled(
            truncate_to_width("esc close", inner_width),
            fg(palette.dim, mode),
        )));
    } else {
        let max_rows = if compact { 2 } else { 6 };
        let (start, shown, hidden) = job_panel_bounds(model, max_rows);
        for index in start..start + shown {
            let row = &model.jobs[index];
            let selected = index == model.job_selected;
            let (marker, marker_style) = job_status_marker(&row.status, palette, mode);
            let kind_raw: String = row.kind.chars().take(10).collect();
            let kind = format!("{kind_raw:<10}");
            let mut suffix = String::new();
            if row.is_live() {
                let elapsed = job_live_elapsed(row, now_ms);
                if elapsed.is_empty() {
                    let _ = write!(suffix, " · {}", row.status);
                } else {
                    let _ = write!(suffix, " · {} {elapsed}", row.status);
                }
                if let Some(progress) = row.progress.as_deref()
                    && !progress.trim().is_empty()
                {
                    let _ = write!(suffix, " · {progress}");
                }
            } else {
                let age = row.finished_at.map_or_else(String::new, |finished| {
                    let delta = now_ms.saturating_sub(finished).max(0);
                    format!("{} ago", format_relative_ms(delta))
                });
                let detail = row.detail.as_deref().map_or_else(
                    || match row.status.as_str() {
                        "failed" => "failed".to_owned(),
                        "killed" => "cancelled".to_owned(),
                        _ => "done".to_owned(),
                    },
                    normalize_job_detail,
                );
                let _ = write!(suffix, " · {}", row.status);
                if !age.is_empty() {
                    let _ = write!(suffix, " · {age}");
                }
                let _ = write!(suffix, " · {detail}");
            }
            if row.output_total > 0 {
                let _ = write!(suffix, " · out {}", format_bytes(row.output_total));
            }
            let label = row.display_label();
            let show_id = row.label.trim().is_empty() || inner_width >= 100;
            if show_id {
                let _ = write!(suffix, " · {}", row.id);
            }
            let prefix = format!("{} ", if selected { "› " } else { "  " });
            let marker_part = format!("{} ", "");
            let head_width = display_width(&prefix) + 1 + 1 + 10 + 1;
            let min_label = if inner_width >= 60 { 12 } else { 8 };
            let suffix_width = display_width(&suffix);
            let label_room = inner_width
                .saturating_sub(head_width + suffix_width)
                .max(min_label);
            let label_shown = truncate_to_width(label, label_room);
            let prefix_with_marker = format!("{prefix}{marker}{marker_part}");
            let _ = marker_part;
            let text = format!("{prefix_with_marker}{kind} {label_shown}{suffix}");
            let text = truncate_to_width(&text, inner_width);
            let line = if selected {
                let mut line = Line::from(Span::styled(
                    text,
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD),
                ));
                if mode != ColorMode::None {
                    line = line.style(Style::new().bg(palette.user_bg));
                }
                line
            } else {
                let prefix_end = split_boundary(&text, prefix_with_marker.len());
                let kind_end = split_boundary(&text, (prefix_end + kind.len()).min(text.len()));
                let label_end =
                    split_boundary(&text, (kind_end + 1 + label_shown.len()).min(text.len()));
                let prefix_text = &text[..prefix_end];
                let kind_text = &text[prefix_end..kind_end];
                let label_text = &text[kind_end..label_end];
                let suffix_text = &text[label_end..];
                Line::from(vec![
                    Span::styled(prefix_text.to_owned(), marker_style),
                    Span::styled(kind_text.to_owned(), fg(palette.dim, mode)),
                    Span::styled(label_text.to_owned(), fg(palette.footer, mode)),
                    Span::styled(suffix_text.to_owned(), fg(palette.dim, mode)),
                ])
            };
            lines.push(line);
        }
        if hidden > 0 {
            lines.push(Line::from(Span::styled(
                truncate_to_width(&format!("… +{hidden} more jobs"), inner_width),
                fg(palette.dim, mode),
            )));
        }
    }
    let mut title = if active > 0 {
        format!(" jobs · {active} active · {total} total ")
    } else {
        format!(" jobs · {total} total ")
    };
    if model.job_panel_stale {
        title.push_str("(stale) ");
    }
    if display_width(&title) > usize::from(area.width) && active > 0 {
        title = format!(" jobs · {total} total ");
        if model.job_panel_stale {
            title.push_str("(stale) ");
        }
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode))
        .title(Span::styled(
            truncate_to_width(&title, usize::from(area.width)),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let hint = "↑/↓ select · enter output · k kill · esc close";
    if total > 0 {
        let max_body = inner.height.saturating_sub(1);
        let lines_shown: Vec<Line> = lines.into_iter().take(usize::from(max_body)).collect();
        frame.render_widget(Paragraph::new(lines_shown), inner);
    } else {
        frame.render_widget(Paragraph::new(lines), inner);
    }
    let hint_y = inner.y.saturating_add(inner.height.saturating_sub(1));
    draw_inline_text(
        frame,
        inner.x,
        hint_y,
        inner.width,
        &truncate_to_width(hint, usize::from(inner.width)),
        fg(palette.dim, mode),
    );
}

/// The footer status for a scrollable preview: visible line range and
/// distance to the bottom as a percentage.
fn scroll_status(scroll: usize, total: usize, height: usize) -> String {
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

/// Facts returned by one preview draw for the search state.
struct PreviewDrawInfo {
    /// Visual row of each rendered query occurrence.
    match_rows: Vec<usize>,
    /// Body height of the card in rows.
    viewport_rows: u16,
    /// Effective top scroll row of the preview at this frame.
    effective_scroll: u16,
    /// Maximum top scroll row of the preview at this frame.
    max_scroll: u16,
}

/// Refreshes the cached preview search rows after a preview frame.
fn sync_preview_search(model: &mut Model, info: Option<PreviewDrawInfo>) {
    let Some(info) = info else {
        return;
    };
    if let Some(search) = model.preview_search.as_mut() {
        search.match_rows = info.match_rows;
        search.viewport_rows = info.viewport_rows;
        if search.match_rows.is_empty() {
            search.selected = 0;
        } else {
            search.selected = search.selected.min(search.match_rows.len() - 1);
        }
    }
}

/// Highlights every case-insensitive query occurrence in rendered preview
/// lines and returns the visual row of each occurrence.
fn apply_preview_search(
    lines: &mut [Line<'static>],
    search: Option<&crate::model::PreviewSearch>,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<usize> {
    let Some(search) = search else {
        return Vec::new();
    };
    let query = search.query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut match_rows = Vec::new();
    for (row, line) in lines.iter_mut().enumerate() {
        let plain: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        let found = crate::search::find_folded(&plain, &query);
        if found.is_empty() {
            continue;
        }
        let mut ranges = Vec::with_capacity(found.len());
        for (start, end) in found {
            let index = match_rows.len();
            match_rows.push(row);
            ranges.push((start, end, index == search.selected));
        }
        *line = highlight_search_line(line, &ranges, palette, mode);
    }
    match_rows
}

/// The preview card footer line, including search state when open.
fn preview_footer_text(
    status: &str,
    search: Option<&crate::model::PreviewSearch>,
    match_count: usize,
) -> String {
    let Some(search) = search else {
        return format!(
            "{status} · ↑/↓ scroll · pgup/pgdn · esc close · ctrl+f find · ctrl+x copy"
        );
    };
    let query = search.query.trim();
    let display = if query.is_empty() {
        "(type to search)"
    } else {
        query
    };
    let position = if match_count == 0 {
        "0/0".to_owned()
    } else {
        format!(
            "{}/{}",
            search.selected.min(match_count - 1) + 1,
            match_count
        )
    };
    if search.editing {
        format!("find: {display}▏ ({position}) · enter done · esc close search")
    } else {
        format!(
            "find: {display} ({position}) · enter/n next · shift+enter/N prev · esc close search"
        )
    }
}

/// Draws one read-only preview card: bordered title, scrollable body with
/// the shared scrollbar and status footer. The caller wraps its lines to the
/// card's inner width (so scroll offsets are visual rows).
#[expect(
    clippy::too_many_arguments,
    reason = "the preview card receives its frame, geometry, title, rendered lines, scroll, search and style"
)]
fn draw_preview_card(
    frame: &mut Frame,
    area: Rect,
    title: String,
    mut lines: Vec<Line<'static>>,
    scroll: usize,
    search: Option<&crate::model::PreviewSearch>,
    palette: &Palette,
    mode: ColorMode,
) -> Option<PreviewDrawInfo> {
    let overlay = preview_overlay_rect(area);
    if overlay.width == 0 || overlay.height == 0 {
        return None;
    }
    let match_rows = apply_preview_search(&mut lines, search, palette, mode);
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(
            title,
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let max_scroll = lines.len().saturating_sub(usize::from(body.height));
    let scroll = scroll.min(max_scroll);
    let status = scroll_status(scroll, lines.len(), usize::from(body.height));
    let visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(borrow_line)
        .collect();
    frame.render_widget(Paragraph::new(visible), body);
    render_scrollbar(frame, body, scroll, lines.len(), palette, mode);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            preview_footer_text(&status, search, match_rows.len()),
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

/// Wraps plain preview lines to the card width in the dim voice.
fn wrapped_plain_preview(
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

/// Builds the file preview's wrapped, numbered, highlighted rows.
fn file_preview_lines(
    path: &str,
    lines: &[String],
    width: u16,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let lang = language_for_path(path);
    let colors = md_colors(palette, mode);
    let gutter_width = lines.len().to_string().len().max(3);
    let gutter_cells = u16::try_from(gutter_width + 3).unwrap_or(u16::MAX);
    let content_width = width.saturating_sub(gutter_cells).max(1);
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let parts = input_layout::wrap_line(line, content_width);
        for (row, part) in parts.iter().enumerate() {
            let mut spans = Vec::new();
            if row == 0 {
                spans.push(Span::styled(
                    format!("{:>gutter_width$} │ ", index + 1),
                    fg(palette.dim, mode),
                ));
            } else {
                spans.push(Span::styled(
                    " ".repeat(usize::from(gutter_cells)),
                    fg(palette.dim, mode),
                ));
            }
            if lang.is_some() && !part.is_empty() {
                spans.extend(code_line_spans(part, lang, colors));
            } else {
                spans.push(Span::styled(part.clone(), fg(palette.dim, mode)));
            }
            out.push(Line::from(spans));
        }
    }
    out
}

/// The read-only job-output preview overlay with live-follow semantics.
#[expect(
    clippy::too_many_lines,
    clippy::option_if_let_else,
    reason = "the job preview border/footer/header and follow-aware scroll render in one ordered pass"
)]
fn draw_job_output(
    frame: &mut Frame,
    area: Rect,
    preview: &JobOutputPreview,
    search: Option<&crate::model::PreviewSearch>,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) -> Option<PreviewDrawInfo> {
    let overlay = preview_overlay_rect(area);
    if overlay.width == 0 || overlay.height == 0 {
        return None;
    }
    let live = matches!(preview.status.as_str(), "running" | "stopping");
    let elapsed = preview.started_at.map_or_else(String::new, |started| {
        let delta = u64::try_from(now_ms.saturating_sub(started).max(0)).unwrap_or(u64::MAX);
        format_job_duration(delta)
    });
    let title = if live && !preview.follow_closed {
        if elapsed.is_empty() {
            format!(" Job · {} · {} ", preview.title, preview.status)
        } else {
            format!(" Job · {} · {} {elapsed} ", preview.title, preview.status)
        }
    } else {
        format!(" Job · {} · {} ", preview.title, preview.status)
    };
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode))
        .title(Span::styled(
            truncate_to_width(&title, usize::from(overlay.width)),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let width = inner.width.max(1);
    let dim = fg(palette.dim, mode);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let state_text = if preview.follow_closed {
        format!(
            "{} · out {} · live ended",
            preview.status,
            format_bytes(preview.output_total)
        )
    } else {
        let state = if preview.follow_live {
            "follow live"
        } else {
            "paused"
        };
        if elapsed.is_empty() {
            format!(
                "{} · out {} · {state}",
                preview.status,
                format_bytes(preview.output_total)
            )
        } else {
            format!(
                "{} {elapsed} · out {} · {state}",
                preview.status,
                format_bytes(preview.output_total)
            )
        }
    };
    for part in input_layout::wrap_line(&state_text, width) {
        lines.push(Line::from(Span::styled(part, dim)));
    }
    if preview.dropped {
        lines.push(Line::from(Span::styled(
            truncate_to_width("… earlier output dropped", usize::from(width)),
            dim,
        )));
    }
    for raw in &preview.lines {
        for part in input_layout::wrap_line(raw, width) {
            lines.push(Line::from(Span::styled(part, dim)));
        }
    }
    let match_rows = apply_preview_search(&mut lines, search, palette, mode);
    let total = lines.len();
    let max_scroll = total.saturating_sub(usize::from(body.height));
    let scroll = if preview.follow_live {
        max_scroll
    } else {
        usize::from(preview.scroll).min(max_scroll)
    };
    let status = scroll_status(scroll, total, usize::from(body.height));
    let visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(borrow_line)
        .collect();
    frame.render_widget(Paragraph::new(visible), body);
    render_scrollbar(frame, body, scroll, total, palette, mode);
    let footer = if let Some(search) = search {
        preview_footer_text(&status, Some(search), match_rows.len())
    } else if preview.follow_closed {
        format!("{status} · live ended · {} · esc close", preview.status)
    } else if preview.follow_live {
        format!("{status} · following live · ctrl+f find · esc close")
    } else {
        format!("{status} · scrolled up (End to follow) · ctrl+f find · esc close")
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate_to_width(&footer, usize::from(inner.width)),
            dim,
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

/// The read-only text-file preview overlay.
fn draw_file_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::FilePreview,
    search: Option<&crate::model::PreviewSearch>,
    palette: &Palette,
    mode: ColorMode,
) -> Option<PreviewDrawInfo> {
    let width = preview_overlay_rect(area).width.saturating_sub(2).max(1);
    let lines = file_preview_lines(&preview.path, &preview.lines, width, palette, mode);
    draw_preview_card(
        frame,
        area,
        format!(" File · {} ", preview.path),
        lines,
        usize::from(preview.scroll),
        search,
        palette,
        mode,
    )
}

/// The modal `/workflows` overlay: run list and scrollable detail view.
#[expect(
    clippy::too_many_lines,
    reason = "the workflow list/detail overlays render their chrome, rows and log in one pass"
)]
fn draw_workflow_overlay(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    overlay_state: &crate::model::WorkflowOverlay,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) {
    let overlay = preview_overlay_rect(area);
    if overlay.width == 0 || overlay.height == 0 {
        return;
    }
    if let Some(detail) = &overlay_state.detail
        && let Some(run) = model.workflows.iter().find(|run| run.id == detail.run_id)
    {
        draw_workflow_detail(frame, overlay, run, detail, palette, mode, now_ms);
        return;
    }
    let total = model.workflows.len();
    let running = model
        .workflows
        .iter()
        .filter(|run| run.status == "running")
        .count();
    let title = format!(" Workflows · {running} running · {total} total ");
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode))
        .title(Span::styled(
            truncate_to_width(&title, usize::from(overlay.width)),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let body_height = inner.height.saturating_sub(1);
    let width = usize::from(inner.width);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let sorted = model.workflow_sorted_indices();
    if sorted.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_to_width("No workflow runs in this session.", width),
            fg(palette.dim, mode),
        )));
        lines.push(Line::from(Span::styled(
            truncate_to_width("esc close", width),
            fg(palette.dim, mode),
        )));
    } else {
        let selected = overlay_state.selected.min(sorted.len() - 1);
        let visible = usize::from(body_height).max(1);
        let start = selected.saturating_sub(visible.saturating_sub(1));
        for (position, index) in sorted.iter().enumerate().skip(start).take(visible) {
            let run = &model.workflows[*index];
            let is_selected = position == selected;
            let (marker, marker_color) = workflow_status_marker(&run.status, palette);
            let phase = workflow_phase_segment(run);
            let agents = if run.agents_started > 0 {
                format!(" · {}/{} agents", run.agents_done, run.agents_started)
            } else {
                String::new()
            };
            let timing = if run.status == "running" {
                let elapsed =
                    u64::try_from(now_ms.saturating_sub(run.started_ms).max(0)).unwrap_or(u64::MAX);
                format_job_duration(elapsed)
            } else {
                let delta = now_ms
                    .saturating_sub(run.ended_ms.unwrap_or(run.started_ms))
                    .max(0);
                format!("{} ago", format_relative_ms(delta))
            };
            let error = run
                .error
                .as_deref()
                .filter(|error| !error.trim().is_empty())
                .map(|error| format!(" · {error}"))
                .unwrap_or_default();
            let text = format!(
                "{}{marker} {} · {} · {timing}{phase}{agents}{error}",
                if is_selected { "› " } else { "  " },
                run.name,
                run.status
            );
            let line = if is_selected {
                let mut line = Line::from(Span::styled(
                    truncate_to_width(&text, width),
                    fg(palette.accent, mode).add_modifier(Modifier::BOLD),
                ));
                if mode != ColorMode::None {
                    line = line.style(Style::new().bg(palette.user_bg));
                }
                line
            } else {
                let marker_prefix = format!("  {marker} {}", run.name);
                let suffix = format!(" · {} · {timing}{phase}{agents}{error}", run.status);
                Line::from(vec![
                    Span::styled(
                        truncate_to_width(&marker_prefix, width),
                        fg(marker_color, mode),
                    ),
                    Span::styled(truncate_to_width(&suffix, width), fg(palette.footer, mode)),
                ])
            };
            lines.push(line);
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
    let hint = "↑/↓ select · enter details · esc close";
    draw_inline_text(
        frame,
        inner.x,
        inner.y.saturating_add(inner.height.saturating_sub(1)),
        inner.width,
        &truncate_to_width(hint, width),
        fg(palette.dim, mode),
    );
}

/// The status glyph and color for one workflow run.
fn workflow_status_marker(
    status: &str,
    palette: &Palette,
) -> (&'static str, ratatui::style::Color) {
    match status {
        "running" => ("●", palette.ok),
        "completed" => ("✓", palette.ok),
        "failed" => ("✕", palette.error),
        "cancelled" => ("■", palette.warn),
        _ => ("○", palette.dim),
    }
}

/// The phase segment of a workflow run list row.
fn workflow_phase_segment(run: &WorkflowRun) -> String {
    match (run.phase_index, run.phase_total, run.phase_title.as_deref()) {
        (Some(index), Some(total), Some(title)) if !title.is_empty() => {
            format!(" · phase {index}/{total}: {title}")
        }
        (Some(index), Some(total), _) => format!(" · phase {index}/{total}"),
        (_, _, Some(title)) if !title.is_empty() => format!(" · phase {title}"),
        _ => String::new(),
    }
}

/// The scrollable workflow detail overlay.
fn draw_workflow_detail(
    frame: &mut Frame,
    overlay: Rect,
    run: &WorkflowRun,
    detail: &crate::model::WorkflowDetailView,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
) {
    let title = format!(" Workflow · {} · {} ", run.name, run.status);
    frame.render_widget(Clear, overlay);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode))
        .title(Span::styled(
            truncate_to_width(&title, usize::from(overlay.width)),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(overlay);
    frame.render_widget(block, overlay);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let body = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let width = inner.width.max(1);
    let mut lines: Vec<String> = Vec::new();
    let started = format_relative_ms(now_ms.saturating_sub(run.started_ms).max(0));
    let mut first = format!("run {} · started {started} ago", run.id);
    let phase = workflow_phase_segment(run);
    if !phase.is_empty() {
        first.push_str(&phase);
    }
    lines.push(first);
    lines.push(format!(
        "agents: {} running · {} done · {} failed · total {} started",
        run.agents_running, run.agents_done, run.agents_failed, run.agents_started
    ));
    lines.push("── log ──".to_owned());
    lines.extend(run.log.iter().cloned());
    if let Some(error) = &run.error {
        lines.push(format!("error: {error}"));
    }
    let wrapped = input_layout::wrap_lines(&lines, width);
    let styled: Vec<Line<'static>> = wrapped
        .iter()
        .map(|line| Line::from(Span::styled(line.clone(), fg(palette.dim, mode))))
        .collect();
    let max_scroll = styled.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(detail.scroll).min(max_scroll);
    let status = scroll_status(scroll, styled.len(), usize::from(body.height));
    let visible: Vec<Line> = styled
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(borrow_line)
        .collect();
    frame.render_widget(Paragraph::new(visible), body);
    render_scrollbar(frame, body, scroll, styled.len(), palette, mode);
    let footer = format!("{status} · esc close");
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
}

/// The generic read-only management overlay (`/plugins`, `/mcp`,
/// `/config`, `/changes`).
fn draw_info_panel(
    frame: &mut Frame,
    area: Rect,
    panel: &InfoPanel,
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
            format!(" {} ", panel.title),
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
    // Wrap before slicing: the scroll extent and the rendered rows must be
    // measured against the same wrapped line list, otherwise wrapped tails
    // fall past the last reachable scroll offset (OV-02).
    let wrapped = input_layout::wrap_lines(&panel.lines, body.width);
    let mut lines: Vec<Line> = wrapped
        .iter()
        .map(|line| Line::from(Span::styled(line.clone(), fg(palette.dim, mode))))
        .collect();
    let match_rows = apply_preview_search(&mut lines, search, palette, mode);
    let max_scroll = lines.len().saturating_sub(usize::from(body.height));
    let scroll = usize::from(panel.scroll).min(max_scroll);
    let status = scroll_status(scroll, lines.len(), usize::from(body.height));
    let visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .map(borrow_line)
        .collect();
    frame.render_widget(Paragraph::new(visible), body);
    render_scrollbar(frame, body, scroll, lines.len(), palette, mode);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            preview_footer_text(&status, search, match_rows.len()),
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

/// The masked credential prompt (`/key <ref>`).
#[expect(
    clippy::too_many_arguments,
    reason = "the renderer takes focus, caret and reveal state alongside the frame/palette"
)]
fn draw_secret_prompt(
    frame: &mut Frame,
    area: Rect,
    prompt: &SecretPrompt,
    palette: &Palette,
    mode: ColorMode,
    focused: bool,
    caret: usize,
    reveal: bool,
    hardware: bool,
) {
    let overlay = secret_overlay_rect(area);
    if overlay.width == 0 || overlay.height == 0 {
        return;
    }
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
    let reference = truncate_to_width(
        &format!(
            "ref: {} · {} chars",
            prompt.reference,
            prompt.value.chars().count()
        ),
        usize::from(inner.width),
    );
    let total = prompt.value.chars().count();
    let mut caret = caret.min(prompt.value.len());
    while caret > 0 && !prompt.value.is_char_boundary(caret) {
        caret -= 1;
    }
    let caret_chars = prompt.value[..caret].chars().count();
    let room = usize::from(inner.width.saturating_sub(1));
    let (start, end, caret_col) = if total <= room {
        (0, total, caret_chars)
    } else {
        let start = caret_chars
            .saturating_sub(room)
            .min(total.saturating_sub(room));
        let end = (start + room).min(total);
        (start, end, caret_chars.saturating_sub(start))
    };
    let shown: String = if reveal {
        prompt
            .value
            .chars()
            .skip(start)
            .take(end.saturating_sub(start))
            .collect()
    } else {
        "•".repeat(end.saturating_sub(start))
    };
    let hint = if reveal {
        "enter store · esc cancel · ctrl+r hide · value visible"
    } else {
        "enter store · esc cancel · ctrl+r reveal · value is masked"
    };
    let lines = vec![
        Line::from(Span::styled(reference, fg(palette.dim, mode))),
        Line::from(Span::styled(
            truncate_to_width(&shown, usize::from(inner.width)),
            fg(palette.ok, mode),
        )),
        Line::from(Span::styled(
            truncate_to_width(hint, usize::from(inner.width)),
            fg(palette.dim, mode),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
    if focused && inner.height > 1 {
        let column = u16::try_from(caret_col)
            .unwrap_or(u16::MAX)
            .min(inner.width.saturating_sub(1));
        place_focused_cursor(frame, hardware, inner.x + column, inner.y + 1);
    }
}

/// The terminal attach overlay (`/terminal <id>`).
/// Maps one ANSI terminal style onto a ratatui [`Style`].
fn terminal_cell_style(style: crate::terminal_view::TerminalStyle) -> Style {
    use ratatui::style::Color;
    let map = |color: crate::terminal_view::TerminalColor| match color {
        crate::terminal_view::TerminalColor::Default => Color::Reset,
        crate::terminal_view::TerminalColor::Named(index)
        | crate::terminal_view::TerminalColor::Indexed(index) => Color::Indexed(index),
        crate::terminal_view::TerminalColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
    };
    let mut out = Style::new();
    if style.fg != crate::terminal_view::TerminalColor::Default {
        out = out.fg(map(style.fg));
    }
    if style.bg != crate::terminal_view::TerminalColor::Default {
        out = out.bg(map(style.bg));
    }
    if style.bold {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.dim {
        out = out.add_modifier(Modifier::DIM);
    }
    if style.italic {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.underline {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    if style.reverse {
        out = out.add_modifier(Modifier::REVERSED);
    }
    out
}

fn terminal_short_id(id: &str) -> String {
    let raw = id.rsplit('-').next().unwrap_or(id);
    let skip = raw.chars().count().saturating_sub(6);
    let tail: String = raw.chars().skip(skip).collect();
    if id.starts_with("term-") && id.len() > tail.len() {
        format!("term-{tail}")
    } else {
        tail
    }
}

fn terminal_line_spans(line: &[(char, crate::terminal_view::TerminalStyle)]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut current: Option<crate::terminal_view::TerminalStyle> = None;
    for &(ch, style) in line {
        if current != Some(style) && !text.is_empty() {
            spans.push(Span::styled(
                std::mem::take(&mut text),
                terminal_cell_style(current.unwrap_or_default()),
            ));
        }
        current = Some(style);
        text.push(ch);
    }
    if !text.is_empty() {
        spans.push(Span::styled(
            text,
            terminal_cell_style(current.unwrap_or_default()),
        ));
    }
    Line::from(spans)
}

fn draw_inline_text(
    frame: &mut Frame,
    x: u16,
    y: u16,
    max_width: u16,
    text: &str,
    style: Style,
) -> u16 {
    if max_width == 0 {
        return 0;
    }
    let buffer = frame.buffer_mut();
    let mut column = x;
    let end = x.saturating_add(max_width);
    for ch in text.chars() {
        let width = u16::try_from(display_width(&ch.to_string())).unwrap_or(1);
        if width == 0 {
            continue;
        }
        if column.saturating_add(width) > end {
            break;
        }
        if let Some(cell) = buffer.cell_mut((column, y)) {
            cell.set_symbol(&ch.to_string());
            cell.set_style(style);
        }
        if width == 2
            && column.saturating_add(1) < end
            && let Some(cell) = buffer.cell_mut((column.saturating_add(1), y))
        {
            cell.set_symbol(" ");
            cell.set_style(style);
        }
        column += width;
    }
    column.saturating_sub(x)
}

fn truncate_line_spans(spans: Vec<Span<'static>>, max_width: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0_usize;
    'outer: for span in spans {
        let mut text = String::new();
        for ch in span.content.chars() {
            let width = display_width(&ch.to_string());
            if used.saturating_add(width) > max_width {
                if !text.is_empty() {
                    out.push(Span::styled(text, span.style));
                }
                break 'outer;
            }
            used += width;
            text.push(ch);
        }
        if !text.is_empty() {
            out.push(Span::styled(text, span.style));
        }
    }
    out
}

fn draw_inline_spans(frame: &mut Frame, x: u16, y: u16, max_width: u16, spans: &[Span<'_>]) -> u16 {
    let mut used = 0_u16;
    for span in spans {
        let remaining = max_width.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        used = used.saturating_add(draw_inline_text(
            frame,
            x.saturating_add(used),
            y,
            remaining,
            &span.content,
            span.style,
        ));
    }
    used
}

#[expect(
    clippy::too_many_lines,
    clippy::option_if_let_else,
    reason = "one terminal frame lays out body, cursor, selection, scrollbar, and border chrome in order"
)]
fn draw_terminal(
    frame: &mut Frame,
    area: Rect,
    view: &TerminalView,
    palette: &Palette,
    mode: ColorMode,
    hardware: bool,
    now_ms: i64,
) {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(fg(palette.dim, mode));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let cursor = if view.writable && !view.closed && view.cursor_visible() {
        view.cursor()
    } else {
        None
    };
    let total = view
        .line_count()
        .max(cursor.map_or(0, |(line, _)| line.saturating_add(1)));
    let height = usize::from(inner.height);
    let max_scroll = total.saturating_sub(height);
    let back = usize::from(view.scroll).min(max_scroll);
    let scroll = max_scroll.saturating_sub(back);
    let lines = view.styled_lines_range(scroll, height);
    let visible: Vec<Line> = lines.iter().map(|line| terminal_line_spans(line)).collect();
    frame.render_widget(Paragraph::new(visible), inner);

    let search_style = if mode == ColorMode::None {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new().bg(palette.warn).fg(palette.user_bg)
    };
    if let Some(search) = view.search() {
        for hit in &search.matches {
            if hit.line < scroll || hit.line >= scroll + height {
                continue;
            }
            let row = inner.y + u16::try_from(hit.line - scroll).unwrap_or(u16::MAX);
            let last_col = usize::from(inner.width.saturating_sub(1));
            let first = hit.start_col.min(last_col);
            let last = hit.end_col.min(last_col);
            for column in first..=last {
                let x = inner.x + u16::try_from(column).unwrap_or(u16::MAX);
                if let Some(cell) = frame.buffer_mut().cell_mut((x, row)) {
                    cell.set_style(search_style);
                }
            }
        }
    }
    let selection_style = if mode == ColorMode::None {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new().bg(palette.accent).fg(palette.user_bg)
    };
    if let Some(selection) = view.selection() {
        let ((start_line, start_col), (end_line, end_col)) = selection.ordered();
        for line_index in start_line..=end_line {
            if line_index < scroll || line_index >= scroll + height {
                continue;
            }
            let row = inner.y + u16::try_from(line_index - scroll).unwrap_or(u16::MAX);
            let first = if line_index == start_line {
                start_col
            } else {
                0
            };
            let last = if line_index == end_line {
                end_col
            } else {
                usize::from(inner.width.saturating_sub(1))
            };
            let first = first.min(usize::from(inner.width.saturating_sub(1)));
            let last = last.min(usize::from(inner.width.saturating_sub(1)));
            for column in first..=last {
                let x = inner.x + u16::try_from(column).unwrap_or(u16::MAX);
                if let Some(cell) = frame.buffer_mut().cell_mut((x, row)) {
                    cell.set_style(selection_style);
                }
            }
        }
    }

    if let Some((line, column)) = cursor
        && back == 0
        && line >= scroll
        && line < scroll + height
        && inner.width > 0
    {
        let row = inner.y + u16::try_from(line - scroll).unwrap_or(u16::MAX);
        let column = column.min(usize::from(inner.width.saturating_sub(1)));
        let x = inner.x + u16::try_from(column).unwrap_or(u16::MAX);
        if hardware {
            frame.set_cursor_position(Position::new(x, row));
        } else if let Some(cell) = frame.buffer_mut().cell_mut((x, row)) {
            let style = if mode == ColorMode::None {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new().bg(palette.accent).fg(palette.user_bg)
            };
            cell.set_style(style);
        }
    }

    let right_x = area.x.saturating_add(area.width.saturating_sub(1));
    if max_scroll > 0 && inner.height > 0 && area.width > 0 {
        let total_height = usize::from(inner.height);
        let thumb_height = ((total_height * total_height) / total.max(1)).clamp(1, total_height);
        let travel = total_height.saturating_sub(thumb_height);
        let thumb_top = scroll.saturating_mul(travel) / max_scroll.max(1);
        for row in 0..total_height {
            let y = inner.y + u16::try_from(row).unwrap_or(u16::MAX);
            let thumb = row >= thumb_top && row < thumb_top.saturating_add(thumb_height);
            let (symbol, style) = if thumb {
                ("█", fg(palette.accent, mode))
            } else {
                ("│", fg(palette.dim, mode))
            };
            if let Some(cell) = frame.buffer_mut().cell_mut((right_x, y)) {
                cell.set_symbol(symbol);
                cell.set_style(style);
            }
        }
    }

    // Top border: the frozen `Terminal · shell · title · short-id` title;
    // wide frames append the detach hint. Status semantics remain visible in
    // the suffix while keeping the exact prefix.
    let program = view
        .shell
        .as_deref()
        .filter(|shell| !shell.trim().is_empty())
        .unwrap_or(&view.title);
    let display_title = view
        .osc_title()
        .map(str::trim)
        .filter(|title| !title.is_empty() && *title != program.trim())
        .unwrap_or_else(|| view.title.trim());
    let mut title_text = format!(" Terminal · {}", program.trim());
    if !display_title.is_empty() && display_title != program.trim() {
        title_text.push_str(" · ");
        title_text.push_str(display_title);
    }
    if !view.id.trim().is_empty() {
        title_text.push_str(" · ");
        title_text.push_str(&terminal_short_id(&view.id));
    }
    if view.closed {
        title_text.push_str(" · closed");
        if let Some(code) = view.exit_code {
            let _ = write!(title_text, " exit {code}");
        }
    } else if !view.writable {
        title_text.push_str(" · read-only");
    }
    let detach_hint = " · esc detach";
    let show_detach = area.width >= 50;
    let detach_width = u16::try_from(display_width(detach_hint)).unwrap_or(0);
    let title_max = if show_detach {
        inner.width.saturating_sub(detach_width)
    } else {
        inner.width
    };
    draw_inline_text(
        frame,
        area.x.saturating_add(1),
        area.y,
        title_max,
        &truncate_to_width(&title_text, usize::from(title_max)),
        fg(palette.accent, mode).add_modifier(Modifier::BOLD),
    );
    if show_detach {
        draw_inline_text(
            frame,
            area.x
                .saturating_add(area.width.saturating_sub(1))
                .saturating_sub(detach_width),
            area.y,
            detach_width,
            detach_hint,
            fg(palette.dim, mode),
        );
    }

    // Bottom border: scroll/live status on the left, new-output/live hint right.
    let bottom_y = area.y.saturating_add(area.height.saturating_sub(1));
    let (status_text, status_style, right_hint) = if let Some(search) = view.search() {
        let matches = search.matches.len();
        let right = if matches == 0 {
            "No matches".to_owned()
        } else {
            format!("{}/{}", search.selected + 1, matches)
        };
        (
            format!("/{}", search.query),
            fg(palette.accent, mode).add_modifier(Modifier::BOLD),
            right,
        )
    } else if let Some(flash) = view.flash_text(now_ms) {
        (flash.to_owned(), fg(palette.ok, mode), String::new())
    } else if back > 0 {
        (
            format!(
                "↑{back} · SCROLL · {}",
                scroll_status(scroll, total, height)
            ),
            fg(palette.warn, mode),
            if view.new_lines() > 0 {
                format!("↓ {} new lines", view.new_lines())
            } else {
                "shift+End live".to_owned()
            },
        )
    } else {
        (
            format!("● LIVE · {total}/{total}"),
            fg(palette.ok, mode),
            String::new(),
        )
    };
    let right_width = u16::try_from(display_width(&right_hint)).unwrap_or(0);
    let inner_width = inner.width;
    let show_right = right_width > 0 && inner_width >= right_width.saturating_add(12);
    let status_max = if show_right {
        inner_width.saturating_sub(right_width.saturating_add(1))
    } else {
        inner_width
    };
    let status_shown = truncate_to_width(&status_text, usize::from(status_max));
    draw_inline_text(
        frame,
        area.x.saturating_add(1),
        bottom_y,
        status_max,
        &status_shown,
        status_style,
    );
    if show_right {
        draw_inline_text(
            frame,
            area.x
                .saturating_add(area.width.saturating_sub(1))
                .saturating_sub(right_width),
            bottom_y,
            right_width,
            &right_hint,
            if view.new_lines() > 0 {
                fg(palette.accent, mode)
            } else {
                fg(palette.dim, mode)
            },
        );
    }
}

/// The read-only child-session preview overlay.
#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the preview renderer receives the overlay, palette, search state and subagent chrome metadata"
)]
fn draw_subagent_preview(
    frame: &mut Frame,
    area: Rect,
    preview: &crate::model::SubagentPreview,
    search: Option<&crate::model::PreviewSearch>,
    palette: &Palette,
    mode: ColorMode,
    now_ms: i64,
    meta: Option<(&str, &str, i64)>,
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
    let scroll = usize::from(preview.scroll).min(max_scroll);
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
    let right_hint = "p msg · i int";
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
            fg(palette.dim, mode),
        );
    }
    let bottom_y = overlay.y.saturating_add(overlay.height.saturating_sub(1));
    let esc_hint = "esc close";
    let esc_width = u16::try_from(display_width(esc_hint)).unwrap_or(0);
    let show_esc = inner.width >= esc_width.saturating_add(16);
    let status_max = if show_esc {
        inner.width.saturating_sub(esc_width.saturating_add(1))
    } else {
        inner.width
    };
    let footer = if search.is_some() {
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
        fg(palette.dim, mode),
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
        effective_scroll: 0,
        max_scroll: 0,
    })
}

/// The parent-to-child message composer (bottom-anchored overlay).
#[expect(
    clippy::too_many_arguments,
    reason = "the overlay renderer receives its frame, model slice, palette and focus flags"
)]
fn draw_subagent_prompt(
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
    let hint = "enter send · shift+enter newline · esc cancel";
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

/// Rendered approval-card facts: effective command scroll and option hit rows.
struct ApprovalDraw {
    /// The effective scroll offset (rows from the top of the wrapped command).
    scroll: u16,
    /// Screen row → option index for pointer clicks.
    hits: Vec<(u16, usize)>,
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
fn draw_approval(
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

/// The visible window of the picker filter and the caret's display column
/// inside it. The window scrolls horizontally so the caret stays visible.
fn filter_window(filter: &str, caret: usize, room: usize) -> (String, usize) {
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
fn draw_picker(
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
                    &format!("{marker}{}{current}", row.label),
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
        let hint = if picker.rows.is_empty() {
            picker.kind.hint().to_owned()
        } else {
            format!(
                "{} · {}/{}",
                picker.kind.hint(),
                picker.selected + 1,
                picker.rows.len()
            )
        };
        let hint = truncate_to_width(&hint, usize::from(inner.width));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, fg(palette.dim, mode)))),
            Rect {
                y: inner.y + inner.height.saturating_sub(1),
                height: 1,
                ..inner
            },
        );
    }
}

/// The transcript search overlay's outer rectangle.
fn search_overlay_rect(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let width = area.width.saturating_sub(4).clamp(20, 80).min(area.width);
    let height = area.height.saturating_sub(4).clamp(6, 16).min(area.height);
    centered_rect(area, width, height)
}

/// A snippet window around one match: the full match stays visible when it
/// fits, with optional context before and after.
fn search_snippet(line: &str, start: usize, end: usize, width: usize) -> (String, String, String) {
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

/// The search overlay: query line, match list and a count/keys footer.
#[expect(
    clippy::too_many_lines,
    reason = "the search overlay draws its query, match window and footer in one pass"
)]
fn draw_search_panel(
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
fn draw_plan_preview(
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
fn push_wrapped_line(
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
struct QuestionDraw {
    /// The effective scroll offset (rows).
    scroll: u16,
    /// Screen row → action for pointer clicks.
    hits: Vec<QuestionHitRow>,
}

/// Records all visual rows of one logical target as clickable.
fn record_question_hit(hits: &mut Vec<QuestionHitRow>, start: usize, end: usize, hit: QuestionHit) {
    for row in start..end {
        hits.push(QuestionHitRow {
            row: u16::try_from(row).unwrap_or(u16::MAX),
            hit,
        });
    }
}

/// The full-screen question dialog.
#[expect(
    clippy::too_many_lines,
    reason = "the dialog renders its per-question and review pages in one ordered pass"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the question renderer receives its frame, dialog, palette and focus/scroll flags"
)]
fn draw_question(
    frame: &mut Frame,
    area: Rect,
    dialog: &QuestionDialog,
    palette: &Palette,
    mode: ColorMode,
    focused: bool,
    user_scroll: u16,
    hardware: bool,
    hover: Option<QuestionHit>,
) -> QuestionDraw {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(" AskUserQuestion ", fg(palette.accent, mode)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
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

#[cfg(test)]
mod notice_render_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod render_input_tests;

#[cfg(test)]
mod render_overlay_tests;
