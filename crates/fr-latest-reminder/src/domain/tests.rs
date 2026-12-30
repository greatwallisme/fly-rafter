// Rust guideline compliant 2026-12-30
//! Tests for the reminder vocabulary and line rendering.

use super::{REMINDER_LANGUAGES, reminder_language, render_reminder, resolve_zone};

#[test]
fn the_locale_selects_the_language_subtag_or_english() {
    assert_eq!(reminder_language("zh-CN"), "zh");
    assert_eq!(reminder_language("zh_CN.UTF-8"), "zh");
    assert_eq!(reminder_language("ja-JP"), "ja");
    assert_eq!(reminder_language("pt_BR"), "pt");
    assert_eq!(reminder_language("en-US"), "en");
    assert_eq!(reminder_language("xx-YY"), "en");
    assert_eq!(reminder_language(""), "en");
    assert_eq!(REMINDER_LANGUAGES.len(), 8);
}

#[test]
fn renders_the_dsh_five_segment_line_in_the_zone() {
    let utc = resolve_zone("UTC").expect("UTC zone");
    // 2026-11-26T00:00:00Z is a Thursday.
    let line = render_reminder(1_795_651_200_000, &utc, "en").expect("line");
    assert_eq!(line, "2026-11-26,Thursday,,Web,English");
    let zh = render_reminder(1_795_651_200_000, &utc, "zh").expect("line");
    assert_eq!(zh, "2026-11-26,星期四,,Web,中文");
    let ja = render_reminder(1_795_651_200_000, &utc, "ja").expect("line");
    assert_eq!(ja, "2026-11-26,木曜日,,Web,日本語");
    // A zone offset changes the calendar date and weekday.
    let tokyo = resolve_zone("Asia/Tokyo").expect("Tokyo zone");
    let line = render_reminder(1_795_651_200_000, &tokyo, "en").expect("line");
    assert_eq!(line, "2026-11-26,Thursday,,Web,English");
    let late = render_reminder(1_795_737_600_000, &tokyo, "en").expect("line");
    assert_eq!(late, "2026-11-27,Friday,,Web,English");
}

#[test]
fn an_unknown_zone_is_refused() {
    resolve_zone("Not/A_Zone").expect_err("unknown zone");
}
