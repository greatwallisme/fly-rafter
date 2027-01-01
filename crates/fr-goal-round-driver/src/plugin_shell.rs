// Rust guideline compliant 2026-12-31
//! The C-ABI dylib shell for the goal-round driver plugin (dsh
//! `@deepseek-ai/dsh-goal-round-driver` 1:1).
//!
//! `setup` builds the driver over the wire seams, disarms every existing
//! live agent (loading a driver over existing agents never inherits
//! hidden automatic authority), and spawns the serialized worker thread.
//! The event entries feed the listener fast path as pure state updates
//! and wake the worker; only the pre-step waterfall fence performs
//! synchronous service reads (the fr-subagent archive-gate precedent).
//! `teardown` closes admission, disarms every live agent, cancels active
//! rounds with the parent cause, and joins the worker.

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::{
    HostExports, STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_host_link::HostLink;
use serde_json::{Value, json};

use crate::driver::{Driver, PreStepNext, PreStepOutcome, spawn_worker};
use crate::outbound::WireSeams;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-goal-round-driver";

/// Listen id: `agent/status` flip.
pub const EV_STATUS: u32 = 1;
/// Listen id: `agent/error` boundary failure.
pub const EV_ERROR: u32 = 2;
/// Listen id: `session/disposed` lifecycle edge.
pub const EV_SESSION_DISPOSED: u32 = 3;
/// Listen id: `agent/inbox/inserted`.
pub const EV_INBOX_INSERTED: u32 = 4;
/// Listen id: `agent/inbox/claimed`.
pub const EV_INBOX_CLAIMED: u32 = 5;
/// Listen id: `agent/inbox/discarded`.
pub const EV_INBOX_DISCARDED: u32 = 6;
/// Listen id: `goal/changed`.
pub const EV_GOAL_CHANGED: u32 = 7;
/// Listen id: `session/event-projection` (the targeted projection feed carrying `user/message` and `turn/end`).
pub const EV_SESSION_EVENT: u32 = 8;
/// Listen id: `agent/pre-step` waterfall.
pub const EV_PRE_STEP: u32 = 9;

/// The services the driver consumes (static dependency edges).
const INJECTED_SERVICES: &[&str] = &[
    "agent",
    "goals",
    "session-persistence",
    "session-projections",
    "subagents",
];

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [],
        "inject": INJECTED_SERVICES,
        "listen": {
            fr_wire::services::events::EVENT_STATUS: EV_STATUS,
            fr_wire::services::events::EVENT_AGENT_ERROR: EV_ERROR,
            fr_wire::services::events::EVENT_SESSION_DISPOSED: EV_SESSION_DISPOSED,
            "agent/inbox/inserted": EV_INBOX_INSERTED,
            "agent/inbox/claimed": EV_INBOX_CLAIMED,
            "agent/inbox/discarded": EV_INBOX_DISCARDED,
            fr_wire::services::events::EVENT_GOAL_CHANGED: EV_GOAL_CHANGED,
            fr_wire::services::events::EVENT_SESSION_PROJECTION: EV_SESSION_EVENT,
            fr_wire::services::events::EVENT_PRE_STEP: EV_PRE_STEP,
        },
    })
    .to_string()
}

