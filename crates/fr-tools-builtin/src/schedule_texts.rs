// Rust guideline compliant 2026-12-29
//! The dsh 0.4 `tool-schedule` model-facing texts (source-verbatim).

/// `schedule_create` description (dsh `CREATE_DESCRIPTION`).
pub const CREATE_DESCRIPTION: &str = "Create a scheduled task. At each occurrence of rrule, prompt is delivered to the target session as a scheduled message from the user. The result includes the task id and the next occurrence as scheduledAt in UTC and scheduledAtLocal in the zone of rrule. After downtime, only the latest missed occurrence is delivered. Delivery can repeat after a crash.";

/// `schedule_list` description (dsh `LIST_DESCRIPTION`).
pub const LIST_DESCRIPTION: &str = "List scheduled tasks, including tasks created from other sessions. Active tasks come first, ordered by scheduledAt.";

/// `schedule_view` description (dsh `VIEW_DESCRIPTION`).
pub const VIEW_DESCRIPTION: &str = "View one scheduled task by id.";

/// `schedule_edit` description (dsh `EDIT_DESCRIPTION`).
pub const EDIT_DESCRIPTION: &str = "Update, pause, resume, or delete one scheduled task by id. Deleting does not retract queued messages.";

/// The shared `tool:schedule` guidance (dsh `MANAGEMENT_AUTHORIZATION`).
pub const MANAGEMENT_AUTHORIZATION: &str = "Only create or modify scheduled tasks at the user's explicit request; prior explicit user authorization for the running scheduled task remains valid.";

/// The `title` parameter help (dsh `TITLE_HELP`).
pub const TITLE_HELP: &str = "Task name of at most 120 characters in the user's language: action plus object. Omit timing, status, ids, and bracketed suffixes.";

/// The `rrule` parameter help (dsh `RRULE_HELP`).
pub const RRULE_HELP: &str = "Supported RFC 5545 subset: one DTSTART line, a newline, and one RRULE line. DTSTART ends in Z for UTC or carries TZID with an IANA time zone; a fixed offset such as UTC+5 is Etc/GMT-5, with the sign reversed. DTSTART must name an existing local time. A TZID rule keeps local clock time across daylight-saving changes; generated nonexistent local times are skipped, and repeated ones occur once, at the earlier instant. DTSTART may be in the past; delivery starts with the first occurrence after creation. A one-time delivery is RRULE:FREQ=DAILY;COUNT=1. No SECONDLY; BYSECOND takes one value. COUNT is at most 1000; use UNTIL for longer rules. MINUTELY and HOURLY accept no BY parts, so select clock times with DAILY or WEEKLY plus BYHOUR and BYMINUTE. BYMONTHDAY and ordinal BYDAY require MONTHLY or YEARLY; BYYEARDAY and BYWEEKNO require YEARLY. Ordinal BYDAY cannot combine with BYWEEKNO. Each FREQ period allows at most 10080 candidates before BYSETPOS, which accepts at most 31 values. UNTIL is a UTC instant ending in Z. Example: \"DTSTART;TZID=Asia/Singapore:20260901T080000\\nRRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1\"";

/// The `schedule_edit` `target` parameter help (dsh source).
pub const EDIT_TARGET_HELP: &str = "Omit to retain the destination and its creation settings. Providing target replaces them; new_once reserves a different Session. New targets capture this Session's working directory and preset. Choices are the same as schedule_create.";

/// The `schedule_create` `target` parameter help for a configured
/// spacing (dsh `targetHelp(newSessionIntervalSeconds)`).
#[must_use]
pub fn target_help(new_session_interval_seconds: i64) -> String {
    let spacing = if new_session_interval_seconds <= 60 {
        String::new()
    } else if new_session_interval_seconds % 60 == 0 {
        format!(
            ", at most once every {} minutes",
            new_session_interval_seconds / 60
        )
    } else {
        format!(", at most once every {new_session_interval_seconds} seconds")
    };
    format!(
        "this_session delivers to this session; new_once delivers to the same new session every time, opened at the first delivery; new opens a different new session for every delivery{spacing}. New sessions use this session's working directory and preset. With this_session or new_once, a delivery waits until the previous one finishes, and only the latest occurrence that passed meanwhile is delivered. Use this_session for reminders and for follow-ups to this conversation; use new_once or new for independent work, such as a recurring report, and whenever the user asks for a new conversation."
    )
}
