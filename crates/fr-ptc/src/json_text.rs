// Rust guideline compliant 2026-11-07
//! JSON string byte accounting without materializing the escaped form.
//!
//! A 1:1 port of dsh `ptc-runtime-node/src/output-json.ts`
//! (`jsonStringBytesUpTo` at lines 66-83, `truncateJsonStringBytes` at
//! lines 133-148, and the per-character cost table at lines 51-64).
//!
//! The cost model counts what `JSON.stringify` would emit *including
//! the surrounding quotes*: a two-code-unit surrogate pair costs four
//! bytes (two 16-bit hex escapes), `"` and `\` cost two, control
//! characters cost two for the named short escapes (`\b \t \n \f \r`)
//! and six for the long hex form, and every other code point costs its
//! UTF-8 byte length.

/// The serialized cost of one complete Unicode code point inside JSON
/// quotes (dsh `serializedCharacterBytes`, output-json.ts lines 51-64).
fn code_point_bytes(text: &str, index: usize) -> Option<(u64, usize)> {
    let rest = text.get(index..)?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !first.is_ascii() {
        let code = u32::from(first);
        if (0xd800..=0xdbff).contains(&code) {
            // A high surrogate: pairs with a following low surrogate
            // into one four-byte double escape; an unpaired high
            // surrogate falls through to the lone-surrogate rule.
            if let Some(second) = chars.next() {
                let low = u32::from(second);
                if (0xdc00..=0xdfff).contains(&low) {
                    return Some((4, first.len_utf8() + second.len_utf8()));
                }
            }
            return Some((6, first.len_utf8()));
        }
        if (0xdc00..=0xdfff).contains(&code) {
            // Lone low surrogate.
            return Some((6, first.len_utf8()));
        }
        // Any other non-ASCII scalar: its UTF-8 byte length (Rust
        // `char` is already a validated scalar, so no surrogate state
        // can occur here; the branches above exist only to price the
        // dsh JavaScript string-model costs for parity).
        return Some(((first.len_utf8() as u64), first.len_utf8()));
    }
    match first {
        '"' | '\\' | '\u{8}' | '\t' | '\n' | '\u{c}' | '\r' => Some((2, 1)),
        _ if (first as u32) < 0x20 => Some((6, 1)),
        _ => Some((1, 1)),
    }
}

/// Measures one string's JSON serialization without materializing it
/// (dsh `jsonStringBytesUpTo`): the count includes both quotes.
///
/// Returns `None` as soon as the running total crosses `max_bytes`.
#[must_use]
pub fn json_string_bytes_up_to(text: &str, max_bytes: u64) -> Option<u64> {
    if max_bytes < 2 {
        return None;
    }
    let mut bytes = 2_u64;
    let mut index = 0_usize;
    while index < text.len() {
        let (cost, width) = code_point_bytes(text, index)?;
        bytes = bytes.checked_add(cost)?;
        if bytes > max_bytes {
            return None;
        }
        index += width;
    }
    Some(bytes)
}

/// The longest code-point-aligned prefix whose JSON serialization,
/// including its surrounding quotes, fits `max_bytes` (dsh
/// `truncateJsonStringBytes`, output-json.ts lines 133-148).
#[must_use]
pub fn truncate_json_string_bytes(text: &str, max_bytes: u64) -> String {
    if max_bytes < 2 {
        return String::new();
    }
    let mut bytes = 2_u64;
    let mut end = 0_usize;
    let mut index = 0_usize;
    while index < text.len() {
        let Some((cost, width)) = code_point_bytes(text, index) else {
            break;
        };
        if bytes + cost > max_bytes {
            break;
        }
        bytes += cost;
        end = index + width;
        index += width;
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_plain_and_escaped_text() {
        // Empty string: two quote bytes.
        assert_eq!(json_string_bytes_up_to("", 2), Some(2));
        // "abc" -> 5 bytes.
        assert_eq!(json_string_bytes_up_to("abc", 5), Some(5));
        assert_eq!(json_string_bytes_up_to("abc", 4), None);
        // Quotes and backslashes cost two each.
        assert_eq!(json_string_bytes_up_to("a\"b\\c", 9), Some(9));
        // Named short escapes cost two.
        assert_eq!(json_string_bytes_up_to("a\nb", 6), Some(6));
        // Other control characters cost six (\u00XX).
        assert_eq!(json_string_bytes_up_to("a\u{1}b", 10), Some(10));
        assert_eq!(json_string_bytes_up_to("a\u{1}b", 9), None);
        // Non-ASCII scalars cost their UTF-8 width.
        assert_eq!(json_string_bytes_up_to("é", 4), Some(4));
        assert_eq!(json_string_bytes_up_to("€", 5), Some(5));
        // Below the two-quote floor.
        assert_eq!(json_string_bytes_up_to("a", 1), None);
    }

    #[test]
    fn truncates_at_code_point_boundaries() {
        assert_eq!(truncate_json_string_bytes("abcdef", 2), "");
        assert_eq!(truncate_json_string_bytes("abcdef", 5), "abc");
        // The fitting prefix of an exact fit is the whole string.
        assert_eq!(truncate_json_string_bytes("abc", 5), "abc");
        // Multi-byte code points never split; é costs two UTF-8 bytes,
        // so six bytes hold the quotes plus two of them.
        assert_eq!(truncate_json_string_bytes("ééé", 6), "éé");
        assert_eq!(truncate_json_string_bytes("ééé", 5), "é");
        // An escaped quote costs two bytes, so a four-byte budget
        // holds the quotes plus one plain character only.
        assert_eq!(truncate_json_string_bytes("a\"bc", 4), "a");
        assert_eq!(truncate_json_string_bytes("a\"bc", 5), "a\"");
        // Below the floor: empty.
        assert_eq!(truncate_json_string_bytes("abc", 1), "");
    }
}
