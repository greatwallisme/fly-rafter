// Rust guideline compliant 2026-12-24
//! The C-ABI dylib shell for `fr-session-folds`.
//!
//! The service dispatches only pure JSON-in/JSON-out fold and view
//! endpoints; `setup` grants the `session-projections` relay the D31
//! call right and the handlers never require another service.

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_wire::services::{session_folds, session_projections};
use serde_json::json;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-session-folds";

/// The static descriptor the loader consumes.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-session-folds\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-folds\"],\"inject\":[\"session-projections\"],",
    "\"listen\":{}}"
)
.as_bytes();

/// Dispatches one pure projection endpoint.
///
/// # Errors
///
/// The unknown-method refusal or the owner fold/view refusal text.
pub fn serve(method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        session_folds::METHOD_DESCRIBE => serde_json::to_vec(&json!({
            "name": PLUGIN_NAME,
            "service": session_folds::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }))
        .map_err(|error| format!("{PLUGIN_NAME} describe encode failed: {error}")),
        session_folds::METHOD_AGENT_TURN_BOUNDARY_FOLD => {
            fr_agent_loop::fold_endpoint::serve_turn_boundary(payload)
        }
        session_folds::METHOD_AGENT_INBOX_FOLD => {
            fr_agent_loop::fold_endpoint::serve_inbox(payload)
        }
        session_folds::METHOD_AGENT_MODEL_SELECTION_FOLD => {
            fr_agent_loop::fold_endpoint::serve_model_selection(payload)
        }
        session_folds::METHOD_AGENT_SYSTEM_SECTIONS_FOLD => {
            fr_agent_loop::fold_endpoint::serve_system_sections(payload)
        }
        session_folds::METHOD_AGENT_INBOX_VIEW => fr_agent_loop::fold_endpoint::serve_view(payload),
        session_folds::METHOD_AGENT_MODEL_SELECTION_VIEW => {
            fr_agent_loop::fold_endpoint::serve_model_selection_view(payload)
        }
        session_folds::METHOD_SUBAGENT_CATALOG_FOLD => {
            subagent(fr_subagent::wire::METHOD_FOLD_CATALOG, payload)
        }
        session_folds::METHOD_SUBAGENT_TIMING_FOLD => {
            subagent(fr_subagent::wire::METHOD_FOLD_TIMING, payload)
        }
        session_folds::METHOD_SUBAGENT_IDENTITY_FOLD => {
            subagent(fr_subagent::wire::METHOD_FOLD_IDENTITY, payload)
        }
        session_folds::METHOD_SUBAGENT_AGENT_PRESET_FOLD => {
            subagent(fr_subagent::wire::METHOD_FOLD_AGENT_PRESET, payload)
        }
        session_folds::METHOD_SUBAGENT_CATALOG_VIEW => {
            subagent(fr_subagent::wire::METHOD_VIEW_CATALOG, payload)
        }
        session_folds::METHOD_SUBAGENT_TIMING_VIEW => {
            subagent(fr_subagent::wire::METHOD_VIEW_TIMING, payload)
        }
        session_folds::METHOD_SUBAGENT_IDENTITY_VIEW => {
            subagent(fr_subagent::wire::METHOD_VIEW_IDENTITY, payload)
        }
        session_folds::METHOD_SUBAGENT_AGENT_PRESET_VIEW => {
            subagent(fr_subagent::wire::METHOD_VIEW_AGENT_PRESET, payload)
        }
        other => Err(format!("{PLUGIN_NAME} provides no method {other}")),
    }
}

fn subagent(method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    fr_subagent::projection_endpoint::serve_projection_endpoint(method, payload)
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::ffi::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for setup; copied by value.
    let link = fr_host_link::HostLink::new(unsafe { *host });
    if let Err(error) = link.grant(
        session_projections::SERVICE_NAME,
        session_folds::SERVICE_NAME,
    ) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: grant session-projections: {error}");
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(())).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::ffi::c_void,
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
        // SAFETY: in_data is valid for in_len readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    match serve(method, payload) {
        Ok(bytes) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&bytes, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(detail) => {
            let body = json!({ "error": detail }).to_string();
            // SAFETY: host buffer contract.
            if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
                STATUS_FAILED
            } else {
                STATUS_CAPACITY
            }
        }
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::ffi::c_void,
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

const unsafe extern "C" fn on_next(
    _handle: *mut std::ffi::c_void,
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

unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: handle came from setup and is live until teardown.
    drop(unsafe { Box::from_raw(handle.cast::<()>()) });
}

/// Export table for the fr-session-folds dylib artifact.
#[cfg(feature = "plugin-export")]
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

/// The static descriptor (used by structural tests).
#[must_use]
pub fn descriptor_value() -> serde_json::Value {
    serde_json::from_slice(DESCRIPTOR).unwrap_or(serde_json::Value::Null)
}
