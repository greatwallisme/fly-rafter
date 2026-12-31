// Rust guideline compliant 2026-12-31
//! The archive-admission event entries for the `fr-subagent` shell:
//! `workspace/session-activity` (waterfall), `workspace/session-stop`
//! (parallel), and the `agent/pre-step` archived-ancestor gate.

use dougong_abi::{STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use super::ShellState;

/// The descriptor listen id bound to `agent/pre-step`.
pub(super) const EVENT_PRE_STEP_ID: u32 = 5;
/// The descriptor listen id bound to `workspace/session-activity`.
pub(super) const EVENT_ARCHIVE_ACTIVITY_ID: u32 = 6;
/// The descriptor listen id bound to `workspace/session-stop`.
pub(super) const EVENT_ARCHIVE_STOP_ID: u32 = 7;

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

/// Prepends the subagent family's own entries to the waterfall chain.
#[must_use]
pub(super) fn prepend_activity(own: &[Value], chain: &[u8]) -> Vec<u8> {
    if own.is_empty() {
        return chain.to_vec();
    }
    match serde_json::from_slice::<Value>(chain) {
        Ok(Value::Array(mut rest)) => {
            let mut all = own.to_vec();
            all.append(&mut rest);
            serde_json::to_vec(&Value::Array(all)).unwrap_or_else(|_| chain.to_vec())
        }
        _ => serde_json::to_vec(&Value::Array(own.to_vec())).unwrap_or_else(|_| chain.to_vec()),
    }
}

/// Handles `workspace/session-activity` at the shell entry.
pub(super) unsafe fn on_activity_event(
    state: &ShellState,
    payload: &[u8],
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed: Value = match serde_json::from_slice(payload) {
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
    let own = state.runtime.manager.archive_activity(session_id);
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
        payload.to_vec()
    } else {
        serde_json::to_vec(&Value::Array(own)).unwrap_or_else(|_| payload.to_vec())
    };
    write_reply(&reply, out, cap, out_len)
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
    write_reply(&reply, out, cap, out_len)
}

/// Handles `workspace/session-stop` at the shell entry.
pub(super) unsafe fn on_stop_event(
    state: &ShellState,
    payload: &[u8],
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed: Value = match serde_json::from_slice(payload) {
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
    match state.runtime.manager.archive_stop(&ids) {
        Ok(()) => write_reply(b"{}", out, cap, out_len),
        Err(error) => fail(
            out,
            cap,
            out_len,
            &format!("{}: {}", error.code, error.message),
        ),
    }
}

/// Handles the `agent/pre-step` archived-ancestor gate at the shell entry.
pub(super) unsafe fn on_pre_step_event(
    state: &ShellState,
    payload: &[u8],
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed: Value = match serde_json::from_slice(payload) {
        Ok(value) => value,
        Err(error) => {
            return fail(
                out,
                cap,
                out_len,
                &format!("agent/pre-step payload is invalid: {error}"),
            );
        }
    };
    let Some(session_id) = parsed.get("sessionId").and_then(Value::as_str) else {
        return fail(
            out,
            cap,
            out_len,
            "agent/pre-step payload requires sessionId",
        );
    };
    if state.runtime.manager.archive_pre_step_rejects(session_id) {
        return write_reply(br#"{"kind":"reject"}"#, out, cap, out_len);
    }
    if next_available == 1 {
        return STATUS_DEFERRED;
    }
    write_reply(payload, out, cap, out_len)
}

/// Handles the waterfall continuation of `agent/pre-step` when the gate
/// passes: the chain value is passed through unchanged.
pub(super) unsafe fn on_pre_step_next(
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
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: the host passes one readable continuation payload.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    write_reply(chain, out, cap, out_len)
}
