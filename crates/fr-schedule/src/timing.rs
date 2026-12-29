// Rust guideline compliant 2026-12-29
//! Typed timing construction and edits shared by all Schedule management
//! callers (dsh `update.ts` + the RRULE record helpers in `domain.ts`).

use serde_json::{Value, json};

use jiff::tz::TimeZone;

use super::domain::{
    MIN_EVERY_INTERVAL_SECONDS, MIN_FOUR_DIGIT_YEAR_MS, MS_OF_MAX_FOUR_DIGIT_YEAR,
    ScheduleInputError, ScheduleLogError, ScheduleRecord, canonicalize_time_zone,
    canonicalize_time_zone_name, decode_instant, fixed, future_instant, parse_at_input,
    parse_cron_input, parse_daily_input, parse_weekly_input, schedule_prompt, schedule_title,
};
use super::occurrences::{
    RecurringOccurrence, next_cron_target, next_daily_target, next_weekly_target,
    parse_cron_expression,
};
use super::rrule::{RRule, RecurrenceReason};

/// Builds one relative one-shot record (dsh `createAfterScheduleRecord`).
///
/// # Errors
///
/// The prompt, delay, title, or range refusals.
pub fn create_after_schedule_record(
    id: &str,
    prompt: &str,
    after_seconds: i64,
    now: i64,
    title: &str,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let normalized_prompt = schedule_prompt(prompt)?;
    if after_seconds <= 0 {
        return Err(ScheduleInputError::new(
            "invalid_rule",
            "after_seconds must be a positive safe integer.",
        ));
    }
    let title = schedule_title(&json!(title))?;
    let target = now + after_seconds.saturating_mul(1_000);
    Ok(ScheduleRecord::After {
        id: id.to_owned(),
        title,
        prompt: normalized_prompt,
        after_seconds,
        scheduled_at: future_instant(target, now)?,
    })
}

/// Builds one absolute one-shot record (dsh `createAtScheduleRecord`).
///
/// # Errors
///
/// The prompt, title, selector, or range refusals.
pub fn create_at_schedule_record(
    id: &str,
    prompt: &str,
    at: &Value,
    now: i64,
    title: &str,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let normalized_prompt = schedule_prompt(prompt)?;
    let title = schedule_title(&json!(title))?;
    let target = parse_at_input(at)?;
    Ok(ScheduleRecord::At {
        id: id.to_owned(),
        title,
        prompt: normalized_prompt,
        scheduled_at: future_instant(target, now)?,
    })
}

/// Builds one fixed-rate record (dsh `createEveryScheduleRecord`).
///
/// # Errors
///
/// The prompt, interval, title, or range refusals.
pub fn create_every_schedule_record(
    id: &str,
    prompt: &str,
    every_seconds: i64,
    now: i64,
    title: &str,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let normalized_prompt = schedule_prompt(prompt)?;
    if every_seconds < MIN_EVERY_INTERVAL_SECONDS {
        return Err(ScheduleInputError::new(
            "frequency_too_high",
            format!("every_seconds must be at least {MIN_EVERY_INTERVAL_SECONDS}."),
        ));
    }
    let title = schedule_title(&json!(title))?;
    let target = now + every_seconds.saturating_mul(1_000);
    Ok(ScheduleRecord::Every {
        id: id.to_owned(),
        title,
        prompt: normalized_prompt,
        every_seconds,
        scheduled_at: future_instant(target, now)?,
    })
}

