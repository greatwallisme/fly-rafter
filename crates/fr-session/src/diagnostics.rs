//! Stderr-safety helpers for untrusted text (session ids read from stored
//! headers, plugin-supplied names).
//!
//! A session id read from a stored header is attacker-controllable when the
//! sessions root is shared or a log is hand-placed: interpolated verbatim
//! into a diagnostic line it can carry terminal-escape sequences and
//! rewrite the operator's terminal (CWE-117 log injection). Diagnostics that
//! echo such an id run it through [`safe_for_stderr`] first.

/// Renders one untrusted string for a single-line stderr diagnostic:
/// every control character (C0, DEL, C1) becomes its `\u{..}` escape, so
/// the result carries no line break and no escape sequence.
#[must_use]
pub fn safe_for_stderr(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
        } else {
            out.push(character);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::safe_for_stderr;

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(safe_for_stderr("plain-id"), "plain-id");
        // A terminal-title escape sequence cannot survive.
        assert_eq!(
            safe_for_stderr("x\u{1b}]0;pwned\u{7}"),
            "x\\u{1b}]0;pwned\\u{7}"
        );
        // A newline cannot break the diagnostic onto a second line.
        assert_eq!(safe_for_stderr("a\nb"), "a\\u{a}b");
    }
}
