//! The C-ABI dylib plugin shell for `fr-session-search-sqlite` (dsh
//! `@deepseek-ai/dsh-session-search-sqlite` 1:1).
//!
//! The artifact provides the `session-search` service, injects the
//! `session-persistence` service, and listens to the live session lifecycle
//! (`session/created`, `session/event`, `session/disposed`). The shell owns
//! the provider state and closes the index on teardown.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::header::SessionHeader;
use fr_wire::services::session_persistence;
use fr_wire::services::session_search;
use fr_wire::session_search::{
    SessionSearchRequest, SessionSearchStreamFrame, SessionSearchStreamOpenReply,
    SessionSearchStreamPollReply, SessionSearchStreamRequest, SessionSearchWithinRequest,
};
use serde_json::{Value, json};

use crate::index::{ResolvedConfig, SearchProvider};
use crate::source::{IndexedEvent, PersistenceWire, SessionRead, SessionSnapshot};
use crate::warmup::WarmupWorker;

/// The provided-service name.
pub const SERVICE_NAME: &str = session_search::SERVICE_NAME;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-session-search-sqlite";

/// Method selector: shell metadata echo.
pub const METHOD_DESCRIBE: u32 = session_search::METHOD_DESCRIBE;
/// Method selector: static capabilities.
pub const METHOD_CAPABILITIES: u32 = session_search::METHOD_CAPABILITIES;
/// Method selector: streamed cross-session search.
pub const METHOD_STREAM: u32 = session_search::METHOD_STREAM;
/// Method selector: unary cross-session search.
pub const METHOD_SEARCH: u32 = session_search::METHOD_SEARCH;
/// Method selector: single-session search.
pub const METHOD_SEARCH_SESSION: u32 = session_search::METHOD_SEARCH_SESSION;
/// Method selector: open one streamed search (first frame + poll token).
pub const METHOD_STREAM_OPEN: u32 = session_search::METHOD_STREAM_OPEN;
/// Method selector: drain one streamed search.
pub const METHOD_STREAM_POLL: u32 = session_search::METHOD_STREAM_POLL;
/// Method selector: release one streamed search early.
pub const METHOD_STREAM_CLOSE: u32 = session_search::METHOD_STREAM_CLOSE;

/// The maximum live streamed searches one activation keeps; a cancelled
/// stream's token is released by this bound.
const MAX_LIVE_SEARCH_STREAMS: usize = 64;

/// The process-wide stream token counter (one search stream per open).
static NEXT_SEARCH_STREAM: AtomicU64 = AtomicU64::new(0);

/// One live streamed search: the frames not yet delivered.
struct LiveSearchStream {
    frames: VecDeque<SessionSearchStreamFrame>,
}

/// The activation's live streamed searches, in insertion order.
#[derive(Default)]
struct SearchStreams {
    streams: HashMap<String, LiveSearchStream>,
    order: VecDeque<String>,
}

impl SearchStreams {
    /// Parks the frames after the opening one; answers the token, the
    /// opening frame, and whether the stream ended with it.
    fn open(
        &mut self,
        mut frames: VecDeque<SessionSearchStreamFrame>,
    ) -> (String, SessionSearchStreamFrame, bool) {
        let first = frames
            .pop_front()
            .unwrap_or(SessionSearchStreamFrame::Done {
                has_more: false,
                complete: true,
                progress: None,
            });
        if frames.is_empty() {
            return (String::new(), first, true);
        }
        let token = format!(
            "s{}-{}",
            std::process::id(),
            NEXT_SEARCH_STREAM.fetch_add(1, Ordering::Relaxed)
        );
        if self.order.len() >= MAX_LIVE_SEARCH_STREAMS
            && let Some(oldest) = self.order.pop_front()
        {
            self.streams.remove(&oldest);
        }
        self.order.push_back(token.clone());
        self.streams
            .insert(token.clone(), LiveSearchStream { frames });
        (token, first, false)
    }

    /// Drains the next frame and reports whether the stream is finished.
    fn poll(&mut self, token: &str, cursor: u64) -> SessionSearchStreamPollReply {
        let mut frames = Vec::new();
        let mut closed = true;
        if let Some(stream) = self.streams.get_mut(token) {
            if let Some(frame) = stream.frames.pop_front() {
                frames.push(frame);
            }
            if stream.frames.is_empty() {
                self.streams.remove(token);
                self.order.retain(|id| id != token);
            } else {
                closed = false;
            }
        }
        SessionSearchStreamPollReply {
            cursor: cursor.saturating_add(u64::try_from(frames.len()).unwrap_or(0)),
            frames,
            closed,
        }
    }

    /// Releases one stream early.
    fn close(&mut self, token: &str) {
        self.streams.remove(token);
        self.order.retain(|id| id != token);
    }
}

/// The descriptor event ids.
const EV_CREATED: u32 = 1;
const EV_EVENT: u32 = 2;
const EV_DISPOSED: u32 = 3;

