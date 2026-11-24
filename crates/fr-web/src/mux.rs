// Rust guideline compliant 2026-11-23
//! The carrier's WebSocket mux loop (appendix v3 §6.1 physical half).
//!
//! The carrier owns the socket; the gateway owns the protocol state machine.
//! Per accepted upgrade this loop completes the RFC6455 handshake, then reads
//! one frame at a time: a text frame goes to the gateway's `mux-frame` endpoint
//! (`{text, bytes}` where `bytes` is the whole text frame's UTF-8 length, the
//! uplink-budget unit) and the answered downlink frames are written back; a
//! binary frame closes `1003` with the verbatim reason. When the gateway answers
//! a close instruction the loop writes the close and ends.
//!
//! The socket read is armed with the heartbeat interval: a timed-out read is
//! resumable (tungstenite keeps its partial frame state), so every tick the
//! loop pings and checks the deadline. A Pong, any received frame, or a
//! downlink write that first waited in the send buffer and then completed is
//! activity; two unanswered ticks terminate the socket.

use tungstenite::Message;
use tungstenite::protocol::WebSocket;
use tungstenite::protocol::frame::coding::CloseCode;

use crate::endpoints::Caller;
use crate::heartbeat::{Heartbeat, TickAction};
use crate::routes::Endpoint;
use crate::stream::{Stream, WsSeat};

/// The gateway face the mux loop calls when its socket ends (selector 7 =
/// `mux-close`), so every `$events` generation the socket opened closes.
#[must_use]
pub fn mux_close_endpoint() -> Endpoint {
    Endpoint {
        service: fr_wire::services::typert_gateway::SERVICE_NAME.to_owned(),
        method: fr_wire::services::typert_gateway::METHOD_MUX_CLOSE,
    }
}

/// The gateway face the mux loop reads its transport tuning from (selector 8 =
/// `mux-config`).
#[must_use]
pub fn mux_config_endpoint() -> Endpoint {
    Endpoint {
        service: fr_wire::services::typert_gateway::SERVICE_NAME.to_owned(),
        method: fr_wire::services::typert_gateway::METHOD_MUX_CONFIG,
    }
}

/// The gateway face the mux loop polls for queued downlink frames (selector 10 =
/// `mux-poll`).
#[must_use]
pub fn mux_poll_endpoint() -> Endpoint {
    Endpoint {
        service: fr_wire::services::typert_gateway::SERVICE_NAME.to_owned(),
        method: fr_wire::services::typert_gateway::METHOD_MUX_POLL,
    }
}

/// Reads the heartbeat interval the gateway row declares, falling back to the
/// default when the gateway is unreachable or answers an unexpected document.
#[must_use]
pub fn read_heartbeat(caller: &dyn Caller) -> crate::heartbeat::Heartbeat {
    let fallback = crate::heartbeat::Heartbeat::default_interval();
    let Ok(reply) = caller.require(&mux_config_endpoint(), b"{}") else {
        return fallback;
    };
    let Ok(document) = serde_json::from_slice::<serde_json::Value>(&reply) else {
        return fallback;
    };
    document
        .get("heartbeatIntervalMs")
        .and_then(serde_json::Value::as_u64)
        .filter(|ms| *ms > 0)
        .map_or(fallback, |ms| {
            crate::heartbeat::Heartbeat::new(std::time::Duration::from_millis(ms))
        })
}

/// The RFC6455 close code for a binary frame (text messages only; the mux
/// wire vocabulary's value, kept local so the carrier does not link the gateway
/// artifact).
pub const CLOSE_BINARY: u16 = 1003;

/// The verbatim close reason for a binary frame.
pub const REASON_BINARY: &str = "text messages required";

/// The gateway face the mux loop calls (selector 1 = `mux-frame`).
#[must_use]
pub fn mux_frame_endpoint() -> Endpoint {
    Endpoint {
        service: fr_wire::services::typert_gateway::SERVICE_NAME.to_owned(),
        method: fr_wire::services::typert_gateway::METHOD_MUX_FRAME,
    }
}

/// One `mux-frame` reply.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct MuxReply {
    /// The downlink frames as wire text (written verbatim in order).
    #[serde(default)]
    pub downlinks: Vec<String>,
    /// An optional close instruction.
    #[serde(default)]
    pub close: Option<CloseOut>,
}

/// One close instruction (`{code, reason}`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct CloseOut {
    /// The RFC6455 close code.
    pub code: u16,
    /// The close reason.
    pub reason: String,
}

