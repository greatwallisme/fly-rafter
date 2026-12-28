//! The C-ABI dylib plugin shell (PRD 4.5): fr-llm's artifact surface over
//! the dougong dynamic channel.
//!
//! Kernel-family edge: this module tree is the only `dougong-abi`
//! consumer; the rest of the crate stays a plain rlib that the provider
//! artifacts link for the shared behavior library (assembly settlement,
//! error taxonomy, retry policy, projection, attribution).
//!
//! The shell provides the `llm` service (PRD 4.5/:336 — fr-agent-loop
//! injects `llm`, and the host contains no loop logic, so the service
//! lives in this artifact). The B2 generation trio (Q84-B2, Q85-C) is
//! live: `prepare_call`/`begin`/`drain`/`abort` serve the shared
//! [`crate::generation`] hub, and the channel-side registration protocol
//! (the runtime-registry slice, 18b Q7A) routes provider keys through
//! the `channel` module's proxies onto the provider plugins' own
//! generation faces.

mod channel;
mod directory;
mod export;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The provided-service name consumers inject (PRD :336 `inject llm`).
pub const SERVICE_NAME: &str = "llm";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-llm";

/// Method selector: shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = 1;

/// Method selector: register one provider route (`{provider, service}`).
pub const METHOD_REGISTER_ROUTE: u32 = fr_wire::services::llm::METHOD_REGISTER_ROUTE;

/// Method selector: list every declared configurable provider (`{}`).
pub const METHOD_LIST_CONFIGURABLE: u32 = fr_wire::services::llm::METHOD_LIST_CONFIGURABLE;

/// Method selector: register one directory slice (`{providers: [...]}`).
pub const METHOD_REGISTER_DIRECTORY: u32 = fr_wire::services::llm::METHOD_REGISTER_DIRECTORY;

/// Method selector: interrogate one draft endpoint
/// (`{settingsNs, request}`).
pub const METHOD_DISCOVER_MODELS: u32 = fr_wire::services::llm::METHOD_DISCOVER_MODELS;

/// The bus event a directory or route change publishes (the dsh
/// `llm/adapters-updated`; the fr payload is `{}` — dsh declares no
/// parameters).
const EVENT_ADAPTERS_UPDATED: &str = "llm/adapters-updated";

/// Event id the descriptor's listen map binds to
/// `llm/provider-chunk-ready` (the channel proxies' pull-now wake).
const EVENT_PROVIDER_READY: u32 = 1;

pub use crate::generation::{
    METHOD_ABORT, METHOD_BEGIN, METHOD_DRAIN, METHOD_FILE_REQUEST_TEXT, METHOD_FS_BACKEND,
    METHOD_IMAGE_REQUEST_PRICING, METHOD_LIST_MODELS, METHOD_LIST_PROVIDERS, METHOD_PREPARE_CALL,
    METHOD_RELEASE, METHOD_RESOLVE_MODEL_INFO, METHOD_SET_FS_BACKEND,
};

/// The descriptor the loader consumes: the `llm` service over the dynamic
/// channel, no listeners, no injected dependencies. The meter's file
/// handle-text resolver (the dsh `fileReadPath` chain) requires the
/// `attachments` service at request time (the local execution-world path
/// mapping is computed in-process from the advertised fs backend), but a
/// static inject would close the declaration cycle fr-llm -> attachments
/// -> ... -> llm and park both activations in `Pending` forever — the
/// 2026-11-05 18d ruling's exact shape. The capability therefore rides
/// the D31 grant fr-tools-builtin hands this activation at its own setup
/// (grants bind activation identities, not declarations).
/// The version is sourced from crate metadata so it cannot drift from
/// the artifact.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-llm\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"llm\"],\"inject\":[],\"listen\":{\"llm/provider-chunk-ready\":1}}"
)
.as_bytes();

/// The shell state (W3-b): the generation service plus the copied emit
/// vtable its notification seam publishes the chunk-ready notification
/// through.
///
/// The channel registry carries the registered-route proxies; the
/// directory carries the configurable-provider rows with their discovery
/// routing.
pub struct ShellState {
    service: crate::generation::GenerationService,
    registry: std::sync::Arc<channel::ChannelRegistry>,
    /// The configurable-provider directory + discovery registry (the
    /// settings-page seams; PRD 19.2 条 53).
    directory: directory::Directory,
    /// The copied emit vtable the directory changes publish
    /// `llm/adapters-updated` through (`None` keeps the quiet seam — the
    /// test-only bare state).
    emit: Option<crate::generation::EmitVtable>,
    /// Whether the active execution world is remote (`fs-backend: ssh`):
    /// the resolver then keeps the no-path arm without requiring the
    /// `fr-tools-builtin` fs face whose instance lock a tool call holds
    /// across an approval wait.
    fs_backend_remote: Arc<AtomicBool>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("service", &self.service)
            .field("registry", &self.registry)
            .field("directory", &self.directory)
            .field("emit", &self.emit.is_some())
            .field(
                "fs_backend_remote",
                &self.fs_backend_remote.load(Ordering::Acquire),
            )
            .finish()
    }
}

