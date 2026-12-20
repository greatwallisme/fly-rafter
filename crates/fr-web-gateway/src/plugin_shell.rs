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
use crate::schema_gate::EndpointDescriptor;
use fr_wire::access::{Principal, Resource, ResourceResolution};

use crate::rpc::{self, Seat, SeatOutcome};
use crate::wire_faces::{Vtable, WireDecider, WireResourceReader, WireRpcCaller};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web-gateway";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["typertGateway"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["webServer", "connection", "remoteAccess", "webApi"];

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
/// Method selector: start one scoped forwarded waterfall (the answerer
/// bridge's non-blocking half).
pub const METHOD_START_WATERFALL: u32 = fr_wire::services::typert_gateway::METHOD_START_WATERFALL;
/// Method selector: drain the settled waterfalls (the answerer bridge's pull
/// half).
pub const METHOD_TAKE_SETTLED: u32 = fr_wire::services::typert_gateway::METHOD_TAKE_SETTLED;
/// Method selector: the `/api` unary RPC seat (one `RouteRequest` in, one
/// `RouteReply` out).
pub const METHOD_RPC_DISPATCH: u32 = fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH;
/// Method selector: drain the queued downlink frames of the caller's live streams
/// (REQ-FR-WEB-SESSION-STREAM-2).
pub const METHOD_MUX_POLL: u32 = fr_wire::services::typert_gateway::METHOD_MUX_POLL;

/// The one host-wide live-control stream endpoint (dsh `SessionControlController`).
/// Unlike a per-session `follow`, its frames span every visible session, so the
/// gateway reserves its queue before the adapter computes the baseline.
const CONTROL_ENDPOINT: &str = "session/control";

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
/// The projection-change listener id (the `session.control` broadcast source;
/// the dsh `sessionProjections.onChanged`).
const EVENT_PROJECTION_CHANGED: u32 = 6;
/// The first forwarded broadcast listener id (the nine whitelisted emits plus
/// the five `api-session/*` notifications this row broadcasts itself).
///
/// The broadcast ownership migrated here from `fr-web-api` (the W2-d lock-order
/// fix): a forwarded broadcast must never cross a `require` edge into this
/// instance, because `rpc-dispatch` holds this instance's lock while calling
/// `webApi#rpc-call` — an inbound `broadcast-event` require from `fr-web-api`
/// closed the loop `L_gw → L_fw → L_gw` and tripped `reentrancy_cycle`. The
/// gateway listens on the bus directly instead (its own `on_event`, same
/// instance, no cross-instance `require`), and broadcasts from there.
const EVENT_BROADCAST_BASE: u32 = 7;

/// The bus events this row listens for and broadcasts to `$events` itself.
///
/// The live emit entries of the forwarded whitelist: the five `api-session/*`
/// notifications are minted and bus-emitted by `fr-web-api`, the four other
/// live emits come straight from the kernel. Dead entries have no producer;
/// waterfall entries are a request/response pair answered through
/// `$events/result`, never a broadcast; excluded entries are out of scope
/// (PRD 19.1).
fn broadcast_listened_events() -> Vec<&'static str> {
    fr_wire::services::forwarded_events::FORWARDED_EVENTS
        .iter()
        .filter(|row| {
            row.mode == fr_wire::services::forwarded_events::EventMode::Emit
                && row.provision.is_forwarded_emit(row.mode)
        })
        .map(|row| row.event)
        .collect()
}

/// One gate: the mux table + the event hub + the descriptor/event registries
/// under one lock so a frame round trip is atomic.
#[derive(Debug)]
struct Gateway {
    mux: MuxState,
    hub: EventHub,
    descriptors: std::collections::BTreeMap<String, EndpointDescriptor>,
    /// The carrier stream id -> generation id map for `$events` generations (so
    /// a later `$events/result` or close can find the generation, and a
    /// downlink frame can be addressed to the id the browser polled).
    events_streams: std::collections::BTreeMap<String, String>,
    /// The pending `$events` downlink frames, keyed by the CARRIER stream id the
    /// browser opened (never the generation id — the browser polls the id it
    /// sent in its `open`). A cross-dylib call cannot push to a socket, so these
    /// wait for the carrier's `mux-poll`, exactly like a stream endpoint's queue.
    events_downlink: std::collections::BTreeMap<String, std::collections::VecDeque<String>>,
    /// Settled waterfalls not yet drained by an answerer's `take-settled` pull
    /// (the bridge polls this rather than being woken by a callback, which a
    /// per-instance lock would turn into a deadlock).
    settled: Vec<crate::events::Settled>,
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
            events_downlink: std::collections::BTreeMap::new(),
            settled: Vec::new(),
            streams: crate::streams::StreamTable::new(),
        }
    }
}

impl Gateway {
    /// The carrier stream id a generation id was opened under (the browser
    /// polled the id it sent in its `open`, so a frame must be addressed by that
    /// id, not the generation id).
    fn carrier_stream(&self, client_id: &str) -> Option<&String> {
        self.events_streams
            .iter()
            .find(|(_, generation)| generation.as_str() == client_id)
            .map(|(carrier, _)| carrier)
    }

