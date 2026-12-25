use super::{
    activity_text, apply_selection_highlight, approval_overlay_rect, bordered_inner, cell,
    completion_label_spans, display_width, draw_approval, draw_file_preview, draw_info_panel,
    draw_job_output, draw_picker, draw_plan_preview, draw_question, draw_rename_prompt,
    draw_search_panel, draw_secret_prompt, draw_settings, draw_subagent_preview,
    draw_subagent_prompt, draw_terminal, draw_tui_view, fg, help_lines, job_panel_height,
    picker_overlay_rect, place_focused_cursor, question_overlay_rect, queue_band_lines,
    queue_band_rows, render_delegation_card, render_goal_strip, render_job_panel,
    render_jobs_strip, render_subagent_panel, render_task_panel, render_task_strip,
    render_timeline, rule_with_hint, running_summary_rows, secret_overlay_rect,
    subagent_panel_height, subagent_prompt_rect, subagent_prompt_rows, sync_preview_search,
    todo_panel_height, truncate_to_width,
};
use crate::env::ColorMode;
use crate::input_layout;
use crate::model::Block as TimelineBlock;
use crate::model::CellRect;
use crate::model::FrameGeometry;
use crate::model::Model;
use crate::theme::Palette;
use crate::theme::thinking_border_color;
use ratatui::Frame;
use ratatui::layout::Constraint;
use ratatui::layout::Layout;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;
use ratatui::widgets::Clear;
use ratatui::widgets::Paragraph;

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

/// Captures the final frame's cell symbols so a selection can be copied from
/// the exact on-screen text without re-implementing ratatui word wrapping.
///
/// The row buffers persist across frames: a 140x40 terminal has 5600 cells at
/// 10fps, and rebuilding them allocated ~56k strings per second (about 15% of
/// every allocation in the 2026-12-25 multi-subagent allocation profile).
pub(super) fn capture_frame_rows(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    let buffer = frame.buffer_mut();
    let height = usize::from(area.height);
    let width = usize::from(area.width);
    model.frame_rows.truncate(height);
    while model.frame_rows.len() < height {
        model.frame_rows.push(Vec::with_capacity(width));
    }
    for (row_index, y) in (area.y..area.y + area.height).enumerate() {
        let row = &mut model.frame_rows[row_index];
        if row.len() < width {
            row.resize_with(width, String::new);
        }
        row.truncate(width);
        for (column, x) in (area.x..area.x + area.width).enumerate() {
            let symbol = buffer[(x, y)].symbol();
            let cell = &mut row[column];
            if cell.as_str() != symbol {
                cell.clear();
                cell.push_str(symbol);
            }
        }
    }
}

