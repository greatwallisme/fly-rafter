// Ported from shadow-tui (Apache-2.0): crates/shadow-tui/src/render/markdown.rs.
// Fly Rafter M2 port (2026-11-09); see PRD 18.2 code-porting decision 16.
//! Stream-friendly markdown rendering (contract 131).
//!
//! Maps a markdown source onto styled ratatui lines with a deliberately
//! restrained style vocabulary — 4 semantic colors plus bold/italic/
//! underlined modifiers — so the result cannot clash with the user's
//! terminal theme (the codex `styles.md` law). The renderer is a pure
//! function: [`render_markdown`] turns source text into lines, and a
//! `table_open` flag tells the streaming caller when the source ended
//! inside a table block (a half table must never reach the screen —
//! codex `table_holdback` semantics).

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// One rendered markdown source: the styled lines plus the holdback flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownRender {
    /// Styled lines, in source order.
    pub lines: Vec<Line<'static>>,
    /// True when the source ended inside a table block: the streaming
    /// caller must keep these lines off screen until the table closes.
    pub table_open: bool,
}

/// Renders `source` into styled lines (pure; see [`MarkdownRender`]).
///
/// The content width is unbounded, so tables keep the legacy fixed grid
/// byte-for-byte — the width-aware pass only engages through
/// [`render_markdown_with`] (contract 214 wide-screen parity).
#[must_use]
pub fn render_markdown(source: &str) -> MarkdownRender {
    render_markdown_with(source, MdColors::default(), u16::MAX)
}

/// Renders `source` with the caller's color vocabulary and width.
///
/// The render layer passes its [`MdColors`] so headings and table rules
/// share the palette single source instead of hard-coding a color here; a
/// table whose intrinsic grid exceeds `width` shrinks its columns and wraps
/// cell text inside the grid (contract 214).
#[must_use]
pub fn render_markdown_with(source: &str, colors: MdColors, width: u16) -> MarkdownRender {
    let sanitized = crate::render::sanitize_multiline_text(source);
    let table_open = source_ends_in_table(&sanitized);
    let prepared = crate::render::latex::preprocess(&sanitized);
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut renderer = LineBuilder::new(colors, width);
    for event in Parser::new_ext(&prepared, options) {
        renderer.push(event);
    }
    // pulldown-cmark tolerantly CLOSES a truncated table (it always emits
    // `End(Table)`), so event-level holdback can never trigger; the source
    // itself decides: a trailing line that starts with `|` means the table
    // is still streaming and must be held off screen (codex table_holdback
    // intent, contract 131). The flag is consumed HERE (contract 214): the
    // half table's grid — the last one drawn — is truncated so the
    // streaming screen never shows it, and the row measure inherits the
    // same view for free.
    let held_table = table_open.then_some(renderer.table_start).flatten();
    let mut result = renderer.finish();
    result.table_open = table_open;
    if let Some(start) = held_table {
        result.lines.truncate(start);
    } else if table_open {
        // A header row streamed before its `|---|` separator: pulldown-cmark
        // never enters table mode without the separator, so `table_start`
        // stayed unset and the rows rendered as a plain paragraph (each row
        // a line beginning with `|`). Hold that trailing run off screen so
        // the half table never flashes before the closing chunk arrives.
        while result.lines.last().is_some_and(|line| {
            let plain: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            plain.trim_start().starts_with('|')
        }) {
            result.lines.pop();
        }
    }
    result
}

/// The byte ranges of the top-level markdown blocks in `source`.
///
/// The last range may end at EOF while its block is still open (a paragraph,
/// list, fence, or table still being streamed). The streaming renderer keeps
/// that final range as its mutable tail and seals the preceding ranges.
#[must_use]
pub fn top_level_block_ranges(source: &str) -> Vec<Range<usize>> {
    let mut options = Options::empty();
    options
        .insert(Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS);
    let mut ranges = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0_usize;
    let mut open = false;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(_) => {
                if depth == 0 {
                    start = range.start;
                    open = true;
                }
                depth = depth.saturating_add(1);
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0 && open {
                    ranges.push(start..range.end);
                    open = false;
                }
            }
            Event::Rule | Event::Html(_) if depth == 0 => ranges.push(range),
            _ => {}
        }
    }
    if open {
        ranges.push(start..source.len());
    }
    for span in crate::render::latex::display_math_ranges(source) {
        let mut merged = span.clone();
        let mut kept = Vec::with_capacity(ranges.len() + 1);
        for range in ranges {
            if range.start < merged.end && range.end > merged.start {
                merged.start = merged.start.min(range.start);
                merged.end = merged.end.max(range.end);
            } else {
                kept.push(range);
            }
        }
        kept.push(merged);
        kept.sort_by_key(|range| range.start);
        ranges = kept;
    }
    ranges
}