impl ShellState {
    /// Assembles the state over one copied vtable (the emit seam; a null
    /// host keeps the quiet seam and a link-less channel registry).
    #[must_use]
    pub fn new(host: Option<crate::generation::EmitVtable>) -> Self {
        let notify = host.map_or_else(crate::generation::quiet_notify, |vtable| {
            vtable.notify_seam()
        });
        let registry = std::sync::Arc::new(channel::ChannelRegistry::new());
        let mut service = crate::generation::GenerationService::new(notify);
        let fs_backend_remote = Arc::new(AtomicBool::new(false));
        // The vtable copy was taken by value at the `setup` boundary (the
        // sanctioned pattern, dylib-plugin.md); raw_host() hands the same
        // copy to the channel require link.
        if let Some(vtable) = host {
            let host = vtable.raw_host();
            registry.install_link(host);
            // The meter's file handle text rides the same execution-world
            // chain the dispatch projection uses (dsh `fileRequestText` =
            // `fileHandleText(ref, fileReadPath(ref))`); the path mapping
            // is local-pure (remote world keeps the no-path arm), so no
            // nested `fs` require can park on fr-tools-builtin's lock.
            let link = channel::RequireLink::new(host);
            let remote = Arc::clone(&fs_backend_remote);
            service.set_file_read_path(Arc::new(
                move |reference: &fr_wire::content::FileAttachmentRef| {
                    if remote.load(Ordering::Acquire) {
                        return None;
                    }
                    let payload = serde_json::json!({ "ref": reference });
                    let bytes = serde_json::to_vec(&payload).ok()?;
                    let reply = link
                        .call(
                            fr_wire::services::attachments::SERVICE_NAME,
                            fr_wire::services::attachments::METHOD_FILE_HOST_PATH,
                            &bytes,
                        )
                        .ok()?;
                    let parsed: serde_json::Value = serde_json::from_slice(&reply).ok()?;
                    let host_path = parsed.get("path")?.as_str()?;
                    crate::world_path::process_path_from_host_path(false, host_path)
                },
            ));
        }
        Self {
            service,
            registry,
            directory: directory::Directory::default(),
            emit: host,
            fs_backend_remote,
        }
    }

    /// Publishes `llm/adapters-updated` through the copied emit vtable
    /// (the dsh `emitAdaptersUpdated`; the fr payload is `{}` — dsh
    /// declares no parameters). A quiet seam (the test bare state) drops
    /// the notification: the emit seam is advisory and the next poll
    /// compensates.
    fn emit_adapters_updated(&self) {
        let Some(vtable) = self.emit else {
            return;
        };
        let body = serde_json::to_vec(&serde_json::json!({})).unwrap_or_default();
        let event = EVENT_ADAPTERS_UPDATED.as_bytes();
        let host = vtable.raw_host();
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns (the emit seam contract; no worker holds a
        // reference to this call).
        let _status = unsafe {
            (host.emit)(
                host.host_handle,
                event.as_ptr(),
                event.len(),
                body.as_ptr(),
                body.len(),
            )
        };
    }

    /// The hosted service (tests register sources and drive the trio).
    #[must_use]
    pub const fn service(&self) -> &crate::generation::GenerationService {
        &self.service
    }

    /// The shared channel registry (the proxy wake surface the tests
    /// drive through the fake host's emit sink).
    #[must_use]
    #[cfg(test)]
    fn registry(&self) -> std::sync::Arc<channel::ChannelRegistry> {
        std::sync::Arc::clone(&self.registry)
    }

    /// Registers one provider route onto the shared registry: the
    /// provider key resolves to a channel source over the named face
    /// service (duplicate keys fail closed).
    ///
    /// # Errors
    ///
    /// A text failure for a malformed payload or a duplicate provider
    /// key.
    pub fn register_route(&self, provider: &str, service: &str) -> Result<(), String> {
        if provider.is_empty() || service.is_empty() {
            return Err(
                "register-route payload requires non-empty provider and service".to_owned(),
            );
        }
        let source = std::sync::Arc::new(channel::ChannelSource::new(
            service.to_owned(),
            std::sync::Arc::clone(&self.registry),
        ));
        self.service.register_provider_route(provider, source)?;
        self.directory.bind_route(provider, service)?;
        self.emit_adapters_updated();
        Ok(())
    }
}

/// Serves the active execution-world filesystem backend advertisement.
fn serve_fs_backend(state: &ShellState) -> Result<Vec<u8>, ShellFailure> {
    let backend = crate::world_path::backend_word(state.fs_backend_remote.load(Ordering::Acquire));
    serde_json::to_vec(&serde_json::json!({ "backend": backend }))
        .map_err(|error| ShellFailure::Text(format!("fs-backend reply encode failed: {error}")))
}

/// Publishes the active execution-world filesystem backend (called by
/// `fr-tools-builtin` setup; the resolver reads it on each measurement).
fn serve_set_fs_backend(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| ShellFailure::Text(format!("fs-backend payload must be JSON: {error}")))?;
    let backend = request
        .get("backend")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ShellFailure::Text("fs-backend payload requires a backend word".to_owned())
        })?;
    let remote = crate::world_path::backend_from_word(backend)
        .ok_or_else(|| ShellFailure::Text(format!("unknown fs-backend {backend:?}")))?;
    state.fs_backend_remote.store(remote, Ordering::Release);
    Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
}

/// Serves the directory listing (the `{providers: [...]}` reply).
fn serve_directory_list(state: &ShellState) -> Result<Vec<u8>, ShellFailure> {
    let rows = state.directory.list().map_err(ShellFailure::Text)?;
    let providers: Vec<Value> = rows
        .iter()
        .map(directory::DirectoryEntry::to_value)
        .collect();
    Ok(serde_json::to_vec(&serde_json::json!({ "providers": providers })).unwrap_or_default())
}

/// The `llmError` failure body one face refusal rides as (the
/// `STATUS_FAILED` shape the loop's client decodes).
fn llm_failure_body(message: &str, code: &str) -> ShellFailure {
    match serde_json::to_vec(&serde_json::json!({
        "llmError": { "message": message, "code": code },
    })) {
        Ok(body) => ShellFailure::Llm(body),
        Err(error) => ShellFailure::Text(error.to_string()),
    }
}