    /// Queues one frame on the `$events` downlink of the generation named by
    /// `client_id`, addressed to that generation's carrier stream id. A closed
    /// generation (its socket ended) drops the frame silently.
    fn queue_event_frame(&mut self, client_id: &str, frame: &EventFrame) {
        let Some(carrier) = self.carrier_stream(client_id).cloned() else {
            return;
        };
        let Ok(text) = ServerFrame::Event {
            stream_id: carrier.clone(),
            frame: frame.clone(),
        }
        .to_text() else {
            return;
        };
        let queue = self.events_downlink.entry(carrier.clone()).or_default();
        // A stalled `$events` client (its socket lives on heartbeats but it never
        // polls) must not grow the process's memory without bound: past the mux
        // inbox cap the generation is ended (its queued frames are dropped and it
        // can no longer receive), exactly as a control stream is ended.
        let queued: usize = queue.iter().map(String::len).sum();
        if queued + text.len() > crate::mux::DEFAULT_STREAM_INBOX_BYTES {
            self.events_downlink.remove(&carrier);
            if let Some(generation) = self.events_streams.remove(&carrier) {
                let (frames, _settled) = self.hub.close(&generation);
                let _ = frames;
            }
            return;
        }
        queue.push_back(text);
    }
}

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    // The broadcast listeners are derived from the whitelist so the listen map
    // and `broadcast_event` share one truth (a new whitelisted emit starts
    // broadcasting without a second edit here).
    let mut listen = json!({
        fr_wire::services::WEB_API_ATTACH_EVENT: EVENT_API_ATTACH,
        fr_wire::services::events::EVENT_SESSION: EVENT_SESSION_EVENT,
        fr_wire::services::events::EVENT_SESSION_CREATED: EVENT_SESSION_CREATED,
        "session/disposed": EVENT_SESSION_DISPOSED,
        "agent/assistant-stream": EVENT_ASSISTANT_STREAM,
        fr_wire::services::session_projections::EVENT_CHANGED: EVENT_PROJECTION_CHANGED,
    });
    let object = listen
        .as_object_mut()
        .expect("listen map is an inline JSON object");
    for (index, event) in broadcast_listened_events().into_iter().enumerate() {
        // `EVENT_BROADCAST_BASE` is 7 and the whitelist has 9 entries; the id
        // space can never overflow u32 (a checked add for the same fact).
        let offset = u32::try_from(index).unwrap_or(u32::MAX);
        let id = EVENT_BROADCAST_BASE.saturating_add(offset);
        object.insert(event.to_owned(), json!(id));
    }
    let value = json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        // The entry emits `web/api/attach` once the listener is bound, so this
        // artifact registers its `/api` prefix seat on a live route table. The
        // four stream listeners carry a stream endpoint's live tail: the durable
        // `session/*` events, the assistant presentation fold, and the disposal
        // edge that ends the followers (REQ-FR-WEB-SESSION-STREAM-5). The
        // remaining entries are the forwarded broadcast events (the whitelisted
        // emits + the `api-session/*` notifications) this row broadcasts to
        // `$events` itself — the W2-d lock-order fix keeps a broadcast off the
        // cross-instance require path.
        "listen": listen,
    });
    value.to_string()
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
        METHOD_EVENT_RESULT => Err(format!(
            "{PLUGIN_NAME}: `$events/result` is served on the /api seat, not this selector"
        )),
        METHOD_HAS_LIVE_CLIENT => has_live_client(state),
        METHOD_MUX_CLOSE => mux_close(state, payload),
        METHOD_MUX_CONFIG => mux_config(state),
        METHOD_RPC_DISPATCH => rpc_dispatch(state, payload),
        METHOD_MUX_POLL => mux_poll(state, payload),
        METHOD_START_WATERFALL => start_waterfall(state, payload),
        METHOD_TAKE_SETTLED => take_settled(state),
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
    let mut gateway = state.gateway();
    let outcome = gateway.streams.poll(&ids);
    // An `$events` generation's frames queue by the CARRIER stream id the
    // browser opened, drained on the same poll. They have no terminal edge here
    // (the generation closes on socket end), so they never appear in `closed`.
    let mut downlinks = outcome.downlinks;
    for id in &ids {
        if let Some(queue) = gateway.events_downlink.get_mut(id) {
            downlinks.extend(queue.drain(..));
        }
    }
    // The attach-wait claims still live after this poll: read their settled
    // fact OUTSIDE the gateway lock (each `webApi#stream-open`-family require
    // re-enters this activation's lock), then queue the terminal `end` under
    // the lock again (the dsh `attach` claim releasing on wait settlement).
    let pending_waits: Vec<(String, String, String)> = gateway.streams.attach_wait_claims(&ids);
    // The W4-a adapter tails: each live `Subscription::Adapter` stream
    // polls one `webApi#stream-poll` increment batch per tick (the
    // process-local generator's delivery rhythm).
    let adapter_claims: Vec<(String, String, u64)> = gateway.streams.adapter_claims(&ids);
    drop(gateway);
    let mut settled: Vec<(String, bool)> = Vec::with_capacity(pending_waits.len());
    let mut adapter_failures: Vec<(String, String)> = Vec::new();
    for (id, agent, call) in &pending_waits {
        // An unreachable adapter is a broken stream, not a hang: settle so
        // the claim releases and the stream ends (fail-closed). The refusal
        // is diagnosable — a silent close would hide a broken adapter behind
        // a question panel that looks answered.
        let settled_now =
            attach_wait_settled(state.host.as_ref(), agent, call).unwrap_or_else(|()| {
                eprintln!(
                    "fr: web-gateway: attach-wait {id} (agent {agent}, call {call}) \
                     failed its settle read; failing closed as settled"
                );
                true
            });
        settled.push((id.clone(), settled_now));
    }
    // The adapter polls run outside the gateway lock (each require
    // re-enters this activation's lock — the attach-wait judgment).
    // An unreachable adapter fails the stream fail-closed (a diagnosable
    // error frame beats a silently stalled panel).
    let mut adapter_frames: Vec<(String, Vec<Value>, u64)> =
        Vec::with_capacity(adapter_claims.len());
    let mut clean_closures: Vec<String> = Vec::new();
    for (id, stream_id, cursor) in &adapter_claims {
        match adapter_stream_poll(state.host.as_ref(), stream_id, *cursor) {
            Ok((frames, next, closed_now)) => {
                adapter_frames.push((id.clone(), frames, next));
                // A closed domain generation ends the stream cleanly: the
                // terminal `end` rides the same poll as the closing
                // frames (the W2-c contract — the poll that delivers the
                // terminal frame reports the id closed), never the
                // generic "the adapter poll failed" refusal.
                if closed_now {
                    clean_closures.push(id.clone());
                }
            }
            Err(error) => {
                use std::io::Write as _;
                let _ = writeln!(
                    std::io::stderr(),
                    "fr: web-gateway: adapter stream {id} ({stream_id}) failed its poll: {error}"
                );
                adapter_frames.push((id.clone(), Vec::new(), *cursor));
                adapter_failures.push((id.clone(), error));
            }
        }
    }
    let mut closed = outcome.closed;
    apply_adapter_polls(
        state,
        &adapter_frames,
        &clean_closures,
        &adapter_failures,
        &mut downlinks,
        &mut closed,
    );
    if !settled.is_empty() {
        let mut gateway = state.gateway();
        for (id, settled_now) in &settled {
            if *settled_now && gateway.streams.finish_attach_wait(id) {
                closed.push(id.clone());
            }
        }
    }
    serde_json::to_vec(&json!({
        "downlinks": downlinks,
        "closed": closed,
    }))
    .map_err(|error| format!("mux-poll reply encode: {error}"))
}

