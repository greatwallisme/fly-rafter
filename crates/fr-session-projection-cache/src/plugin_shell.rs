//! The C-ABI dylib plugin shell (PRD 4.5): `fr-session-projection-cache`
//! over the dougong dynamic channel.
//!
//! The plugin provides `session-projection-cache`, injects the storage,
//! projection and persistence faces it reads through, and listens to the
//! session created/event/disposed edges the host pump re-emits. A single
//! worker thread owns the write-behind state: mandatory edges flush
//! immediately, other committed events arm the count/interval throttles.

use std::io::Write as _;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_wire::services::{session_persistence, session_projections, storage_domain};
use serde_json::{Value, json};

use crate::config::CacheConfig;
use crate::core::{
    COMPATIBLE_VERSIONS, Cache, DOMAIN, DOMAIN_VERSION, ProjectionsSeam, SessionSeam, SessionView,
    StorageSeam, TABLE,
};
use crate::worker::{Msg, Worker, classify_event_fields};

/// The provided service name.
pub const SERVICE_NAME: &str = "session-projection-cache";
/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-session-projection-cache";

/// The zero-I/O listing read (`{header, keys?}` → `{snapshot}`).
pub const METHOD_CACHED_SNAPSHOT: u32 = 0;
/// The predecessor title hint (`{header}` → `{snapshot}`).
pub const METHOD_CACHED_PREDECESSOR_TITLE: u32 = 1;
/// Hydration (`{id, header, inheritedEventCount, events}` → snapshot).
pub const METHOD_HYDRATE_PREPARED: u32 = 2;
/// The immediate durable checkpoint (`{id}` → `{ok}`).
pub const METHOD_WRITE: u32 = 3;
/// The cold-read seeding path (`{header, inheritedEventCount, events}`).
pub const METHOD_COLD_SNAPSHOT: u32 = 4;
/// The push-registrant seed rows (`{id, header, inheritedEventCount}`).
pub const METHOD_SEED: u32 = 5;
/// The shutdown flush (`{}` → `{written, failed}`): checkpoint every
/// session the activation has observed, before the plugin tree retires.
pub const METHOD_FLUSH_ALL: u32 = 6;

const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-session-projection-cache\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-projection-cache\"],\"inject\":[\"storage-domain\",",
    "\"session-projections\",\"session-persistence\"],",
    "\"listen\":{\"session/created\":1,\"session/event-count\":2,\"session/disposed\":3}}"
);

/// One copied host vtable with the outbound arms this shell uses.
#[derive(Debug, Clone, Copy)]
struct HostLink {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require/emit/grant from any
// plugin thread, concurrently; the copy stays valid until this
// activation's `teardown` returns.
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut capacity = 4096usize;
        loop {
            let mut buffer = vec![0u8; capacity];
            let mut len = 0usize;
            // SAFETY: the copied vtable is live until teardown; the
            // buffer and length slots are valid for the call.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buffer.as_mut_ptr(),
                    capacity,
                    &raw mut len,
                )
            };
            match status {
                STATUS_OK => {
                    if len > capacity {
                        return Err(format!("{service} reply length {len} exceeds its buffer"));
                    }
                    buffer.truncate(len);
                    return Ok(buffer);
                }
                STATUS_CAPACITY if capacity < fr_wire::outbound::MAX_REPLY_CAPACITY => {
                    capacity = (capacity * 2).min(fr_wire::outbound::MAX_REPLY_CAPACITY);
                }
                STATUS_CAPACITY => {
                    return Err(format!("{service} reply exceeds the 16 MiB ceiling"));
                }
                STATUS_FAILED => {
                    let message =
                        String::from_utf8_lossy(&buffer[..len.min(capacity)]).into_owned();
                    return Err(if message.is_empty() {
                        format!("{service} require failed")
                    } else {
                        message
                    });
                }
                other => return Err(format!("{service} require returned status {other}")),
            }
        }
    }
}

/// The storage-domain record face.
struct StorageWire {
    link: HostLink,
    domain: String,
}

impl StorageSeam for StorageWire {
    fn get(&self, key: &str) -> Result<Option<Value>, String> {
        let payload = serde_json::to_vec(&json!({
            "domain": self.domain,
            "table": TABLE,
            "key": key,
        }))
        .map_err(|error| format!("storage get encode failed: {error}"))?;
        let reply = self.link.require(
            storage_domain::SERVICE_NAME,
            storage_domain::METHOD_GET_RECORD,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("storage get decode failed: {error}"))?;
        Ok(parsed
            .get("value")
            .filter(|value| !value.is_null())
            .cloned())
    }

