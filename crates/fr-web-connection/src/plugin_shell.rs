// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-web-connection` (W0 skeleton).
//!
//! The fr-web-connection artifact surface: the Host-fence trust gate, the launch-token + HMAC cookie auth (v1 browser/v2 API, scheme-scoped), the Peer lifecycle (/connect 302, one-socket cleanup right), and the /api buffered/streaming bridge (300 MiB dual cap, response-side disconnect). The webServer service is consumed lazily at activation time (descriptor static inject stays the single credentials edge).

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::json;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web-connection";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["connection"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["credentials"];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;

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

/// The shell state; the W0 skeleton carries no service logic yet.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (kept for the slice implementations).
    pub host: Option<HostExports>,
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(_state: &ShellState, method: u32, _payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => serde_json::to_vec(&json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
            "abiVersion": ABI_VERSION,
        }))
        .map_err(|error| format!("describe encode: {error}")),
        other => Err(format!(
            "unknown {PLUGIN_NAME} method {other} (skeleton state)"
        )),
    }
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
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let host = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    Box::into_raw(Box::new(ShellState { host })).cast::<std::ffi::c_void>()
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
    // No listeners are declared in the W0 skeleton.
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

/// Export table for the `fr-web-connection` dylib artifact.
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
    use super::{PLUGIN_NAME, PROVIDED_SERVICES, ShellState, descriptor_json, dispatch};

    fn bare_state() -> ShellState {
        ShellState { host: None }
    }

    #[test]
    fn descriptor_declares_the_w0_row_shape() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
    }

    #[test]
    fn describe_reports_the_first_provided_service() {
        let reply = dispatch(&bare_state(), 0, b"").expect("describe succeeds");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("describe is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["service"], PROVIDED_SERVICES[0]);
    }

    #[test]
    fn unknown_methods_fail_loud() {
        let error = dispatch(&bare_state(), 99, b"").expect_err("unknown method fails");
        assert!(error.contains("unknown"), "{error}");
    }
}
