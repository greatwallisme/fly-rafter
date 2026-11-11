//! Title text normalization and UTF-8-safe truncation (the dsh
//! `session-title/src/normalize.ts` 1:1 port; every diagnostic and rule
//! verbatim).

/// Reject an invalid public text limit (the dsh
/// `assertPositiveInteger` diagnostic verbatim).
///
/// # Errors
///
/// Returns the dsh refusal when the limit is not a positive integer.
pub fn assert_positive_integer(name: &str, value: i64) -> Result<u64, String> {
    if value <= 0 {
        return Err(format!("{name} must be a positive integer"));
    }
    u64::try_from(value).map_err(|_error| format!("{name} must be a positive integer"))
}

/// Remove operating-system-command escape sequences, including
/// unterminated tails (the dsh `OSC_SEQUENCE`).
///
/// The peekable iterator is advanced inside the loop body, so the
/// clippy for-loop suggestion does not apply here.
#[allow(
    clippy::while_let_on_iterator,
    reason = "the peekable iterator is consumed inside the loop body"
)]
fn strip_osc(input: &str) -> String {
    // (?:\u001B\]|\u009D)(?:(?!\u0007|\u001B\\)[\s\S])*(?:\u0007|\u001B\\|$)
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1B}' && chars.peek() == Some(&']') {
            chars.next();
            consume_osc_body(&mut chars);
        } else if ch == '\u{9D}' {
            consume_osc_body(&mut chars);
        } else {
            output.push(ch);
        }
    }
    output
}

/// Consumes an OSC body up to BEL, ST, or end of input; the terminator is
/// consumed too, an unterminated tail consumes to the end (the dsh `|`
/// `$` alternation).
fn consume_osc_body(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    let mut previous = '\0';
    for ch in chars.by_ref() {
        if ch == '\u{7}' {
            return;
        }
        if previous == '\u{1B}' && ch == '\\' {
            return;
        }
        previous = ch;
    }
}

/// Remove control-sequence-introducer escapes such as SGR color codes
/// (the dsh `CSI_SEQUENCE`: `(?:\u001B\[|\u009B)[0-?]*[ -/]*[@-~]`).
/// A failed match leaves the scanned bytes verbatim and the scan resumes
/// after the introducer character, exactly as the regex engine does.
fn strip_csi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = input[index..].chars().next().expect("char boundary scan");
        let introducer_len = if ch == '\u{9B}' {
            ch.len_utf8()
        } else if ch == '\u{1B}' && bytes.get(index + 1) == Some(&b'[') {
            2
        } else {
            output.push(ch);
            index += ch.len_utf8();
            continue;
        };
        let body_start = index + introducer_len;
        let mut cursor = body_start;
        while matches!(bytes.get(cursor), Some(byte) if (0x30..=0x3F).contains(byte)) {
            cursor += 1;
        }
        while matches!(bytes.get(cursor), Some(byte) if (0x20..=0x2F).contains(byte)) {
            cursor += 1;
        }
        let matched = matches!(bytes.get(cursor), Some(byte) if (0x40..=0x7E).contains(byte));
        if matched {
            index = cursor + 1;
        } else {
            // No final byte: the introducer stays verbatim and the scan
            // resumes one character forward (regex replace semantics: a
            // failed match advances past the introducer only).
            output.push_str(&input[index..body_start]);
            index = body_start;
        }
    }
    output
}

/// Remove remaining two-byte ESC control sequences (the dsh
/// `ESC_SEQUENCE`: `\u001B[@-_]`).
fn strip_esc(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1B}' && matches!(chars.peek(), Some(next) if ('@'..='_').contains(next)) {
            chars.next();
        } else {
            output.push(ch);
        }
    }
    output
}

/// Whether one character is a non-whitespace C0/C1 control character (the
/// dsh `CONTROL_CHARACTER`: `[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]`).
fn is_control(ch: char) -> bool {
    matches!(u32::from(ch), 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F | 0x7F..=0x9F)
}

/// Whether one character is a directional or invisible control that can
/// make a displayed title deceptive (the dsh `DIRECTIONAL_CONTROL`).
fn is_directional_control(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x200B | 0x200E | 0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
    )
}

/// Remove controls and produce one trimmed, whitespace-normalized line
/// (the dsh `cleanTitleText`).
#[must_use]
pub fn clean_title_text(input: &str) -> String {
    let stripped = strip_osc(input);
    let stripped = strip_csi(&stripped);
    let stripped = strip_esc(&stripped);
    let mut output = String::with_capacity(stripped.len());
    let mut in_whitespace = false;
    for ch in stripped.chars() {
        if is_control(ch) || is_directional_control(ch) {
            continue;
        }
        if ch.is_whitespace() {
            if !in_whitespace && !output.is_empty() {
                output.push(' ');
            }
            in_whitespace = true;
        } else {
            output.push(ch);
            in_whitespace = false;
        }
    }
    output.trim_end().to_owned()
}