/// Draws one frame and refreshes the model's per-frame measured extent.
#[expect(
    clippy::too_many_lines,
    reason = "the band-stack draw is one ordered frame"
)]
pub fn draw(frame: &mut Frame, model: &mut Model, palette: &Palette, mode: ColorMode, now_ms: i64) {
    let display_palette = palette.for_mode(mode);
    let palette = &display_palette;
    let area = frame.area();
    frame.buffer_mut().reset();
    if model.approval.is_none()
        && model.question.is_none()
        && model.secret_prompt.is_none()
        && crate::tui_view::is_active(&model.tui_view)
    {
        draw_tui_view(frame, model, palette, mode);
        capture_frame_rows(frame, model);
        return;
    }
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
    let composer = input_layout::layout_composer(
        &model.input,
        model.caret,
        input_width,
        model.ide_pill.as_deref(),
    );
    let input_layout = &composer.layout;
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
    let question_rect = model.question.as_ref().map_or_else(
        || Rect::new(area.x, area.y, 0, 0),
        |_| question_overlay_rect(area),
    );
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
        question: cell(question_rect),
        question_inner: cell(bordered_inner(question_rect)),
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
        let lines: Vec<Line> =
            if model.input.is_empty() && composer.prefix_len == 0 && focus == InputFocus::Main {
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
                        Line::from(crate::ui::composer_view::composer_row_spans(
                            &composer,
                            *row,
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
        if let Some(info) = &info
            && let Some(panel) = model.info_panel.as_mut()
        {
            panel.scroll = info.effective_scroll;
        }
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
            question_rect,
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
            model.subagent_interrupt_confirm.as_deref() == Some(preview.id.as_str()),
        );
        if let Some(info) = &info
            && let Some(preview) = model.subagent_preview.as_mut()
        {
            preview.scroll = info.effective_scroll;
        }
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
    if !lower_overlay_blocked && let Some(preview) = &model.job_output {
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
            preview.scroll = info.effective_scroll;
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
        if let Some(info) = &info
            && let Some(preview) = model.file_preview.as_mut()
        {
            preview.scroll = info.effective_scroll;
        }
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
        if let Some(info) = &info
            && let Some(preview) = model.plan_preview.as_mut()
        {
            preview.scroll = info.effective_scroll;
        }
        sync_preview_search(model, info);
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
    // Defense in depth: no control byte may reach the terminal through a
    // cell symbol (Paragraph/overlay text bypasses Buffer::set_stringn's
    // control filter). Keep the captured frame rows identical to the screen.
    {
        let buffer = frame.buffer_mut();
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                let Some(cell) = buffer.cell_mut((x, y)) else {
                    continue;
                };
                if cell.symbol().chars().any(char::is_control) {
                    let cleaned: String = cell
                        .symbol()
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .collect();
                    if cleaned.is_empty() {
                        cell.set_symbol(" ");
                    } else {
                        cell.set_symbol(&cleaned);
                    }
                }
            }
        }
    }
    capture_frame_rows(frame, model);
}

/// Which text input owns the keyboard focus this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputFocus {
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
pub(super) const fn input_focus(model: &Model) -> InputFocus {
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
    if model.picker.is_some() && model.subagent_preview.is_none() {
        return InputFocus::Picker;
    }
    if model.info_panel.is_some() || model.terminal.is_some() || model.file_preview.is_some() {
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

/// Maximum display width of the header's session identity.
pub(super) const HEADER_IDENTITY_WIDTH: usize = 40;

/// Maximum display width of the header's workspace segment.
pub(super) const HEADER_WORKSPACE_WIDTH: usize = 40;

/// Appends one two-space-separated header segment, clipped to the remaining
/// width.
pub(super) fn append_header_segment(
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
pub(super) fn header_identity(model: &Model) -> Option<String> {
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
pub(super) fn workspace_label(model: &Model) -> String {
    model.git_branch.as_ref().map_or_else(
        || project_label(&model.cwd),
        |branch| format!("{} ({branch})", project_label(&model.cwd)),
    )
}

/// The project leaf label (the workspace segment shows only the project's
/// folder name, the user's 2026-11-29 request; `2026-12-19`: the segment
/// moved from the footer to the header).
pub(super) fn project_label(cwd: &str) -> String {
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
pub(super) fn format_activity_duration(ms: u64) -> String {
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
pub(super) fn format_token_count(tokens: u64) -> String {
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
pub(super) fn pack_footer_segments(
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
pub(super) fn format_relative_ms(delta_ms: i64) -> String {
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
pub(super) fn permission_preset_label(preset: &str) -> String {
    match preset {
        "read-only" => "read only".to_owned(),
        "workspace-write" => "workspace write".to_owned(),
        "danger-full-access" => "full access".to_owned(),
        "custom" => "custom".to_owned(),
        other => lowercase_words(other),
    }
}

/// Lowercase display label for one durable sandbox mode.
pub(super) fn sandbox_mode_label(mode: &str) -> String {
    match mode {
        "read-only" => "read only".to_owned(),
        "workspace-write" => "workspace write".to_owned(),
        "danger-full-access" => "full access".to_owned(),
        other => lowercase_words(other),
    }
}

/// Kebab/snake identifier emitted as lowercase words for footer display.
pub(super) fn lowercase_words(raw: &str) -> String {
    let label = raw.replace(['-', '_'], " ").trim().to_ascii_lowercase();
    if label.is_empty() {
        "custom".to_owned()
    } else {
        label
    }
}

/// The sandbox mode a built-in permission preset bundles.
pub(super) fn preset_sandbox_mode(preset: &str) -> Option<&'static str> {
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
pub(super) fn permission_footer_state(
    preset: &str,
    sandbox: Option<&str>,
) -> (String, Option<String>) {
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
pub(super) fn footer_lines(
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
pub(super) fn format_rate_segment(rate: f64) -> String {
    if rate >= 10.0 {
        format!("{rate:.0} t/s")
    } else {
        format!("{rate:.1} t/s")
    }
}
