// Rust guideline compliant 2026-12-29
//! The RRULE parser and evaluator regressions (dsh util/time rrule specs).

use crate::rrule::*;

fn rule(body: &str) -> String {
    format!("DTSTART:20260916T010000Z\nRRULE:{body}")
}

fn rule_at(body: &str, start: &str) -> String {
    format!("{start}\nRRULE:{body}")
}

const NOW: i64 = 1_789_516_800_000; // 2026-09-16T00:00:00.000Z

fn parsed(value: &str) -> RRule {
    RRule::parse(value, false).unwrap_or_else(|error| panic!("{}", error.detail))
}

fn first(value: &str, at: i64) -> Option<String> {
    parsed(value).next(at)
}

fn after(value: &str, instant: &str) -> Option<String> {
    first(value, instant_ms(instant).expect("instant parses"))
}

fn resolve(value: &str, scheduled: &str, accepted: &str) -> RecurrenceOccurrence {
    parsed(value).resolve(
        instant_ms(scheduled).expect("saved parses"),
        instant_ms(accepted).expect("accepted parses"),
    )
}

#[test]
fn keeps_the_trimmed_lines_and_zone_as_written() {
    let daily = rule("FREQ=DAILY");
    assert_eq!(
        normalize_rrule(&format!(" {daily}\r\n\n ")).expect("normalizes"),
        daily
    );
    let eastern = rule_at("FREQ=DAILY", "DTSTART;TZID=US/Eastern:20260916T010000");
    let parsed = parsed(&eastern);
    assert_eq!(parsed.expression(), eastern);
    assert_eq!(parsed.time_zone(), "America/New_York");
    assert_eq!(
        first(&eastern, NOW).as_deref(),
        Some("2026-09-16T05:00:00.000Z")
    );
}

#[test]
fn fills_omitted_parts_from_dtstart() {
    assert_eq!(
        after(
            &rule_at("FREQ=WEEKLY", "DTSTART:20260916T013000Z"),
            "2027-03-01T00:00:00.000Z"
        )
        .as_deref(),
        Some("2027-03-03T01:30:00.000Z")
    );
    let weekdays = rule("FREQ=WEEKLY;BYDAY=MO,FR");
    assert_eq!(
        after(&weekdays, "2026-09-16T01:00:00.000Z").as_deref(),
        Some("2026-09-18T01:00:00.000Z")
    );
    assert_eq!(
        after(&weekdays, "2026-09-18T01:00:00.000Z").as_deref(),
        Some("2026-09-21T01:00:00.000Z")
    );
    let month_end = rule_at("FREQ=MONTHLY", "DTSTART:20260131T010000Z");
    assert_eq!(
        first(&month_end, NOW).as_deref(),
        Some("2026-10-31T01:00:00.000Z")
    );
    assert_eq!(
        after(&month_end, "2026-01-31T01:00:00.000Z").as_deref(),
        Some("2026-03-31T01:00:00.000Z")
    );
    assert_eq!(
        first(&rule_at("FREQ=YEARLY", "DTSTART:20240229T010000Z"), NOW).as_deref(),
        Some("2028-02-29T01:00:00.000Z")
    );
    assert_eq!(
        first(&rule("FREQ=YEARLY;BYMONTH=1,7"), NOW).as_deref(),
        Some("2027-01-16T01:00:00.000Z")
    );
}

#[test]
fn enumerates_times_in_ascending_order() {
    let start = "DTSTART:20260101T000000Z";
    assert_eq!(
        after(
            &rule_at("FREQ=DAILY;BYHOUR=18,9;BYMINUTE=0;BYSECOND=0", start),
            "2026-01-01T08:00:00.000Z"
        )
        .as_deref(),
        Some("2026-01-01T09:00:00.000Z")
    );
    assert_eq!(
        after(
            &rule_at("FREQ=DAILY;BYHOUR=9;BYMINUTE=30,10;BYSECOND=0", start),
            "2026-01-01T09:05:00.000Z"
        )
        .as_deref(),
        Some("2026-01-01T09:10:00.000Z")
    );
}

