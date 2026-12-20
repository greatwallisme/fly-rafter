use super::{MuxReply, ShellState, encode_mux_reply, error_frame_reply, stream_principal};
use crate::events::EventFrame;
use crate::frames::ServerFrame;
use dougong_abi::HostExports;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;

/// Whether one attach-wait claim has settled (the gateway's poll face over
/// `webApi#wait-settled`; a missing vtable or an unreachable adapter
/// settles `true` — the claim releases rather than hangs).
pub(super) fn attach_wait_settled(
    host: Option<&HostExports>,
    agent: &str,
    call: &str,
) -> Result<bool, ()> {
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
pub(super) fn open_events(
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

/// Queues one `emit` frame on the allowed generations' `$events` downlink
/// queues (addressed by the carrier stream id the browser polled).
pub(super) fn queue_emit_downlinks(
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

/// The `start-waterfall` payload: `{event, agentId, request}`.
#[derive(Deserialize)]
pub(super) struct StartWaterfallPayload {
    pub(super) event: String,
    #[serde(rename = "agentId")]
    pub(super) agent_id: String,
    #[serde(default)]
    pub(super) request: Value,
}

/// Starts one scoped forwarded waterfall (the answerer bridge's non-blocking
/// half; appendix v3 §6.1 `startRemoteEvent`).
///
/// The gateway records the pending event, queues its `waterfall` frame on every
/// answering (owner) generation, and answers `{eventId, holders}` at once — it
/// never waits for the client result inside the call (a dougong per-instance lock
/// covers the whole foreign entry, so parking here would stall every other
/// connection's poll). The caller polls `take-settled` for the outcome.
pub(super) fn start_waterfall(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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
pub(super) fn take_settled(state: &ShellState) -> Result<Vec<u8>, String> {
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
