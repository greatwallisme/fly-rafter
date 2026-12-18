// Rust guideline compliant 2026-12-18
//! Durable log-only hook event payload helpers (dsh
//! `hook-protocol/src/events.ts`).

use serde_json::{Map, Value, json};

use crate::types::{HookDialect, HookOutput};

/// The log-only invoked record event type.
pub const HOOK_INVOKED: &str = "hook/invoked";
/// The log-only result record event type.
pub const HOOK_RESULT: &str = "hook/result";

/// The reference default stderr summary cap (both bridge configs).
pub const DEFAULT_STDERR_SUMMARY_MAX_CHARS: usize = 500;

/// What identifies one hook invocation across its invoked/result pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookInvocation {
    /// The open turn the invocation lives inside.
    pub turn: u64,
    /// The hook point (`PreToolUse`, `Stop`, ...).
    pub point: String,
    /// The bridge dialect that ran it.
    pub dialect: HookDialect,
    /// A stable id correlating invoked with result.
    pub handler_id: String,
    /// The matcher pattern; absent is omitted from the payload.
    pub matcher: Option<String>,
}

/// The decided outcome half of the pair.
#[derive(Debug, Clone, PartialEq)]
pub struct HookResultRecord {
    /// The open turn the invocation lives inside.
    pub turn: u64,
    /// The hook point (`PreToolUse`, `Stop`, ...).
    pub point: String,
    /// The correlating handler id.
    pub handler_id: String,
    /// The decoded outcome the run produced.
    pub output: HookOutput,
    /// Character cap for the derived stderr summary.
    pub stderr_summary_max_chars: usize,
    /// Wall-clock duration of the run in milliseconds.
    pub duration_ms: u64,
}

/// Truncates a hook's stderr for `hook/result` (`None` when blank).
///
/// The cap counts UTF-16 code units like the dsh `string.length` /
/// `string.slice` boundary; the cut stays on a Rust `char` boundary so the
/// persisted summary is always valid UTF-8.
#[must_use]
pub fn summarize_stderr(stderr: &str, max_chars: usize) -> Option<String> {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.encode_utf16().count() > max_chars {
        let mut summary = String::new();
        let mut used = 0_usize;
        for character in trimmed.chars() {
            let units = character.len_utf16();
            if used + units > max_chars {
                break;
            }
            used += units;
            summary.push(character);
        }
        summary.push('…');
        Some(summary)
    } else {
        Some(trimmed.to_owned())
    }
}

/// Builds the `hook/invoked` event data payload.
///
/// # Panics
///
/// Never: the map is built by key insertion, not indexing.
#[must_use]
pub fn hook_invoked_payload(invocation: &HookInvocation) -> Value {
    let mut payload = Map::new();
    payload.insert("turn".to_owned(), json!(invocation.turn));
    payload.insert("point".to_owned(), json!(invocation.point));
    payload.insert("dialect".to_owned(), json!(invocation.dialect.as_str()));
    payload.insert("handlerId".to_owned(), json!(invocation.handler_id));
    if let Some(matcher) = &invocation.matcher {
        payload.insert("matcher".to_owned(), json!(matcher));
    }
    Value::Object(payload)
}

/// Builds the `hook/result` event data payload.
#[must_use]
pub fn hook_result_payload(record: &HookResultRecord) -> Value {
    let output = &record.output;
    let decision = output.decision.map_or_else(
        || {
            if output.continue_run == Some(false) {
                "stop".to_owned()
            } else {
                "pass".to_owned()
            }
        },
        |decision| decision.as_str().to_owned(),
    );
    let stderr_summary = summarize_stderr(&output.stderr, record.stderr_summary_max_chars);
    let mut payload = Map::new();
    payload.insert("turn".to_owned(), json!(record.turn));
    payload.insert("point".to_owned(), json!(record.point));
    payload.insert("handlerId".to_owned(), json!(record.handler_id));
    payload.insert("decision".to_owned(), json!(decision));
    if let Some(exit_code) = output.exit_code {
        payload.insert("exitCode".to_owned(), json!(exit_code));
    }
    if let Some(summary) = stderr_summary {
        payload.insert("stderrSummary".to_owned(), json!(summary));
    }
    payload.insert("durationMs".to_owned(), json!(record.duration_ms));
    Value::Object(payload)
}
