//! The `fr-ide` dylib shell: descriptor, activation, service dispatch and
//! teardown.

use std::sync::Arc;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::ide as ide_wire;
use serde_json::{Value, json};

use crate::client::Runtime;
use crate::selection::{self, CachedSelection};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-ide";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &[ide_wire::SERVICE_NAME];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["working-directory"];

/// The descriptor: provide `ide`, consume the live working directory.
pub(crate) fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {},
    })
    .to_string()
}

/// The plugin shell state.
pub struct ShellState {
    cache: Arc<CachedSelection>,
    link: HostLink,
    runtime: Option<Runtime>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Reads `sessionId` from one decoded request.
fn session_id(request: &Value) -> Result<&str, String> {
    request
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "sessionId must be a non-empty string".to_owned())
}

/// Resolves one session's current working directory through the
/// `working-directory` service (the authoritative live workspace root).
fn session_root(link: &HostLink, session: &str) -> Result<String, String> {
    let payload = serde_json::to_vec(&json!({ "agent": session }))
        .map_err(|error| format!("working-directory payload encode: {error}"))?;
    let reply = link.require(
        fr_wire::services::working_directory::SERVICE_NAME,
        fr_wire::services::working_directory::METHOD_GET,
        &payload,
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("working-directory reply decode: {error}"))?;
    value
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "working-directory reply carries no cwd".to_owned())
}

/// Serves one request against a resolved workspace root (pure dispatch so
/// tests can drive every method without a host vtable).
pub(crate) fn serve_with_root(
    cache: &CachedSelection,
    method: u32,
    request: &Value,
    root: &str,
) -> Result<Value, String> {
    if method == ide_wire::METHOD_DESCRIBE {
        return Ok(json!({
            "plugin": PLUGIN_NAME,
            "service": ide_wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }));
    }
    let _session = session_id(request)?;
    Ok(match method {
        ide_wire::METHOD_STATE => {
            let selection = cache.get_for(root);
            json!({
                "pill": selection::pill_label(&selection),
                "summary": selection::timeline_summary(&selection),
            })
        }
        ide_wire::METHOD_CONTEXT => {
            let selection = cache.get_for(root);
            json!({ "text": selection::render_ide_context(&selection) })
        }
        ide_wire::METHOD_DISMISS => json!({ "dismissed": cache.dismiss_current(root) }),
        ide_wire::METHOD_CONSUME => json!({ "consumed": cache.consume_current(root) }),
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    })
}

/// Serves one inbound method call.
///
/// # Errors
///
/// Payload decode, unknown method, or the working-directory lookup refusal.
pub fn serve(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
    };
    if method == ide_wire::METHOD_DESCRIBE {
        let reply = serve_with_root(&state.cache, method, &request, "")?;
        return serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"));
    }
    let session = session_id(&request)?;
    let root = session_root(&state.link, session)?;
    let reply = serve_with_root(&state.cache, method, &request, &root)?;
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
}

pub(super) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable is valid for this call; copying by value is the
    // sanctioned dylib pattern.
    let host_value = unsafe { *host };
    let link = HostLink::new(host_value);
    let cache = Arc::new(CachedSelection::new());
    let runtime = match Runtime::spawn(Arc::clone(&cache), link) {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln_stderr(&format!(
                "{PLUGIN_NAME}: activation declined (client thread spawn failed: {error})"
            ));
            return std::ptr::null_mut();
        }
    };
    let state = Box::new(ShellState {
        cache,
        link,
        runtime: Some(runtime),
    });
    Box::into_raw(state).cast::<std::os::raw::c_void>()
}

pub(super) unsafe extern "C" fn call(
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` is non-null, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle is live until teardown.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match serve(state, method, payload) {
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

pub(super) const unsafe extern "C" fn on_event(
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

pub(super) const unsafe extern "C" fn on_next(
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

pub(super) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    if let Some(mut runtime) = state.runtime.take() {
        runtime.shutdown();
    }
    drop(state);
}

/// Writes one line to stderr.
fn writeln_stderr(message: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut stderr = std::io::stderr().lock();
    writeln!(stderr, "{message}")
}
