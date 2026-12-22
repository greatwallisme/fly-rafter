// Rust guideline compliant 2026-12-22
//! Lightweight LaTeX math to Unicode text conversion (parity G-14).
//!
//! `pulldown-cmark` has no math extension, so the markdown renderer runs a
//! small source preprocessor first: inline `$...$` / `\(...\)` and display
//! `$$...$$` / `\[...\]` spans are rendered to terminal-friendly Unicode
//! and wrapped in private-use markers that [`crate::render::markdown`]
//! styles and strips. Code spans and fenced blocks are left untouched.

use std::fmt::Write as _;
use std::ops::Range;

/// Start marker around one rendered math segment.
pub(super) const MATH_START: char = '\u{e000}';
/// End marker around one rendered math segment.
pub(super) const MATH_END: char = '\u{e001}';

/// Preprocesses math delimiters outside code spans and fenced blocks.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one ordered scanner handles fences, code spans and both math delimiter families"
)]
pub(super) fn preprocess(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    let mut in_fence: Option<char> = None;
    let mut at_line_start = true;
    let mut no_display_bracket_close = false;
    let mut no_inline_paren_close = false;

    while !rest.is_empty() {
        if at_line_start {
            let line_end = rest.find('\n').map_or(rest.len(), |index| index + 1);
            let line = &rest[..line_end];
            if in_fence.is_none() && (line.starts_with("    ") || line.starts_with('\t')) {
                out.push_str(line);
                rest = &rest[line_end..];
                continue;
            }
            let trimmed = line.trim_start();
            if in_fence.is_none()
                && trimmed.starts_with('[')
                && trimmed.find("]:").is_some_and(|close| close > 1)
            {
                out.push_str(line);
                rest = &rest[line_end..];
                continue;
            }
            let marker = trimmed.chars().next().filter(|ch| matches!(ch, '`' | '~'));
            let run = marker.map_or(0, |ch| {
                trimmed.chars().take_while(|current| *current == ch).count()
            });
            match in_fence {
                Some(active) => {
                    if marker == Some(active) && run >= 3 && trimmed[run..].trim().is_empty() {
                        in_fence = None;
                    }
                    out.push_str(line);
                    rest = &rest[line_end..];
                    continue;
                }
                None => {
                    if run >= 3
                        && let Some(ch) = marker
                        && !trimmed[run..].contains(ch)
                    {
                        in_fence = Some(ch);
                        out.push_str(line);
                        rest = &rest[line_end..];
                        continue;
                    }
                }
            }
            at_line_start = false;
        }
        if in_fence.is_some() {
            let line_end = rest.find('\n').map_or(rest.len(), |index| index + 1);
            out.push_str(&rest[..line_end]);
            rest = &rest[line_end..];
            at_line_start = true;
            continue;
        }
        let mut chars = rest.char_indices().peekable();
        let mut consumed = 0_usize;
        let mut stop = false;
        while let Some((index, ch)) = chars.next() {
            match ch {
                '\n' => {
                    out.push('\n');
                    consumed = index + 1;
                    at_line_start = true;
                    stop = true;
                    break;
                }
                ']' if rest[index..].starts_with("](") => {
                    if let Some(end) = link_destination_end(rest, index + 2) {
                        out.push_str(&rest[index..end]);
                        consumed = end;
                        skip_to(&mut chars, consumed);
                    } else {
                        out.push(']');
                        consumed = index + 1;
                    }
                }
                '<' => {
                    if let Some(end) = angle_destination_end(rest, index) {
                        out.push_str(&rest[index..end]);
                        consumed = end;
                        skip_to(&mut chars, consumed);
                    } else {
                        out.push('<');
                        consumed = index + 1;
                    }
                }
                '`' => {
                    let run = run_length(&rest[index..], '`');
                    let after_open = index + run;
                    let ticks = &rest[index..after_open];
                    let close = find_closing_ticks(&rest[after_open..], run);
                    if let Some(offset) = close {
                        let end = after_open + offset + run;
                        out.push_str(&rest[index..end]);
                        consumed = end;
                    } else {
                        out.push_str(ticks);
                        consumed = after_open;
                    }
                    skip_to(&mut chars, consumed);
                }
                '\\' => {
                    let next = rest[index + 1..].chars().next();
                    match next {
                        Some('[') if !no_display_bracket_close => {
                            if let Some((body, end)) = take_until(rest, index + 2, "\\]") {
                                emit_display(&mut out, &body);
                                consumed = end;
                            } else {
                                // No `\]` remains anywhere: later `\[` cannot match either.
                                no_display_bracket_close = true;
                                out.push_str("\\[");
                                consumed = index + 2;
                            }
                            skip_to(&mut chars, consumed);
                        }
                        Some('(') if !no_inline_paren_close => {
                            if let Some((body, end)) = take_until(rest, index + 2, "\\)") {
                                emit_inline(&mut out, &body);
                                consumed = end;
                            } else {
                                // No `\)` remains anywhere: later `\(` cannot match either.
                                no_inline_paren_close = true;
                                out.push_str("\\(");
                                consumed = index + 2;
                            }
                            skip_to(&mut chars, consumed);
                        }
                        Some(_) => {
                            let next_char = next.unwrap_or('\0');
                            out.push('\\');
                            out.push(next_char);
                            consumed = index + 1 + next_char.len_utf8();
                            skip_to(&mut chars, consumed);
                        }
                        None => {
                            out.push('\\');
                            consumed = index + 1;
                        }
                    }
                }
                '$' => {
                    if rest[index..].starts_with("$$") {
                        if let Some(close) = rest[index + 2..].find("$$") {
                            let end = index + 2 + close + 2;
                            emit_display(&mut out, &rest[index + 2..index + 2 + close]);
                            consumed = end;
                        } else {
                            out.push_str("$$");
                            consumed = index + 2;
                        }
                        skip_to(&mut chars, consumed);
                    } else if let Some((body, end)) = take_inline_dollar(rest, index) {
                        emit_inline(&mut out, &body);
                        consumed = end;
                        skip_to(&mut chars, consumed);
                    } else {
                        out.push('$');
                        consumed = index + 1;
                    }
                }
                other => {
                    if !matches!(other, MATH_START | MATH_END) {
                        out.push(other);
                    }
                    consumed = index + other.len_utf8();
                }
            }
        }
        if consumed == 0 && !stop {
            break;
        }
        if rest[..consumed].ends_with('\n') {
            at_line_start = true;
        }
        rest = &rest[consumed..];
    }
    out
}