/// True when `source` ends inside a table: the last non-blank line starts
/// with `|` but does not end with one (a table row / separator row still
/// being streamed — a complete row is closed by its trailing `|`). A line
/// inside an unterminated fenced code block is never a table row, so the
/// predicate tracks fence state and answers `false` when the trailing line
/// sits inside an open fence (e.g. streamed code `| grep foo`).
#[must_use]
fn source_ends_in_table(source: &str) -> bool {
    let mut in_fence = false;
    let mut last_non_blank: Option<&str> = None;
    let mut last_in_fence = false;
    for line in source.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            // The fence marker line itself is not table content.
            if !line.trim().is_empty() {
                last_non_blank = Some(line);
                last_in_fence = in_fence;
            }
            continue;
        }
        if !line.trim().is_empty() {
            last_non_blank = Some(line);
            last_in_fence = in_fence;
        }
    }
    // A fence marker as the final line opens (or closes) a block, never a
    // table row; only a non-blank line OUTSIDE a fence can be a streamed row.
    let Some(last) = last_non_blank else {
        return false;
    };
    let is_fence_marker = {
        let t = last.trim_start();
        t.starts_with("```") || t.starts_with("~~~")
    };
    !is_fence_marker
        && !last_in_fence
        && last.trim_start().starts_with('|')
        && !last.trim_end().ends_with('|')
}

/// The 4-semantic-color vocabulary shared with the render layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MdColors {
    /// Code and links.
    pub code: Color,
    /// Blockquote text.
    pub quote: Color,
    /// Headings (the accent the surrounding frame uses) and the table
    /// rule/border glyphs — one accent keeps block structure one voice.
    pub accent: Color,
}

impl Default for MdColors {
    fn default() -> Self {
        Self {
            code: Color::Cyan,
            quote: Color::Green,
            accent: Color::Cyan,
        }
    }
}

/// The item marker of one open list nesting level. `Ordered` carries the
/// next number to issue: pulldown-cmark hands the list's start number in
/// `Tag::List(Some(n))` and incrementing per item is the renderer's job.
#[derive(Debug, Clone, Copy)]
enum ListMarker {
    Bullet,
    Ordered { next: u64 },
}

/// A pending styled line: spans accumulated for the current source line.
#[derive(Debug, Default, Clone)]
struct OpenLine {
    spans: Vec<Span<'static>>,
}

impl OpenLine {
    /// Pushes plain text styled from the caller's inline state (strong/em/
    /// link/quote depth live on the builder, so the style is computed there).
    fn push_text(&mut self, text: &str, style: Style) {
        if style == Style::new() {
            self.spans.push(Span::raw(text.to_owned()));
        } else {
            self.spans.push(Span::styled(text.to_owned(), style));
        }
    }
}

/// Accumulates pulldown-cmark events into styled lines.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent parser flags track code blocks, table headers, links and mermaid collection"
)]
pub(super) struct LineBuilder {
    lines: Vec<Line<'static>>,
    open: Option<OpenLine>,
    /// In a fenced/indented code block.
    in_code_block: bool,
    /// Strong (bold) emphasis depth.
    strong: u8,
    /// Emphasis (italic) depth.
    em: u8,
    /// GFM strikethrough depth.
    strike: u8,
    /// Prefix depth of nested blockquotes.
    quote_depth: u8,
    /// List-item marker for the current list nesting. An ordered list
    /// carries its next item number so `Tag::Item` issues and increments
    /// it — the constant `"1. "` prefix rendered every item as 1 (the
    /// bug.md field report).
    list_markers: Vec<ListMarker>,
    /// Open table nesting (holdback detection).
    table_depth: u8,
    /// The current table row is the header row (render a separator after it).
    in_table_head: bool,
    /// Completed cell texts of the current table row.
    table_cells: Vec<String>,
    /// Line index where the most recent table's grid started: the holdback
    /// truncates from here when the source ends inside a table (contract
    /// 131/214).
    table_start: Option<usize>,
    /// Completed rows of the open table, held until `End(Table)` so the
    /// whole grid renders at once with computed column widths.
    table_rows: Vec<Vec<String>>,
    /// The cell text currently accumulating (inline text inside a cell).
    table_cell_text: String,
    /// Link underline state (link text is cyan + underlined).
    link: bool,
    /// The current link destination, shown after the link text.
    link_url: Option<String>,
    /// The current fenced code block's language hint.
    code_lang: Option<String>,
    /// True while collecting a `mermaid` fenced block for diagram rendering.
    mermaid: bool,
    /// Raw source collected for the open mermaid block.
    mermaid_source: String,
    /// The heading currently open (its level), so the heading text styles
    /// from the heading voice instead of the inline one.
    heading_level: Option<usize>,
    colors: MdColors,
    /// The available content width: a table whose intrinsic grid exceeds
    /// this shrinks its columns and wraps cell text inside the grid
    /// (contract 214).
    width: u16,
}

