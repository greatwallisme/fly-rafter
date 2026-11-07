// Rust guideline compliant 2026-11-07
//! JSON string byte accounting without materializing the escaped form.
//!
//! A 1:1 port of dsh `ptc-runtime-node/src/output-json.ts`
//! (`jsonStringBytesUpTo` at lines 66-83, `truncateJsonStringBytes` at
//! lines 133-148, the per-character cost table at lines 51-64, and the
//! value walker `jsonValueBytesUpTo` at lines 93-121).
//!
//! The cost model counts what `JSON.stringify` would emit *including
//! the surrounding quotes*: a two-code-unit surrogate pair costs four
//! bytes (two 16-bit hex escapes), `"` and `\` cost two, control
//! characters cost two for the named short escapes (`\b \t \n \f \r`)
//! and six for the long hex form, and every other code point costs its
//! UTF-8 byte length. The value walker prices numbers through the
//! JavaScript `String(number)` spelling (see [`js_number_string`]),
//! because the dsh ledger measures the exact `JSON.stringify` text.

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

/// The JavaScript `String(number)` spelling (the ES2024
/// `Number::toString` radix-10 algorithm), used by the value walker to
/// price numbers exactly as `JSON.stringify` would print them.
///
/// Rust's `{:e}` formatter yields the same shortest round-trip digit
/// string JavaScript computes; this function re-renders those digits
/// under the JavaScript notation rules (plain notation while the
/// decimal point position stays in `(-6, 21]`, otherwise scientific
/// with a signed exponent). Zero spells `0`; negative zero is the
/// lossless gate's rejection, never priced here.
///
/// # Panics
///
/// Never in practice: the `{:e}` formatter contract guarantees an
/// exponent marker and a parseable exponent, and every length cast
/// sits behind a branch condition that keeps the value non-negative.
#[must_use]
pub fn js_number_string(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("the LowerExp formatter always emits an exponent marker");
    let exponent: i32 = exponent
        .parse()
        .expect("the LowerExp formatter always emits a valid exponent");
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    // `n` is the decimal point position: value is `0.digits * 10^n`.
    let k = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let n = exponent + 1;
    let sign = if negative { "-" } else { "" };
    if k <= n && n <= 21 {
        let zeros = usize::try_from(n - k).expect("k <= n holds in this branch");
        format!("{sign}{digits}{}", "0".repeat(zeros))
    } else if 0 < n && n <= 21 {
        let point = usize::try_from(n).expect("n > 0 holds in this branch");
        format!("{sign}{}.{}", &digits[..point], &digits[point..])
    } else if -6 < n && n <= 0 {
        let zeros = usize::try_from(-n).expect("n <= 0 holds in this branch");
        format!("{sign}0.{}{digits}", "0".repeat(zeros))
    } else {
        let (first, rest) = digits.split_at(1);
        let point = n - 1;
        let marker = if point >= 0 { "+" } else { "-" };
        if rest.is_empty() {
            format!("{sign}{first}e{marker}{}", point.unsigned_abs())
        } else {
            format!("{sign}{first}.{rest}e{marker}{}", point.unsigned_abs())
        }
    }
}

