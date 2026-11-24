// Rust guideline compliant 2026-11-23
//! The C-ABI dylib plugin shell for `fr-web-gateway` (appendix v3 §6/§9.1 B-case
//! row 3).
//!
//! The artifact provides `typertGateway`, statically injects `webServer`,
//! `connection` and `remoteAccess`, and serves one protocol state machine. The
//! carrier owns every socket: it hands this shell one text frame per call
//! (`mux-frame`) and the shell answers the downlink frames plus an optional
//! close instruction. `$events` opens, event broadcasts, `$events/result` and
//! `hasLiveClient` ride sibling selectors; the descriptor registry and the event
//! source registry are the registration faces W1-d and the assembly fill.

use std::sync::Mutex;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::access::{AccessOutcome, decide_event, denied_details};
use crate::events::{EventFrame, EventHub, parse_event_result};
use crate::frames::{ClientFrame, ServerFrame, parse_client_frame};
use crate::mux::{DEFAULT_STREAM_INBOX_BYTES, MuxState};
use crate::resource_reader::ReaderRef;
use crate::schema_gate::EndpointDescriptor;
use fr_wire::access::{DecideRequest, PolicyDecision, Principal, Resource, ResourceResolution};

use crate::access::Decider;
use crate::rpc::{self, Seat, SeatOutcome};
use crate::wire_faces::{Vtable, WireDecider, WireResourceReader, WireRpcCaller};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web-gateway";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["typertGateway"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["webServer", "connection", "remoteAccess"];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;
/// Method selector: one text-frame round trip.
pub const METHOD_MUX_FRAME: u32 = fr_wire::services::typert_gateway::METHOD_MUX_FRAME;
/// Method selector: register one endpoint descriptor.
pub const METHOD_REGISTER_ENDPOINT: u32 =
    fr_wire::services::typert_gateway::METHOD_REGISTER_ENDPOINT;
/// Method selector: register the forwarded-event source.
pub const METHOD_REGISTER_EVENTS: u32 = fr_wire::services::typert_gateway::METHOD_REGISTER_EVENTS;
/// Method selector: broadcast one event to answering generations.
pub const METHOD_BROADCAST_EVENT: u32 = fr_wire::services::typert_gateway::METHOD_BROADCAST_EVENT;
/// Method selector: the `$events/result` unary face.
pub const METHOD_EVENT_RESULT: u32 = fr_wire::services::typert_gateway::METHOD_EVENT_RESULT;
/// Method selector: whether an owner answering event stream is open.
pub const METHOD_HAS_LIVE_CLIENT: u32 = fr_wire::services::typert_gateway::METHOD_HAS_LIVE_CLIENT;
/// Method selector: close the `$events` generations one socket opened.
pub const METHOD_MUX_CLOSE: u32 = fr_wire::services::typert_gateway::METHOD_MUX_CLOSE;
/// Method selector: the mux transport tuning the carrier arms its socket from.
pub const METHOD_MUX_CONFIG: u32 = fr_wire::services::typert_gateway::METHOD_MUX_CONFIG;
/// Method selector: the `/api` unary RPC seat (one `RouteRequest` in, one
/// `RouteReply` out).
pub const METHOD_RPC_DISPATCH: u32 = fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH;

/// The `web/api/attach` listener id the descriptor binds.
const EVENT_API_ATTACH: u32 = 1;

/// One gate: the mux table + the event hub + the descriptor/event registries
/// under one lock so a frame round trip is atomic.
#[derive(Debug)]
struct Gateway {
    mux: MuxState,
    hub: EventHub,
    descriptors: std::collections::BTreeMap<String, EndpointDescriptor>,
    /// The stream id -> endpoint map for `$events` generations (so a later
    /// `$events/result` or close can find the generation).
    events_streams: std::collections::BTreeMap<String, String>,
}

impl Gateway {
    fn new(inbox_bytes: usize) -> Self {
        Self {
            mux: MuxState::new(inbox_bytes),
            hub: EventHub::default(),
            descriptors: std::collections::BTreeMap::new(),
            events_streams: std::collections::BTreeMap::new(),
        }
    }
}

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        // The entry emits `web/api/attach` once the listener is bound, so this
        // artifact registers its `/api` prefix seat on a live route table.
        "listen": { fr_wire::services::WEB_API_ATTACH_EVENT: EVENT_API_ATTACH },
    })
    .to_string()
}