/// Why the mux loop ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MuxEnd {
    /// The gateway instructed a close (the socket was closed with that code).
    GatewayClose {
        /// The close code.
        code: u16,
        /// The close reason.
        reason: String,
    },
    /// The heartbeat terminated an unresponsive peer.
    HeartbeatTerminate,
    /// The peer closed the socket.
    PeerClosed,
    /// The loop failed (diagnostic text; the connection is destroyed).
    Failed(String),
}

/// The short read timeout while a logical stream is open, so a queued downlink
/// frame reaches the socket without a full heartbeat wait
/// (REQ-FR-WEB-SESSION-STREAM-2).
pub const POLL_TICK_MS: u64 = 16;

/// The read timeout one loop iteration arms.
///
/// It is the poll tick while a stream is live (so its queued frames reach the
/// socket promptly), the heartbeat interval otherwise (so an idle socket costs one
/// tick per heartbeat, not per 16ms).
#[must_use]
pub const fn read_timeout(live_streams: bool, heartbeat: &Heartbeat) -> std::time::Duration {
    if live_streams {
        std::time::Duration::from_millis(POLL_TICK_MS)
    } else {
        heartbeat.interval()
    }
}

/// Runs the mux loop over one accepted upgrade.
///
/// `head` is the already-read upgrade head (the listener consumed it from the
/// socket buffer); `caller` reaches the gateway endpoint. `peer` is the admitted
/// Peer the listener carried on the upgrade request; it travels with every
/// mux-frame so a stream endpoint's access decision sees the real identity
/// (a cross-dylib frame cannot re-authenticate a cookie).
///
/// # Errors
///
/// A handshake failure or timeout surfaces as [`MuxEnd::Failed`]; the caller
/// warns and destroys the connection.
pub fn run_mux(
    stream: Stream,
    head: Vec<u8>,
    limits: crate::ws::WsLimits,
    caller: &dyn Caller,
    heartbeat: &Heartbeat,
    peer: Option<&serde_json::Value>,
) -> MuxEnd {
    let mut socket = match WsSeat::accept(stream, head, limits) {
        Ok(socket) => socket,
        Err(error) => return MuxEnd::Failed(format!("upgrade handshake: {error}")),
    };
    let mut opened_streams: Vec<String> = Vec::new();
    let end = serve_frames(&mut socket, caller, heartbeat, &mut opened_streams, peer);
    // The socket is gone: every logical stream it opened closes on the gateway,
    // so no mux stream or `$events` generation (and its pending waterfalls)
    // outlives the socket.
    close_socket_streams(caller, &opened_streams);
    end
}

/// The stream id of an `open` frame, or `None` for any other frame. The carrier
/// tracks every opened id so the socket's end can close its streams on the
/// gateway (no stream outlives the socket that opened it).
fn opened_stream_id(text: &str) -> Option<String> {
    let decoded: serde_json::Value = serde_json::from_str(text).ok()?;
    let object = decoded.as_object()?;
    if object.get("type").and_then(serde_json::Value::as_str) != Some("open") {
        return None;
    }
    object
        .get("streamId")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Tells the gateway to close the logical streams one ended socket opened,
/// settling any generation and pending waterfall. A refused call is a
/// warning-only diagnostic (the socket is already gone); the gateway's own close
/// on teardown is the backstop.
fn close_socket_streams(caller: &dyn Caller, stream_ids: &[String]) {
    if stream_ids.is_empty() {
        return;
    }
    let Ok(payload) = serde_json::to_vec(&serde_json::json!({ "streamIds": stream_ids })) else {
        return;
    };
    let _ = caller.require(&mux_close_endpoint(), &payload);
}

/// One poll's decoded answer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct PollReply {
    /// The queued downlink frames, in enqueue order.
    #[serde(default)]
    downlinks: Vec<String>,
    /// The ids the Host has terminated (drop them from the live set).
    #[serde(default)]
    closed: Vec<String>,
}

