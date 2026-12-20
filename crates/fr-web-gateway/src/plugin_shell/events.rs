use super::{
    INJECTED_SERVICES, MuxReply, PLUGIN_NAME, PROVIDED_SERVICES, ShellState, encode_mux_reply,
    queue_emit_downlinks, session_allowed, stream_principal,
};
use crate::access::AccessOutcome;
use crate::access::decide_event;
use crate::events::parse_event_result;
use crate::rpc::SeatOutcome;
use crate::schema_gate::EndpointDescriptor;
use crate::wire_faces::Vtable;
use crate::wire_faces::WireDecider;
use fr_wire::access::Principal;
use fr_wire::access::Resource;
use fr_wire::access::ResourceResolution;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;

/// The `web/api/attach` listener id the descriptor binds.
pub(super) const EVENT_API_ATTACH: u32 = 1;

/// The `session/event` listener id (the durable tail of every follower).
pub(super) const EVENT_SESSION_EVENT: u32 = 2;

/// The `session/created` listener id (the constructor seed replay).
pub(super) const EVENT_SESSION_CREATED: u32 = 3;

/// The `session/disposed` listener id (ends the followers and clears the fold).
pub(super) const EVENT_SESSION_DISPOSED: u32 = 4;

/// The `agent/assistant-stream` listener id (the process-local presentation fold).
pub(super) const EVENT_ASSISTANT_STREAM: u32 = 5;

/// The projection-change listener id (the `session.control` broadcast source;
/// the dsh `sessionProjections.onChanged`).
pub(super) const EVENT_PROJECTION_CHANGED: u32 = 6;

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
pub(super) const EVENT_BROADCAST_BASE: u32 = 7;

/// The bus events this row listens for and broadcasts to `$events` itself.
///
/// The live emit entries of the forwarded whitelist: the five `api-session/*`
/// notifications are minted and bus-emitted by `fr-web-api`, the four other
/// live emits come straight from the kernel. Dead entries have no producer;
/// waterfall entries are a request/response pair answered through
/// `$events/result`, never a broadcast; excluded entries are out of scope
/// (PRD 19.1).
pub(super) fn broadcast_listened_events() -> Vec<&'static str> {
    fr_wire::services::forwarded_events::FORWARDED_EVENTS
        .iter()
        .filter(|row| {
            row.mode == fr_wire::services::forwarded_events::EventMode::Emit
                && row.provision.is_forwarded_emit(row.mode)
        })
        .map(|row| row.event)
        .collect()
}

/// The static descriptor the loader consumes.
pub(super) fn descriptor_json() -> String {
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

pub(super) fn register_endpoint(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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
pub(super) struct EventsSourcePayload {
    /// The host home used to abbreviate display paths.
    pub(super) home: String,
}

pub(super) fn register_events(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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
pub(super) struct BroadcastPayload {
    pub(super) event: String,
    #[serde(default)]
    pub(super) args: Vec<Value>,
}

pub(super) fn broadcast_event(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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
pub(super) fn event_resources(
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
pub(super) fn serve_event_result(
    state: &ShellState,
    request: &fr_wire::web::RouteRequest,
) -> SeatOutcome {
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

/// The broadcast event name one listener id binds, or `None` for an unhandled
/// id (an id at or above `EVENT_BROADCAST_BASE` indexes the whitelist order,
/// which `descriptor_json` built).
pub(super) fn broadcast_event_name(event: u32) -> Option<&'static str> {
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
pub(super) fn broadcast_listened_event(state: &ShellState, event_name: &str, payload: &Value) {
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
pub(super) fn stream_event(
    state: &ShellState,
    event: u32,
    payload: &Value,
) -> Result<String, String> {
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
pub(super) fn projection_changed(state: &ShellState, payload: &Value) -> Result<String, String> {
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
