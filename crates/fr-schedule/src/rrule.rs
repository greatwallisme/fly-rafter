// Rust guideline compliant 2026-12-29
//! Bounded RFC 5545 recurrence over UTC or explicit local wall time
//! (dsh `packages/util/time/src/rrule.ts` + `recurrence.ts`).
//!
//! The parser accepts the dsh 0.4 RRULE subset and validates syntax,
//! combination, and enumeration cost before any occurrence search. The
//! evaluator enumerates one FREQ period at a time with calendar arithmetic
//! and resolves wall times through the rule's explicit zone (earlier
//! instant on overlaps, skipped nonexistent wall times).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;

use crate::domain::{
    MS_OF_MAX_FOUR_DIGIT_YEAR, canonical_instant, canonicalize_time_zone,
    canonicalize_time_zone_name, civil_from_days,
};

/// Largest accepted COUNT; a longer finite recurrence uses UNTIL.
const MAX_RRULE_COUNT: i64 = 1_000;

/// Largest number of occurrences that one FREQ period may generate: every
/// minute of one week.
const MAX_PERIOD_CANDIDATES: i64 = 10_080;

/// Largest number of BYSETPOS values.
const MAX_SET_POSITIONS: usize = 31;

/// Earliest DTSTART and UNTIL year.
const MIN_RRULE_YEAR: i64 = 100;

/// Milliseconds in one day.
pub(super) const DAY_MS: i64 = 86_400_000;

/// Largest safe integer (dsh `Number.MAX_SAFE_INTEGER`).
pub(super) const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// Latest wall time that the recurrence may generate or read as DTSTART.
pub(super) const LAST_RRULE_WALL_MS: i64 = 253_402_300_799_000;

/// Why recurrence content cannot be evaluated by the bounded engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecurrenceReason {
    /// Malformed syntax or an unsupported combination.
    Syntax,
    /// An invalid or unsupported zone.
    TimeZone,
    /// Too many occurrences per period or sub-minute spacing.
    Density,
}

/// One validation refusal from the shared recurrence parsers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecurrenceError {
    /// The stable rejection category.
    pub reason: RecurrenceReason,
    /// The stable diagnostic text.
    pub detail: String,
}

impl RecurrenceError {
    /// Builds one refusal.
    fn new(reason: RecurrenceReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

/// Latest admitted occurrence and the first future occurrence, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecurrenceOccurrence {
    /// Latest due UTC occurrence, never before the committed lower bound.
    pub occurrence_at: String,
    /// First strictly future UTC occurrence, omitted at exhaustion.
    pub next_scheduled_at: Option<String>,
}

/// The six enumerated frequencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Frequency {
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Frequency {
    /// Parses one FREQ token.
    fn parse(text: Option<&str>) -> Result<Self, RecurrenceError> {
        let Some(text) = text else {
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                "RRULE must contain FREQ.",
            ));
        };
        match text {
            "SECONDLY" => Err(RecurrenceError::new(
                RecurrenceReason::Density,
                "FREQ=SECONDLY is not supported; occurrences must be at least 60 seconds apart.",
            )),
            "MINUTELY" => Ok(Self::Minutely),
            "HOURLY" => Ok(Self::Hourly),
            "DAILY" => Ok(Self::Daily),
            "WEEKLY" => Ok(Self::Weekly),
            "MONTHLY" => Ok(Self::Monthly),
            "YEARLY" => Ok(Self::Yearly),
            _ => Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                "FREQ must be MINUTELY, HOURLY, DAILY, WEEKLY, MONTHLY, or YEARLY.",
            )),
        }
    }

    /// FREQ periods in one 400-year Gregorian cycle.
    pub(super) const fn cycle_periods(self) -> i64 {
        match self {
            Self::Minutely => 210_379_680,
            Self::Hourly => 3_506_328,
            Self::Daily => 146_097,
            Self::Weekly => 20_871,
            Self::Monthly => 4_800,
            Self::Yearly => 400,
        }
    }

    /// The label used in diagnostics.
    const fn label(self) -> &'static str {
        match self {
            Self::Minutely => "MINUTELY",
            Self::Hourly => "HOURLY",
            Self::Daily => "DAILY",
            Self::Weekly => "WEEKLY",
            Self::Monthly => "MONTHLY",
            Self::Yearly => "YEARLY",
        }
    }
}

