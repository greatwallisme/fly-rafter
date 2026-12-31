// Rust guideline compliant 2026-11-26
//! Browser-zone derivation and model-facing policy text for one open
//! request turn (dsh `packages/context/time-context/src/request-zone.ts`
//! 1:1).
//!
//! The derivation reads the durable `user/message` sources of the open
//! turn: a source that carries both a string `rpcId` and a string
//! `clientTimeZone` names the browser zone that produced it. The dsh
//! shape narrows on `kind === 'user'` first, then checks the two fields,
//! so a context-source message (a `time-context` reading in a later turn)
//! never contributes a zone.

use jiff::tz::TimeZone;

use fr_wire::content::{ContentBlock, KnownContentBlock};
use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

/// The browser-zone facts derived from one open turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserTimeZone {
    /// Exactly one zone reached the turn: format in it.
    Resolved {
        /// The canonical IANA zone.
        time_zone: String,
    },
    /// Several zones reached the turn: the model must ask which one owns
    /// an unqualified time.
    Mixed {
        /// The sorted, duplicate-free zones.
        time_zones: Vec<String>,
    },
    /// No zone reached the turn.
    Missing,
}

/// Reads one ordinary `user` message's browser zone (dsh
/// `browserTimeZone`).
///
/// Returns `Ok(None)` for a message that is not a browser prompt.
///
/// # Errors
///
/// Returns the dsh refusal text when a prompt carries a zone that is not
/// exactly a canonical `UTC` or `Area/Location` IANA name.
fn browser_time_zone(message: &Message) -> Result<Option<String>, String> {
    let Message::Known(known) = message else {
        return Ok(None);
    };
    let KnownMessage::User { source, .. } = known.as_ref() else {
        return Ok(None);
    };
    let MessageSource::Known(KnownMessageSource::User { extra }) = source else {
        return Ok(None);
    };
    // The dsh guard is `source.kind === 'user' && 'rpcId' in source &&
    // typeof source.rpcId === 'string' && 'clientTimeZone' in source &&
    // typeof source.clientTimeZone === 'string'` — the `kind` half is the
    // enum match above, the rest are these two reads.
    let Some(value) = extra
        .get("rpcId")
        .and_then(serde_json::Value::as_str)
        .and_then(|_| extra.get("clientTimeZone"))
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(None);
    };
    validate_browser_zone(value)?;
    Ok(Some(value.to_owned()))
}

/// Validates one browser zone the dsh way.
///
/// The three refusals below are the dsh package's own texts; they fire in
/// this order because the shape test precedes the zoneinfo lookup.
///
/// # Errors
///
/// Returns the dsh refusal text for a non-`Area/Location` shape, an
/// unserviceable zone, or a name that is not the canonical spelling.
pub fn validate_browser_zone(value: &str) -> Result<(), String> {
    if value != "UTC" && !is_iana_area_location(value) {
        return Err(format!(
            "browser time zone must be canonical UTC or IANA Area/Location: {value:?}"
        ));
    }
    // The dsh order is: build the formatter (an ICU miss is
    // "unsupported"), then compare its canonical answer ("must be
    // canonical"). fr splits the same two answers along the data it has:
    // the generated CLDR table is the canonical comparison, and the
    // bundled tzdb is the formatter-producible test. A spelling the table
    // knows is noncanonical answers the canonical arm even when the
    // bundled tzdb also lacks it (`US/Eastern`) — ICU serves it, so dsh
    // never reaches the unsupported arm there.
    if let Some((_, canonical)) = crate::zone_aliases::ZONE_ALIASES
        .iter()
        .find(|(alias, _)| *alias == value)
    {
        return Err(format!(
            "browser time zone must be canonical: {value:?} (resolves to {canonical:?})"
        ));
    }
    TimeZone::get(value)
        .map_err(|error| format!("browser time zone is unsupported: {value:?} ({error})"))?;
    Ok(())
}

/// The dsh `IANA_TIME_ZONE` shape:
/// `^[A-Za-z][A-Za-z0-9_+.-]*(?:\/[A-Za-z0-9_+.-]+)+$`.
pub(crate) fn is_iana_area_location(value: &str) -> bool {
    let mut segments = value.split('/');
    let Some(head) = segments.next() else {
        return false;
    };
    if !starts_with_letter(head) || !head.chars().all(is_head_char) {
        return false;
    }
    let mut rest = 0_usize;
    for segment in segments {
        if segment.is_empty() || !segment.chars().all(is_tail_char) {
            return false;
        }
        rest += 1;
    }
    rest > 0
}

