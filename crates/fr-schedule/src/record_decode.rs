// Rust guideline compliant 2026-12-29
//! Strict durable record decoding (dsh `domain.ts` decode functions).

use serde_json::Value;

use super::domain::{
    MIN_EVERY_INTERVAL_SECONDS, ScheduleLogError, ScheduleRecord, canonical_instant,
    canonicalize_time_zone_name, decode_id, decode_instant, decode_stored_title, has_exact_keys,
    local_clock_time, normalize_weekdays,
};
use super::occurrences::parse_cron_expression;

/// Requires exactly the named durable keys and decodes the title first,
/// so a record without the key reports the title diagnostic (dsh
/// `decodeRecordTitle`).
fn decode_record_title(
    value: &Value,
    expected: &[&str],
    message: &str,
) -> Result<String, ScheduleLogError> {
    let title = decode_stored_title(value.get("title").unwrap_or(&Value::Null))?;
    if !has_exact_keys(value, expected) {
        return Err(ScheduleLogError(message.to_owned()));
    }
    Ok(title)
}

/// Validates one string field as non-empty and already trimmed (dsh
/// `decodeStoredTitle`'s prompt sibling).
fn decode_prompt(value: &Value, kind: &str) -> Result<String, ScheduleLogError> {
    let text = value.as_str().unwrap_or("");
    if text.is_empty() || text.trim() != text {
        return Err(ScheduleLogError(format!(
            "{kind} prompt must be non-empty and already trimmed"
        )));
    }
    Ok(text.to_owned())
}

/// Validates one stored string-pair field (dsh `time and timeZone must
/// be strings` family).
fn decode_string_pair<'a>(
    value: &'a Value,
    first: &str,
    second: &str,
    kind: &str,
) -> Result<(&'a str, &'a str), ScheduleLogError> {
    let (Some(first), Some(second)) = (
        value.get(first).and_then(Value::as_str),
        value.get(second).and_then(Value::as_str),
    ) else {
        return Err(ScheduleLogError(format!("{kind} fields must be strings")));
    };
    Ok((first, second))
}

/// Decodes a Host daily rule without re-resolving its committed target
/// (dsh `decodeDailyRecord`).
fn decode_daily_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    let title = decode_record_title(
        value,
        &[
            "id",
            "kind",
            "title",
            "prompt",
            "time",
            "timeZone",
            "scheduledAt",
        ],
        "daily schedule must contain exactly id, kind, title, prompt, time, timeZone, and scheduledAt",
    )?;
    let prompt = decode_prompt(value.get("prompt").unwrap_or(&Value::Null), "daily")?;
    let (time, time_zone) = decode_string_pair(value, "time", "timeZone", "daily")?;
    // The dsh decode normalizes AND requires the stored form to already be
    // the normalized `HH:mm:ss.SSS` (domain.ts:575). Validating without
    // comparing would admit a raw `.5` (a 500 ms fraction) that
    // `time_parts` later reads as 5 ms — the occurrence would land at the
    // wrong wall-clock instant (Phase 16 sweep finding).
    let normalized =
        local_clock_time(time, "daily").map_err(|error| ScheduleLogError(error.message))?;
    if time != normalized {
        return Err(ScheduleLogError(
            "daily time must be normalized to HH:mm:ss.SSS".to_owned(),
        ));
    }
    canonicalize_time_zone_name(time_zone).map_err(|error| ScheduleLogError(error.message))?;
    let instant = decode_instant(
        value
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;
    Ok(ScheduleRecord::Daily {
        id: decode_id(value.get("id").unwrap_or(&Value::Null))?,
        title,
        prompt,
        time: time.to_owned(),
        time_zone: time_zone.to_owned(),
        scheduled_at: canonical_instant(instant),
    })
}