/// Applies the adapter poll results of one carrier tick back onto the stream
/// table and the reply, preserving the original three pass order:
///
/// - just-polled frames ride this reply (fetched after the `$events` downlink
///   drain; next-tick queueing would only add latency — the poll is
///   single-threaded per carrier),
/// - clean closures end the generation after its final frames,
/// - poll failures convert into the diagnosable "adapter poll failed" error.
fn apply_adapter_polls(
    state: &ShellState,
    adapter_frames: &[(String, Vec<Value>, u64)],
    clean_closures: &[String],
    adapter_failures: &[(String, String)],
    downlinks: &mut Vec<String>,
    closed: &mut Vec<String>,
) {
    for (id, frames, next) in adapter_frames {
        let mut gateway = state.gateway();
        gateway
            .streams
            .queue_adapter_frames(id, frames.clone(), *next);
        if let Some(stream) = gateway.streams.adapter_poll_frames(id) {
            downlinks.extend(stream);
        }
    }
    for id in clean_closures {
        let mut gateway = state.gateway();
        gateway.streams.end_adapter(id);
        downlinks.extend(gateway.streams.adapter_poll_frames(id).unwrap_or_default());
        drop(gateway);
        closed.push(id.clone());
    }
    for (id, cause) in adapter_failures {
        let mut gateway = state.gateway();
        gateway.streams.fail(
            id,
            fr_wire::web_rpc::CODE_INTERNAL,
            "the adapter poll failed",
            json!({ "streamId": id, "cause": cause }),
        );
        drop(gateway);
    }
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
    let descriptor = state
        .gateway()
        .descriptors
        .get(&fr_wire::web_rpc::endpoint_name(namespace, method))
        .cloned();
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
            state
                .gateway()
                .streams
                .fail(stream_id, &error.code, &error.message, error.details);
            return Ok(true);
        }
    };
    // A control stream's baseline is computed by the adapter and filtered by the
    // gateway; a projection change emitted during that window must not be lost
    // (dsh adds its ControlQueue before reading the baseline). Reserve the stream
    // first so such a change is queued, then `apply_stream_open` prepends the
    // filtered baseline ahead of it. `session/control` is the one host-wide stream.
    let is_control = endpoint == CONTROL_ENDPOINT;
    if is_control {
        state
            .gateway()
            .streams
            .reserve_control(stream_id, principal.clone());
    }
    // `ask_adapter` is the only outbound call here; it runs with no gateway lock
    // held (the lock is taken only inside `apply_stream_open`, after the control
    // baseline is filtered, itself lock-free).
    let document = match ask_adapter(host, endpoint, stream_id, &validated, &principal) {
        Ok(document) => document,
        Err(error) => {
            state
                .gateway()
                .streams
                .fail(stream_id, &error.code, &error.message, error.details);
            return Ok(true);
        }
    };
    apply_stream_open(state, host, stream_id, endpoint, &principal, &document);
    Ok(true)
}

/// One adapter-tail increment batch (`webApi#stream-poll`): the frames
/// queued since `cursor`, the new watermark, and whether the domain
/// generation closed (the terminal ended, the job finished).
fn adapter_stream_poll(
    host: Option<&HostExports>,
    stream_id: &str,
    cursor: u64,
) -> Result<(Vec<Value>, u64, bool), String> {
    let Some(host) = host else {
        return Err("no host vtable".to_owned());
    };
    let request = serde_json::to_vec(&json!({ "streamId": stream_id, "cursor": cursor }))
        .map_err(|error| format!("poll encode: {error}"))?;
    let reply = crate::wire_faces::require(
        host,
        fr_wire::services::web_api::SERVICE_NAME,
        fr_wire::services::web_api::METHOD_STREAM_POLL,
        &request,
    )?;
    let document: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("poll decode: {error}"))?;
    let frames = document
        .get("frames")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let next = document
        .get("cursor")
        .and_then(Value::as_u64)
        .ok_or_else(|| "the poll reply carries no cursor".to_owned())?;
    let closed = document
        .get("closed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok((frames, next, closed))
}