fn skip_to(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>, consumed: usize) {
    while let Some(&(next, _)) = chars.peek() {
        if next < consumed {
            chars.next();
        } else {
            break;
        }
    }
}

/// Byte index just after the `)` closing one markdown link destination.
fn link_destination_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 1_usize;
    let mut chars = text.get(start..)?.char_indices();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset + 1);
                }
            }
            '\n' => return None,
            _ => {}
        }
    }
    None
}

/// Byte index just after one `<...>` autolink or HTML tag.
fn angle_destination_end(text: &str, start: usize) -> Option<usize> {
    let rest = text.get(start + 1..)?;
    let close = rest.find(|ch: char| ch == '>' || ch == '\n' || ch.is_whitespace())?;
    if rest.as_bytes().get(close) != Some(&b'>') {
        return None;
    }
    Some(start + 1 + close + 1)
}

fn run_length(text: &str, marker: char) -> usize {
    text.chars().take_while(|ch| *ch == marker).count()
}

fn find_closing_ticks(text: &str, count: usize) -> Option<usize> {
    let mut index = 0_usize;
    while let Some(offset) = text[index..].find('`') {
        let start = index + offset;
        let run = run_length(&text[start..], '`');
        if run == count {
            return Some(start);
        }
        index = start + run;
    }
    None
}

fn take_until(text: &str, start: usize, needle: &str) -> Option<(String, usize)> {
    let rest = text.get(start..)?;
    let close = rest.find(needle)?;
    Some((rest[..close].to_owned(), start + close + needle.len()))
}