    fn put(&self, key: &str, value: Value) -> Result<(), String> {
        let payload = serde_json::to_vec(&json!({
            "domain": self.domain,
            "table": TABLE,
            "key": key,
            "value": value,
        }))
        .map_err(|error| format!("storage put encode failed: {error}"))?;
        self.link
            .require(
                storage_domain::SERVICE_NAME,
                storage_domain::METHOD_PUT_RECORD,
                &payload,
            )
            .map(|_| ())
    }
}

/// The projection registry face.
struct ProjectionsWire {
    link: HostLink,
}

impl ProjectionsSeam for ProjectionsWire {
    fn checkpoint(&self, id: &str) -> Result<Value, String> {
        let payload = serde_json::to_vec(&json!({ "id": id }))
            .map_err(|error| format!("checkpoint encode failed: {error}"))?;
        let reply = self.link.require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("checkpoint decode failed: {error}"))?;
        Ok(parsed.get("rows").cloned().unwrap_or_else(|| json!({})))
    }

    fn hydrate(
        &self,
        id: &str,
        rows: Value,
        header: Value,
        inherited_event_count: u64,
        events: Vec<Value>,
    ) -> Result<Value, String> {
        let payload = serde_json::to_vec(&json!({
            "id": id,
            "rows": rows,
            "header": header,
            "inheritedEventCount": inherited_event_count,
            "events": events,
        }))
        .map_err(|error| format!("hydrate encode failed: {error}"))?;
        let reply = self.link.require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_HYDRATE,
            &payload,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("hydrate decode failed: {error}"))
    }

    fn view(&self, rows: Value, keys: Option<Vec<String>>) -> Result<Value, String> {
        let payload = serde_json::to_vec(&json!({ "rows": rows, "keys": keys }))
            .map_err(|error| format!("view encode failed: {error}"))?;
        let reply = self.link.require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            &payload,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("view decode failed: {error}"))
    }
}

/// The session header face (live read first, stored cold read fallback).
struct SessionWire {
    link: HostLink,
}

impl SessionSeam for SessionWire {
    fn view(&self, id: &str) -> Result<Option<SessionView>, String> {
        let payload = serde_json::to_vec(&json!({
            "id": id,
            "includeEvents": false,
            "includeSurface": false,
        }))
        .map_err(|error| format!("session read encode failed: {error}"))?;
        if let Ok(reply) = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &payload,
        ) {
            let parsed: Value = serde_json::from_slice(&reply)
                .map_err(|error| format!("session read decode failed: {error}"))?;
            let header = parsed.get("header").cloned().unwrap_or(Value::Null);
            let inherited = parsed
                .get("inheritedEventCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            return Ok(Some(SessionView {
                header,
                inherited_event_count: inherited,
            }));
        }
        let payload = serde_json::to_vec(&json!({
            "id": id,
            "includeEvents": false,
        }))
        .map_err(|error| format!("session cold read encode failed: {error}"))?;
        let reply = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("cold read decode failed: {error}"))?;
        let Some(log) = parsed.get("log") else {
            return Ok(None);
        };
        Ok(Some(SessionView {
            header: log.get("header").cloned().unwrap_or(Value::Null),
            inherited_event_count: log
                .get("inheritedEventCount")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        }))
    }

    /// Whether the session is still live (the dsh pre-flush guard). The
    /// persistence `METHOD_SESSION_READ` answers for a live session; it
    /// errors once the store entry is detached, which is exactly the
    /// disposal edge.
    ///
    /// Only that exact refusal reads as "not live". Every other failure
    /// (a transient busy, an unreachable service, a decode refusal) is a
    /// genuine error: reading it as "disposed" skipped the durability
    /// flush below and still wrote a checkpoint row, which lets the cache
    /// cite a seq the log never stored (precisely the phantom-value shape
    /// the flush exists to prevent).
    fn is_live(&self, id: &str) -> Result<bool, String> {
        let payload = serde_json::to_vec(&json!({
            "id": id,
            "includeEvents": false,
            "includeSurface": false,
        }))
        .map_err(|error| format!("session liveness encode failed: {error}"))?;
        // The pure rule lives in `core::classify_liveness` so the pin does
        // not depend on this feature-gated module.
        crate::core::classify_liveness(
            self.link
                .require(
                    session_persistence::SERVICE_NAME,
                    session_persistence::METHOD_SESSION_READ,
                    &payload,
                )
                .map(|_reply| ()),
        )
    }

    /// Flush the session's durable log before the cache checkpoints it:
    /// the cache must never cite a seq the log does not yet hold
    /// (session.md item 14, dsh `sessions.flush` before `put`).
    fn flush(&self, id: &str) -> Result<(), String> {
        let payload = serde_json::to_vec(&json!({ "id": id }))
            .map_err(|error| format!("session flush encode failed: {error}"))?;
        self.link
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_FLUSH,
                &payload,
            )
            .map(|_reply| ())
    }
}

