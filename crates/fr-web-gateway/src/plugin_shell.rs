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
/// Method selector: drain the queued downlink frames of the caller's live streams
/// (REQ-FR-WEB-SESSION-STREAM-2).
pub const METHOD_MUX_POLL: u32 = fr_wire::services::typert_gateway::METHOD_MUX_POLL;

/// The `web/api/attach` listener id the descriptor binds.
const EVENT_API_ATTACH: u32 = 1;
/// The `session/event` listener id (the durable tail of every follower).
const EVENT_SESSION_EVENT: u32 = 2;
/// The `session/created` listener id (the constructor seed replay).
const EVENT_SESSION_CREATED: u32 = 3;
/// The `session/disposed` listener id (ends the followers and clears the fold).
const EVENT_SESSION_DISPOSED: u32 = 4;
/// The `agent/assistant-stream` listener id (the process-local presentation fold).
const EVENT_ASSISTANT_STREAM: u32 = 5;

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
    /// The per-stream downlink queues plus the assistant fold
    /// (REQ-FR-WEB-SESSION-STREAM-2/4).
    streams: crate::streams::StreamTable,
}

impl Gateway {
    fn new(inbox_bytes: usize) -> Self {
        Self {
            mux: MuxState::new(inbox_bytes),
            hub: EventHub::default(),
            descriptors: std::collections::BTreeMap::new(),
            events_streams: std::collections::BTreeMap::new(),
            streams: crate::streams::StreamTable::new(),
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
        // artifact registers its `/api` prefix seat on a live route table. The
        // four stream listeners carry a stream endpoint's live tail: the durable
        // `session/*` events, the assistant presentation fold, and the disposal
        // edge that ends the followers (REQ-FR-WEB-SESSION-STREAM-5).
        "listen": {
            fr_wire::services::WEB_API_ATTACH_EVENT: EVENT_API_ATTACH,
            fr_wire::services::events::EVENT_SESSION: EVENT_SESSION_EVENT,
            fr_wire::services::events::EVENT_SESSION_CREATED: EVENT_SESSION_CREATED,
            "session/disposed": EVENT_SESSION_DISPOSED,
            "agent/assistant-stream": EVENT_ASSISTANT_STREAM,
        },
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
        METHOD_MUX_POLL => mux_poll(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// Drains the queued downlink frames of the caller's live streams
/// (REQ-FR-WEB-SESSION-STREAM-2): the carrier polls this once per received frame
/// and once per short tick while any of its streams is live, so a stream frame
/// reaches the socket without a client uplink.
fn mux_poll(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("mux-poll decode: {error}"))?;
    let ids: Vec<String> = document
        .get("streamIds")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let outcome = state.gateway().streams.poll(&ids);
    serde_json::to_vec(&json!({
        "downlinks": outcome.downlinks,
        "closed": outcome.closed,
    }))
    .map_err(|error| format!("mux-poll reply encode: {error}"))
}

/// Opens one stream endpoint on the mux (REQ-FR-WEB-SESSION-STREAM-3): prepares
/// the call through the same validation + access path the unary seat runs, then
/// asks the adapter (`webApi#stream-open`) for the opening frames and the
/// live-tail subscription. Answers `true` when the stream was opened (its frames
/// are queued for the next poll) and `false` when the endpoint is not a stream
/// endpoint (the caller then feeds the frame to the plain mux table).
///
/// # Errors
///
/// A malformed frame payload is a transport failure (the socket ends).
fn open_stream_endpoint(
    state: &ShellState,
    stream_id: &str,
    endpoint: &str,
    frame_payload: &Value,
    peer: Option<&Value>,
) -> Result<bool, String> {
    // Only a registered stream endpoint takes this path; every other open flows
    // through the plain mux table (which rejects an unknown stream).
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(endpoint).unwrap_or_default();
    let descriptor = {
        let gateway = state.gateway();
        gateway
            .descriptors
            .get(&fr_wire::web_rpc::endpoint_name(namespace, method))
            .cloned()
    };
    let Some(descriptor) = descriptor else {
        return Ok(false);
    };
    if descriptor.mode != crate::schema_gate::Mode::Stream {
        return Ok(false);
    }
    let host = state.host.ok_or("stream open: no host vtable copied")?;
    // The frame's `payload` is the adapter call shape `{args}`; the exact named
    // args gate strips it to the descriptor's declared keys.
    let args = frame_payload
        .get("args")
        .cloned()
        .ok_or_else(|| "stream open: the frame payload carries no args".to_owned())?;
    // The peer is the carrier's outer frame identity, never the browser's inner
    // payload (a client could otherwise claim `principal:"owner"`). A socket the
    // carrier admitted no peer on is refused `gateway/peer-disposed` — the same
    // fail-closed arm the unary seat runs — never the owner's authority and never
    // a policy question about an unauthenticated caller.
    let Some(peer) = peer else {
        state.gateway().streams.fail(
            stream_id,
            fr_wire::web_rpc::CODE_PEER_DISPOSED,
            "the request carries no admitted Peer",
            json!({ "endpoint": endpoint }),
        );
        return Ok(true);
    };
    let principal = stream_principal(peer);
    let validated = match prepare(state, host, endpoint, &principal, &args) {
        Ok(validated) => validated,
        Err(error) => {
            // Scope the gate so the temporary guard drops before the return.
            {
                let mut gateway = state.gateway();
                gateway
                    .streams
                    .fail(stream_id, &error.code, &error.message, error.details);
            }
            return Ok(true);
        }
    };
    let document = ask_adapter(host, endpoint, stream_id, &validated, &principal);
    let mut gateway = state.gateway();
    let document = match document {
        Ok(document) => document,
        Err(error) => {
            gateway
                .streams
                .fail(stream_id, &error.code, &error.message, error.details);
            drop(gateway);
            return Ok(true);
        }
    };
    // A refused open carries `{error}`; otherwise it carries the frames + the
    // live-tail subscription.
    if let Some(error) = document.get("error").filter(|value| value.is_object()) {
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL);
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("stream open refused");
        let details = error.get("details").cloned().unwrap_or(Value::Null);
        gateway.streams.fail(stream_id, code, message, details);
        return Ok(true);
    }
    let frames = document
        .get("frames")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let follow =
        match crate::streams::Follow::from_value(document.get("follow").unwrap_or(&Value::Null)) {
            Ok(follow) => follow,
            Err(error) => {
                gateway.streams.fail(
                    stream_id,
                    fr_wire::web_rpc::CODE_INTERNAL,
                    &error,
                    json!({ "endpoint": endpoint }),
                );
                return Ok(true);
            }
        };
    // The assistant cut is the session's fold ordinal at open time: the baseline
    // (which the adapter reported it would fold) already expresses every frame up
    // to the cut, so only later frames are forwarded.
    let assistant_cut = follow.as_ref().map_or(0, |follow| {
        gateway.streams.assistant_ordinal(&follow.session_id)
    });
    gateway
        .streams
        .open(stream_id, frames, follow, assistant_cut);
    drop(gateway);
    Ok(true)
}

/// Prepares one stream open through the shared validation + access path (the same
/// fixed order the unary seat runs).
fn prepare(
    state: &ShellState,
    host: HostExports,
    endpoint: &str,
    principal: &Principal,
    args: &Value,
) -> Result<Value, crate::rpc::Refusal> {
    // Snapshot the descriptor registry, then drop the gateway lock BEFORE the
    // access decision: `remoteAccess#decide` is an outbound `require`, and a
    // dougong dylib call must never run under the shared gateway mutex (it can
    // re-enter this activation and would stall every other connection's poll).
    let descriptors: std::collections::BTreeMap<String, EndpointDescriptor> = {
        let gateway = state.gateway();
        gateway.descriptors.clone()
    };
    let lookup = |namespace: &str, method: &str| {
        descriptors
            .get(&fr_wire::web_rpc::endpoint_name(namespace, method))
            .cloned()
    };
    let decider = WireDecider { host: Vtable(host) };
    let caller = WireRpcCaller { host: Vtable(host) };
    let reader = WireResourceReader { host: Vtable(host) };
    let seat = Seat {
        descriptors: &lookup,
        decider: &decider,
        caller: &caller,
        reader: &reader,
    };
    rpc::prepare_stream_open(&seat, endpoint, principal, args).into_ready()
}

/// Asks the adapter for a stream's opening frames + live-tail subscription,
/// mapping a transport failure or a malformed document onto the stream's error.
fn ask_adapter(
    host: HostExports,
    endpoint: &str,
    stream_id: &str,
    args: &Value,
    principal: &Principal,
) -> Result<Value, crate::rpc::Refusal> {
    let request = serde_json::to_vec(&json!({
        "endpoint": endpoint,
        "args": args,
        "principal": principal,
        "rpcId": stream_id,
    }))
    .map_err(|error| crate::rpc::Refusal {
        code: fr_wire::web_rpc::CODE_INTERNAL.to_owned(),
        message: format!("stream open request encode: {error}"),
        details: json!({ "endpoint": endpoint }),
    })?;
    let reply = crate::wire_faces::require(
        &host,
        fr_wire::services::web_api::SERVICE_NAME,
        fr_wire::services::web_api::METHOD_STREAM_OPEN,
        &request,
    )
    .map_err(|error| crate::rpc::Refusal {
        code: fr_wire::web_rpc::CODE_SERVICE_UNAVAILABLE.to_owned(),
        message: format!("the aggregate adapter is unavailable: {error}"),
        details: json!({ "endpoint": endpoint }),
    })?;
    serde_json::from_slice::<Value>(&reply).map_err(|_error| crate::rpc::Refusal {
        code: fr_wire::web_rpc::CODE_INTERNAL.to_owned(),
        message: "the aggregate adapter replied a malformed stream-open document".to_owned(),
        details: json!({ "endpoint": endpoint }),
    })
}

/// The principal from the carrier-attached Peer (`{principal, id, interactions}`).
///
/// The caller has already refused a missing peer `gateway/peer-disposed`, so this
/// only classifies a present one: `owner` is the owner, any other kind is the
/// `other` principal the access decision judges (never fabricated as owner).
fn stream_principal(peer: &Value) -> Principal {
    let kind = peer
        .get("principal")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if kind == "owner" {
        return Principal::owner();
    }
    let id = peer.get("id").and_then(Value::as_str).unwrap_or_default();
    Principal::other(kind, id)
}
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
    /// The admitted Peer the carrier attached to this socket (the stream open's
    /// access identity; `None` on a carrier that admitted nobody).
    #[serde(default)]
    peer: Option<Value>,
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

    // An `open` of a stream endpoint is validated and opened through the adapter
    // before it joins the mux table: a stream endpoint's opening frames and its
    // live-tail subscription are the adapter's answer (REQ-FR-WEB-SESSION-STREAM-3),
    // not something the frame table invents.
    if let Ok(ClientFrame::Open {
        stream_id,
        endpoint,
        payload,
    }) = parse_client_frame(&document.text)
        && open_stream_endpoint(
            state,
            &stream_id,
            &endpoint,
            &payload,
            document.peer.as_ref(),
        )?
    {
        // The opening frames were queued; the carrier's next poll writes them.
        return encode_mux_reply(MuxReply {
            downlinks: Vec::new(),
            close: None,
        });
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
    let outcome = {
        let mut gateway = state.gateway();
        // A stream-endpoint stream lives in the StreamTable, not the mux table, so
        // a client's `cancel`/`end` for it must drop that queue too (otherwise the
        // follower keeps receiving frames after the client cancelled).
        if matches!(frame, ClientFrame::Cancel { .. } | ClientFrame::End { .. }) {
            gateway.streams.cancel(frame.stream_id());
        }
        gateway.mux.feed(&frame, bytes)?
    };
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
        // A stream endpoint's downlink queue is dropped with the socket
        // (REQ-FR-WEB-SESSION-STREAM-2: no stream outlives the socket).
        gateway.streams.cancel(stream_id);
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
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    match event {
        EVENT_API_ATTACH => match register_api_seat(state) {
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
        },
        // A stream endpoint's live tail rides the bus events the descriptor
        // listens for (REQ-FR-WEB-SESSION-STREAM-5). A malformed payload is a
        // warning-only diagnostic: one bad event must not end the activation.
        EVENT_SESSION_EVENT
        | EVENT_SESSION_CREATED
        | EVENT_SESSION_DISPOSED
        | EVENT_ASSISTANT_STREAM => {
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            let reply = stream_event(state, event, &payload);
            match reply {
                Ok(text) => {
                    // SAFETY: host buffer contract.
                    let _ = unsafe { write_out(text.as_bytes(), out, cap, out_len) };
                    STATUS_OK
                }
                Err(error) => {
                    use std::io::Write as _;
                    let _ = writeln!(std::io::stderr(), "{PLUGIN_NAME}: stream event: {error}");
                    STATUS_FAILED
                }
            }
        }
        _ => STATUS_FAILED,
    }
}

/// Folds one bus event into the stream table (REQ-FR-WEB-SESSION-STREAM-4/5).
fn stream_event(state: &ShellState, event: u32, payload: &Value) -> Result<String, String> {
    let mut gateway = state.gateway();
    let reply = match event {
        EVENT_SESSION_EVENT => {
            let session_id = payload
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let event = payload.get("event").cloned().unwrap_or(Value::Null);
            gateway.streams.deliver_event(session_id, &event);
            json!({ "delivered": true })
        }
        EVENT_SESSION_CREATED => {
            let session_id = payload
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let suffix = payload
                .get("events")
                .or_else(|| payload.get("suffix"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            gateway.streams.deliver_created(session_id, &suffix);
            json!({ "delivered": true })
        }
        EVENT_SESSION_DISPOSED => {
            let session_id = payload
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            gateway.streams.dispose_session(session_id);
            json!({ "delivered": true })
        }
        EVENT_ASSISTANT_STREAM => {
            let session_id = payload
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let frames = payload
                .get("frames")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            // The `startedAfterSeq` cursor for a `start` is the session's last
            // committed seq at observation (dsh `cursorBeforeNext(agent.session.seq)`);
            // the gateway tracks it from `session/event`.
            let cursor = gateway.streams.last_seq(session_id);
            gateway
                .streams
                .accept_assistant(session_id, &frames, cursor);
            json!({ "delivered": true })
        }
        _ => json!({ "delivered": false }),
    };
    drop(gateway);
    serde_json::to_string(&reply).map_err(|error| format!("stream event reply encode: {error}"))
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

    // ---- stream endpoint fixtures ------------------------------------

    /// A host vtable whose `require` scripts the adapter's `stream-open` and the
    /// access decider. The snapshot frame names cursor 2 and a live tail at seq 3;
    /// `includeAssistant` is carried back so the follower opt-in is observable.
    unsafe extern "C" fn stream_require(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(service, service_len))
        };
        let request: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a valid pointer.
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        let reply = match (service, method) {
            // remoteAccess#decide always allows the owner.
            ("remoteAccess", _) => serde_json::json!({ "allow": true }),
            // webApi#stream-open: the opening snapshot + the tail subscription. The
            // follower opt-in and the address come back so tests can assert them.
            ("webApi", m) if m == fr_wire::services::web_api::METHOD_STREAM_OPEN => {
                let include = request["args"]["assistantStream"]
                    .as_bool()
                    .unwrap_or(false);
                let session_id = request["args"]["address"]["sessionId"]
                    .as_str()
                    .or_else(|| request["args"]["address"]["childSessionId"].as_str())
                    .unwrap_or("sess-A");
                serde_json::json!({
                    "frames": [{ "type": "snapshot", "cursor": 2 }],
                    "follow": {
                        "sessionId": session_id,
                        "nextSeq": 3,
                        "includeAssistant": include,
                    }
                })
            }
            _ => serde_json::json!({ "error": "unscripted" }),
        }
        .to_string();
        let bytes = reply.as_bytes();
        if bytes.len() > cap {
            return 1; // STATUS_CAPACITY
        }
        // SAFETY: capacity was checked.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
            *out_len = bytes.len();
        }
        0
    }

    /// A shell whose vtable scripts the stream-open path.
    fn scripeted_stream_state() -> ShellState {
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: stream_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        ShellState::new(
            Some(host),
            DEFAULT_STREAM_INBOX_BYTES,
            super::DEFAULT_HEARTBEAT_INTERVAL_MS,
        )
    }

    /// Registers the `session/follow` stream descriptor through the real
    /// `register-endpoint` face (so the schema-gate conversion is exercised).
    fn register_follow_descriptor(state: &ShellState) {
        let descriptor = serde_json::json!({
            "namespace": "session",
            "method": "follow",
            "mode": "stream",
            "parameters": [
                { "wire": "address", "required": true, "schema": { "kind": "any" } },
                { "wire": "maxMessages", "required": false, "schema": { "kind": "integer" } },
                { "wire": "assistantStream", "required": false, "schema": { "kind": "boolean" } }
            ],
            "cancellation": true
        })
        .to_string();
        dispatch(state, METHOD_REGISTER_ENDPOINT, descriptor.as_bytes())
            .expect("the follow descriptor registers");
    }

    /// Opens one follower for `session_id` as `stream_id` (owner peer).
    fn open_follower(state: &ShellState, stream_id: &str, session_id: &str) {
        open_follower_with(state, stream_id, session_id, false);
    }

    /// Opens one follower with an explicit assistant opt-in.
    fn open_follower_with(state: &ShellState, stream_id: &str, session_id: &str, assistant: bool) {
        let text = serde_json::json!({
            "type": "open",
            "streamId": stream_id,
            "endpoint": "session/follow",
            "payload": { "args": {
                "address": { "kind": "session", "sessionId": session_id },
                "assistantStream": assistant,
            }}
        })
        .to_string();
        // The carrier attaches the admitted Peer to the frame; these tests are
        // the owner, so the owner peer rides every open.
        let payload = serde_json::json!({
            "text": text,
            "bytes": text.len(),
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" },
        })
        .to_string();
        dispatch(state, METHOD_MUX_FRAME, payload.as_bytes()).expect("open follower");
    }

    /// Feeds one bus event to the shell's `on_event` face directly (the listener
    /// the loader would drive).
    fn dispatch_on_event(state: &ShellState, event: u32, payload: &[u8]) {
        let handle = std::ptr::from_ref(state)
            .cast::<std::os::raw::c_void>()
            .cast_mut();
        let mut buffer = vec![0_u8; 4096];
        let mut len = 0_usize;
        // SAFETY: the pointer is our own live `ShellState`; the buffers are ours.
        let status = unsafe {
            super::on_event(
                handle,
                event,
                0,
                payload.as_ptr(),
                payload.len(),
                0,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut len,
            )
        };
        assert_eq!(
            status,
            dougong_abi::STATUS_OK,
            "the listener accepts the event"
        );
    }

    #[test]
    fn a_stream_open_uses_the_carrier_peer_not_the_client_claim() {
        // Security: the principal comes from the outer mux-frame peer the carrier
        // attached, never the browser's inner payload. A client that claims
        // `payload.peer = {principal:owner}` must not become owner, and a
        // socket the carrier admitted no peer on must fail closed (not owner).
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        // An unauthenticated socket (no outer peer) that fabricates an owner claim
        // inside its payload.
        let text = serde_json::json!({
            "type": "open",
            "streamId": "s1",
            "endpoint": "session/follow",
            "payload": { "args": {
                "address": { "kind": "session", "sessionId": "sess-A" }
            }, "peer": { "principal": "owner" } }
        })
        .to_string();
        // No `peer` on the frame: stream_principal must NOT resolve to owner.
        let payload = serde_json::json!({ "text": text, "bytes": text.len() }).to_string();
        dispatch(&state, METHOD_MUX_FRAME, payload.as_bytes()).expect("open");
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        let frame: Value =
            serde_json::from_str(out["downlinks"][0].as_str().expect("text")).expect("frame");
        // With no admitted peer the stream is refused fail-closed, never the
        // snapshot the client claimed authority for.
        assert_eq!(frame["type"], "error", "{frame}");
        assert_eq!(frame["error"]["code"], "gateway/peer-disposed", "{frame}");
    }

    #[test]
    fn a_client_cancel_drops_the_follower_queue() {
        // A browser `cancel` for a stream-endpoint id must reach the StreamTable
        // (the stream does not live in the mux table), so it stops receiving.
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        open_follower(&state, "s1", "sess-A");
        let cancel = serde_json::json!({
            "text": "{\"type\":\"cancel\",\"streamId\":\"s1\"}", "bytes": 30
        })
        .to_string();
        dispatch(&state, METHOD_MUX_FRAME, cancel.as_bytes()).expect("cancel");
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        assert_eq!(
            out["downlinks"].as_array().expect("downlinks").len(),
            0,
            "a cancelled stream carries nothing: {out:?}"
        );
    }

    #[test]
    fn the_assistant_cursor_is_the_last_committed_seq_not_zero() {
        // `startedAfterSeq` must be the session's last committed seq (dsh
        // `cursorBeforeNext(agent.session.seq)`), tracked from `session/event`.
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        open_follower_with(&state, "s1", "sess-A", true);
        // Commit seq 5 for the session.
        let event = serde_json::json!({
            "sessionId": "sess-A",
            "event": { "type": "user/message", "seq": 5, "time": 0, "data": {} }
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_SESSION_EVENT, event.as_bytes());
        // A start frame folds with cursor 5 → startedAfterSeq 5.
        let batch = serde_json::json!({
            "sessionId": "sess-A",
            "frames": [
                { "type": "start", "attemptId": "a1", "revision": 1, "turn": 1, "step": 1 }
            ]
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_ASSISTANT_STREAM, batch.as_bytes());
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        let frames: Vec<Value> = out["downlinks"]
            .as_array()
            .expect("downlinks")
            .iter()
            .map(|text| serde_json::from_str(text.as_str().expect("text")).expect("frame"))
            .collect();
        let start = frames
            .iter()
            .find(|frame| frame["value"]["type"] == "assistant-stream")
            .expect("an assistant start frame is forwarded");
        assert_eq!(start["value"]["frame"]["startedAfterSeq"], 5, "{start}");
    }

    #[test]
    fn the_mux_poll_selector_matches_the_wire_constant() {
        assert_eq!(
            super::METHOD_MUX_POLL,
            fr_wire::services::typert_gateway::METHOD_MUX_POLL
        );
        assert_eq!(super::METHOD_MUX_POLL, 10);
        // The other selectors it must never collide with.
        for other in [
            fr_wire::services::typert_gateway::METHOD_MUX_FRAME,
            fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH,
            fr_wire::services::typert_gateway::METHOD_MUX_CLOSE,
            fr_wire::services::typert_gateway::METHOD_MUX_CONFIG,
        ] {
            assert_ne!(super::METHOD_MUX_POLL, other);
        }
    }

    #[test]
    fn the_descriptor_binds_the_stream_listeners() {
        let value: Value = serde_json::from_str(&descriptor_json()).expect("descriptor JSON");
        let listen = value["listen"].as_object().expect("listen object");
        for event in [
            "web/api/attach",
            "session/event",
            "session/created",
            "session/disposed",
            "agent/assistant-stream",
        ] {
            assert!(
                listen.contains_key(event),
                "missing listener {event}: {listen:?}"
            );
        }
        // The static inject set is unchanged by the new listeners (a listen entry
        // is not an injection).
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
    }

    #[test]
    fn mux_poll_drains_a_stream_opened_frames() {
        // Register a stream endpoint, script the adapter's stream-open, open it
        // through the mux, and drain its frames through mux-poll. The frames ride
        // the mux item envelope and are delivered once.
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        let open = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"s1\",\"endpoint\":\"session/follow\",\"payload\":{\"args\":{\"address\":{\"kind\":\"session\",\"sessionId\":\"s1\"}}}}",
            "bytes": 100,
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" }
        })
        .to_string();
        let reply = dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("open");
        let value = frame_reply(&reply);
        assert!(
            value["close"].is_null(),
            "a stream open does not close the socket"
        );
        // Poll once: the adapter's snapshot frame is due.
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        let downlinks = out["downlinks"].as_array().expect("downlinks");
        assert_eq!(downlinks.len(), 1, "one snapshot frame: {out:?}");
        let item: Value = serde_json::from_str(downlinks[0].as_str().expect("text")).expect("item");
        assert_eq!(item["type"], "item");
        assert_eq!(item["value"]["type"], "snapshot");
        assert_eq!(item["value"]["cursor"], 2);
        // A second poll is empty (the queue was drained).
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        assert_eq!(out["downlinks"].as_array().expect("downlinks").len(), 0);
    }

    #[test]
    fn a_stream_open_with_invalid_arguments_fails_that_stream() {
        // Exact named args run before the adapter: a missing required field fails
        // the stream with the gate code, and the adapter is never reached.
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        // `address` is required; the payload omits it.
        let open = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"s1\",\"endpoint\":\"session/follow\",\"payload\":{\"args\":{}}}",
            "bytes": 100,
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" }
        })
        .to_string();
        dispatch(&state, METHOD_MUX_FRAME, open.as_bytes()).expect("open");
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        let frame: Value =
            serde_json::from_str(out["downlinks"][0].as_str().expect("text")).expect("frame");
        assert_eq!(frame["type"], "error");
        assert_eq!(frame["error"]["code"], "gateway/arguments-invalid");
        assert_eq!(frame["error"]["details"]["field"], "address");
        // The stream is now terminated: the poll reported it closed.
        assert_eq!(out["closed"], serde_json::json!(["s1"]));
    }

    #[test]
    fn a_stream_endpoint_refuses_unary_dispatch() {
        // `session/follow` is a stream descriptor; the `/api` unary seat refuses
        // it with signature-invalid before the adapter runs.
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        let envelope = serde_json::json!({
            "type": "client-request",
            "rpcId": "r1",
            "method": "session/follow",
            "payload": { "args": { "address": {"kind": "session", "sessionId": "s1"} } }
        })
        .to_string();
        let request = fr_wire::web::RouteRequest {
            method: "POST".to_owned(),
            path: "/api/session/follow".to_owned(),
            query: String::new(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: fr_wire::base64::encode_base64(envelope.as_bytes()),
            peer: Some(
                serde_json::json!({"id": "p1", "principal": "owner", "interactions": "answer"}),
            ),
        };
        let payload = serde_json::to_vec(&request).expect("request JSON");
        let reply = dispatch(&state, super::METHOD_RPC_DISPATCH, &payload).expect("dispatch");
        let reply: fr_wire::web::RouteReply = serde_json::from_slice(&reply).expect("reply JSON");
        let body = fr_wire::base64::decode_base64(&reply.body).expect("body base64");
        let document: Value = serde_json::from_slice(&body).expect("body JSON");
        assert_eq!(
            document["result"]["error"]["code"],
            "gateway/signature-invalid"
        );
    }

    #[test]
    fn a_session_event_reaches_the_follower_and_a_gap_terminates_it() {
        // The gateway listens `session/event` and routes it to the matching
        // follower; a sequence gap terminates that stream.
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        open_follower(&state, "s1", "sess-A");
        // The adapter reported nextSeq=3; deliver seq=3 (in order) then seq=5 (gap).
        let event = serde_json::json!({
            "sessionId": "sess-A",
            "event": {"type": "user/message", "seq": 3, "time": 0, "data": {}}
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_SESSION_EVENT, event.as_bytes());
        let gap = serde_json::json!({
            "sessionId": "sess-A",
            "event": {"type": "user/message", "seq": 5, "time": 0, "data": {}}
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_SESSION_EVENT, gap.as_bytes());
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        let frames: Vec<Value> = out["downlinks"]
            .as_array()
            .expect("downlinks")
            .iter()
            .map(|text| serde_json::from_str(text.as_str().expect("text")).expect("frame"))
            .collect();
        // The queue holds the opening snapshot, the in-order event, then the gap
        // error (dsh sends only `error` for a failed stream).
        assert_eq!(frames[0]["value"]["type"], "snapshot");
        assert_eq!(frames[1]["value"]["event"]["seq"], 3);
        assert_eq!(frames[2]["type"], "error");
        assert_eq!(frames[2]["error"]["code"], "gateway/internal");
        assert_eq!(out["closed"], serde_json::json!(["s1"]));
    }

    #[test]
    fn a_session_disposed_ends_the_followers() {
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        open_follower(&state, "s1", "sess-A");
        let disposed = serde_json::json!({ "sessionId": "sess-A" }).to_string();
        dispatch_on_event(&state, super::EVENT_SESSION_DISPOSED, disposed.as_bytes());
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        let frames: Vec<Value> = out["downlinks"]
            .as_array()
            .expect("downlinks")
            .iter()
            .map(|text| serde_json::from_str(text.as_str().expect("text")).expect("frame"))
            .collect();
        assert_eq!(frames.last().expect("frame")["type"], "end");
        assert_eq!(out["closed"], serde_json::json!(["s1"]));
    }

    #[test]
    fn an_assistant_frame_after_the_cut_is_forwarded_only_when_opted_in() {
        // A follower that opted into assistant frames receives a chunk past its
        // opening cut; a follower that did not receives nothing.
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        // Two followers: one opted in, one not (the adapter's stream-open answer
        // encodes includeAssistant per open).
        open_follower_with(&state, "opt", "sess-A", true);
        open_follower_with(&state, "no-opt", "sess-A", false);
        let batch = serde_json::json!({
            "sessionId": "sess-A",
            "frames": [
                {"type": "start", "attemptId": "a1", "revision": 1, "turn": 1, "step": 1},
                {"type": "chunk", "attemptId": "a1", "revision": 2, "index": 0, "time": 0, "chunk": {}}
            ]
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_ASSISTANT_STREAM, batch.as_bytes());
        let poll = serde_json::json!({ "streamIds": ["opt", "no-opt"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        let frames: Vec<Value> = out["downlinks"]
            .as_array()
            .expect("downlinks")
            .iter()
            .map(|text| serde_json::from_str(text.as_str().expect("text")).expect("frame"))
            .collect();
        // Only the opt-in follower receives assistant frames (both start and chunk
        // are past its opening cut of 0).
        assert!(
            frames
                .iter()
                .any(|frame| frame["streamId"] == "opt"
                    && frame["value"]["type"] == "assistant-stream"),
            "{frames:?}"
        );
        assert!(
            !frames.iter().any(|frame| frame["streamId"] == "no-opt"
                && frame["value"]["type"] == "assistant-stream"),
            "a non opted-in follower gets no assistant frames"
        );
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
