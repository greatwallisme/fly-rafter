// Rust guideline compliant 2026-12-23
//! Pure frame builders for the Workflow Studio surface.

use fr_wire::services::tui_view::{FrameLine, FrameSpan, Tone};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::model::{
    WorkflowAgentRun, WorkflowConfirm, WorkflowFilter, WorkflowPhaseRun, WorkflowRun,
    WorkflowSaveDialog, WorkflowStudioView, filtered_agents,
};
use crate::state::{MAX_PREVIEW_LINES, StudioMode, StudioState};

fn text_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn truncate(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let limit = width.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0_usize;
    for ch in text.chars() {
        let cells = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cells > limit {
            break;
        }
        out.push(ch);
        used += cells;
    }
    out.push('…');
    out
}

fn span(text: impl Into<String>, fg: Option<Tone>, bg: Option<Tone>, bold: bool) -> FrameSpan {
    FrameSpan {
        text: text.into(),
        fg,
        bg,
        bold,
        underline: false,
        dim: false,
    }
}

fn whole(text: impl Into<String>, tone: Tone, bold: bool) -> FrameLine {
    FrameLine {
        spans: vec![span(text, Some(tone), None, bold)],
    }
}

const fn line(spans: Vec<FrameSpan>) -> FrameLine {
    FrameLine { spans }
}

fn fmt_duration(ms: i64) -> String {
    let seconds = u64::try_from(ms.max(0)).unwrap_or(u64::MAX) / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h{}m", seconds / 3_600, (seconds % 3_600) / 60)
    }
}

fn fmt_tokens(tokens: u64) -> String {
    if tokens >= 1_000 {
        format!("{}.{}k", tokens / 1_000, (tokens % 1_000) / 100)
    } else {
        tokens.to_string()
    }
}

fn agent_status(agent: &WorkflowAgentRun, run: &WorkflowRun) -> (&'static str, Tone) {
    if agent.stopped {
        return ("■", Tone::Warn);
    }
    match agent.outcome.as_deref() {
        Some("completed") => ("✓", Tone::Ok),
        Some("cancelled") => ("■", Tone::Warn),
        Some(_) => ("✕", Tone::Error),
        None if run.status == "running" => ("●", Tone::Accent),
        None => ("○", Tone::Dim),
    }
}

fn phase_state<'a>(
    run: &WorkflowRun,
    phase: &'a WorkflowPhaseRun,
) -> (&'static str, Tone, &'a str) {
    if phase.entered_ms.is_some() && phase.left_ms.is_none() && run.status == "running" {
        if run.paused {
            ("⏸", Tone::Warn, "paused")
        } else {
            ("●", Tone::Accent, "active")
        }
    } else if phase.left_ms.is_some() {
        ("✓", Tone::Ok, "done")
    } else if phase.entered_ms.is_none() && run.status != "running" && phase.declared {
        ("⊘", Tone::Dim, "skipped")
    } else {
        ("○", Tone::Dim, "pending")
    }
}

fn progress_bar(duration: i64, max: i64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let duration = u128::try_from(duration.max(0)).unwrap_or(0);
    let max = u128::try_from(max.max(1)).unwrap_or(1);
    let width_bound = u128::try_from(width).unwrap_or(1);
    let scaled = (duration * width_bound / max).clamp(1, width_bound);
    let used = usize::try_from(scaled).unwrap_or(1).min(width);
    format!("{}{}", "█".repeat(used), "░".repeat(width - used))
}

/// Builds one complete frame for the requested viewport.
#[must_use]
pub fn build_frame(
    state: &mut StudioState,
    width: u16,
    height: u16,
    now_ms: i64,
) -> Vec<FrameLine> {
    let width = usize::from(width);
    let height = usize::from(height);
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut lines = match state.mode.as_ref() {
        Some(StudioMode::RunList) => run_list_lines(state, width, height, now_ms),
        Some(StudioMode::Run { .. }) => run_frame_lines(state, width, height, now_ms),
        None => Vec::new(),
    };
    if let Some(dialog) = state.save_dialog.as_ref() {
        overlay_save_dialog(&mut lines, width, height, dialog);
    }
    lines.truncate(height);
    while lines.len() < height {
        lines.push(FrameLine::default());
    }
    lines
}