impl LineBuilder {
    pub(super) fn new(colors: MdColors, width: u16) -> Self {
        Self {
            colors,
            width,
            ..Self::default()
        }
    }

    /// The heading voice: accent + bold; H3+ drops to dark gray so the
    /// hierarchy reads without the raw `#` markers (codex/CC convention).
    const fn heading_style(&self, level: usize) -> Style {
        let base = Style::new()
            .fg(if level <= 2 {
                self.colors.accent
            } else {
                Color::DarkGray
            })
            .add_modifier(Modifier::BOLD);
        if level == 1 {
            base.add_modifier(Modifier::UNDERLINED)
        } else {
            base
        }
    }

    /// The style for inline text from the current nesting state: bold for
    /// strong, italic for emphasis, cyan+underlined for links, green inside
    /// a blockquote, cyan for inline code (code wins over quote color so
    /// `code` stays readable inside quotes). Inside a heading the heading
    /// voice (accent + bold, dimmer from H3) takes over entirely.
    const fn inline_style(&self, code: bool) -> Style {
        if let Some(level) = self.heading_level {
            return self.heading_style(level);
        }
        let mut style = Style::new();
        if self.strong > 0 {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.em > 0 {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if self.strike > 0 {
            style = style.add_modifier(Modifier::CROSSED_OUT);
        }
        if self.link {
            style = style
                .fg(self.colors.code)
                .add_modifier(Modifier::UNDERLINED);
        }
        if self.quote_depth > 0 && !code {
            style = style.fg(self.colors.quote);
        }
        if code {
            style = style.fg(self.colors.code);
        }
        style
    }

    pub(super) fn close_line(&mut self) {
        if let Some(line) = self.open.take() {
            if line.spans.is_empty() {
                self.lines.push(Line::default());
            } else {
                self.lines.push(Line::from(line.spans));
            }
        }
    }

    fn ensure_open(&mut self) -> &mut OpenLine {
        self.open.get_or_insert_with(OpenLine::default)
    }

    const fn math_style(&self, base: Style) -> Style {
        base.fg(self.colors.accent).add_modifier(Modifier::ITALIC)
    }

    fn push_text_with_math(&mut self, text: &str, base: Style) {
        let mut buffer = String::new();
        let mut style = base;
        for ch in text.chars() {
            match ch {
                crate::render::latex::MATH_START => {
                    self.flush_text_buffer(&mut buffer, style);
                    style = self.math_style(base);
                }
                crate::render::latex::MATH_END => {
                    self.flush_text_buffer(&mut buffer, style);
                    style = base;
                }
                other => buffer.push(other),
            }
        }
        self.flush_text_buffer(&mut buffer, style);
    }

    fn flush_text_buffer(&mut self, buffer: &mut String, style: Style) {
        if buffer.is_empty() {
            return;
        }
        let text = std::mem::take(buffer);
        self.ensure_open().push_text(&text, style);
    }

    fn push_code_text(&mut self, text: &str) {
        let colors = self.colors;
        let lang = self.code_lang.clone();
        let lang = lang.as_deref();
        for chunk in text.split_inclusive('\n') {
            let terminated = chunk.ends_with('\n');
            let content = chunk.strip_suffix('\n').unwrap_or(chunk);
            let spans = code_line_spans(content, lang, colors);
            let line = self.ensure_open();
            line.spans.extend(spans);
            if terminated {
                self.close_line();
            }
        }
    }

    fn finish_mermaid_block(&mut self) {
        let source = std::mem::take(&mut self.mermaid_source);
        if let Some(lines) = crate::render::mermaid::render(&source) {
            let style = Style::new().fg(self.colors.accent);
            for line in lines {
                self.lines.push(Line::from(Span::styled(line, style)));
            }
        } else {
            self.push_code_text(&source);
        }
        self.close_line();
    }

    pub(super) fn push(&mut self, event: Event<'_>) {
        if self.in_code_block {
            match event {
                Event::End(TagEnd::CodeBlock) => {
                    self.in_code_block = false;
                    if self.mermaid {
                        self.mermaid = false;
                        self.finish_mermaid_block();
                    } else {
                        self.close_line();
                    }
                    self.code_lang = None;
                }
                Event::Text(text) => {
                    if self.mermaid {
                        self.mermaid_source.push_str(&text);
                    } else {
                        // Whole code block is dim: the shared style applies
                        // to every line; `split_inclusive` keeps each
                        // terminator attached so interior blank lines render
                        // one blank row each and a chunk without a terminator
                        // stays open for the next Text event.
                        self.push_code_text(&text);
                    }
                }
                Event::SoftBreak | Event::HardBreak => self.close_line(),
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag_end) => self.end_tag(tag_end),
            Event::Text(text) => {
                if self.table_depth > 0 {
                    self.table_cell_text
                        .push_str(&crate::render::latex::strip_markers(&text));
                } else {
                    let style = self.inline_style(false);
                    self.push_text_with_math(&text, style);
                }
            }
            Event::Code(code) => {
                if self.table_depth > 0 {
                    self.table_cell_text.push_str(&code);
                } else {
                    let style = self.inline_style(true);
                    self.ensure_open().push_text(&code, style);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if self.table_depth > 0 {
                    // A break inside a cell folds to a single space: a cell is
                    // one logical unit in the rendered table row.
                    self.table_cell_text.push(' ');
                } else {
                    self.close_line();
                }
            }
            Event::Rule => {
                self.close_line();
                self.lines.push(Line::from(Span::raw("───")));
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                if self.table_depth > 0 {
                    self.table_cell_text.push_str(marker);
                } else {
                    let style = self.inline_style(false);
                    self.ensure_open().push_text(marker, style);
                }
            }
            Event::Html(_) | Event::InlineHtml(_) | Event::FootnoteReference(_) => {}
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.close_line();
                // The heading reads by color and weight, not by `#` glyphs
                // (the operator-facing convention in codex/CC): accent +
                // bold, with H3+ one dimmer step so the hierarchy survives
                // without the raw markers.
                self.heading_level = Some(level_number(level));
            }
            Tag::Strikethrough => {
                self.strike = self.strike.saturating_add(1);
            }
            Tag::Paragraph
            | Tag::Image { .. }
            | Tag::FootnoteDefinition(_)
            | Tag::MetadataBlock(_)
            | Tag::HtmlBlock => {}
            Tag::CodeBlock(kind) => {
                self.close_line();
                self.code_lang = match &kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .map(str::to_ascii_lowercase)
                        .filter(|lang| !lang.is_empty()),
                    CodeBlockKind::Indented => None,
                };
                self.mermaid = self.code_lang.as_deref() == Some("mermaid");
                self.mermaid_source.clear();
                self.in_code_block = true;
            }
            Tag::BlockQuote => {
                self.quote_depth = self.quote_depth.saturating_add(1);
            }
            Tag::List(start) => {
                let marker = start.map_or(ListMarker::Bullet, |next| ListMarker::Ordered { next });
                self.list_markers.push(marker);
            }
            Tag::Item => {
                self.close_line();
                let mut prefix = String::new();
                for _ in 0..self.quote_depth {
                    prefix.push_str("  ");
                }
                match self.list_markers.last_mut() {
                    Some(ListMarker::Ordered { next }) => {
                        prefix = format!("{prefix}{next}. ");
                        *next += 1;
                    }
                    Some(ListMarker::Bullet) | None => prefix.push_str("• "),
                }
                let line = self.ensure_open();
                line.spans.push(Span::raw(prefix));
            }
            Tag::Emphasis => {
                self.em += 1;
            }
            Tag::Strong => {
                self.strong += 1;
            }
            Tag::Link { dest_url, .. } => {
                self.link = true;
                self.link_url = Some(dest_url.to_string());
            }
            Tag::Table(_) => {
                self.table_depth = self.table_depth.saturating_add(1);
                self.close_line();
                // A new table starts with empty row buffers.
                self.in_table_head = false;
                self.table_cells.clear();
                self.table_cell_text.clear();
                self.table_rows.clear();
            }
            Tag::TableHead => {
                self.in_table_head = true;
            }
            Tag::TableRow => {
                // Begin a new row: drop any accumulated cells from the
                // previous row (it was already rendered at End(TableRow)).
                self.table_cells.clear();
                self.table_cell_text.clear();
            }
            Tag::TableCell => {
                // Begin a new cell.
                self.table_cell_text.clear();
            }
        }
    }

    fn end_tag(&mut self, tag_end: TagEnd) {
        match tag_end {
            TagEnd::Heading(_) => {
                self.heading_level = None;
                self.close_line();
            }
            TagEnd::Paragraph | TagEnd::Item => self.close_line(),
            TagEnd::List(_) => {
                // Pop the closed list's nesting level: a nested list that
                // ends must hand control back to the enclosing list's
                // marker, or the outer items after it render with the
                // inner list's bullet.
                self.list_markers.pop();
                self.close_line();
            }
            TagEnd::CodeBlock => {
                self.in_code_block = false;
                self.close_line();
            }
            TagEnd::BlockQuote => {
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::Emphasis => {
                self.em = self.em.saturating_sub(1);
            }
            TagEnd::Strong => {
                self.strong = self.strong.saturating_sub(1);
            }
            TagEnd::Link => {
                self.link = false;
                if let Some(url) = self.link_url.take()
                    && !url.is_empty()
                {
                    let url = crate::render::latex::strip_markers(&url);
                    let suffix = format!(" ({url})");
                    if self.table_depth > 0 {
                        self.table_cell_text.push_str(&suffix);
                    } else {
                        let style = Style::new()
                            .fg(self.colors.code)
                            .add_modifier(Modifier::DIM | Modifier::ITALIC);
                        self.ensure_open().spans.push(Span::styled(suffix, style));
                    }
                }
            }
            // A completed cell joins the current row buffer (contract 167:
            // cells are columns, not stacked lines).
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.table_cell_text);
                self.table_cells.push(cell);
            }
            // A completed row joins the table buffer. pulldown-cmark wraps
            // DATA rows in TableRow, but the HEADER row's cells close with
            // End(TableHead) directly — both ends append here, and the
            // header flag records where the divider belongs. Nothing is
            // drawn until End(Table): the whole table renders at once as a
            // ruled grid (columns padded to the widest cell), which is the
            // operator-facing "actually drawn" table the pipe-row form was
            // mistaken for never rendering.
            TagEnd::TableRow | TagEnd::TableHead => {
                let cells = std::mem::take(&mut self.table_cells);
                if cells.is_empty() {
                    self.in_table_head = false;
                    return;
                }
                if self.in_table_head {
                    self.in_table_head = false;
                }
                self.table_rows.push(cells);
            }
            TagEnd::Table => {
                self.table_depth = self.table_depth.saturating_sub(1);
                self.close_line();
                let rows = std::mem::take(&mut self.table_rows);
                self.draw_table(&rows);
            }
            TagEnd::Strikethrough => {
                self.strike = self.strike.saturating_sub(1);
            }
            TagEnd::Image
            | TagEnd::FootnoteDefinition
            | TagEnd::MetadataBlock(_)
            | TagEnd::HtmlBlock => {}
        }
    }