/// Supported RRULE parts.
const SUPPORTED_PARTS: [&str; 14] = [
    "FREQ",
    "INTERVAL",
    "COUNT",
    "UNTIL",
    "WKST",
    "BYSECOND",
    "BYMINUTE",
    "BYHOUR",
    "BYDAY",
    "BYMONTHDAY",
    "BYYEARDAY",
    "BYWEEKNO",
    "BYMONTH",
    "BYSETPOS",
];

/// Numeric BY lists and their inclusive ranges.
const LIST_RANGES: [(&str, i64, i64); 8] = [
    ("BYSECOND", 0, 59),
    ("BYMINUTE", 0, 59),
    ("BYHOUR", 0, 23),
    ("BYMONTHDAY", -31, 31),
    ("BYYEARDAY", -366, 366),
    ("BYWEEKNO", -53, 53),
    ("BYMONTH", 1, 12),
    ("BYSETPOS", -366, 366),
];

/// RFC 5545 weekday codes; index 0 is Monday.
const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

/// One BYDAY selector: an optional ordinal and a weekday index (0 = Monday).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ByDaySelector {
    pub(super) ordinal: Option<i64>,
    pub(super) weekday: u8,
}

/// Decoded BYDAY values and their counts.
#[derive(Debug, Clone)]
pub(super) struct ByDay {
    pub(super) selectors: Vec<ByDaySelector>,
    pub(super) entries: i64,
    pub(super) ordinals: i64,
}

/// Decoded RRULE values used by the combination and cost checks.
#[derive(Debug, Clone)]
pub(super) struct RuleValues {
    pub(super) frequency: Frequency,
    pub(super) interval: i64,
    pub(super) count: Option<i64>,
    pub(super) until: Option<i64>,
    pub(super) week_start: u8,
    pub(super) lists: BTreeMap<&'static str, Vec<i64>>,
    pub(super) by_day: Option<ByDay>,
}

impl RuleValues {
    /// Reads one numeric list.
    pub(super) fn list(&self, key: &'static str) -> Option<&[i64]> {
        self.lists.get(key).map(Vec::as_slice)
    }

    /// Reads one numeric list's length, or the default 1.
    pub(super) fn list_len(&self, key: &'static str) -> i64 {
        self.lists
            .get(key)
            .map_or(1, |values| i64::try_from(values.len()).unwrap_or(i64::MAX))
    }
}

/// One validated rule and its evaluation inputs.
#[derive(Debug, Clone)]
pub(super) struct Prepared {
    /// Trimmed two-line input; stored records keep this text.
    pub(super) normalized: String,
    /// Canonical zone; `UTC` when DTSTART ends in Z.
    pub(super) time_zone: String,
    /// The resolved zone.
    pub(super) zone: TimeZone,
    /// DTSTART wall time as UTC-shaped epoch milliseconds.
    pub(super) start: i64,
    /// Parsed FREQ.
    pub(super) frequency: Frequency,
    /// Positive interval.
    pub(super) interval: i64,
    /// WKST index; 0 is Monday.
    pub(super) week_start: u8,
    /// Optional COUNT.
    pub(super) count: Option<i64>,
    /// UNTIL instant, or the latest four-digit-year instant.
    pub(super) limit: i64,
    /// Evaluation values with DTSTART defaults applied.
    pub(super) values: RuleValues,
    /// Cached existence check.
    pub(super) has_candidate: OnceLock<bool>,
}

/// Parsed two-line DTSTART/RRULE value with bounded occurrence arithmetic.
#[derive(Debug, Clone)]
pub struct RRule {
    prepared: Prepared,
}

/// Whether a string is a basic `YYYYMMDDTHHMMSS` date-time.
fn is_basic_datetime(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 15
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'T'
        && bytes[9..].iter().all(u8::is_ascii_digit)
}

/// Whether a DTSTART line carries a UTC `Z` basic date-time.
fn is_dtstart_utc(line: &str) -> bool {
    line.strip_prefix("DTSTART:")
        .and_then(|rest| rest.strip_suffix('Z'))
        .is_some_and(is_basic_datetime)
}