fn run_list_lines(
    state: &mut StudioState,
    width: usize,
    height: usize,
    now_ms: i64,
) -> Vec<FrameLine> {
    let mut lines = vec![whole(
        truncate(" Workflow Studio · runs", width),
        Tone::Accent,
        true,
    )];
    let sorted = state.data.workflow_sorted_indices();
    if sorted.is_empty() {
        state.list_selected = 0;
        lines.push(whole(
            " No workflow runs in this session.",
            Tone::Dim,
            false,
        ));
    } else {
        state.list_selected = state.list_selected.min(sorted.len().saturating_sub(1));
    }
    let list_rows = height.saturating_sub(2);
    let start = if list_rows == 0 {
        0
    } else {
        state.list_selected.saturating_sub(list_rows - 1)
    };
    for (position, &index) in sorted.iter().enumerate().skip(start).take(list_rows) {
        let run = &state.data.workflows[index];
        let selected = position == state.list_selected;
        let marker = if selected { "▸ " } else { "  " };
        let elapsed = if run.status == "running" {
            fmt_duration(now_ms.saturating_sub(run.started_ms))
        } else {
            fmt_duration(
                run.ended_ms
                    .unwrap_or(now_ms)
                    .saturating_sub(run.started_ms),
            )
        };
        let state_word = if run.paused { "paused" } else { &run.status };
        let phase = run.phase_title.as_deref().unwrap_or("-");
        let error = run
            .error
            .as_deref()
            .filter(|error| !error.trim().is_empty())
            .map(|error| format!(" · {error}"))
            .unwrap_or_default();
        let text = format!(
            "{marker}{} {state_word} {elapsed}  {}/{} agents · {} failed · phase {phase}{error}",
            truncate(&run.name, 24),
            run.agents_done,
            run.agents_started,
            run.agents_failed,
        );
        let style_fg = if selected { Tone::Accent } else { Tone::Footer };
        let bg = selected.then_some(Tone::UserBg);
        let padded = pad_to(text, width);
        lines.push(line(vec![span(
            truncate(&padded, width),
            Some(style_fg),
            bg,
            selected,
        )]));
    }
    while lines.len() + 1 < height {
        lines.push(FrameLine::default());
    }
    let footer = if let Some((notice, at)) = &state.notice
        && now_ms.saturating_sub(*at) < 3_000
    {
        format!(" {notice}")
    } else {
        " ↑↓ select  enter open  esc back".to_owned()
    };
    lines.push(whole(truncate(&footer, width), Tone::Dim, false));
    lines
}

#[expect(
    clippy::too_many_lines,
    reason = "one ordered header/body/inspector/footer frame flow"
)]
fn run_frame_lines(
    state: &mut StudioState,
    width: usize,
    height: usize,
    now_ms: i64,
) -> Vec<FrameLine> {
    if width < 48 || height < 12 {
        let Some(run) = state.current_run() else {
            return vec![
                whole(
                    truncate(" Workflow run is no longer available", width),
                    Tone::Footer,
                    false,
                ),
                whole(truncate(" esc back", width), Tone::Dim, false),
            ];
        };
        return compact_lines(state, run, width, height, now_ms);
    }
    let body_height = height.saturating_sub(4);
    let (mut lines, body_lines, inspector) = {
        let Some(run) = state.current_run() else {
            return vec![
                whole(
                    truncate(" Workflow run is no longer available", width),
                    Tone::Footer,
                    false,
                ),
                whole(truncate(" esc back", width), Tone::Dim, false),
            ];
        };
        let mut lines = Vec::with_capacity(height);
        lines.push(studio_header(state, run, width, now_ms));
        lines.push(phase_rail(state, run, width));
        lines.push(whole("─".repeat(width), Tone::Dim, false));
        let body_lines = match state.view {
            WorkflowStudioView::Board => board_lines(state, run, width, now_ms),
            WorkflowStudioView::Timeline => timeline_lines(state, run, width, now_ms),
            WorkflowStudioView::Graph => graph_lines(state, run, width, now_ms),
        };
        let inspector = state
            .inspector
            .then(|| inspector_lines(state, run, width, now_ms));
        (lines, body_lines, inspector)
    };
    if let Some(inspector) = inspector {
        if width >= 100 && body_height >= 4 {
            state.scroll = state
                .scroll
                .min(body_lines.len().saturating_sub(body_height));
            state.inspector_scroll = state
                .inspector_scroll
                .min(inspector.len().saturating_sub(body_height));
            let main_width = width.saturating_sub(34);
            let inspector_width = width - main_width;
            for row in 0..body_height {
                let main = body_lines.get(state.scroll + row).map_or_else(
                    || " ".repeat(main_width),
                    |line| render_line(line, main_width),
                );
                let side = inspector
                    .get(state.inspector_scroll + row)
                    .map(|line| render_line(line, inspector_width.saturating_sub(1)))
                    .unwrap_or_default();
                let combined = format!(
                    "{main}{} {}",
                    pad_to("", main_width.saturating_sub(text_width(&main))),
                    side
                );
                lines.push(whole(truncate(&combined, width), Tone::Footer, false));
            }
        } else {
            let inspector_height = (body_height / 2).clamp(4, 12).min(body_height);
            let main_height = body_height.saturating_sub(inspector_height);
            state.scroll = state
                .scroll
                .min(body_lines.len().saturating_sub(main_height));
            state.inspector_scroll = state
                .inspector_scroll
                .min(inspector.len().saturating_sub(inspector_height));
            let main_lines = body_lines
                .into_iter()
                .skip(state.scroll)
                .take(main_height)
                .collect::<Vec<_>>();
            lines.extend(pad_lines(main_lines, main_height, width));
            let side_lines = inspector
                .into_iter()
                .skip(state.inspector_scroll)
                .take(inspector_height)
                .collect::<Vec<_>>();
            lines.extend(pad_lines(side_lines, inspector_height, width));
        }
    } else {
        state.scroll = state
            .scroll
            .min(body_lines.len().saturating_sub(body_height));
        lines.extend(pad_lines(
            body_lines
                .into_iter()
                .skip(state.scroll)
                .take(body_height)
                .collect(),
            body_height,
            width,
        ));
    }
    lines.push(studio_footer(state, width, now_ms));
    lines
}