/// Serves one directory registration (the all-or-nothing commit; a refusal
/// keeps the previous slice serving and answers the dsh verbatim body).
fn serve_register_directory(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| ShellFailure::Text(format!("register-directory payload: {error}")))?;
    let Some(providers) = request.get("providers") else {
        return Err(ShellFailure::Text(
            "register-directory payload requires providers".to_owned(),
        ));
    };
    let Value::Array(candidates) = providers else {
        return Err(ShellFailure::Text(
            "register-directory payload requires providers".to_owned(),
        ));
    };
    let namespaces = match request.get("discoveryNamespaces") {
        None => None,
        Some(Value::Object(map)) => {
            let mut pairs = Vec::with_capacity(map.len());
            for (namespace, face) in map {
                let Some(face) = face.as_str() else {
                    return Err(ShellFailure::Text(
                        "discovery face must be a string".to_owned(),
                    ));
                };
                pairs.push((namespace.clone(), face.to_owned()));
            }
            Some(pairs)
        }
        Some(_) => {
            return Err(ShellFailure::Text(
                "discoveryNamespaces must be an object".to_owned(),
            ));
        }
    };
    if candidates.is_empty() && namespaces.is_none() {
        return Err(llm_failure_body(
            "a configurable-provider registration must declare at least one provider",
            "INVALID_DIRECTORY",
        ));
    }
    if !candidates.is_empty() {
        state
            .directory
            .register(candidates)
            .map_err(|(message, code)| llm_failure_body(&message, code))?;
    }
    if let Some(pairs) = namespaces {
        for (namespace, face) in pairs {
            state
                .directory
                .bind_discovery_namespace(&namespace, &face)
                .map_err(ShellFailure::Text)?;
        }
    }
    state.emit_adapters_updated();
    Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
}

/// Serves one draft interrogation: the guard chain, then the route back
/// to the owning provider face (the fr shape of the dsh in-process
/// discovery closure, PRD 19.2 条 53).
fn serve_discover_models(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| ShellFailure::Text(format!("discover-models payload: {error}")))?;
    let settings_ns = request
        .get("settingsNs")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ShellFailure::Text("discover-models payload requires settingsNs".to_owned())
        })?;
    let draft = request.get("request").cloned().unwrap_or(Value::Null);
    match directory::Directory::discover(settings_ns, &draft) {
        Ok(models) => {
            Ok(serde_json::to_vec(&serde_json::json!({ "models": models })).unwrap_or_default())
        }
        Err(failure) if failure.failure().code == "NO_DISCOVERY" => {
            // No explicit offer covers the namespace: the draft names the
            // provider route; the directory row's settingsNs binding says
            // which face serves the namespace. A route the directory does
            // not bind keeps the NO_DISCOVERY refusal.
            let provider = draft.get("provider").and_then(Value::as_str);
            let bound = provider
                .and_then(|provider| state.directory.face_for(provider, settings_ns))
                .or_else(|| state.directory.discovery_face_for(settings_ns));
            if let Some(face_service) = bound {
                let face_payload = serde_json::to_vec(&draft)
                    .map_err(|error| ShellFailure::Text(error.to_string()))?;
                return state
                    .registry
                    .call_face(
                        &face_service,
                        fr_wire::services::llm::METHOD_DISCOVER_MODELS,
                        &face_payload,
                    )
                    .map_err(|(_status, detail)| {
                        if serde_json::from_str::<Value>(&detail)
                            .is_ok_and(|value| value.get("llmError").is_some())
                        {
                            ShellFailure::Llm(detail.into_bytes())
                        } else {
                            ShellFailure::Text(detail)
                        }
                    });
            }
            let refused = failure.failure();
            Err(llm_failure_body(&refused.message, &refused.code))
        }
        Err(failure) => {
            let refused = failure.failure();
            Err(llm_failure_body(&refused.message, &refused.code))
        }
    }
}

/// One failed method call: `Llm` carries the taxonomy document the
/// shell replies as the `STATUS_FAILED` body verbatim; `Text` failures
/// wrap as `{"error": ...}` — the two reply shapes the loop's client
/// decodes.
#[derive(Debug)]
pub enum ShellFailure {
    /// The `{"llmError": ...}` document (already JSON bytes).
    Llm(Vec<u8>),
    /// A fabric protocol failure.
    Text(String),
}