/// Whether one attach-wait claim has settled (the gateway's poll face over
/// `webApi#wait-settled`; a missing vtable or an unreachable adapter
/// settles `true` — the claim releases rather than hangs).
fn attach_wait_settled(host: Option<&HostExports>, agent: &str, call: &str) -> Result<bool, ()> {
    let Some(host) = host else {
        return Ok(true);
    };
    let Ok(request) = serde_json::to_vec(&json!({ "agentId": agent, "callId": call })) else {
        return Err(());
    };
    let Ok(reply) = crate::wire_faces::require(
        host,
        fr_wire::services::web_api::SERVICE_NAME,
        fr_wire::services::web_api::METHOD_WAIT_SETTLED,
        &request,
    ) else {
        return Err(());
    };
    let Ok(document) = serde_json::from_slice::<Value>(&reply) else {
        return Err(());
    };
    Ok(document
        .get("settled")
        .and_then(Value::as_bool)
        .unwrap_or(true))
}

/// Applies one adapter stream-open document: a refusal becomes the stream's error
/// frame; otherwise the frames + tail are queued. Runs the control baseline filter
/// outside the gateway lock (its per-session `allows` is an outbound `require`).
#[expect(
    clippy::too_many_lines,
    reason = "the tail decode mirrors the subscription kinds one arm per tail; splitting it would hide the correspondence"
)]
fn apply_stream_open(
    state: &ShellState,
    host: HostExports,
    stream_id: &str,
    endpoint: &str,
    principal: &Principal,
    document: &Value,
) {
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
        state
            .gateway()
            .streams
            .fail(stream_id, code, message, details);
        return;
    }
    let frames = document
        .get("frames")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // The tail document is `null` (fire-and-forget), `{kind:'follow', follow}`,
    // or `{kind:'control'}`.
    let tail = document.get("tail").unwrap_or(&Value::Null);
    let subscription = match tail.get("kind").and_then(Value::as_str) {
        Some("control") => Some(crate::streams::Subscription::Control),
        Some("attach-wait") => {
            let agent = tail
                .pointer("/agentId")
                .and_then(Value::as_str)
                .filter(|agent| !agent.is_empty());
            let call = tail
                .pointer("/callId")
                .and_then(Value::as_str)
                .filter(|call| !call.is_empty());
            if let (Some(agent), Some(call)) = (agent, call) {
                Some(crate::streams::Subscription::AttachWait {
                    agent_id: agent.to_owned(),
                    call_id: call.to_owned(),
                })
            } else {
                state.gateway().streams.fail(
                    stream_id,
                    fr_wire::web_rpc::CODE_INTERNAL,
                    "the attach-wait tail carries no agent/call identity",
                    json!({ "endpoint": endpoint }),
                );
                return;
            }
        }
        Some("adapter") => {
            let adapter_stream = tail
                .pointer("/streamId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let cursor = tail.pointer("/cursor").and_then(Value::as_u64);
            if let (Some(adapter_stream), Some(cursor)) = (adapter_stream, cursor) {
                Some(crate::streams::Subscription::Adapter {
                    stream_id: adapter_stream.to_owned(),
                    cursor,
                })
            } else {
                state.gateway().streams.fail(
                    stream_id,
                    fr_wire::web_rpc::CODE_INTERNAL,
                    "the adapter tail carries no stream id or cursor",
                    json!({ "endpoint": endpoint }),
                );
                return;
            }
        }
        Some("follow") => {
            match crate::streams::Follow::from_value(tail.get("follow").unwrap_or(&Value::Null)) {
                Ok(Some(follow)) => Some(crate::streams::Subscription::Follow(follow)),
                Ok(None) => None,
                Err(error) => {
                    state.gateway().streams.fail(
                        stream_id,
                        fr_wire::web_rpc::CODE_INTERNAL,
                        &error,
                        json!({ "endpoint": endpoint }),
                    );
                    return;
                }
            }
        }
        _ => None,
    };
    // A control baseline spans every visible session; the adapter cannot judge
    // access (no principal), so the gateway filters each session block against the
    // opener here, outside the lock, before any frame is queued.
    let is_control = matches!(subscription, Some(crate::streams::Subscription::Control));
    if is_control {
        let filtered = filter_control_baseline(host, principal, frames);
        // The stream was reserved before the baseline was computed, so prepend the
        // baseline ahead of any change queued in the window (a late-reserved stream
        // would have lost those changes). A reservation that has since closed is a
        // harmless no-op.
        state.gateway().streams.prepend_frames(stream_id, filtered);
        return;
    }
    let control_principal = None;
    let mut gateway = state.gateway();
    // The assistant cut is the session's fold ordinal at open time: the baseline
    // (which the adapter reported it would fold) already expresses every frame up
    // to the cut, so only later frames are forwarded.
    let assistant_cut = match subscription.as_ref() {
        Some(crate::streams::Subscription::Follow(follow)) => {
            gateway.streams.assistant_ordinal(&follow.session_id)
        }
        _ => 0,
    };
    gateway.streams.open(
        stream_id,
        frames,
        subscription,
        assistant_cut,
        control_principal,
    );
}