fn pad_lines(lines: Vec<FrameLine>, count: usize, width: usize) -> Vec<FrameLine> {
    let mut out = Vec::with_capacity(count);
    for line in lines.into_iter().take(count) {
        out.push(whole(render_line(&line, width), Tone::Footer, false));
    }
    while out.len() < count {
        out.push(FrameLine::default());
    }
    out
}

fn pad_to(text: impl Into<String>, width: usize) -> String {
    let text = text.into();
    let used = text_width(&text);
    format!("{text}{}", " ".repeat(width.saturating_sub(used)))
}

fn render_line(line: &FrameLine, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0_usize;
    for span in &line.spans {
        if used >= width {
            break;
        }
        let remaining = width - used;
        let text = if text_width(&span.text) <= remaining {
            span.text.clone()
        } else {
            let limit = remaining.saturating_sub(1);
            let mut out = String::new();
            let mut used = 0_usize;
            for ch in span.text.chars() {
                let cells = UnicodeWidthChar::width(ch).unwrap_or(0);
                if used + cells > limit {
                    break;
                }
                out.push(ch);
                used += cells;
            }
            out.push('…');
            out
        };
        used += text_width(&text);
        out.push_str(&text);
    }
    out
}

fn studio_header(_state: &StudioState, run: &WorkflowRun, width: usize, now_ms: i64) -> FrameLine {
    let elapsed = if run.status == "running" {
        fmt_duration(now_ms.saturating_sub(run.started_ms))
    } else {
        fmt_duration(
            run.ended_ms
                .unwrap_or(now_ms)
                .saturating_sub(run.started_ms),
        )
    };
    let marker = if run.paused {
        "⏸ paused"
    } else {
        match run.status.as_str() {
            "running" => "● running",
            "completed" => "✓ completed",
            "cancelled" => "■ cancelled",
            _ => "✕ failed",
        }
    };
    let phase = run
        .phase_title
        .as_deref()
        .map_or_else(String::new, |title| format!(" · phase {title}"));
    let error = run
        .error
        .as_deref()
        .filter(|error| !error.trim().is_empty())
        .map_or_else(String::new, |error| format!(" · error: {error}"));
    let left = format!(
        " Workflow Studio · {}  {marker}  {elapsed}{phase}{error}",
        run.name
    );
    let right = format!(
        "{}/{} agents · {} failed ",
        run.agents_done, run.agents_started, run.agents_failed
    );
    let left_width = text_width(&left);
    let right_width = text_width(&right);
    if left_width + right_width >= width {
        return whole(truncate(&left, width), Tone::Accent, true);
    }
    let gap = " ".repeat(width - left_width - right_width);
    line(vec![
        span(&left, Some(Tone::Accent), None, true),
        span(gap, None, None, false),
        span(right, Some(Tone::Footer), None, false),
    ])
}