#[test]
fn aligns_interval_periods_and_week_start() {
    let start = "DTSTART;TZID=America/New_York:19970805T090000";
    let from_monday = [
        "1997-08-05T13:00:00.000Z",
        "1997-08-10T13:00:00.000Z",
        "1997-08-19T13:00:00.000Z",
        "1997-08-24T13:00:00.000Z",
    ];
    let from_sunday = [
        "1997-08-05T13:00:00.000Z",
        "1997-08-17T13:00:00.000Z",
        "1997-08-19T13:00:00.000Z",
        "1997-08-31T13:00:00.000Z",
    ];
    for (week_start, expected) in [("MO", from_monday), ("SU", from_sunday)] {
        let body = format!("FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,SU;WKST={week_start}");
        let mut cursor = "1997-08-05T12:00:00.000Z".to_owned();
        let mut got = Vec::new();
        for _ in 0..4 {
            let next = after(&rule_at(&format!("{body};COUNT=4"), start), &cursor)
                .expect("next occurrence");
            got.push(next.clone());
            cursor = next;
        }
        assert_eq!(got, expected, "WKST={week_start}");
    }
    assert_eq!(
        after(
            &rule_at(
                "FREQ=HOURLY;INTERVAL=5",
                "DTSTART;TZID=Asia/Singapore:20260916T090000"
            ),
            "2026-09-17T00:00:00.000Z"
        )
        .as_deref(),
        Some("2026-09-17T02:00:00.000Z")
    );
    let long_cycle = rule("FREQ=YEARLY;INTERVAL=401");
    assert_eq!(
        first(&long_cycle, NOW).as_deref(),
        Some("2026-09-16T01:00:00.000Z")
    );
    assert_eq!(
        after(&long_cycle, "2026-09-16T01:00:00.000Z").as_deref(),
        Some("2427-09-16T01:00:00.000Z")
    );
}

#[test]
fn counts_sparse_and_bysetpos_rules_once() {
    let leap_mondays = rule_at(
        "FREQ=YEARLY;COUNT=1000;BYMONTH=2;BYMONTHDAY=29;BYDAY=MO",
        "DTSTART:01000101T000000Z",
    );
    assert_eq!(
        first(&leap_mondays, NOW).as_deref(),
        Some("2044-02-29T00:00:00.000Z")
    );
    assert_eq!(
        resolve(
            &leap_mondays,
            "2044-02-29T00:00:00.000Z",
            "2044-03-01T00:00:00.000Z"
        ),
        RecurrenceOccurrence {
            occurrence_at: "2044-02-29T00:00:00.000Z".to_owned(),
            next_scheduled_at: Some("2072-02-29T00:00:00.000Z".to_owned()),
        }
    );
    for positions in ["2,-3", "-3,2"] {
        let counted = rule_at(
            &format!("FREQ=WEEKLY;BYHOUR=2,3;BYDAY=WE,SA;BYSETPOS={positions};COUNT=4"),
            "DTSTART:20260107T020000Z",
        );
        let expected = [
            "2026-01-07T03:00:00.000Z",
            "2026-01-14T03:00:00.000Z",
            "2026-01-21T03:00:00.000Z",
            "2026-01-28T03:00:00.000Z",
        ];
        let mut cursor = "2026-01-07T00:00:00.000Z".to_owned();
        let mut got = Vec::new();
        for _ in 0..4 {
            let next = after(&counted, &cursor).expect("next");
            got.push(next.clone());
            cursor = next;
        }
        assert_eq!(got, expected, "positions {positions}");
    }
}