/// The zone and basic date-time of a `DTSTART;TZID=...` line.
fn zoned_dtstart(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("DTSTART;TZID=")?;
    let (zone, basic) = rest.split_once(':')?;
    (!zone.is_empty() && !zone.contains(';') && is_basic_datetime(basic)).then_some((zone, basic))
}

/// Whether a string is a basic UTC date-time ending in `Z`.
fn is_basic_utc(text: &str) -> bool {
    text.strip_suffix('Z').is_some_and(is_basic_datetime)
}

/// Whether a string is a non-empty unsigned integer.
fn is_unsigned_integer(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether a string is a signed integer (`+`/`-` optional).
fn is_signed_integer(text: &str) -> bool {
    let digits = text
        .strip_prefix('+')
        .or_else(|| text.strip_prefix('-'))
        .unwrap_or(text);
    is_unsigned_integer(digits)
}

/// Whether a string is a BYDAY selector (`[+-]?N?` plus a weekday code).
fn is_weekday_selector(text: &str) -> bool {
    if text.len() < 2 {
        return false;
    }
    let (prefix, weekday) = text.split_at(text.len() - 2);
    if !WEEKDAYS.contains(&weekday) {
        return false;
    }
    if prefix.is_empty() {
        return true;
    }
    let digits = prefix
        .strip_prefix('+')
        .or_else(|| prefix.strip_prefix('-'))
        .unwrap_or(prefix);
    if !is_unsigned_integer(digits) || digits.starts_with('0') {
        return false;
    }
    digits
        .parse::<i64>()
        .is_ok_and(|value| (1..=53).contains(&value))
}

/// Epoch day of a civil date (Hinnant algorithm).
pub(super) const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Whether a year is a Gregorian leap year.
const fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in one month of a year.
pub(super) const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days in one year.
pub(super) const fn days_in_year(year: i64) -> i64 {
    if is_leap(year) { 366 } else { 365 }
}

/// Weekday index of an epoch day, Monday 0 through Sunday 6 (epoch day 0
/// is Thursday).
pub(super) fn weekday_of_day(day: i64) -> u8 {
    u8::try_from((day + 3).rem_euclid(7)).unwrap_or(0)
}

/// The epoch day of the week start at or before a day.
pub(super) fn week_start_day(day: i64, week_start: u8) -> i64 {
    day - (day + 3 - i64::from(week_start)).rem_euclid(7)
}

/// Year and month of an epoch day.
pub(super) fn year_month_of_day(day: i64) -> (i64, i64) {
    let (year, month, _) = civil_from_days(day);
    (year, i64::from(month))
}

/// Splits UTC-shaped epoch milliseconds into civil fields.
pub(super) fn civil_of_wall(wall: i64) -> (i64, i64, i64, i64, i64, i64) {
    let day = wall.div_euclid(DAY_MS);
    let millis = wall.rem_euclid(DAY_MS);
    let (year, month, date) = civil_from_days(day);
    let seconds = millis / 1_000;
    (
        year,
        i64::from(month),
        i64::from(date),
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60,
    )
}

/// Builds a UTC-shaped wall time from civil fields.
const fn wall_of_civil(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
) -> i64 {
    days_from_civil(year, month, day) * DAY_MS + (hour * 3_600 + minute * 60 + second) * 1_000
}

/// Reads one basic `YYYYMMDDTHHMMSS` field as UTC-shaped epoch milliseconds.
fn basic_time(field: &str, text: &str) -> Result<i64, RecurrenceError> {
    let message =
        format!("{field} must be a real calendar date and time in years 0100 through 9999.");
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        text.get(range).and_then(|slice| slice.parse::<i64>().ok())
    };
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        digits(0..4),
        digits(4..6),
        digits(6..8),
        digits(9..11),
        digits(11..13),
        digits(13..15),
    ) else {
        return Err(RecurrenceError::new(RecurrenceReason::Syntax, message));
    };
    if year < MIN_RRULE_YEAR {
        return Err(RecurrenceError::new(RecurrenceReason::Syntax, message));
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the four-digit year and two-digit fields fit the civil constructors"
    )]
    let (year_i16, month_i8, day_i8, hour_i8, minute_i8, second_i8) = (
        year as i16,
        month as i8,
        day as i8,
        hour as i8,
        minute as i8,
        second as i8,
    );
    if Date::new(year_i16, month_i8, day_i8).is_err()
        || Time::new(hour_i8, minute_i8, second_i8, 0).is_err()
    {
        return Err(RecurrenceError::new(RecurrenceReason::Syntax, message));
    }
    Ok(wall_of_civil(year, month, day, hour, minute, second))
}