fn phase_rail(state: &StudioState, run: &WorkflowRun, width: usize) -> FrameLine {
    let mut joined = String::new();
    for (index, phase) in run.phases.iter().enumerate() {
        if index > 0 {
            joined.push_str("───");
        }
        let (glyph, _, _) = phase_state(run, phase);
        joined.push(' ');
        joined.push_str(glyph);
        joined.push(' ');
        joined.push_str(&phase.title);
        joined.push(' ');
    }
    if joined.is_empty() {
        " no phases declared ".clone_into(&mut joined);
    }
    let _ = state.selected_phase;
    whole(truncate(&joined, width), Tone::Footer, false)
}

fn agent_row(
    state: &StudioState,
    run: &WorkflowRun,
    agent: &WorkflowAgentRun,
    selected: bool,
    max_duration: i64,
    width: usize,
    now_ms: i64,
) -> FrameLine {
    let (glyph, tone) = agent_status(agent, run);
    let progress = state.progress.get(&agent.child_id);
    let duration = agent.duration_ms(now_ms);
    let attempt = agent.attempt();
    let attempt_badge = if attempt > 1 {
        format!("↻{attempt} ")
    } else {
        String::new()
    };
    let marker = if selected { "▸ " } else { "  " };
    let head = format!(
        "#{:02} {attempt_badge}{}",
        agent.seq,
        truncate(&agent.label, 20)
    );
    let tokens = progress.map_or(0, |p| p.input_tokens.saturating_add(p.output_tokens));
    let turns = progress.map_or(0, |p| p.turns);
    let activity = progress.map_or_else(String::new, |p| truncate(&p.activity, 18));
    let bar = progress_bar(duration, max_duration.max(1), 10);
    let tail = if agent.outcome.is_none() && run.status == "running" {
        if activity.is_empty() {
            format!(" {duration} {bar} {}", fmt_tokens(tokens))
        } else {
            format!(" {duration} {bar} ⠹ {activity}")
        }
    } else if tokens > 0 || turns > 0 {
        format!(
            " {duration} {bar} {} tok · {turns} turns",
            fmt_tokens(tokens)
        )
    } else {
        format!(" {duration} {bar}")
    };
    let text = truncate(&format!("{marker}{glyph} {head} {tail}"), width);
    let used = text_width(&text);
    let padded = pad_to(text, used.max(width));
    let fg = if selected { Tone::Accent } else { tone };
    let bg = selected.then_some(Tone::UserBg);
    line(vec![span(
        truncate(&padded, width),
        Some(if selected { fg } else { Tone::Footer }),
        bg,
        selected,
    )])
}

fn board_lines(
    state: &StudioState,
    run: &WorkflowRun,
    width: usize,
    now_ms: i64,
) -> Vec<FrameLine> {
    let visible_agents = filtered_agents(run, state.filter);
    let max_duration = visible_agents
        .iter()
        .map(|agent| agent.duration_ms(now_ms))
        .max()
        .unwrap_or(1);
    let mut lines = Vec::new();
    for phase in &run.phases {
        let agents: Vec<&WorkflowAgentRun> = visible_agents
            .iter()
            .copied()
            .filter(|agent| agent.phase.as_deref() == Some(phase.title.as_str()))
            .collect();
        if state.filter != WorkflowFilter::All && agents.is_empty() {
            continue;
        }
        let (glyph, tone, state_word) = phase_state(run, phase);
        let duration = phase.entered_ms.map_or(0, |entered| {
            phase.left_ms.unwrap_or(now_ms).saturating_sub(entered)
        });
        let tokens: u64 = agents
            .iter()
            .filter_map(|agent| state.progress.get(&agent.child_id))
            .map(|p| p.input_tokens.saturating_add(p.output_tokens))
            .sum();
        let header = format!(
            "▌ {}  {glyph} {state_word}  {} agents · {} · {} tok",
            phase.title,
            agents.len(),
            fmt_duration(duration),
            fmt_tokens(tokens)
        );
        lines.push(whole(truncate(&header, width), tone, true));
        for agent in agents {
            lines.push(agent_row(
                state,
                run,
                agent,
                state.selected == Some(agent.seq),
                max_duration,
                width,
                now_ms,
            ));
        }
    }
    let unmatched: Vec<&WorkflowAgentRun> = visible_agents
        .iter()
        .copied()
        .filter(|agent| {
            agent
                .phase
                .as_deref()
                .is_none_or(|phase| !run.phases.iter().any(|p| p.title == phase))
        })
        .collect();
    if !unmatched.is_empty() {
        lines.push(whole("▌ Agents", Tone::Accent, true));
        for agent in unmatched {
            lines.push(agent_row(
                state,
                run,
                agent,
                state.selected == Some(agent.seq),
                max_duration,
                width,
                now_ms,
            ));
        }
    }
    if lines.is_empty() {
        lines.push(whole(" No agents yet.", Tone::Dim, false));
    }
    lines
}