/// Builds one daily wall-clock record (dsh `createDailyScheduleRecord`).
///
/// # Errors
///
/// The prompt, selector, range, or exhaustion refusals.
pub fn create_daily_schedule_record(
    id: &str,
    prompt: &str,
    daily: &Value,
    now: i64,
    title: &str,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let normalized_prompt = schedule_prompt(prompt)?;
    let (time, time_zone) = parse_daily_input(daily)?;
    if !(MIN_FOUR_DIGIT_YEAR_MS..=MS_OF_MAX_FOUR_DIGIT_YEAR).contains(&now) {
        return Err(ScheduleInputError::new(
            "time_out_of_range",
            "Daily creation time must be a representable four-digit-year UTC instant.",
        ));
    }
    let zone = jiff::tz::db()
        .get(&time_zone)
        .map_err(fixed(creation_zone_refusal()))?;
    let scheduled_at = next_daily_target(&time, &zone, now, None)
        .map_err(fixed(creation_zone_refusal()))?
        .ok_or_else(|| {
            ScheduleInputError::new(
                "time_out_of_range",
                "No future daily occurrence is representable as a four-digit-year UTC instant.",
            )
        })?;
    let title = schedule_title(&json!(title))?;
    Ok(ScheduleRecord::Daily {
        id: id.to_owned(),
        title,
        prompt: normalized_prompt,
        time,
        time_zone,
        scheduled_at,
    })
}

/// The zone-get refusal on the already-canonicalized creation zones (a
/// canonical name always resolves; the failure maps to the range
/// refusal the dsh arms share).
fn creation_zone_refusal() -> ScheduleInputError {
    ScheduleInputError::new(
        "time_out_of_range",
        "Daily creation time must be a representable four-digit-year UTC instant.",
    )
}

/// Builds one weekly wall-clock record (dsh
/// `createWeeklyScheduleRecord`).
///
/// # Errors
///
/// The prompt, selector, range, or exhaustion refusals.
pub fn create_weekly_schedule_record(
    id: &str,
    prompt: &str,
    weekly: &Value,
    now: i64,
    title: &str,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let normalized_prompt = schedule_prompt(prompt)?;
    let (time, time_zone, weekdays) = parse_weekly_input(weekly)?;
    if !(MIN_FOUR_DIGIT_YEAR_MS..=MS_OF_MAX_FOUR_DIGIT_YEAR).contains(&now) {
        return Err(ScheduleInputError::new(
            "time_out_of_range",
            "Weekly creation time must be a representable four-digit-year UTC instant.",
        ));
    }
    let zone = jiff::tz::db()
        .get(&time_zone)
        .map_err(fixed(ScheduleInputError::new(
            "time_out_of_range",
            "Weekly creation time must be a representable four-digit-year UTC instant.",
        )))?;
    let scheduled_at = next_weekly_target(&time, &zone, &weekdays, now, None)
        .map_err(fixed(ScheduleInputError::new(
            "time_out_of_range",
            "Weekly creation time must be a representable four-digit-year UTC instant.",
        )))?
        .ok_or_else(|| {
            ScheduleInputError::new(
                "time_out_of_range",
                "No future weekly occurrence is representable as a four-digit-year UTC instant.",
            )
        })?;
    let title = schedule_title(&json!(title))?;
    Ok(ScheduleRecord::Weekly {
        id: id.to_owned(),
        title,
        prompt: normalized_prompt,
        time,
        time_zone,
        weekdays,
        scheduled_at,
    })
}

/// Builds one cron wall-clock record (dsh `createCronScheduleRecord`).
///
/// # Errors
///
/// The prompt, selector, range, or exhaustion refusals.
pub fn create_cron_schedule_record(
    id: &str,
    prompt: &str,
    cron: &Value,
    now: i64,
    title: &str,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let normalized_prompt = schedule_prompt(prompt)?;
    let (expression, time_zone) = parse_cron_input(cron)?;
    if !(MIN_FOUR_DIGIT_YEAR_MS..=MS_OF_MAX_FOUR_DIGIT_YEAR).contains(&now) {
        return Err(ScheduleInputError::new(
            "time_out_of_range",
            "Cron creation time must be a representable four-digit-year UTC instant.",
        ));
    }
    let parsed = parse_cron_expression(&expression)?;
    let zone = jiff::tz::db()
        .get(&time_zone)
        .map_err(fixed(ScheduleInputError::new(
            "time_out_of_range",
            "Cron creation time must be a representable four-digit-year UTC instant.",
        )))?;
    let scheduled_at = next_cron_target(&parsed, &zone, now).ok_or_else(|| {
        ScheduleInputError::new(
            "time_out_of_range",
            "No future cron occurrence is representable as a four-digit-year UTC instant.",
        )
    })?;
    let title = schedule_title(&json!(title))?;
    Ok(ScheduleRecord::Cron {
        id: id.to_owned(),
        title,
        prompt: normalized_prompt,
        expression,
        time_zone,
        scheduled_at,
    })
}

