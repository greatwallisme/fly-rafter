// Rust guideline compliant 2026-12-30
//! The dylib shell for the `execHosts` metadata registry (dsh
//! `ExecHostRegistry` list/get face).

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::exec_host;
use serde_json::{Value, json};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-exec-host";

/// The descriptor the loader consumes.
pub(crate) fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [exec_host::SERVICE_NAME],
        "inject": [],
        "listen": {},
    })
    .to_string()
}

#[derive(Debug, Clone)]
struct HostEntry {
    token: u64,
    handle: String,
    display_name: String,
}

/// The per-activation shell state.
pub struct ShellState {
    link: HostLink,
    hosts: Mutex<Vec<HostEntry>>,
    next_token: Mutex<u64>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    /// Builds the state over one copied vtable.
    #[must_use]
    pub const fn new(link: HostLink) -> Self {
        Self {
            link,
            hosts: Mutex::new(Vec::new()),
            next_token: Mutex::new(1),
        }
    }

    /// The hosted link (tests drive the service face).
    #[must_use]
    pub const fn link(&self) -> &HostLink {
        &self.link
    }

    fn list_value(&self) -> Value {
        let hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        json!({
            "hosts": hosts
                .iter()
                .map(|host| json!({ "handle": host.handle, "displayName": host.display_name }))
                .collect::<Vec<_>>(),
        })
    }

    pub(crate) fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
        };
        let reply = match method {
            exec_host::METHOD_DESCRIBE => json!({
                "plugin": PLUGIN_NAME,
                "service": exec_host::SERVICE_NAME,
                "abiVersion": ABI_VERSION,
            }),
            exec_host::METHOD_LIST => self.list_value(),
            exec_host::METHOD_REGISTER => {
                let handle = request
                    .get("handle")
                    .and_then(Value::as_str)
                    .filter(|handle| !handle.is_empty())
                    .ok_or_else(|| "execHosts register requires a non-empty handle".to_owned())?;
                let display_name = request
                    .get("displayName")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| {
                        "execHosts register requires a non-empty displayName".to_owned()
                    })?;
                let mut hosts = self
                    .hosts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if hosts.iter().any(|host| host.handle == handle) {
                    return Err(format!("Execution host \"{handle}\" is already registered"));
                }
                let token = {
                    let mut next = self
                        .next_token
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let token = *next;
                    *next += 1;
                    token
                };
                hosts.push(HostEntry {
                    token,
                    handle: handle.to_owned(),
                    display_name: display_name.to_owned(),
                });
                drop(hosts);
                json!({ "token": token })
            }
            exec_host::METHOD_UNREGISTER => {
                let token = request
                    .get("token")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "execHosts unregister requires token".to_owned())?;
                let mut hosts = self
                    .hosts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let before = hosts.len();
                hosts.retain(|host| host.token != token);
                json!({ "removed": hosts.len() != before })
            }
            exec_host::METHOD_GET => {
                let handle = request
                    .get("handle")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "execHosts get requires handle".to_owned())?;
                let hosts = self
                    .hosts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                json!({
                    "host": hosts
                        .iter()
                        .find(|host| host.handle == handle)
                        .map(|host| json!({
                            "handle": host.handle,
                            "displayName": host.display_name,
                        })),
                })
            }
            other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
    }
}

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
        report_setup_failure("setup requires a host vtable");
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    Box::into_raw(Box::new(ShellState::new(link))).cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if payload.is_null() || payload_len == 0 {
        &[]
    } else {
        // SAFETY: the host delivers `payload_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(error) => {
            let body = json!({ "error": error }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            STATUS_FAILED
        }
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

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}