/// Filters a control baseline's per-session blocks against the opener's
/// principal (the dsh `control()` per-session `allows()` filter).
///
/// Runs entirely outside the gateway lock: each `remoteAccess#allows` call is an
/// outbound `require`, and a dougong call under the shared gateway mutex can
/// re-enter this activation and stall every other connection's poll. The owner
/// sees every block without a call (a `decide` no-op), so no request is made.
fn filter_control_baseline(
    host: HostExports,
    principal: &Principal,
    frames: Vec<Value>,
) -> Vec<Value> {
    // Nothing to filter for the owner, and no baseline-less open is possible.
    if principal.is_owner() {
        return frames;
    }
    let mut filtered = Vec::with_capacity(frames.len());
    for frame in frames {
        // Only the opening `baseline` carries per-session projections; a later
        // frame never reaches here (broadcast filtering happens in the event leg).
        if frame.get("type").and_then(Value::as_str) != Some("baseline") {
            filtered.push(frame);
            continue;
        }
        let mut baseline = frame;
        if let Some(projections) = baseline
            .get_mut("value")
            .and_then(|value| value.get_mut("projections"))
            .and_then(Value::as_object_mut)
        {
            let ids: Vec<String> = projections.keys().cloned().collect();
            for id in ids {
                if !session_allowed(host, principal, &id) {
                    projections.remove(&id);
                }
            }
        }
        filtered.push(baseline);
    }
    filtered
}

/// One `remoteAccess#allows` decision for `session/control` on one session (the
/// dsh `allows({kind:'session', id})` under the invocation's action). The owner
/// is admitted without a call; a transport failure is fail-closed (hidden).
fn session_allowed(host: HostExports, principal: &Principal, session_id: &str) -> bool {
    if principal.is_owner() {
        return true;
    }
    let request = json!({
        "principal": principal,
        "action": "session/control",
        "resource": { "kind": "session", "id": session_id },
    });
    let payload = match serde_json::to_vec(&request) {
        Ok(payload) => payload,
        Err(error) => {
            warn_access_unavailable(session_id, &format!("request encode: {error}"));
            return false;
        }
    };
    match crate::wire_faces::require(
        &host,
        fr_wire::services::remote_access::SERVICE_NAME,
        fr_wire::services::remote_access::METHOD_ALLOWS,
        &payload,
    ) {
        Ok(reply) => serde_json::from_slice::<Value>(&reply)
            .ok()
            .and_then(|document| document.get("allow").and_then(Value::as_bool))
            .unwrap_or(false),
        Err(error) => {
            // Fail-closed, but never silently: an unreachable access service would
            // otherwise look exactly like a genuine denial (an empty baseline, then
            // silence). The operator needs the distinction on stderr.
            warn_access_unavailable(session_id, &error);
            false
        }
    }
}

