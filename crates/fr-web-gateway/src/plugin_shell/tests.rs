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
        std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
    };
    let request: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: nonzero length with a valid pointer.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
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
        peer: Some(serde_json::json!({"id": "p1", "principal": "owner", "interactions": "answer"})),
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
        !frames
            .iter()
            .any(|frame| frame["streamId"] == "no-opt"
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
        std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
    };
    if service == fr_wire::services::remote_access::SERVICE_NAME {
        // SAFETY: `in_data` is valid for `in_len` bytes per the host contract.
        let request: Value =
            serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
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
        "sessionId": "sess-B", "seq": 1,
        "changes": [{ "key": "plan", "val": {} }]
    })
    .to_string();
    dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, hidden.as_bytes());
    let visible = serde_json::json!({
        "sessionId": "sess-A", "seq": 2,
        "changes": [{ "key": "plan", "val": { "steps": [] } }]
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
        "sessionId": "sess-A", "seq": 7,
        "changes": [{ "key": "plan", "val": { "active": true, "pending": true } }]
    })
    .to_string();
    dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, event.as_bytes());
    let frames = poll_frames(&state, &["c1"]);
    assert_eq!(frames.len(), 1, "one replacement frame");
    let projection = &frames[0]["value"];
    assert_eq!(projection["type"], "projection");
    assert_eq!(projection["sessionId"], "sess-A");
    assert_eq!(projection["changes"][0]["key"], "plan");
    assert_eq!(projection["seq"], 7);
    assert_eq!(
        projection["changes"][0]["val"],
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
        "sessionId": "sess-A", "seq": 7,
        "changes": [{ "key": "plan", "val": { "active": true, "pending": true } }]
    })
    .to_string();
    dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, event.as_bytes());
    let frames = poll_frames(&state, &["c1"]);
    assert_eq!(frames.len(), 1, "one replacement frame");
    let frame = &frames[0]["value"];
    assert_eq!(frame["type"], "projection");
    assert_eq!(frame["sessionId"], "sess-A");
    assert_eq!(frame["changes"][0]["key"], "plan");
    assert_eq!(
        frame["changes"][0]["val"],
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
        "sessionId": "sess-B", "seq": 1,
        "changes": [{ "key": "plan", "val": {} }]
    })
    .to_string();
    dispatch_on_event(&state, super::EVENT_PROJECTION_CHANGED, hidden.as_bytes());
    let frames = poll_frames(&state, &["c1"]);
    assert!(
        frames.is_empty(),
        "a hidden session's frame is not delivered"
    );
    let visible = serde_json::json!({
        "sessionId": "sess-A", "seq": 2,
        "changes": [{ "key": "plan", "val": {} }]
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
        std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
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
        unsafe { std::str::from_utf8_unchecked(fr_host_link::read_host_slice(event, event_len)) }
            .to_owned();
    let value: Value = if payload_len == 0 || payload.is_null() {
        Value::Null
    } else {
        // SAFETY: nonzero length with a valid pointer.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(payload, payload_len) })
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
    let reply =
        frame_reply(&dispatch(&state, METHOD_MUX_FRAME, doc.to_string().as_bytes()).expect("open"));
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
    let start = serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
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

fn event_result_payload(peer: &Value, client_id: &str, event_id: &str, outcome: &Value) -> Value {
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
    let start = serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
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
    let start = serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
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
    let start = serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
        .to_string();
    let started: Value = serde_json::from_slice(
        &dispatch(&state, super::METHOD_START_WATERFALL, start.as_bytes()).expect("start"),
    )
    .expect("start JSON");
    let event_id = started["eventId"].as_str().expect("event id").to_owned();
    let _ = drain(&state, &["$a"]);
    let foreign =
        serde_json::json!({ "id": "other-peer", "principal": "owner", "interactions": "answer" });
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
    let start = serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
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
    let start = serde_json::json!({ "event": "approval/request", "agentId": "a1", "request": {} })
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
    // fr-schedule producer); Phase 10.1 adds the llm/models-updated and
    // web/providers-changed live emitters, so the whitelist carries 16
    // entries (the same truth the fr-wire provision audit pins).
    let events = broadcast_listened_events();
    assert_eq!(events.len(), 16, "the whitelist has 16 entries");
    for event in [
        "schedule/changed",
        "auxiliary-model/changed",
        "llm/models-updated",
        "web/providers-changed",
    ] {
        assert!(
            events.contains(&event),
            "the {event} edge is forwarded: {events:?}"
        );
    }
    assert!(
        !events.contains(&"plugin-manager/update-state"),
        "the dead plugin update edge is not listened: {events:?}"
    );
}

#[test]
fn the_descriptor_listen_map_covers_every_broadcast_id() {
    // The W2-d lock-order fix moved the broadcast origin here: every id the
    // descriptor binds at or above EVENT_BROADCAST_BASE must resolve back
    // to its whitelist event name (a mapping drift would silently drop the
    // browser's forwarded emits), and every live emit of the whitelist
    // must be bound.
    let document: Value = serde_json::from_str(&super::descriptor_json()).expect("descriptor JSON");
    let listen = document["listen"].as_object().expect("listen map");
    let events = super::broadcast_listened_events();
    assert_eq!(
        events.len(),
        16,
        "the live emit whitelist has 16 entries (9 live + 5 api-session + 2 new-emit notifications)"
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
    let past = super::EVENT_BROADCAST_BASE + u32::try_from(events.len()).expect("count fits u32");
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
    // agent-preset/selected at 0, the five api-session at 1-5,
    // auxiliary-model/changed at 6, then commands/change at 7 — the two
    // credentials edges follow at 8/9).
    let id = super::EVENT_BROADCAST_BASE + 7;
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