#[test]
fn resolves_latest_and_next_and_handles_dst() {
    let daily = rule("FREQ=DAILY");
    assert_eq!(
        resolve(
            &daily,
            "2026-09-16T01:00:00.000Z",
            "2026-09-18T12:00:00.000Z"
        ),
        RecurrenceOccurrence {
            occurrence_at: "2026-09-18T01:00:00.000Z".to_owned(),
            next_scheduled_at: Some("2026-09-19T01:00:00.000Z".to_owned()),
        }
    );
    let fallback = rule_at(
        "FREQ=DAILY",
        "DTSTART;TZID=America/New_York:20261101T013000",
    );
    assert_eq!(
        first(
            &fallback,
            instant_ms("2026-11-01T00:00:00.000Z").expect("now")
        )
        .as_deref(),
        Some("2026-11-01T05:30:00.000Z")
    );
    assert_eq!(
        resolve(
            &fallback,
            "2026-11-01T05:30:00.000Z",
            "2026-11-01T06:15:00.000Z"
        ),
        RecurrenceOccurrence {
            occurrence_at: "2026-11-01T05:30:00.000Z".to_owned(),
            next_scheduled_at: Some("2026-11-02T06:30:00.000Z".to_owned()),
        }
    );
    let counted = rule_at(
        "FREQ=DAILY;COUNT=3",
        "DTSTART;TZID=America/New_York:20260307T023000",
    );
    let created = first(
        &counted,
        instant_ms("2026-03-07T00:00:00.000Z").expect("now"),
    )
    .expect("first");
    assert_eq!(created, "2026-03-07T07:30:00.000Z");
    assert_eq!(
        resolve(&counted, &created, "2026-03-08T12:00:00.000Z"),
        RecurrenceOccurrence {
            occurrence_at: "2026-03-07T07:30:00.000Z".to_owned(),
            next_scheduled_at: Some("2026-03-09T06:30:00.000Z".to_owned()),
        }
    );
    assert_eq!(
        resolve(&counted, &created, "2026-03-10T12:00:00.000Z"),
        RecurrenceOccurrence {
            occurrence_at: "2026-03-10T06:30:00.000Z".to_owned(),
            next_scheduled_at: None,
        }
    );
}

#[test]
fn keeps_committed_floor_and_ends_at_until() {
    assert_eq!(
        resolve(
            &rule_at("FREQ=DAILY", "DTSTART:20260916T090000Z"),
            "2026-09-16T08:00:00.000Z",
            "2026-09-16T08:30:00.000Z"
        ),
        RecurrenceOccurrence {
            occurrence_at: "2026-09-16T08:00:00.000Z".to_owned(),
            next_scheduled_at: Some("2026-09-16T09:00:00.000Z".to_owned()),
        }
    );
    let until = rule_at(
        "FREQ=DAILY;UNTIL=20260917T010000Z",
        "DTSTART;TZID=Asia/Singapore:20260916T090000",
    );
    assert_eq!(
        after(&until, "2026-09-16T01:00:00.000Z").as_deref(),
        Some("2026-09-17T01:00:00.000Z")
    );
    assert_eq!(after(&until, "2026-09-17T01:00:00.000Z"), None);
    assert_eq!(
        resolve(
            &until,
            "2026-09-16T01:00:00.000Z",
            "2026-09-18T01:00:00.000Z"
        ),
        RecurrenceOccurrence {
            occurrence_at: "2026-09-17T01:00:00.000Z".to_owned(),
            next_scheduled_at: None,
        }
    );
}

#[test]
fn reports_no_future_occurrence_for_impossible_rules() {
    for body in [
        rule("FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30"),
        rule_at(
            "FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30",
            "DTSTART:01000101T000000Z",
        ),
        rule("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"),
        rule_at(
            "FREQ=YEARLY;BYMONTH=3;BYDAY=2SU;BYHOUR=2;BYMINUTE=30",
            "DTSTART;TZID=America/New_York:20260307T023000",
        ),
        rule_at("FREQ=DAILY;COUNT=1", "DTSTART:20250916T000100Z"),
    ] {
        assert_eq!(first(&body, NOW), None, "{body}");
    }
}

