//! The dylib plugin shell of the session-title service.
//!
//! Descriptor, activation-time vocabulary declaration and projection
//! registration, the wire seams over the outbound vtable, the serve arms,
//! and the event marshal. The shell owns the service state and joins its
//! threads on teardown.

use std::sync::Arc;

use serde_json::{Value, json};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::session_persistence;
use fr_wire::services::session_projections;
use fr_wire::services::session_title;

use crate::service::{
    EventJob, ProviderEndpoint, TitleOpError, TitleSeams, TitleService, fold_session_title,
    fold_title_input, resolve_service_config,
};

/// The `session/title` durable kind this plugin declares (the v4
/// validator's reserved slot, decision 50).
pub const EVENT_TITLE: &str = "session/title";
/// The `session/title-llm-request` durable kind this plugin declares.
pub const EVENT_TITLE_LLM_REQUEST: &str = "session/title-llm-request";

/// The descriptor event ids (the projection-cache listen map judgment).
const EV_CREATED: u32 = 1;
const EV_EVENT: u32 = 2;
const EV_DISPOSED: u32 = 3;

/// The descriptor the loader consumes: provides the `session-title`
/// service, injects the two session faces, listens for the three session
/// lifecycle edges.
const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-session-title\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-title\"],\"inject\":[\"session-persistence\",",
    "\"session-projections\"],\"listen\":{\"session/created\":1,",
    "\"session/event\":2,\"session/disposed\":3}}"
);

/// One copied host vtable with the outbound arms this shell uses (the
/// projection-cache judgment).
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

    /// One synchronous require round trip with raw bytes out (the
    /// growable-buffer caller contract; a failure diagnostic rides the
    /// out buffer).
    fn require_raw(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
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
                _ => {
                    let written = len.min(buffer.len());
                    return Err(String::from_utf8_lossy(&buffer[..written]).into_owned());
                }
            }
        }
    }

    /// One synchronous require round trip with JSON in and out.
    fn require(&self, service: &str, method: u32, request: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(request)
            .map_err(|error| format!("session-title request encode failed: {error}"))?;
        let reply = self.require_raw(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session-title reply decode failed: {error}"))
    }

    /// One capability grant: the committed provider of `target_service`
    /// may require this activation's `granted_service` without a static
    /// inject (the fr-ptc D31 judgment; the projection fold relay is the
    /// narrow participation this activation shares).
    fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // teardown returns; both names are read-only byte strings for
        // the call's duration (the same contract as `require`/`emit`).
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

/// The wire seams one title service consumes (the dsh ctx faces over the
/// outbound vtable).
struct WireSeams {
    link: HostLink,
}

impl TitleSeams for WireSeams {
    fn append_event(&self, session: &str, event_type: &str, data: Value) -> Result<(), String> {
        self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &json!({ "id": session, "type": event_type, "data": data }),
        )?;
        Ok(())
    }

    fn read_events(&self, session: &str) -> Result<(Value, Vec<Value>), String> {
        // Live-first (the `session-query` `observe` idiomatic): a live session's
        // read is authoritative — its in-memory log holds appends not yet
        // flushed to disk, and the title fold must see the just-committed user
        // message (a cold read would lag and skip the title). A session that
        // is not live (a listing row never opened this process) refuses with
        // "not live in this store"; that refusal falls back to the durable
        // cold read (the D21 third arm).
        let live = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &json!({ "id": session }),
        );
        resolve_events(live, || cold_read(&self.link, session))
    }

    fn request_header(&self, session: &str) -> Result<Option<Value>, String> {
        let reply = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_REQUEST_HEADER,
            &json!({ "id": session }),
        )?;
        Ok(reply
            .get("header")
            .cloned()
            .filter(|header| !header.is_null()))
    }

    fn provider_generate(
        &self,
        endpoint: &ProviderEndpoint,
        request: Value,
    ) -> Result<Value, String> {
        self.link
            .require(&endpoint.service, endpoint.method, &request)
    }

    fn provider_cancel(&self, endpoint: &ProviderEndpoint, work_id: u64) -> Result<(), String> {
        self.link.require(
            &endpoint.service,
            endpoint.cancel_method,
            &json!({ "workId": work_id }),
        )?;
        Ok(())
    }
}

/// Reads one session's balanced log through the durable cold-read face
/// (`{id}` → `{log: {header, events}}`); `None` when the row is absent or the
/// read refuses. Only `WireSeams::read_events` consumes it.
fn cold_read(link: &HostLink, session: &str) -> Option<(Value, Vec<Value>)> {
    let reply = link
        .require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &json!({ "id": session }),
        )
        .ok()?;
    let log = reply.get("log")?;
    let events = log.get("events").and_then(Value::as_array).cloned()?;
    Some((log.get("header").cloned().unwrap_or(Value::Null), events))
}