/// Whether one epoch-millisecond instant lies inside the four-digit-year
/// range (dsh `isFourDigitYearInstant`).
#[must_use]
pub fn is_four_digit_instant_ms(instant: i64) -> bool {
    (MIN_FOUR_DIGIT_YEAR_MS..=MS_OF_MAX_FOUR_DIGIT_YEAR).contains(&instant)
}

/// Maps one shared recurrence refusal onto Schedule's public input error
/// (dsh `readRecurrence`).
#[must_use]
pub fn recurrence_input_error(error: &super::rrule::RecurrenceError) -> ScheduleInputError {
    let code = match error.reason {
        RecurrenceReason::Syntax => "invalid_rule",
        RecurrenceReason::TimeZone => "invalid_time_zone",
        RecurrenceReason::Density => "frequency_too_high",
    };
    ScheduleInputError::new(code, error.detail.clone())
}

/// Normalizes one RRULE input or answers the mapped input error.
///
/// # Errors
///
/// The mapped syntax, zone, or density refusal.
pub fn normalize_rrule_input(value: &str) -> Result<String, ScheduleInputError> {
    super::rrule::normalize_rrule(value).map_err(|error| recurrence_input_error(&error))
}

/// Builds one RRULE record with its first committed occurrence (dsh
/// `createRRuleScheduleRecord`).
///
/// # Errors
///
/// The title, prompt, rule, range, or future refusals.
pub fn create_rrule_schedule_record(
    id: &str,
    title: &str,
    prompt: &str,
    rrule: &str,
    now: i64,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let normalized_title = schedule_title(&json!(title))?;
    let normalized_prompt = schedule_prompt(prompt)?;
    let prepared = RRule::parse(rrule, true).map_err(|error| recurrence_input_error(&error))?;
    first_rrule_record(id, &normalized_title, &normalized_prompt, &prepared, now)
}

/// Freezes an RRULE record whose scheduledAt is the first occurrence
/// strictly after `now` (dsh `firstRecord`).
fn first_rrule_record(
    id: &str,
    title: &str,
    prompt: &str,
    prepared: &RRule,
    now: i64,
) -> Result<ScheduleRecord, ScheduleInputError> {
    if !is_four_digit_instant_ms(now) {
        return Err(ScheduleInputError::new(
            "time_out_of_range",
            "The recurrence reference time is outside the supported range.",
        ));
    }
    let scheduled_at = prepared.next(now).ok_or_else(|| {
        ScheduleInputError::new(
            "not_future",
            "rrule must contain an occurrence strictly in the future.",
        )
    })?;
    Ok(ScheduleRecord::Rrule {
        id: id.to_owned(),
        title: title.to_owned(),
        prompt: prompt.to_owned(),
        rrule: prepared.expression().to_owned(),
        scheduled_at,
    })
}