/// Truncate a string to a UTF-8 byte budget without splitting a Unicode
/// code point (the dsh `truncateTitleUtf8`).
///
/// # Errors
///
/// Returns the dsh refusal when the budget is not a positive integer.
pub fn truncate_title_utf8(input: &str, max_bytes: i64) -> Result<String, String> {
    let max_bytes = assert_positive_integer("maxBytes", max_bytes)?;
    if input.len() <= usize::try_from(max_bytes).unwrap_or(usize::MAX) {
        return Ok(input.to_owned());
    }
    let budget = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let mut used = 0usize;
    let mut output = String::new();
    for character in input.chars() {
        let mut buffer = [0u8; 4];
        let bytes = character.encode_utf8(&mut buffer).len();
        if used + bytes > budget {
            break;
        }
        output.push(character);
        used += bytes;
    }
    Ok(output)
}

/// Normalize one accepted session title and enforce its UTF-8 byte budget
/// (the dsh `normalizeSessionTitle`).
///
/// # Errors
///
/// Returns the dsh refusal when the budget is not a positive integer.
pub fn normalize_session_title(input: &str, max_bytes: i64) -> Result<String, String> {
    let truncated = truncate_title_utf8(&clean_title_text(input), max_bytes)?;
    Ok(truncated.trim_end().to_owned())
}

/// Derive the deterministic first-prompt fallback (the dsh
/// `fallbackSessionTitle`): the leading whitespace-delimited words within
/// both caps.
///
/// # Errors
///
/// Returns the dsh refusal when the word cap is not a positive integer.
pub fn fallback_session_title(
    input: &str,
    max_words: i64,
    max_bytes: i64,
) -> Result<String, String> {
    let max_words = assert_positive_integer("maxWords", max_words)?;
    let cleaned = clean_title_text(input);
    let words: Vec<&str> = cleaned
        .split(' ')
        .filter(|word| !word.is_empty())
        .take(usize::try_from(max_words).unwrap_or(usize::MAX))
        .collect();
    let truncated = truncate_title_utf8(&words.join(" "), max_bytes)?;
    Ok(truncated.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The strip classes and the caps: OSC (terminated, C1 form, and the
    // unterminated tail), CSI (terminated, C1 form, and the verbatim
    // no-final resume), ESC two-byte sequences, C0/C1 controls,
    // directional invisibles, whitespace folding, codepoint-safe
    // truncation, and the positive-limit refusals.
    #[test]
    fn normalize_strips_controls_and_caps_bytes() {
        assert_eq!(clean_title_text("\u{1b}]0;title\u{7}Fix"), "Fix");
        assert_eq!(clean_title_text("\u{9d}2;q\u{1b}\\Tail"), "Tail");
        assert_eq!(clean_title_text("\u{1b}]0;runaway"), "");
        assert_eq!(clean_title_text("\u{1b}[31mRed\u{1b}[0m"), "Red");
        assert_eq!(clean_title_text("\u{9b}31mC1"), "C1");
        // No final byte: a failed match advances past the introducer only,
        // then the later ESC pass consumes the bare ESC-[ pair.
        assert_eq!(clean_title_text("\u{1b}[31"), "31");
        assert_eq!(clean_title_text("\u{1b}MBody"), "Body");
        assert_eq!(clean_title_text("a\u{0}b\u{7f}\u{9f}c"), "abc");
        assert_eq!(clean_title_text("a\t\n b"), "a b");
        assert_eq!(clean_title_text("  spaced   out  "), "spaced out");
        assert_eq!(
            clean_title_text("a\u{200b}\u{200e}\u{202a}b\u{feff}c\u{2066}d"),
            "abcd"
        );
        assert_eq!(
            normalize_session_title("abc 中", 5).expect("truncate fits"),
            "abc"
        );
        assert_eq!(normalize_session_title("aé中", 3).expect("codepoint"), "aé");
        assert_eq!(
            normalize_session_title("ab", 0),
            Err("maxBytes must be a positive integer".to_owned())
        );
    }

    // The deterministic fallback takes the leading whitespace-delimited
    // words after the strip, then the byte cap, whichever bites first.
    #[test]
    fn fallback_takes_leading_words_within_both_caps() {
        assert_eq!(
            fallback_session_title("one two three four", 2, 40).expect("words"),
            "one two"
        );
        assert_eq!(
            fallback_session_title("one two three", 5, 7).expect("bytes"),
            "one two"
        );
        assert_eq!(
            fallback_session_title("\u{1b}[1mBold start\u{1b}[0m rest", 2, 40).expect("strip"),
            "Bold start"
        );
        assert_eq!(
            fallback_session_title("one", 0, 40),
            Err("maxWords must be a positive integer".to_owned())
        );
    }
}
