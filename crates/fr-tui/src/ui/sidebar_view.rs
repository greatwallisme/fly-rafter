use super::{
    display_width, draw_inline_text, fg, format_elapsed, format_relative_ms, format_token_count,
    permission_preset_label, split_boundary, truncate_line_spans, truncate_to_width,
};
use crate::env::ColorMode;
use crate::input_layout;
use crate::model::JobRow;
use crate::model::Model;
use crate::model::TodoRow;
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
use ratatui::widgets::Paragraph;
use std::fmt::Write as _;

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
    "/details · /plan show · /files · /tree · /clear or /new · /export · /exit",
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

/// Maximum visible content rows of the subagent message composer.
pub(super) const MAX_SUBAGENT_PROMPT_ROWS: u16 = 5;

/// The visual row count of the subagent prompt at one frame width.
pub(super) fn subagent_prompt_rows(text: &str, width: u16, caret: usize) -> u16 {
    let inner_width = width.saturating_sub(2).max(1);
    let rows = input_layout::layout(text, caret, inner_width).rows.len();
    u16::try_from(rows.max(1))
        .unwrap_or(u16::MAX)
        .clamp(1, MAX_SUBAGENT_PROMPT_ROWS)
}

/// The bottom-anchored subagent message composer's outer rectangle.
pub(super) fn subagent_prompt_rect(area: Rect, height: u16) -> Rect {
    let height = height.min(area.height);
    Rect {
        y: area.y + area.height.saturating_sub(height),
        height,
        ..area
    }
}

