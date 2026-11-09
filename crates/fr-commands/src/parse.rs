// Rust guideline compliant 2026-11-09
//! The command-line parser (the dsh `parseCommand` regex, hand-rolled).
//!
//! The leading slash must sit at byte zero; the name is lowercase ASCII
//! `[a-z][a-z0-9_-]*`; the name must be followed by end-of-input or one
//! of tab, newline, carriage return, or space (lookahead, not consumed).
//! The raw input is the exact remainder, separator whitespace included.

use crate::types::ParsedCommand;

/// Parses one line into a command, or `None` when the line is not a
/// command (a parse miss logs nothing).
#[must_use]
pub fn parse_command(line: &str) -> Option<ParsedCommand> {
    let rest = line.strip_prefix('/')?;
    let first = rest.chars().next()?;
    if !first.is_ascii_lowercase() {
        return None;
    }
    let mut end = first.len_utf8();
    for (index, ch) in rest.char_indices().skip(1) {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-' {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    let tail = &rest[end..];
    if let Some(next) = tail.chars().next()
        && !matches!(next, '\t' | '\n' | '\r' | ' ')
    {
        return None;
    }
    Some(ParsedCommand {
        name: rest[..end].to_owned(),
        raw_input: tail.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::parse_command;

    #[test]
    fn preserves_the_raw_remainder_verbatim() {
        let parsed = parse_command("/goal create the thing").expect("command");
        assert_eq!(parsed.name, "goal");
        assert_eq!(parsed.raw_input, " create the thing");
        let parsed = parse_command("/goal  two spaces").expect("command");
        assert_eq!(
            parsed.raw_input, "  two spaces",
            "rawInput is never normalized"
        );
        let parsed = parse_command("/goal").expect("bare command");
        assert_eq!(parsed.raw_input, "");
        let parsed = parse_command("/goal\ncreate").expect("newline boundary");
        assert_eq!(parsed.raw_input, "\ncreate");
        let parsed = parse_command("/goal_name-2\t x ").expect("mixed whitespace");
        assert_eq!(parsed.name, "goal_name-2");
        assert_eq!(parsed.raw_input, "\t x ");
    }

    #[test]
    fn rejects_non_command_boundaries() {
        for line in [
            "goal",
            " /goal",
            "/",
            "/Goal",
            "/goal/path",
            "/goal🔥",
            "/1bad",
            "please /compact the logs",
        ] {
            assert!(parse_command(line).is_none(), "{line}");
        }
    }
}
