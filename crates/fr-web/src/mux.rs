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

/// Runs the mux loop over one accepted upgrade.
///
/// `head` is the already-read upgrade head (the listener consumed it from the
/// socket buffer); `caller` reaches the gateway endpoint.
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
) -> MuxEnd {
    let mut socket = match WsSeat::accept(stream, head, limits) {
        Ok(socket) => socket,
        Err(error) => return MuxEnd::Failed(format!("upgrade handshake: {error}")),
    };
    let mut opened_streams: Vec<String> = Vec::new();
    let end = serve_frames(&mut socket, caller, heartbeat, &mut opened_streams);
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

/// Serves frames until the socket closes.
fn serve_frames(
    socket: &mut WebSocket<Stream>,
    caller: &dyn Caller,
    heartbeat: &Heartbeat,
    opened_streams: &mut Vec<String>,
) -> MuxEnd {
    let mut heartbeat = heartbeat.clone();
    loop {
        socket
            .get_ref()
            .set_read_timeout(Some(heartbeat.interval()));
        match socket.read() {
            Ok(message) => {
                heartbeat.activity();
                if let Some(end) = handle_message(socket, caller, opened_streams, message) {
                    return end;
                }
            }
            Err(tungstenite::Error::Io(error))
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                // A timed-out read keeps tungstenite's partial frame state, so
                // the next read resumes from exactly the same byte position.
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

/// Folds one incoming message; `Some(end)` ends the loop.
fn handle_message(
    socket: &mut WebSocket<Stream>,
    caller: &dyn Caller,
    opened_streams: &mut Vec<String>,
    message: Message,
) -> Option<MuxEnd> {
    match message {
        Message::Text(text) => {
            // Track every opened stream so the socket's end can close them on
            // the gateway (both plain mux streams and the `$events` generation).
            if let Some(stream_id) = opened_stream_id(text.as_str()) {
                opened_streams.push(stream_id);
            }
            let payload = serde_json::json!({
                "text": text.as_str(),
                "bytes": text.as_str().len(),
            });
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
            for downlink in reply.downlinks {
                if let Err(error) = socket.send(Message::Text(downlink.into())) {
                    return Some(MuxEnd::Failed(format!("mux write: {error}")));
                }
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
    use super::{CloseOut, MuxReply, close_code, mux_frame_endpoint};

    #[test]
    fn the_mux_endpoint_is_the_gateway_mux_face() {
        let endpoint = mux_frame_endpoint();
        assert_eq!(endpoint.service, "typertGateway");
        assert_eq!(endpoint.method, 1);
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
