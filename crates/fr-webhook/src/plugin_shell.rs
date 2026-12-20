// Rust guideline compliant 2026-12-18
//! The dougong C-ABI shell for the webhook runtime plugin.
//!
//! The descriptor provides `webhookRuntime` and declares the six consumed
//! service faces; `setup` copies the host vtable and builds the runtime;
//! `call` serves describe/register/dispatch/release-by-owner over the
//! dynamic channel; `teardown` cancels and joins every active rule worker.

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::webhook_runtime::{
    METHOD_DESCRIBE, METHOD_DISPATCH, METHOD_REGISTER, METHOD_RELEASE_BY_OWNER, SERVICE_NAME,
};
use serde_json::{Value, json};

use crate::runtime::{Host, Runtime};

/// The plugin name (the loader row name and schema key).
pub const PLUGIN_NAME: &str = "fr-webhook";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &[SERVICE_NAME];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &[
    "agent",
    "agent-default-model",
    "agentPresets",
    "permission-presets",
    "session-title",
    "workspace",
];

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

/// One copied host vtable feeding the runtime's outbound calls.
#[derive(Clone, Copy)]
struct HostSeam {
    host: HostExports,
}

impl std::fmt::Debug for HostSeam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostSeam").finish_non_exhaustive()
    }
}

// SAFETY: the ABI v3 vtable contract allows require/caller_activation from any
// plugin thread, concurrently; the copy stays valid until this activation's
// teardown returns, and the runtime joins every worker before teardown.
unsafe impl Send for HostSeam {}
// SAFETY: same vtable contract as the Send impl.
unsafe impl Sync for HostSeam {}

impl HostSeam {
    /// One synchronous cross-plugin call on the growable buffer protocol.
    fn call(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // teardown returns; buffers are caller-owned.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply for {service}.{method} exceeds the size ceiling"
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(error_text(status, &buf));
        }
    }

    /// Reads this activation's inbound caller activation id.
    fn caller_activation(&self) -> Option<u64> {
        let mut buf = [0_u8; 64];
        let mut len = 0_usize;
        // SAFETY: the vtable is live; the out-buffer is caller-owned.
        let status = unsafe {
            (self.host.caller_activation)(
                self.host.host_handle,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
            )
        };
        if status != STATUS_OK {
            return None;
        }
        let doc: Value = serde_json::from_slice(&buf[..len]).ok()?;
        doc.get("activation").and_then(Value::as_u64)
    }
}

impl Host for HostSeam {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.call(service, method, payload)
    }

    fn caller_activation(&self) -> Option<u64> {
        Self::caller_activation(self)
    }
}

/// Renders one failed outbound call's body as the diagnostic string.
fn error_text(status: i32, body: &[u8]) -> String {
    let raw = String::from_utf8_lossy(body);
    if let Ok(value) = serde_json::from_str::<Value>(&raw) {
        if let Some(message) = value.get("error").and_then(Value::as_str) {
            return message.to_owned();
        }
        if let Some(message) = value
            .get("error")
            .and_then(Value::as_object)
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
        {
            return message.to_owned();
        }
        if let Some(message) = value.get("message").and_then(Value::as_str) {
            return message.to_owned();
        }
    }
    if raw.trim().is_empty() {
        format!("service call failed with status {status}")
    } else {
        raw.into_owned()
    }
}

/// The per-activation shell state the host handle points at.
pub(crate) struct ShellState {
    runtime: Runtime,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Serves one inbound service call (the testable entry behind the C export).
///
/// # Errors
///
/// A transport/parse/domain failure the shell returns as `STATUS_FAILED`
/// with a `{"error": message}` body.
pub(crate) fn serve(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => serde_json::to_vec(&json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }))
        .map_err(|error| format!("describe encode: {error}")),
        METHOD_REGISTER | METHOD_DISPATCH | METHOD_RELEASE_BY_OWNER => {
            let request: Value = if payload.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(payload)
                    .map_err(|error| format!("payload decode: {error}"))?
            };
            match method {
                METHOD_REGISTER => state.runtime.register(&request)?,
                METHOD_DISPATCH => state.runtime.dispatch(&request)?,
                METHOD_RELEASE_BY_OWNER => state.runtime.release_by_owner(&request)?,
                _ => unreachable!("the outer match only admits the three rule methods"),
            }
            Ok(b"{}".to_vec())
        }
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a cap-sized out-buffer and a writable len.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: same host buffer contract as plugin_name.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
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
        // SAFETY: the activation contract keeps config readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(mut config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        eprintln!("{PLUGIN_NAME}: activation refused: config is not JSON");
        return std::ptr::null_mut();
    };
    if config_value.is_null() {
        config_value = json!({});
    }
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value) {
        eprintln!("{PLUGIN_NAME}: activation refused: config schema: {error}");
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of setup;
    // the vtable is copied by value (the v3 contract).
    let exports = unsafe { *host };
    let runtime = Runtime::new(Arc::new(HostSeam { host: exports }));
    Box::into_raw(Box::new(ShellState { runtime })).cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
    handle: *mut c_void,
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: in_len is nonzero and in_data is valid for in_len bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: handle came from setup and is live until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match serve(state, method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
                STATUS_FAILED
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
    }
}

pub(crate) unsafe extern "C" fn on_event(
    _handle: *mut c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let body = br#"{"error":"fr-webhook declares no event listeners"}"#;
    // SAFETY: host buffer contract.
    if unsafe { write_out(body, out, cap, out_len) } {
        STATUS_FAILED
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn on_next(
    _handle: *mut c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let body = br#"{"error":"fr-webhook has no deferred continuations"}"#;
    // SAFETY: host buffer contract.
    if unsafe { write_out(body, out, cap, out_len) } {
        STATUS_FAILED
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by setup and torn down exactly once;
    // the runtime joins every plugin-owned worker before this returns.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.runtime.shutdown();
    drop(state);
}