/// The dsh head segment's leading class: `[A-Za-z]`.
fn starts_with_letter(segment: &str) -> bool {
    segment
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
}

/// The dsh head segment's body class: `[A-Za-z0-9_+.-]*`.
const fn is_head_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '+' | '.' | '-')
}

/// The dsh continuation segment class: `[A-Za-z0-9_+.-]+`.
const fn is_tail_char(character: char) -> bool {
    is_head_char(character)
}

/// Derives the unique, mixed, or missing browser zone for one open turn
/// (dsh `deriveBrowserTimeZoneContext`).
///
/// # Errors
///
/// Returns the first refusal from [`validate_browser_zone`]; every
/// message is validated before the mixed-vs-resolved classification, so a
/// bad zone in a multi-zone turn still fails loud.
pub fn derive_browser_time_zone(messages: &[Message]) -> Result<BrowserTimeZone, String> {
    let mut zones: Vec<String> = Vec::new();
    for message in messages {
        if let Some(zone) = browser_time_zone(message)?
            && !zones.iter().any(|seen| seen == &zone)
        {
            zones.push(zone);
        }
    }
    zones.sort();
    match zones.len() {
        0 => Ok(BrowserTimeZone::Missing),
        1 => Ok(BrowserTimeZone::Resolved {
            time_zone: zones.remove(0),
        }),
        _ => Ok(BrowserTimeZone::Mixed { time_zones: zones }),
    }
}

/// Renders the model instruction for one browser-zone context (dsh
/// `renderBrowserTimeZoneContext`).
///
/// The three texts are the dsh package's own, verbatim.
#[must_use]
pub fn render_browser_time_zone(context: &BrowserTimeZone) -> String {
    match context {
        BrowserTimeZone::Resolved { time_zone } => format!(
            "Browser time zone for this request: {time_zone}. \
Interpret otherwise-unqualified dates and times in this zone."
        ),
        BrowserTimeZone::Mixed { time_zones } => format!(
            "Browser time zone for this request: mixed {}. \
Ask the user to clarify otherwise-unqualified dates and times.",
            render_zone_array(time_zones)
        ),
        BrowserTimeZone::Missing => "Browser time zone for this request: unavailable. \
Ask the user to clarify otherwise-unqualified dates and times."
            .to_owned(),
    }
}

/// `JSON.stringify(timeZones)` for a string array: `["A","B"]` with no
/// spaces (the dsh rendering the mixed text carries).
fn render_zone_array(time_zones: &[String]) -> String {
    let quoted: Vec<String> = time_zones
        .iter()
        .map(|zone| serde_json::Value::String(zone.clone()).to_string())
        .collect();
    format!("[{}]", quoted.join(","))
}

