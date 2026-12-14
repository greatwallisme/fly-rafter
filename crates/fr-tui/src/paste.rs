// Rust guideline compliant 2026-12-14
//! Large-paste folding for the TUI editor (IN-08).
//!
//! Pastes larger than ten lines or one thousand characters are stored in the
//! model's paste registry behind an atomic marker such as
//! `[paste #1 +50 lines]`. The editor displays and edits the short marker,
//! while submission expands it back to the original text. Cursor movement,
//! layout and display width see a marker as one unit (except when a narrow
//! terminal must split it visually), so a large paste never costs a full
//! re-wrap on every frame.

use std::collections::BTreeMap;

/// A paste with more than this many lines folds into a marker.
pub const FOLD_LINE_THRESHOLD: usize = 10;
/// A single-line paste with more than this many characters folds too.
pub const FOLD_CHAR_THRESHOLD: usize = 1000;

/// Normalizes pasted text: CRLF/CR become LF, tabs become four spaces,
/// and control characters other than newlines are dropped.
#[must_use]
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            other if other.is_control() => {}
            other => out.push(other),
        }
    }
    out
}

/// Whether `text` is large enough to fold behind a paste marker.
#[must_use]
pub fn should_fold(text: &str) -> bool {
    text.split('\n').count() > FOLD_LINE_THRESHOLD || text.chars().count() > FOLD_CHAR_THRESHOLD
}

/// Builds the marker text for paste `id` holding `text`.
#[must_use]
pub fn marker_text(id: u32, text: &str) -> String {
    let lines = text.split('\n').count();
    if lines > FOLD_LINE_THRESHOLD {
        format!("[paste #{id} +{lines} lines]")
    } else {
        format!("[paste #{id} {} chars]", text.chars().count())
    }
}

/// Parses a marker beginning exactly at byte `start`; returns `(end, id)`.
fn parse_marker_at(text: &str, start: usize) -> Option<(usize, u32)> {
    let rest = text.get(start..)?.strip_prefix("[paste #")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let id: u32 = rest[..digits].parse().ok()?;
    let suffix = rest[digits..].strip_prefix(' ')?;
    let body_len = if let Some(after_plus) = suffix.strip_prefix('+') {
        let count = after_plus.bytes().take_while(u8::is_ascii_digit).count();
        if count == 0 {
            return None;
        }
        after_plus[count..].strip_prefix(" lines]")?;
        1 + count + " lines]".len()
    } else {
        let count = suffix.bytes().take_while(u8::is_ascii_digit).count();
        if count == 0 {
            return None;
        }
        suffix[count..].strip_prefix(" chars]")?;
        count + " chars]".len()
    };
    let marker_len = "[paste #".len() + digits + 1 + body_len;
    Some((start + marker_len, id))
}

/// Every syntactically valid paste marker span in `text` as `(start, end, id)`.
#[must_use]
pub fn marker_spans(text: &str) -> Vec<(usize, usize, u32)> {
    let mut spans = Vec::new();
    let mut search = 0_usize;
    while let Some(offset) = text[search..].find("[paste #") {
        let start = search + offset;
        if let Some((end, id)) = parse_marker_at(text, start) {
            spans.push((start, end, id));
            search = end;
        } else {
            search = start + 1;
        }
    }
    spans
}

/// The marker spanning or ending at `caret` (`start < caret <= end`).
#[must_use]
pub fn marker_before(text: &str, caret: usize) -> Option<(usize, usize)> {
    marker_spans(text)
        .into_iter()
        .find(|&(start, end, _)| start < caret && caret <= end)
        .map(|(start, end, _)| (start, end))
}

/// The marker spanning or starting at `caret` (`start <= caret < end`).
#[must_use]
pub fn marker_after(text: &str, caret: usize) -> Option<(usize, usize)> {
    marker_spans(text)
        .into_iter()
        .find(|&(start, end, _)| start <= caret && caret < end)
        .map(|(start, end, _)| (start, end))
}

/// Whether a text segment is exactly one paste marker.
#[must_use]
pub fn is_marker(text: &str) -> bool {
    matches!(marker_spans(text).as_slice(), [(start, end, _)] if *start == 0 && *end == text.len())
}

/// Expands every marker whose id exists in `pastes` with its stored text.
#[must_use]
pub fn expand(text: &str, pastes: &BTreeMap<u32, String>) -> String {
    let spans = marker_spans(text);
    if spans.is_empty() || pastes.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0_usize;
    for (start, end, id) in spans {
        if start < cursor {
            continue;
        }
        out.push_str(&text[cursor..start]);
        match pastes.get(&id) {
            Some(content) => out.push_str(content),
            None => out.push_str(&text[start..end]),
        }
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::{expand, marker_spans, marker_text, normalize, should_fold};
    use std::collections::BTreeMap;

    #[test]
    fn markers_parse_both_forms() {
        let text = "a [paste #1 +12 lines] b [paste #2 1500 chars]";
        let spans = marker_spans(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(&text[spans[0].0..spans[0].1], "[paste #1 +12 lines]");
        assert_eq!(spans[0].2, 1);
        assert_eq!(&text[spans[1].0..spans[1].1], "[paste #2 1500 chars]");
        assert_eq!(spans[1].2, 2);
    }

    #[test]
    fn folding_thresholds_and_normalization() {
        assert!(!should_fold("short"));
        assert!(should_fold(&"x".repeat(1001)));
        assert!(should_fold(&"a\n".repeat(11)));
        let long = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven";
        assert_eq!(marker_text(3, long), "[paste #3 +11 lines]");
        assert_eq!(marker_text(4, &"y".repeat(1001)), "[paste #4 1001 chars]");
        assert_eq!(normalize("a\r\nb\rc\td\u{1}"), "a\nb\nc    d");
    }

    #[test]
    fn expansion_restores_registered_markers_only() {
        let mut pastes = BTreeMap::new();
        pastes.insert(1, "one\ntwo".to_owned());
        let text = "pre [paste #1 +2 lines] mid [paste #9 +2 lines] post";
        assert_eq!(
            expand(text, &pastes),
            "pre one\ntwo mid [paste #9 +2 lines] post"
        );
    }
}