#[test]
fn rejects_invalid_rules_with_stable_diagnostics() {
    let lines = "rrule must contain one DTSTART line followed by one RRULE line.";
    let cases: [(&str, RecurrenceReason, &str); 12] = [
        ("bad", RecurrenceReason::Syntax, lines),
        (
            &rule("FREQ=SECONDLY"),
            RecurrenceReason::Density,
            "FREQ=SECONDLY is not supported; occurrences must be at least 60 seconds apart.",
        ),
        (
            &rule("FREQ=DAILY;COUNT=1001"),
            RecurrenceReason::Syntax,
            "COUNT must be an integer from 1 to 1000; use UNTIL for a longer finite recurrence.",
        ),
        (
            &rule("FREQ=DAILY;BYHOUR=12,12"),
            RecurrenceReason::Syntax,
            "BYHOUR values must be unique.",
        ),
        (
            &rule("FREQ=MONTHLY;BYMONTHDAY=0"),
            RecurrenceReason::Syntax,
            "BYMONTHDAY values must be integers from -31 to 31, excluding 0.",
        ),
        (
            &rule("FREQ=MINUTELY;BYSECOND=0"),
            RecurrenceReason::Syntax,
            "FREQ=MINUTELY does not support BY rule parts; use FREQ=DAILY or FREQ=WEEKLY with BYHOUR and BYMINUTE.",
        ),
        (
            &rule("FREQ=WEEKLY;BYMONTHDAY=1"),
            RecurrenceReason::Syntax,
            "BYMONTHDAY requires FREQ=MONTHLY or FREQ=YEARLY.",
        ),
        (
            &rule("FREQ=YEARLY;BYWEEKNO=1;BYDAY=1MO"),
            RecurrenceReason::Syntax,
            "BYDAY ordinals cannot be combined with BYWEEKNO.",
        ),
        (
            &rule("FREQ=MONTHLY;BYSETPOS=1"),
            RecurrenceReason::Syntax,
            "BYSETPOS requires another BY rule part.",
        ),
        (
            &rule("FREQ=DAILY;BYSECOND=0,30"),
            RecurrenceReason::Density,
            "BYSECOND must contain one value; occurrences must be at least 60 seconds apart.",
        ),
        (
            &rule_at("FREQ=DAILY", "DTSTART;TZID=Not/A_Zone:20260916T010000"),
            RecurrenceReason::TimeZone,
            "TZID must be UTC or a valid IANA Area/Location name.",
        ),
        (
            &rule_at("FREQ=DAILY", "DTSTART:20260230T010000Z"),
            RecurrenceReason::Syntax,
            "DTSTART must be a real calendar date and time in years 0100 through 9999.",
        ),
    ];
    for (value, reason, detail) in cases {
        let error = RRule::parse(value, false).expect_err(value);
        assert_eq!(error.reason, reason, "{value}");
        assert_eq!(error.detail, detail, "{value}");
    }
}

#[test]
fn rejects_ineffective_bysetpos_only_for_authors() {
    let ineffective = rule("FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1");
    let error = RRule::parse(&ineffective, true).expect_err("ineffective");
    assert_eq!(
        error.detail,
        "BYSETPOS has no effect because one FREQ=DAILY period of this RRULE contains at most 1 occurrence. BYSETPOS selects among the occurrences of one period; for example, FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1 selects the last weekday of each month."
    );
    RRule::parse(&ineffective, false).unwrap_or_else(|error| panic!("{}", error.detail));
    assert_eq!(
        first(&rule("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1"), NOW).as_deref(),
        Some("2026-09-30T01:00:00.000Z")
    );
}

#[test]
fn formats_local_time_with_offset() {
    let daily = parsed(&rule("FREQ=DAILY"));
    assert_eq!(
        daily.format_local_time("2026-09-16T01:02:59.999Z"),
        "2026-09-16T01:02:59+00:00"
    );
    let shanghai = parsed(&rule_at(
        "FREQ=DAILY",
        "DTSTART;TZID=Asia/Shanghai:20260916T090000",
    ));
    assert_eq!(
        shanghai.format_local_time("2026-09-16T16:30:00.000Z"),
        "2026-09-17T00:30:00+08:00"
    );
    let fallback = parsed(&rule_at(
        "FREQ=DAILY",
        "DTSTART;TZID=America/New_York:20261101T013000",
    ));
    assert_eq!(
        fallback.format_local_time("2026-11-01T05:30:00.000Z"),
        "2026-11-01T01:30:00-04:00"
    );
    assert_eq!(
        fallback.format_local_time("2026-11-01T06:30:00.000Z"),
        "2026-11-01T01:30:00-05:00"
    );
}
