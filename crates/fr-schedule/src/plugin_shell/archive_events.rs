// Rust guideline compliant 2026-12-31
//! The archive-admission event entries for the `fr-schedule` shell:
//! `workspace/session-activity` (waterfall) and
//! `workspace/session-stop` (parallel).

use dougong_abi::{STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use super::ShellState;

/// Writes one failure body and returns the ABI failure status.
fn fail(out: *mut u8, cap: usize, out_len: *mut usize, message: &str) -> i32 {
    let body = json!({ "error": message }).to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
    STATUS_FAILED
}

/// Writes one JSON reply value.
fn write_reply(value: &[u8], out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(value, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Handles `workspace/session-activity` at the shell entry.
pub(super) unsafe fn on_activity_event(
    state: &ShellState,
    bytes: &[u8],
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(error) => {
            return fail(
                out,
                cap,
                out_len,
                &format!("workspace/session-activity payload is invalid: {error}"),
            );
        }
    };
    let Some(session_id) = parsed.get("sessionId").and_then(Value::as_str) else {
        return fail(
            out,
            cap,
            out_len,
            "workspace/session-activity payload requires sessionId",
        );
    };
    let own = match state.schedules.as_ref() {
        Some(schedules) => match schedules.archive_activity(session_id) {
            Ok(own) => own,
            Err(error) => return fail(out, cap, out_len, &error.0),
        },
        None => Vec::new(),
    };
    if next_available == 1 {
        let Ok(mut slot) = state.archive_pending.lock() else {
            return fail(
                out,
                cap,
                out_len,
                "archive activity pending slot lock poisoned",
            );
        };
        *slot = Some(own);
        return STATUS_DEFERRED;
    }
    let reply = if own.is_empty() {
        bytes.to_vec()
    } else {
        serde_json::to_vec(&Value::Array(own)).unwrap_or_else(|_| bytes.to_vec())
    };
    write_reply(&reply, out, cap, out_len)
}

/// Handles `workspace/session-stop` at the shell entry.
pub(super) unsafe fn on_stop_event(
    state: &ShellState,
    bytes: &[u8],
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(error) => {
            return fail(
                out,
                cap,
                out_len,
                &format!("workspace/session-stop payload is invalid: {error}"),
            );
        }
    };
    let Some(items) = parsed.get("sessionIds").and_then(Value::as_array) else {
        return fail(
            out,
            cap,
            out_len,
            "workspace/session-stop payload requires sessionIds",
        );
    };
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item.as_str() else {
            return fail(
                out,
                cap,
                out_len,
                "workspace/session-stop sessionIds must be strings",
            );
        };
        ids.push(id.to_owned());
    }
    if let Some(schedules) = state.schedules.as_ref()
        && let Err(message) = schedules.stop_session_archive_tasks(&ids)
    {
        return fail(out, cap, out_len, &message);
    }
    write_reply(b"{}", out, cap, out_len)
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
    if chain_status != STATUS_OK {
        return STATUS_FAILED;
    }
    let own = state
        .archive_pending
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .unwrap_or_default();
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: the host passes one readable continuation payload.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    let reply = if own.is_empty() {
        chain.to_vec()
    } else {
        match serde_json::from_slice::<Value>(chain) {
            Ok(Value::Array(mut rest)) => {
                let mut all = own;
                all.append(&mut rest);
                serde_json::to_vec(&Value::Array(all)).unwrap_or_else(|_| chain.to_vec())
            }
            _ => serde_json::to_vec(&Value::Array(own)).unwrap_or_else(|_| chain.to_vec()),
        }
    };
    write_reply(&reply, out, cap, out_len)
}
