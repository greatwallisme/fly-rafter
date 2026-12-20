// Rust guideline compliant 2026-12-18
//! The C-ABI dylib plugin shell for the Claude Code hook bridge.
//!
//! The shared runtime owns the listeners, tools callbacks, and dialect
//! payload mapping; this shell owns only the descriptor, config
//! validation, and the C-ABI export table.

use std::ffi::c_void;
use std::sync::OnceLock;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED,
    STATUS_OK, write_out,
};
use fr_hook_protocol::bridge::{BridgeState, EventReply, descriptor_json, setup_bridge};
use fr_hook_protocol::config::Dialect;

/// The plugin name (the loader row name and schema key).
pub const PLUGIN_NAME: &str = "fr-hooks-claude-code";

/// The bridge dialect this artifact hosts.
const DIALECT: Dialect = Dialect::ClaudeCode;

/// The static descriptor bytes (UTF-8 JSON).
fn descriptor_bytes() -> &'static [u8] {
    static DESCRIPTOR: OnceLock<String> = OnceLock::new();
    DESCRIPTOR
        .get_or_init(|| descriptor_json(DIALECT, env!("CARGO_PKG_VERSION")))
        .as_bytes()
}

/// Writes one failure detail into the caller-owned output buffer.
///
/// # Safety
///
/// The caller upholds the dougong out-buffer contract: `out` is writable
/// for `cap` bytes and `out_len` is a writable length slot.
unsafe fn fail(out: *mut u8, cap: usize, out_len: *mut usize, message: &str) -> i32 {
    let body = serde_json::json!({ "error": message }).to_string();
    // SAFETY: the caller-owned buffer contract is upheld by the caller.
    let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
    STATUS_FAILED
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host provides a cap-sized out-buffer and writable len.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as plugin_name.
    if unsafe { write_out(descriptor_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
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
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        eprintln!("{PLUGIN_NAME}: activation refused: config is not JSON");
        return std::ptr::null_mut();
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value) {
        eprintln!("{PLUGIN_NAME}: activation refused: config schema: {error}");
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of setup;
    // the vtable is copied by value (v3 contract).
    let exports = unsafe { *host };
    setup_bridge(DIALECT, exports, &config_value).map_or(std::ptr::null_mut(), |state| {
        Box::into_raw(state).cast::<c_void>()
    })
}

unsafe extern "C" fn call(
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
    let state = unsafe { &*handle.cast::<BridgeState>() };
    match state.call(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            // SAFETY: host buffer contract.
            unsafe { fail(out, cap, out_len, &message) }
        }
    }
}

unsafe extern "C" fn on_event(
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: in_len is nonzero and in_data is valid for in_len bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*handle.cast::<BridgeState>() };
    match state.on_event(event, payload, next_available) {
        Ok(EventReply::Reply(reply)) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Ok(EventReply::Deferred(replacement)) => {
            if let Some(bytes) = replacement {
                // SAFETY: host buffer contract; a CAPACITY answer retries.
                if !unsafe { write_out(&bytes, out, cap, out_len) } {
                    return STATUS_CAPACITY;
                }
            }
            STATUS_DEFERRED
        }
        Err(message) => {
            // SAFETY: host buffer contract.
            unsafe { fail(out, cap, out_len, &message) }
        }
    }
}

unsafe extern "C" fn on_next(
    handle: *mut c_void,
    _event: u32,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: the host passes one readable continuation payload.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*handle.cast::<BridgeState>() };
    match state.on_next(chain_status, chain) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            // SAFETY: host buffer contract.
            unsafe { fail(out, cap, out_len, &message) }
        }
    }
}

unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by setup and torn down exactly once;
    // every plugin-owned worker is joined before the box is freed.
    let state = unsafe { Box::from_raw(handle.cast::<BridgeState>()) };
    state.shutdown();
    drop(state);
}

/// Export table for the fr-hooks-claude-code dylib artifact.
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