    /// Draws a completed table as a ruled grid: borders and dividers on the
    /// accent, cells padded to the widest entry per column (CJK-aware), the
    /// header bold and divided from the body. A markdown table always has a
    /// header (row 0).
    ///
    /// Width-aware (contract 214): when the intrinsic grid exceeds the
    /// builder's content width, columns shrink — deficit shared
    /// proportionally to each column's own width, one display cell floor —
    /// and cell text wraps inside the grid, every physical line a complete
    /// `│ … │` row. A grid that fits is byte-identical with the legacy
    /// fixed grid.
    pub(super) fn draw_table(&mut self, rows: &[Vec<String>]) {
        if rows.is_empty() {
            return;
        }
        self.table_start = Some(self.lines.len());
        let accent = Style::new().fg(self.colors.accent);
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return;
        }
        let intrinsic = column_widths(rows);
        // Single-source geometry: a row is `│ <cell padded to w> │ … │` — the
        // cell field is w cells wide followed by ONE space before the next
        // border, so a row spans Σw + (n+1) borders + n spaces = Σw + 2n + 1
        // display cells, and the rules place a junction exactly on those
        // border columns: `┌` + (w0+1) dashes + `┬` + (w1+1) dashes + `┐` is
        // the same width. (The former arithmetic appended stray dashes around
        // the junctions, so every rule ran two cells wider than the rows —
        // the screenshot's ragged, overhanging borders.)
        let fixed = 2 * columns + 1;
        let available = usize::from(self.width);
        let widths = if intrinsic.iter().sum::<usize>() + fixed <= available {
            intrinsic
        } else {
            shrink_columns(&intrinsic, available.saturating_sub(fixed))
        };
        let rule = |left: &str, mid: &str, right: &str| {
            let mut out = String::from(left);
            for (index, w) in widths.iter().enumerate() {
                if index > 0 {
                    out.push_str(mid);
                }
                out.push_str(&"─".repeat(w + 1));
            }
            out.push_str(right);
            out
        };
        self.lines
            .push(Line::from(Span::styled(rule("┌", "┬", "┐"), accent)));
        for (index, cells) in rows.iter().enumerate() {
            if index == 1 {
                self.lines
                    .push(Line::from(Span::styled(rule("├", "┼", "┤"), accent)));
            }
            // Each cell folds into as many physical segments as its column
            // requires; the logical row occupies the tallest count and short
            // segments render as blank fields. Missing columns (a ragged
            // source row) render as blank fields too, keeping every line as
            // wide as the rules.
            let segments: Vec<Vec<String>> = (0..columns)
                .map(|col| {
                    cells
                        .get(col)
                        .map_or_else(|| vec![String::new()], |cell| wrap_cell(cell, widths[col]))
                })
                .collect();
            let tall = segments.iter().map(Vec::len).max().unwrap_or(1);
            let style = if index == 0 {
                accent.add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            for field in 0..tall {
                let body: String = segments
                    .iter()
                    .zip(widths.iter())
                    .map(|(seg, w)| {
                        let text = seg.get(field).map_or_else(String::new, String::clone);
                        let pad = w.saturating_sub(cell_width(&text));
                        format!("{text}{} ", " ".repeat(pad))
                    })
                    .collect::<Vec<_>>()
                    .join("│");
                self.lines
                    .push(Line::from(Span::styled(format!("│{body}│"), style)));
            }
        }
        self.lines
            .push(Line::from(Span::styled(rule("└", "┴", "┘"), accent)));
    }