/// Finds a single-dollar inline math span. The closing `$` must be on the
/// same line and not escaped; currency-like `$5 and $10` is left alone
/// because the closer cannot be followed by a digit.
fn take_inline_dollar(text: &str, start: usize) -> Option<(String, usize)> {
    let rest = text.get(start + 1..)?;
    let first = rest.chars().next()?;
    if first.is_whitespace() || first == '$' {
        return None;
    }
    let mut escaped = false;
    for (offset, ch) in rest.char_indices() {
        if ch == '\n' {
            return None;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '$' {
            if offset == 0 {
                return None;
            }
            let previous = rest[..offset].chars().next_back()?;
            if previous.is_whitespace() {
                return None;
            }
            let next = rest[offset + 1..].chars().next();
            if next.is_some_and(|value| value.is_ascii_digit()) {
                return None;
            }
            return Some((rest[..offset].to_owned(), start + 1 + offset + 1));
        }
    }
    None
}

/// Backslash-escapes ASCII markdown punctuation in rendered math so
/// `pulldown-cmark` never reinterprets `\text{...}` content as links,
/// emphasis or HTML while the private-use markers still identify the span.
fn escape_markdown(rendered: &str) -> String {
    let mut out = String::with_capacity(rendered.len());
    for ch in rendered.chars() {
        if ch.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn emit_inline(out: &mut String, body: &str) {
    let rendered = render(body).replace('\n', " ");
    if rendered.is_empty() {
        out.push(' ');
        return;
    }
    let rendered = escape_markdown(&rendered);
    let _ = write!(out, "{MATH_START}{rendered}{MATH_END}");
}

fn emit_display(out: &mut String, body: &str) {
    let rendered = render(body);
    if rendered.is_empty() {
        return;
    }
    // Standalone display math becomes its own paragraph lines so the
    // markdown renderer emits one styled row per rendered line.
    out.push('\n');
    for line in rendered.lines() {
        let escaped = escape_markdown(line);
        let _ = writeln!(out, "{MATH_START}{escaped}{MATH_END}");
    }
    out.push('\n');
}

/// Byte ranges of display-math spans (`$$...$$` / `\[...\]`) outside
/// code fences and code spans. An unclosed span reaches EOF so streaming
/// never seals half of a multi-line math block.
#[must_use]
pub(super) fn display_math_ranges(source: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut index = 0_usize;
    let mut in_fence: Option<char> = None;
    let mut at_line_start = true;
    while index < source.len() {
        if at_line_start {
            let line_end = source[index..]
                .find('\n')
                .map_or(source.len(), |offset| index + offset + 1);
            let line = &source[index..line_end];
            if in_fence.is_none() && (line.starts_with("    ") || line.starts_with('\t')) {
                index = line_end;
                continue;
            }
            let trimmed = line.trim_start();
            if in_fence.is_none()
                && trimmed.starts_with('[')
                && trimmed.find("]:").is_some_and(|close| close > 1)
            {
                index = line_end;
                continue;
            }
            let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'));
            let run = marker.map_or(0, |c| {
                trimmed.chars().take_while(|current| *current == c).count()
            });
            match in_fence {
                Some(active) => {
                    if marker == Some(active) && run >= 3 && trimmed[run..].trim().is_empty() {
                        in_fence = None;
                    }
                    index = line_end;
                    continue;
                }
                None => {
                    if run >= 3
                        && let Some(c) = marker
                        && !trimmed[run..].contains(c)
                    {
                        in_fence = Some(c);
                        index = line_end;
                        continue;
                    }
                }
            }
            at_line_start = false;
        }
        if in_fence.is_some() {
            let line_end = source[index..]
                .find('\n')
                .map_or(source.len(), |offset| index + offset + 1);
            index = line_end;
            at_line_start = true;
            continue;
        }
        let ch = source[index..].chars().next().unwrap_or_default();
        match ch {
            '\n' => {
                index += 1;
                at_line_start = true;
            }
            ']' if source[index..].starts_with("](") => {
                index = link_destination_end(source, index + 2).unwrap_or(index + 1);
            }
            '<' => {
                index = angle_destination_end(source, index).unwrap_or(index + 1);
            }
            '`' => {
                let run = run_length(&source[index..], '`');
                let after_open = index + run;
                index = find_closing_ticks(&source[after_open..], run)
                    .map_or(after_open, |offset| after_open + offset + run);
            }
            '\\' => match source[index + 1..].chars().next() {
                Some('[') => {
                    let end = source[index + 2..]
                        .find("\\]")
                        .map_or(source.len(), |offset| index + 2 + offset + 2);
                    ranges.push(index..end);
                    index = end;
                }
                Some(next) => index += 1 + next.len_utf8(),
                None => index += 1,
            },
            '$' if source[index..].starts_with("$$") => {
                let end = source[index + 2..]
                    .find("$$")
                    .map_or(source.len(), |offset| index + 2 + offset + 2);
                ranges.push(index..end);
                index = end;
            }
            _ => index += ch.len_utf8(),
        }
    }
    ranges
}

/// Renders one LaTeX math expression as readable Unicode text.
///
/// The renderer covers the common math surface used in assistant answers:
/// Greek symbols, operators/relations/arrows, superscripts, subscripts,
/// fractions, roots, text commands, and matrix/cases environments. Unknown
/// commands degrade to their bare name instead of failing the render.
#[must_use]
pub(super) fn render(source: &str) -> String {
    render_from(source, 0)
}

fn render_from(source: &str, depth: usize) -> String {
    let clean: String = source
        .chars()
        .filter(|ch| !matches!(*ch, MATH_START | MATH_END))
        .collect();
    let mut parser = Parser::new(&clean);
    parser.depth = depth;
    let rendered = parser.parse_until(None);
    normalize(&rendered)
}

const MAX_MATH_DEPTH: usize = 64;

struct Parser {
    chars: Vec<char>,
    position: usize,
    depth: usize,
}

impl Parser {
    fn new(source: &str) -> Self {
        Self {
            chars: source.chars().collect(),
            position: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.position += 1;
        Some(ch)
    }

    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.position += 1;
        }
    }

    fn parse_until(&mut self, stop: Option<char>) -> String {
        if self.depth >= MAX_MATH_DEPTH {
            return self.skip_balanced(stop);
        }
        self.depth += 1;
        let out = self.parse_until_inner(stop);
        self.depth -= 1;
        out
    }

    fn skip_balanced(&mut self, stop: Option<char>) -> String {
        let mut depth = 0_usize;
        while let Some(ch) = self.next() {
            if ch == '\\' {
                let _ = self.next();
                continue;
            }
            match ch {
                '{' => depth += 1,
                '}' => {
                    if depth == 0 {
                        if stop == Some('}') {
                            break;
                        }
                    } else {
                        depth -= 1;
                    }
                }
                '\n' if stop.is_none() => break,
                _ => {}
            }
        }
        String::new()
    }

    fn parse_until_inner(&mut self, stop: Option<char>) -> String {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if Some(ch) == stop {
                self.position += 1;
                break;
            }
            match ch {
                '{' => {
                    self.position += 1;
                    out.push_str(&self.parse_until(Some('}')));
                }
                '}' => {
                    self.position += 1;
                }
                '\\' => {
                    self.position += 1;
                    out.push_str(&self.parse_command());
                }
                '^' | '_' => {
                    self.position += 1;
                    let value = self.parse_argument();
                    out.push_str(&format_script(&value, ch == '^'));
                }
                '&' | '~' => {
                    self.position += 1;
                    out.push(' ');
                }
                ch if ch.is_whitespace() => {
                    self.position += 1;
                    out.push(' ');
                }
                other => {
                    self.position += 1;
                    out.push(map_char(other));
                }
            }
        }
        out
    }

    fn parse_argument(&mut self) -> String {
        self.skip_spaces();
        match self.peek() {
            Some('{') => {
                self.position += 1;
                self.parse_until(Some('}'))
            }
            Some('\\') => {
                self.position += 1;
                self.parse_command()
            }
            Some(_) => {
                let ch = self.next().unwrap_or_default();
                map_char(ch).to_string()
            }
            None => String::new(),
        }
    }

    fn parse_raw_group(&mut self) -> String {
        self.skip_spaces();
        if self.peek() != Some('{') {
            return self.parse_argument();
        }
        self.position += 1;
        let mut depth = 1_usize;
        let mut raw = String::new();
        while let Some(ch) = self.next() {
            match ch {
                '{' => {
                    depth += 1;
                    raw.push(ch);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    raw.push(ch);
                }
                _ => raw.push(ch),
            }
        }
        raw
    }

    fn parse_command(&mut self) -> String {
        if self.depth >= MAX_MATH_DEPTH {
            self.skip_command_token();
            return String::new();
        }
        self.depth += 1;
        let out = self.parse_command_inner();
        self.depth -= 1;
        out
    }

    fn skip_command_token(&mut self) {
        let Some(first) = self.next() else {
            return;
        };
        if first.is_ascii_alphabetic() {
            while self.peek().is_some_and(|ch| ch.is_ascii_alphabetic()) {
                let _ = self.next();
            }
        }
    }

    fn parse_command_inner(&mut self) -> String {
        let Some(first) = self.next() else {
            return String::new();
        };
        if !first.is_ascii_alphabetic() {
            return match first {
                '\\' | ',' | ';' | ':' | '!' | ' ' => " ".to_owned(),
                other => other.to_string(),
            };
        }
        let mut name = String::new();
        name.push(first);
        while self.peek().is_some_and(|ch| ch.is_ascii_alphabetic()) {
            if let Some(ch) = self.next() {
                name.push(ch);
            }
        }
        match name.as_str() {
            "frac" | "dfrac" | "tfrac" => {
                let numerator = self.parse_argument();
                let denominator = self.parse_argument();
                format_fraction(&numerator, &denominator)
            }
            "sqrt" => {
                let index = self.parse_optional_bracket();
                let value = self.parse_argument();
                format_root(&value, index.as_deref())
            }
            "text" | "textrm" | "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt"
            | "operatorname" | "mbox" => {
                let raw = self.parse_raw_group();
                raw.split_whitespace().collect::<Vec<_>>().join(" ")
            }
            "left" | "right" => self.parse_delimiter(),
            "begin" => self.parse_environment(),
            "end" => {
                let _ = self.parse_raw_group();
                String::new()
            }
            "quad" | "qquad" => "  ".to_owned(),
            "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits" => String::new(),
            _ => symbol(&name).map_or_else(|| name.clone(), str::to_owned),
        }
    }

    fn parse_optional_bracket(&mut self) -> Option<String> {
        self.skip_spaces();
        if self.peek() != Some('[') {
            return None;
        }
        self.position += 1;
        let mut depth = 1_usize;
        let mut raw = String::new();
        while let Some(ch) = self.next() {
            match ch {
                '[' => {
                    depth += 1;
                    raw.push(ch);
                }
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    raw.push(ch);
                }
                _ => raw.push(ch),
            }
        }
        Some(normalize(&render_from(&raw, self.depth)))
    }

    fn parse_delimiter(&mut self) -> String {
        self.skip_spaces();
        let Some(ch) = self.next() else {
            return String::new();
        };
        if ch == '\\' {
            let Some(next) = self.next() else {
                return String::new();
            };
            return match next {
                '{' => "{".to_owned(),
                '}' => "}".to_owned(),
                '|' => "‖".to_owned(),
                other => other.to_string(),
            };
        }
        match ch {
            '.' => String::new(),
            '(' | ')' | '[' | ']' | '|' => ch.to_string(),
            other => other.to_string(),
        }
    }

    fn parse_environment(&mut self) -> String {
        let environment = self.parse_raw_group().trim().to_owned();
        let mut stack = vec![environment.clone()];
        let mut raw = String::new();
        while self.position < self.chars.len() {
            if self.chars[self.position..].starts_with(&['\\', 'b', 'e', 'g', 'i', 'n', '{']) {
                self.position += "\\begin".len();
                let nested = self.parse_raw_group();
                if !nested.trim().is_empty() {
                    stack.push(nested.trim().to_owned());
                    raw.push_str("\\begin{");
                    raw.push_str(nested.trim());
                    raw.push('}');
                    continue;
                }
                raw.push_str("\\begin");
                continue;
            }
            if self.chars[self.position..].starts_with(&['\\', 'e', 'n', 'd', '{']) {
                self.position += "\\end".len();
                let ended = self.parse_raw_group();
                let ended = ended.trim();
                if stack.last().is_some_and(|active| active == ended) {
                    stack.pop();
                    if stack.is_empty() {
                        break;
                    }
                }
                raw.push_str("\\end{");
                raw.push_str(ended);
                raw.push('}');
                continue;
            }
            if let Some(ch) = self.next() {
                raw.push(ch);
            }
        }
        render_environment(&environment, &raw, self.depth)
    }
}