/// The shell state.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (kept for the W1-d dispatch bridge).
    pub host: Option<HostExports>,
    /// The gate state behind one mutex (the frame round trip is atomic).
    gateway: Mutex<Gateway>,
    /// The inbox budget the mux table enforces (from the gateway row config).
    inbox_bytes: usize,
    /// The heartbeat interval the carrier pings at (from the gateway row config).
    heartbeat_ms: u64,
}

impl ShellState {
    /// A fresh shell.
    #[must_use]
    pub fn new(host: Option<HostExports>, inbox_bytes: usize, heartbeat_ms: u64) -> Self {
        Self {
            host,
            gateway: Mutex::new(Gateway::new(inbox_bytes)),
            inbox_bytes,
            heartbeat_ms,
        }
    }

    fn gateway(&self) -> std::sync::MutexGuard<'_, Gateway> {
        self.gateway
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => describe(),
        METHOD_MUX_FRAME => mux_frame(state, payload),
        METHOD_REGISTER_ENDPOINT => register_endpoint(state, payload),
        METHOD_REGISTER_EVENTS => register_events(state, payload),
        METHOD_BROADCAST_EVENT => broadcast_event(state, payload),
        METHOD_EVENT_RESULT => event_result(state, payload),
        METHOD_HAS_LIVE_CLIENT => has_live_client(state),
        METHOD_MUX_CLOSE => mux_close(state, payload),
        METHOD_MUX_CONFIG => mux_config(state),
        METHOD_RPC_DISPATCH => rpc_dispatch(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// Serves one `/api` unary RPC request through the seat (REQ-FR-WEB-RPC).
///
/// The descriptor lookup reads the gateway's registered descriptors, the
/// decider is the real `remoteAccess` service, the caller is the `webApi`
/// aggregate adapter, and the reader is the descriptor-declared face — all over
/// the one copied vtable.
fn rpc_dispatch(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: fr_wire::web::RouteRequest =
        serde_json::from_slice(payload).map_err(|error| format!("rpc dispatch decode: {error}"))?;
    let reply = {
        let gateway = state.gateway();
        let lookup = |namespace: &str, method: &str| {
            gateway
                .descriptors
                .get(&fr_wire::web_rpc::endpoint_name(namespace, method))
                .cloned()
        };
        let host = state.host.ok_or("rpc dispatch: no host vtable copied")?;
        let decider = WireDecider { host: Vtable(host) };
        let caller = WireRpcCaller { host: Vtable(host) };
        let reader = WireResourceReader { host: Vtable(host) };
        let seat = Seat {
            descriptors: &lookup,
            decider: &decider,
            caller: &caller,
            reader: &reader,
        };
        rpc::serve(&seat, &request)
    };
    let SeatOutcome::Reply(reply) = reply;
    serde_json::to_vec(&reply).map_err(|error| format!("rpc dispatch reply encode: {error}"))
}

fn describe() -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "name": PLUGIN_NAME,
        "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
        "abiVersion": ABI_VERSION,
    }))
    .map_err(|error| format!("describe encode: {error}"))
}

/// One `mux-frame` payload.
#[derive(Deserialize)]
struct FramePayload {
    text: String,
    /// The whole text frame's UTF-8 length (the carrier measures it).
    #[serde(default)]
    bytes: Option<usize>,
}

/// One `mux-frame` reply (the downlink frames + an optional close).
fn mux_frame(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: FramePayload =
        serde_json::from_slice(payload).map_err(|error| format!("mux frame decode: {error}"))?;
    let bytes = document.bytes.unwrap_or(document.text.len());

    // The `$events` open routes before the mux table (its uplink is dropped).
    if let Ok(ClientFrame::Open {
        stream_id,
        endpoint,
        payload,
    }) = parse_client_frame(&document.text)
        && endpoint == crate::frames::EVENTS_ENDPOINT
    {
        return open_events(state, &stream_id, &payload);
    }

    let frame = match parse_client_frame(&document.text) {
        Ok(frame) => frame,
        Err(_message) => {
            // Any malformed/malformed-open frame closes the socket 1008.
            return encode_mux_reply(MuxReply {
                downlinks: Vec::new(),
                close: Some(crate::frames::CloseInstruction {
                    code: crate::frames::CLOSE_INVALID,
                    reason: crate::frames::REASON_INVALID.to_owned(),
                }),
            });
        }
    };
    let outcome = state.gateway().mux.feed(&frame, bytes)?;
    encode_mux_reply(MuxReply {
        downlinks: outcome.downlinks,
        close: outcome.close,
    })
}