/// Decodes a Host weekly rule without re-resolving its committed target
/// (dsh `decodeWeeklyRecord`).
fn decode_weekly_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    let title = decode_record_title(
        value,
        &[
            "id",
            "kind",
            "title",
            "prompt",
            "time",
            "timeZone",
            "weekdays",
            "scheduledAt",
        ],
        "weekly schedule must contain exactly id, kind, title, prompt, time, timeZone, weekdays, and scheduledAt",
    )?;
    let prompt = decode_prompt(value.get("prompt").unwrap_or(&Value::Null), "weekly")?;
    let (time, time_zone) = decode_string_pair(value, "time", "timeZone", "weekly")?;
    canonicalize_time_zone_name(time_zone).map_err(|error| ScheduleLogError(error.message))?;
    // The same normalization requirement as the daily arm (domain.ts:638).
    let normalized =
        local_clock_time(time, "weekly").map_err(|error| ScheduleLogError(error.message))?;
    if time != normalized {
        return Err(ScheduleLogError(
            "weekly time must be normalized to HH:mm:ss.SSS".to_owned(),
        ));
    }
    let stored = value.get("weekdays").cloned().unwrap_or(Value::Null);
    let weekdays = normalize_weekdays(&stored).map_err(|error| ScheduleLogError(error.message))?;
    if weekdays.iter().enumerate().any(|(index, weekday)| {
        stored.get(index).and_then(Value::as_i64) != Some(i64::from(*weekday))
    }) {
        return Err(ScheduleLogError(
            "weekly weekdays must be normalized to unique ascending ISO weekday numbers".to_owned(),
        ));
    }
    let instant = decode_instant(
        value
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;
    Ok(ScheduleRecord::Weekly {
        id: decode_id(value.get("id").unwrap_or(&Value::Null))?,
        title,
        prompt,
        time: time.to_owned(),
        time_zone: time_zone.to_owned(),
        weekdays,
        scheduled_at: canonical_instant(instant),
    })
}

/// Decodes a Host cron rule without re-resolving its committed target
/// (dsh `decodeCronRecord`).
fn decode_cron_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    let title = decode_record_title(
        value,
        &[
            "id",
            "kind",
            "title",
            "prompt",
            "expression",
            "timeZone",
            "scheduledAt",
        ],
        "cron schedule must contain exactly id, kind, title, prompt, expression, timeZone, and scheduledAt",
    )?;
    let prompt = decode_prompt(value.get("prompt").unwrap_or(&Value::Null), "cron")?;
    let (expression, time_zone) = decode_string_pair(value, "expression", "timeZone", "cron")?;
    canonicalize_time_zone_name(time_zone).map_err(|error| ScheduleLogError(error.message))?;
    let canonical = parse_cron_expression(expression)
        .map_err(|error| ScheduleLogError(error.message))?
        .expression;
    if expression != canonical {
        return Err(ScheduleLogError(
            "cron expression must be canonical".to_owned(),
        ));
    }
    let instant = decode_instant(
        value
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;
    Ok(ScheduleRecord::Cron {
        id: decode_id(value.get("id").unwrap_or(&Value::Null))?,
        title,
        prompt,
        expression: expression.to_owned(),
        time_zone: time_zone.to_owned(),
        scheduled_at: canonical_instant(instant),
    })
}

/// Decodes a Host after one-shot record (dsh `decodeAfterRecord`).
fn decode_after_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    let title = decode_record_title(
        value,
        &[
            "id",
            "kind",
            "title",
            "prompt",
            "afterSeconds",
            "scheduledAt",
        ],
        "after schedule must contain exactly id, kind, title, prompt, afterSeconds, and scheduledAt",
    )?;
    let prompt = decode_prompt(value.get("prompt").unwrap_or(&Value::Null), "after")?;
    let valid = value
        .get("afterSeconds")
        .and_then(Value::as_f64)
        .is_some_and(|number| number.fract() == 0.0 && number > 0.0);
    let Some(after_seconds) = value
        .get("afterSeconds")
        .and_then(Value::as_i64)
        .filter(|_| valid)
    else {
        return Err(ScheduleLogError(
            "afterSeconds must be a positive safe integer".to_owned(),
        ));
    };
    let instant = decode_instant(
        value
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;
    Ok(ScheduleRecord::After {
        id: decode_id(value.get("id").unwrap_or(&Value::Null))?,
        title,
        prompt,
        after_seconds,
        scheduled_at: canonical_instant(instant),
    })
}

/// Decodes a Host absolute one-shot record (dsh `decodeAtRecord`).
fn decode_at_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    let title = decode_record_title(
        value,
        &["id", "kind", "title", "prompt", "scheduledAt"],
        "at schedule must contain exactly id, kind, title, prompt, and scheduledAt",
    )?;
    let prompt = decode_prompt(value.get("prompt").unwrap_or(&Value::Null), "at")?;
    let instant = decode_instant(
        value
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;
    Ok(ScheduleRecord::At {
        id: decode_id(value.get("id").unwrap_or(&Value::Null))?,
        title,
        prompt,
        scheduled_at: canonical_instant(instant),
    })
}