fn timeline_lines(
    state: &StudioState,
    run: &WorkflowRun,
    width: usize,
    now_ms: i64,
) -> Vec<FrameLine> {
    let end = run.ended_ms.unwrap_or(now_ms).max(run.started_ms);
    let total_span = (end - run.started_ms).max(1);
    let label_width = 18_usize;
    let meta_width = 12_usize;
    let bar_width = width.saturating_sub(label_width + meta_width + 6).max(4);
    let mut lines = vec![
        whole(
            truncate(
                &format!(" Timeline · {} elapsed", fmt_duration(total_span)),
                width,
            ),
            Tone::Footer,
            false,
        ),
        whole(
            truncate(&format_time_axis(total_span, bar_width), width),
            Tone::Dim,
            false,
        ),
    ];
    let visible_agents = filtered_agents(run, state.filter);
    if visible_agents.is_empty() {
        lines.push(whole(" No agents match the filter.", Tone::Dim, false));
        return lines;
    }
    for phase in &run.phases {
        let phase_agents: Vec<&WorkflowAgentRun> = visible_agents
            .iter()
            .copied()
            .filter(|agent| agent.phase.as_deref() == Some(phase.title.as_str()))
            .collect();
        if phase_agents.is_empty() {
            continue;
        }
        let (glyph, tone, state_word) = phase_state(run, phase);
        lines.push(whole(
            truncate(&format!("{glyph} {}  {state_word}", phase.title), width),
            tone,
            true,
        ));
        for agent in phase_agents {
            let (glyph, tone) = agent_status(agent, run);
            let start = agent.started_ms.saturating_sub(run.started_ms).max(0);
            let end_ms = agent.ended_ms.unwrap_or(now_ms).max(agent.started_ms);
            let finish = end_ms.saturating_sub(run.started_ms).max(start);
            let start_col =
                column_for(start, total_span, bar_width).min(bar_width.saturating_sub(1));
            let end_col = ceil_column_for(finish, total_span, bar_width)
                .max(start_col + 1)
                .min(bar_width);
            let mut bar = vec![' '; bar_width];
            for cell in bar.iter_mut().take(end_col).skip(start_col) {
                *cell = if agent.outcome.is_none() {
                    '░'
                } else {
                    '█'
                };
            }
            let bar: String = bar.into_iter().collect();
            let marker = if state.selected == Some(agent.seq) {
                "▸ "
            } else {
                "  "
            };
            let label = format!(
                "{marker}#{:02} {}",
                agent.seq,
                truncate(&agent.label, label_width.saturating_sub(6))
            );
            let padded_label = pad_to(label, label_width);
            let tail = format!("{glyph} {}", fmt_duration(agent.duration_ms(now_ms)));
            let selected = state.selected == Some(agent.seq);
            let fg = if selected { Tone::Accent } else { Tone::Footer };
            let bg = selected.then_some(Tone::UserBg);
            lines.push(line(vec![
                span(padded_label, Some(fg), bg, selected),
                span(bar, Some(tone), bg, false),
                span(format!(" {tail}"), Some(fg), bg, selected),
            ]));
        }
    }
    let bins = bar_width.max(8);
    let (spark, peak) = concurrency_sparkline(run, bins, run.started_ms, total_span);
    lines.push(line(vec![
        span(
            format!("{:<label_width$}", " concurrency"),
            Some(Tone::Dim),
            None,
            false,
        ),
        span(spark, Some(Tone::Accent), None, false),
        span(format!(" peak {peak}"), Some(Tone::Footer), None, false),
    ]));
    lines
}

fn column_for(elapsed_ms: i64, span_ms: i64, width: usize) -> usize {
    let elapsed = u128::try_from(elapsed_ms.max(0)).unwrap_or(0);
    let span = u128::try_from(span_ms.max(1)).unwrap_or(1);
    let width_bound = u128::try_from(width).unwrap_or(1);
    usize::try_from(elapsed * width_bound / span)
        .unwrap_or(0)
        .min(width)
}