/// Splits the input into its trimmed DTSTART and RRULE lines.
fn recurrence_lines(value: &str) -> Result<(String, String), RecurrenceError> {
    let lines: Vec<String> = value
        .replace("\r\n", "\n")
        .lines()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    match lines.as_slice() {
        [start, rule] if start.starts_with("DTSTART") && rule.starts_with("RRULE:") => {
            Ok((start.clone(), rule.clone()))
        }
        _ => Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "rrule must contain one DTSTART line followed by one RRULE line.",
        )),
    }
}

/// Canonicalizes one TZID value or answers the shared zone refusal.
fn validated_zone(value: &str) -> Result<(String, TimeZone), RecurrenceError> {
    let zone = canonicalize_time_zone(value).map_err(|_error| {
        RecurrenceError::new(
            RecurrenceReason::TimeZone,
            "TZID must be UTC or a valid IANA Area/Location name.",
        )
    })?;
    let name = canonicalize_time_zone_name(value).map_err(|_error| {
        RecurrenceError::new(
            RecurrenceReason::TimeZone,
            "TZID must be UTC or a valid IANA Area/Location name.",
        )
    })?;
    Ok((name, zone))
}

/// Reads DTSTART as its canonical zone and UTC-shaped wall time.
fn parse_start(line: &str) -> Result<(String, TimeZone, i64), RecurrenceError> {
    if is_dtstart_utc(line) {
        let start = basic_time(
            "DTSTART",
            &line[line.len().saturating_sub(16)..line.len() - 1],
        )?;
        return Ok(("UTC".to_owned(), TimeZone::UTC, start));
    }
    let Some((zone_text, basic)) = zoned_dtstart(line) else {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "DTSTART must use UTC with Z or a local date-time with an explicit TZID.",
        ));
    };
    let (name, zone) = validated_zone(zone_text)?;
    let start = basic_time("DTSTART", basic)?;
    Ok((name, zone, start))
}

/// Splits the RRULE line into its parts.
fn rule_parts(line: &str) -> Result<BTreeMap<String, String>, RecurrenceError> {
    let mut parts = BTreeMap::new();
    for component in line.trim_start_matches("RRULE:").split(';') {
        let Some(separator) = component.find('=') else {
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                "RRULE fields must be non-empty and unique.",
            ));
        };
        let key = &component[..separator];
        let text = &component[separator + 1..];
        if separator == 0 || text.is_empty() || parts.contains_key(key) {
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                "RRULE fields must be non-empty and unique.",
            ));
        }
        if !SUPPORTED_PARTS.contains(&key) {
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                format!("RRULE supports only {}.", SUPPORTED_PARTS.join(", ")),
            ));
        }
        parts.insert(key.to_owned(), text.to_owned());
    }
    Ok(parts)
}

/// Reads an optional unsigned part from 1 through max.
fn positive_value(
    text: Option<&str>,
    max: i64,
    message: &str,
) -> Result<Option<i64>, RecurrenceError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let value = text.parse::<i64>().ok();
    if !is_unsigned_integer(text) || value.is_none_or(|value| value < 1 || value > max) {
        return Err(RecurrenceError::new(RecurrenceReason::Syntax, message));
    }
    Ok(value)
}

/// Reads an optional UNTIL as an actual UTC instant.
fn until_of(text: Option<&str>) -> Result<Option<i64>, RecurrenceError> {
    let Some(text) = text else {
        return Ok(None);
    };
    if !is_basic_utc(text) {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "UNTIL must be an absolute UTC date-time ending in Z.",
        ));
    }
    Ok(Some(basic_time(
        "UNTIL",
        &text[..text.len().saturating_sub(1)],
    )?))
}

