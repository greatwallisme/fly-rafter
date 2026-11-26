// Rust guideline compliant 2026-11-26
//! The schedule tool face's local projection helpers (the dsh
//! `tool-schedule` module's view side): the schedule view shape over a
//! wire record, the every-interval grammar, and the title constants.
//!
//! The validation texts are the dsh bodies verbatim. The migrated
//! `fr-schedule` domain holds the same logic for its own faces; this
//! module is the tool side's copy of the view grammar the tool
//! renders, kept value-free of any cross-plugin type — the wire values
//! are plain JSON.

use serde_json::{Value, json};

/// Retained delivery-record floor (dsh `MIN_EVERY_INTERVAL_SECONDS`).
pub const MIN_EVERY_INTERVAL_SECONDS: i64 = 60;

/// Required title cap (dsh `MAX_TITLE_LENGTH`).
pub const MAX_TITLE_LENGTH: i64 = 120;

/// Required title refusal (dsh `REQUIRED_TITLE_MESSAGE`).
pub const REQUIRED_TITLE_MESSAGE: &str = "title is required and must be non-empty after trimming.";

/// The wall-clock sample the view projections read (epoch
/// milliseconds; the dsh `Date.now()` at the execute site).
#[must_use]
pub fn current_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

/// One supplied fixed-rate interval: a safe integer at or above the
/// Host floor, or the stable refusal (dsh `invalidInterval`).
///
/// # Errors
///
/// The `invalid_rule` refusal for a non-integer or sub-minute rate.
pub fn invalid_interval(every_seconds: Option<i64>) -> Result<(), ScheduleIntervalError> {
    let Some(every_seconds) = every_seconds else {
        return Err(ScheduleIntervalError {
            code: "invalid_rule",
            message: "every_seconds must be a safe integer.".to_owned(),
        });
    };
    if every_seconds < MIN_EVERY_INTERVAL_SECONDS {
        return Err(ScheduleIntervalError {
            code: "invalid_rule",
            message: format!("every_seconds must be at least {MIN_EVERY_INTERVAL_SECONDS}."),
        });
    }
    Ok(())
}

/// The interval grammar's stable refusal pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleIntervalError {
    /// The stable code (`invalid_rule`).
    pub code: &'static str,
    /// The stable message.
    pub message: String,
}

/// Projects one wire record (or value refusal) onto the model view
/// (dsh `scheduleView`): the record fields plus `state` and
/// `deliveryMode: 'host'`.
///
/// `state` names whether the committed target is still in the future.
/// A value without a parseable `scheduledAt` passes through unchanged —
/// a `{code, message}` refusal is not a record and must not gain view
/// members.
#[must_use]
pub fn schedule_view_from_wire(record: &Value) -> Value {
    let Some(target_ms) = decode_instant(
        record
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    ) else {
        return record.clone();
    };
    let mut view = record.as_object().cloned().unwrap_or_default();
    view.insert(
        "state".to_owned(),
        json!(if current_now_ms() >= target_ms {
            "overdue"
        } else {
            "scheduled"
        }),
    );
    view.insert("deliveryMode".to_owned(), json!("host"));
    Value::Object(view)
}

/// Parses one canonical four-digit-year RFC 3339 UTC instant to epoch
/// milliseconds (the view grammar's own decode; the migrated domain
/// holds the authoritative storage decode).
fn decode_instant(value: &str) -> Option<i64> {
    // The canonical instant grammar: `YYYY-MM-DDTHH:MM:SS.mmmZ`, four
    // digits, real calendar date, the round-trip stable (the migrated
    // `decodeInstant` shape over jiff). jiff's own spelling drops the
    // zero-millisecond fraction, so the canonical check re-renders the
    // parsed instant in the stored three-fraction form and compares.
    let timestamp: jiff::Timestamp = value.parse().ok()?;
    let canonical = timestamp.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    if canonical != value || value.starts_with("0000-") {
        return None;
    }
    // The migrated domain's epoch carrier is `as_millisecond()` (the
    // whole-instant milliseconds since the Unix epoch) — the same call
    // the storage decode rides, so both faces compare equal values.
    Some(timestamp.as_millisecond())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The view projection pins the state arms and the refusal
    /// passthrough (the dsh `scheduleView` over a record vs an error).
    #[test]
    fn the_view_projection_carries_state_and_host_mode() {
        let future = "2100-01-01T00:00:00.000Z";
        let past = "2000-01-01T00:00:00.000Z";
        for (instant, expected) in [(future, "scheduled"), (past, "overdue")] {
            let record = json!({
                "id": "schedule-1",
                "kind": "at",
                "title": "T",
                "prompt": "p",
                "scheduledAt": instant,
            });
            let view = schedule_view_from_wire(&record);
            assert_eq!(view["state"], json!(expected));
            assert_eq!(view["deliveryMode"], json!("host"));
            assert_eq!(view["kind"], json!("at"));
        }
        // A value refusal ({code, message}) passes through unchanged.
        let refusal = json!({ "code": "invalid_selector", "message": "x" });
        assert_eq!(schedule_view_from_wire(&refusal), refusal);
    }

    /// The interval grammar refuses sub-minute rates and non-integers
    /// (the dsh `invalidInterval` texts verbatim).
    #[test]
    fn the_interval_grammar_pins_the_floor() {
        assert!(
            invalid_interval(Some(60)).is_ok(),
            "the floor interval is accepted"
        );
        let under = invalid_interval(Some(30)).unwrap_err();
        assert_eq!(under.code, "invalid_rule");
        assert_eq!(under.message, "every_seconds must be at least 60.");
        let non_integer = invalid_interval(None).unwrap_err();
        assert_eq!(non_integer.message, "every_seconds must be a safe integer.");
    }
}
