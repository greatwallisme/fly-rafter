// Rust guideline compliant 2026-12-19
//! The C-ABI dylib shell for the SSH connection plugin.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::ssh as ssh_wire;
use serde_json::{Value, json};

use crate::config::Config;
use crate::connection::Connection;
use crate::protocol::RpcError;
use crate::schemas::StreamEndpoint;

/// The plugin name (the loader row and schema key).
pub const PLUGIN_NAME: &str = "fr-ssh";

/// The static descriptor the loader consumes.
const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-ssh\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"ssh\"],\"inject\":[],\"listen\":{}}"
);

#[derive(Debug)]
enum RequestStatus {
    Pending,
    Done(Value),
    Error(RpcError),
}

#[derive(Debug)]
struct RequestEntry {
    status: RequestStatus,
    cancel: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<String>>>,
    join: Option<std::thread::JoinHandle<()>>,
}

/// The state the host setup handle points at.
struct ShellState {
    connection: Arc<Connection>,
    requests: Arc<Mutex<HashMap<String, RequestEntry>>>,
    next_id: AtomicU64,
    disposed: Arc<AtomicBool>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

impl ShellState {
    fn serve(&self, method: u32, request: &Value) -> Result<Value, String> {
        match method {
            ssh_wire::METHOD_DESCRIBE => Ok(json!({
                "plugin": PLUGIN_NAME,
                "service": ssh_wire::SERVICE_NAME,
                "methods": [
                    "describe", "hello", "ptcLaunch", "requestStart", "requestPoll",
                    "requestCancel", "streamAddress", "streamRelease",
                ],
            })),
            ssh_wire::METHOD_HELLO => serde_json::to_value(self.connection.hello())
                .map_err(|error| format!("ssh hello encode failed: {error}")),
            ssh_wire::METHOD_PTC_LAUNCH => {
                self.connection.ptc_launch().map_err(|error| error.message)
            }
            ssh_wire::METHOD_REQUEST_START => self.start_request(request),
            ssh_wire::METHOD_REQUEST_POLL => self.poll_request(request),
            ssh_wire::METHOD_REQUEST_CANCEL => self.cancel_request(request),
            ssh_wire::METHOD_STREAM_ADDRESS => {
                let endpoint = StreamEndpoint {
                    path: require_str(request, "path")?,
                    capability: require_str(request, "capability")?,
                };
                let address = self
                    .connection
                    .prepare_stream_address(&endpoint)
                    .map_err(|error| error.message)?;
                Ok(json!({ "path": address.path, "token": address.token }))
            }
            ssh_wire::METHOD_STREAM_RELEASE => {
                let token = require_str(request, "token")?;
                self.connection.release_stream(&token);
                Ok(json!({}))
            }
            other => Err(format!("unknown ssh method {other}")),
        }
    }

    fn start_request(&self, request: &Value) -> Result<Value, String> {
        if self.disposed.load(Ordering::SeqCst) {
            return Err("SSH connection is closed".to_owned());
        }
        let method = require_str(request, "method")?;
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let wait = request
            .get("wait")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let id = format!("ssh-{}", self.next_id.fetch_add(1, Ordering::SeqCst) + 1);
        let cancel = Arc::new(AtomicBool::new(false));
        let reason = Arc::new(Mutex::new(None));
        let worker_cancel = Arc::clone(&cancel);
        let worker_reason = Arc::clone(&reason);
        let table = Arc::clone(&self.requests);
        let connection = Arc::clone(&self.connection);
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                id.clone(),
                RequestEntry {
                    status: RequestStatus::Pending,
                    cancel,
                    reason,
                    join: None,
                },
            );
        let worker_id = id.clone();
        let spawn = std::thread::Builder::new()
            .name(format!("fr-ssh-request-{worker_id}"))
            .spawn(move || {
                let pair = (worker_cancel, worker_reason);
                let result = connection.request_cancelable(&method, params, wait, Some(&pair));
                let mut guard = table.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(entry) = guard.get_mut(&worker_id) {
                    entry.status = match result {
                        Ok(value) => RequestStatus::Done(value),
                        Err(error) => RequestStatus::Error(error),
                    };
                }
            });
        let join = match spawn {
            Ok(join) => join,
            Err(error) => {
                self.requests
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                return Err(format!("ssh request worker spawn failed: {error}"));
            }
        };
        if let Some(entry) = self
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&id)
        {
            entry.join = Some(join);
        }
        Ok(json!({ "id": id }))
    }

    fn poll_request(&self, request: &Value) -> Result<Value, String> {
        let id = require_str(request, "id")?;
        let mut table = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = table.get_mut(&id) else {
            return Err(format!("unknown ssh request id {id}"));
        };
        match &entry.status {
            RequestStatus::Pending => Ok(json!({ "status": "pending" })),
            RequestStatus::Done(value) => {
                let value = value.clone();
                let finish = table.remove(&id);
                drop(table);
                finish_entry(finish);
                Ok(json!({ "status": "done", "value": value }))
            }
            RequestStatus::Error(error) => {
                let error = error.clone();
                let finish = table.remove(&id);
                drop(table);
                finish_entry(finish);
                Ok(json!({ "status": "error", "error": error }))
            }
        }
    }

    fn cancel_request(&self, request: &Value) -> Result<Value, String> {
        let id = require_str(request, "id")?;
        let table = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = table.get(&id) {
            entry.cancel.store(true, Ordering::SeqCst);
            *entry.reason.lock().unwrap_or_else(PoisonError::into_inner) = Some(
                "SSH operation cancelled; a completed remote mutation is not rolled back"
                    .to_owned(),
            );
        }
        drop(table);
        Ok(json!({}))
    }

    fn dispose_all(&self) {
        if self.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        let entries = {
            let mut table = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
            for entry in table.values() {
                entry.cancel.store(true, Ordering::SeqCst);
                *entry.reason.lock().unwrap_or_else(PoisonError::into_inner) = Some(
                    "SSH operation cancelled; a completed remote mutation is not rolled back"
                        .to_owned(),
                );
            }
            std::mem::take(&mut *table)
        };
        let _ignored = self.connection.dispose();
        for (_, entry) in entries {
            if let Some(join) = entry.join {
                let _ignored = join.join();
            }
        }
    }
}