/// The descriptor the loader consumes: provides `session-search`, injects
/// `session-persistence`, and listens for the three session lifecycle edges.
const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-session-search-sqlite\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-search\"],\"inject\":[\"session-persistence\"],",
    "\"listen\":{\"session/created\":1,\"session/event\":2,\"session/disposed\":3}}"
);

/// The persistence wire over the outbound vtable.
struct WirePersistence {
    link: HostLink,
}

impl WirePersistence {
    fn require_json(&self, method: u32, request: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(request)
            .map_err(|error| format!("session-search request encode failed: {error}"))?;
        let reply = self
            .link
            .require(session_persistence::SERVICE_NAME, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session-search reply decode failed: {error}"))
    }
}

fn parse_snapshot(log: &Value) -> Result<Option<SessionSnapshot>, String> {
    let Some(header) = log.get("header").filter(|header| !header.is_null()) else {
        return Ok(None);
    };
    let header: SessionHeader = serde_json::from_value(header.clone())
        .map_err(|error| format!("session-search header decode failed: {error}"))?;
    let revision = log
        .get("revision")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(Some(SessionSnapshot { header, revision }))
}

impl PersistenceWire for WirePersistence {
    fn list(&self) -> Result<Vec<SessionSnapshot>, String> {
        let reply = self.require_json(session_persistence::METHOD_PERSISTED_LIST, &json!({}))?;
        let rows = reply
            .get("sessions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut snapshots = Vec::with_capacity(rows.len());
        for row in rows {
            let header = row
                .get("header")
                .cloned()
                .ok_or_else(|| "session-search listing row carries no header".to_owned())?;
            let header: SessionHeader = serde_json::from_value(header)
                .map_err(|error| format!("session-search header decode failed: {error}"))?;
            let revision = row
                .get("revision")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            snapshots.push(SessionSnapshot { header, revision });
        }
        Ok(snapshots)
    }

    fn stat(&self, id: &str) -> Result<Option<SessionSnapshot>, String> {
        let reply = self.require_json(
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &json!({ "id": id, "includeEvents": false }),
        )?;
        let Some(log) = reply.get("log") else {
            return Ok(None);
        };
        parse_snapshot(log)
    }

    fn read(&self, id: &str) -> Result<Option<SessionRead>, String> {
        let reply = self.require_json(
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &json!({ "id": id, "includeEvents": true }),
        )?;
        let Some(log) = reply.get("log") else {
            return Ok(None);
        };
        let Some(snapshot) = parse_snapshot(log)? else {
            return Ok(None);
        };
        let inherited_event_count = log
            .get("inheritedEventCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let events = log
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut decoded = Vec::with_capacity(events.len());
        for event in events {
            let event: fr_wire::event::SessionEvent = serde_json::from_value(event)
                .map_err(|error| format!("session-search event decode failed: {error}"))?;
            decoded.push(event);
        }
        Ok(Some(SessionRead {
            header: snapshot.header,
            inherited_event_count,
            events: decoded,
            revision: snapshot.revision,
        }))
    }

    fn persistence_id(&self) -> Result<Option<String>, String> {
        let reply =
            self.require_json(session_persistence::METHOD_PERSISTED_IDENTITY, &json!({}))?;
        Ok(reply
            .get("persistenceId")
            .and_then(Value::as_str)
            .map(str::to_owned))
    }
}

/// One live activation's state.
pub struct ShellState {
    provider: Arc<SearchProvider>,
    streams: Mutex<SearchStreams>,
    warmup: Option<WarmupWorker>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    /// Builds the activation state: config revalidation happened at the setup
    /// boundary; here the provider binds the persistence wire and the paced
    /// warmup worker starts when configured.
    ///
    /// # Errors
    ///
    /// The config resolution failure text.
    pub fn setup(link: HostLink, config: &Value) -> Result<Self, String> {
        let resolved = ResolvedConfig::from_value(config).map_err(|error| error.to_wire())?;
        let wire = Arc::new(WirePersistence { link });
        let provider = Arc::new(SearchProvider::new(resolved.clone(), wire));
        let warmup = WarmupWorker::spawn(Arc::clone(&provider), &resolved);
        Ok(Self {
            provider,
            streams: Mutex::new(SearchStreams::default()),
            warmup,
        })
    }

    /// Stops and joins the warmup worker before the provider closes.
    fn shutdown(&mut self) {
        if let Some(worker) = self.warmup.as_mut() {
            worker.shutdown();
        }
    }

    /// Opens one streamed search: computes the frames once (the same work
    /// dsh's generator does on its first iteration), answers the opening
    /// frame and parks the rest behind a poll token.
    fn open_stream(&self, request: &SessionSearchStreamRequest) -> Result<Value, String> {
        let reply = self
            .provider
            .stream(request)
            .map_err(|error| error.to_wire())?;
        let frames: VecDeque<SessionSearchStreamFrame> = reply.frames.into();
        let (token, frame, closed) = self
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .open(frames);
        let open = SessionSearchStreamOpenReply {
            token,
            frame,
            cursor: 1,
            closed,
        };
        serde_json::to_value(open)
            .map_err(|error| format!("session-search stream open encode failed: {error}"))
    }

    /// Drains one streamed search: answers the next frame and reports
    /// `closed` once the terminal frame has been delivered.
    fn poll_stream(&self, token: &str, cursor: u64) -> Result<Value, String> {
        let reply = self
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .poll(token, cursor);
        serde_json::to_value(reply)
            .map_err(|error| format!("session-search stream poll encode failed: {error}"))
    }

    /// Releases one streamed search early.
    fn close_stream(&self, token: &str) -> Value {
        self.streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .close(token);
        json!({})
    }

    /// The service dispatch (the `session-search` face).
    fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("session-search request must be JSON: {error}"))?
        };
        let reply = match method {
            METHOD_DESCRIBE => json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": ABI_VERSION,
            }),
            METHOD_CAPABILITIES => serde_json::to_value(self.provider.capabilities())
                .map_err(|error| format!("session-search capabilities encode failed: {error}"))?,
            METHOD_STREAM => {
                let request: SessionSearchStreamRequest = serde_json::from_value(request)
                    .map_err(|error| format!("session-search stream request invalid: {error}"))?;
                let reply = self
                    .provider
                    .stream(&request)
                    .map_err(|error| error.to_wire())?;
                serde_json::to_value(reply).map_err(|error| {
                    format!("session-search stream reply encode failed: {error}")
                })?
            }
            METHOD_SEARCH => {
                let request: SessionSearchRequest = serde_json::from_value(request)
                    .map_err(|error| format!("session-search request invalid: {error}"))?;
                let reply = self
                    .provider
                    .search(&request)
                    .map_err(|error| error.to_wire())?;
                serde_json::to_value(reply)
                    .map_err(|error| format!("session-search reply encode failed: {error}"))?
            }
            METHOD_SEARCH_SESSION => {
                let request: SessionSearchWithinRequest = serde_json::from_value(request)
                    .map_err(|error| format!("session-search within request invalid: {error}"))?;
                let reply = self
                    .provider
                    .search_session(&request)
                    .map_err(|error| error.to_wire())?;
                serde_json::to_value(reply).map_err(|error| {
                    format!("session-search within reply encode failed: {error}")
                })?
            }
            METHOD_STREAM_OPEN => {
                let request: SessionSearchStreamRequest =
                    serde_json::from_value(request).map_err(|error| {
                        format!("session-search stream open request invalid: {error}")
                    })?;
                self.open_stream(&request)?
            }
            METHOD_STREAM_POLL => {
                let token = request
                    .get("token")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let cursor = request.get("cursor").and_then(Value::as_u64).unwrap_or(0);
                self.poll_stream(token, cursor)?
            }
            METHOD_STREAM_CLOSE => {
                let token = request
                    .get("token")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.close_stream(token)
            }
            other => return Err(format!("unknown session-search method {other}")),
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("session-search reply encode failed: {error}"))
    }

    /// The event marshal: created/disposed note lifecycle edges; event buffers
    /// one live event.
    fn on_event(&self, event: u32, payload: &[u8]) -> Result<(), String> {
        let payload: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("event payload must be JSON: {error}"))?;
        let session_id = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "sessionId must be a string".to_owned())?;
        match event {
            EV_CREATED => {
                self.provider.on_created(session_id, 0);
                Ok(())
            }
            EV_DISPOSED => {
                self.provider.on_disposed(session_id);
                Ok(())
            }
            EV_EVENT => {
                let Some(row) = payload.get("event") else {
                    return Ok(());
                };
                let Some(seq) = row.get("seq").and_then(Value::as_u64) else {
                    return Ok(());
                };
                let Some(event_type) = row.get("type").and_then(Value::as_str) else {
                    return Ok(());
                };
                let time = row.get("time").and_then(Value::as_i64).unwrap_or(0);
                let data = row.get("data").cloned().unwrap_or(Value::Null);
                self.provider.on_event(
                    session_id,
                    IndexedEvent {
                        seq,
                        event_type: event_type.to_owned(),
                        time,
                        data,
                    },
                );
                Ok(())
            }
            other => Err(format!("unknown event id {other}")),
        }
    }
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as the other shells.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn setup(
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
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Some(host) = host else {
        return std::ptr::null_mut();
    };
    let state = ShellState::setup(HostLink::new(host), &config_value);
    state.map_or_else(
        |_| std::ptr::null_mut(),
        |state| Box::into_raw(Box::new(state)).cast::<std::os::raw::c_void>(),
    )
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
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: valid for `in_len` readable bytes per the call contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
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

pub(crate) unsafe extern "C" fn on_event(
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
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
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
    // SAFETY: the host hands back the pointer `setup` returned, once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.shutdown();
    state.provider.close();
}

/// Export table for the fr-session-search-sqlite dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: dougong_abi::PluginExports = dougong_abi::PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests;