fn split_top_level(body: &str, row_break: bool) -> Vec<String> {
    let chars: Vec<char> = body.chars().collect();
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut position = 0_usize;
    let mut env_depth = 0_usize;
    let mut brace_depth = 0_usize;
    while position < chars.len() {
        if chars[position] == '\\' {
            let rest = &chars[position..];
            if rest.starts_with(&['\\', 'b', 'e', 'g', 'i', 'n']) {
                env_depth += 1;
            } else if rest.starts_with(&['\\', 'e', 'n', 'd']) {
                env_depth = env_depth.saturating_sub(1);
            }
            if row_break && env_depth == 0 && brace_depth == 0 && rest.starts_with(&['\\', '\\']) {
                parts.push(std::mem::take(&mut current));
                position += 2;
                continue;
            }
            current.push(chars[position]);
            if let Some(next) = chars.get(position + 1) {
                current.push(*next);
                position += 2;
            } else {
                position += 1;
            }
            continue;
        }
        let ch = chars[position];
        if !row_break && ch == '&' && env_depth == 0 && brace_depth == 0 {
            parts.push(std::mem::take(&mut current));
            position += 1;
            continue;
        }
        match ch {
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }
        current.push(ch);
        position += 1;
    }
    parts.push(current);
    parts
}

fn render_environment(environment: &str, body: &str, base_depth: usize) -> String {
    let rows: Vec<Vec<String>> = split_top_level(body, true)
        .into_iter()
        .map(|row| {
            split_top_level(&row, false)
                .into_iter()
                .map(|cell| normalize(&render_from(&cell, base_depth)))
                .collect()
        })
        .filter(|row: &Vec<String>| row.iter().any(|cell| !cell.is_empty()))
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1);
    match environment {
        "cases" | "cases*" => rows
            .iter()
            .map(|row| {
                let value = row.first().cloned().unwrap_or_default();
                let condition = row.get(1).cloned().unwrap_or_default();
                if condition.is_empty() {
                    value
                } else {
                    format!("{value} if {condition}")
                }
            })
            .collect::<Vec<_>>()
            .join("; "),
        "pmatrix" => wrap_rows(&rows, columns, '(', ')'),
        "bmatrix" => wrap_rows(&rows, columns, '[', ']'),
        "Bmatrix" => wrap_rows(&rows, columns, '{', '}'),
        "vmatrix" => wrap_rows(&rows, columns, '|', '|'),
        "Vmatrix" => wrap_rows(&rows, columns, '‖', '‖'),
        _ => rows
            .iter()
            .map(|row| row.join(" │ "))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn wrap_rows(rows: &[Vec<String>], columns: usize, left: char, right: char) -> String {
    let width = |text: &str| unicode_width::UnicodeWidthStr::width(text);
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .map(|row| row.get(column).map_or(0, |cell| width(cell)))
                .max()
                .unwrap_or(0)
        })
        .collect();
    rows.iter()
        .map(|row| {
            let cells: Vec<String> = widths
                .iter()
                .enumerate()
                .map(|(column, column_width)| {
                    let cell = row.get(column).cloned().unwrap_or_default();
                    let pad = column_width.saturating_sub(width(&cell));
                    format!("{cell}{}", " ".repeat(pad))
                })
                .collect();
            format!("{left} {} {right}", cells.join(" │ "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[expect(
    clippy::too_many_lines,
    reason = "the symbol table is one flat lookup matching command names to Unicode glyphs"
)]
fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ϵ",
        "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "vartheta" => "ϑ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "varpi" => "ϖ",
        "rho" => "ρ",
        "varrho" => "ϱ",
        "sigma" => "σ",
        "varsigma" => "ς",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "ϕ",
        "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "ast" => "∗",
        "star" => "⋆",
        "circ" => "∘",
        "bullet" => "•",
        "oplus" => "⊕",
        "ominus" => "⊖",
        "otimes" => "⊗",
        "oslash" => "⊘",
        "odot" => "⊙",
        "cap" => "∩",
        "cup" => "∪",
        "bigcap" => "⋂",
        "bigcup" => "⋃",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "neg" | "lnot" => "¬",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "supset" => "⊃",
        "subseteq" => "⊆",
        "supseteq" => "⊇",
        "setminus" => "∖",
        "emptyset" | "varnothing" => "∅",
        "le" | "leq" | "leqslant" => "≤",
        "ge" | "geq" | "geqslant" => "≥",
        "ne" | "neq" => "≠",
        "equiv" => "≡",
        "approx" => "≈",
        "sim" | "simeq" => "≃",
        "cong" => "≅",
        "propto" => "∝",
        "parallel" => "∥",
        "perp" | "bot" => "⊥",
        "to" | "rightarrow" => "→",
        "longrightarrow" => "⟶",
        "leftarrow" | "gets" => "←",
        "longleftarrow" => "⟵",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Longrightarrow" => "⟹",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" | "longmapsto" => "↦",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "nearrow" => "↗",
        "searrow" => "↘",
        "swarrow" => "↙",
        "nwarrow" => "↖",
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "angle" => "∠",
        "therefore" => "∴",
        "because" => "∵",
        "prime" => "′",
        "hbar" => "ℏ",
        "ell" => "ℓ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "top" => "⊤",
        "triangle" => "△",
        "square" => "□",
        "checkmark" => "✓",
        _ => return None,
    })
}

const fn map_char(ch: char) -> char {
    match ch {
        '-' => '−',
        '*' => '∗',
        '\'' => '′',
        other => other,
    }
}

fn format_script(value: &str, superscript: bool) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    let mapped = value
        .chars()
        .map(|ch| {
            if superscript {
                superscript_char(ch)
            } else {
                subscript_char(ch)
            }
        })
        .collect::<Option<String>>();
    if let Some(mapped) = mapped {
        return mapped;
    }
    let prefix = if superscript { '^' } else { '_' };
    if value.chars().count() == 1 {
        format!("{prefix}{value}")
    } else {
        format!("{prefix}({value})")
    }
}

