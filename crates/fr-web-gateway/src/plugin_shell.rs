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
mod tests {
    use super::{
        INJECTED_SERVICES, METHOD_EVENT_RESULT, METHOD_HAS_LIVE_CLIENT, METHOD_MUX_CLOSE,
        METHOD_MUX_FRAME, METHOD_REGISTER_ENDPOINT, METHOD_REGISTER_EVENTS, PLUGIN_NAME,
        PROVIDED_SERVICES, ShellState, broadcast_listened_events, descriptor_json, dispatch,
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
                if request["endpoint"].as_str() == Some("workspace/follow") {
                    serde_json::json!({
                        "frames": [{ "type": "baseline", "value": { "items": [] } }],
                        "tail": { "kind": "adapter", "streamId": "ws-queue-1", "cursor": 0 }
                    })
                } else if request["endpoint"].as_str() == Some("session/control") {
                    serde_json::json!({
                        "frames": [{
                            "type": "baseline",
                            "value": { "projections": {
                                "sess-A": { "asOfSeq": 1, "values": {} },
                                "sess-B": { "asOfSeq": 2, "values": {} },
                            }}
                        }],
                        "tail": { "kind": "control" }
                    })
                } else {
                    let include = request["args"]["assistantStream"]
                        .as_bool()
                        .unwrap_or(false);
                    let session_id = request["args"]["address"]["sessionId"]
                        .as_str()
                        .or_else(|| request["args"]["address"]["childSessionId"].as_str())
                        .unwrap_or("sess-A");
                    serde_json::json!({
                        "frames": [{ "type": "snapshot", "cursor": 2 }],
                        "tail": {
                            "kind": "follow",
                            "follow": {
                                "sessionId": session_id,
                                "nextSeq": 3,
                                "includeAssistant": include,
                            }
                        }
                    })
                }
            }
            ("webApi", m) if m == fr_wire::services::web_api::METHOD_UPLINK => {
                // The scripted deposit: the attach stream accepts; an
                // unknown stream answers the failure arm (the deposit
                // face's own refusal, which forwards to the stream fail).
                let stream_id = request["streamId"].as_str().unwrap_or_default();
                if stream_id.starts_with("term-attach-") {
                    serde_json::json!({})
                } else {
                    serde_json::json!({ "error": "unscripted deposit" })
                }
            }
            ("webApi", m) if m == fr_wire::services::web_api::METHOD_STREAM_POLL => {
                // The scripted adapter queue: frame A at watermark 1,
                // frame B at 2; a poll from cursor N answers frames
                // past N and the new watermark.
                let cursor = request["cursor"].as_u64().unwrap_or(0);
                let mut frames = Vec::new();
                if cursor < 1 {
                    frames.push(serde_json::json!({ "type": "upsert", "n": 1 }));
                }
                if cursor < 2 {
                    frames.push(serde_json::json!({ "type": "upsert", "n": 2 }));
                }
                serde_json::json!({ "frames": frames, "cursor": cursor.max(2), "closed": false })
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
    fn an_adapter_stream_polls_incremental_frames_until_closed() {
        // Register the workspace.follow stream descriptor, script the
        // adapter's stream-open (baseline + the adapter tail), open it
        // through the mux, and drive the polls: the first poll after the
        // opening baseline carries the queued increments, the stale
        // cursor drops, and `closed` stays empty (no natural end).
        let state = scripeted_stream_state();
        let descriptor = serde_json::json!({
            "namespace": "workspace",
            "method": "follow",
            "mode": "stream",
            "parameters": [],
            "cancellation": true
        })
        .to_string();
        dispatch(&state, METHOD_REGISTER_ENDPOINT, descriptor.as_bytes())
            .expect("the workspace follow descriptor registers");
        // The scripted stream-open answers the adapter tail when the
        // endpoint is workspace/follow.
        let text = serde_json::json!({
            "type": "open",
            "streamId": "s1",
            "endpoint": "workspace/follow",
            "payload": { "args": {} }
        })
        .to_string();
        let payload = serde_json::json!({
            "text": text,
            "bytes": text.len(),
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" },
        })
        .to_string();
        dispatch(&state, METHOD_MUX_FRAME, payload.as_bytes()).expect("open");
        // Poll once: the opening baseline rides the open, so this poll
        // drains the baseline AND the adapter's first increment batch
        // (cursor 0 → the scripted queue's frames, cursor advanced to 2).
        let poll = serde_json::json!({ "streamIds": ["s1"] }).to_string();
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        assert!(
            out["closed"].as_array().expect("closed").is_empty(),
            "the adapter generation has no natural end: {out:?}"
        );
        let texts = out["downlinks"].as_array().expect("downlinks");
        let parsed: Vec<Value> = texts
            .iter()
            .filter_map(|text| serde_json::from_str(text.as_str()?).ok())
            .collect();
        assert!(
            parsed
                .iter()
                .any(|frame| frame["value"]["type"] == "baseline"),
            "the baseline rides the open: {parsed:?}"
        );
        assert!(
            parsed
                .iter()
                .any(|frame| frame["value"]["type"] == "upsert"),
            "the first increment batch rides the same poll: {parsed:?}"
        );
        // A second poll from the advanced cursor carries nothing new (the
        // scripted queue is drained past the watermark).
        let reply = dispatch(&state, super::METHOD_MUX_POLL, poll.as_bytes()).expect("poll 2");
        let out: Value = serde_json::from_slice(&reply).expect("poll 2 JSON");
        assert_eq!(
            out["downlinks"].as_array().expect("downlinks").len(),
            0,
            "a drained queue polls empty: {out:?}"
        );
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

    // ---- the W4-c pins (the uplink routing and the adapter tail) ----

    /// Opens one W4-c adapter stream through the scripted adapter (the
    /// terminal attach arm; the tail names the term-attach identity).
    fn open_terminal_stream(state: &ShellState, stream_id: &str) {
        let text = serde_json::json!({
            "type": "open",
            "streamId": stream_id,
            "endpoint": "terminal/attach",
            "payload": { "args": { "agentId": "s1", "id": "t1" } }
        })
        .to_string();
        let payload = serde_json::json!({
            "text": text,
            "bytes": text.len(),
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" },
        })
        .to_string();
        dispatch(state, METHOD_MUX_FRAME, payload.as_bytes()).expect("open terminal stream");
    }

    #[test]
    fn mux_frame_routes_adapter_stream_items_to_the_uplink_face() {
        // An adapter stream's uplink item forwards to webApi#uplink
        // outside the gateway lock; a plain mux stream's item does not
        // (the W4-c routing judgment).
        let state = scripeted_stream_state();
        register_follow_descriptor(&state);
        open_terminal_stream(&state, "term-attach-1");
        let item = serde_json::json!({
            "text": "{\"type\":\"item\",\"streamId\":\"term-attach-1\",\"value\":{\"type\":\"write\",\"sequence\":1,\"data\":\"ls\"}}",
            "bytes": 80,
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" }
        })
        .to_string();
        let reply = dispatch(&state, METHOD_MUX_FRAME, item.as_bytes()).expect("item");
        let value = frame_reply(&reply);
        assert!(
            value["close"].is_null(),
            "a deposited item does not close the socket: {value:?}"
        );
        // A plain mux stream's item still rides the mux table (budget
        // accounting only, no deposit).
        let plain = serde_json::json!({
            "text": "{\"type\":\"open\",\"streamId\":\"p1\",\"endpoint\":\"custom/x\",\"payload\":{}}",
            "bytes": 60,
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" }
        })
        .to_string();
        dispatch(&state, METHOD_MUX_FRAME, plain.as_bytes()).expect("plain open");
        let plain_item = serde_json::json!({
            "text": "{\"type\":\"item\",\"streamId\":\"p1\",\"value\":1}",
            "bytes": 40,
            "peer": { "id": "owner", "principal": "owner", "interactions": "answer" }
        })
        .to_string();
        let reply = dispatch(&state, METHOD_MUX_FRAME, plain_item.as_bytes()).expect("plain item");
        let value = frame_reply(&reply);
        assert!(
            value["close"].is_null(),
            "a plain item does not fail: {value:?}"
        );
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
            "bytes": 80,
            "peer": {"id": "p1", "principal": "owner", "interactions": "answer"}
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
        // The ready item is addressed to the CARRIER stream id the browser opened.
        assert_eq!(item["streamId"], "$e");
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
            "text": "{\"type\":\"open\",\"streamId\":\"$e\",\"endpoint\":\"$events\",\"payload\":{\"args\":{\"x\":1}}}",
            "peer": {"id": "p1", "principal": "owner", "interactions": "answer"}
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
            "text": "{\"type\":\"open\",\"streamId\":\"$e\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}",
            "peer": {"id": "p1", "principal": "owner", "interactions": "answer"}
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

    // ---- W2-c2: session.control broadcast -----------------------------

    /// Registers the `session/control` stream descriptor.
    fn register_control_descriptor(state: &ShellState) {
        let descriptor = serde_json::json!({
            "namespace": "session",
            "method": "control",
            "mode": "stream",
            "parameters": [],
            "cancellation": true
        })
        .to_string();
        dispatch(state, METHOD_REGISTER_ENDPOINT, descriptor.as_bytes())
            .expect("the control descriptor registers");
    }

    /// Opens a `session/control` stream as `stream_id` for the given peer.
    fn open_control(state: &ShellState, stream_id: &str, peer: &serde_json::Value) {
        let text = serde_json::json!({
            "type": "open",
            "streamId": stream_id,
            "endpoint": "session/control",
            "payload": { "args": {} }
        })
        .to_string();
        let payload = serde_json::json!({
            "text": text,
            "bytes": text.len(),
            "peer": peer,
        })
        .to_string();
        dispatch(state, METHOD_MUX_FRAME, payload.as_bytes()).expect("open control");
    }

    /// Polls the given ids and decodes every downlink.
    fn poll_frames(state: &ShellState, ids: &[&str]) -> Vec<Value> {
        let payload = serde_json::json!({ "streamIds": ids }).to_string();
        let reply = dispatch(state, super::METHOD_MUX_POLL, payload.as_bytes()).expect("poll");
        let out: Value = serde_json::from_slice(&reply).expect("poll JSON");
        out["downlinks"]
            .as_array()
            .expect("downlinks")
            .iter()
            .map(|text| serde_json::from_str(text.as_str().expect("text")).expect("frame JSON"))
            .collect()
    }

    fn owner_peer() -> serde_json::Value {
        serde_json::json!({ "id": "owner", "principal": "owner", "interactions": "answer" })
    }

    /// A host whose `remoteAccess#allows` admits only `sess-A` (a non-owner's
    /// per-session control filter). It also scripts the control stream-open.
    unsafe extern "C" fn control_filter_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // Keep the original byte pointer for the delegate call: the `&str`
        // rebinding below yields a slice whose `as_ptr()` is the same bytes but is
        // easy to misuse, so the raw pointer is captured first.
        let service_ptr = service;
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(service, service_len))
        };
        if service == fr_wire::services::remote_access::SERVICE_NAME {
            // SAFETY: `in_data` is valid for `in_len` bytes per the host contract.
            let request: Value =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                    .unwrap_or(Value::Null);
            // `decide` gates the open (a global `session/control` action) and is
            // allowed; `allows` filters the per-session blocks/frames and admits
            // only `sess-A`. dsh `control` carries no resources, so the open itself
            // is a global decision and the per-session `allows()` is the in-stream
            // refinement.
            let reply = if method == fr_wire::services::remote_access::METHOD_DECIDE {
                serde_json::json!({ "allow": true }).to_string()
            } else {
                let id = request["resource"]["id"].as_str().unwrap_or_default();
                serde_json::json!({ "allow": id == "sess-A" }).to_string()
            };
            let bytes = reply.as_bytes();
            if bytes.len() > cap {
                return 1;
            }
            // SAFETY: capacity was checked.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
                *out_len = bytes.len();
            }
            return 0;
        }
        // Everything else (the adapter stream-open) rides the shared script,
        // with the original byte pointer/len.
        // SAFETY: forwarding the host-provided pointers/lengths to another export
        // with the same contract.
        unsafe {
            stream_require(
                host,
                service_ptr,
                service_len,
                method,
                in_data,
                in_len,
                out_buf,
                cap,
                out_len,
            )
        }
    }

    fn filtering_control_state() -> ShellState {
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: control_filter_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        ShellState::new(
            Some(host),
            DEFAULT_STREAM_INBOX_BYTES,
            super::DEFAULT_HEARTBEAT_INTERVAL_MS,
        )
    }

    fn guest_peer() -> serde_json::Value {
        serde_json::json!({ "id": "g1", "principal": "guest", "interactions": "none" })
    }

    #[test]
    fn control_baseline_filters_sessions_for_a_non_owner() {
        // A non-owner's baseline keeps only the sessions `remoteAccess#allows`
        // admits; the block it cannot see is dropped.
        let state = filtering_control_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &guest_peer());
        let opening = poll_frames(&state, &["c1"]);
        assert_eq!(opening.len(), 1);
        let projections = &opening[0]["value"]["value"]["projections"];
        assert!(
            projections.get("sess-A").is_some(),
            "the visible session is kept"
        );
        assert!(
            projections.get("sess-B").is_none(),
            "the hidden session is dropped"
        );
    }

    #[test]
    fn control_broadcast_filters_frames_for_a_non_owner() {
        // A projection change on a session the non-owner cannot see must not
        // reach the stream; a visible session's change must.
        let state = filtering_control_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &guest_peer());
        let _ = poll_frames(&state, &["c1"]); // drain the baseline
        let hidden = serde_json::json!({
            "sessionId": "sess-B", "key": "plan", "value": {}, "seq": 1
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, hidden.as_bytes());
        let visible = serde_json::json!({
            "sessionId": "sess-A", "key": "plan", "value": { "steps": [] }, "seq": 2
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, visible.as_bytes());
        let frames = poll_frames(&state, &["c1"]);
        assert_eq!(frames.len(), 1, "only the visible session's frame");
        assert_eq!(frames[0]["value"]["sessionId"], "sess-A");
    }

    #[test]
    fn control_opens_with_the_baseline_then_receives_a_broadcast() {
        let state = scripeted_stream_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &owner_peer());
        // The baseline frame is the control open's only opening frame.
        let opening = poll_frames(&state, &["c1"]);
        assert_eq!(opening.len(), 1, "one baseline frame");
        assert_eq!(opening[0]["value"]["type"], "baseline");
        assert_eq!(
            opening[0]["value"]["value"]["projections"]
                .as_object()
                .map(serde_json::Map::len),
            Some(2),
            "the owner sees every session block"
        );
        // A projection change broadcasts a replacement frame to the stream.
        // The event already carries the WIRE value (the registrant's own view
        // endpoint ran on the owner side), so the gateway relays it verbatim.
        let event = serde_json::json!({
            "sessionId": "sess-A", "key": "plan",
            "value": { "active": true, "pending": true }, "seq": 7
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, event.as_bytes());
        let frames = poll_frames(&state, &["c1"]);
        assert_eq!(frames.len(), 1, "one replacement frame");
        let projection = &frames[0]["value"];
        assert_eq!(projection["type"], "projection");
        assert_eq!(projection["sessionId"], "sess-A");
        assert_eq!(projection["key"], "plan");
        assert_eq!(projection["seq"], 7);
        assert_eq!(
            projection["value"],
            serde_json::json!({ "active": true, "pending": true }),
            "the client view crop: {projection}"
        );
    }

    #[test]
    fn control_broadcasts_a_replacement_frame_for_a_changed_projection() {
        // The owner path: a projection change on any session is delivered as a
        // `{type:'projection'}` replacement frame carrying the new client
        // view + seq (the event payload is the host fold state).
        let state = scripeted_stream_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &owner_peer());
        let _ = poll_frames(&state, &["c1"]); // drain the baseline
        let event = serde_json::json!({
            "sessionId": "sess-A", "key": "plan",
            "value": { "active": true, "pending": true }, "seq": 7
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, event.as_bytes());
        let frames = poll_frames(&state, &["c1"]);
        assert_eq!(frames.len(), 1, "one replacement frame");
        let frame = &frames[0]["value"];
        assert_eq!(frame["type"], "projection");
        assert_eq!(frame["sessionId"], "sess-A");
        assert_eq!(frame["key"], "plan");
        assert_eq!(
            frame["value"],
            serde_json::json!({ "active": true, "pending": true }),
            "the wire value relays verbatim: {frame}"
        );
        assert_eq!(frame["seq"], 7);
    }

    #[test]
    fn control_drops_frames_for_sessions_the_principal_cannot_see() {
        // The non-owner path: a hidden session's change is dropped, a visible one
        // is delivered (no placeholder frame for the hidden one).
        let state = filtering_control_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &guest_peer());
        let _ = poll_frames(&state, &["c1"]); // drain the baseline
        let hidden = serde_json::json!({
            "sessionId": "sess-B", "key": "plan", "value": {}, "seq": 1
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, hidden.as_bytes());
        let frames = poll_frames(&state, &["c1"]);
        assert!(
            frames.is_empty(),
            "a hidden session's frame is not delivered"
        );
        let visible = serde_json::json!({
            "sessionId": "sess-A", "key": "plan", "value": {}, "seq": 2
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, visible.as_bytes());
        let frames = poll_frames(&state, &["c1"]);
        assert_eq!(frames.len(), 1, "the visible session's frame is delivered");
        assert_eq!(frames[0]["value"]["sessionId"], "sess-A");
    }

    #[test]
    fn control_baseline_is_not_filtered_for_the_owner() {
        // The owner sees every session without any access call (session_allowed
        // short-circuits the owner before the outbound `allows`).
        let state = scripeted_stream_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &owner_peer());
        let opening = poll_frames(&state, &["c1"]);
        let projections = &opening[0]["value"]["value"]["projections"];
        assert!(projections.get("sess-A").is_some());
        assert!(projections.get("sess-B").is_some());
    }

    #[test]
    fn a_control_stream_is_not_terminated_by_a_durable_seq_gap() {
        // A control tail carries no seq continuity: an unrelated `session/event`
        // must not end it (deliver_event skips non-Follow subscriptions).
        let state = scripeted_stream_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &owner_peer());
        let _ = poll_frames(&state, &["c1"]); // drain the baseline
        let event = serde_json::json!({
            "sessionId": "sess-A",
            "event": { "type": "user/message", "seq": 5, "data": {} }
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_SESSION_EVENT, event.as_bytes());
        // No frame queued (control is not a durable follower), and the stream is
        // still open (not terminated with an end/error).
        let frames = poll_frames(&state, &["c1"]);
        assert!(
            frames.is_empty(),
            "no durable frame reaches a control stream"
        );
        assert!(
            state.gateway().streams.is_open("c1"),
            "the control stream stays open"
        );
    }

    #[test]
    fn a_cancelled_control_stream_receives_no_more_frames() {
        let state = scripeted_stream_state();
        register_control_descriptor(&state);
        open_control(&state, "c1", &owner_peer());
        let _ = poll_frames(&state, &["c1"]); // drain the baseline
        let cancel = serde_json::json!({
            "text": "{\"type\":\"cancel\",\"streamId\":\"c1\"}", "bytes": 30
        })
        .to_string();
        dispatch(&state, METHOD_MUX_FRAME, cancel.as_bytes()).expect("cancel");
        let event = serde_json::json!({
            "sessionId": "sess-A", "key": "plan", "value": {}, "seq": 9
        })
        .to_string();
        dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, event.as_bytes());
        let frames = poll_frames(&state, &["c1"]);
        assert!(frames.is_empty(), "a cancelled control stream gets nothing");
    }

    // ---- W2-d: $events bridge identity / policy / downlink ---------------

    use std::sync::Mutex;
    static DECIDE_ALLOW: Mutex<bool> = Mutex::new(true);
    static DECIDE_FAILS: Mutex<bool> = Mutex::new(false);
    static EMITTED: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());
    /// Serializes the bridge tests that share the process-global decider flags
    /// and emit log (the test threads run in parallel otherwise).
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    unsafe extern "C" fn bridge_require(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(service, service_len))
        };
        if service == "remoteAccess" && method == fr_wire::services::remote_access::METHOD_DECIDE {
            if *DECIDE_FAILS.lock().expect("decide-fails") {
                return 1; // STATUS_FAILED
            }
            let allow = *DECIDE_ALLOW.lock().expect("decide-allow");
            let reply = if allow {
                serde_json::json!({ "allow": true })
            } else {
                serde_json::json!({ "deny": true, "reason": "test-deny" })
            }
            .to_string();
            let bytes = reply.as_bytes();
            if bytes.len() > cap {
                return 1;
            }
            // SAFETY: capacity checked.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
                *out_len = bytes.len();
            }
            return 0;
        }
        1
    }

    unsafe extern "C" fn bridge_emit(
        _host: *mut std::os::raw::c_void,
        event: *const u8,
        event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let name =
            unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(event, event_len)) }
                .to_owned();
        let value: Value = if payload_len == 0 || payload.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a valid pointer.
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(payload, payload_len) })
                .unwrap_or(Value::Null)
        };
        EMITTED.lock().expect("emitted").push((name, value));
        0
    }

    fn bridge_state() -> super::ShellState {
        *DECIDE_ALLOW.lock().expect("allow") = true;
        *DECIDE_FAILS.lock().expect("fails") = false;
        EMITTED.lock().expect("emitted").clear();
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: bridge_require,
            emit: bridge_emit,
            ..fr_wire::vtable::inert_host_exports()
        };
        super::ShellState::new(
            Some(host),
            DEFAULT_STREAM_INBOX_BYTES,
            super::DEFAULT_HEARTBEAT_INTERVAL_MS,
        )
    }

    fn peer_doc(principal: &str, interactions: &str) -> Value {
        serde_json::json!({ "id": "peer-1", "principal": principal, "interactions": interactions })
    }

    fn open_events(state: &super::ShellState, stream_id: &str, peer: Option<Value>) -> Value {
        let text = format!(
            "{{\"type\":\"open\",\"streamId\":\"{stream_id}\",\"endpoint\":\"$events\",\"payload\":{{\"args\":{{}}}}}}"
        );
        let mut doc = serde_json::json!({ "text": text, "bytes": text.len() });
        if let Some(peer) = peer {
            doc["peer"] = peer;
        }
        let reply = dispatch(state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("open");
        frame_reply(&reply)
    }

    fn register_source(state: &super::ShellState) {
        let source = serde_json::json!({ "home": "/home/u" }).to_string();
        dispatch(state, METHOD_REGISTER_EVENTS, source.as_bytes()).expect("source");
    }

    fn drain(state: &super::ShellState, ids: &[&str]) -> Value {
        let payload = serde_json::json!({ "streamIds": ids }).to_string();
        let reply = dispatch(state, super::METHOD_MUX_POLL, payload.as_bytes()).expect("mux-poll");
        serde_json::from_slice(&reply).expect("poll JSON")
    }

    #[test]
    fn a_stream_open_uses_the_carrier_peer_not_the_browser_claim() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let reply = open_events(&state, "$e", Some(peer_doc("owner", "answer")));
        let item: Value =
            serde_json::from_str(reply["downlinks"][0].as_str().expect("text")).expect("item");
        assert_eq!(item["type"], "item", "ready opens the generation");
        let live: Value =
            serde_json::from_slice(&dispatch(&state, METHOD_HAS_LIVE_CLIENT, b"").expect("live"))
                .expect("live JSON");
        assert_eq!(live["live"], true);
    }

    #[test]
    fn an_events_open_without_a_carrier_peer_is_peer_disposed() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let reply = open_events(&state, "$e", None);
        let frame: Value =
            serde_json::from_str(reply["downlinks"][0].as_str().expect("text")).expect("error");
        assert_eq!(frame["type"], "error");
        assert_eq!(frame["error"]["code"], "gateway/peer-disposed");
        let live: Value =
            serde_json::from_slice(&dispatch(&state, METHOD_HAS_LIVE_CLIENT, b"").expect("live"))
                .expect("live JSON");
        assert_eq!(live["live"], false);
    }

    #[test]
    fn an_events_open_without_answer_interactions_is_forbidden() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let reply = open_events(&state, "$e", Some(peer_doc("owner", "none")));
        let frame: Value =
            serde_json::from_str(reply["downlinks"][0].as_str().expect("text")).expect("error");
        assert_eq!(frame["error"]["code"], "gateway/interactions-forbidden");
    }

    #[test]
    fn an_events_open_with_non_empty_args_is_arguments_invalid() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let text =
            "{\"type\":\"open\",\"streamId\":\"$e\",\"endpoint\":\"$events\",\"payload\":{\"args\":{\"x\":1}}}"
                .to_owned();
        let doc = serde_json::json!({
            "text": text, "bytes": text.len(),
            "peer": peer_doc("owner", "answer")
        });
        let reply = frame_reply(
            &dispatch(&state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("open"),
        );
        let frame: Value =
            serde_json::from_str(reply["downlinks"][0].as_str().expect("text")).expect("error");
        assert_eq!(frame["error"]["code"], "gateway/arguments-invalid");
    }

    #[test]
    fn only_owner_generations_receive_waterfall_frames() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$owner", Some(peer_doc("owner", "answer")));
        let nonowner =
            serde_json::json!({ "id": "peer-2", "principal": "guest", "interactions": "answer" });
        let second = "{\"type\":\"open\",\"streamId\":\"$guest\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}".to_owned();
        let doc = serde_json::json!({ "text": second, "bytes": second.len(), "peer": nonowner });
        dispatch(&state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("guest open");
        let start =
            serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
                .to_string();
        let reply: Value = serde_json::from_slice(
            &dispatch(&state, super::METHOD_START_WATERFALL, start.as_bytes()).expect("start"),
        )
        .expect("start JSON");
        assert_eq!(reply["holders"], 1, "only the owner generation holds it");
        let guest = drain(&state, &["$guest"]);
        assert_eq!(
            guest["downlinks"].as_array().map_or(0, Vec::len),
            0,
            "the non-owner generation receives no waterfall"
        );
        let owner = drain(&state, &["$owner"]);
        assert_eq!(
            owner["downlinks"].as_array().map_or(0, Vec::len),
            1,
            "the owner generation receives the waterfall"
        );
    }

    #[test]
    fn has_live_client_counts_only_answering_owner_generations() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let nonowner =
            serde_json::json!({ "id": "peer-g", "principal": "guest", "interactions": "answer" });
        let text = "{\"type\":\"open\",\"streamId\":\"$g\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}".to_owned();
        let doc = serde_json::json!({ "text": text, "bytes": text.len(), "peer": nonowner });
        dispatch(&state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("guest open");
        let live: Value =
            serde_json::from_slice(&dispatch(&state, METHOD_HAS_LIVE_CLIENT, b"").expect("live"))
                .expect("live JSON");
        assert_eq!(live["live"], false, "a non-owner generation does not count");
        open_events(&state, "$o", Some(peer_doc("owner", "answer")));
        let live: Value =
            serde_json::from_slice(&dispatch(&state, METHOD_HAS_LIVE_CLIENT, b"").expect("live"))
                .expect("live JSON");
        assert_eq!(live["live"], true);
    }

    #[test]
    fn an_owner_generation_receives_every_broadcast_frame() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$o", Some(peer_doc("owner", "answer")));
        let _ = drain(&state, &["$o"]);
        let payload = serde_json::json!({
            "event": "api-session/status",
            "args": ["sess-1", true]
        })
        .to_string();
        dispatch(&state, super::METHOD_BROADCAST_EVENT, payload.as_bytes()).expect("broadcast");
        let polled = drain(&state, &["$o"]);
        let frames = polled["downlinks"].as_array().expect("array");
        assert_eq!(frames.len(), 1, "the owner receives the emit");
        let item: Value = serde_json::from_str(frames[0].as_str().expect("text")).expect("item");
        assert_eq!(item["value"]["type"], "emit");
        assert_eq!(item["value"]["event"], "api-session/status");
    }

    #[test]
    fn a_denied_non_owner_generation_receives_no_broadcast_frame() {
        let _guard = serial();
        let state = bridge_state();
        *DECIDE_ALLOW.lock().expect("allow") = false;
        register_source(&state);
        open_events(&state, "$o", Some(peer_doc("owner", "answer")));
        let nonowner =
            serde_json::json!({ "id": "peer-g", "principal": "guest", "interactions": "answer" });
        let text = "{\"type\":\"open\",\"streamId\":\"$g\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}".to_owned();
        let doc = serde_json::json!({ "text": text, "bytes": text.len(), "peer": nonowner });
        dispatch(&state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("guest open");
        let _ = drain(&state, &["$o", "$g"]);
        let payload = serde_json::json!({
            "event": "api-session/status",
            "args": ["sess-1", true]
        })
        .to_string();
        dispatch(&state, super::METHOD_BROADCAST_EVENT, payload.as_bytes()).expect("broadcast");
        let guest = drain(&state, &["$g"]);
        assert_eq!(
            guest["downlinks"].as_array().map_or(0, Vec::len),
            0,
            "the denied non-owner receives nothing (no placeholder)"
        );
        let owner = drain(&state, &["$o"]);
        assert_eq!(
            owner["downlinks"].as_array().map_or(0, Vec::len),
            1,
            "the owner still receives it"
        );
    }

    #[test]
    fn a_decider_failure_drops_the_frame_for_the_non_owner() {
        let _guard = serial();
        let state = bridge_state();
        *DECIDE_FAILS.lock().expect("fails") = true;
        register_source(&state);
        open_events(&state, "$o", Some(peer_doc("owner", "answer")));
        let nonowner =
            serde_json::json!({ "id": "peer-g", "principal": "guest", "interactions": "answer" });
        let text = "{\"type\":\"open\",\"streamId\":\"$g\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}".to_owned();
        let doc = serde_json::json!({ "text": text, "bytes": text.len(), "peer": nonowner });
        dispatch(&state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("guest open");
        let _ = drain(&state, &["$o", "$g"]);
        let payload = serde_json::json!({
            "event": "commands/change",
            "args": []
        })
        .to_string();
        dispatch(&state, super::METHOD_BROADCAST_EVENT, payload.as_bytes()).expect("broadcast");
        let guest = drain(&state, &["$g"]);
        assert_eq!(
            guest["downlinks"].as_array().map_or(0, Vec::len),
            0,
            "a decider failure drops the frame fail-closed"
        );
        let owner = drain(&state, &["$o"]);
        assert_eq!(
            owner["downlinks"].as_array().map_or(0, Vec::len),
            1,
            "the owner (no policy) still receives it"
        );
    }

    #[test]
    fn an_events_downlink_that_overflows_ends_the_generation() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$o", Some(peer_doc("owner", "answer")));
        let _ = drain(&state, &["$o"]);
        // Broadcast a large payload repeatedly without polling: the downlink
        // queue must be bounded (past the mux inbox cap the generation ends).
        let big = "x".repeat(crate::mux::DEFAULT_STREAM_INBOX_BYTES / 2);
        for _ in 0..4 {
            let payload =
                serde_json::json!({ "event": "api-session/status", "args": ["s", true, big] })
                    .to_string();
            dispatch(&state, super::METHOD_BROADCAST_EVENT, payload.as_bytes()).expect("broadcast");
        }
        // The generation was dropped once its queue overflowed.
        let present = state.gateway().events_streams.contains_key("$o");
        assert!(
            !present,
            "an overflowing $events downlink ends the generation"
        );
    }

    #[test]
    fn a_broadcast_with_no_answering_generation_is_a_no_op() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let payload = serde_json::json!({ "event": "commands/change", "args": [] }).to_string();
        let reply =
            dispatch(&state, super::METHOD_BROADCAST_EVENT, payload.as_bytes()).expect("broadcast");
        let value = frame_reply(&reply);
        assert_eq!(value["downlinks"].as_array().map_or(0, Vec::len), 0);
    }

    fn event_result_payload(
        peer: &Value,
        client_id: &str,
        event_id: &str,
        outcome: &Value,
    ) -> Value {
        let envelope = serde_json::json!({
            "type": "client-request",
            "rpcId": "r1",
            "method": "$events/result",
            "payload": { "args": {
                "clientId": client_id,
                "eventId": event_id,
                "outcome": outcome.clone(),
            }}
        });
        let body = fr_wire::base64::encode_base64(envelope.to_string().as_bytes());
        serde_json::json!({
            "method": "POST",
            "path": "/api/$events/result",
            "headers": [["content-type", "application/json"]],
            "body": body,
            "peer": peer.clone(),
        })
    }

    fn call_event_result(state: &super::ShellState, doc: &Value) -> Value {
        let reply = dispatch(
            state,
            super::METHOD_RPC_DISPATCH,
            doc.to_string().as_bytes(),
        )
        .expect("rpc dispatch");
        let reply: Value = serde_json::from_slice(&reply).expect("route reply");
        let body =
            fr_wire::base64::decode_base64(reply["body"].as_str().expect("body")).expect("base64");
        serde_json::from_slice(&body).expect("projected body")
    }

    #[test]
    fn a_non_owner_event_result_is_invocation_unavailable() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let nonowner =
            serde_json::json!({ "id": "peer-g", "principal": "guest", "interactions": "answer" });
        let text = "{\"type\":\"open\",\"streamId\":\"$g\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}".to_owned();
        let open = serde_json::json!({ "text": text, "bytes": text.len(), "peer": nonowner });
        dispatch(&state, METHOD_MUX_FRAME, open.to_string().as_bytes()).expect("guest open");
        let reply = call_event_result(
            &state,
            &event_result_payload(
                &nonowner,
                "events-1",
                "event-1",
                &serde_json::json!({"kind":"next"}),
            ),
        );
        assert_eq!(reply["result"]["ok"], false);
        assert_eq!(
            reply["result"]["error"]["code"],
            "gateway/invocation-unavailable"
        );
    }

    #[test]
    fn an_event_result_without_a_carrier_peer_is_peer_disposed() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let mut doc = event_result_payload(
            &serde_json::json!({}),
            "events-1",
            "event-1",
            &serde_json::json!({"kind":"next"}),
        );
        doc.as_object_mut().expect("obj").remove("peer");
        let reply = call_event_result(&state, &doc);
        assert_eq!(reply["result"]["ok"], false);
        assert_eq!(reply["result"]["error"]["code"], "gateway/peer-disposed");
    }

    #[test]
    fn an_owner_result_settles_the_waterfall_and_cancels_other_holders() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$a", Some(peer_doc("owner", "answer")));
        let second = "{\"type\":\"open\",\"streamId\":\"$b\",\"endpoint\":\"$events\",\"payload\":{\"args\":{}}}".to_owned();
        let doc = serde_json::json!({ "text": second, "bytes": second.len(), "peer": peer_doc("owner", "answer") });
        dispatch(&state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("open b");
        let _ = drain(&state, &["$a", "$b"]);
        let start =
            serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
                .to_string();
        let started: Value = serde_json::from_slice(
            &dispatch(&state, super::METHOD_START_WATERFALL, start.as_bytes()).expect("start"),
        )
        .expect("start JSON");
        assert_eq!(started["holders"], 2);
        let event_id = started["eventId"].as_str().expect("event id").to_owned();
        let _ = drain(&state, &["$a", "$b"]);
        let reply = call_event_result(
            &state,
            &event_result_payload(
                &peer_doc("owner", "answer"),
                "events-1",
                &event_id,
                &serde_json::json!({"kind":"result","value":"allow"}),
            ),
        );
        assert_eq!(reply["result"]["ok"], true, "{reply}");
        let other = drain(&state, &["$b"]);
        let frames = other["downlinks"].as_array().expect("array");
        assert_eq!(frames.len(), 1, "one cancel");
        let item: Value = serde_json::from_str(frames[0].as_str().expect("text")).expect("item");
        assert_eq!(item["value"]["type"], "cancel");
        // The settlement is recorded for the answerer's `take-settled` pull.
        let drained = take_settled(&state);
        let rows = drained["settled"].as_array().expect("array");
        assert!(
            rows.iter().any(|row| row["eventId"] == event_id.as_str()),
            "settled queue: {rows:?}"
        );
    }

    #[test]
    fn a_next_result_delegates_and_settles_when_no_other_holder_remains() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$a", Some(peer_doc("owner", "answer")));
        let _ = drain(&state, &["$a"]);
        let start =
            serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
                .to_string();
        let started: Value = serde_json::from_slice(
            &dispatch(&state, super::METHOD_START_WATERFALL, start.as_bytes()).expect("start"),
        )
        .expect("start JSON");
        assert_eq!(started["holders"], 1, "the sole generation holds it");
        let event_id = started["eventId"].as_str().expect("event id").to_owned();
        let _ = drain(&state, &["$a"]);
        // The sole holder replies `next`: the event settles (no other holder).
        let reply = call_event_result(
            &state,
            &event_result_payload(
                &peer_doc("owner", "answer"),
                "events-1",
                &event_id,
                &serde_json::json!({"kind":"next"}),
            ),
        );
        assert_eq!(reply["result"]["ok"], true, "{reply}");
        // It settled: the pull drains a `next` outcome.
        let drained = take_settled(&state);
        let rows = drained["settled"].as_array().expect("array");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["outcome"]["kind"], "next");
    }

    #[test]
    fn an_event_result_from_a_foreign_peer_is_forbidden() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$a", Some(peer_doc("owner", "answer")));
        let _ = drain(&state, &["$a"]);
        let start =
            serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
                .to_string();
        let started: Value = serde_json::from_slice(
            &dispatch(&state, super::METHOD_START_WATERFALL, start.as_bytes()).expect("start"),
        )
        .expect("start JSON");
        let event_id = started["eventId"].as_str().expect("event id").to_owned();
        let _ = drain(&state, &["$a"]);
        let foreign = serde_json::json!({ "id": "other-peer", "principal": "owner", "interactions": "answer" });
        let reply = call_event_result(
            &state,
            &event_result_payload(
                &foreign,
                "events-1",
                &event_id,
                &serde_json::json!({"kind":"next"}),
            ),
        );
        assert_eq!(reply["result"]["ok"], false);
        assert_eq!(
            reply["result"]["error"]["code"],
            "gateway/interactions-forbidden"
        );
    }

    #[test]
    fn an_event_result_for_an_unknown_generation_is_refused() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        let reply = call_event_result(
            &state,
            &event_result_payload(
                &peer_doc("owner", "answer"),
                "no-such-generation",
                "no-such-event",
                &serde_json::json!({"kind":"next"}),
            ),
        );
        assert_eq!(reply["result"]["ok"], false);
    }

    fn take_settled(state: &super::ShellState) -> Value {
        let reply = dispatch(state, super::METHOD_TAKE_SETTLED, b"").expect("take-settled");
        serde_json::from_slice(&reply).expect("take-settled JSON")
    }

    #[test]
    fn a_settled_waterfall_is_drained_by_take_settled() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$a", Some(peer_doc("owner", "answer")));
        let _ = drain(&state, &["$a"]);
        let start =
            serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
                .to_string();
        let started: Value = serde_json::from_slice(
            &dispatch(&state, super::METHOD_START_WATERFALL, start.as_bytes()).expect("start"),
        )
        .expect("start JSON");
        let event_id = started["eventId"].as_str().expect("event id").to_owned();
        let _ = drain(&state, &["$a"]);
        // Nothing settled yet.
        assert_eq!(
            take_settled(&state)["settled"].as_array().map(Vec::len),
            Some(0)
        );
        // The browser answers.
        let reply = call_event_result(
            &state,
            &event_result_payload(
                &peer_doc("owner", "answer"),
                "events-1",
                &event_id,
                &serde_json::json!({"kind":"result","value":"allow"}),
            ),
        );
        assert_eq!(reply["result"]["ok"], true, "{reply}");
        // The pull drains the settlement once.
        let drained = take_settled(&state);
        let rows = drained["settled"].as_array().expect("array");
        assert_eq!(rows.len(), 1, "one settlement");
        assert_eq!(rows[0]["eventId"], event_id.as_str());
        assert_eq!(rows[0]["outcome"]["kind"], "result");
        // A second pull is empty (drained).
        assert_eq!(
            take_settled(&state)["settled"].as_array().map(Vec::len),
            Some(0)
        );
    }

    #[test]
    fn a_socket_close_settles_a_pending_waterfall_as_a_null_outcome() {
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$a", Some(peer_doc("owner", "answer")));
        let start =
            serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
                .to_string();
        let started: Value = serde_json::from_slice(
            &dispatch(&state, super::METHOD_START_WATERFALL, start.as_bytes()).expect("start"),
        )
        .expect("start JSON");
        let event_id = started["eventId"].as_str().expect("event id").to_owned();
        let close = serde_json::json!({ "streamIds": ["$a"] }).to_string();
        dispatch(&state, METHOD_MUX_CLOSE, close.as_bytes()).expect("close");
        let drained = take_settled(&state);
        let rows = drained["settled"].as_array().expect("array");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["eventId"], event_id.as_str());
        assert!(
            rows[0]["outcome"].is_null(),
            "a cancelled waterfall has no outcome"
        );
    }
    #[test]
    fn broadcast_listened_events_carries_the_schedule_edge() {
        // The W4-b edge: the schedule/changed row flipped Live (the
        // fr-schedule producer), so the whitelist carries 13 entries and
        // the schedule edge sits in the forwarded set (the same truth
        // the fr-wire provision audit pins).
        let events = broadcast_listened_events();
        assert_eq!(events.len(), 13, "the whitelist has 13 entries");
        assert!(
            events.contains(&"schedule/changed"),
            "the schedule change edge is forwarded: {events:?}"
        );
    }

    #[test]
    fn the_descriptor_listen_map_covers_every_broadcast_id() {
        // The W2-d lock-order fix moved the broadcast origin here: every id the
        // descriptor binds at or above EVENT_BROADCAST_BASE must resolve back
        // to its whitelist event name (a mapping drift would silently drop the
        // browser's forwarded emits), and every live emit of the whitelist
        // must be bound.
        let document: Value =
            serde_json::from_str(&super::descriptor_json()).expect("descriptor JSON");
        let listen = document["listen"].as_object().expect("listen map");
        let events = super::broadcast_listened_events();
        assert_eq!(
            events.len(),
            13,
            "the live emit whitelist has 13 entries (6 live + 5 api-session + 2 new-emit notifications)"
        );
        for (index, event) in events.iter().enumerate() {
            let id = super::EVENT_BROADCAST_BASE + u32::try_from(index).expect("index fits u32");
            assert_eq!(
                listen.get(*event).and_then(Value::as_u64),
                Some(u64::from(id)),
                "listen binds {event} to {id}"
            );
            assert_eq!(
                super::broadcast_event_name(id),
                Some(*event),
                "id {id} resolves back to {event}"
            );
        }
        // An id past the bound range resolves to nothing (fail-closed).
        let past =
            super::EVENT_BROADCAST_BASE + u32::try_from(events.len()).expect("count fits u32");
        assert_eq!(super::broadcast_event_name(past), None);
    }

    #[test]
    fn a_self_listened_bus_event_reaches_the_open_generation() {
        // The migrated broadcast path end to end: a bus emit of a whitelisted
        // event (id EVENT_BROADCAST_BASE = api-session/activity, the first
        // whitelist entry) lands on the owner generation's downlink with the
        // same emit frame the old cross-instance broadcast-event face queued.
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$o", Some(peer_doc("owner", "answer")));
        let _ = drain(&state, &["$o"]);
        // The bus payload shape fr-web-api emits for api-session/* (the
        // whitelist index 1 — `agent-preset/selected` (W3-b) is index 0).
        let payload = serde_json::json!({ "args": ["sess-1", true] }).to_string();
        dispatch_on_event(&state, super::EVENT_BROADCAST_BASE + 1, payload.as_bytes());
        let polled = drain(&state, &["$o"]);
        let frames = polled["downlinks"].as_array().expect("array");
        assert_eq!(frames.len(), 1, "the owner receives the emit: {polled}");
        let item: Value = serde_json::from_str(frames[0].as_str().expect("text")).expect("item");
        assert_eq!(item["value"]["type"], "emit");
        assert_eq!(item["value"]["event"], "api-session/activity");
        assert_eq!(item["value"]["args"], serde_json::json!(["sess-1", true]));
    }

    #[test]
    fn a_self_listened_kernel_event_wraps_a_bare_payload_as_one_arg() {
        // The four live kernel emits arrive as a bare payload (no `args` key):
        // the gateway wraps the whole payload as a single argument, the same
        // fallback the migrated fr-web-api forward used.
        let _guard = serial();
        let state = bridge_state();
        register_source(&state);
        open_events(&state, "$o", Some(peer_doc("owner", "answer")));
        let _ = drain(&state, &["$o"]);
        // The commands/change listener id (the forwarded-emit order:
        // agent-preset/selected at 0, the five api-session at 1-5, then
        // commands/change at 6 — the two credentials edges follow at 7/8).
        let id = super::EVENT_BROADCAST_BASE + 6;
        let payload = serde_json::json!({ "commands": [] }).to_string();
        dispatch_on_event(&state, id, payload.as_bytes());
        let polled = drain(&state, &["$o"]);
        let frames = polled["downlinks"].as_array().expect("array");
        assert_eq!(frames.len(), 1, "the owner receives the emit: {polled}");
        let item: Value = serde_json::from_str(frames[0].as_str().expect("text")).expect("item");
        assert_eq!(item["value"]["event"], "commands/change");
        assert_eq!(
            item["value"]["args"],
            serde_json::json!([{ "commands": [] }])
        );
    }

    #[test]
    fn a_broadcast_listener_id_past_the_whitelist_is_refused() {
        // A listener id beyond the whitelist resolves to no event name: the
        // arm fails loud instead of broadcasting an arbitrary payload.
        let _guard = serial();
        let state = bridge_state();
        let past = super::EVENT_BROADCAST_BASE
            + u32::try_from(super::broadcast_listened_events().len()).expect("count fits u32");
        let payload = serde_json::json!({ "args": [] }).to_string();
        let handle = std::ptr::from_ref(&state)
            .cast::<std::os::raw::c_void>()
            .cast_mut();
        let mut buffer = vec![0_u8; 1024];
        let mut len = 0_usize;
        // SAFETY: the pointer is our own live `ShellState`; the buffers are ours.
        let status = unsafe {
            super::on_event(
                handle,
                past,
                0,
                payload.as_ptr(),
                payload.len(),
                0,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut len,
            )
        };
        assert_ne!(status, dougong_abi::STATUS_OK);
    }
}
