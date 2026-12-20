// Rust guideline compliant 2026-11-14
//! The dylib shell: the `lsp` service face over the provider registry
//! (dsh `packages/lsp/lsp` 1:1).
//!
//! `REGISTER_PROVIDER` keys the reservation by the inbound call's caller
//! activation (ABI v8 `caller_activation`); `QUERY` prunes dead owners
//! through `activation_alive`, selects a route by the path's final
//! extension, and forwards to the provider's own face; `RELEASE_BY_OWNER`
//! is the kernel watch delivery target.

use std::sync::Mutex;

use dougong_abi::{
    ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_INACTIVE,
    STATUS_INVALID_PAYLOAD, STATUS_OK, write_out,
};
use fr_wire::services::lsp::{
    METHOD_DESCRIBE, METHOD_QUERY, METHOD_REGISTER_PROVIDER, METHOD_RELEASE_BY_OWNER, SERVICE_NAME,
};
use serde_json::{Value, json};

use crate::registry::{LspFailure, LspRegistry, Route};

/// The plugin name (the loader row's `name` field).
const PLUGIN_NAME: &str = "fr-lsp";

/// The descriptor: provide `lsp`, consume nothing. The provider faces are
/// reached through their owners' `grant` (the service names are unknown at
/// load — the D31 runtime-unknown callback shape).
const DESCRIPTOR: &str = concat!(
    r#"{"name":"","#,
    r#""version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","provide":["lsp"],"inject":[]}"#
);

/// The copied host vtable (require + the two ABI v8 identity entries).
#[derive(Clone, Copy)]
struct HostSeam {
    host: HostExports,
}

impl HostSeam {
    /// One synchronous cross-plugin call; the failure arm keeps the
    /// provider's status and detail body verbatim.
    fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, Vec<u8>)> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned.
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
                    return Err((
                        STATUS_FAILED,
                        error_body("LSP_INTERNAL", "endpoint reply exceeds the size ceiling"),
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err((status, buf));
        }
    }

    /// The inbound call's caller activation id, when one exists.
    fn caller_activation(&self) -> Option<u64> {
        let mut buf = [0_u8; 64];
        let mut len = 0_usize;
        // SAFETY: the vtable is live; the out buffer is caller-owned.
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

    /// Whether one activation id is live (the pruning probe).
    ///
    /// `None` means the probe could not answer (the kernel reported a host
    /// error rather than a liveness verdict). Pruning must never treat that
    /// as death: a transient host error would otherwise delete a live
    /// owner's routes permanently, with no path back.
    fn activation_alive(&self, id: u64) -> Option<bool> {
        // SAFETY: the vtable is live; the probe is read-only.
        match unsafe { (self.host.activation_alive)(self.host.host_handle, id) } {
            STATUS_OK => Some(true),
            STATUS_INACTIVE => Some(false),
            _ => None,
        }
    }
}

/// A coded failure body (`{"code","message"}`), the shape the tool parses.
fn error_body(code: &str, message: &str) -> Vec<u8> {
    json!({ "code": code, "message": message })
        .to_string()
        .into_bytes()
}

/// The service state.
struct Shared {
    host: HostSeam,
    registry: Mutex<LspRegistry>,
}

impl Shared {
    /// Takes the registry lock, tolerating a poisoned holder.
    ///
    /// The registry is plain data (ids, routes, owner lists), so a panicked
    /// holder cannot leave it half-published: every mutation is a single
    /// all-or-nothing call. Tolerating the poison keeps a panic from
    /// escaping a `extern "C"` entry — an unwind there aborts the whole
    /// host, not just this call.
    fn registry(&self) -> std::sync::MutexGuard<'_, LspRegistry> {
        self.registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One failed call: the status and the body the caller receives verbatim.
#[derive(Debug)]
struct ShellFailure {
    status: i32,
    body: Vec<u8>,
}

impl ShellFailure {
    fn coded(status: i32, code: &str, message: &str) -> Self {
        Self {
            status,
            body: error_body(code, message),
        }
    }

    fn from_lsp(status: i32, failure: &LspFailure) -> Self {
        Self::coded(status, failure.code, &failure.message)
    }
}

/// The per-activation shell state the host handle points at.
struct ShellState {
    shared: Shared,
}

/// Decodes one request document.
fn decode(payload: &[u8]) -> Result<Value, ShellFailure> {
    serde_json::from_slice(payload).map_err(|error| {
        ShellFailure::coded(
            STATUS_INVALID_PAYLOAD,
            "LSP_BAD_REQUEST",
            &format!("request decode failed: {error}"),
        )
    })
}

fn dispatch(shared: &Shared, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_DESCRIBE => Ok(json!({ "name": PLUGIN_NAME, "service": SERVICE_NAME })
            .to_string()
            .into_bytes()),
        METHOD_REGISTER_PROVIDER => serve_register(shared, payload),
        METHOD_QUERY => serve_query(shared, payload),
        METHOD_RELEASE_BY_OWNER => serve_release(shared, payload),
        other => Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_BAD_REQUEST",
            &format!("unknown {PLUGIN_NAME} method {other}"),
        )),
    }
}