/// Resolves one due RRULE record (dsh `resolveRRuleOccurrence`).
///
/// # Errors
///
/// The accepted-time, committed-floor, or stored-rule refusals.
pub fn resolve_rrule_occurrence(
    rrule: &str,
    scheduled_at: &str,
    accepted_at: i64,
) -> Result<RecurringOccurrence, ScheduleLogError> {
    if !is_four_digit_instant_ms(accepted_at) {
        return Err(ScheduleLogError(
            "rrule acceptedAt must be a representable four-digit-year instant".to_owned(),
        ));
    }
    let saved = decode_instant(scheduled_at)?;
    if accepted_at < saved {
        return Err(ScheduleLogError(
            "rrule dispatch cannot precede the active scheduledAt".to_owned(),
        ));
    }
    let parsed = RRule::parse(rrule, false)
        .map_err(|error| ScheduleLogError(format!("invalid schedule rrule: {}", error.detail)))?;
    let occurrence = parsed.resolve(saved, accepted_at);
    Ok(RecurringOccurrence {
        occurrence_at: occurrence.occurrence_at,
        next_scheduled_at: occurrence.next_scheduled_at,
    })
}

/// Renders an instant in the authoritative zone of any timing kind;
/// elapsed and absolute rules use UTC (dsh `formatScheduleLocalTime`).
#[must_use]
pub fn format_schedule_local_time(record: &ScheduleRecord, instant: &str) -> String {
    let Ok(epoch) = decode_instant(instant) else {
        return instant.to_owned();
    };
    let (zone_name, zone) = match record {
        ScheduleRecord::Rrule { rrule, .. } => RRule::parse(rrule, false).map_or_else(
            |_| ("UTC".to_owned(), TimeZone::UTC),
            |parsed| (parsed.time_zone().to_owned(), parsed.zone().clone()),
        ),
        ScheduleRecord::Daily { time_zone, .. }
        | ScheduleRecord::Weekly { time_zone, .. }
        | ScheduleRecord::Cron { time_zone, .. } => (
            canonicalize_time_zone_name(time_zone).unwrap_or_else(|_| "UTC".to_owned()),
            canonicalize_time_zone(time_zone).unwrap_or(TimeZone::UTC),
        ),
        ScheduleRecord::After { .. } | ScheduleRecord::At { .. } | ScheduleRecord::Every { .. } => {
            ("UTC".to_owned(), TimeZone::UTC)
        }
    };
    super::rrule::format_local_epoch(&zone, &zone_name, epoch)
}

/// Names the exact selector property each timing kind must carry (dsh
/// `validateTiming`).
fn timing_selector(kind: &str) -> Option<&'static str> {
    match kind {
        "after" => Some("after_seconds"),
        "at" => Some("at"),
        "every" => Some("every_seconds"),
        "daily" => Some("daily"),
        "weekly" => Some("weekly"),
        "cron" => Some("cron"),
        "rrule" => Some("rrule"),
        _ => None,
    }
}

/// Validates the exact typed timing selector shape (dsh `validateTiming`).
///
/// # Errors
///
/// A non-object, unknown discriminant, or wrong key set.
pub fn validate_timing(value: &Value) -> Result<(), ScheduleInputError> {
    let refusal = || {
        ScheduleInputError::new(
            "invalid_rule",
            "timing must contain exactly kind and its matching selector.",
        )
    };
    let object = value.as_object().ok_or_else(refusal)?;
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(refusal)?;
    let selector = timing_selector(kind).ok_or_else(refusal)?;
    if object.len() != 2 || !object.contains_key(selector) {
        return Err(refusal());
    }
    Ok(())
}