const fn superscript_char(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' | '−' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        'n' => 'ⁿ',
        'i' => 'ⁱ',
        _ => return None,
    })
}

const fn subscript_char(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' | '−' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        'a' => 'ₐ',
        'e' => 'ₑ',
        'h' => 'ₕ',
        'i' => 'ᵢ',
        'j' => 'ⱼ',
        'k' => 'ₖ',
        'l' => 'ₗ',
        'm' => 'ₘ',
        'n' => 'ₙ',
        'o' => 'ₒ',
        'p' => 'ₚ',
        'r' => 'ᵣ',
        's' => 'ₛ',
        't' => 'ₜ',
        'u' => 'ᵤ',
        'v' => 'ᵥ',
        'x' => 'ₓ',
        _ => return None,
    })
}

fn format_fraction(numerator: &str, denominator: &str) -> String {
    let numerator = numerator.trim();
    let denominator = denominator.trim();
    let simple_numerator = !numerator.is_empty()
        && numerator
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '∞'));
    let simple_denominator = !denominator.is_empty()
        && (denominator.chars().count() == 1
            || denominator
                .chars()
                .all(|ch| ch.is_numeric() || matches!(ch, '.' | '∞')));
    let numerator = if simple_numerator {
        numerator.to_owned()
    } else {
        format!("({numerator})")
    };
    let denominator = if simple_denominator {
        denominator.to_owned()
    } else {
        format!("({denominator})")
    };
    format!("{numerator}/{denominator}")
}