/// Opens one `$events` generation and answers the ready frame plus any replayed
/// waterfall frames. The gateway lock is scoped to this function body, so the
/// caller's early return releases it first.
fn open_events(state: &ShellState, stream_id: &str, payload: &Value) -> Result<Vec<u8>, String> {
    let mut gateway = state.gateway();
    let reply = match gateway
        .hub
        .open("browser", crate::events::INTERACTIONS_ANSWER, payload)
    {
        Ok((ready, mut frames)) => {
            gateway
                .events_streams
                .insert(stream_id.to_owned(), ready.client_id.clone());
            let mut downlinks = Vec::with_capacity(frames.len() + 1);
            downlinks.push(ServerFrame::Ready {
                stream_id: ready.client_id.clone(),
                ready,
            });
            downlinks.append(&mut frames);
            MuxReply {
                downlinks,
                close: None,
            }
        }
        Err(error) => error_frame_reply(stream_id, error.code(), &format!("{error:?}")),
    };
    drop(gateway);
    encode_mux_reply(reply)
}

/// One mux reply (the downlinks + optional close).
#[derive(Debug)]
struct MuxReply {
    downlinks: Vec<ServerFrame>,
    close: Option<crate::frames::CloseInstruction>,
}

/// An error-frame reply for one `$events` open that failed a gate.
fn error_frame_reply(stream_id: &str, code: &str, message: &str) -> MuxReply {
    MuxReply {
        downlinks: vec![ServerFrame::Error {
            stream_id: stream_id.to_owned(),
            error: crate::frames::RemoteStreamFailure {
                code: code.to_owned(),
                message: message.to_owned(),
                details: json!({}),
            },
        }],
        close: None,
    }
}

/// Serializes one mux reply.
fn encode_mux_reply(reply: MuxReply) -> Result<Vec<u8>, String> {
    let mut downlinks = Vec::with_capacity(reply.downlinks.len());
    for frame in &reply.downlinks {
        downlinks.push(Value::String(frame.to_text()?));
    }
    let close = reply
        .close
        .map(|close| json!({ "code": close.code, "reason": close.reason }));
    serde_json::to_vec(&json!({ "downlinks": downlinks, "close": close }))
        .map_err(|error| format!("mux reply encode: {error}"))
}

fn register_endpoint(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let descriptor: EndpointDescriptor = serde_json::from_slice(payload)
        .map_err(|error| format!("endpoint descriptor decode: {error}"))?;
    // Building every schema once proves the descriptor converts (an unknown
    // wire kind fails here, at registration).
    for parameter in &descriptor.parameters {
        parameter.schema.to_schema()?;
    }
    let action = crate::schema_gate::endpoint_action(&descriptor);
    {
        let mut gateway = state.gateway();
        // A duplicate registration is an activation error, never a silent
        // overwrite (two adapters claiming one endpoint is a wiring bug).
        if gateway.descriptors.contains_key(&action) {
            return Err(format!(
                "endpoint {action} is already registered (a duplicate registration is an activation error)"
            ));
        }
        gateway.descriptors.insert(action.clone(), descriptor);
    }
    serde_json::to_vec(&json!({ "registered": action }))
        .map_err(|error| format!("endpoint reply encode: {error}"))
}

/// One event-source registration payload.
#[derive(Deserialize)]
struct EventsSourcePayload {
    /// The host home used to abbreviate display paths.
    home: String,
}

fn register_events(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: EventsSourcePayload = serde_json::from_slice(payload)
        .map_err(|error| format!("events source decode: {error}"))?;
    state.gateway().hub.register_source(&document.home);
    serde_json::to_vec(&json!({ "registered": true }))
        .map_err(|error| format!("events reply encode: {error}"))
}

/// One event-broadcast payload.
#[derive(Deserialize)]
struct BroadcastPayload {
    event: String,
    #[serde(default)]
    args: Vec<Value>,
    /// The optional reader endpoint that names the event's resource.
    #[serde(default)]
    resources: Option<ReaderRef>,
}

/// A decider stand-in for W1-c: the gateway answers the owner itself and
/// refuses any non-owner ask fail-closed until the W1-d dispatch bridge wires
/// the real `remoteAccess` service. It never fabricates an allow.
struct OwnerOnlyDecider;

