// Rust guideline compliant 2026-12-31
//! Workspace archive admission for the agent turn family (dsh
//! `agent/src/archive-admission.ts` 1:1): a running turn answers
//! `workspace/session-activity` and `workspace/session-stop` cancels it
//! with the user cause without keeping the inbox.

use dougong_abi::{STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use super::{CancelCause, InboundCommand, SessionMap, ShellState};

/// The waterfall event name for archive activity.
pub const EVENT_SESSION_ACTIVITY: &str = "workspace/session-activity";
/// The parallel event name for stopping archived sessions' work.
pub const EVENT_SESSION_STOP: &str = "workspace/session-stop";
/// The descriptor listen id bound to `workspace/session-activity`.
pub const EV_ARCHIVE_ACTIVITY: u32 = 3;
/// The descriptor listen id bound to `workspace/session-stop`.
pub const EV_ARCHIVE_STOP: u32 = 4;

/// Parses one event payload object.
fn parse_payload(payload: &[u8], event: &str) -> Result<Value, String> {
    serde_json::from_slice(payload).map_err(|error| format!("{event} payload is invalid: {error}"))
}

/// Extracts one required string field.
fn required_str<'a>(value: &'a Value, field: &str, event: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{event} payload requires {field}"))
}

/// Extracts the `sessionIds` string list of a stop request.
fn session_ids(value: &Value) -> Result<Vec<String>, String> {
    let items = value
        .get("sessionIds")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{EVENT_SESSION_STOP} payload requires sessionIds"))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{EVENT_SESSION_STOP} sessionIds must be strings"))
        })
        .collect()
}

/// Whether the session's local Agent reads as running (the
/// `status_reply` rule: undrained commands count as scheduled work).
fn is_running(sessions: &SessionMap, session_id: &str) -> Option<bool> {
    let mailbox = sessions
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(session_id)
        .cloned()?;
    Some(mailbox.has_commands() || mailbox.status() == crate::phase::AgentStatus::Running)
}

/// The turn family's activity entries for one session (empty while no
/// local Agent of the session is running).
#[must_use]
pub fn activity_for(sessions: &SessionMap, session_id: &str) -> Vec<Value> {
    match is_running(sessions, session_id) {
        Some(true) => vec![json!({ "kind": "turn" })],
        _ => Vec::new(),
    }
}

/// Cancels each running session's turn with the user cause and without
/// keeping the inbox (the dsh `agent.cancel({ kind: 'user' })`).
pub fn stop_sessions(sessions: &SessionMap, ids: &[String]) {
    for session_id in ids {
        let mailbox = sessions
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned();
        let Some(mailbox) = mailbox else {
            continue;
        };
        if mailbox.has_commands() || mailbox.status() == crate::phase::AgentStatus::Running {
            mailbox.mark_cancel_pending();
            mailbox.enqueue(InboundCommand::Cancel {
                cause: CancelCause::User,
                keep_inbox: false,
            });
        }
    }
}

/// Prepends the turn family's own entries ahead of the settled waterfall
/// chain value.
#[must_use]
pub fn prepend_activity(own: &[Value], chain: &[u8]) -> Vec<u8> {
    if own.is_empty() {
        return chain.to_vec();
    }
    let Ok(value) = serde_json::from_slice::<Value>(chain) else {
        return chain.to_vec();
    };
    let combined = match value {
        Value::Array(mut rest) => {
            let mut all = own.to_vec();
            all.append(&mut rest);
            Value::Array(all)
        }
        _ => Value::Array(own.to_vec()),
    };
    serde_json::to_vec(&combined).unwrap_or_else(|_| chain.to_vec())
}

/// Handles `workspace/session-activity` at the shell entry: defers to the
/// waterfall continuation when one exists, otherwise answers the local
/// array directly.
pub(super) unsafe fn on_activity_event(
    state: &ShellState,
    payload: &[u8],
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed = match parse_payload(payload, EVENT_SESSION_ACTIVITY) {
        Ok(value) => value,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    let session_id = match required_str(&parsed, "sessionId", EVENT_SESSION_ACTIVITY) {
        Ok(id) => id,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    let own = activity_for(&state.sessions, session_id);
    if next_available == 1 {
        let Ok(mut slot) = state.archive_pending.lock() else {
            let body =
                json!({ "error": "archive activity pending slot lock poisoned" }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        };
        *slot = Some(own);
        return STATUS_DEFERRED;
    }
    let reply = if own.is_empty() {
        payload.to_vec()
    } else {
        serde_json::to_vec(&Value::Array(own)).unwrap_or_else(|_| payload.to_vec())
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Handles `workspace/session-stop` at the shell entry.
pub(super) unsafe fn on_stop_event(
    state: &ShellState,
    payload: &[u8],
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed = match parse_payload(payload, EVENT_SESSION_STOP) {
        Ok(value) => value,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    let ids = match session_ids(&parsed) {
        Ok(ids) => ids,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    stop_sessions(&state.sessions, &ids);
    // SAFETY: host buffer contract.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Handles the waterfall continuation of `workspace/session-activity`.
pub(super) unsafe fn on_activity_next(
    state: &ShellState,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let own = state
        .archive_pending
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .unwrap_or_default();
    if chain_status != STATUS_OK {
        return STATUS_FAILED;
    }
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: the host passes one readable continuation payload.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    let reply = prepend_activity(&own, chain);
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}
