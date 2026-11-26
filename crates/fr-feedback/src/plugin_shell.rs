// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-feedback` (appendix v3 §8.5/§9.1).
//!
//! The artifact provides `messageFeedback` and `sessionFeedback`, injects
//! `storage-domain` plus the faces the engine calls (`session-persistence`
//! and `agent`), and declares its two durable event types at activation
//! time (the Q34A vocabulary channel; the `/feedback` command's
//! `feedback/record` is `fr-commands`' declaration, not this artifact's).

use std::sync::Mutex;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use fr_wire::services::message_feedback as message_feedback_wire;
use fr_wire::services::session_feedback as session_feedback_wire;

use crate::engine::{Engine, Host as EngineHost};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-feedback";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["messageFeedback", "sessionFeedback"];

/// Every service this artifact injects (descriptor static edges).
///
/// The persistence faces the engine reads and appends through, the
/// agent liveness probe, and the W0 `storage-domain` row (the appendix
/// row table's static edge — one inject edge per declared service).
pub const INJECTED_SERVICES: &[&str] = &["storage-domain", "session-persistence", "agent"];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;

/// The copied host link (the fr-commands judgment: one require/emit
/// wrapper over the copied vtable).
struct HostLink {
    host: HostExports,
}

// SAFETY: the vtable contract allows require calls from any plugin
// thread; the copy stays valid until this activation's `teardown`.
unsafe impl Send for HostLink {}
// SAFETY: see `Send` — every call goes through the same serialized host
// entry point.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Wraps one copied vtable.
    const fn new(host: HostExports) -> Self {
        Self { host }
    }
}

impl EngineHost for HostLink {
    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service} request encode failed: {error}"))?;
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table
            // contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    bytes.as_ptr(),
                    bytes.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap *= 2;
                continue;
            }
            if status != dougong_abi::STATUS_OK {
                return Err(String::from_utf8_lossy(&buf[..len]).into_owned());
            }
            return serde_json::from_slice(&buf[..len])
                .map_err(|error| format!("{service} reply is not JSON: {error}"));
        }
    }
}

/// The shell state: the engine plus the note policy the row carried.
struct ShellState {
    /// The feedback engine (the folded domain logic).
    engine: Mutex<Engine>,
}

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {},
    })
    .to_string()
}

/// The row's note cap (the `max-note-bytes` key; absent rows take the
/// bundled default). A non-integer row declines the activation
/// fail-closed (the fr-shell `RowConfig` judgment).
fn note_cap_from(config: &[u8]) -> Result<u64, String> {
    let value: Value = if config.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(config).map_err(|error| format!("fr-feedback config: {error}"))?
    };
    if value.is_null() {
        return Ok(crate::engine::DEFAULT_MAX_NOTE_BYTES);
    }
    let row = value
        .get("max-note-bytes")
        .filter(|row| !row.is_null())
        .ok_or_else(|| "fr-feedback config: max-note-bytes is required".to_owned())?;
    let parsed = row
        .as_u64()
        .ok_or("fr-feedback config: max-note-bytes must be a positive integer")?;
    if parsed < 1 {
        return Err("fr-feedback config: max-note-bytes must be at least 1".to_owned());
    }
    Ok(parsed)
}