impl Decider for OwnerOnlyDecider {
    fn decide(&self, _request: &DecideRequest) -> Result<PolicyDecision, String> {
        Err("remoteAccess is not wired until the W1-d dispatch bridge".to_owned())
    }
}

fn broadcast_event(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: BroadcastPayload =
        serde_json::from_slice(payload).map_err(|error| format!("broadcast decode: {error}"))?;
    let gateway = state.gateway();
    // W1-c has no live business policy yet: resolve the event's resources
    // through its declared reader (or global) and decide per answering peer.
    let resources = document.resources.as_ref().map_or_else(
        // The reader call lands with the W1-d dispatch bridge; an unresolvable
        // reader is `resource-invalid` here.
        || ResourceResolution::Resolved(vec![Resource::global()]),
        |_reader| ResourceResolution::Invalid,
    );
    let principal = Principal::owner();
    // W1-c carries no live Peer yet: the owner always passes, so the broadcast
    // decision uses the owner principal against a decider that only ever sees
    // the owner (reachable only through the W1-d dispatch bridge with a real
    // remoteAccess service). The decider refuses non-owner asks fail-closed.
    match decide_event(&OwnerOnlyDecider, &principal, &document.event, &resources) {
        AccessOutcome::Allow => {
            let frame = EventFrame::Emit {
                event: document.event,
                args: document.args,
            };
            let stream_ids = gateway.hub.answering_generations();
            let mut downlinks: Vec<ServerFrame> = Vec::new();
            for stream_id in stream_ids {
                downlinks.push(ServerFrame::Event {
                    stream_id,
                    frame: frame.clone(),
                });
            }
            drop(gateway);
            encode_mux_reply(MuxReply {
                downlinks,
                close: None,
            })
        }
        AccessOutcome::Denied { .. } | AccessOutcome::ResourceInvalid => {
            encode_mux_reply(MuxReply {
                downlinks: Vec::new(),
                close: None,
            })
        }
    }
}

/// One `$events/result` payload.
#[derive(Deserialize)]
struct EventResultPayload {
    /// The owner principal marker (W1-d carries the real Peer principal).
    #[serde(default)]
    owner: bool,
    /// The interaction mode (W1-d carries the real Peer scope).
    #[serde(default = "default_answer")]
    interactions: String,
    /// The raw `$events/result` body (`{clientId,eventId,outcome}`).
    result: Value,
}

fn default_answer() -> String {
    crate::events::INTERACTIONS_ANSWER.to_owned()
}

fn event_result(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: EventResultPayload =
        serde_json::from_slice(payload).map_err(|error| format!("event result decode: {error}"))?;
    let parsed = parse_event_result(&document.result)?;
    let mut gateway = state.gateway();
    match gateway
        .hub
        .receive_result("browser", &document.interactions, document.owner, &parsed)
    {
        Ok(frames) => {
            let downlinks = frames
                .into_iter()
                .map(|(stream_id, frame)| ServerFrame::Event { stream_id, frame })
                .collect();
            encode_mux_reply(MuxReply {
                downlinks,
                close: None,
            })
        }
        Err(error) => {
            let reply = error_frame_reply(&parsed.client_id, error.code(), &format!("{error:?}"));
            encode_mux_reply(reply)
        }
    }
}

/// One `mux-close` payload: the `$events` stream ids the ended socket opened.
#[derive(Deserialize)]
struct MuxClosePayload {
    #[serde(default, rename = "streamIds")]
    stream_ids: Vec<String>,
}

/// Closes every `$events` generation one ended mux socket opened, settling its
/// pending waterfalls (a closed socket must never leave them behind).
fn mux_close(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: MuxClosePayload =
        serde_json::from_slice(payload).map_err(|error| format!("mux close decode: {error}"))?;
    let mut gateway = state.gateway();
    let mut closed = 0_usize;
    for stream_id in &document.stream_ids {
        // A plain mux stream settles out of the table.
        gateway.mux.settle(stream_id);
        closed += 1;
        // A `$events` stream also closes its generation (settling pending
        // waterfalls).
        if let Some(client_id) = gateway.events_streams.remove(stream_id) {
            closed += gateway.hub.close(&client_id).len();
        }
    }
    drop(gateway);
    serde_json::to_vec(&json!({ "closed": closed }))
        .map_err(|error| format!("mux close reply encode: {error}"))
}

