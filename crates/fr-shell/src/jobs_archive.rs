// Rust guideline compliant 2026-12-31
//! Workspace archive admission for the job family (dsh `jobs/src/archive-admission.ts` 1:1).
//!
//! Running or stopping jobs owned by the archived session answer
//! `workspace/session-activity` and `workspace/session-stop` kills them
//! with the stop reason.

use dougong_abi::{STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::jobs_local::LocalJobRegistry;
use crate::jobs_types::{JobStatus, JobView};
use crate::plugin_shell::ShellState;

/// The descriptor listen id bound to `workspace/session-activity`.
pub const EV_ARCHIVE_ACTIVITY: u32 = 2;
/// The descriptor listen id bound to `workspace/session-stop`.
pub const EV_ARCHIVE_STOP: u32 = 3;

fn parse_payload(payload: &[u8], event: &str) -> Result<Value, String> {
    serde_json::from_slice(payload).map_err(|error| format!("{event} payload is invalid: {error}"))
}

/// The session's live jobs: exact owner match and running or stopping.
fn live_jobs(registry: &LocalJobRegistry, session_id: &str) -> Vec<JobView> {
    registry
        .list(Some(session_id))
        .into_iter()
        .filter(|job| {
            job.owner.as_deref() == Some(session_id)
                && matches!(job.status, JobStatus::Running | JobStatus::Stopping)
        })
        .collect()
}

/// The job family's activity entries for one session.
#[must_use]
pub fn activity_for(registry: &LocalJobRegistry, session_id: &str) -> Vec<Value> {
    let items: Vec<Value> = live_jobs(registry, session_id)
        .into_iter()
        .map(|job| json!({ "id": job.id, "label": job.label }))
        .collect();
    if items.is_empty() {
        Vec::new()
    } else {
        vec![json!({ "kind": "job", "items": items })]
    }
}

/// Kills each live job owned by the stopped sessions; a producer refusal
/// is logged and the remaining jobs still receive their stop request.
pub fn stop_sessions(registry: &LocalJobRegistry, ids: &[String]) {
    for session_id in ids {
        for job in live_jobs(registry, session_id) {
            if let Err(error) = registry.kill(&job.id, Some(session_id), Some("session stopped")) {
                eprintln!(
                    "fr: jobs: killing \"{}\" for a stopped Session failed: {error}",
                    job.id
                );
            }
        }
    }
}

/// Prepends the job family's own entries ahead of the settled waterfall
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

fn fail(out: *mut u8, cap: usize, out_len: *mut usize, message: &str) -> i32 {
    let body = json!({ "error": message }).to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
    STATUS_FAILED
}

/// Handles `workspace/session-activity` at the shell entry.
pub(crate) unsafe fn on_activity_event(
    state: &ShellState,
    payload: &[u8],
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed = match parse_payload(payload, "workspace/session-activity") {
        Ok(value) => value,
        Err(message) => return fail(out, cap, out_len, &message),
    };
    let Some(session_id) = parsed.get("sessionId").and_then(Value::as_str) else {
        return fail(
            out,
            cap,
            out_len,
            "workspace/session-activity payload requires sessionId",
        );
    };
    let own = activity_for(state.service().job_registry(), session_id);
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
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Handles `workspace/session-stop` at the shell entry.
pub(crate) unsafe fn on_stop_event(
    state: &ShellState,
    payload: &[u8],
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let parsed = match parse_payload(payload, "workspace/session-stop") {
        Ok(value) => value,
        Err(message) => return fail(out, cap, out_len, &message),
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
    stop_sessions(state.service().job_registry(), &ids);
    // SAFETY: host buffer contract.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Handles the waterfall continuation of `workspace/session-activity`.
pub(crate) unsafe fn on_activity_next(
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