/// Constructs a current record from one typed timing selector (dsh
/// `createScheduleRecord`).
///
/// # Errors
///
/// The selector, content, rule, range, or future refusals.
pub fn create_schedule_record(
    id: &str,
    title: &str,
    prompt: &str,
    value: &Value,
    now: i64,
) -> Result<ScheduleRecord, ScheduleInputError> {
    validate_timing(value)?;
    match value.get("kind").and_then(Value::as_str).unwrap_or("") {
        "after" => create_after_schedule_record(
            id,
            prompt,
            value
                .get("after_seconds")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            now,
            title,
        ),
        "at" => create_at_schedule_record(id, prompt, &value["at"], now, title),
        "every" => {
            let Some(every_seconds) = value.get("every_seconds").and_then(Value::as_i64) else {
                return Err(ScheduleInputError::new(
                    "invalid_rule",
                    "every_seconds must be a safe integer.",
                ));
            };
            create_every_schedule_record(id, prompt, every_seconds, now, title)
        }
        "daily" => create_daily_schedule_record(id, prompt, &value["daily"], now, title),
        "weekly" => create_weekly_schedule_record(id, prompt, &value["weekly"], now, title),
        "cron" => create_cron_schedule_record(id, prompt, &value["cron"], now, title),
        "rrule" => create_rrule_schedule_record(
            id,
            title,
            prompt,
            value.get("rrule").and_then(Value::as_str).unwrap_or(""),
            now,
        ),
        _ => Err(ScheduleInputError::new(
            "invalid_rule",
            "timing must contain exactly kind and its matching selector.",
        )),
    }
}

/// Expresses a record's rule as editable typed timing (dsh `timingOf`).
#[must_use]
pub fn timing_of(record: &ScheduleRecord) -> Value {
    match record {
        ScheduleRecord::After { scheduled_at, .. } | ScheduleRecord::At { scheduled_at, .. } => {
            json!({ "kind": "at", "at": scheduled_at })
        }
        ScheduleRecord::Every { every_seconds, .. } => {
            json!({ "kind": "every", "every_seconds": every_seconds })
        }
        ScheduleRecord::Daily {
            time, time_zone, ..
        } => json!({
            "kind": "daily",
            "daily": { "time": time, "time_zone": time_zone },
        }),
        ScheduleRecord::Weekly {
            time,
            time_zone,
            weekdays,
            ..
        } => json!({
            "kind": "weekly",
            "weekly": {
                "time": time,
                "time_zone": time_zone,
                "weekdays": weekdays.iter().map(|weekday| i64::from(*weekday)).collect::<Vec<_>>(),
            },
        }),
        ScheduleRecord::Cron {
            expression,
            time_zone,
            ..
        } => json!({
            "kind": "cron",
            "cron": { "expression": expression, "time_zone": time_zone },
        }),
        ScheduleRecord::Rrule { rrule, .. } => json!({ "kind": "rrule", "rrule": rrule }),
    }
}

/// Normalizes typed timing for equivalence comparison (dsh
/// `normalizedTiming`).
///
/// # Errors
///
/// The selector or value refusals.
pub fn normalize_timing(value: &Value) -> Result<Value, ScheduleInputError> {
    validate_timing(value)?;
    match value.get("kind").and_then(Value::as_str).unwrap_or("") {
        "at" => Ok(json!({ "kind": "at", "at": parse_at_input(&value["at"])? })),
        "after" | "every" => Ok(value.clone()),
        "daily" => {
            let (time, time_zone) = parse_daily_input(&value["daily"])?;
            Ok(json!({ "kind": "daily", "time": time, "timeZone": time_zone }))
        }
        "weekly" => {
            let (time, time_zone, weekdays) = parse_weekly_input(&value["weekly"])?;
            Ok(json!({
                "kind": "weekly",
                "time": time,
                "timeZone": time_zone,
                "weekdays": weekdays.iter().map(|weekday| i64::from(*weekday)).collect::<Vec<_>>(),
            }))
        }
        "cron" => {
            let (expression, time_zone) = parse_cron_input(&value["cron"])?;
            Ok(json!({ "kind": "cron", "expression": expression, "timeZone": time_zone }))
        }
        "rrule" => {
            let rrule = value.get("rrule").and_then(Value::as_str).unwrap_or("");
            Ok(json!({ "kind": "rrule", "rrule": normalize_rrule_input(rrule)? }))
        }
        _ => Err(ScheduleInputError::new(
            "invalid_rule",
            "timing must contain exactly kind and its matching selector.",
        )),
    }
}