/// One pending charge in the value walk: a nested value, the one-byte
/// comma between container children, or an object key (its quoted
/// string cost plus the one-byte colon, charged together the dsh
/// `add(keyBytes + 1)` way).
enum MeasureTask<'a> {
    /// Descend into one nested value.
    Value(&'a serde_json::Value),
    /// The one-byte comma before every container child after the
    /// first (the dsh `task.index > 0` charge).
    Separator,
    /// One object key: quoted string bytes plus the colon.
    Key(&'a str),
}

/// Charges `cost` bytes against the running total, failing the whole
/// measure once the cap is crossed (the dsh `add` helper).
fn charge(bytes: &mut u64, cost: u64, max_bytes: u64) -> Option<()> {
    *bytes = bytes.checked_add(cost)?;
    (*bytes <= max_bytes).then_some(())
}

/// Measures one lossless-JSON value without materializing it (dsh
/// `jsonValueBytesUpTo`, output-json.ts lines 93-121).
///
/// The iterative task walk mirrors the dsh traversal order exactly, so
/// separators and key colons are charged as encountered. Returns `None`
/// as soon as the running total crosses `max_bytes`.
#[must_use]
pub fn json_value_bytes_up_to(value: &serde_json::Value, max_bytes: u64) -> Option<u64> {
    let mut bytes = 0_u64;
    let mut tasks = vec![MeasureTask::Value(value)];
    while let Some(task) = tasks.pop() {
        match task {
            MeasureTask::Separator => charge(&mut bytes, 1, max_bytes)?,
            MeasureTask::Key(key) => {
                let measure = json_string_bytes_up_to(key, max_bytes.saturating_sub(bytes))?;
                charge(&mut bytes, measure + 1, max_bytes)?;
            }
            MeasureTask::Value(task) => match task {
                serde_json::Value::Null => charge(&mut bytes, 4, max_bytes)?,
                serde_json::Value::Bool(flag) => {
                    charge(&mut bytes, if *flag { 4 } else { 5 }, max_bytes)?;
                }
                serde_json::Value::String(text) => {
                    let measure = json_string_bytes_up_to(text, max_bytes.saturating_sub(bytes))?;
                    charge(&mut bytes, measure, max_bytes)?;
                }
                serde_json::Value::Number(number) => {
                    let candidate = number.as_f64()?;
                    let measure = u64::try_from(js_number_string(candidate).len()).ok()?;
                    charge(&mut bytes, measure, max_bytes)?;
                }
                serde_json::Value::Array(items) => {
                    charge(&mut bytes, 2, max_bytes)?;
                    for (index, item) in items.iter().enumerate().rev() {
                        tasks.push(MeasureTask::Value(item));
                        if index > 0 {
                            tasks.push(MeasureTask::Separator);
                        }
                    }
                }
                serde_json::Value::Object(entries) => {
                    charge(&mut bytes, 2, max_bytes)?;
                    for (index, (key, item)) in entries.iter().enumerate().rev() {
                        tasks.push(MeasureTask::Value(item));
                        tasks.push(MeasureTask::Key(key));
                        if index > 0 {
                            tasks.push(MeasureTask::Separator);
                        }
                    }
                }
            },
        }
    }
    Some(bytes)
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

    #[test]
    fn js_number_spelling_matches_ecma() {
        // Plain notation inside the decimal window.
        assert_eq!(js_number_string(0.0), "0");
        assert_eq!(js_number_string(512.0), "512");
        assert_eq!(js_number_string(3.5), "3.5");
        assert_eq!(js_number_string(0.1), "0.1");
        assert_eq!(js_number_string(123_456.7), "123456.7");
        assert_eq!(js_number_string(-0.5), "-0.5");
        assert_eq!(
            js_number_string(21_000_000_000_000_000_000_000.0),
            "2.1e+22"
        );
        // The lower scientific boundary: 1e-7 prints in scientific
        // form, 1e-6 stays plain.
        assert_eq!(js_number_string(1e-7), "1e-7");
        assert_eq!(js_number_string(1e-6), "0.000001");
        // The upper plain boundary: 1e21 is the last plain value.
        assert_eq!(js_number_string(1e21), "1e+21");
        assert_eq!(js_number_string(9.9e20), "990000000000000000000");
    }

    #[test]
    fn measures_values_like_stringify() {
        // {} costs the two braces; [] the two brackets.
        assert_eq!(json_value_bytes_up_to(&serde_json::json!({}), 2), Some(2));
        assert_eq!(json_value_bytes_up_to(&serde_json::json!([]), 2), Some(2));
        // {"a":[1,"x"]} = braces 2 + key ("a"=3 + colon 1) + brackets
        // 2 + 1 + separator 1 + "x"=3 = 13.
        let value = serde_json::json!({"a": [1, "x"]});
        assert_eq!(json_value_bytes_up_to(&value, 13), Some(13));
        assert_eq!(json_value_bytes_up_to(&value, 12), None);
        // Numbers price through the ECMA spelling (1e+21 = 5 bytes).
        assert_eq!(json_value_bytes_up_to(&serde_json::json!(1e21), 5), Some(5));
        assert_eq!(json_value_bytes_up_to(&serde_json::json!(1e21), 4), None);
        // null/true/false word costs: brackets 2 + 4 + 1 + 4 + 1 + 5.
        assert_eq!(
            json_value_bytes_up_to(&serde_json::json!([null, true, false]), 17),
            Some(17)
        );
        assert_eq!(
            json_value_bytes_up_to(&serde_json::json!([null, true, false]), 16),
            None
        );
    }
}