/// One stderr diagnostic for an access decision that could not be made (the
/// control filter hides the session, but the reason reaches the operator).
fn warn_access_unavailable(session_id: &str, cause: &str) {
    use std::io::Write as _;
    let _ = writeln!(
        std::io::stderr(),
        "{PLUGIN_NAME}: session/control access for \"{session_id}\" unavailable ({cause}); hiding the session"
    );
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
        event_result: None,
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
    // Snapshot the descriptor registry and drop the lock BEFORE serving: the
    // `$events/result` handler re-enters `state.gateway()`, so holding it here
    // would deadlock, and the access decider / adapter calls are outbound
    // requires that must never run under this activation's lock anyway.
    let descriptors: std::collections::BTreeMap<String, EndpointDescriptor> = {
        let gateway = state.gateway();
        gateway.descriptors.clone()
    };
    let reply = {
        let lookup = |namespace: &str, method: &str| {
            descriptors
                .get(&fr_wire::web_rpc::endpoint_name(namespace, method))
                .cloned()
        };
        let host = state.host.ok_or("rpc dispatch: no host vtable copied")?;
        let decider = WireDecider { host: Vtable(host) };
        let caller = WireRpcCaller { host: Vtable(host) };
        let reader = WireResourceReader { host: Vtable(host) };
        let handler = |request: &fr_wire::web::RouteRequest| serve_event_result(state, request);
        let seat = Seat {
            descriptors: &lookup,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: Some(&handler),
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
        return open_events(state, &stream_id, &payload, document.peer.as_ref());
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
    // An adapter stream's uplink item rides the W4-c deposit face: the
    // value forwards to `webApi#uplink` outside the gateway lock (each
    // require re-enters this activation's lock — the attach-wait
    // judgment), and the domain's own poll drains the queue. The budget
    // check runs first under the lock (the mux inbox accounting).
    if let ClientFrame::Item { stream_id, value } = &frame
        && state.gateway().streams.is_adapter_stream(stream_id)
    {
        return forward_adapter_uplink(state, stream_id, value.as_ref());
    }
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

/// Forwards one adapter stream's uplink item to the adapter's deposit
/// face (fail-closed: an unknown stream or an over-budget deposit
/// fails the stream with a diagnosable error frame, the dsh uplink
/// overflow judgment).
fn forward_adapter_uplink(
    state: &ShellState,
    stream_id: &str,
    value: Option<&Value>,
) -> Result<Vec<u8>, String> {
    let Some(host) = state.host else {
        return Err("no host vtable".to_owned());
    };
    // The deposit addresses the domain's own stream identity, not the mux
    // uuid: the browser mints the mux stream id, while the uplink face
    // validates the adapter tail (`term-attach-…`) that the open's tail
    // bound this stream to.
    let tail_stream_id = state
        .gateway()
        .streams
        .adapter_tail_stream_id(stream_id)
        .unwrap_or_else(|| stream_id.to_owned());
    let request = serde_json::to_vec(&json!({
        "streamId": tail_stream_id,
        "item": value.cloned().unwrap_or(Value::Null),
    }))
    .map_err(|error| format!("uplink encode: {error}"))?;
    let outcome = crate::wire_faces::require(
        &host,
        fr_wire::services::web_api::SERVICE_NAME,
        fr_wire::services::web_api::METHOD_UPLINK,
        &request,
    );
    if let Err(error) = outcome {
        state.gateway().streams.fail(
            stream_id,
            crate::mux::CODE_UPLINK_OVERFLOW,
            &format!("the adapter uplink deposit failed: {error}"),
            json!({ "streamId": stream_id }),
        );
    }
    encode_mux_reply(MuxReply {
        downlinks: Vec::new(),
        close: None,
    })
}

/// Opens one `$events` generation and answers the ready frame plus any replayed
/// waterfall frames. The gateway lock is scoped to this function body, so the
/// caller's early return releases it first.
///
/// The generation's identity is the carrier's outer `peer` frame field, never
/// the browser's inner payload (a client could forge `principal:'owner'`); a
/// socket the carrier admitted no peer on is refused `gateway/peer-disposed`,
/// the same fail-closed arm the unary seat and stream open run. The ready frame
/// and every replay ride the CARRIER stream id (the browser polls the id it
/// opened), so they reach the socket.
fn open_events(
    state: &ShellState,
    stream_id: &str,
    payload: &Value,
    peer: Option<&Value>,
) -> Result<Vec<u8>, String> {
    let Some(peer) = peer else {
        return encode_mux_reply(error_frame_reply(
            stream_id,
            fr_wire::web_rpc::CODE_PEER_DISPOSED,
            "the request carries no admitted Peer",
        ));
    };
    let principal = stream_principal(peer);
    let peer_id = peer
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let interactions = peer
        .get("interactions")
        .and_then(Value::as_str)
        .unwrap_or(crate::events::INTERACTIONS_NONE);
    let mut gateway = state.gateway();
    let reply = match gateway
        .hub
        .open(&peer_id, &principal, interactions, payload)
    {
        Ok((ready, frames)) => {
            gateway
                .events_streams
                .insert(stream_id.to_owned(), ready.client_id.clone());
            let mut downlinks = Vec::with_capacity(frames.len() + 1);
            downlinks.push(ServerFrame::Ready {
                stream_id: stream_id.to_owned(),
                ready,
            });
            for mut frame in frames {
                // Replayed frames are addressed to the generation's carrier id.
                if let ServerFrame::Event { stream_id: id, .. } = &mut frame {
                    stream_id.clone_into(id);
                }
                downlinks.push(frame);
            }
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

/// One event-broadcast payload. The event's session resource (if any) is read
/// from the whitelist entry's static declaration, not from a caller-supplied
/// reader.
#[derive(Deserialize)]
struct BroadcastPayload {
    event: String,
    #[serde(default)]
    args: Vec<Value>,
}

fn broadcast_event(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: BroadcastPayload =
        serde_json::from_slice(payload).map_err(|error| format!("broadcast decode: {error}"))?;
    let entry = fr_wire::services::forwarded_events::lookup(&document.event);
    // Snapshot the generations under the lock, then resolve resources + decide
    // each non-owner WITHOUT it (decide is an outbound require that must never
    // run under this activation's lock, or every other connection's poll stalls
    // and the same instance re-entry trips `reentrancy_cycle`).
    let targets = state.gateway().hub.broadcast_targets();
    if targets.is_empty() {
        return encode_mux_reply(MuxReply {
            downlinks: Vec::new(),
            close: None,
        });
    }
    let resources = event_resources(entry, &document.args);
    let mut allowed: Vec<String> = Vec::new();
    let Some(host) = state.host else {
        // No vtable means no decider: an owner still receives (the owner needs no
        // policy), but a non-owner is dropped fail-closed rather than fabricated
        // an allow.
        for (client_id, principal, _answers) in &targets {
            if principal.is_owner() {
                allowed.push(client_id.clone());
            }
        }
        return queue_emit_downlinks(state, &document.event, &document.args, &allowed);
    };
    let decider = WireDecider { host: Vtable(host) };
    for (client_id, principal, _answers) in &targets {
        if decide_event(&decider, principal, &document.event, &resources) == AccessOutcome::Allow {
            allowed.push(client_id.clone());
        }
    }
    queue_emit_downlinks(state, &document.event, &document.args, &allowed)
}

/// The resource resolution for one forwarded event (dsh `eventResources`): an
/// entry that declares a session resource reads it from the args, any other
/// entry touches `global`. An absent whitelist entry is treated as a `global`
/// notification (the source decides what it forwards; access still judges it).
fn event_resources(
    entry: Option<&fr_wire::services::forwarded_events::ForwardedEvent>,
    args: &[Value],
) -> ResourceResolution {
    use fr_wire::services::forwarded_events::SessionArg;
    match entry.and_then(|row| row.session_arg) {
        None => ResourceResolution::Resolved(vec![Resource::global()]),
        Some(SessionArg::First) => match args.first().and_then(Value::as_str) {
            Some(id) if !id.is_empty() => {
                ResourceResolution::Resolved(vec![Resource::scoped("session", id)])
            }
            _ => ResourceResolution::Invalid,
        },
        Some(SessionArg::SummaryField) => match args
            .first()
            .and_then(|value| value.get("sessionId"))
            .and_then(Value::as_str)
        {
            Some(id) if !id.is_empty() => {
                ResourceResolution::Resolved(vec![Resource::scoped("session", id)])
            }
            _ => ResourceResolution::Invalid,
        },
    }
}

/// Queues one `emit` frame on the allowed generations' `$events` downlink
/// queues (addressed by the carrier stream id the browser polled).
fn queue_emit_downlinks(
    state: &ShellState,
    event: &str,
    args: &[Value],
    allowed: &[String],
) -> Result<Vec<u8>, String> {
    let frame = EventFrame::Emit {
        event: event.to_owned(),
        args: args.to_vec(),
    };
    let mut gateway = state.gateway();
    for client_id in allowed {
        gateway.queue_event_frame(client_id, &frame);
    }
    drop(gateway);
    encode_mux_reply(MuxReply {
        downlinks: Vec::new(),
        close: None,
    })
}

/// Receives one `$events/result` and settles its waterfall (the `/api` seat's
/// `$events/result` arm, appendix v3 §6.1; dsh `dispatchRpc`).
///
/// The identity gate runs in the fixed dsh order over the request's ADMITTED
/// peer (never a payload claim): the peer must be present
/// (`gateway/peer-disposed`), interact in `answer` mode
/// (`gateway/interactions-forbidden`), speak for the owner
/// (`gateway/invocation-unavailable`), name an active generation owned by that
/// same peer (`gateway/interactions-forbidden` on a foreign peer, no-target
/// otherwise), and carry a valid outcome. On success the event settles and every
/// other holder receives `cancel`; the gateway also publishes the fr-additive
/// settlement to the answerer's `take-settled` pull.
fn serve_event_result(state: &ShellState, request: &fr_wire::web::RouteRequest) -> SeatOutcome {
    let Some(peer) = request.peer.as_ref() else {
        return crate::rpc::plain_failure(
            fr_wire::web_rpc::CODE_PEER_DISPOSED,
            "the request carries no admitted Peer",
        );
    };
    let interactions = peer
        .get("interactions")
        .and_then(Value::as_str)
        .unwrap_or(crate::events::INTERACTIONS_NONE);
    if interactions != crate::events::INTERACTIONS_ANSWER {
        return crate::rpc::plain_failure(
            "gateway/interactions-forbidden",
            "this Peer does not answer interactions",
        );
    }
    let principal = stream_principal(peer);
    if !principal.is_owner() {
        return crate::rpc::plain_failure(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            "only owner Peers answer forwarded Remote events",
        );
    }
    let peer_id = peer.get("id").and_then(Value::as_str).unwrap_or_default();
    let args = match crate::rpc::decode_args_for_special(request) {
        Ok(args) => args,
        Err(outcome) => return outcome,
    };
    let Ok(parsed) = parse_event_result(&args) else {
        return crate::rpc::plain_failure(
            fr_wire::web_rpc::CODE_BAD_REQUEST,
            "api gateway: invalid Remote event result",
        );
    };
    let settled = {
        let mut gateway = state.gateway();
        match gateway
            .hub
            .receive_result(peer_id, interactions, principal.is_owner(), &parsed)
        {
            Ok((frames, settled)) => {
                for (client_id, frame) in &frames {
                    gateway.queue_event_frame(client_id, frame);
                }
                settled
            }
            Err(error) => {
                drop(gateway);
                return crate::rpc::plain_failure(error.code(), &format!("{error:?}"));
            }
        }
    };
    // Record the settlements for the answerer's `take-settled` pull.
    state.gateway().settled.extend(settled);
    crate::rpc::void_success()
}

/// The `start-waterfall` payload: `{event, agentId, request}`.
#[derive(Deserialize)]
struct StartWaterfallPayload {
    event: String,
    #[serde(rename = "agentId")]
    agent_id: String,
    #[serde(default)]
    request: Value,
}

/// Starts one scoped forwarded waterfall (the answerer bridge's non-blocking
/// half; appendix v3 §6.1 `startRemoteEvent`).
///
/// The gateway records the pending event, queues its `waterfall` frame on every
/// answering (owner) generation, and answers `{eventId, holders}` at once — it
/// never waits for the client result inside the call (a dougong per-instance lock
/// covers the whole foreign entry, so parking here would stall every other
/// connection's poll). The caller polls `take-settled` for the outcome.
fn start_waterfall(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: StartWaterfallPayload = serde_json::from_slice(payload)
        .map_err(|error| format!("start-waterfall decode: {error}"))?;
    let (event_id, holders) = {
        let mut gateway = state.gateway();
        let (event_id, frame, generations) =
            gateway
                .hub
                .start_waterfall(&document.event, &document.agent_id, &document.request);
        for client_id in &generations {
            gateway.queue_event_frame(client_id, &frame);
        }
        let holders = generations.len();
        drop(gateway);
        (event_id, holders)
    };
    serde_json::to_vec(&json!({
        "eventId": event_id,
        "holders": holders,
    }))
    .map_err(|error| format!("start-waterfall reply encode: {error}"))
}

/// Drains the settled waterfalls (the answerer bridge's pull half).
fn take_settled(state: &ShellState) -> Result<Vec<u8>, String> {
    let settled = {
        let mut gateway = state.gateway();
        std::mem::take(&mut gateway.settled)
    };
    let rows: Vec<Value> = settled
        .iter()
        .map(crate::events::Settled::to_payload)
        .collect();
    serde_json::to_vec(&json!({ "settled": rows }))
        .map_err(|error| format!("take-settled reply encode: {error}"))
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
        // A `$events` generation's queued downlinks leave with the socket.
        gateway.events_downlink.remove(stream_id);
        // A `$events` stream also closes its generation (settling pending
        // waterfalls).
        if let Some(client_id) = gateway.events_streams.remove(stream_id) {
            let (frames, settled) = gateway.hub.close(&client_id);
            closed += frames.len();
            gateway.settled.extend(settled);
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
        // A forwarded broadcast event (a whitelisted emit or an `api-session/*`
        // notification): broadcast it to `$events` through the same access
        // pass the `broadcast-event` face runs (the W2-d lock-order fix: the
        // broadcast origin moved from `fr-web-api`'s cross-instance require to
        // this row's own listener — same instance, no require edge).
        event if event >= EVENT_BROADCAST_BASE => {
            let Some(event_name) = broadcast_event_name(event) else {
                return STATUS_FAILED;
            };
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            broadcast_listened_event(state, event_name, &payload);
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(br#"{"broadcasted":true}"#, out, cap, out_len) };
            STATUS_OK
        }
        // The projection broadcast runs its own access pass outside the gateway
        // lock (a per-opener `remoteAccess#allows` is an outbound require).
        EVENT_PROJECTION_CHANGED => {
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            match projection_changed(state, &payload) {
                Ok(text) => {
                    // SAFETY: host buffer contract.
                    let _ = unsafe { write_out(text.as_bytes(), out, cap, out_len) };
                    STATUS_OK
                }
                Err(error) => {
                    use std::io::Write as _;
                    let _ = writeln!(
                        std::io::stderr(),
                        "{PLUGIN_NAME}: projection event: {error}"
                    );
                    STATUS_FAILED
                }
            }
        }
        _ => STATUS_FAILED,
    }
}

/// The broadcast event name one listener id binds, or `None` for an unhandled
/// id (an id at or above `EVENT_BROADCAST_BASE` indexes the whitelist order,
/// which `descriptor_json` built).
fn broadcast_event_name(event: u32) -> Option<&'static str> {
    let index = usize::try_from(event).ok()? - usize::try_from(EVENT_BROADCAST_BASE).ok()?;
    broadcast_listened_events().into_iter().nth(index)
}

/// Broadcasts one self-listened event to `$events` (the migrated
/// `broadcast-event` face, same instance): the exact same access path — real
/// `WireDecider` per non-owner, owner always receives — so a source-side bus
/// emit and a migrated broadcast behave identically to the browser. A payload
/// without an `args` array (a bare kernel emit, or a malformed one) is passed
/// through as a single argument — the same fallback the migrated fr-web-api
/// forward used, so the browser sees one argument in both cases.
fn broadcast_listened_event(state: &ShellState, event_name: &str, payload: &Value) {
    let args = payload.get("args").and_then(Value::as_array).cloned();
    let args = args.unwrap_or_else(|| vec![payload.clone()]);
    let document = json!({ "event": event_name, "args": args });
    let bytes = match serde_json::to_vec(&document) {
        Ok(bytes) => bytes,
        Err(error) => {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "{PLUGIN_NAME}: broadcast of \"{event_name}\" encode failed ({error}); dropped"
            );
            return;
        }
    };
    if let Err(error) = broadcast_event(state, &bytes) {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: broadcast of \"{event_name}\" failed ({error}); dropped"
        );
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

/// Broadcasts one projection change to every open `session.control` stream,
/// filtered per stream against its opener's principal (REQ-FR-WEB-SESSION-CONTROL-2).
///
/// The access pass runs outside the gateway lock: `remoteAccess#allows` is an
/// outbound `require`, and a dougong call under the shared gateway mutex can
/// re-enter this activation. So the flow snapshots the streams under the lock,
/// decides each with the lock released, then re-takes the lock to enqueue.
fn projection_changed(state: &ShellState, payload: &Value) -> Result<String, String> {
    let Some(session_id) = payload
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return serde_json::to_string(&json!({ "delivered": false }))
            .map_err(|error| format!("projection reply encode: {error}"));
    };
    let Some(key) = payload.get("key").and_then(Value::as_str) else {
        return serde_json::to_string(&json!({ "delivered": false }))
            .map_err(|error| format!("projection reply encode: {error}"));
    };
    // The change value is already the WIRE value: the registrant's own view
    // endpoint produced it (the dsh `wire.view` executes on the owner
    // side), so this edge must not crop again.
    let value = payload.get("value").cloned().unwrap_or(Value::Null);
    let seq = payload.get("seq").cloned().unwrap_or(Value::Null);
    let frame = json!({
        "type": "projection",
        "sessionId": session_id,
        "key": key,
        "value": value,
        "seq": seq,
    });
    // Snapshot the open control streams (id + opener principal) under the lock.
    let streams = state.gateway().streams.control_streams();
    if streams.is_empty() {
        return serde_json::to_string(&json!({ "delivered": true }))
            .map_err(|error| format!("projection reply encode: {error}"));
    }
    // Decide each stream's visibility outside the lock (owner needs no call).
    let Some(host) = state.host else {
        return Err("projection broadcast: no host vtable copied".to_owned());
    };
    let authorized: Vec<(String, Principal)> = streams
        .into_iter()
        .filter(|(_, principal)| session_allowed(host, principal, session_id))
        .collect();
    // Re-take the lock only to enqueue. `push_control` re-checks each stream's
    // principal, so a stream whose id was reused under a different opener between
    // the snapshot and here receives nothing.
    state.gateway().streams.push_control(&authorized, &frame);
    serde_json::to_string(&json!({ "delivered": true }))
        .map_err(|error| format!("projection reply encode: {error}"))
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
    // The mux WebSocket carrier (appendix v3 §4.5/§11): the browser opens
    // `ws(s)://<origin>/api/remote.mux`, and the listener resolves an upgrade
    // only through its UPGRADE table — a prefix route does not serve a 101.
    // Without this seat the handshake answers 404 and the whole live transport
    // (streams, events, session follow) is unreachable from the browser.
    let upgrade = json!({
        "path": crate::rpc::MUX_UPGRADE_PATH,
        "handler": { "service": PROVIDED_SERVICES[0], "method": METHOD_MUX_FRAME },
    });
    let upgrade_bytes = serde_json::to_vec(&upgrade)
        .map_err(|error| format!("register-upgrade encode: {error}"))?;
    crate::wire_faces::require(
        &host,
        fr_wire::services::web_server::SERVICE_NAME,
        fr_wire::services::web_server::METHOD_REGISTER_UPGRADE,
        &upgrade_bytes,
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
mod tests;