/// The first text block of one message, when it carries exactly one
/// (the dsh `content.find(block => block.type === 'text')` shape used by
/// the adapter's request reconstruction).
#[must_use]
pub fn single_text(message: &Message) -> Option<&str> {
    let Message::Known(known) = message else {
        return None;
    };
    known.content().iter().find_map(|block| match block {
        ContentBlock::Known(KnownContentBlock::Text { text }) => Some(text.as_str()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        BrowserTimeZone, derive_browser_time_zone, render_browser_time_zone, validate_browser_zone,
    };
    use serde_json::json;

    fn browser_message(zone: &str) -> fr_wire::message::Message {
        let raw = json!({
            "role": "user",
            "id": format!("msg-{zone}"),
            "content": [{ "type": "text", "text": zone }],
            "source": {
                "kind": "user",
                "rpcId": format!("rpc-{zone}"),
                "clientTimeZone": zone,
            },
        });
        serde_json::from_value(raw).expect("the browser message parses")
    }

    fn ctx_message() -> fr_wire::message::Message {
        let raw = json!({
            "role": "user",
            "id": "ctx",
            "content": [{ "type": "text", "text": "reading" }],
            "source": { "kind": "time-context", "form": "snapshot", "sections": [] },
        });
        serde_json::from_value(raw).expect("the context message parses")
    }

    #[test]
    fn a_context_source_never_contributes_a_zone() {
        let derived = derive_browser_time_zone(&[ctx_message()]).expect("the turn derives");
        assert_eq!(derived, BrowserTimeZone::Missing);
    }

    #[test]
    fn one_zone_resolves_and_duplicates_collapse() {
        let derived = derive_browser_time_zone(&[
            browser_message("Asia/Shanghai"),
            browser_message("Asia/Shanghai"),
        ])
        .expect("the turn derives");
        assert_eq!(
            derived,
            BrowserTimeZone::Resolved {
                time_zone: "Asia/Shanghai".to_owned()
            }
        );
    }

    #[test]
    fn several_zones_classify_mixed_in_sorted_order() {
        // The dsh case appends Shanghai first and New York second, and
        // expects the sorted pair in the text.
        let derived = derive_browser_time_zone(&[
            browser_message("Asia/Shanghai"),
            browser_message("America/New_York"),
        ])
        .expect("the turn derives");
        assert_eq!(
            derived,
            BrowserTimeZone::Mixed {
                time_zones: vec!["America/New_York".to_owned(), "Asia/Shanghai".to_owned()],
            }
        );
    }

    #[test]
    fn a_non_area_shape_is_refused_before_the_zone_lookup() {
        let error = validate_browser_zone("+08:00").expect_err("the shape is refused");
        assert!(
            error.contains("must be canonical UTC or IANA Area/Location"),
            "{error}"
        );
    }

    #[test]
    fn an_unserviceable_zone_is_refused() {
        let error = validate_browser_zone("Not/A_Real_Zone").expect_err("the zone is unknown");
        assert!(error.contains("is unsupported"), "{error}");
    }

    #[test]
    fn a_noncanonical_spelling_is_refused() {
        // The dsh suite's case: `Etc/UTC` resolves to `UTC` under ICU, so
        // the spelling is refused. It reaches the alias arm rather than
        // the zoneinfo lookup because tzdb serves it.
        let error = validate_browser_zone("Etc/UTC").expect_err("the spelling is not canonical");
        assert!(error.contains("must be canonical"), "{error}");
        // A CLDR alias whose target is a different city, the same rule.
        let error = validate_browser_zone("US/Eastern").expect_err("the alias is refused");
        assert!(error.contains("America/New_York"), "{error}");
    }

    #[test]
    fn the_canonical_spelling_of_an_alias_target_passes() {
        // Canonical names the bundled tzdb serves pass the canonical
        // check. (A CLDR-preferred backward name such as `America/Asmera`
        // is canonical by ICU yet absent from the bundled tzdb, so it
        // still fails the *serviceable* check above — see the test below.)
        for canonical in ["America/New_York", "Asia/Shanghai", "Etc/GMT+1"] {
            validate_browser_zone(canonical).expect("the canonical spelling passes");
        }
    }

    #[test]
    fn a_canonical_name_the_bundled_tzdb_lacks_is_refused_as_unsupported() {
        // CLDR calls `America/Asmera` canonical (it prefers that backward
        // name over `Africa/Asmara`), but the bundled tzdb carries only
        // the forward spelling, so jiff cannot serve it. The dsh side runs
        // on ICU's own tzdb and would accept the format; fr refuses
        // rather than silently formatting in another zone. The refusal
        // text is the unsupported arm, not the canonical arm.
        let error = validate_browser_zone("America/Asmera").expect_err("the zone is unserved");
        assert!(error.contains("is unsupported"), "{error}");
    }

    #[test]
    fn utc_is_accepted_verbatim() {
        validate_browser_zone("UTC").expect("UTC is the documented form");
    }

    #[test]
    fn the_three_policy_texts_are_verbatim() {
        assert_eq!(
            render_browser_time_zone(&BrowserTimeZone::Resolved {
                time_zone: "Asia/Shanghai".to_owned()
            }),
            "Browser time zone for this request: Asia/Shanghai. \
Interpret otherwise-unqualified dates and times in this zone."
        );
        assert_eq!(
            render_browser_time_zone(&BrowserTimeZone::Mixed {
                time_zones: vec!["America/New_York".to_owned(), "Asia/Shanghai".to_owned()],
            }),
            "Browser time zone for this request: mixed [\"America/New_York\",\"Asia/Shanghai\"]. \
Ask the user to clarify otherwise-unqualified dates and times."
        );
        assert_eq!(
            render_browser_time_zone(&BrowserTimeZone::Missing),
            "Browser time zone for this request: unavailable. \
Ask the user to clarify otherwise-unqualified dates and times."
        );
    }
}