/// Reads WKST as a weekday index; RFC 5545 defaults it to Monday.
fn week_start_of(text: Option<&str>) -> Result<u8, RecurrenceError> {
    let code = text.unwrap_or("MO");
    WEEKDAYS
        .iter()
        .position(|weekday| *weekday == code)
        .map(|index| u8::try_from(index).unwrap_or(0))
        .ok_or_else(|| {
            RecurrenceError::new(
                RecurrenceReason::Syntax,
                "WKST must be MO, TU, WE, TH, FR, SA, or SU.",
            )
        })
}

/// Reads one numeric BY list whose values are unique and in range.
fn list_values(key: &str, text: &str, min: i64, max: i64) -> Result<Vec<i64>, RecurrenceError> {
    let signed = min < 0;
    let mut values = Vec::new();
    for item in text.split(',') {
        let grammar_ok = if signed {
            is_signed_integer(item)
        } else {
            is_unsigned_integer(item)
        };
        let value = item.parse::<i64>().ok();
        if !grammar_ok
            || value.is_none_or(|value| value < min || value > max || (signed && value == 0))
        {
            let excluding = if signed { ", excluding 0" } else { "" };
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                format!("{key} values must be integers from {min} to {max}{excluding}."),
            ));
        }
        if let Some(value) = value {
            if values.contains(&value) {
                return Err(RecurrenceError::new(
                    RecurrenceReason::Syntax,
                    format!("{key} values must be unique."),
                ));
            }
            values.push(value);
        }
    }
    Ok(values)
}

/// Reads an optional BYDAY list; `+2TU` and `2TU` select the same day.
fn by_day_of(text: Option<&str>) -> Result<Option<ByDay>, RecurrenceError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let mut selectors = Vec::new();
    let mut seen = Vec::new();
    let mut ordinals = 0_i64;
    for selector in text.split(',') {
        if !is_weekday_selector(selector) {
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                "BYDAY contains an invalid weekday selector.",
            ));
        }
        let weekday_code = selector
            .get(selector.len().saturating_sub(2)..)
            .unwrap_or("");
        let weekday = WEEKDAYS
            .iter()
            .position(|weekday| *weekday == weekday_code)
            .and_then(|index| u8::try_from(index).ok())
            .unwrap_or(0);
        let ordinal_text = selector
            .get(..selector.len().saturating_sub(2))
            .unwrap_or("");
        let ordinal = if ordinal_text.is_empty() {
            None
        } else {
            ordinals += 1;
            ordinal_text.parse::<i64>().ok()
        };
        let key = (ordinal.unwrap_or(0), weekday);
        if seen.contains(&key) {
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                "BYDAY values must be unique.",
            ));
        }
        seen.push(key);
        selectors.push(ByDaySelector { ordinal, weekday });
    }
    let entries = i64::try_from(selectors.len()).unwrap_or(i64::MAX);
    Ok(Some(ByDay {
        selectors,
        entries,
        ordinals,
    }))
}

/// Decodes every RRULE part value.
fn rule_values(parts: &BTreeMap<String, String>) -> Result<RuleValues, RecurrenceError> {
    let frequency = Frequency::parse(parts.get("FREQ").map(String::as_str))?;
    let interval = positive_value(
        parts.get("INTERVAL").map(String::as_str),
        MAX_SAFE_INTEGER,
        "INTERVAL must be a positive safe integer.",
    )?
    .unwrap_or(1);
    let count = positive_value(
        parts.get("COUNT").map(String::as_str),
        MAX_RRULE_COUNT,
        "COUNT must be an integer from 1 to 1000; use UNTIL for a longer finite recurrence.",
    )?;
    let until = until_of(parts.get("UNTIL").map(String::as_str))?;
    let week_start = week_start_of(parts.get("WKST").map(String::as_str))?;
    let mut lists = BTreeMap::new();
    for (key, min, max) in LIST_RANGES {
        if let Some(text) = parts.get(key) {
            lists.insert(key, list_values(key, text, min, max)?);
        }
    }
    let by_day = by_day_of(parts.get("BYDAY").map(String::as_str))?;
    Ok(RuleValues {
        frequency,
        interval,
        count,
        until,
        week_start,
        lists,
        by_day,
    })
}

