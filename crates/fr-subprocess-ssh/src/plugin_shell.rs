// Rust guideline compliant 2026-12-19
//! The C-ABI dylib shell for the remote subprocess provider plugin.

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_ssh::client::ServiceCaller;
use fr_ssh::protocol::RpcError;
use fr_wire::services::subprocess_ssh as face;
use serde_json::{Value, json};

use crate::service::SshProcessService;

/// The plugin name (the loader row and schema key).
pub const PLUGIN_NAME: &str = "fr-subprocess-ssh";

/// The static descriptor the loader consumes.
const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-subprocess-ssh\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"subprocess-ssh\"],\"inject\":[\"ssh\"],\"listen\":{}}"
);

#[derive(Clone, Copy)]
struct HostLink {
    host: HostExports,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

// SAFETY: the host vtable handle is opaque and serialized per activation.
unsafe impl Send for HostLink {}
// SAFETY: see `Send`.
unsafe impl Sync for HostLink {}

impl HostLink {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, RpcError> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table contract.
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
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(RpcError::new("endpoint reply exceeds the size ceiling"));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(error_from_failure(&buf, status));
        }
    }

    fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live for this activation; both names
        // are read-only byte strings for the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }
}

fn error_from_failure(buf: &[u8], status: i32) -> RpcError {
    if let Ok(value) = serde_json::from_slice::<Value>(buf)
        && let Some(error) = value.get("error")
    {
        if let Some(object) = error.as_object() {
            return RpcError::named(
                object
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Error"),
                object
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("service operation failed"),
                object
                    .get("code")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
        }
        if let Some(message) = error.as_str() {
            return RpcError::new(message);
        }
    }
    RpcError::new(format!(
        "service call failed with host status {status}: {}",
        String::from_utf8_lossy(buf)
    ))
}

#[derive(Clone, Copy)]
struct HostCaller {
    link: HostLink,
}

impl ServiceCaller for HostCaller {
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, RpcError> {
        self.link.require(service, method, payload)
    }
}

struct ShellState {
    service: SshProcessService,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Writes the plugin name.
///
/// # Safety
///
/// The caller upholds the dougong out-buffer contract.
pub(crate) unsafe extern "C" fn name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes the static descriptor.
///
/// # Safety
///
/// The caller upholds the dougong out-buffer contract.
pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The activation entry: validates config, builds the helper bridge and
/// grants the service to the shell artifact.
///
/// # Safety
///
/// The host passes a valid vtable pointer and a readable config range.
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
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config is not JSON");
        return std::ptr::null_mut();
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config schema: {error}");
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for setup; the vtable is
    // copied by value.
    let host_copy = unsafe { *host };
    let link = HostLink { host: host_copy };
    if let Err(error) = link.grant("shell", face::SERVICE_NAME) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: {error}");
        return std::ptr::null_mut();
    }
    let caller = HostCaller { link };
    let requester_caller = caller;
    let requester = Arc::new(move |method: &str, params: Value, wait: bool| {
        fr_ssh::client::ssh_request(&requester_caller, method, &params, wait)
    });
    let prepare_caller = caller;
    let prepare_stream = Arc::new(move |endpoint: &fr_ssh::schemas::StreamEndpoint| {
        fr_ssh::client::prepare_stream(&prepare_caller, endpoint)
    });
    let release_caller = caller;
    let release_stream = Arc::new(move |token: &str| {
        fr_ssh::client::release_stream(&release_caller, token);
    });
    Box::into_raw(Box::new(ShellState {
        service: SshProcessService::new(requester, prepare_stream, release_stream),
    }))
    .cast::<c_void>()
}

/// Serves one provided-service method.
///
/// # Safety
///
/// The handle and buffers follow the dougong export contract.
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
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(payload) {
            Ok(value) => value,
            Err(error) => {
                return write_error(
                    &RpcError::new(format!("subprocess-ssh payload decode failed: {error}")),
                    out,
                    cap,
                    out_len,
                );
            }
        }
    };
    // SAFETY: handle came from setup and is live until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match state.service.serve(method, &request) {
        Ok(reply) => match serde_json::to_vec(&reply) {
            Ok(bytes) => {
                // SAFETY: host buffer contract.
                if unsafe { write_out(&bytes, out, cap, out_len) } {
                    STATUS_OK
                } else {
                    STATUS_CAPACITY
                }
            }
            Err(error) => write_error(
                &RpcError::new(format!("subprocess-ssh reply encode failed: {error}")),
                out,
                cap,
                out_len,
            ),
        },
        Err(error) => write_error(&error, out, cap, out_len),
    }
}

fn write_error(error: &RpcError, out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    let body = json!({ "error": {
        "name": error.name,
        "message": error.message,
        "code": error.code,
    }})
    .to_string();
    // SAFETY: host buffer contract.
    if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
        STATUS_FAILED
    } else {
        STATUS_CAPACITY
    }
}

/// No listeners are declared.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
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

/// No waterfall is declared.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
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

/// Teardown: drops the provider state.
///
/// # Safety
///
/// The handle is the setup product, taken back exactly once.
pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the host calls teardown exactly once.
    let _state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
}

#[cfg(test)]
mod tests {
    use super::DESCRIPTOR;
    use serde_json::Value;

    #[test]
    fn descriptor_declares_the_provider_and_ssh_dependency() {
        let descriptor: Value =
            serde_json::from_slice(DESCRIPTOR.as_bytes()).expect("descriptor JSON");
        assert_eq!(descriptor["name"], "fr-subprocess-ssh");
        assert_eq!(descriptor["provide"], serde_json::json!(["subprocess-ssh"]));
        assert_eq!(descriptor["inject"], serde_json::json!(["ssh"]));
    }
}