/// The plugin state.
struct ShellState {
    cache: Arc<Cache>,
    tx: Sender<Msg>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    link: HostLink,
    domain: String,
    /// The session ids this activation has observed (the shutdown flush
    /// set; a missed id only costs a longer next cold read).
    known: Mutex<std::collections::HashSet<String>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    fn setup(host: Option<HostExports>, config_bytes: &[u8]) -> Option<Self> {
        let config = CacheConfig::from_row_config(config_bytes).ok()?;
        let host = host?;
        let link = HostLink::new(host);
        let open = serde_json::to_vec(&json!({
            "name": DOMAIN,
            "version": DOMAIN_VERSION,
            "tables": [TABLE],
            "hasGlobal": false,
            "layout": "per-record",
            "compatibleVersions": COMPATIBLE_VERSIONS,
        }))
        .ok()?;
        link.require(
            storage_domain::SERVICE_NAME,
            storage_domain::METHOD_OPEN,
            &open,
        )
        .ok()?;
        let commit = serde_json::to_vec(&json!({ "name": DOMAIN })).ok()?;
        link.require(
            storage_domain::SERVICE_NAME,
            storage_domain::METHOD_COMMIT,
            &commit,
        )
        .ok()?;
        let (tx, rx) = mpsc::channel();
        // The shell has no logger face; the fail-soft warning is the
        // activation's operator diagnostic on stderr (a deliberate log
        // line, not debug output). The same sink carries the P3-15
        // refresh write-back failures.
        let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|message: String| {
            let _ = writeln!(std::io::stderr(), "{message}");
        });
        let cache = Arc::new(
            Cache::new(
                Arc::new(StorageWire {
                    link,
                    domain: DOMAIN.to_owned(),
                }),
                Arc::new(ProjectionsWire { link }),
                Arc::new(SessionWire { link }),
            )
            .with_warn(Arc::clone(&warn)),
        );
        let worker = Worker {
            cache: Arc::clone(&cache),
            config,
            rx,
            warn,
            dirty: std::collections::HashMap::new(),
        };
        let handle = std::thread::Builder::new()
            .name("fr-session-projection-cache".to_owned())
            .spawn(move || worker.run())
            .ok()?;
        Some(Self {
            cache,
            tx,
            worker: Mutex::new(Some(handle)),
            link,
            domain: DOMAIN.to_owned(),
            known: Mutex::new(std::collections::HashSet::new()),
        })
    }

    fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            Value::Object(serde_json::Map::new())
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("payload must be JSON: {error}"))?
        };
        let reply = match method {
            METHOD_CACHED_SNAPSHOT => {
                let header = request
                    .get("header")
                    .cloned()
                    .ok_or_else(|| "cached-snapshot requires a header".to_owned())?;
                let keys = request.get("keys").and_then(Value::as_array).map(|keys| {
                    keys.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                });
                json!({ "snapshot": self.cache.cached_snapshot(&header, keys)? })
            }
            METHOD_CACHED_PREDECESSOR_TITLE => {
                let header = request
                    .get("header")
                    .cloned()
                    .ok_or_else(|| "cached-predecessor-title requires a header".to_owned())?;
                json!({ "snapshot": self.cache.cached_predecessor_title(&header)? })
            }
            METHOD_HYDRATE_PREPARED => {
                let id = string_field(&request, "id")?;
                let header = request
                    .get("header")
                    .cloned()
                    .ok_or_else(|| "hydrate requires a header".to_owned())?;
                let inherited = request
                    .get("inheritedEventCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let events = request
                    .get("events")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                self.cache
                    .hydrate_prepared(&id, &header, inherited, events)?
            }
            METHOD_WRITE => {
                let id = string_field(&request, "id")?;
                self.cache.write(&id)?;
                json!({ "ok": true })
            }
            METHOD_COLD_SNAPSHOT => {
                let header = request
                    .get("header")
                    .cloned()
                    .ok_or_else(|| "cold-snapshot requires a header".to_owned())?;
                let inherited = request
                    .get("inheritedEventCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let events = request
                    .get("events")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                self.cache.cold_snapshot(&header, inherited, events)?
            }
            METHOD_SEED => {
                let id = string_field(&request, "id")?;
                let header = request
                    .get("header")
                    .cloned()
                    .ok_or_else(|| "seed requires a header".to_owned())?;
                let inherited = request
                    .get("inheritedEventCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                json!({ "rows": self.cache.seed_rows(&id, &header, inherited)? })
            }
            METHOD_FLUSH_ALL => {
                let ids: Vec<String> = self
                    .known
                    .lock()
                    .map_err(|_poisoned| "projection cache known-session lock poisoned".to_owned())?
                    .iter()
                    .cloned()
                    .collect();
                let mut written = 0u64;
                let mut failed = Vec::new();
                for id in ids {
                    match self.cache.write(&id) {
                        Ok(()) => written += 1,
                        Err(error) => failed.push(json!({ "id": id, "error": error })),
                    }
                }
                json!({ "written": written, "failed": failed })
            }
            other => return Err(format!("unknown {SERVICE_NAME} method {other}")),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
    }

    fn on_event(&self, event: u32, payload: &[u8]) -> Result<(), String> {
        // Minimal typed envelope: large session event bodies (assistant
        // messages/tool results) are skipped without a `Value` allocation.
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct EventEnvelope {
            session_id: Option<String>,
            #[serde(default)]
            event: Option<EventKind>,
        }
        #[derive(serde::Deserialize)]
        struct EventKind {
            #[serde(rename = "type", default)]
            kind: Option<String>,
        }
        let envelope: EventEnvelope = serde_json::from_slice(payload)
            .map_err(|error| format!("event payload must be JSON: {error}"))?;
        let id = envelope
            .session_id
            .ok_or_else(|| "sessionId must be a string".to_owned())?;
        let kind = envelope
            .event
            .as_ref()
            .and_then(|event| event.kind.as_deref());
        let message = classify_event_fields(event, id, kind)?;
        if let Msg::Event { id, .. } = &message
            && let Ok(mut known) = self.known.lock()
        {
            known.insert(id.clone());
        }
        self.tx
            .send(message)
            .map_err(|error| format!("projection cache worker is stopped: {error}"))
    }
}

fn string_field(request: &Value, key: &str) -> Result<String, String> {
    request.get(key).and_then(Value::as_str).map_or_else(
        || Err(format!("{key} must be a string")),
        |value| Ok(value.to_owned()),
    )
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as the other shells.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let host = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call.
        Some(unsafe { *host })
    };
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the setup contract keeps `config` readable for the call.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-session-projection-cache", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Some(state) = ShellState::setup(host, config_bytes) else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(state)).cast::<std::os::raw::c_void>()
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
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: valid for `in_len` readable bytes per the call contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host out-buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            // SAFETY: the error text rides the same out buffer.
            let _ = unsafe { write_out(message.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: valid for `in_len` readable bytes per the call contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    match state.on_event(event, payload) {
        Ok(()) => {
            // SAFETY: host out-buffer contract; an empty JSON object reply.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            // SAFETY: the error text rides the same host out buffer.
            let _ = unsafe { write_out(message.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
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
    // SAFETY: the host hands back the pointer `setup` returned, once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    let _ = state.tx.send(Msg::Stop);
    if let Ok(mut slot) = state.worker.lock()
        && let Some(worker) = slot.take()
    {
        let _ = worker.join();
    }
    let close = serde_json::to_vec(&json!({ "domain": state.domain })).unwrap_or_default();
    let _ = state.link.require(
        storage_domain::SERVICE_NAME,
        storage_domain::METHOD_CLOSE,
        &close,
    );
}

/// The dylib export table.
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