/// Rejects a part combination that RFC 5545 forbids or that breaks the
/// 60-second occurrence spacing.
fn check_combination(values: &RuleValues) -> Result<(), RecurrenceError> {
    let frequency = values.frequency;
    let ordinals = values.by_day.as_ref().map_or(0, |by_day| by_day.ordinals);
    if values.count.is_some() && values.until.is_some() {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "RRULE must not contain both COUNT and UNTIL.",
        ));
    }
    if values.list_len("BYSECOND") > 1 {
        return Err(RecurrenceError::new(
            RecurrenceReason::Density,
            "BYSECOND must contain one value; occurrences must be at least 60 seconds apart.",
        ));
    }
    if matches!(frequency, Frequency::Minutely | Frequency::Hourly)
        && (!values.lists.is_empty() || values.by_day.is_some())
    {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            format!(
                "FREQ={} does not support BY rule parts; use FREQ=DAILY or FREQ=WEEKLY with BYHOUR and BYMINUTE.",
                frequency.label()
            ),
        ));
    }
    for key in ["BYWEEKNO", "BYYEARDAY"] {
        if values.lists.contains_key(key) && frequency != Frequency::Yearly {
            return Err(RecurrenceError::new(
                RecurrenceReason::Syntax,
                format!("{key} requires FREQ=YEARLY."),
            ));
        }
    }
    if values.lists.contains_key("BYMONTHDAY")
        && !matches!(frequency, Frequency::Monthly | Frequency::Yearly)
    {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "BYMONTHDAY requires FREQ=MONTHLY or FREQ=YEARLY.",
        ));
    }
    if ordinals > 0 && !matches!(frequency, Frequency::Monthly | Frequency::Yearly) {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "BYDAY ordinals require FREQ=MONTHLY or FREQ=YEARLY.",
        ));
    }
    if ordinals > 0 && values.lists.contains_key("BYWEEKNO") {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "BYDAY ordinals cannot be combined with BYWEEKNO.",
        ));
    }
    if values.lists.contains_key("BYSETPOS") && values.lists.len() == 1 && values.by_day.is_none() {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            "BYSETPOS requires another BY rule part.",
        ));
    }
    Ok(())
}

/// Upper bound on BYDAY days in one month or year.
fn by_day_days(by_day: Option<&ByDay>, per_weekday: i64) -> i64 {
    by_day.map_or(i64::MAX, |by_day| {
        by_day.ordinals + per_weekday * (by_day.entries - by_day.ordinals)
    })
}

/// Upper bound on the days that one FREQ period selects.
fn period_days(values: &RuleValues) -> i64 {
    let size_or_max = |key: &'static str| {
        values.lists.get(key).map_or(i64::MAX, |list| {
            i64::try_from(list.len()).unwrap_or(i64::MAX)
        })
    };
    match values.frequency {
        Frequency::Minutely | Frequency::Hourly | Frequency::Daily => 1,
        Frequency::Weekly => 7.min(by_day_days(values.by_day.as_ref(), 1)),
        Frequency::Monthly => 31
            .min(size_or_max("BYMONTHDAY"))
            .min(by_day_days(values.by_day.as_ref(), 5)),
        Frequency::Yearly => {
            let months = values.lists.get("BYMONTH").map_or(i64::MAX, |list| {
                i64::try_from(list.len()).unwrap_or(i64::MAX)
            });
            if months == i64::MAX {
                366_i64
                    .min(size_or_max("BYYEARDAY"))
                    .min(12_i64.saturating_mul(size_or_max("BYMONTHDAY")))
                    .min(9_i64.saturating_mul(size_or_max("BYWEEKNO")))
                    .min(by_day_days(values.by_day.as_ref(), 53))
            } else {
                (31_i64.saturating_mul(months))
                    .min(size_or_max("BYYEARDAY"))
                    .min(months.saturating_mul(size_or_max("BYMONTHDAY")))
                    .min(9_i64.saturating_mul(size_or_max("BYWEEKNO")))
                    .min(months.saturating_mul(by_day_days(values.by_day.as_ref(), 5)))
            }
        }
    }
}