/// Routes one inbound `messageFeedback` call.
fn dispatch_message_feedback(
    state: &ShellState,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let engine = state.engine.lock().expect("engine lock");
    match method {
        message_feedback_wire::METHOD_LIST => {
            let session_id = require_str(payload, "sessionId")?;
            engine.list(&session_id)
        }
        message_feedback_wire::METHOD_PUT => {
            let session_id = require_str(payload, "sessionId")?;
            let message_id = require_str(payload, "messageId")?;
            let rating = require_str(payload, "rating")?;
            engine.put(
                &session_id,
                &message_id,
                &rating,
                optional_str(payload, "note").as_deref(),
                optional_str(payload, "category").as_deref(),
                optional_str(payload, "ifVersion").as_deref(),
            )
        }
        message_feedback_wire::METHOD_DELETE => {
            let session_id = require_str(payload, "sessionId")?;
            let message_id = require_str(payload, "messageId")?;
            engine.delete(
                &session_id,
                &message_id,
                optional_str(payload, "ifVersion").as_deref(),
            )
        }
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// Routes one inbound `sessionFeedback` call.
fn dispatch_session_feedback(
    state: &ShellState,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let engine = state.engine.lock().expect("engine lock");
    match method {
        session_feedback_wire::METHOD_RECORD => {
            let session_id = require_str(payload, "sessionId")?;
            engine.record_session(
                &session_id,
                optional_str(payload, "text").as_deref(),
                optional_str(payload, "category").as_deref(),
            )
        }
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// One non-empty string argument, or the decode refusal.
fn require_str(payload: &Value, key: &str) -> Result<String, String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("{PLUGIN_NAME} payload field {key} must be a non-empty string"))
}

/// One optional string argument.
fn optional_str(payload: &Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Dispatches one inbound method call on the first provided service.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
    };
    let reply = match method {
        METHOD_DESCRIBE => json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
            "abiVersion": ABI_VERSION,
        }),
        // The dispatch is per service name; both services share one
        // call face (the fr-shell four-band judgment) and the selector
        // band disambiguates them.
        fr_wire::services::message_feedback::METHOD_LIST
        | fr_wire::services::message_feedback::METHOD_PUT
        | fr_wire::services::message_feedback::METHOD_DELETE => {
            dispatch_message_feedback(state, method, &document)?
        }
        fr_wire::services::session_feedback::METHOD_RECORD => {
            dispatch_session_feedback(state, method, &document)?
        }
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
}

/// Declares this artifact's durable event types at activation time (the
/// idempotent ensure arm; a re-activation in a shared process-wide
/// vocabulary stays quiet).
///
/// # Errors
///
/// The persistence refusal text.
fn declare_events(link: &HostLink) -> Result<(), String> {
    link.call(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        &json!({ "types": crate::engine::DECLARED_EVENT_TYPES }),
    )
    .map(|_| ())
    .map_err(|error| format!("event declaration failed: {error}"))
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    // The note cap: a row the reader cannot honour declines the
    // activation fail-closed (the fr-shell RowConfig judgment).
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        &[]
    } else {
        // SAFETY: the host contract delivers `config` valid for
        // `config_len` readable bytes for the duration of the call.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(max_note_bytes) = note_cap_from(config_bytes) else {
        return std::ptr::null_mut();
    };
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    let Some(link) = link else {
        // The engine is unreachable without the host link: the domain
        // faces are its only I/O. The W0 skeleton tolerated a bare
        // state; the functional faces cannot.
        return std::ptr::null_mut();
    };
    if let Err(error) = declare_events(&link) {
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            format!("fr: feedback: {error}\n").as_bytes(),
        );
        return std::ptr::null_mut();
    }
    let state = Box::new(ShellState {
        engine: Mutex::new(Engine::new(Box::new(link), max_note_bytes)),
    });
    Box::into_raw(state).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the export-table
    // contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared.
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the `fr-feedback` dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests {
    use super::{
        INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES, descriptor_json, note_cap_from,
    };

    #[test]
    fn descriptor_declares_the_two_services_and_the_domain_edges() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
        assert_eq!(value["listen"], serde_json::json!({}));
    }

    #[test]
    fn note_cap_reads_the_row_and_defaults_absent() {
        assert_eq!(
            note_cap_from(b"").expect("absent row"),
            super::super::engine::DEFAULT_MAX_NOTE_BYTES
        );
        assert_eq!(
            note_cap_from(b"{\"max-note-bytes\": 2048}").expect("row"),
            2048
        );
        note_cap_from(b"{\"max-note-bytes\": 0}").expect_err("zero refuses");
        note_cap_from(b"{\"max-note-bytes\": \"x\"}").expect_err("a string refuses");
        note_cap_from(b"{}").expect_err("the row key is required");
    }
}
