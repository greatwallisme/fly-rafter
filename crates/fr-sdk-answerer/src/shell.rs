//! The C-ABI dylib shell for the `sdk-answerer` endpoint activation.

use dougong_abi::{
    HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_host_link::HostLink;
use serde_json::{Value, json};

use crate::logic::{self, Registrations};
use crate::seam::{HostSeam, Seam};
use crate::wire::{DESCRIPTOR, PLUGIN_NAME, PROVIDED_SERVICE};

/// The activation-owned state behind the opaque setup handle.
pub struct ShellState {
    seam: Box<dyn Seam>,
    registrations: Registrations,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("registrations", &self.registrations)
            .finish_non_exhaustive()
    }
}

impl ShellState {
    /// Builds one state over a seam (test entry).
    #[must_use]
    pub fn new(seam: Box<dyn Seam>) -> Self {
        let registrations = logic::register(seam.as_ref());
        Self {
            seam,
            registrations,
        }
    }

    /// The registration tokens (test observation face).
    #[must_use]
    pub const fn registrations(&self) -> Registrations {
        self.registrations
    }

    /// Serves one `sdk-answerer` endpoint method.
    fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let kind = match method {
            m if m == fr_wire::sdk::ANSWERER_METHOD_APPROVAL => fr_wire::sdk::ANSWER_KIND_APPROVAL,
            m if m == fr_wire::sdk::ANSWERER_METHOD_QUESTION => fr_wire::sdk::ANSWER_KIND_QUESTION,
            other => return Err(format!("unknown {PROVIDED_SERVICE} method {other}")),
        };
        let payload: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("{kind} answerer payload must be JSON: {error}"))?;
        let reply = logic::answer(self.seam.as_ref(), kind, &payload)?;
        serde_json::to_vec(&reply)
            .map_err(|error| format!("{kind} answerer reply encode failed: {error}"))
    }
}

/// Writes one plugin-name export buffer.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe fn write_plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    unsafe { write_plugin_name(out, cap, len) }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the setup call.
    let exports = unsafe { *host };
    let seam = HostSeam::new(HostLink::new(exports));
    Box::into_raw(Box::new(ShellState {
        seam: Box::new(seam),
        registrations: logic::register(&seam),
    }))
    .cast::<std::os::raw::c_void>()
}

pub(crate) unsafe extern "C" fn call(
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
    // SAFETY: the handle was produced by setup and stays alive until
    // teardown reclaims it.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: in_len nonzero and in_data non-null per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let reply = match state.serve(method, payload) {
        Ok(reply) => reply,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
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

pub(crate) const unsafe extern "C" fn on_event(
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
    STATUS_FAILED
}

pub(crate) const unsafe extern "C" fn on_next(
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

pub(crate) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle came from setup and is torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    logic::unregister(state.seam.as_ref(), &state.registrations);
}

/// The ABI version the artifact was built against.
pub(crate) const ABI_VERSION: u32 = dougong_abi::ABI_VERSION;

/// Export table for the fr-sdk-answerer dylib artifact.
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