/// The mux transport tuning the carrier arms its socket from.
fn mux_config(state: &ShellState) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "heartbeatIntervalMs": state.heartbeat_ms,
        "streamInboxBytes": state.inbox_bytes,
    }))
    .map_err(|error| format!("mux config reply encode: {error}"))
}

fn has_live_client(state: &ShellState) -> Result<Vec<u8>, String> {
    let live = state.gateway().hub.has_live_client();
    serde_json::to_vec(&json!({ "live": live }))
        .map_err(|error| format!("has-live-client reply encode: {error}"))
}

/// Serializes one denied outcome's details (the W1-d dispatch bridge reads this
/// helper; a test pins its shape).
#[must_use]
pub fn denied_reply(action: &str, reason: &str) -> Value {
    denied_details(action, reason)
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
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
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
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    let (inbox_bytes, heartbeat_ms) = read_gateway_config(config, config_len);
    Box::into_raw(Box::new(ShellState::new(host, inbox_bytes, heartbeat_ms)))
        .cast::<std::ffi::c_void>()
}

/// The default heartbeat interval (verbatim 2000ms) when the row omits it.
pub const DEFAULT_HEARTBEAT_INTERVAL_MS: u64 = 2_000;

/// Reads `stream-inbox-bytes` and `websocket-heartbeat-interval-ms` from the setup
/// config (defaults 262144 / 2000).
fn read_gateway_config(config: *const u8, config_len: usize) -> (usize, u64) {
    let defaults = (DEFAULT_STREAM_INBOX_BYTES, DEFAULT_HEARTBEAT_INTERVAL_MS);
    if config.is_null() || config_len == 0 {
        return defaults;
    }
    // SAFETY: the loader-owned config buffer is valid for `setup`.
    let bytes = unsafe { std::slice::from_raw_parts(config, config_len) };
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return defaults;
    };
    let inbox = value
        .get("stream-inbox-bytes")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(DEFAULT_STREAM_INBOX_BYTES);
    let heartbeat = value
        .get("websocket-heartbeat-interval-ms")
        .and_then(Value::as_u64)
        .filter(|ms| *ms > 0)
        .unwrap_or(DEFAULT_HEARTBEAT_INTERVAL_MS);
    (inbox, heartbeat)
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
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

unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || event != EVENT_API_ATTACH {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    match register_api_seat(state) {
        Ok(()) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(br#"{"registered":true}"#, out, cap, out_len) };
            STATUS_OK
        }
        Err(error) => {
            // The dylib ABI carries no refusal text (the fr-web-api attach
            // precedent): the reason must reach stderr.
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "{PLUGIN_NAME}: /api seat attach failed: {error}"
            );
            let body = json!({ "error": error }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

/// Registers the `/api` prefix seat on the carrier's `webServer` (the
/// `web/api/attach` moment: the listener is bound and the route table is live).
///
/// # Errors
///
/// A missing vtable or a refused registration.
fn register_api_seat(state: &ShellState) -> Result<(), String> {
    let host = state
        .host
        .ok_or("gateway /api seat: no host vtable copied")?;
    // The carrier (`fr-web`, the `webServer` owner) dispatches every `/api`
    // request that no exact route claims to this seat's handler endpoint, so it
    // must be authorized to `require` the `typertGateway` face. A grant flows
    // from the provider (this row owns `typertGateway`) to the consumer, and it
    // must land before the route is registered so the first request sees it.
    let granted = fr_wire::services::typert_gateway::SERVICE_NAME;
    let target = fr_wire::services::web_server::SERVICE_NAME;
    // SAFETY: the copied vtable is live until teardown; both names are read-only
    // for the call.
    let status = unsafe {
        (host.grant)(
            host.host_handle,
            target.as_ptr(),
            target.len(),
            granted.as_ptr(),
            granted.len(),
        )
    };
    if status != dougong_abi::STATUS_OK {
        return Err(format!(
            "grant {granted} to {target} failed with host status {status}"
        ));
    }
    let request = json!({
        "kind": "prefix",
        "path": crate::rpc::API_PREFIX,
        "handler": { "service": PROVIDED_SERVICES[0], "method": METHOD_RPC_DISPATCH },
        "bodyMode": "buffered",
    });
    let bytes =
        serde_json::to_vec(&request).map_err(|error| format!("register-route encode: {error}"))?;
    crate::wire_faces::require(
        &host,
        fr_wire::services::web_server::SERVICE_NAME,
        fr_wire::services::web_server::METHOD_REGISTER_ROUTE,
        &bytes,
    )?;
    Ok(())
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
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the `fr-web-gateway` dylib artifact.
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

#[cfg(test)]
mod tests {
    use super::{
        INJECTED_SERVICES, METHOD_EVENT_RESULT, METHOD_HAS_LIVE_CLIENT, METHOD_MUX_CLOSE,
        METHOD_MUX_FRAME, METHOD_REGISTER_ENDPOINT, METHOD_REGISTER_EVENTS, PLUGIN_NAME,
        PROVIDED_SERVICES, ShellState, descriptor_json, dispatch,
    };
    use crate::mux::DEFAULT_STREAM_INBOX_BYTES;
    use serde_json::Value;

    fn state() -> ShellState {
        ShellState::new(
            None,
            DEFAULT_STREAM_INBOX_BYTES,
            super::DEFAULT_HEARTBEAT_INTERVAL_MS,
        )
    }

    fn frame_reply(reply: &[u8]) -> Value {
        serde_json::from_slice(reply).expect("mux reply JSON")
    }

    #[test]
    fn descriptor_static_edges_and_unknown_methods() {
        let value: Value = serde_json::from_str(&descriptor_json()).expect("descriptor JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
        let error = dispatch(&state(), 999, b"").expect_err("unknown method");
        assert!(error.contains("unknown"), "{error}");
    }

    #[test]
    fn a_malformed_frame_closes_1008() {
        let payload = serde_json::json!({ "text": "not json" }).to_string();
        let reply = dispatch(&state(), METHOD_MUX_FRAME, payload.as_bytes()).expect("reply");
        let value = frame_reply(&reply);
        assert_eq!(value["close"]["code"], 1008);
        assert_eq!(value["close"]["reason"], "invalid Remote stream request");
        assert_eq!(value["downlinks"].as_array().expect("array").len(), 0);
    }

    #[test]
    fn open_then_duplicate_open_closes() {
        let state = state();
        let open = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"s1\",\"endpoint\":\"session.follow\",\"payload\":{}}",
            "bytes": 60
        })
        .to_string();
        let reply = dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("open");
        assert!(frame_reply(&reply)["close"].is_null());
        let reply = dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("dup open");
        assert_eq!(frame_reply(&reply)["close"]["code"], 1008);
    }

    #[test]
    fn descriptor_registration_rejects_an_unknown_wire_kind() {
        let payload = serde_json::json!({
            "namespace": "session",
            "method": "list",
            "parameters": [{"wire": "x", "required": true, "schema": {"kind": "date"}}]
        })
        .to_string();
        dispatch(&state(), METHOD_REGISTER_ENDPOINT, payload.as_bytes())
            .expect_err("unknown wire kind");
    }

    #[test]
    fn duplicate_descriptor_registration_fails() {
        let state = state();
        let payload = serde_json::json!({
            "namespace": "session",
            "method": "list",
            "mode": "unary",
            "parameters": []
        })
        .to_string();
        dispatch(&state, METHOD_REGISTER_ENDPOINT, payload.as_bytes()).expect("first registration");
        let error = dispatch(&state, METHOD_REGISTER_ENDPOINT, payload.as_bytes())
            .expect_err("a duplicate registration is an activation error");
        assert!(error.contains("already registered"), "{error}");
        // The first descriptor survives: the registry still holds exactly the
        // one `session/list` key after the refused duplicate.
        assert_eq!(state.gateway().descriptors.len(), 1);
        assert!(state.gateway().descriptors.contains_key("session/list"));
    }

    #[test]
    fn events_open_yields_ready_before_events() {
        let state = state();
        let source = serde_json::json!({ "home": "/home/user" }).to_string();
        dispatch(&state, METHOD_REGISTER_EVENTS, source.as_bytes()).expect("source");
        let open = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"$e\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}",
            "bytes": 80
        })
        .to_string();
        let reply = dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("open");
        let value = frame_reply(&reply);
        let downlinks = value["downlinks"].as_array().expect("array");
        assert_eq!(downlinks.len(), 1);
        // The ready frame rides the mux `item` envelope (dsh stream-server.ts:251).
        let item: Value =
            serde_json::from_str(downlinks[0].as_str().expect("text")).expect("item JSON");
        assert_eq!(item["type"], "item");
        // The item's streamId is the event generation id the ready frame names.
        assert_ne!(item["streamId"].as_str().expect("id").len(), 0);
        let ready = &item["value"];
        assert_eq!(ready["type"], "ready");
        assert_eq!(ready["host"]["home"], "/home/user");
        assert_ne!(ready["clientId"].as_str().expect("id").len(), 0);

        // hasLiveClient now reports true.
        let reply = dispatch(&state, METHOD_HAS_LIVE_CLIENT, b"").expect("live");
        let value: Value = serde_json::from_slice(&reply).expect("live JSON");
        assert_eq!(value["live"], true);
    }

    #[test]
    fn events_open_with_a_bad_payload_is_arguments_invalid() {
        let state = state();
        let source = serde_json::json!({ "home": "/h" }).to_string();
        dispatch(&state, METHOD_REGISTER_EVENTS, source.as_bytes()).expect("source");
        let open = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"$e\",\"endpoint\":\"$events\",\"payload\":{\"args\":{\"x\":1}}}"
        })
        .to_string();
        let reply = dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("reply");
        let value = frame_reply(&reply);
        let error_text = value["downlinks"][0].as_str().expect("text");
        let frame: Value = serde_json::from_str(error_text).expect("error frame");
        assert_eq!(frame["error"]["code"], "gateway/arguments-invalid");
    }

    #[test]
    fn mux_close_settles_the_generations_a_socket_opened() {
        // A pending waterfall delivered to the socket's $events generation is
        // settled (removed from the pending table) when the socket closes.
        let state = state();
        let source = serde_json::json!({ "home": "/h" }).to_string();
        dispatch(&state, METHOD_REGISTER_EVENTS, source.as_bytes()).expect("source");
        let open = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"$e\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}"
        })
        .to_string();
        dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("open");
        // Start a waterfall (the W1-d bridge drives this in production; the
        // registry method is the same one it calls).
        let pending_before = {
            let mut gateway = state.gateway();
            gateway
                .hub
                .start_waterfall("approval/request", "a1", &serde_json::json!({}));
            gateway.hub.pending_count()
        };
        assert_eq!(pending_before, 1);
        // The socket ends: its generation closes and the pending waterfall is
        // settled.
        let close = serde_json::json!({ "streamIds": ["$e"] }).to_string();
        dispatch(&state, METHOD_MUX_CLOSE, close.as_bytes()).expect("close");
        let (pending_after, generation_present) = {
            let gateway = state.gateway();
            (
                gateway.hub.pending_count(),
                gateway.events_streams.contains_key("$e"),
            )
        };
        assert_eq!(pending_after, 0, "pending settled");
        assert!(!generation_present, "generation closed");
    }

    #[test]
    fn mux_close_settles_the_plain_streams_a_socket_opened() {
        // A plain mux stream leaves the table when its socket closes, so a
        // later connection reusing the id is not mistaken for a duplicate open.
        let state = state();
        let open = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"s1\",\"endpoint\":\"session.follow\",\"payload\":{}}",
            "bytes": 64
        })
        .to_string();
        dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("open");
        assert!(state.gateway().mux.is_live("s1"));
        let close = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        dispatch(&state, METHOD_MUX_CLOSE, close.as_bytes()).expect("close");
        assert!(
            !state.gateway().mux.is_live("s1"),
            "closed socket's stream settled"
        );
        // A new open on the same id is accepted (no stale duplicate).
        let reply = dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("reopen");
        assert!(frame_reply(&reply)["close"].is_null());
    }

    #[test]
    fn mux_close_of_an_unknown_socket_is_a_no_op() {
        let state = state();
        let close = serde_json::json!({ "streamIds": ["never-opened"] }).to_string();
        dispatch(&state, METHOD_MUX_CLOSE, close.as_bytes()).expect("no-op close");
    }

    #[test]
    fn event_result_with_a_malformed_outcome_fails_input_invalid() {
        let state = state();
        let payload = serde_json::json!({
            "owner": true,
            "result": {"clientId": "c1", "eventId": "e1", "outcome": {"kind": "bogus"}}
        })
        .to_string();
        dispatch(&state, METHOD_EVENT_RESULT, payload.as_bytes()).expect_err("malformed outcome");
    }
}
