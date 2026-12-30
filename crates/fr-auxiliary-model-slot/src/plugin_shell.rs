// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for one `auxiliary-model-<task>` preference row.
//!
//! `setup` validates the row configuration and registers the task's live
//! preference with the `auxiliaryModel` service; `teardown` unregisters it.
//! The row provides no service of its own.

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::auxiliary_model as wire;
use serde_json::{Value, json};

use crate::config::SlotConfig;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-auxiliary-model-slot";

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [],
        "inject": [wire::SERVICE_NAME],
        "listen": {},
    })
    .to_string()
}

/// One activation's state: the link and the registered task id.
struct ShellState {
    link: HostLink,
    task: Mutex<String>,
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

/// Extracts the human message from one service refusal body.
fn refusal_message(body: &[u8]) -> String {
    let raw = String::from_utf8_lossy(body);
    if let Ok(doc) = serde_json::from_str::<Value>(&raw)
        && let Some(message) = doc
            .pointer("/error/message")
            .and_then(Value::as_str)
            .or_else(|| doc.get("error").and_then(Value::as_str))
    {
        return message.to_owned();
    }
    raw.into_owned()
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
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &value) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    let config = match SlotConfig::parse(&value) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    let payload = config.registration_payload();
    let bytes = match serde_json::to_vec(&payload) {
        Ok(bytes) => bytes,
        Err(error) => {
            report_setup_failure(&format!("preference encode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) =
        link.require_status(wire::SERVICE_NAME, wire::METHOD_REGISTER_PREFERENCE, &bytes)
    {
        report_setup_failure(&format!(
            "preference registration failed: {}",
            refusal_message(&error.1)
        ));
        return std::ptr::null_mut();
    }
    let state = ShellState {
        link,
        task: Mutex::new(config.task),
    };
    Box::into_raw(Box::new(state)).cast::<c_void>()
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
    // The row provides no service; any inbound call is a protocol error.
    let body = json!({ "error": { "name": "Error", "message": format!("unknown {PLUGIN_NAME} method {method}") } })
        .to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
    STATUS_FAILED
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    let task = state
        .task
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    if !task.is_empty()
        && let Ok(bytes) = serde_json::to_vec(&json!({ "task": task }))
    {
        let _ = state.link.require_status(
            wire::SERVICE_NAME,
            wire::METHOD_UNREGISTER_PREFERENCE,
            &bytes,
        );
    }
}

pub(crate) const unsafe extern "C" fn on_event(
    _handle: *mut c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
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

#[cfg(test)]
mod tests;