fn ceil_column_for(elapsed_ms: i64, span_ms: i64, width: usize) -> usize {
    let elapsed = u128::try_from(elapsed_ms.max(0)).unwrap_or(0);
    let span = u128::try_from(span_ms.max(1)).unwrap_or(1);
    let width_bound = u128::try_from(width).unwrap_or(1);
    let scaled = (elapsed * width_bound).div_ceil(span);
    usize::try_from(scaled).unwrap_or(0).min(width)
}

fn format_time_axis(span: i64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut axis = vec![' '; width];
    let ticks = 4_usize;
    for tick in 0..=ticks {
        let col = (tick * width / ticks).min(width.saturating_sub(1));
        if col == 0 {
            axis[0] = '0';
            continue;
        }
        let label = fmt_duration(
            span * i64::try_from(tick).unwrap_or(0) / i64::try_from(ticks).unwrap_or(1),
        );
        if col + label.len() <= width {
            for (offset, ch) in label.chars().enumerate() {
                if col + offset < width {
                    axis[col + offset] = ch;
                }
            }
        }
    }
    axis.into_iter().collect()
}

fn concurrency_sparkline(
    run: &WorkflowRun,
    bins: usize,
    start_ms: i64,
    span: i64,
) -> (String, usize) {
    let bins = bins.max(1);
    let mut counts = vec![0_u16; bins];
    for agent in &run.agents {
        let a_start = agent.started_ms.saturating_sub(start_ms).max(0);
        let a_end = agent
            .ended_ms
            .unwrap_or(start_ms + span)
            .saturating_sub(start_ms)
            .max(a_start);
        for (bin, count) in counts.iter_mut().enumerate() {
            let bin_start =
                span * i64::try_from(bin).unwrap_or(0) / i64::try_from(bins).unwrap_or(1);
            let bin_end =
                span * i64::try_from(bin + 1).unwrap_or(1) / i64::try_from(bins).unwrap_or(1);
            if a_start < bin_end && a_end > bin_start {
                *count = count.saturating_add(1);
            }
        }
    }
    let peak = counts.iter().copied().max().unwrap_or(0);
    let levels = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max = peak.max(1);
    let spark: String = counts
        .iter()
        .map(|count| {
            if peak == 0 {
                '▁'
            } else {
                let index = usize::from(*count) * (levels.len() - 1) / usize::from(max);
                levels[index.min(levels.len() - 1)]
            }
        })
        .collect();
    (spark, usize::from(peak))
}

fn graph_lines(
    state: &StudioState,
    run: &WorkflowRun,
    width: usize,
    now_ms: i64,
) -> Vec<FrameLine> {
    if width < 60 || run.phases.is_empty() {
        return board_lines(state, run, width, now_ms);
    }
    let columns = run.phases.len();
    let gap = columns.saturating_sub(1).saturating_mul(4);
    let column_width = ((width.saturating_sub(gap)) / columns).clamp(14, 26);
    if columns.saturating_mul(column_width).saturating_add(gap) > width {
        return board_lines(state, run, width, now_ms);
    }
    let visible_agents = filtered_agents(run, state.filter);
    let mut column_lines: Vec<Vec<String>> = Vec::new();
    for phase in &run.phases {
        let (glyph, _, state_word) = phase_state(run, phase);
        let agents: Vec<&WorkflowAgentRun> = visible_agents
            .iter()
            .copied()
            .filter(|agent| agent.phase.as_deref() == Some(phase.title.as_str()))
            .collect();
        let inner = column_width.saturating_sub(2);
        let title = truncate(&format!(" {glyph} {} {state_word} ", phase.title), inner);
        let mut lines = vec![format!("┌{}┐", "─".repeat(inner))];
        lines.push(format!("│{}│", pad_to(title, inner)));
        for agent in agents.iter().take(8) {
            let (glyph, _) = agent_status(agent, run);
            let marker = if state.selected == Some(agent.seq) {
                "▸"
            } else {
                " "
            };
            let label = truncate(
                &format!("{marker}{glyph} #{} {}", agent.seq, agent.label),
                inner,
            );
            lines.push(format!("│{}│", pad_to(label, inner)));
        }
        if agents.len() > 8 {
            let more = truncate(&format!("  +{} more", agents.len() - 8), inner);
            lines.push(format!("│{}│", pad_to(more, inner)));
        }
        lines.push(format!("└{}┘", "─".repeat(inner)));
        column_lines.push(lines);
    }
    let height = column_lines.iter().map(Vec::len).max().unwrap_or(0);
    let mut lines = Vec::new();
    for row in 0..height {
        let cells: Vec<String> = column_lines
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let cell = column
                    .get(row)
                    .cloned()
                    .unwrap_or_else(|| " ".repeat(column_width));
                if index + 1 < columns {
                    format!("{cell} ──▶ ")
                } else {
                    cell
                }
            })
            .collect();
        lines.push(whole(truncate(&cells.concat(), width), Tone::Footer, false));
    }
    lines.push(whole(
        truncate(" phase flow (observed order / barriers)", width),
        Tone::Dim,
        false,
    ));
    lines
}