/// One compact child usage segment (`↑in ↓out R caches`); empty until
/// the child reports a usage-bearing assistant message.
pub(super) fn subagent_usage_text(progress: &crate::model::SubagentProgress) -> String {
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
pub(super) fn subagent_progress_suffix(
    progress: Option<&crate::model::SubagentProgress>,
) -> String {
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
pub(super) struct RunningSummaryRow {
    pub(super) name: String,
    pub(super) depth: usize,
    pub(super) activity: String,
    pub(super) elapsed: String,
}

pub(super) fn running_summary_rows(model: &Model, now_ms: i64) -> Vec<RunningSummaryRow> {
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

pub(super) fn subagent_tree_prefix(model: &Model, index: usize) -> String {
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

pub(super) fn subagent_status_style(status: &str, palette: &Palette, mode: ColorMode) -> Style {
    match status {
        "running" => fg(palette.ok, mode).add_modifier(Modifier::BOLD),
        "failed" => fg(palette.error, mode),
        "stopped" => fg(palette.warn, mode),
        _ => fg(palette.dim, mode),
    }
}

pub(super) fn subagent_status_marker(status: &str) -> &'static str {
    match status {
        "running" => "●",
        "failed" => "✕",
        "stopped" => "■",
        "done" => "✓",
        _ => "○",
    }
}

pub(super) fn subagent_status_label(model: &Model, id: &str, now_ms: i64) -> String {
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
pub(super) fn render_delegation_card(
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

/// Chooses the visible task rows for a panel of at most `max_rows`.
///
/// Unfinished work wins the window: `in_progress` rows first, then
/// `pending` rows in list order (so the first unfinished task is always
/// visible and the window scrolls forward as earlier rows complete),
/// then completed rows for context. The chosen indices are returned in
/// original list order.
pub(super) fn todo_panel_rows(todos: &[TodoRow], max_rows: usize) -> (Vec<usize>, usize) {
    let total = todos.len();
    if total <= max_rows {
        return ((0..total).collect(), 0);
    }
    let rank = |status: &str| match status {
        "in_progress" => 0_u8,
        "completed" => 2,
        _ => 1,
    };
    let mut ordered: Vec<usize> = (0..total).collect();
    ordered.sort_by_key(|&index| (rank(&todos[index].status), index));
    let mut chosen: Vec<usize> = ordered.into_iter().take(max_rows).collect();
    chosen.sort_unstable();
    let hidden = total.saturating_sub(chosen.len());
    (chosen, hidden)
}

/// One-line overflow summary for hidden tasks, grouped by status (the
/// Claude Code `TaskListV2` hidden-summary shape: hidden work stays
/// countable even when it cannot fit in the panel).
fn hidden_task_summary(todos: &[TodoRow], chosen: &[usize]) -> Option<String> {
    let is_hidden = |index: usize| !chosen.contains(&index);
    let mut in_progress = 0_usize;
    let mut pending = 0_usize;
    let mut completed = 0_usize;
    for (index, row) in todos.iter().enumerate() {
        if !is_hidden(index) {
            continue;
        }
        match row.status.as_str() {
            "in_progress" => in_progress += 1,
            "completed" => completed += 1,
            _ => pending += 1,
        }
    }
    let mut parts: Vec<String> = Vec::new();
    for (count, label) in [
        (in_progress, "in progress"),
        (pending, "pending"),
        (completed, "completed"),
    ] {
        if count > 0 {
            parts.push(format!("{count} {label}"));
        }
    }
    (!parts.is_empty()).then(|| format!("… +{}", parts.join(", ")))
}

/// Height of the expanded task panel (borders + visible rows + overflow).
pub(super) fn todo_panel_height(model: &Model, compact: bool) -> u16 {
    let max_rows = if compact { 2 } else { 5 };
    let (rows, hidden) = todo_panel_rows(&model.todos, max_rows);
    u16::try_from(rows.len() + usize::from(hidden > 0) + 2).unwrap_or(u16::MAX)
}

/// The one-line goal strip (P-05) above the tasks dock.
pub(super) fn render_goal_strip(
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
pub(super) fn render_task_strip(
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
pub(super) fn render_task_panel(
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
    let hidden_summary = (hidden > 0)
        .then(|| hidden_task_summary(&model.todos, &chosen))
        .flatten();
    let inner_width = usize::from(area.width.saturating_sub(2));
    let mut lines: Vec<Line<'static>> = Vec::new();
    for &index in &chosen {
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
    if let Some(summary) = hidden_summary {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&summary, inner_width),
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

/// Formats a byte count compactly (`1.2k`, `3.4M`, `512b`).
pub(super) fn format_bytes(bytes: u64) -> String {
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
pub(super) fn job_status_marker(
    status: &str,
    palette: &Palette,
    mode: ColorMode,
) -> (&'static str, Style) {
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
pub(super) fn format_job_duration(ms: u64) -> String {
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
pub(super) fn normalize_job_detail(detail: &str) -> String {
    detail
        .strip_prefix("exit code: ")
        .map_or_else(|| detail.to_owned(), |code| format!("exit {code}"))
}

/// Formats a job's elapsed duration from its live start.
pub(super) fn job_live_elapsed(row: &JobRow, now_ms: i64) -> String {
    row.started_at.map_or_else(String::new, |started| {
        let elapsed = u64::try_from(now_ms.saturating_sub(started).max(0)).unwrap_or(u64::MAX);
        format_job_duration(elapsed)
    })
}

/// Bounds for the jobs panel window: the selected row is always visible.
pub(super) fn job_panel_bounds(model: &Model, max_rows: usize) -> (usize, usize, usize) {
    let total = model.jobs.len();
    let start = model
        .job_selected
        .saturating_sub(max_rows.saturating_sub(1));
    let shown = total.saturating_sub(start).min(max_rows);
    let hidden = total.saturating_sub(shown);
    (start, shown, hidden)
}

/// Height of the expanded jobs panel (borders + rows + overflow + hint).
pub(super) fn job_panel_height(model: &Model, compact: bool) -> u16 {
    if model.jobs.is_empty() {
        return if compact { 4 } else { 5 };
    }
    let max_rows = if compact { 2 } else { 6 };
    let (_, shown, hidden) = job_panel_bounds(model, max_rows);
    u16::try_from(shown + usize::from(hidden > 0) + 3).unwrap_or(u16::MAX)
}

/// The compact live-jobs strip (`job_panel == false` with active jobs).
pub(super) fn render_jobs_strip(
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

/// The expanded `/jobs` panel (P-02): sorted rows, selection, hint, empty
/// state and stale marker.
#[expect(
    clippy::too_many_lines,
    reason = "the jobs row formatting, selection styling, overflow and empty state render in one ordered pass"
)]
pub(super) fn render_job_panel(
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
    let hint = "↑/↓ select · enter output · k kill · d remove · esc close";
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
