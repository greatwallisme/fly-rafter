use super::{
    CONTROL_ENDPOINT, ShellState, ask_adapter, attach_wait_settled, filter_control_baseline,
    open_events, prepare, serve_event_result, stream_principal,
};
use crate::frames::ClientFrame;
use crate::frames::ServerFrame;
use crate::frames::parse_client_frame;
use crate::rpc;
use crate::rpc::Seat;
use crate::rpc::SeatOutcome;
use crate::schema_gate::EndpointDescriptor;
use crate::wire_faces::Vtable;
use crate::wire_faces::WireDecider;
use crate::wire_faces::WireResourceReader;
use crate::wire_faces::WireRpcCaller;
use dougong_abi::HostExports;
use fr_wire::access::Principal;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;

/// Drains the queued downlink frames of the caller's live streams
/// (REQ-FR-WEB-SESSION-STREAM-2): the carrier polls this once per received frame
/// and once per short tick while any of its streams is live, so a stream frame
/// reaches the socket without a client uplink.
pub(super) fn mux_poll(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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
pub(super) fn apply_adapter_polls(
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
pub(super) fn open_stream_endpoint(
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
pub(super) fn adapter_stream_poll(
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

/// Applies one adapter stream-open document: a refusal becomes the stream's error
/// frame; otherwise the frames + tail are queued. Runs the control baseline filter
/// outside the gateway lock (its per-session `allows` is an outbound `require`).
#[expect(
    clippy::too_many_lines,
    reason = "the tail decode mirrors the subscription kinds one arm per tail; splitting it would hide the correspondence"
)]
pub(super) fn apply_stream_open(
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

///
/// The descriptor lookup reads the gateway's registered descriptors, the
/// decider is the real `remoteAccess` service, the caller is the `webApi`
/// aggregate adapter, and the reader is the descriptor-declared face — all over
/// the one copied vtable.
pub(super) fn rpc_dispatch(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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

/// One `mux-frame` payload.
#[derive(Deserialize)]
pub(super) struct FramePayload {
    pub(super) text: String,
    /// The whole text frame's UTF-8 length (the carrier measures it).
    #[serde(default)]
    pub(super) bytes: Option<usize>,
    /// The admitted Peer the carrier attached to this socket (the stream open's
    /// access identity; `None` on a carrier that admitted nobody).
    #[serde(default)]
    pub(super) peer: Option<Value>,
}

/// One `mux-frame` reply (the downlink frames + an optional close).
pub(super) fn mux_frame(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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
pub(super) fn forward_adapter_uplink(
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

/// One mux reply (the downlinks + optional close).
#[derive(Debug)]
pub(super) struct MuxReply {
    pub(super) downlinks: Vec<ServerFrame>,
    pub(super) close: Option<crate::frames::CloseInstruction>,
}

/// An error-frame reply for one `$events` open that failed a gate.
pub(super) fn error_frame_reply(stream_id: &str, code: &str, message: &str) -> MuxReply {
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
pub(super) fn encode_mux_reply(reply: MuxReply) -> Result<Vec<u8>, String> {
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

/// One `mux-close` payload: the `$events` stream ids the ended socket opened.
#[derive(Deserialize)]
pub(super) struct MuxClosePayload {
    #[serde(default, rename = "streamIds")]
    pub(super) stream_ids: Vec<String>,
}

/// Closes every `$events` generation one ended mux socket opened, settling its
/// pending waterfalls (a closed socket must never leave them behind).
pub(super) fn mux_close(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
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
pub(super) fn mux_config(state: &ShellState) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "heartbeatIntervalMs": state.heartbeat_ms,
        "streamInboxBytes": state.inbox_bytes,
    }))
    .map_err(|error| format!("mux config reply encode: {error}"))
}

pub(super) fn has_live_client(state: &ShellState) -> Result<Vec<u8>, String> {
    let live = state.gateway().hub.has_live_client();
    serde_json::to_vec(&json!({ "live": live }))
        .map_err(|error| format!("has-live-client reply encode: {error}"))
}