/// Serves frames until the socket closes.
fn serve_frames(
    socket: &mut WebSocket<Stream>,
    caller: &dyn Caller,
    heartbeat: &Heartbeat,
    opened_streams: &mut Vec<String>,
    peer: Option<&serde_json::Value>,
) -> MuxEnd {
    let mut heartbeat = heartbeat.clone();
    // The poll tick is far shorter than the heartbeat interval, so while a stream
    // is live the loop must accumulate real elapsed time and tick the heartbeat
    // only once per full interval (never per poll, which would ping 60×/sec and
    // kill a healthy peer inside two ticks).
    let mut since_tick = std::time::Duration::ZERO;
    loop {
        // With a live stream the read waits only one poll tick, so a queued frame
        // reaches the client promptly; with none it waits a full heartbeat. A
        // timed-out read resumes without losing tungstenite's partial frame
        // state, so the two timeouts differ only in cadence.
        let timeout = read_timeout(!opened_streams.is_empty(), &heartbeat);
        socket.get_ref().set_read_timeout(Some(timeout));
        match socket.read() {
            Ok(message) => {
                heartbeat.activity();
                since_tick = std::time::Duration::ZERO;
                if let Some(end) = handle_message(socket, caller, opened_streams, peer, message) {
                    return end;
                }
                // Poll immediately after an uplink frame: a stream that answers
                // synchronously reaches the client without a tick wait.
                if let Some(end) = poll_streams(socket, caller, opened_streams) {
                    return end;
                }
            }
            Err(tungstenite::Error::Io(error))
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                if !opened_streams.is_empty() {
                    // A live stream turns the read timeout into a poll tick; drain
                    // its queue, then fold the elapsed tick into the heartbeat so a
                    // vanished peer is still terminated.
                    if let Some(end) = poll_streams(socket, caller, opened_streams) {
                        return end;
                    }
                    since_tick += timeout;
                    if since_tick < heartbeat.interval() {
                        continue;
                    }
                    since_tick = std::time::Duration::ZERO;
                }
                match heartbeat.tick() {
                    TickAction::Ping => {
                        if let Err(error) = socket.send(Message::Ping(Vec::new().into())) {
                            return MuxEnd::Failed(format!("heartbeat ping: {error}"));
                        }
                    }
                    TickAction::Terminate => {
                        let _ = socket.close(Some(tungstenite::protocol::CloseFrame {
                            code: tungstenite::protocol::frame::coding::CloseCode::Away,
                            reason: "heartbeat timeout".into(),
                        }));
                        return MuxEnd::HeartbeatTerminate;
                    }
                }
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return MuxEnd::PeerClosed;
            }
            Err(error) => return MuxEnd::Failed(format!("mux read: {error}")),
        }
    }
}

/// Polls the gateway for queued downlink frames of this socket's live streams and
/// writes them. A terminated id is dropped from the live set (the carrier no
/// longer polls it). An unparseable poll reply ends the socket (diagnostic).
fn poll_streams(
    socket: &mut WebSocket<Stream>,
    caller: &dyn Caller,
    opened_streams: &mut Vec<String>,
) -> Option<MuxEnd> {
    if opened_streams.is_empty() {
        return None;
    }
    let Ok(payload) = serde_json::to_vec(&serde_json::json!({ "streamIds": opened_streams }))
    else {
        return Some(MuxEnd::Failed("mux poll encode".to_owned()));
    };
    let reply = match caller.require(&mux_poll_endpoint(), &payload) {
        Ok(reply) => reply,
        Err(error) => return Some(MuxEnd::Failed(format!("mux poll: {error}"))),
    };
    let Ok(reply) = serde_json::from_slice::<PollReply>(&reply) else {
        return Some(MuxEnd::Failed("mux poll reply decode".to_owned()));
    };
    if let Some(end) = write_downlinks(socket, reply.downlinks) {
        return Some(end);
    }
    // A closed id stops being polled (the gateway dropped its queue). A mux
    // stream also settles on the gateway when it terminates; the close here only
    // removes it from this socket's live set.
    if !reply.closed.is_empty() {
        opened_streams.retain(|id| !reply.closed.contains(id));
    }
    None
}

/// Writes one batch of downlink frames; a write failure ends the socket.
fn write_downlinks(socket: &mut WebSocket<Stream>, downlinks: Vec<String>) -> Option<MuxEnd> {
    for downlink in downlinks {
        if let Err(error) = socket.send(Message::Text(downlink.into())) {
            return Some(MuxEnd::Failed(format!("mux write: {error}")));
        }
    }
    None
}