    pub(super) fn finish(mut self) -> MarkdownRender {
        if self.mermaid {
            self.mermaid = false;
            self.in_code_block = false;
            self.finish_mermaid_block();
        } else {
            self.close_line();
        }
        MarkdownRender {
            lines: self.lines,
            table_open: self.table_depth > 0,
        }
    }
}

const fn level_number(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// The display width of one character: CJK and other wide glyphs count 2,
/// unknown widths count 0 so control and combining characters never inflate
/// the column measure.
pub(super) fn char_width(ch: char) -> usize {
    unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0)
}

/// The emoji-presentation selector: a base character followed by VS16
/// renders double-width on terminals even when the base alone is narrow —
/// unicode-width counts the base only, so the sequence needs its own rule.
const VARIATION_SELECTOR_16: char = '\u{FE0F}';

/// The display width of one character pair: a base followed by VS16 counts
/// 2 (the terminal draws it wide), a bare base its own width.
fn char_pair_width(base: char, next: Option<&char>) -> usize {
    let width = char_width(base);
    if next == Some(&VARIATION_SELECTOR_16) && width <= 1 {
        2
    } else {
        width
    }
}

/// The display width of one cell's text: CJK-aware AND
/// emoji-presentation-aware (a base + VS16 pair counts 2), so the column
/// measure matches what the screen actually shows.
pub(super) fn cell_width(cell: &str) -> usize {
    let mut chars = cell.chars().peekable();
    let mut total = 0usize;
    while let Some(ch) = chars.next() {
        if ch == VARIATION_SELECTOR_16 {
            continue;
        }
        total += char_pair_width(ch, chars.peek());
    }
    total
}