/// Applies a replacement title and prompt without touching the rule (dsh
/// `withContent`).
fn with_content(current: &ScheduleRecord, title: String, prompt: String) -> ScheduleRecord {
    if title == current.title() && prompt == current.prompt() {
        return current.clone();
    }
    let mut record = current.clone();
    match &mut record {
        ScheduleRecord::After {
            title: stored,
            prompt: stored_prompt,
            ..
        }
        | ScheduleRecord::At {
            title: stored,
            prompt: stored_prompt,
            ..
        }
        | ScheduleRecord::Every {
            title: stored,
            prompt: stored_prompt,
            ..
        }
        | ScheduleRecord::Daily {
            title: stored,
            prompt: stored_prompt,
            ..
        }
        | ScheduleRecord::Weekly {
            title: stored,
            prompt: stored_prompt,
            ..
        }
        | ScheduleRecord::Cron {
            title: stored,
            prompt: stored_prompt,
            ..
        }
        | ScheduleRecord::Rrule {
            title: stored,
            prompt: stored_prompt,
            ..
        } => {
            *stored = title;
            *stored_prompt = prompt;
        }
    }
    record
}

/// Keeps unchanged timing and committed targets, or re-arms through the
/// same constructor as creation (dsh `updateScheduleRecord`).
///
/// # Errors
///
/// The title, prompt, timing, rule, range, or future refusals.
pub fn update_schedule_record(
    current: &ScheduleRecord,
    patch: &Value,
    now: i64,
    resume: bool,
) -> Result<ScheduleRecord, ScheduleInputError> {
    let title = match patch.get("title") {
        Some(value) if !value.is_null() => schedule_title(value)?,
        _ => current.title().to_owned(),
    };
    let prompt = match patch.get("prompt") {
        Some(value) if !value.is_null() => {
            let raw = value.as_str().unwrap_or("");
            if raw.trim().is_empty() {
                return Err(ScheduleInputError::new(
                    "invalid_prompt",
                    "prompt must be non-empty after trimming.",
                ));
            }
            raw.trim().to_owned()
        }
        _ => current.prompt().to_owned(),
    };
    let timing_value = patch.get("timing");
    let timing = timing_value.map_or_else(|| timing_of(current), Clone::clone);
    validate_timing(&timing)?;
    let changed = timing_value.is_some()
        && normalize_timing(&timing)? != normalize_timing(&timing_of(current))?;
    let recompute = changed || resume;
    if let (
        ScheduleRecord::Rrule {
            id,
            rrule: current_rrule,
            scheduled_at,
            ..
        },
        Some("rrule"),
    ) = (current, timing.get("kind").and_then(Value::as_str))
    {
        let normalized_title = schedule_title(&json!(title))?;
        let normalized_prompt = schedule_prompt(&prompt)?;
        let prepared = if changed {
            let rrule = timing.get("rrule").and_then(Value::as_str).unwrap_or("");
            RRule::parse(rrule, true).map_err(|error| recurrence_input_error(&error))?
        } else {
            RRule::parse(current_rrule, false).map_err(|error| recurrence_input_error(&error))?
        };
        if recompute {
            return first_rrule_record(id, &normalized_title, &normalized_prompt, &prepared, now);
        }
        return Ok(ScheduleRecord::Rrule {
            id: id.clone(),
            title: normalized_title,
            prompt: normalized_prompt,
            rrule: prepared.expression().to_owned(),
            scheduled_at: scheduled_at.clone(),
        });
    }
    if recompute {
        return create_schedule_record(current.id(), &title, &prompt, &timing, now).map_err(
            |error| {
                if resume
                    && !changed
                    && error.code == "not_future"
                {
                    ScheduleInputError::new(
                        "not_future",
                        "This task has no future occurrence. Set a future schedule before resuming it.",
                    )
                } else {
                    error
                }
            },
        );
    }
    Ok(with_content(current, title, prompt))
}