#[expect(
    clippy::too_many_lines,
    reason = "the Inspector card is one ordered prompt/live/attempts/log layout"
)]
fn inspector_lines(
    state: &StudioState,
    run: &WorkflowRun,
    width: usize,
    now_ms: i64,
) -> Vec<FrameLine> {
    let Some(seq) = state.selected else {
        return vec![whole(" Select an agent to inspect.", Tone::Dim, false)];
    };
    let Some(agent) = run.agents.iter().find(|agent| agent.seq == seq) else {
        return vec![whole(" Select an agent to inspect.", Tone::Dim, false)];
    };
    let (glyph, _) = agent_status(agent, run);
    let mut lines = Vec::new();
    lines.push(whole(
        truncate(
            &format!(
                "{glyph} #{} · {} · {} · {}",
                agent.seq,
                agent.label,
                agent.outcome.as_deref().unwrap_or(if agent.stopped {
                    "stopped"
                } else {
                    "running"
                }),
                fmt_duration(agent.duration_ms(now_ms))
            ),
            width.saturating_sub(1),
        ),
        Tone::Accent,
        true,
    ));
    lines.push(whole(
        truncate(
            &format!(
                "phase {} · child {}",
                agent.phase.as_deref().unwrap_or("—"),
                if agent.child_id.is_empty() {
                    "—"
                } else {
                    &agent.child_id
                }
            ),
            width.saturating_sub(1),
        ),
        Tone::Footer,
        false,
    ));
    if let Some(prompt) = agent.prompt.as_deref() {
        lines.push(whole("prompt", Tone::Accent, true));
        lines.push(whole(
            truncate(&format!("  {prompt}"), width.saturating_sub(1)),
            Tone::Footer,
            false,
        ));
    }
    if let Some(progress) = state.progress.get(&agent.child_id) {
        lines.push(whole(
            truncate(
                &format!(
                    "live · {} tok · {} turns · {}",
                    fmt_tokens(progress.input_tokens.saturating_add(progress.output_tokens)),
                    progress.turns,
                    progress.activity
                ),
                width.saturating_sub(1),
            ),
            Tone::Footer,
            false,
        ));
    }
    if let Some(preview) = state.previews.get(&agent.child_id) {
        if let Some(error) = &preview.error {
            lines.push(whole(
                truncate(
                    &format!("  preview unavailable: {error}"),
                    width.saturating_sub(1),
                ),
                Tone::Error,
                false,
            ));
        }
        for item in preview.lines.iter().take(MAX_PREVIEW_LINES) {
            lines.push(whole(
                truncate(&format!("  {item}"), width.saturating_sub(1)),
                Tone::Dim,
                false,
            ));
        }
    }
    lines.push(whole(
        format!("attempts ({})", agent.attempt()),
        Tone::Accent,
        true,
    ));
    for (index, attempt) in agent.attempts.iter().enumerate() {
        lines.push(whole(
            truncate(
                &format!(
                    "  #{} {} · {} · {}",
                    index + 1,
                    attempt.outcome.as_deref().unwrap_or("running"),
                    fmt_duration(
                        attempt
                            .ended_ms
                            .unwrap_or(now_ms)
                            .saturating_sub(attempt.started_ms)
                    ),
                    attempt.reason.as_deref().unwrap_or("")
                ),
                width.saturating_sub(1),
            ),
            Tone::Footer,
            false,
        ));
    }
    let matching: Vec<&String> = run
        .log
        .iter()
        .filter(|line| line.contains(&format!("#{}", agent.seq)) || line.contains(&agent.label))
        .collect();
    if !matching.is_empty() {
        lines.push(whole("log", Tone::Accent, true));
        for line in matching.iter().rev().take(8).rev() {
            lines.push(whole(
                truncate(&format!("  {line}"), width.saturating_sub(1)),
                Tone::Dim,
                false,
            ));
        }
    }
    lines
}

