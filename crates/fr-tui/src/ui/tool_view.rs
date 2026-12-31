use super::{
    display_width, fg, format_elapsed, md_colors, subagent_progress_suffix, truncate_to_width,
    wrap_styled_line,
};
use crate::env::ColorMode;
use crate::model::Level;
use crate::model::Model;
use crate::model::ToolStatus;
use crate::render::diff::DiffLineKind;
use crate::render::diff::minimal_line_diff;
use crate::render::markdown::code_line_spans;
use crate::theme::Palette;
use crate::theme::tool_color;
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;

/// A human-readable one-line argument summary for the common tool shapes,
/// falling back to the first string value in the argument object.
pub(super) fn tool_argument_summary(card: &crate::model::ToolCard) -> Option<String> {
    if card.arguments.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    if card.name == "present"
        && let Some(summary) = present_argument_summary(&parsed)
    {
        return Some(summary);
    }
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

/// The `present` summary keeps at most this many basenames before reporting
/// the total count.
const PRESENT_SUMMARY_NAMES: usize = 3;

/// The tool-card summary column budget (matches `first_line`).
const PRESENT_SUMMARY_WIDTH: usize = 80;

/// The expanded `present` card lists at most this many files; the rest are
/// summarized by a `… +N more files` row.
const PRESENT_EXPANDED_FILES: usize = 100;

/// One file declared by a `present` tool call.
struct PresentedFile {
    /// The declared path (as given in the arguments).
    path: String,
    /// The optional description (trimmed; empty descriptions are omitted).
    description: Option<String>,
}

/// Extracts the declared files from a `present` argument object.
fn present_files(parsed: &serde_json::Value) -> Vec<PresentedFile> {
    parsed
        .get("files")
        .and_then(serde_json::Value::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(|file| {
                    let path = file.get("path").and_then(serde_json::Value::as_str)?;
                    if path.trim().is_empty() {
                        return None;
                    }
                    let description = file
                        .get("description")
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|description| !description.is_empty())
                        .map(|description| description.replace(['\n', '\r'], " "));
                    Some(PresentedFile {
                        path: path.to_owned(),
                        description,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The trailing path segment (both `/` and `\` separators), or the whole
/// path when it has no separator.
fn file_basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The `present` card summary: basenames for short lists, a count for long
/// lists, always capped to the 80-column summary budget.
fn present_argument_summary(parsed: &serde_json::Value) -> Option<String> {
    let files = present_files(parsed);
    if files.is_empty() {
        return None;
    }
    let text = if files.len() <= PRESENT_SUMMARY_NAMES {
        files
            .iter()
            .map(|file| file_basename(&file.path))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        format!("{} files", files.len())
    };
    let summary = truncate_to_width(&text, PRESENT_SUMMARY_WIDTH);
    (!summary.is_empty()).then_some(summary)
}

/// The `present` renderer: collapsed shows a single-file preview or the file
/// count with an expand hint; expanded lists each path with its description.
pub(super) fn present_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let parsed: serde_json::Value = serde_json::from_str(&card.arguments).ok()?;
    let files = present_files(&parsed);
    if files.is_empty() {
        return None;
    }
    if !expanded {
        let text = if files.len() == 1 {
            let file = &files[0];
            let hint = if file.description.is_some() {
                " · ctrl+o expand"
            } else {
                ""
            };
            format!("  {}{hint}", file.path)
        } else {
            format!("  … {} files · ctrl+o expand", files.len())
        };
        return Some(vec![Line::from(Span::styled(text, fg(palette.dim, mode)))]);
    }
    let mut lines = Vec::new();
    for file in files.iter().take(PRESENT_EXPANDED_FILES) {
        lines.push(Line::from(Span::styled(
            format!("  {}", file.path),
            fg(palette.dim, mode),
        )));
        if let Some(description) = &file.description {
            lines.push(Line::from(Span::styled(
                format!("    {description}"),
                fg(palette.dim, mode),
            )));
        }
    }
    let hidden = files.len().saturating_sub(PRESENT_EXPANDED_FILES);
    if hidden > 0 {
        lines.push(Line::from(Span::styled(
            format!("  … +{hidden} more files"),
            fg(palette.dim, mode),
        )));
    }
    Some(lines)
}

/// One tool card (head plus the expanded/diff body).
pub(super) fn tool_lines(
    model: &Model,
    card: &crate::model::ToolCard,
    now_ms: i64,
    palette: &Palette,
    mode: ColorMode,
    width: u16,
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
    crate::render::sanitize_styled_lines(&mut lines);
    if mode != ColorMode::None {
        let bg = tool_status_bg(status, palette);
        let width = usize::from(width);
        if width == 0 {
            for span in lines.iter_mut().flat_map(|line| line.spans.iter_mut()) {
                span.style = bg.patch(span.style);
            }
        } else {
            // Wrap each logical line first so every visual row (including
            // continuation rows of long output) is padded to the full card
            // width with the status background.
            let mut wrapped = Vec::with_capacity(lines.len());
            for line in lines {
                let styled = Line::from(
                    line.spans
                        .into_iter()
                        .map(|span| Span::styled(span.content, bg.patch(span.style)))
                        .collect::<Vec<_>>(),
                );
                for mut row in wrap_styled_line(&styled, width) {
                    let used: usize = row.iter().map(|span| display_width(&span.content)).sum();
                    if used < width {
                        row.push(Span::styled(" ".repeat(width - used), bg));
                    }
                    wrapped.push(Line::from(row));
                }
            }
            lines = wrapped;
        }
    }
    lines
}

/// The tool card background for one lifecycle status.
pub(super) const fn tool_status_bg(status: ToolStatus, palette: &Palette) -> Style {
    let bg = match status {
        ToolStatus::Queued | ToolStatus::Running => palette.tool_pending_bg,
        ToolStatus::Ok(_) => palette.tool_success_bg,
        ToolStatus::Err(_) => palette.tool_error_bg,
    };
    Style::new().bg(bg)
}

/// Language hint for the lightweight code highlighter from a file path.
pub(super) fn language_for_path(path: &str) -> Option<&'static str> {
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
pub(super) struct ReadEntry {
    /// The source line number, when the line belongs to the file body.
    pub(super) number: Option<u64>,
    /// The line text.
    pub(super) text: String,
}

/// Extracts the numbered file lines from a read tool result's `<content>`
/// envelope (falling back to enumerating plain text results).
pub(super) fn parse_read_result(result: &str) -> Vec<ReadEntry> {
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
pub(super) fn numbered_source_lines(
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
pub(super) fn read_lines(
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
pub(super) fn bash_output_style(
    line: &str,
    error: bool,
    palette: &Palette,
    mode: ColorMode,
) -> Style {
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
pub(super) fn bash_lines(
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
pub(super) fn write_lines(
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
pub(super) fn expanded_tool_body(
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
            "present" => {
                if let Some(lines) = present_lines(card, palette, mode, true) {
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
pub(super) fn collapsed_tool_body(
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
            "present" => {
                if let Some(lines) = present_lines(card, palette, mode, false) {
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
pub(super) fn command_lines(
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
pub(super) fn result_pattern_ranges(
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
pub(super) fn styled_match_spans(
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
pub(super) fn grep_lines(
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
pub(super) fn glob_lines(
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
pub(super) fn web_search_lines(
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
pub(super) fn web_fetch_lines(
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

/// Display metadata extracted from one `read_image` result.
struct ImageCardMeta {
    /// The `[image: name WxH] media · size` card tag.
    tag: String,
    /// The resolved image path, when the envelope or arguments carry one.
    path: Option<String>,
    /// The downscale advice suffix from the content line, when present.
    note: Option<String>,
}

/// Extracts the image card metadata from the model-facing read-image
/// envelope plus the attachment placeholder `message_text` appends.
fn parse_image_card(card: &crate::model::ToolCard, result: &str) -> Option<ImageCardMeta> {
    let placeholder = result
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("[image:"))
        .map(str::to_owned);
    let path = result
        .lines()
        .find_map(|line| {
            let trimmed = line.trim();
            trimmed
                .strip_prefix("<path>")
                .and_then(|rest| rest.strip_suffix("</path>"))
                .map(str::to_owned)
        })
        .or_else(|| {
            serde_json::from_str::<serde_json::Value>(&card.arguments)
                .ok()
                .and_then(|parsed| {
                    parsed
                        .get("file_path")
                        .or_else(|| parsed.get("path"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
        });
    let content = result
        .lines()
        .map(str::trim)
        .find(|line| line.contains(" image, ") && line.contains(" px, "));
    let note = content.and_then(|line| line.find('(').map(|index| line[index..].trim().to_owned()));
    if let Some(tag) = placeholder {
        return Some(ImageCardMeta { tag, path, note });
    }
    let content = content?;
    let mut fields = content.split(", ");
    let media = fields.next()?.split_whitespace().next()?;
    let dimensions = fields.next()?.strip_suffix(" px")?;
    let bytes = fields.next()?.split_whitespace().next()?;
    let name = path
        .as_deref()
        .and_then(|path| path.rsplit(['/', '\\']).next())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("image");
    Some(ImageCardMeta {
        tag: format!("[image: {name} {dimensions}] {media} · {bytes} bytes"),
        path,
        note,
    })
}

/// Renders a `read_image` result as an attachment-style metadata card.
pub(super) fn read_image_lines(
    card: &crate::model::ToolCard,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
    let result = card.result.as_ref()?;
    let Some(meta) = parse_image_card(card, result) else {
        return raw_image_lines(result, palette, mode, expanded);
    };
    let mut lines = vec![Line::from(Span::styled(
        format!("  ▣ {}", meta.tag),
        fg(palette.accent, mode).add_modifier(Modifier::BOLD),
    ))];
    if expanded {
        if let Some(path) = meta.path.as_deref().filter(|path| !path.trim().is_empty()) {
            lines.push(Line::from(Span::styled(
                format!("  path {path}"),
                fg(palette.dim, mode),
            )));
        }
        if let Some(note) = meta.note.as_deref().filter(|note| !note.trim().is_empty()) {
            lines.push(Line::from(Span::styled(
                format!("  {note}"),
                fg(palette.dim, mode),
            )));
        }
    }
    Some(lines)
}

/// Fallback raw rendering for a read-image result without recognizable
/// card metadata.
fn raw_image_lines(
    result: &str,
    palette: &Palette,
    mode: ColorMode,
    expanded: bool,
) -> Option<Vec<Line<'static>>> {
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
pub(super) fn edit_pairs(parsed: &serde_json::Value) -> Vec<(String, String)> {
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
pub(super) fn edit_diff_lines(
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
pub(super) fn render_edit_pair(
    old: &str,
    new: &str,
    palette: &Palette,
    mode: ColorMode,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let diff = minimal_line_diff(old, new);
    let expanded: Vec<String> = diff.iter().map(|line| line.text.clone()).collect();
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
pub(super) fn common_affixes(left: &str, right: &str) -> (usize, usize) {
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
pub(super) fn result_body(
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
pub(super) fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    truncate_to_width(line, 80)
}
