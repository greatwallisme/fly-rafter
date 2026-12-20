use super::PLUGIN_NAME;
use crate::access::denied_details;
use crate::events::EventFrame;
use crate::events::EventHub;
use crate::frames::ServerFrame;
use crate::mux::MuxState;
use crate::rpc;
use crate::rpc::Seat;
use crate::schema_gate::EndpointDescriptor;
use crate::wire_faces::Vtable;
use crate::wire_faces::WireDecider;
use crate::wire_faces::WireResourceReader;
use crate::wire_faces::WireRpcCaller;
use dougong_abi::HostExports;
use fr_wire::access::Principal;
use serde_json::Value;
use serde_json::json;
use std::sync::Mutex;

/// One gate: the mux table + the event hub + the descriptor/event registries
/// under one lock so a frame round trip is atomic.
#[derive(Debug)]
pub(super) struct Gateway {
    pub(super) mux: MuxState,
    pub(super) hub: EventHub,
    pub(super) descriptors: std::collections::BTreeMap<String, EndpointDescriptor>,
    /// The carrier stream id -> generation id map for `$events` generations (so
    /// a later `$events/result` or close can find the generation, and a
    /// downlink frame can be addressed to the id the browser polled).
    pub(super) events_streams: std::collections::BTreeMap<String, String>,
    /// The pending `$events` downlink frames, keyed by the CARRIER stream id the
    /// browser opened (never the generation id — the browser polls the id it
    /// sent in its `open`). A cross-dylib call cannot push to a socket, so these
    /// wait for the carrier's `mux-poll`, exactly like a stream endpoint's queue.
    pub(super) events_downlink:
        std::collections::BTreeMap<String, std::collections::VecDeque<String>>,
    /// Settled waterfalls not yet drained by an answerer's `take-settled` pull
    /// (the bridge polls this rather than being woken by a callback, which a
    /// per-instance lock would turn into a deadlock).
    pub(super) settled: Vec<crate::events::Settled>,
    /// The per-stream downlink queues plus the assistant fold
    /// (REQ-FR-WEB-SESSION-STREAM-2/4).
    pub(super) streams: crate::streams::StreamTable,
}

impl Gateway {
    pub(super) fn new(inbox_bytes: usize) -> Self {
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
    pub(super) fn carrier_stream(&self, client_id: &str) -> Option<&String> {
        self.events_streams
            .iter()
            .find(|(_, generation)| generation.as_str() == client_id)
            .map(|(carrier, _)| carrier)
    }

    /// Queues one frame on the `$events` downlink of the generation named by
    /// `client_id`, addressed to that generation's carrier stream id. A closed
    /// generation (its socket ended) drops the frame silently.
    pub(super) fn queue_event_frame(&mut self, client_id: &str, frame: &EventFrame) {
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

/// The shell state.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (kept for the W1-d dispatch bridge).
    pub host: Option<HostExports>,
    /// The gate state behind one mutex (the frame round trip is atomic).
    pub(super) gateway: Mutex<Gateway>,
    /// The inbox budget the mux table enforces (from the gateway row config).
    pub(super) inbox_bytes: usize,
    /// The heartbeat interval the carrier pings at (from the gateway row config).
    pub(super) heartbeat_ms: u64,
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

    pub(super) fn gateway(&self) -> std::sync::MutexGuard<'_, Gateway> {
        self.gateway
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Filters a control baseline's per-session blocks against the opener's
/// principal (the dsh `control()` per-session `allows()` filter).
///
/// Runs entirely outside the gateway lock: each `remoteAccess#allows` call is an
/// outbound `require`, and a dougong call under the shared gateway mutex can
/// re-enter this activation and stall every other connection's poll. The owner
/// sees every block without a call (a `decide` no-op), so no request is made.
pub(super) fn filter_control_baseline(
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
pub(super) fn session_allowed(host: HostExports, principal: &Principal, session_id: &str) -> bool {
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
pub(super) fn warn_access_unavailable(session_id: &str, cause: &str) {
    use std::io::Write as _;
    let _ = writeln!(
        std::io::stderr(),
        "{PLUGIN_NAME}: session/control access for \"{session_id}\" unavailable ({cause}); hiding the session"
    );
}

/// Prepares one stream open through the shared validation + access path (the same
/// fixed order the unary seat runs).
pub(super) fn prepare(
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
pub(super) fn ask_adapter(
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
pub(super) fn stream_principal(peer: &Value) -> Principal {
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

/// Serializes one denied outcome's details (the W1-d dispatch bridge reads this
/// helper; a test pins its shape).
#[must_use]
pub fn denied_reply(action: &str, reason: &str) -> Value {
    denied_details(action, reason)
}