fn format_root(value: &str, index: Option<&str>) -> String {
    let value = value.trim();
    let body = if value.chars().all(|ch| ch.is_alphanumeric() || ch == '.') {
        value.to_owned()
    } else {
        format!("({value})")
    };
    match index {
        Some("3") => format!("∛{body}"),
        Some("4") => format!("∜{body}"),
        Some(index) if !index.is_empty() => {
            let simple = index.chars().all(|ch| ch.is_alphanumeric() || ch == '.');
            let index = if simple {
                index.to_owned()
            } else {
                format!("({index})")
            };
            format!("{index}√{body}")
        }
        _ => format!("√{body}"),
    }
}

fn normalize(value: &str) -> String {
    let mut lines: Vec<String> = value
        .split('\n')
        .map(|line| {
            let mut out = String::with_capacity(line.len());
            let mut space = false;
            for ch in line.chars() {
                if ch.is_whitespace() {
                    space = true;
                    continue;
                }
                if space && !out.is_empty() {
                    out.push(' ');
                }
                space = false;
                out.push(ch);
            }
            out
        })
        .collect();
    while lines.first().is_some_and(String::is_empty) {
        lines.remove(0);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// Removes math markers from a text fragment (table cells keep plain text).
pub(super) fn strip_markers(text: &str) -> String {
    text.chars()
        .filter(|ch| !matches!(*ch, MATH_START | MATH_END))
        .collect()
}