/// Serves one method invocation against the shell state: a pure
/// (JSON-in, JSON-out) function so the shell surface stays testable.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_DESCRIBE => {
            let _ = payload;
            Ok(serde_json::to_vec(&serde_json::json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": ABI_VERSION,
            }))
            .unwrap_or_default())
        }
        METHOD_REGISTER_ROUTE => {
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| ShellFailure::Text(format!("register-route payload: {error}")))?;
            let provider = request
                .get("provider")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ShellFailure::Text("register-route payload requires provider".to_owned())
                })?;
            let service = request
                .get("service")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ShellFailure::Text("register-route payload requires service".to_owned())
                })?;
            state
                .register_route(provider, service)
                .map_err(ShellFailure::Text)?;
            Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default())
        }
        METHOD_LIST_CONFIGURABLE => serve_directory_list(state),
        METHOD_REGISTER_DIRECTORY => serve_register_directory(state, payload),
        METHOD_DISCOVER_MODELS => serve_discover_models(state, payload),
        METHOD_FS_BACKEND => serve_fs_backend(state),
        METHOD_SET_FS_BACKEND => serve_set_fs_backend(state, payload),
        METHOD_PREPARE_CALL
        | METHOD_BEGIN
        | METHOD_DRAIN
        | METHOD_ABORT
        | METHOD_RELEASE
        | METHOD_RESOLVE_MODEL_INFO
        | METHOD_IMAGE_REQUEST_PRICING
        | METHOD_FILE_REQUEST_TEXT
        | METHOD_LIST_PROVIDERS
        | METHOD_LIST_MODELS => {
            match crate::generation::serve(&state.service, method, payload) {
                Ok(reply) => Ok(reply),
                Err(crate::generation::ServiceError::Llm(failure)) => {
                    // The failure IS the reply body (STATUS_FAILED).
                    match serde_json::to_vec(&serde_json::json!({ "llmError": failure.failure() }))
                    {
                        Ok(body) => Err(ShellFailure::Llm(body)),
                        Err(error) => Err(ShellFailure::Text(error.to_string())),
                    }
                }
                Err(crate::generation::ServiceError::Text(text)) => Err(ShellFailure::Text(text)),
            }
        }
        _ => Err(ShellFailure::Text(format!(
            "unknown fr-llm method {method}"
        ))),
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
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// ABI v3 hands the outbound `HostExports` vtable here. The generation
// hub's workers publish `llm/chunk-ready` through a copy of it (the
// outbound.rs judgment: the copy stays valid until this activation's
// `teardown` returns, and the hub joins every worker before then).
unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let emit = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(crate::generation::EmitVtable::new(unsafe { *host }))
    };
    Box::into_raw(Box::new(ShellState::new(emit))).cast::<std::ffi::c_void>()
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
    // bytes; an empty payload arrives as null/0 and never dereferences the
    // pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`, which the host never overlaps with a call.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(ShellFailure::Llm(body)) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(&body, out, cap, out_len) };
            return STATUS_FAILED;
        }
        Err(ShellFailure::Text(message)) => {
            let body = serde_json::json!({ "error": message }).to_string();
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

unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    if handle.is_null() || event != EVENT_PROVIDER_READY {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`, which the host never overlaps with an event.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    // Fast-path invariant: parse the payload and raise the wake bit; no
    // `require`, no blocking (decision 46).
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    handle_provider_ready(state, payload);
    STATUS_OK
}

/// The provider pull-now wake handler: parse `{sessionId, service?,
/// generationId}` and raise the matching proxy's ready bit. The service
/// disambiguates provider instances that mint the same per-instance
/// generation ids; a payload without one takes the legacy any-match path.
/// Unknown ids drop on the floor (the notification is advisory; the
/// proxy's unconditional first drain covers everything buffered before
/// registration).
fn handle_provider_ready(state: &ShellState, payload: &[u8]) {
    let Ok(document) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    let Some(generation_id) = document.get("generationId").and_then(Value::as_str) else {
        return;
    };
    match document.get("service").and_then(Value::as_str) {
        Some(service) => state.registry.mark_ready(service, generation_id),
        None => state.registry.mark_ready_any(generation_id),
    }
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
    // Teardown order for the channel proxies: cancel the hub's signals
    // first (the abort relays fire, the proxies converge and exit),
    // join the proxies, then shut the hub down (its workers all see a
    // finished stream by now). The vtable lifetime ends after the last
    // join (the dylib thread discipline).
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.service.cancel_all();
    state.registry.join_workers();
    state.service.shutdown();
}

#[cfg(test)]
mod tests {
    use super::{
        METHOD_BEGIN, METHOD_DESCRIBE, METHOD_DRAIN, METHOD_FILE_REQUEST_TEXT,
        METHOD_IMAGE_REQUEST_PRICING, METHOD_LIST_CONFIGURABLE, METHOD_REGISTER_DIRECTORY,
        METHOD_REGISTER_ROUTE, PLUGIN_NAME, SERVICE_NAME, ShellFailure, ShellState, dispatch,
    };
    use dougong_abi::{
        HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, STATUS_UNDECLARED, write_out,
    };
    use fr_wire::StreamChunk;
    use futures_core::Stream;
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    fn quiet_state() -> ShellState {
        ShellState::new(None)
    }

    #[test]
    fn describe_reports_the_shell_metadata() {
        let state = quiet_state();
        let reply = dispatch(&state, METHOD_DESCRIBE, b"{}").expect("describe");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["name"], PLUGIN_NAME);
        assert_eq!(reply["service"], SERVICE_NAME);
        assert_eq!(reply["abiVersion"], dougong_abi::ABI_VERSION);
    }

    #[test]
    fn unknown_methods_fail_with_text() {
        let state = quiet_state();
        let failure = dispatch(&state, 99, b"{}").expect_err("unknown method");
        assert!(
            matches!(failure, super::ShellFailure::Text(ref text) if text.contains("unknown fr-llm method 99"))
        );
    }

    /// The W3-b directory face: one registered slice lists verbatim and a
    /// refused candidate keeps the previous entries (all-or-nothing) with
    /// the dsh refusal body.
    #[test]
    fn the_directory_face_lists_and_refuses_verbatim() {
        let state = quiet_state();
        // Empty listing before any declaration.
        let reply = dispatch(&state, METHOD_LIST_CONFIGURABLE, b"{}").expect("list");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["providers"], serde_json::json!([]));
        // One valid registration.
        let slice = br#"{"providers":[{"provider":"deepseek","displayName":"DeepSeek","settingsNs":"llm-primary","settingsPath":[]}]}"#;
        let reply = dispatch(&state, METHOD_REGISTER_DIRECTORY, slice).expect("register");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&reply).expect("json"),
            serde_json::json!({})
        );
        let reply = dispatch(&state, METHOD_LIST_CONFIGURABLE, b"{}").expect("list");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["providers"][0]["provider"], "deepseek");
        assert_eq!(parsed["providers"][0]["displayName"], "DeepSeek");
        assert_eq!(parsed["providers"][0]["settingsNs"], "llm-primary");
        // An invalid candidate refuses with the dsh body and keeps the
        // previous slice serving.
        let bad = br#"{"providers":[{"provider":"x","displayName":"","settingsNs":"ns","settingsPath":[]}]}"#;
        let failure = dispatch(&state, METHOD_REGISTER_DIRECTORY, bad).expect_err("invalid");
        let ShellFailure::Llm(body) = failure else {
            panic!("expected the llm error document");
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(
            parsed["llmError"]["message"],
            "configurable providers need a non-empty provider, displayName, and settingsNs"
        );
        assert_eq!(parsed["llmError"]["code"], "INVALID_DIRECTORY");
        let reply = dispatch(&state, METHOD_LIST_CONFIGURABLE, b"{}").expect("list");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["providers"].as_array().expect("array").len(), 1);
        // An empty slice is a declarant defect (the dsh INVALID_DIRECTORY
        // arm).
        let failure = dispatch(&state, METHOD_REGISTER_DIRECTORY, br#"{"providers":[]}"#)
            .expect_err("empty slice");
        let ShellFailure::Llm(body) = failure else {
            panic!("expected the llm error document");
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(
            parsed["llmError"]["message"],
            "a configurable-provider registration must declare at least one provider"
        );
        assert_eq!(parsed["llmError"]["code"], "INVALID_DIRECTORY");
    }

    /// The discovery face guard chain: an empty draft refuses before the
    /// namespace lookup (the dsh `INVALID_DISCOVERY` arm), and an
    /// unbound namespace carries the `NO_DISCOVERY` text.
    #[test]
    fn the_discovery_face_routes_and_refuses_verbatim() {
        let state = quiet_state();
        let payload = br#"{"settingsNs":"llm-primary","request":{"provider":"deepseek-official"}}"#;
        let failure = dispatch(&state, super::METHOD_DISCOVER_MODELS, payload).expect_err("none");
        let ShellFailure::Llm(body) = failure else {
            panic!("expected the llm error document");
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(
            parsed["llmError"]["message"],
            "no model discovery is registered for \"llm-primary\""
        );
        assert_eq!(parsed["llmError"]["code"], "NO_DISCOVERY");
        // The empty-draft guard precedes the namespace lookup.
        let failure = dispatch(
            &state,
            super::METHOD_DISCOVER_MODELS,
            br#"{"settingsNs":"llm-primary","request":{}}"#,
        )
        .expect_err("no target");
        let ShellFailure::Llm(body) = failure else {
            panic!("expected the llm error document");
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(
            parsed["llmError"]["message"],
            "model discovery needs a provider route or a baseURL"
        );
        assert_eq!(parsed["llmError"]["code"], "INVALID_DISCOVERY");
    }

    #[test]
    fn a_settings_namespace_binds_discovery_before_any_route_exists() {
        let directory = super::directory::Directory::default();
        directory
            .bind_discovery_namespace("llm-anthropic", "llm-anthropic")
            .expect("bind");
        assert_eq!(
            directory.discovery_face_for("llm-anthropic"),
            Some("llm-anthropic".to_owned())
        );
        assert_eq!(directory.discovery_face_for("missing"), None);
        assert_eq!(directory.list().expect("list").len(), 0);
    }

    /// A draft naming a provider the directory binds routes back to the
    /// face service (the fr discovery shape; the bare state has no host
    /// link, so the routing fact itself is what this test pins).
    #[test]
    fn a_bound_provider_routes_discovery_to_its_face() {
        let state = quiet_state();
        state
            .directory
            .register(&[serde_json::json!({
                "provider": "deepseek-official",
                "displayName": "DeepSeek",
                "settingsNs": "llm-primary",
                "settingsPath": [],
            })])
            .expect("directory");
        state
            .directory
            .bind_route("deepseek-official", "llm-deepseek")
            .expect("bind");
        // The namespace mismatch keeps the NO_DISCOVERY arm (a draft for
        // another namespace is not this face's offer).
        assert_eq!(state.directory.face_for("deepseek-official", "other"), None);
        assert_eq!(
            state.directory.face_for("deepseek-official", "llm-primary"),
            Some("llm-deepseek".to_owned())
        );
        // An unbound provider keeps the NO_DISCOVERY refusal.
        let payload = br#"{"settingsNs":"llm-primary","request":{"provider":"deepseek-official","baseURL":"http://127.0.0.1:1"}}"#;
        let state_unbound = quiet_state();
        state_unbound
            .directory
            .register(&[serde_json::json!({
                "provider": "deepseek-official",
                "displayName": "DeepSeek",
                "settingsNs": "llm-primary",
                "settingsPath": [],
            })])
            .expect("directory");
        let failure =
            dispatch(&state_unbound, super::METHOD_DISCOVER_MODELS, payload).expect_err("none");
        let ShellFailure::Llm(body) = failure else {
            panic!("expected the llm error document");
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(parsed["llmError"]["code"], "NO_DISCOVERY");
    }

    /// The trio reaches the hub through the shell dispatch and the
    /// llm-shaped failure carries the taxonomy document (the shape the
    /// loop's client decodes).
    #[test]
    fn begin_without_a_route_replies_the_llm_error_document() {
        let state = quiet_state();
        let begin = br#"{"request":{"provider":"missing","model":"m","messages":[]}}"#;
        let body = match dispatch(&state, METHOD_BEGIN, begin).expect_err("llm failure") {
            super::ShellFailure::Llm(body) => body,
            super::ShellFailure::Text(_) => panic!("expected the llm error document"),
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(parsed["llmError"]["code"], "NO_ADAPTER");
        assert_eq!(
            parsed["llmError"]["message"],
            "no adapter registered for provider \"missing\""
        );
    }

    #[test]
    fn descriptor_declares_the_llm_service() {
        // Parses the shipped `DESCRIPTOR` constant itself, so any drift (for
        // example a stale embedded version) fails this test.
        let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed["provide"][0], "llm");
        // No static inject: the resolver's attachments/fs capability is
        // the fr-tools-builtin D31 grant — a declared inject would close
        // the declaration cycle fr-llm -> fs -> fr-tools-builtin -> llm
        // (the boot Pending that cycle shape produces).
        assert_eq!(parsed["inject"], serde_json::json!([]));
        assert_eq!(
            parsed["listen"],
            serde_json::json!({"llm/provider-chunk-ready": 1})
        );
    }

    #[test]
    fn method_constants_match_the_fr_wire_table() {
        use fr_wire::services::llm as wire;
        assert_eq!(super::METHOD_DESCRIBE, wire::METHOD_DESCRIBE);
        assert_eq!(super::METHOD_PREPARE_CALL, wire::METHOD_PREPARE_CALL);
        assert_eq!(super::METHOD_BEGIN, wire::METHOD_BEGIN);
        assert_eq!(super::METHOD_DRAIN, wire::METHOD_DRAIN);
        assert_eq!(super::METHOD_ABORT, wire::METHOD_ABORT);
        assert_eq!(
            super::METHOD_RESOLVE_MODEL_INFO,
            wire::METHOD_RESOLVE_MODEL_INFO
        );
        assert_eq!(
            super::METHOD_IMAGE_REQUEST_PRICING,
            wire::METHOD_IMAGE_REQUEST_PRICING
        );
        assert_eq!(
            super::METHOD_FILE_REQUEST_TEXT,
            wire::METHOD_FILE_REQUEST_TEXT
        );
        assert_eq!(super::METHOD_REGISTER_ROUTE, wire::METHOD_REGISTER_ROUTE);
        assert_eq!(super::METHOD_FS_BACKEND, wire::METHOD_FS_BACKEND);
        assert_eq!(super::METHOD_SET_FS_BACKEND, wire::METHOD_SET_FS_BACKEND);
    }

    /// The meter's file-text face routes through the shell; without a
    /// host (the quiet state) both resolution faces fail and the answer
    /// keeps the no-path arm (the dsh `fileReadPath` undefined arm).
    #[test]
    fn file_request_text_answers_the_no_path_handle() {
        use fr_wire::content::FileAttachmentRef;
        let state = quiet_state();
        let reference = FileAttachmentRef {
            attachment_id: fr_wire::ids::AttachmentId::new("6f0a3f6c8f6c4b9fb5d1d0a3f6c8f6c4"),
            name: "report.txt".to_owned(),
            bytes: 128,
        };
        let payload = serde_json::json!({ "ref": reference }).to_string();
        let reply =
            dispatch(&state, METHOD_FILE_REQUEST_TEXT, payload.as_bytes()).expect("file text");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            reply["text"],
            crate::projection::file_handle_text(&reference, None)
        );
        assert!(
            reply["text"]
                .as_str()
                .is_some_and(|text| text.contains("cannot access a readable path")),
            "the no-path arm names the limitation: {:?}",
            reply["text"]
        );
        assert_eq!(reply["resolved"], false, "the no-path arm is flagged");
    }

    /// The meter's file-text face rides the same execution-world chain
    /// the dispatch projection uses: both faces resolve and the answer
    /// names the execution-world path (the dsh `fileRequestText` with a
    /// resolvable `fileReadPath`).
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the resolver test drives the local and remote backend arms over one fake host"
    )]
    fn file_request_text_answers_the_resolved_path_handle() {
        use fr_wire::content::FileAttachmentRef;
        use std::collections::HashMap as StdHashMap;
        use std::sync::Mutex as StdMutex;

        struct AccessHost {
            replies: StdMutex<StdHashMap<String, Vec<u8>>>,
        }

        impl AccessHost {
            fn handle(&self) -> *mut std::os::raw::c_void {
                std::ptr::from_ref(self)
                    .cast::<std::ffi::c_void>()
                    .cast_mut()
            }
        }

        unsafe extern "C" fn routed_require(
            host: *mut std::os::raw::c_void,
            service: *const u8,
            service_len: usize,
            _method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the handle is the leaked `AccessHost` this test set.
            let host = unsafe { &*host.cast::<AccessHost>() };
            // SAFETY: the name buffer is valid for `service_len` per the
            // vtable contract.
            let service = unsafe {
                String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                    .into_owned()
            };
            let reply = host
                .replies
                .lock()
                .expect("lock")
                .get(&service)
                .cloned()
                .unwrap_or_default();
            // SAFETY: caller-owned out-buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }

        let mut replies: StdHashMap<String, Vec<u8>> = StdHashMap::new();
        replies.insert(
            fr_wire::services::attachments::SERVICE_NAME.to_owned(),
            serde_json::json!({ "path": "/host/files/no/notes.txt" })
                .to_string()
                .into_bytes(),
        );
        let host_state = Box::leak(Box::new(AccessHost {
            replies: StdMutex::new(replies),
        }));
        let host = HostExports {
            host_handle: host_state.handle(),
            require: routed_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::new(Some(crate::generation::EmitVtable::new(host)));
        let reference = FileAttachmentRef {
            attachment_id: fr_wire::ids::AttachmentId::new("6f0a3f6c8f6c4b9fb5d1d0a3f6c8f6c4"),
            name: "report.txt".to_owned(),
            bytes: 128,
        };
        let payload = serde_json::json!({ "ref": reference }).to_string();
        let reply =
            dispatch(&state, METHOD_FILE_REQUEST_TEXT, payload.as_bytes()).expect("file text");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            reply["text"],
            crate::projection::file_handle_text(&reference, Some("/host/files/no/notes.txt"))
        );
        assert!(
            reply["text"]
                .as_str()
                .is_some_and(|text| text.contains(r#"saved at "/host/files/no/notes.txt""#)),
            "the resolved arm names the local execution-world path: {:?}",
            reply["text"]
        );
        assert_eq!(reply["resolved"], true, "the resolved arm is flagged");
        let backend = dispatch(&state, super::METHOD_FS_BACKEND, b"{}").expect("backend");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&backend).expect("json")["backend"],
            "local"
        );

        // A remote execution world never maps host paths (dsh fs-ssh
        // `processPathFromHostPath()` unavailable): the answer keeps the
        // no-path arm without a nested fs require.
        dispatch(
            &state,
            super::METHOD_SET_FS_BACKEND,
            br#"{"backend":"ssh"}"#,
        )
        .expect("set remote backend");
        let reply =
            dispatch(&state, METHOD_FILE_REQUEST_TEXT, payload.as_bytes()).expect("file text");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            reply["text"],
            crate::projection::file_handle_text(&reference, None)
        );
        assert_eq!(
            reply["resolved"], false,
            "the remote no-path arm is flagged"
        );
    }

    /// The shared backend read fails closed: a refused or malformed
    /// advertisement is the remote no-path world, never local mapping.
    #[test]
    fn fs_backend_read_fails_closed_to_the_remote_world() {
        let local = crate::world_path::fetch_remote_world_fail_closed(|_, _, _| {
            Ok(br#"{"backend":"local"}"#.to_vec())
        });
        assert_eq!(local, (false, None));
        let remote = crate::world_path::fetch_remote_world_fail_closed(|_, _, _| {
            Ok(br#"{"backend":"ssh"}"#.to_vec())
        });
        assert_eq!(remote, (true, None));
        let refused = crate::world_path::fetch_remote_world_fail_closed(|_, _, _| {
            Err("llm fs-backend advertisement refused".to_owned())
        });
        assert!(
            refused.0,
            "a refused advertisement must keep the remote no-path arm"
        );
        assert_eq!(
            refused.1.as_deref(),
            Some("llm fs-backend advertisement refused")
        );
        let malformed = crate::world_path::fetch_remote_world_fail_closed(|_, _, _| {
            Ok(br#"{"backend":"bogus"}"#.to_vec())
        });
        assert!(malformed.0, "an unknown backend word must fail closed");
        assert!(malformed.1.is_some());
    }

    // --- the runtime-registry full-loop doubles (18b Q7A) ---

    /// The fake host side of the full-loop test: requires route to a local
    /// face service, emits loop back into the shell's wake registry (the
    /// kernel bus the real composition provides).
    struct LoopHost {
        face: std::sync::OnceLock<std::sync::Arc<crate::generation::GenerationService>>,
        registry: std::sync::OnceLock<std::sync::Arc<super::channel::ChannelRegistry>>,
    }

    impl LoopHost {
        fn new() -> Self {
            Self {
                face: std::sync::OnceLock::new(),
                registry: std::sync::OnceLock::new(),
            }
        }

        fn handle(&self) -> *mut std::os::raw::c_void {
            std::ptr::from_ref(self)
                .cast::<std::ffi::c_void>()
                .cast_mut()
        }
    }

    /// The one leaked loop host every test and every vtable copy shares
    /// (a per-call leak would split the face from the vtable).
    fn loop_host() -> &'static LoopHost {
        static HOST: std::sync::OnceLock<&'static LoopHost> = std::sync::OnceLock::new();
        HOST.get_or_init(|| Box::leak(Box::new(LoopHost::new())))
    }

    /// Builds the vtable over the leaked loop host.
    fn loop_exports() -> HostExports {
        let host = loop_host();
        HostExports {
            host_handle: host.handle(),
            require: loop_require,
            grant: failed_grant,
            emit: loop_emit,
            dispatch: failed_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    /// The require double: one face service named `llm-deepseek` served by
    /// the shared `serve` dispatch.
    ///
    /// # Safety
    ///
    /// The fake vtable's own contract — the handle is the leaked
    /// `LoopHost`, buffers are valid for their lengths, and the out buffer
    /// is caller-owned per the export-table contract.
    unsafe extern "C" fn loop_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle is the leaked `LoopHost` the test set.
        let host = unsafe { &*host.cast::<LoopHost>() };
        // SAFETY: the name buffer is valid for `service_len` per the
        // vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                .into_owned()
        };
        let payload: &[u8] = if in_len == 0 {
            &[]
        } else {
            // SAFETY: `in_len` is nonzero, the pointer valid for it.
            unsafe { fr_host_link::read_host_slice(in_data, in_len) }
        };
        // Only the face service routes; every other name is undeclared
        // (the boundary the registration contract establishes).
        if service != "llm-deepseek" {
            return STATUS_UNDECLARED;
        }
        let Some(face) = host.face.get() else {
            return STATUS_FAILED;
        };
        let body = match crate::generation::serve(face, method, payload) {
            Ok(reply) => reply,
            Err(crate::generation::ServiceError::Llm(failure)) => serde_json::json!({
                "llmError": failure.failure()
            })
            .to_string()
            .into_bytes(),
            Err(crate::generation::ServiceError::Text(text)) => {
                serde_json::json!({ "error": text })
                    .to_string()
                    .into_bytes()
            }
        };
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { write_out(&body, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        }
    }

    /// The emit double: the face's chunk-ready payload raises the wake bit
    /// directly (the kernel bus the real composition provides in between).
    ///
    /// # Safety
    ///
    /// Same fake-vtable contract as `loop_require`.
    unsafe extern "C" fn loop_emit(
        host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the handle is the leaked `LoopHost` the test set.
        let host = unsafe { &*host.cast::<LoopHost>() };
        let Some(registry) = host.registry.get() else {
            return STATUS_FAILED;
        };
        let payload: &[u8] = if payload_len == 0 {
            &[]
        } else {
            // SAFETY: `payload_len` is nonzero, the pointer valid for it.
            unsafe { fr_host_link::read_host_slice(payload, payload_len) }
        };
        let Ok(document) = serde_json::from_slice::<serde_json::Value>(payload) else {
            return STATUS_FAILED;
        };
        let Some(generation_id) = document
            .get("generationId")
            .and_then(serde_json::Value::as_str)
        else {
            return STATUS_FAILED;
        };
        registry.mark_ready_any(generation_id);
        STATUS_OK
    }

    unsafe extern "C" fn failed_grant(
        _host: *mut std::os::raw::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        STATUS_FAILED
    }

    unsafe extern "C" fn failed_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        STATUS_FAILED
    }

    /// The scripted face source: one text chunk then the stop finish (the
    /// generation-hub test judgment's stream face).
    struct FaceScriptSource;

    impl crate::generation::GenerationSource for FaceScriptSource {
        fn prepare(
            &self,
            config: &crate::adapter::LlmCallConfig,
        ) -> Result<
            (
                crate::generation::PreparedRecord,
                crate::adapter::LlmCallConfig,
            ),
            crate::error::LlmError,
        > {
            let model = crate::adapter::ResolvedModelInfo {
                provider: config.provider.clone(),
                id: config.model.clone(),
                ..crate::adapter::ResolvedModelInfo::default()
            };
            Ok((
                crate::generation::PreparedRecord {
                    model,
                    adapter_defaults: None,
                    retry_policy: None,
                },
                config.clone(),
            ))
        }

        fn stream(
            &self,
            _options: crate::adapter::GenerateOptions,
        ) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
            let chunks = vec![
                StreamChunk::Known(fr_wire::stream::KnownStreamChunk::TextDelta {
                    index: 0,
                    text: "hello".to_owned(),
                }),
                StreamChunk::Known(fr_wire::stream::KnownStreamChunk::Finish {
                    reason: fr_wire::call_config::FinishReason::Known(
                        fr_wire::call_config::FinishReasonKind::Stop,
                    ),
                    replay_state: None,
                    request_id: None,
                    trace_id: None,
                }),
            ];
            Box::pin(StraightStream {
                chunks: VecDeque::from(chunks),
            })
        }
    }

    /// A stream that yields its chunks immediately.
    struct StraightStream {
        chunks: VecDeque<StreamChunk>,
    }

    impl Stream for StraightStream {
        type Item = StreamChunk;

        fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<StreamChunk>> {
            Poll::Ready(self.chunks.pop_front())
        }
    }

    /// The full loop (the spec scenario `registered_route_streams_
    /// through_the_channel_proxy`): registration, begin through the
    /// registered route, and the scripted chunks crossing the channel
    /// proxy in order with the terminal settlement.
    #[test]
    fn registered_route_streams_through_the_channel_proxy() {
        let exports = loop_exports();
        let face = std::sync::Arc::new(crate::generation::GenerationService::new(
            crate::generation::EmitVtable::new(exports).notify_seam(),
        ));
        face.register_source("deepseek-official", std::sync::Arc::new(FaceScriptSource));
        loop_host()
            .face
            .set(std::sync::Arc::clone(&face))
            .expect("the face installs once");

        let state: &'static ShellState = Box::leak(Box::new(ShellState::new(Some(
            crate::generation::EmitVtable::new(exports),
        ))));
        loop_host()
            .registry
            .set(state.registry())
            .expect("the registry installs once");

        // The route registers once and duplicate keys fail closed.
        dispatch(
            state,
            METHOD_REGISTER_ROUTE,
            br#"{"provider":"deepseek-official","service":"llm-deepseek"}"#,
        )
        .expect("register the route");
        let duplicate = dispatch(
            state,
            METHOD_REGISTER_ROUTE,
            br#"{"provider":"deepseek-official","service":"llm-deepseek"}"#,
        )
        .expect_err("duplicate route");
        assert!(
            matches!(duplicate, super::ShellFailure::Text(ref text) if text.contains("already has a registered source"))
        );

        // A route whose provider face declares no image pricing keeps the
        // dsh `undefined` arm across the channel proxy: the reply is null,
        // not an empty price list (which the meter would reject as a
        // misaligned answer and fail every pressure compaction).
        let image = serde_json::json!({
            "type": "image",
            "attachment": {
                "attachmentId": "a1",
                "mediaType": "image/png",
                "bytes": 10,
                "width": 4,
                "height": 4,
            },
        });
        let pricing = serde_json::json!({
            "provider": "deepseek-official",
            "model": "m",
            "images": [image],
        })
        .to_string();
        let reply = dispatch(state, METHOD_IMAGE_REQUEST_PRICING, pricing.as_bytes())
            .expect("image pricing through the channel");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("pricing json");
        assert_eq!(
            reply["prices"],
            serde_json::Value::Null,
            "a route without declared pricing answers null so the meter keeps its heuristic"
        );

        // Begin through the registered route.
        let reply = dispatch(
            state,
            METHOD_BEGIN,
            br#"{"request":{"provider":"deepseek-official","model":"m","messages":[]}}"#,
        )
        .expect("begin through the channel");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("begin json");
        let generation_id = reply["generationId"].as_str().expect("generation id");

        // Drain until the terminal lands (bounded; the proxy converges on
        // the face notifications the fake emit relays).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut chunks: Vec<serde_json::Value> = Vec::new();
        let mut done = false;
        while !done {
            assert!(
                std::time::Instant::now() < deadline,
                "the channel proxy did not settle within the test budget"
            );
            let request = serde_json::json!({ "generationId": generation_id }).to_string();
            let reply = dispatch(state, METHOD_DRAIN, request.as_bytes()).expect("drain");
            let reply: serde_json::Value = serde_json::from_slice(&reply).expect("drain json");
            chunks.extend(reply["chunks"].as_array().cloned().unwrap_or_default());
            done = reply["done"].as_bool().unwrap_or(false);
            if !done {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }

        let texts: Vec<&str> = chunks
            .iter()
            .filter_map(|chunk| chunk.get("text").and_then(serde_json::Value::as_str))
            .collect();
        assert_eq!(texts, vec!["hello"], "chunks crossed in order: {chunks:?}");
        assert!(
            chunks.iter().any(
                |chunk| chunk.get("type").and_then(serde_json::Value::as_str) == Some("finish")
            ),
            "the terminal settlement crossed the channel"
        );

        // The proxy workers all exited after forwarding the terminal.
        state.registry().join_workers();
    }

    /// An unknown provider key still fails closed with the taxonomy
    /// document (the registration arm does not open a side door).
    #[test]
    fn unregistered_provider_still_fails_closed() {
        let exports = loop_exports();
        let state: &'static ShellState = Box::leak(Box::new(ShellState::new(Some(
            crate::generation::EmitVtable::new(exports),
        ))));
        // The registry is not needed here: no route means the begin fails
        // before any channel traffic.
        let begin = br#"{"request":{"provider":"missing","model":"m","messages":[]}}"#;
        let body = match dispatch(state, METHOD_BEGIN, begin).expect_err("no route") {
            super::ShellFailure::Llm(body) => body,
            super::ShellFailure::Text(_) => panic!("expected the llm error document"),
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(parsed["llmError"]["code"], "NO_ADAPTER");
    }
}

// Rust guideline compliant 2026-10-25
