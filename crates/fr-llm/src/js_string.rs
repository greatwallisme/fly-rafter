//! JavaScript string-semantics counterparts (UTF-16 code units and the
//! ECMAScript `trim` set).
//!
//! The reference implementations the providers port are TypeScript, so every
//! length check, slice, and trim in them operates on JavaScript string
//! semantics — not on Rust's. Two differences matter:
//!
//! * `String.prototype.length` and `slice` count **UTF-16 code units**: an
//!   astral-plane character occupies two. Rust `str::chars` counts scalar
//!   values, so a `chars().count()` cap admits twice the provider-side limit.
//! * `String.prototype.trim` strips ECMAScript `WhiteSpace ∪ LineTerminator`,
//!   which includes U+FEFF but excludes U+0085 and U+180E; Rust
//!   `char::is_whitespace` strips Unicode `White_Space`, which is the opposite
//!   on both counts.
//!
//! One difference stays unrepresentable: a JS `slice` may end between the two
//! halves of a surrogate pair, and the resulting lone surrogate has no Rust
//! `String` encoding. [`slice_to_utf16_len`] therefore stops at a whole
//! character, keeping at most `max_len` code units (one fewer only when a pair
//! straddles the cap). The alternative — `from_utf16_lossy` — would replace a
//! character the caller never lost with U+FFFD, which is worse for both
//! display text and tool-call ids.

use std::borrow::Cow;

/// The number of UTF-16 code units in `text` (JavaScript `text.length`).
#[must_use]
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// Whether `character` belongs to ECMAScript's `WhiteSpace ∪ LineTerminator`
/// set (ECMA-262 §12.2 and §12.3), the set `String.prototype.trim` strips.
#[must_use]
pub const fn is_ecmascript_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// Strips leading and trailing ECMAScript whitespace (JavaScript
/// `text.trim()`).
#[must_use]
pub fn trim_ecmascript(text: &str) -> &str {
    text.trim_matches(is_ecmascript_whitespace)
}

/// The longest whole-character prefix of `text` holding at most `max_len`
/// UTF-16 code units (JavaScript `text.slice(0, max_len)`, minus the lone
/// surrogate a mid-pair cut would produce — see the module docs).
#[must_use]
pub fn slice_to_utf16_len(text: &str, max_len: usize) -> &str {
    let mut units = 0usize;
    for (index, character) in text.char_indices() {
        if units + character.len_utf16() > max_len {
            return &text[..index];
        }
        units += character.len_utf16();
    }
    text
}

/// Replaces every UTF-16 code unit outside `[A-Za-z0-9_-]` with `_`
/// (`text.replace(/[^a-zA-Z0-9_-]/g, "_")`).
///
/// The pattern carries no `u` flag, so JavaScript matches per code unit: one
/// astral-plane character yields **two** underscores, not one. Walking
/// `encode_utf16` reproduces that; walking `chars` would halve the count and
/// desynchronize the id from the reference implementation.
#[must_use]
pub fn sanitize_ascii_id(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for unit in text.encode_utf16() {
        // The accepted set is ASCII, so only single-unit ASCII values can
        // match a code unit that is itself printable ASCII.
        match char::from_u32(u32::from(unit)) {
            Some(character)
                if character.is_ascii_alphanumeric() || matches!(character, '_' | '-') =>
            {
                out.push(character);
            }
            _ => out.push('_'),
        }
    }
    out
}

/// Cuts `text` to at most `max_len` UTF-16 code units, borrowing when the
/// text already fits.
#[must_use]
pub fn truncate_to_utf16_len(text: &str, max_len: usize) -> Cow<'_, str> {
    if utf16_len(text) <= max_len {
        return Cow::Borrowed(text);
    }
    Cow::Borrowed(slice_to_utf16_len(text, max_len))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UTF-16 counting diverges from scalar counting exactly at the astral
    /// plane, which is where the provider caps live.
    #[test]
    fn utf16_len_counts_code_units() {
        assert_eq!(utf16_len(""), 0);
        assert_eq!(utf16_len("abc"), 3);
        assert_eq!(utf16_len("汉"), 1);
        assert_eq!(utf16_len("😀"), 2);
        let mixed = format!("a{}b", "\u{1F600}".repeat(2));
        assert_eq!(utf16_len(&mixed), 1 + 4 + 1);
        assert_eq!(mixed.chars().count(), 4);
    }

    /// A cap that admits 40 code units admits only 20 astral characters; the
    /// scalar-counting defect kept all 40 and produced an over-limit id.
    #[test]
    fn slice_stops_at_the_code_unit_budget() {
        let astral = "\u{1F600}";
        assert_eq!(slice_to_utf16_len("hello", 3), "hel");
        assert_eq!(slice_to_utf16_len(astral, 2), astral, "one pair fits");
        // A pair straddling the cap is not split (the lone surrogate has no
        // Rust encoding); the prefix stops before it.
        assert_eq!(slice_to_utf16_len(&format!("a{astral}"), 2), "a");
        assert_eq!(
            slice_to_utf16_len(&format!("a{astral}"), 3),
            format!("a{astral}")
        );
        // The exact case from the review probe: 40 astral characters are 80
        // units, so a 40-unit slice keeps 20 of them.
        let twenty = "\u{1F600}".repeat(20);
        assert_eq!(utf16_len(&twenty), 40);
        let forty = "\u{1F600}".repeat(40);
        assert_eq!(slice_to_utf16_len(&forty, 40), twenty);
        assert_eq!(truncate_to_utf16_len("short", 40), Cow::Borrowed("short"));
    }

    /// The ECMAScript trim set differs from Rust's `White_Space` in both
    /// directions: U+FEFF trims (Rust keeps it), U+0085 and U+180E do not
    /// (Rust strips them).
    #[test]
    fn trim_uses_the_ecmascript_set() {
        assert_eq!(trim_ecmascript("  sk-abc \n\t"), "sk-abc");
        assert_eq!(
            trim_ecmascript("\u{FEFF}sk-abc\u{FEFF}"),
            "sk-abc",
            "U+FEFF is ECMAScript whitespace"
        );
        assert_eq!(
            trim_ecmascript("\u{0085}sk-abc"),
            "\u{0085}sk-abc",
            "U+0085 is not"
        );
        assert_eq!(
            trim_ecmascript("\u{180E}sk-abc"),
            "\u{180E}sk-abc",
            "U+180E is not"
        );
        assert_eq!(
            trim_ecmascript("\u{3000}汉\u{2028}"),
            "汉",
            "ideographic space and the line separator trim"
        );
        // Rust's own trim disagrees on both ends of the set; this pins why
        // the helper exists.
        assert!("\u{FEFF}sk".trim() != "sk");
        assert_eq!("\u{0085}sk".trim(), "sk");
    }

    /// The sanitizer walks code units, so one astral character becomes two
    /// underscores exactly as the un-`u`-flagged JavaScript pattern does.
    #[test]
    fn sanitize_replaces_per_code_unit() {
        assert_eq!(sanitize_ascii_id("resp_1|a+b/c"), "resp_1_a_b_c");
        assert_eq!(sanitize_ascii_id("call\u{1F600}id"), "call__id");
        assert_eq!(sanitize_ascii_id("a\u{00E9}b"), "a_b");
        assert_eq!(sanitize_ascii_id("keep-_AZaz09"), "keep-_AZaz09");
    }
}
