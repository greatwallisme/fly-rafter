// Rust guideline compliant 2026-11-09
//! The render layer: the ported markdown and diff projections plus the
//! Fly Rafter band-stack renderer (added with the model module).

pub mod diff;
mod latex;
pub mod markdown;
mod mermaid;

/// Expands tabs to the next 8-column stop and drops C0/C1 control
/// characters so untrusted model/tool text can never write raw cursor or
/// escape controls into a ratatui cell (`CrosstermBackend` prints cell
/// symbols verbatim; a `\t` cell makes the terminal jump to a tab stop and
/// the rest of the frame lands on wrong cells, wrapping tool backgrounds
/// past the right edge and leaving stale colour residue).
fn sanitize_into(out: &mut String, text: &str, column: &mut usize, keep_newlines: bool) {
    for ch in text.chars() {
        match ch {
            '\n' if keep_newlines => {
                out.push('\n');
                *column = 0;
            }
            '\t' => {
                let spaces = 8 - (*column % 8);
                for _ in 0..spaces {
                    out.push(' ');
                }
                *column += spaces;
            }
            ch if ch.is_control() => {}
            ch => {
                out.push(ch);
                *column += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            }
        }
    }
}

/// Sanitizes multi-line text (markdown sources, stream tails): tabs expand
/// at 8-column stops and newlines survive; every other control byte drops.
#[must_use]
pub(crate) fn sanitize_multiline_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut column = 0_usize;
    sanitize_into(&mut out, text, &mut column, true);
    out
}

/// Sanitizes one already-styled line in place, tracking the column across
/// spans so a tab after mixed-width spans lands on the right stop.
pub(crate) fn sanitize_styled_line(line: &mut ratatui::text::Line<'static>) {
    let mut column = 0_usize;
    let mut spans = Vec::with_capacity(line.spans.len());
    for span in line.spans.drain(..) {
        let mut text = String::with_capacity(span.content.len());
        let mut cursor = column;
        sanitize_into(&mut text, &span.content, &mut cursor, false);
        column = cursor;
        spans.push(ratatui::text::Span::styled(text, span.style));
    }
    line.spans = spans;
}

/// Sanitizes every rendered line in place (tool bodies, notices, command
/// rows and the remaining block renderers).
pub(crate) fn sanitize_styled_lines(lines: &mut [ratatui::text::Line<'static>]) {
    for line in lines {
        sanitize_styled_line(line);
    }
}

#[cfg(test)]
mod markdown_tests;

#[cfg(test)]
mod math_and_mermaid_tests;
