// Rust guideline compliant 2026-12-23
//! The C-ABI dylib shell for `fr-workflow-library`.

use std::ffi::c_void;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_host_link::HostLink;
use fr_wire::services::{commands, workflow_library as library_wire};
use serde_json::{Value, json};

use crate::library::{PLUGIN_NAME, WorkflowLibrary};

const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-workflow-library\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"workflowLibrary\"],\"inject\":[",
    "\"fs\",\"workflowEngine\",\"commands\",\"working-directory\"],\"listen\":{}}"
);

struct ShellState {
    library: WorkflowLibrary,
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
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for setup; the vtable is
    // copied by value.
    let link = HostLink::new(unsafe { *host });
    if let Err(error) = link.grant(commands::SERVICE_NAME, library_wire::SERVICE_NAME) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: grant to commands: {error}");
        return std::ptr::null_mut();
    }
    let library = WorkflowLibrary::new(link);
    library.scan_initial();
    Box::into_raw(Box::new(ShellState { library })).cast::<c_void>()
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
    let state = unsafe { &*handle.cast::<ShellState>() };
    match state.library.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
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

const unsafe extern "C" fn on_next(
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

unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the host calls teardown exactly once for the setup handle.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the library dylib artifact.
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

/// Reads one JSON value (used by shell tests).
#[must_use]
pub fn descriptor_value() -> Value {
    serde_json::from_str(DESCRIPTOR).unwrap_or(Value::Null)
}