/// Rejects a rule whose FREQ period can generate more occurrences than one
/// enumeration may visit.
fn check_cost(
    values: &RuleValues,
    reject_ineffective_set_positions: bool,
) -> Result<(), RecurrenceError> {
    let times = values
        .list_len("BYHOUR")
        .saturating_mul(values.list_len("BYMINUTE"))
        .saturating_mul(values.list_len("BYSECOND"));
    let candidates = period_days(values).saturating_mul(times);
    if candidates > MAX_PERIOD_CANDIDATES {
        return Err(RecurrenceError::new(
            RecurrenceReason::Density,
            format!(
                "One FREQ period of this RRULE can contain up to {candidates} occurrences; the limit is {MAX_PERIOD_CANDIDATES}."
            ),
        ));
    }
    let positions = values.list("BYSETPOS").unwrap_or(&[]);
    if reject_ineffective_set_positions && candidates == 1 && !positions.is_empty() {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            format!(
                "BYSETPOS has no effect because one FREQ={} period of this RRULE contains at most 1 occurrence. BYSETPOS selects among the occurrences of one period; for example, FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1 selects the last weekday of each month.",
                values.frequency.label()
            ),
        ));
    }
    if positions.len() > MAX_SET_POSITIONS {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            format!("BYSETPOS must contain at most {MAX_SET_POSITIONS} values."),
        ));
    }
    if positions.iter().any(|position| position.abs() > candidates) {
        return Err(RecurrenceError::new(
            RecurrenceReason::Syntax,
            format!(
                "BYSETPOS values must be from 1 to {candidates} or from -{candidates} to -1; one FREQ period of this RRULE contains at most {candidates} occurrences."
            ),
        ));
    }
    Ok(())
}

/// Parts that DTSTART derives when a DAILY or longer rule omits them.
fn start_defaults(values: &RuleValues, start: i64) -> BTreeMap<String, String> {
    let mut defaults = BTreeMap::new();
    if matches!(values.frequency, Frequency::Minutely | Frequency::Hourly) {
        return defaults;
    }
    let (year, month, day, hour, minute, second) = civil_of_wall(start);
    if !values.lists.contains_key("BYHOUR") {
        defaults.insert("BYHOUR".to_owned(), hour.to_string());
    }
    if !values.lists.contains_key("BYMINUTE") {
        defaults.insert("BYMINUTE".to_owned(), minute.to_string());
    }
    if !values.lists.contains_key("BYSECOND") {
        defaults.insert("BYSECOND".to_owned(), second.to_string());
    }
    if values.by_day.is_some()
        || values.lists.contains_key("BYMONTHDAY")
        || values.lists.contains_key("BYYEARDAY")
        || values.lists.contains_key("BYWEEKNO")
    {
        return defaults;
    }
    let start_day = days_from_civil(year, month, day);
    if values.frequency == Frequency::Weekly {
        let weekday = weekday_of_day(start_day);
        defaults.insert(
            "BYDAY".to_owned(),
            WEEKDAYS
                .get(usize::from(weekday))
                .copied()
                .unwrap_or("MO")
                .to_owned(),
        );
    }
    if matches!(values.frequency, Frequency::Monthly | Frequency::Yearly) {
        defaults.insert("BYMONTHDAY".to_owned(), day.to_string());
    }
    if values.frequency == Frequency::Yearly && !values.lists.contains_key("BYMONTH") {
        defaults.insert("BYMONTH".to_owned(), month.to_string());
    }
    defaults
}

/// Validates a rule completely, then derives its evaluation inputs.
fn prepare_rrule(
    value: &str,
    reject_ineffective_set_positions: bool,
) -> Result<Prepared, RecurrenceError> {
    let (start_line, rule_line) = recurrence_lines(value)?;
    let (time_zone, zone, start) = parse_start(&start_line)?;
    let parts = rule_parts(&rule_line)?;
    let values = rule_values(&parts)?;
    check_combination(&values)?;
    let mut recurrence_parts = parts;
    for (key, text) in start_defaults(&values, start) {
        recurrence_parts.insert(key, text);
    }
    let recurrence_values = rule_values(&recurrence_parts)?;
    check_cost(&recurrence_values, reject_ineffective_set_positions)?;
    Ok(Prepared {
        normalized: format!("{start_line}\n{rule_line}"),
        time_zone,
        zone,
        start,
        frequency: values.frequency,
        interval: values.interval,
        week_start: values.week_start,
        count: values.count,
        limit: values.until.unwrap_or(MS_OF_MAX_FOUR_DIGIT_YEAR),
        values: recurrence_values,
        has_candidate: OnceLock::new(),
    })
}