fn finish_entry(entry: Option<RequestEntry>) {
    if let Some(entry) = entry
        && let Some(join) = entry.join
    {
        let _ignored = join.join();
    }
}

fn require_str(request: &Value, key: &str) -> Result<String, String> {
    request
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("ssh request requires string field `{key}`"))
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

/// The activation entry: validates config, starts the connection and
/// verifies the helper handshake before the service commits.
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
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let config_value: Value = if let Ok(value) = serde_json::from_slice(config_bytes) {
        value
    } else {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config is not JSON");
        return std::ptr::null_mut();
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config schema: {error}");
        return std::ptr::null_mut();
    }
    let config = match Config::parse(&config_value) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: {error}");
            return std::ptr::null_mut();
        }
    };
    let connection = match Connection::start(config) {
        Ok(connection) => connection,
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: {error}");
            return std::ptr::null_mut();
        }
    };
    Box::into_raw(Box::new(ShellState {
        connection,
        requests: Arc::new(Mutex::new(HashMap::new())),
        next_id: AtomicU64::new(0),
        disposed: Arc::new(AtomicBool::new(false)),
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
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(payload) {
            Ok(value) => value,
            Err(error) => {
                let body = json!({ "error": format!("ssh payload decode failed: {error}") });
                return write_reply(
                    body.to_string().as_bytes(),
                    out,
                    cap,
                    out_len,
                    STATUS_FAILED,
                );
            }
        }
    };
    // SAFETY: handle came from setup and is live until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match state.serve(method, &request) {
        Ok(reply) => match serde_json::to_vec(&reply) {
            Ok(bytes) => write_reply(&bytes, out, cap, out_len, STATUS_OK),
            Err(error) => {
                let body = json!({ "error": format!("ssh reply encode failed: {error}") });
                write_reply(
                    body.to_string().as_bytes(),
                    out,
                    cap,
                    out_len,
                    STATUS_FAILED,
                )
            }
        },
        Err(detail) => {
            let body = json!({ "error": detail }).to_string();
            write_reply(body.as_bytes(), out, cap, out_len, STATUS_FAILED)
        }
    }
}

fn write_reply(bytes: &[u8], out: *mut u8, cap: usize, out_len: *mut usize, ok_status: i32) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(bytes, out, cap, out_len) } {
        ok_status
    } else {
        STATUS_CAPACITY
    }
}

/// No listeners are declared; the host never routes events here.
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

/// Teardown: disposes the helper connection and joins request workers.
///
/// # Safety
///
/// The handle is the setup product, taken back exactly once.
pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the host calls teardown exactly once for the setup handle.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.dispose_all();
}

#[cfg(test)]
mod tests {
    use super::DESCRIPTOR;
    use serde_json::Value;

    #[test]
    fn descriptor_declares_the_ssh_service() {
        let descriptor: Value =
            serde_json::from_slice(DESCRIPTOR.as_bytes()).expect("descriptor JSON");
        assert_eq!(descriptor["name"], "fr-ssh");
        assert_eq!(descriptor["provide"], serde_json::json!(["ssh"]));
        assert_eq!(descriptor["inject"], serde_json::json!([]));
    }
}