fn studio_footer(state: &StudioState, width: usize, now_ms: i64) -> FrameLine {
    if let Some(confirm) = state.confirm {
        let message = match confirm {
            WorkflowConfirm::StopRun => {
                " Stop the whole workflow run? x / y / enter confirm · esc cancel"
            }
            WorkflowConfirm::StopAgent(_) => " Stop agent? x / y / enter confirm · esc cancel",
            WorkflowConfirm::RestartAgent(_) => {
                " Restart this agent with a fresh child? r / y / enter confirm · esc cancel"
            }
        };
        return whole(truncate(message, width), Tone::Warn, true);
    }
    if state.save_dialog.is_some() {
        return whole(
            truncate(" s / enter save · u switch library · esc cancel", width),
            Tone::Accent,
            false,
        );
    }
    if let Some((notice, at)) = &state.notice
        && now_ms.saturating_sub(*at) < 3_000
    {
        return whole(truncate(&format!(" {notice}"), width), Tone::Footer, false);
    }
    let paused = state.current_run().is_some_and(|run| run.paused);
    let hints = format!(
        " 1 board  2 timeline  3 graph  ↑↓ select  enter inspector  f filter {}  p {}  r restart  x stop  s save  esc back",
        state.filter.label(),
        if paused { "resume" } else { "pause" }
    );
    whole(truncate(&hints, width), Tone::Dim, false)
}

fn overlay_save_dialog(
    lines: &mut [FrameLine],
    width: usize,
    height: usize,
    dialog: &WorkflowSaveDialog,
) {
    let box_width = width.saturating_sub(4).clamp(30, 72).min(width);
    let box_height = 6_usize.min(height);
    if box_height < 3 || box_width < 10 {
        return;
    }
    let left = width.saturating_sub(box_width) / 2;
    let top = height.saturating_sub(box_height) / 2;
    let inner = box_width.saturating_sub(2);
    let content = [
        format!("command  {}", dialog.command),
        format!(
            "target   {}     [u] {}",
            truncate(&dialog.path, inner.saturating_sub(18)),
            dialog.scope
        ),
        if dialog.exists {
            if dialog.overwrite_armed {
                "exists   overwrite armed · s / enter confirm".to_owned()
            } else {
                "exists   s / enter arms overwrite".to_owned()
            }
        } else {
            "new file · s / enter save".to_owned()
        },
    ];
    let mut dialog_lines = vec![
        format!("┌{}┐", "─".repeat(box_width.saturating_sub(2))),
        format!("│{}│", pad_to(" Save workflow script ", inner)),
    ];
    for item in &content {
        dialog_lines.push(format!("│{}│", pad_to(truncate(item, inner), inner)));
    }
    dialog_lines.push(format!("└{}┘", "─".repeat(box_width.saturating_sub(2))));
    for (offset, row) in dialog_lines.into_iter().enumerate() {
        let index = top + offset;
        if index >= lines.len() {
            break;
        }
        let row_text = format!(
            "{}{}{}",
            " ".repeat(left),
            truncate(&row, box_width),
            " ".repeat(width.saturating_sub(left + box_width))
        );
        lines[index] = whole(
            truncate(&row_text, width),
            Tone::Accent,
            offset == 0 || offset + 1 == box_height,
        );
    }
}

fn compact_lines(
    state: &StudioState,
    run: &WorkflowRun,
    width: usize,
    height: usize,
    now_ms: i64,
) -> Vec<FrameLine> {
    let _ = now_ms;
    let error = run
        .error
        .as_deref()
        .filter(|error| !error.trim().is_empty())
        .map_or_else(String::new, |error| format!(" · {error}"));
    let mut lines = vec![whole(
        truncate(
            &format!(" Workflow · {} · {}{error}", run.name, run.status),
            width,
        ),
        Tone::Accent,
        false,
    )];
    for agent in filtered_agents(run, state.filter)
        .into_iter()
        .take(height.saturating_sub(2))
    {
        let (glyph, _) = agent_status(agent, run);
        let marker = if state.selected == Some(agent.seq) {
            "▸"
        } else {
            " "
        };
        lines.push(whole(
            truncate(
                &format!("{marker}{glyph} #{} {}", agent.seq, agent.label),
                width,
            ),
            Tone::Footer,
            false,
        ));
    }
    lines
}