/// One activation's shell state.
struct ShellState {
    driver: Arc<Driver>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        report_setup_failure("activation declined (null host vtable)");
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    let driver = Arc::new(Driver::new(Box::new(WireSeams::new(link))));
    driver.disarm_existing();
    let worker = match spawn_worker(Arc::clone(&driver)) {
        Ok(worker) => worker,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    Box::into_raw(Box::new(ShellState {
        driver,
        worker: Some(worker),
    }))
    .cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
    _handle: *mut c_void,
    method: u32,
    _payload: *const u8,
    _payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let body = json!({ "error": { "name": "Error", "message": format!("unknown {PLUGIN_NAME} method {method}") } })
        .to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
    STATUS_FAILED
}

/// Writes one reply and maps the out-buffer result to the host status.
unsafe fn reply_bytes(bytes: &[u8], out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(bytes, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes one serial handler failure detail.
unsafe fn fail_text(message: &str, out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    let body = json!({ "error": message }).to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
    STATUS_FAILED
}

/// Handles one serial event crossing by updating the driver state and
/// waking its worker. Returns the failure text on invalid payloads.
fn handle_serial_event(driver: &Driver, event: u32, payload: &Value) -> Result<(), String> {
    // A serial chain may hand a later listener `null` when an earlier
    // plugin replaced the payload (the hooks bridges answer `null` for
    // agent/created): a missing session is a no-op, never a listener
    // failure that aborts the lifecycle dispatch.
    let Some(session) = payload.get("sessionId").and_then(Value::as_str) else {
        return Ok(());
    };
    match event {
        EV_STATUS => {
            let status = payload
                .get("status")
                .and_then(Value::as_str)
                .ok_or_else(|| "agent/status payload requires status".to_owned())?;
            driver.on_agent_status(session, status);
        }
        EV_ERROR => driver.on_agent_error(session),
        EV_SESSION_DISPOSED => driver.on_session_disposed(session),
        EV_INBOX_INSERTED => {
            let message = payload
                .get("message")
                .ok_or_else(|| "agent/inbox/inserted payload requires message".to_owned())?;
            let in_next_turn = payload.get("target").and_then(Value::as_str) == Some("next-turn");
            driver.on_inbox_inserted(session, message, in_next_turn);
        }
        EV_INBOX_CLAIMED => {
            let message = payload
                .get("message")
                .ok_or_else(|| "agent/inbox/claimed payload requires message".to_owned())?;
            driver.on_inbox_claimed(session, message);
        }
        EV_INBOX_DISCARDED => {
            let message = payload
                .get("message")
                .ok_or_else(|| "agent/inbox/discarded payload requires message".to_owned())?;
            driver.on_inbox_discarded(session, message);
        }
        EV_GOAL_CHANGED => {
            let change = payload
                .get("change")
                .ok_or_else(|| "goal/changed payload requires change".to_owned())?;
            let operation = change
                .get("operation")
                .and_then(Value::as_str)
                .ok_or_else(|| "goal/changed change requires operation".to_owned())?;
            let initiated_by = payload
                .get("initiatedBy")
                .and_then(Value::as_str)
                .unwrap_or("host");
            driver.on_goal_changed(session, operation, initiated_by, change.get("goal"));
        }
        EV_SESSION_EVENT => {
            let event = payload
                .get("event")
                .ok_or_else(|| "session/event-projection payload requires event".to_owned())?;
            match event.get("type").and_then(Value::as_str) {
                Some("user/message") => {
                    if let Some(data) = event.get("data") {
                        driver.on_user_message_event(session, data);
                    }
                }
                Some("turn/end") => {
                    if let Some(reason) = event.pointer("/data/reason") {
                        driver.on_turn_end(session, reason);
                    }
                }
                _ => {}
            }
        }
        other => return Err(format!("unknown event id {other}")),
    }
    Ok(())
}

pub(crate) unsafe extern "C" fn on_event(
    handle: *mut c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract; the host
    // serializes calls per instance.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_data` is readable for `in_len` bytes (null/0 pairs
        // map to the empty slice).
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let parsed: Value = if bytes.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(bytes) {
            Ok(value) => value,
            Err(error) => {
                // SAFETY: host buffer contract.
                return unsafe {
                    fail_text(
                        &format!("event payload is invalid: {error}"),
                        out,
                        cap,
                        out_len,
                    )
                };
            }
        }
    };
    if event == EV_PRE_STEP {
        let outcome = state.driver.pre_step(&parsed, next_available == 1);
        return match outcome {
            PreStepOutcome::PassThrough => {
                if next_available == 1 {
                    STATUS_DEFERRED
                } else {
                    // SAFETY: host buffer contract.
                    unsafe { reply_bytes(bytes, out, cap, out_len) }
                }
            }
            // The continuation payload is the original event bytes (the
            // ABI's empty-DEFERRED identity rule).
            PreStepOutcome::Defer => STATUS_DEFERRED,
            PreStepOutcome::Reply(decision) => {
                let text = decision.to_string();
                // SAFETY: host buffer contract.
                unsafe { reply_bytes(text.as_bytes(), out, cap, out_len) }
            }
        };
    }
    match handle_serial_event(&state.driver, event, &parsed) {
        Ok(()) => {
            let reply: &[u8] = if bytes.is_empty() { b"null" } else { bytes };
            // SAFETY: host buffer contract.
            unsafe { reply_bytes(reply, out, cap, out_len) }
        }
        // SAFETY: host buffer contract.
        Err(message) => unsafe { fail_text(&message, out, cap, out_len) },
    }
}

pub(crate) unsafe extern "C" fn on_next(
    handle: *mut c_void,
    event: u32,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || event != EV_PRE_STEP {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: `data` is readable for `len` bytes (null/0 maps empty).
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    let chain: Option<Value> = if bytes.is_empty() {
        None
    } else {
        serde_json::from_slice(bytes).ok()
    };
    match state
        .driver
        .pre_step_next(chain_status == STATUS_OK, chain.as_ref())
    {
        PreStepNext::Reply(decision) => {
            // An unchanged chain value must stay byte-identical (the
            // loop's identity-continuation rule runs its in-process tail
            // only when the reply equals the original payload).
            if chain.as_ref() == Some(&decision) {
                // SAFETY: host buffer contract.
                return unsafe { reply_bytes(bytes, out, cap, out_len) };
            }
            let text = decision.to_string();
            // SAFETY: host buffer contract.
            unsafe { reply_bytes(text.as_bytes(), out, cap, out_len) }
        }
        PreStepNext::Fail => STATUS_FAILED,
    }
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once; the worker joins before the state drops.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.driver.begin_shutdown();
    if let Some(worker) = state.worker.take() {
        let _ = worker.join();
    }
}

#[cfg(test)]
mod tests;