/// `{id, extension_to_language, service}` → `{}`.
fn serve_register(shared: &Shared, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let request = decode(payload)?;
    let id = request.get("id").and_then(Value::as_str).ok_or_else(|| {
        ShellFailure::coded(STATUS_FAILED, "LSP_BAD_REQUEST", "id must be a string")
    })?;
    let service = request
        .get("service")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ShellFailure::coded(STATUS_FAILED, "LSP_BAD_REQUEST", "service must be a string")
        })?;
    // A blank service would register a route no provider face can answer,
    // so every later query for its extensions would fail at the require.
    if service.trim().is_empty() {
        return Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_INVALID_PROVIDER",
            "an LSP provider service must be a non-empty string",
        ));
    }
    let extensions = request
        .get("extension_to_language")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            ShellFailure::coded(
                STATUS_FAILED,
                "LSP_BAD_REQUEST",
                "extension_to_language must be an object",
            )
        })?;
    // The registration owner is kernel-authoritative: the inbound call's
    // caller activation, never a request field.
    let owner = shared.host.caller_activation().ok_or_else(|| {
        ShellFailure::coded(
            STATUS_FAILED,
            "LSP_OWNER_REQUIRED",
            "provider registration requires an inbound activation",
        )
    })?;
    shared
        .registry()
        .register_provider(owner, id, extensions, service)
        .map_err(|failure| ShellFailure::from_lsp(STATUS_FAILED, &failure))?;
    Ok(b"{}".to_vec())
}

/// `{operation, file_path, position, workspace_root, timeout_ms?, abort_token?}`.
fn serve_query(shared: &Shared, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let request = decode(payload)?;
    // The service face is reachable directly by any holder of a grant, so
    // the required fields are validated before any I/O (the shared shape
    // checks keep this face and the provider face identical).
    let fields = fr_wire::services::lsp::validate_query(&request)
        .map_err(|refusal| ShellFailure::coded(STATUS_FAILED, refusal.code, &refusal.message))?;
    // The lazy backstop: prune owners whose teardown was orphaned past the
    // kernel's release delivery before selecting. The liveness probe is a
    // cross-plugin FFI call, so it runs OUTSIDE the registry lock: holding
    // the lock across N owner probes would serialize every query behind N
    // foreign calls, and a slow probe would block registrations too.
    let dead = {
        let registry = shared.registry();
        let owners: Vec<u64> = registry.owners();
        drop(registry);
        owners
            .into_iter()
            .filter(|owner| shared.host.activation_alive(*owner) == Some(false))
            .collect::<Vec<u64>>()
    };
    let route: Option<Route> = {
        let mut registry = shared.registry();
        registry.prune_owners(&dead);
        registry.select(&fields.file_path).cloned()
    };
    let Some(route) = route else {
        return Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_UNAVAILABLE",
            &format!("no LSP provider handles \"{}\"", fields.file_path),
        ));
    };
    let mut forward = json!({
        "provider": route.provider,
        "operation": fields.operation.label(),
        "file_path": fields.file_path,
        "position": { "line": fields.line, "character": fields.character },
        "workspace_root": fields.workspace_root,
        "language_id": route.language_id,
    });
    if let Some(frame) = forward.as_object_mut() {
        for key in ["timeout_ms", "abort_token"] {
            if let Some(value) = request.get(key) {
                frame.insert(key.to_owned(), value.clone());
            }
        }
    }
    let body = serde_json::to_vec(&forward).map_err(|error| {
        ShellFailure::coded(
            STATUS_FAILED,
            "LSP_INTERNAL",
            &format!("forward encode failed: {error}"),
        )
    })?;
    shared
        .host
        .require(
            &route.service,
            fr_wire::services::lsp_stdio::METHOD_QUERY,
            &body,
        )
        .map_err(|(status, body)| ShellFailure { status, body })
}

/// `{owner}` → `{}` (the kernel watch delivery).
///
/// The request body is not trusted on its own: the kernel delivers this face
/// with the disposed activation's own id, so the body's `owner` must equal
/// this call's caller activation. Without that check any grant holder could
/// release another owner's providers. A frame with no caller activation is
/// the kernel's own delivery (the documented ABI v8 shape for watch
/// deliveries), and only that frame may name an arbitrary owner.
fn serve_release(shared: &Shared, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let request = decode(payload)?;
    let owner = request
        .get("owner")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            ShellFailure::coded(STATUS_FAILED, "LSP_BAD_REQUEST", "owner must be an integer")
        })?;
    if let Some(caller) = shared.host.caller_activation()
        && caller != owner
    {
        return Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_OWNER_REQUIRED",
            &format!("release for owner {owner} refused: the caller is activation {caller}"),
        ));
    }
    shared.registry().release_owner(owner);
    Ok(b"{}".to_vec())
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
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value.
    let host = unsafe { *host };
    Box::into_raw(Box::new(ShellState {
        shared: Shared {
            host: HostSeam { host },
            registry: Mutex::new(LspRegistry::new()),
        },
    }))
    .cast::<std::os::raw::c_void>()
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
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host contract delivers `in_data` valid for `in_len`
        // readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    match dispatch(&state.shared, method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(failure) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(&failure.body, out, cap, out_len) };
            failure.status
        }
    }
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    // The kernel guarantees `call` and `teardown` never overlap and no call
    // can be in flight afterwards, so the state needs no disposal flag: a
    // flag would be a guard the kernel already provides (the dead-defence
    // shape this crate drops rather than carries).
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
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
    // No listeners are declared; the host never routes events here.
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
    // No waterfall is declared.
    STATUS_FAILED
}

mod export;

#[cfg(test)]
mod tests;