/// Per-column widths across all rows: the max cell width per column, the
/// grid the ruled table pads to.
fn column_widths(rows: &[Vec<String>]) -> Vec<usize> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    (0..columns)
        .map(|col| {
            rows.iter()
                .filter_map(|row| row.get(col))
                .map(|cell| cell_width(cell))
                .max()
                .unwrap_or(0)
        })
        .collect()
}

/// Distributes `budget` display cells across the columns of a grid whose
/// intrinsic widths do not fit (contract 214): every column keeps a
/// one-cell floor and the deficit is shared proportionally to each column's
/// own width — wide columns give up more — with the rounding remainder
/// handed to the widest columns first. Deterministic: integer arithmetic,
/// ties break by column order.
fn shrink_columns(intrinsic: &[usize], budget: usize) -> Vec<usize> {
    let desires: Vec<usize> = intrinsic
        .iter()
        .map(|width| width.saturating_sub(1))
        .collect();
    let total: usize = desires.iter().sum();
    let remaining = budget.saturating_sub(intrinsic.len());
    if remaining >= total {
        // Not a real deficit (or a degenerate budget): keep the grid.
        return intrinsic.to_vec();
    }
    let mut widths: Vec<usize> = Vec::with_capacity(intrinsic.len());
    let mut assigned = 0usize;
    for desire in &desires {
        let share = remaining
            .checked_mul(*desire)
            .and_then(|product| product.checked_div(total))
            .unwrap_or(0)
            .min(*desire);
        widths.push(1 + share);
        assigned += share;
    }
    let mut leftover = remaining.saturating_sub(assigned);
    let mut order: Vec<usize> = (0..intrinsic.len()).collect();
    order.sort_by_key(|&index| (std::cmp::Reverse(desires[index]), index));
    for index in order {
        if leftover == 0 {
            break;
        }
        if widths[index] < intrinsic[index] {
            widths[index] += 1;
            leftover -= 1;
        }
    }
    widths
}