/// Folds one incoming message; `Some(end)` ends the loop.
fn handle_message(
    socket: &mut WebSocket<Stream>,
    caller: &dyn Caller,
    opened_streams: &mut Vec<String>,
    peer: Option<&serde_json::Value>,
    message: Message,
) -> Option<MuxEnd> {
    match message {
        Message::Text(text) => {
            // Track every opened stream so the socket's end can close them on
            // the gateway (both plain mux streams and the `$events` generation).
            if let Some(stream_id) = opened_stream_id(text.as_str()) {
                opened_streams.push(stream_id);
            }
            let mut payload = serde_json::json!({
                "text": text.as_str(),
                "bytes": text.as_str().len(),
            });
            // The admitted Peer travels with every frame so a stream endpoint's
            // access decision sees the real identity (W2-a §8.6: the gateway never
            // re-authenticates and never trusts a body claim).
            if let Some(peer) = peer
                && let Some(map) = payload.as_object_mut()
            {
                map.insert("peer".to_owned(), peer.clone());
            }
            let Ok(bytes) = serde_json::to_vec(&payload) else {
                return Some(MuxEnd::Failed("mux frame encode".to_owned()));
            };
            let reply = match caller.require(&mux_frame_endpoint(), &bytes) {
                Ok(reply) => reply,
                Err(error) => return Some(MuxEnd::Failed(format!("mux frame: {error}"))),
            };
            let Ok(reply) = serde_json::from_slice::<MuxReply>(&reply) else {
                return Some(MuxEnd::Failed("mux reply decode".to_owned()));
            };
            if let Some(end) = write_downlinks(socket, reply.downlinks) {
                return Some(end);
            }
            reply.close.map(|close| {
                let _ = socket.close(Some(tungstenite::protocol::CloseFrame {
                    code: close_code(close.code),
                    reason: close.reason.clone().into(),
                }));
                MuxEnd::GatewayClose {
                    code: close.code,
                    reason: close.reason,
                }
            })
        }
        Message::Binary(_) => {
            let _ = socket.close(Some(tungstenite::protocol::CloseFrame {
                code: close_code(CLOSE_BINARY),
                reason: REASON_BINARY.into(),
            }));
            Some(MuxEnd::GatewayClose {
                code: CLOSE_BINARY,
                reason: REASON_BINARY.to_owned(),
            })
        }
        Message::Close(_) => Some(MuxEnd::PeerClosed),
        // Ping/Pong/Frame are protocol-level; tungstenite answers Ping itself.
        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => None,
    }
}

/// Maps one numeric close code onto tungstenite's vocabulary through its own
/// `From<u16>` table (every code the protocol assigns lands on the matching
/// variant).
fn close_code(code: u16) -> CloseCode {
    CloseCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::{CloseOut, MuxReply, POLL_TICK_MS, close_code, mux_frame_endpoint, read_timeout};
    use crate::heartbeat::Heartbeat;
    use std::time::Duration;

    #[test]
    fn the_mux_endpoint_is_the_gateway_mux_face() {
        let endpoint = mux_frame_endpoint();
        assert_eq!(endpoint.service, "typertGateway");
        assert_eq!(endpoint.method, 1);
    }

    #[test]
    fn the_poll_tick_is_armed_only_while_a_stream_is_live() {
        let heartbeat = Heartbeat::default_interval();
        // No live stream: the read waits a full heartbeat interval.
        assert_eq!(read_timeout(false, &heartbeat), heartbeat.interval());
        // A live stream: the read waits one poll tick so a queued frame reaches
        // the socket promptly.
        assert_eq!(
            read_timeout(true, &heartbeat),
            Duration::from_millis(POLL_TICK_MS)
        );
        assert_eq!(POLL_TICK_MS, 16);
    }

    #[test]
    fn the_reply_shape_decodes() {
        let reply: MuxReply =
            serde_json::from_str(r#"{"downlinks":["{}"],"close":{"code":1008,"reason":"x"}}"#)
                .expect("decode");
        assert_eq!(reply.downlinks.len(), 1);
        assert_eq!(
            reply.close,
            Some(CloseOut {
                code: 1008,
                reason: "x".to_owned()
            })
        );
        let quiet: MuxReply = serde_json::from_str(r#"{"downlinks":[]}"#).expect("decode");
        assert!(quiet.close.is_none());
    }

    #[test]
    fn close_codes_map_onto_the_vocabulary() {
        use super::CloseCode;
        assert_eq!(close_code(1003), CloseCode::Unsupported);
        assert_eq!(close_code(1008), CloseCode::Policy);
        assert_eq!(close_code(4000), CloseCode::Library(4000));
    }
}