/// Resolves a session read: the live reply, or — when the live face refused
/// with "not live in this store" (a cold session) — the durable cold read. A
/// non-liveness live failure propagates verbatim; a cold session whose cold
/// read also fails surfaces the original liveness error.
fn resolve_events(
    live: Result<Value, String>,
    cold: impl FnOnce() -> Option<(Value, Vec<Value>)>,
) -> Result<(Value, Vec<Value>), String> {
    match live {
        Ok(reply) => {
            let events = reply
                .get("events")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| "session read reply carries no events".to_owned())?;
            Ok((reply.get("header").cloned().unwrap_or(Value::Null), events))
        }
        Err(error) if error.contains("is not live in this store") => cold().ok_or(error),
        Err(error) => Err(error),
    }
}

/// One live activation's state.
struct ShellState {
    service: Arc<TitleService<WireSeams>>,
}

impl ShellState {
    /// Builds the activation state: config revalidation happened at the
    /// setup boundary; here the projections register and the vocabulary
    /// declares (the dsh constructor registrations).
    fn setup(link: HostLink, config: &Value) -> Result<Self, String> {
        let resolved = resolve_service_config(config)?;
        // The fold-call right rides the dougong capability carrier: grant
        // BOTH consumer activations this service before the projection
        // registrations can trigger a fold. Decision 51 split the relay
        // (fr-session-projections) out of the persistence activation, and
        // a grant binds the resolved target activation — the shared-era
        // single grant no longer reaches the relay leg, so the relay face
        // needs its own grant (the six fold families already spell it).
        link.grant(session_persistence::SERVICE_NAME, "session-title")
            .map_err(|error| format!("session-title fold relay grant failed: {error}"))?;
        link.grant(session_projections::SERVICE_NAME, "session-title")
            .map_err(|error| format!("session-title relay grant failed: {error}"))?;

        let service = Arc::new(TitleService::new(resolved, Arc::new(WireSeams { link })));
        service.start_worker();
        link.require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_REGISTER,
            &json!({
                "key": "title",
                "stateVersion": 1,
                "fold": {
                    "service": session_title::SERVICE_NAME,
                    "method": session_title::METHOD_FOLD_TITLE,
                },
                "view": {
                    "service": session_title::SERVICE_NAME,
                    "method": session_title::METHOD_VIEW_TITLE,
                },
            }),
        )
        .map_err(|error| format!("session-title projection register failed: {error}"))?;
        link.require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_REGISTER,
            &json!({
                "key": "titleInput",
                "stateVersion": 3,
                "fold": {
                    "service": session_title::SERVICE_NAME,
                    "method": session_title::METHOD_FOLD_TITLE_INPUT,
                },
            }),
        )
        .map_err(|error| format!("session-title projection register failed: {error}"))?;
        link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
            &json!({ "types": [EVENT_TITLE, EVENT_TITLE_LLM_REQUEST] }),
        )
        .map_err(|error| format!("session-title vocabulary declare failed: {error}"))?;
        Ok(Self { service })
    }

    /// The pure fold endpoints the projection registry calls back into
    /// (Q110′A′: full log to state, no outbound requires inside).
    fn fold_title(request: &Value) -> Result<Value, String> {
        let events = request
            .get("events")
            .and_then(Value::as_array)
            .ok_or_else(|| "fold requires an events array".to_owned())?;
        let view = fold_session_title(events).map_or(Value::Null, |snapshot| json!(snapshot.title));
        Ok(json!({ "state": view }))
    }

    fn fold_title_input(request: &Value) -> Result<Value, String> {
        let events = request
            .get("events")
            .and_then(Value::as_array)
            .ok_or_else(|| "fold requires an events array".to_owned())?;
        let state = fold_title_input(events);
        Ok(json!({ "state": state }))
    }

    /// The service dispatch (the session-title face; the snapshot rides
    /// the wire camelCase verbatim).
    fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("session-title request must be JSON: {error}"))?;
        let reply = match method {
            session_title::METHOD_DESCRIBE => json!({}),
            session_title::METHOD_REGISTER => self.serve_register(&request)?,
            session_title::METHOD_GET => {
                let id = require_session(&request)?;
                self.service
                    .get(id)?
                    .map_or_else(|| json!({}), |snapshot| json!({ "snapshot": snapshot }))
            }
            session_title::METHOD_RENAME => {
                let id = require_session(&request)?;
                let title = request
                    .get("title")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "session-title rename requires a title".to_owned())?;
                self.service.rename(id, title).map_or_else(
                    |error| Err(title_error(error)),
                    |snapshot| Ok(json!({ "snapshot": snapshot })),
                )?
            }
            session_title::METHOD_REFRESH => {
                let id = require_session(&request)?;
                self.service.refresh(id).map_or_else(
                    |error| Err(title_error(error)),
                    |snapshot| {
                        snapshot.map_or_else(
                            || Ok(json!({})),
                            |snapshot| Ok(json!({ "snapshot": snapshot })),
                        )
                    },
                )?
            }
            session_title::METHOD_FOLD_TITLE => Self::fold_title(&request)?,
            session_title::METHOD_FOLD_TITLE_INPUT => Self::fold_title_input(&request)?,
            // dsh `view: state => state`.
            session_title::METHOD_VIEW_TITLE => json!({
                "value": request.get("state").cloned().unwrap_or(Value::Null),
            }),
            other => return Err(format!("unknown session-title method {other}")),
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("session-title reply encode failed: {error}"))
    }

    /// The provider registration arm (the answerer endpoint-reference
    /// precedent; the cancel face rides the endpoint triple).
    fn serve_register(&self, request: &Value) -> Result<Value, String> {
        let id = request
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "session-title register requires an id".to_owned())?;
        let automatic = request
            .get("automatic")
            .and_then(Value::as_str)
            .ok_or_else(|| "session-title register requires an automatic mode".to_owned())?;
        let endpoint = request
            .get("endpoint")
            .ok_or_else(|| "session-title register requires an endpoint".to_owned())?;
        let service_name = endpoint
            .get("service")
            .and_then(Value::as_str)
            .ok_or_else(|| "endpoint requires a service".to_owned())?;
        let method = endpoint
            .get("method")
            .and_then(Value::as_u64)
            .ok_or_else(|| "endpoint requires a method".to_owned())?;
        let cancel_method = endpoint
            .get("cancelMethod")
            .and_then(Value::as_u64)
            .ok_or_else(|| "endpoint requires a cancelMethod".to_owned())?;
        let endpoint = ProviderEndpoint {
            service: service_name.to_owned(),
            method: u32::try_from(method)
                .map_err(|_error| "endpoint method must be a u32".to_owned())?,
            cancel_method: u32::try_from(cancel_method)
                .map_err(|_error| "endpoint cancelMethod must be a u32".to_owned())?,
        };
        self.service.register(id, automatic, endpoint)?;
        Ok(json!({}))
    }

    /// The event marshal: created notes liveness, event/disposed jobs go
    /// to the service worker (the fast path never requires).
    fn on_event(&self, event: u32, payload: &[u8]) -> Result<(), String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("event payload must be JSON: {error}"))?;
        let session = request
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "sessionId must be a string".to_owned())?
            .to_owned();
        match event {
            EV_CREATED => {
                self.service.note_session_created(&session);
                Ok(())
            }
            EV_DISPOSED => self.service.enqueue(EventJob::Disposed { session }),
            EV_EVENT => {
                let row = request
                    .get("event")
                    .cloned()
                    .ok_or_else(|| "session/event payload carries no event".to_owned())?;
                self.service.enqueue(EventJob::Event {
                    session,
                    event: row,
                })
            }
            other => Err(format!("unknown event id {other}")),
        }
    }
}