/// Wraps one cell's text into display-width segments of at most `limit`
/// cells (contract 214): text that already fits returns verbatim so the
/// fitting grid stays byte-identical with the legacy output; wrapping text
/// breaks at spaces first and hard-breaks an over-wide word at the glyph
/// boundary — a wide character is never split in half, and zero-width
/// characters ride with the current segment.
fn wrap_cell(text: &str, limit: usize) -> Vec<String> {
    if cell_width(text) <= limit {
        return vec![text.to_owned()];
    }
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut used = 0usize;
    for word in text.split(' ') {
        if used > 0 {
            if used + 1 + cell_width(word) <= limit {
                current.push(' ');
                used += 1;
            } else {
                segments.push(std::mem::take(&mut current));
                used = 0;
            }
        }
        let mut chars = word.chars().peekable();
        while let Some(ch) = chars.next() {
            let width = char_pair_width(ch, chars.peek());
            if width > 0 && used + width > limit {
                segments.push(std::mem::take(&mut current));
                used = 0;
            }
            current.push(ch);
            // The selector rides with its base: never split the pair across
            // segments, and never count it twice.
            if chars.peek() == Some(&VARIATION_SELECTOR_16) {
                current.push(VARIATION_SELECTOR_16);
                chars.next();
            }
            used += width;
        }
    }
    segments.push(current);
    segments
}

/// Keyword families for the lightweight per-line syntax colourer.
const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "else", "enum", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "return", "self",
    "Self", "static", "struct", "super", "trait", "type", "unsafe", "use", "where", "while",
    "true", "false", "Ok", "Err", "Some", "None",
];
const PYTHON_KEYWORDS: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
    "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield", "True",
    "False", "None",
];
const JS_KEYWORDS: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "finally",
    "for",
    "from",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "null",
    "of",
    "return",
    "switch",
    "this",
    "throw",
    "try",
    "type",
    "typeof",
    "undefined",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "true",
    "false",
];
const SH_KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "in",
    "function", "return", "exit", "export", "local", "readonly", "shift", "source", "true",
    "false",
];
const GENERIC_KEYWORDS: &[&str] = &[
    "as", "break", "case", "catch", "class", "const", "continue", "def", "else", "enum", "export",
    "fn", "for", "from", "func", "function", "if", "impl", "import", "in", "let", "loop", "match",
    "mod", "mut", "new", "nil", "none", "not", "null", "or", "package", "pub", "return", "self",
    "static", "struct", "switch", "then", "this", "throw", "trait", "true", "false", "try", "type",
    "use", "var", "while", "with", "yield",
];