/// Decodes a Host fixed-rate record (dsh `decodeEveryRecord`).
fn decode_every_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    let title = decode_record_title(
        value,
        &[
            "id",
            "kind",
            "title",
            "prompt",
            "everySeconds",
            "scheduledAt",
        ],
        "every schedule must contain exactly id, kind, title, prompt, everySeconds, and scheduledAt",
    )?;
    let prompt = decode_prompt(value.get("prompt").unwrap_or(&Value::Null), "every")?;
    let valid = value
        .get("everySeconds")
        .and_then(Value::as_f64)
        .is_some_and(|number| {
            number.fract() == 0.0
                && number
                    >= f64::from(i32::try_from(MIN_EVERY_INTERVAL_SECONDS).unwrap_or(i32::MAX))
                && number <= 9_007_199_254_740_991.0
                && number * 1_000.0 <= 9_007_199_254_740_991.0
        });
    let Some(every_seconds) = value
        .get("everySeconds")
        .and_then(Value::as_i64)
        .filter(|_| valid)
    else {
        return Err(ScheduleLogError(format!(
            "everySeconds must be a safe integer of at least {MIN_EVERY_INTERVAL_SECONDS}"
        )));
    };
    let instant = decode_instant(
        value
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;
    Ok(ScheduleRecord::Every {
        id: decode_id(value.get("id").unwrap_or(&Value::Null))?,
        title,
        prompt,
        every_seconds,
        scheduled_at: canonical_instant(instant),
    })
}

/// Decodes a Host RRULE record (dsh `decodeRRuleScheduleRecord`).
fn decode_rrule_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    const EXACT_KEYS: &str =
        "rrule schedule must contain exactly id, kind, title, prompt, rrule, and scheduledAt";
    let exact = value.as_object().is_some_and(|object| {
        object.get("kind").and_then(Value::as_str) == Some("rrule")
            && ["id", "kind", "title", "prompt", "rrule", "scheduledAt"]
                .iter()
                .all(|key| object.contains_key(*key))
            && object.len() == 6
    });
    if !exact {
        return Err(ScheduleLogError(EXACT_KEYS.to_owned()));
    }
    let title = decode_stored_title(value.get("title").unwrap_or(&Value::Null))?;
    let prompt = value.get("prompt").and_then(Value::as_str).unwrap_or("");
    if prompt.is_empty() || prompt.trim() != prompt {
        return Err(ScheduleLogError(
            "schedule prompt must be non-empty and already trimmed".to_owned(),
        ));
    }
    let Some(rrule) = value.get("rrule").and_then(Value::as_str) else {
        return Err(ScheduleLogError(
            "schedule rrule must be a string".to_owned(),
        ));
    };
    let normalized = super::domain::normalize_rrule_input(rrule).map_err(|error| {
        ScheduleLogError(format!(
            "invalid schedule rrule: ScheduleInputError: {}",
            error.message
        ))
    })?;
    if normalized != rrule {
        return Err(ScheduleLogError(
            "schedule rrule must be normalized".to_owned(),
        ));
    }
    let instant = decode_instant(
        value
            .get("scheduledAt")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;
    Ok(ScheduleRecord::Rrule {
        id: decode_id(value.get("id").unwrap_or(&Value::Null))?,
        title,
        prompt: prompt.to_owned(),
        rrule: rrule.to_owned(),
        scheduled_at: canonical_instant(instant),
    })
}

/// Decodes a current Host task record, preserving its committed target
/// and stored zone spelling (dsh `decodeScheduleRecord`).
///
/// # Errors
///
/// Malformed fields (the title diagnostic precedes the key-set
/// diagnostic where the dsh decoder reads it first).
pub fn decode_schedule_record(value: &Value) -> Result<ScheduleRecord, ScheduleLogError> {
    if !value.is_object() {
        return Err(ScheduleLogError(
            "schedule record must be an object".to_owned(),
        ));
    }
    match value.get("kind").and_then(Value::as_str) {
        Some("after") => decode_after_record(value),
        Some("at") => decode_at_record(value),
        Some("every") => decode_every_record(value),
        Some("daily") => decode_daily_record(value),
        Some("weekly") => decode_weekly_record(value),
        Some("cron") => decode_cron_record(value),
        Some("rrule") => decode_rrule_record(value),
        _ => Err(ScheduleLogError(
            "schedule kind must be \"after\", \"at\", \"every\", \"daily\", \"weekly\", \"cron\", or \"rrule\"".to_owned(),
        )),
    }
}