/// Maps the service-level failures onto their wire diagnostics (the dsh
/// `SessionTitleInvalidError` narrowing; every other message verbatim).
fn title_error(error: TitleOpError) -> String {
    match error {
        TitleOpError::InvalidTitle => "session title must contain visible characters".to_owned(),
        TitleOpError::Failed(message) => message,
    }
}

fn require_session(request: &Value) -> Result<&str, String> {
    request
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "session-title request requires an id".to_owned())
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as the other shells.
    if unsafe { write_out(b"fr-session-title", out, cap, len) } {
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
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-session-title", &config_value).is_err() {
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
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.service.dispose();
}

#[cfg(test)]
mod tests {
    use super::resolve_events;
    use serde_json::json;

    /// The liveness fallback (D21): a live reply is authoritative (it may hold
    /// unflushed appends); a "not live" refusal reads the cold log; any other
    /// refusal propagates; a cold miss surfaces the original liveness error.
    #[test]
    fn read_events_falls_back_to_cold_only_on_not_live() {
        // Live reply wins; the cold reader is never consulted.
        let live = resolve_events(
            Ok(json!({ "header": {"id": "s1"}, "events": [{"type": "turn/start"}] })),
            || panic!("cold reader must not run for a live reply"),
        )
        .expect("live read");
        assert_eq!(live.0["id"], json!("s1"));
        assert_eq!(live.1.len(), 1);

        // The liveness refusal reads the cold log.
        let cold = resolve_events(
            Err("session \"s1\" is not live in this store".to_owned()),
            || Some((json!({"id": "s1"}), vec![json!({"type": "turn/end"})])),
        )
        .expect("cold fallback");
        assert_eq!(cold.1.len(), 1);

        // A non-liveness refusal propagates verbatim.
        let err =
            resolve_events(Err("service unavailable".to_owned()), || None).expect_err("propagates");
        assert_eq!(err, "service unavailable");

        // A cold miss surfaces the original liveness error.
        let miss = resolve_events(
            Err("session \"s1\" is not live in this store".to_owned()),
            || None,
        )
        .expect_err("cold miss");
        assert!(miss.contains("not live in this store"));
    }
}