/// The keyword family for a fenced-code language hint.
fn language_keywords(lang: Option<&str>) -> &'static [&'static str] {
    match lang.map(str::to_ascii_lowercase).as_deref() {
        Some("rust" | "rs") => RUST_KEYWORDS,
        Some("python" | "py") => PYTHON_KEYWORDS,
        Some("javascript" | "js" | "jsx" | "mjs" | "cjs" | "typescript" | "ts" | "tsx") => {
            JS_KEYWORDS
        }
        Some("sh" | "bash" | "zsh" | "shell") => SH_KEYWORDS,
        _ => GENERIC_KEYWORDS,
    }
}

/// Basic per-line syntax colouring for fenced code blocks: keywords,
/// strings, comments and numbers use the existing semantic colors (no new
/// palette roles), while ordinary code keeps the dim code voice.
#[expect(
    clippy::too_many_lines,
    reason = "the lightweight tokenizer handles keywords, strings, comments and numbers in one linear pass"
)]
pub(crate) fn code_line_spans(
    line: &str,
    lang: Option<&str>,
    colors: MdColors,
) -> Vec<Span<'static>> {
    let keywords = language_keywords(lang);
    let base = Style::new().add_modifier(Modifier::DIM);
    let keyword = Style::new().fg(colors.accent).add_modifier(Modifier::BOLD);
    let string = Style::new().fg(colors.quote);
    let comment = Style::new()
        .fg(colors.quote)
        .add_modifier(Modifier::DIM | Modifier::ITALIC);
    let number = Style::new().fg(colors.accent);
    let lower_lang = lang.map(str::to_ascii_lowercase);
    let lower_lang = lower_lang.as_deref();
    let hash_comments = matches!(
        lower_lang,
        Some(
            "py" | "python"
                | "sh"
                | "bash"
                | "zsh"
                | "shell"
                | "toml"
                | "yaml"
                | "yml"
                | "rb"
                | "ruby"
                | "dockerfile"
        )
    );
    let dash_comments = matches!(lower_lang, Some("sql" | "lua" | "haskell" | "hs"));
    let markup_comments = matches!(lower_lang, Some("html" | "xml" | "svg"));
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut plain = String::new();
    let push_plain = |spans: &mut Vec<Span<'static>>, plain: &mut String| {
        if !plain.is_empty() {
            spans.push(Span::styled(
                std::mem::take(plain),
                Style::new().add_modifier(Modifier::DIM),
            ));
        }
    };
    let mut index = 0_usize;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap_or_default();
        if rest.starts_with("//")
            || (hash_comments && ch == '#')
            || (dash_comments && rest.starts_with("--"))
            || (markup_comments && rest.starts_with("<!--"))
        {
            push_plain(&mut spans, &mut plain);
            spans.push(Span::styled(rest.to_owned(), comment));
            break;
        }
        if matches!(ch, '"' | '\'' | '`') {
            push_plain(&mut spans, &mut plain);
            let quote = ch;
            let mut end = index + ch.len_utf8();
            let mut escaped = false;
            while end < line.len() {
                let next = line[end..].chars().next().unwrap_or_default();
                end += next.len_utf8();
                if escaped {
                    escaped = false;
                    continue;
                }
                if next == '\\' {
                    escaped = true;
                    continue;
                }
                if next == quote {
                    break;
                }
            }
            spans.push(Span::styled(line[index..end].to_owned(), string));
            index = end;
            continue;
        }
        if ch.is_ascii_digit() {
            push_plain(&mut spans, &mut plain);
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = line[end..].chars().next().unwrap_or_default();
                if next.is_ascii_alphanumeric() || matches!(next, '.' | '_') {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            spans.push(Span::styled(line[index..end].to_owned(), number));
            index = end;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = line[end..].chars().next().unwrap_or_default();
                if next.is_alphanumeric() || next == '_' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let is_keyword = keywords.contains(&word);
            if is_keyword {
                push_plain(&mut spans, &mut plain);
                spans.push(Span::styled(word.to_owned(), keyword));
            } else {
                plain.push_str(word);
            }
            index = end;
            continue;
        }
        plain.push(ch);
        index += ch.len_utf8();
    }
    push_plain(&mut spans, &mut plain);
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}
