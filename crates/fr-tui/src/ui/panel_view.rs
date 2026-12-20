use super::{
    borrow_line, display_width, fg, format_bytes, format_job_duration, format_relative_ms,
    highlight_search_line, language_for_path, md_colors, place_focused_cursor,
    preview_overlay_rect, render_scrollbar, scroll_status, secret_overlay_rect, truncate_to_width,
};
use crate::env::ColorMode;
use crate::input_layout;
use crate::model::InfoPanel;
use crate::model::JobOutputPreview;
use crate::model::Model;
use crate::model::SecretPrompt;
use crate::model::WorkflowRun;
use crate::render::markdown::code_line_spans;
use crate::terminal_view::TerminalView;
use crate::theme::Palette;
use ratatui::Frame;
use ratatui::layout::Position;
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
use std::fmt::Write as _;

/// Facts returned by one preview draw for the search state.
pub(super) struct PreviewDrawInfo {
    /// Visual row of each rendered query occurrence.
    pub(super) match_rows: Vec<usize>,
    /// Body height of the card in rows.
    pub(super) viewport_rows: u16,
    /// Effective top scroll row of the preview at this frame.
    pub(super) effective_scroll: u16,
    /// Maximum top scroll row of the preview at this frame.
    pub(super) max_scroll: u16,
}

/// Refreshes the cached preview search rows after a preview frame.
pub(super) fn sync_preview_search(model: &mut Model, info: Option<PreviewDrawInfo>) {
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
pub(super) fn apply_preview_search(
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
pub(super) fn preview_footer_text(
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
pub(super) fn draw_preview_card(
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

/// Builds the file preview's wrapped, numbered, highlighted rows.
pub(super) fn file_preview_lines(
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
pub(super) fn draw_job_output(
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
pub(super) fn draw_file_preview(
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
pub(super) fn draw_workflow_overlay(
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
pub(super) fn workflow_status_marker(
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
pub(super) fn workflow_phase_segment(run: &WorkflowRun) -> String {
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
pub(super) fn draw_workflow_detail(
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
pub(super) fn draw_info_panel(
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
pub(super) fn draw_secret_prompt(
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
pub(super) fn terminal_cell_style(style: crate::terminal_view::TerminalStyle) -> Style {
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

pub(super) fn terminal_short_id(id: &str) -> String {
    let raw = id.rsplit('-').next().unwrap_or(id);
    let skip = raw.chars().count().saturating_sub(6);
    let tail: String = raw.chars().skip(skip).collect();
    if id.starts_with("term-") && id.len() > tail.len() {
        format!("term-{tail}")
    } else {
        tail
    }
}

pub(super) fn terminal_line_spans(
    line: &[(char, crate::terminal_view::TerminalStyle)],
) -> Line<'static> {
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

pub(super) fn draw_inline_text(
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

pub(super) fn truncate_line_spans(
    spans: Vec<Span<'static>>,
    max_width: usize,
) -> Vec<Span<'static>> {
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

pub(super) fn draw_inline_spans(
    frame: &mut Frame,
    x: u16,
    y: u16,
    max_width: u16,
    spans: &[Span<'_>],
) -> u16 {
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
pub(super) fn draw_terminal(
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