impl RRule {
    /// Validates syntax and enumeration cost before any occurrence search.
    ///
    /// # Errors
    ///
    /// A syntax, zone, or density refusal with the stable detail text.
    pub fn parse(
        expression: &str,
        reject_ineffective_set_positions: bool,
    ) -> Result<Self, RecurrenceError> {
        Ok(Self {
            prepared: prepare_rrule(expression, reject_ineffective_set_positions)?,
        })
    }

    /// Trimmed two-line expression; DTSTART owns the zone and anchor.
    #[must_use]
    pub fn expression(&self) -> &str {
        &self.prepared.normalized
    }

    /// Canonical zone from DTSTART, or UTC for a Z start.
    #[must_use]
    pub fn time_zone(&self) -> &str {
        &self.prepared.time_zone
    }

    /// The resolved zone of DTSTART.
    #[must_use]
    pub const fn zone(&self) -> &TimeZone {
        &self.prepared.zone
    }

    /// First occurrence strictly after the explicit lower bound, or
    /// exhaustion.
    #[must_use]
    pub fn next(&self, after: i64) -> Option<String> {
        if !self.prepared.has_candidate() {
            return None;
        }
        let next = self.prepared.count.map_or_else(
            || {
                let from_wall = self.prepared.wall_of(after);
                self.prepared.scan_next(after, from_wall)
            },
            |count| self.prepared.count_window(after, count).1,
        )?;
        Some(canonical_instant(next))
    }

    /// Latest due occurrence and first future occurrence, retaining the
    /// committed floor.
    #[must_use]
    pub fn resolve(&self, saved: i64, accepted: i64) -> RecurrenceOccurrence {
        let (latest, next) = if !self.prepared.has_candidate() {
            (None, None)
        } else if let Some(count) = self.prepared.count {
            self.prepared.count_window(accepted, count)
        } else {
            self.prepared.resolve_window(saved, accepted)
        };
        let occurrence = latest.unwrap_or(saved).max(saved);
        RecurrenceOccurrence {
            occurrence_at: canonical_instant(occurrence),
            next_scheduled_at: next.map(canonical_instant),
        }
    }

    /// Renders one instant in this rule's zone with its numeric offset
    /// (dsh `formatScheduleLocalTime`).
    #[must_use]
    pub fn format_local_time(&self, instant: &str) -> String {
        let Ok(epoch) = crate::domain::decode_instant(instant) else {
            return instant.to_owned();
        };
        format_local_epoch(&self.prepared.zone, &self.prepared.time_zone, epoch)
    }
}

/// Formats one epoch millisecond instant as local ISO date-time with a
/// numeric offset, truncated to seconds.
#[must_use]
pub fn format_local_epoch(zone: &TimeZone, zone_name: &str, epoch: i64) -> String {
    let wall = if zone_name == "UTC" {
        epoch
    } else {
        Timestamp::from_millisecond(epoch).map_or(epoch, |timestamp| {
            epoch + i64::from(zone.to_offset(timestamp).seconds()) * 1_000
        })
    };
    let offset_ms = wall - epoch;
    let (year, month, day, hour, minute, second) = civil_of_wall(wall);
    let offset_seconds = offset_ms / 1_000;
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let absolute = offset_seconds.abs();
    let offset_hours = absolute / 3_600;
    let offset_minutes = (absolute % 3_600) / 60;
    let offset_secs = absolute % 60;
    if offset_secs == 0 {
        format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{offset_hours:02}:{offset_minutes:02}"
        )
    } else {
        format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{offset_hours:02}:{offset_minutes:02}:{offset_secs:02}"
        )
    }
}

/// Validates and normalizes the supported RFC 5545 recurrence content.
///
/// # Errors
///
/// The parser refusal.
pub fn normalize_rrule(value: &str) -> Result<String, RecurrenceError> {
    Ok(RRule::parse(value, false)?.expression().to_owned())
}

/// `Date.parse`-equivalent epoch read for a stored canonical instant.
#[must_use]
pub fn instant_ms(value: &str) -> Option<i64> {
    crate::domain::decode_instant(value).ok()
}
