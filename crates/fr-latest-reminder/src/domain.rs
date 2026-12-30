// Rust guideline compliant 2026-12-30
//! The reminder line vocabulary and rendering (dsh
//! `latest-reminder/src/reminder.ts` 1:1).
//!
//! The supported languages, the locale-to-language selection, and the
//! `<date>,<weekday>,<location>,<platform>,<language>` line.

use jiff::Timestamp;
use jiff::Zoned;
use jiff::tz::TimeZone;

/// The languages with a weekday and language-name entry (dsh
/// `REMINDER_LANGUAGES`).
pub const REMINDER_LANGUAGES: [&str; 8] = ["zh", "en", "ja", "es", "fr", "de", "ru", "pt"];

/// The platform segment (dsh `PLATFORM`: the chat application writes `App`
/// for mobile clients and `Web` for every other client).
pub const PLATFORM: &str = "Web";

/// The message source kind (dsh `name` / the `latest-reminder` source).
pub const SOURCE_KIND: &str = "latest-reminder";

/// The snapshot section name.
pub const SECTION_NAME: &str = "latest-reminder";

/// The five-day weekday names for one language (Monday first).
struct Vocabulary {
    /// The language's own name.
    name: &'static str,
    /// Monday through Sunday.
    weekdays: [&'static str; 7],
}

/// The language tables (dsh `VOCABULARY` verbatim).
const fn vocabulary(language: &str) -> Vocabulary {
    match language.as_bytes() {
        b"zh" => Vocabulary {
            name: "中文",
            weekdays: [
                "星期一",
                "星期二",
                "星期三",
                "星期四",
                "星期五",
                "星期六",
                "星期日",
            ],
        },
        b"ja" => Vocabulary {
            name: "日本語",
            weekdays: [
                "月曜日",
                "火曜日",
                "水曜日",
                "木曜日",
                "金曜日",
                "土曜日",
                "日曜日",
            ],
        },
        b"es" => Vocabulary {
            name: "español",
            weekdays: [
                "Lunes",
                "Martes",
                "Miércoles",
                "Jueves",
                "Viernes",
                "Sábado",
                "Domingo",
            ],
        },
        b"fr" => Vocabulary {
            name: "français",
            weekdays: [
                "Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi", "Dimanche",
            ],
        },
        b"de" => Vocabulary {
            name: "Deutsch",
            weekdays: [
                "Montag",
                "Dienstag",
                "Mittwoch",
                "Donnerstag",
                "Freitag",
                "Samstag",
                "Sonntag",
            ],
        },
        b"ru" => Vocabulary {
            name: "русский",
            weekdays: [
                "Понедельник",
                "Вторник",
                "Среда",
                "Четверг",
                "Пятница",
                "Суббота",
                "Воскресенье",
            ],
        },
        b"pt" => Vocabulary {
            name: "português",
            weekdays: [
                "Segunda-feira",
                "Terça-feira",
                "Quarta-feira",
                "Quinta-feira",
                "Sexta-feira",
                "Sábado",
                "Domingo",
            ],
        },
        _ => Vocabulary {
            name: "English",
            weekdays: [
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
                "Sunday",
            ],
        },
    }
}

/// Selects the reminder language for a BCP 47 / POSIX locale tag (dsh
/// `reminderLanguage`: the language subtag, or English when it has no
/// entry).
#[must_use]
pub fn reminder_language(locale: &str) -> &'static str {
    let normalized = locale.trim();
    let subtag = normalized
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .replace('_', "-");
    let language = subtag
        .split('-')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    REMINDER_LANGUAGES
        .iter()
        .find(|candidate| **candidate == language)
        .copied()
        .unwrap_or("en")
}

/// Resolves one explicit IANA zone (the dsh `Intl.DateTimeFormat`
/// `timeZone` acceptance: an unknown zone fails the load).
///
/// # Errors
///
/// The resolution text naming the unknown zone.
pub fn resolve_zone(name: &str) -> Result<TimeZone, String> {
    TimeZone::get(name).map_err(|error| format!("unknown time zone \"{name}\": {error}"))
}

/// Resolves the process zone once (the dsh omitted-`timeZone` arm).
///
/// # Errors
///
/// The system-zone failure text.
pub fn process_zone() -> Result<TimeZone, String> {
    TimeZone::try_system().map_err(|error| format!("the system time zone is unavailable: {error}"))
}

/// Renders `<date>,<weekday>,<location>,<platform>,<language>` for one
/// instant in one zone (dsh `renderReminder`; the location segment is
/// empty because the Host has no location for the person).
///
/// # Errors
///
/// The timestamp conversion refusal.
pub fn render_reminder(now_ms: i64, zone: &TimeZone, language: &str) -> Result<String, String> {
    let timestamp = Timestamp::from_millisecond(now_ms)
        .map_err(|error| format!("invalid reminder instant: {error}"))?;
    let zoned = Zoned::new(timestamp, zone.clone());
    let date = zoned.date();
    let weekday = usize::try_from(date.weekday().to_monday_zero_offset()).unwrap_or(0);
    let vocabulary = vocabulary(language);
    let weekday_name = vocabulary
        .weekdays
        .get(weekday)
        .copied()
        .unwrap_or(vocabulary.weekdays[0]);
    Ok(format!(
        "{:04}-{:02}-{:02},{weekday_name},,{PLATFORM},{}",
        date.year(),
        date.month(),
        date.day(),
        vocabulary.name
    ))
}

#[cfg(test)]
mod tests;
