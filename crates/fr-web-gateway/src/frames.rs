// Rust guideline compliant 2026-11-23
//! The mux wire frames (appendix v3 §6.1; a line-level transcription of dsh
//! `packages/api/gateway/src/stream-protocol.ts`).
//!
//! Every frame is one JSON text message. The browser sends four uplink kinds
//! (`open`/`item`/`end`/`cancel`) and the Host sends three downlink kinds
//! (`item`/`error`/`end`). Key sets are exact: an omitted or extra key makes the
//! frame invalid. A binary frame closes the socket `1003`; a non-JSON,
//! non-object, unknown-type, or otherwise malformed frame closes it `1008`; a
//! duplicate `open` on a live stream is the one protocol violation that also
//! closes it `1008`.

use serde_json::{Map, Value};

/// The daemon-side close code for a binary frame (text messages only).
pub const CLOSE_BINARY: u16 = 1003;
/// The daemon-side close code for a malformed/protocol frame.
pub const CLOSE_INVALID: u16 = 1008;

/// The verbatim close reason for a binary frame.
pub const REASON_BINARY: &str = "text messages required";
/// The verbatim close reason for a malformed or duplicate-open frame.
pub const REASON_INVALID: &str = "invalid Remote stream request";

/// The `$events` stream endpoint name (verbatim).
pub const EVENTS_ENDPOINT: &str = "$events";
/// The `$events/result` unary endpoint name (verbatim).
pub const EVENT_RESULT_ENDPOINT: &str = "$events/result";
/// The empty forwarded-event payload `{args:{}}` (verbatim).
pub const EVENTS_OPEN_PAYLOAD: &str = r#"{"args":{}}"#;

/// One browser-to-Host uplink message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientFrame {
    /// Open one logical stream.
    Open {
        /// The logical stream id.
        stream_id: String,
        /// The canonical Remote endpoint (or `$events`).
        endpoint: String,
        /// The decoded carrier payload.
        payload: Value,
    },
    /// One uplink item.
    Item {
        /// The logical stream id.
        stream_id: String,
        /// The item value (absent when the frame carried none).
        value: Option<Value>,
    },
    /// The uplink half-close (idempotent).
    End {
        /// The logical stream id.
        stream_id: String,
    },
    /// Cancel one logical stream.
    Cancel {
        /// The logical stream id.
        stream_id: String,
    },
}

impl ClientFrame {
    /// The logical stream id this frame names.
    #[must_use]
    pub fn stream_id(&self) -> &str {
        match self {
            Self::Open { stream_id, .. }
            | Self::Item { stream_id, .. }
            | Self::End { stream_id }
            | Self::Cancel { stream_id } => stream_id,
        }
    }
}

/// One close instruction the carrier acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseInstruction {
    /// The RFC6455 close code.
    pub code: u16,
    /// The close reason.
    pub reason: String,
}

/// One Host-to-browser downlink frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerFrame {
    /// One downlink item.
    Item {
        /// The logical stream id.
        stream_id: String,
        /// The item value (absent when the frame carries none).
        value: Option<Value>,
    },
    /// One terminal failure.
    Error {
        /// The logical stream id.
        stream_id: String,
        /// The stable failure triple.
        error: RemoteStreamFailure,
    },
    /// The downlink end.
    End {
        /// The logical stream id.
        stream_id: String,
    },
    /// One forwarded-event frame (`ready`/`emit`/`waterfall`/`cancel`) on the
    /// `$events` logical stream; the inner value carries its own wire shape.
    Event {
        /// The logical stream id (the event generation id).
        stream_id: String,
        /// The event frame body.
        frame: crate::events::EventFrame,
    },
    /// The `$events` ready frame on the `$events` logical stream.
    Ready {
        /// The logical stream id (the event generation id).
        stream_id: String,
        /// The ready body.
        ready: crate::events::ReadyFrame,
    },
}

/// One carrier-safe failure (`{code, message, details}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStreamFailure {
    /// The stable failure category.
    pub code: String,
    /// The correction-oriented diagnostic.
    pub message: String,
    /// The failure details object (always an object, never null).
    pub details: Value,
}

impl ServerFrame {
    /// Serializes one frame to its wire text.
    ///
    /// # Errors
    ///
    /// A value that is not JSON-serializable fails (the caller then fails the
    /// physical generation).
    pub fn to_text(&self) -> Result<String, String> {
        let value = match self {
            Self::Item { stream_id, value } => {
                let mut frame = Map::new();
                frame.insert("type".to_owned(), Value::String("item".to_owned()));
                frame.insert("streamId".to_owned(), Value::String(stream_id.clone()));
                if let Some(value) = value {
                    frame.insert("value".to_owned(), value.clone());
                }
                Value::Object(frame)
            }
            Self::Error { stream_id, error } => json_frame([
                ("type", Value::String("error".to_owned())),
                ("streamId", Value::String(stream_id.clone())),
                (
                    "error",
                    serde_json::json!({
                        "code": error.code,
                        "message": error.message,
                        "details": error.details,
                    }),
                ),
            ]),
            Self::End { stream_id } => json_frame([
                ("type", Value::String("end".to_owned())),
                ("streamId", Value::String(stream_id.clone())),
            ]),
            // The forwarded-event frames ride the `$events` logical stream inside
            // the mux `item` envelope (dsh stream-server.ts:251 sends
            // `{type:'item',streamId,value:frame}`; the client reads
            // `frame.value`), so every downlink stays one of the three mux kinds.
            Self::Event { stream_id, frame } => json_frame([
                ("type", Value::String("item".to_owned())),
                ("streamId", Value::String(stream_id.clone())),
                (
                    "value",
                    serde_json::to_value(frame)
                        .map_err(|error| format!("api gateway: event frame encode: {error}"))?,
                ),
            ]),
            Self::Ready { stream_id, ready } => json_frame([
                ("type", Value::String("item".to_owned())),
                ("streamId", Value::String(stream_id.clone())),
                (
                    "value",
                    serde_json::to_value(ready)
                        .map_err(|error| format!("api gateway: ready frame encode: {error}"))?,
                ),
            ]),
        };
        serde_json::to_string(&value).map_err(|error| {
            format!("api gateway: downlink frame is not JSON-serializable: {error}")
        })
    }
}

/// Builds one JSON object from an ordered key/value list.
fn json_frame<const N: usize>(entries: [(&str, Value); N]) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

/// Parses one browser-to-Host text message.
///
/// # Errors
///
/// A non-JSON message, a non-object message, an unknown or malformed frame, or
/// a frame with an inexact key set fails with the protocol diagnostic. The
/// caller closes the socket `1008` on any such failure.
pub fn parse_client_frame(text: &str) -> Result<ClientFrame, String> {
    let decoded: Value = serde_json::from_str(text)
        .map_err(|error| format!("api gateway: Remote stream message is not JSON: {error}"))?;
    let Some(value) = decoded.as_object() else {
        return Err("api gateway: Remote stream message must be an object".to_owned());
    };
    let frame_type = value.get("type").and_then(Value::as_str);
    if (frame_type == Some("cancel") || frame_type == Some("end"))
        && has_exact_keys(value, &["type", "streamId"])
        && let Some(stream_id) = valid_id(value.get("streamId"))
    {
        return Ok(if frame_type == Some("cancel") {
            ClientFrame::Cancel { stream_id }
        } else {
            ClientFrame::End { stream_id }
        });
    }
    if frame_type == Some("item")
        && (has_exact_keys(value, &["type", "streamId"])
            || has_exact_keys(value, &["type", "streamId", "value"]))
        && let Some(stream_id) = valid_id(value.get("streamId"))
    {
        return Ok(ClientFrame::Item {
            stream_id,
            value: value.get("value").cloned(),
        });
    }
    if frame_type == Some("open")
        && has_exact_keys(value, &["type", "streamId", "endpoint", "payload"])
    {
        let stream_id = valid_id(value.get("streamId"));
        let endpoint = value
            .get("endpoint")
            .and_then(Value::as_str)
            .filter(|endpoint| !endpoint.is_empty());
        if let (Some(stream_id), Some(endpoint)) = (stream_id, endpoint) {
            return Ok(ClientFrame::Open {
                stream_id,
                endpoint: endpoint.to_owned(),
                payload: value.get("payload").cloned().unwrap_or(Value::Null),
            });
        }
    }
    Err("api gateway: invalid Remote stream client message".to_owned())
}

/// Parses one Host-to-browser text message (the round-trip test face).
///
/// # Errors
///
/// The same malformed-frame diagnostic as [`parse_client_frame`].
pub fn parse_server_frame(text: &str) -> Result<ServerFrame, String> {
    let decoded: Value = serde_json::from_str(text)
        .map_err(|error| format!("api gateway: Remote stream message is not JSON: {error}"))?;
    let Some(value) = decoded.as_object() else {
        return Err("api gateway: Remote stream message must be an object".to_owned());
    };
    let frame_type = value.get("type").and_then(Value::as_str);
    if frame_type == Some("item")
        && (has_exact_keys(value, &["type", "streamId"])
            || has_exact_keys(value, &["type", "streamId", "value"]))
        && let Some(stream_id) = valid_id(value.get("streamId"))
    {
        return Ok(ServerFrame::Item {
            stream_id,
            value: value.get("value").cloned(),
        });
    }
    if frame_type == Some("end")
        && has_exact_keys(value, &["type", "streamId"])
        && let Some(stream_id) = valid_id(value.get("streamId"))
    {
        return Ok(ServerFrame::End { stream_id });
    }
    if frame_type == Some("error") && has_exact_keys(value, &["type", "streamId", "error"]) {
        let stream_id = valid_id(value.get("streamId"));
        let error = value.get("error").and_then(Value::as_object);
        if let (Some(stream_id), Some(error)) = (stream_id, error)
            && has_exact_keys(error, &["code", "message", "details"])
            && let (Some(code), Some(message), Some(details)) = (
                error.get("code").and_then(Value::as_str),
                error.get("message").and_then(Value::as_str),
                error.get("details").and_then(Value::as_object),
            )
        {
            return Ok(ServerFrame::Error {
                stream_id,
                error: RemoteStreamFailure {
                    code: code.to_owned(),
                    message: message.to_owned(),
                    details: Value::Object(details.clone()),
                },
            });
        }
    }
    Err("api gateway: invalid Remote stream server message".to_owned())
}

/// Whether one object carries exactly the given keys (no more, no fewer).
#[must_use]
pub fn has_exact_keys(value: &Map<String, Value>, expected: &[&str]) -> bool {
    value.len() == expected.len() && expected.iter().all(|key| value.contains_key(*key))
}

/// A non-empty string id, or `None`.
fn valid_id(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Whether one value is a plain JSON object (not an array, not null).
#[must_use]
pub fn is_json_object(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_object)
}

#[cfg(test)]
mod tests {
    use super::{
        CLOSE_BINARY, CLOSE_INVALID, ClientFrame, EVENTS_ENDPOINT, REASON_BINARY, REASON_INVALID,
        RemoteStreamFailure, ServerFrame, has_exact_keys, parse_client_frame, parse_server_frame,
    };
    use serde_json::json;

    #[test]
    fn four_uplink_and_three_downlink_frames_round_trip() {
        let open = parse_client_frame(
            r#"{"type":"open","streamId":"s1","endpoint":"session.follow","payload":{"a":1}}"#,
        )
        .expect("open");
        assert_eq!(
            open,
            ClientFrame::Open {
                stream_id: "s1".to_owned(),
                endpoint: "session.follow".to_owned(),
                payload: json!({"a":1}),
            }
        );
        let item =
            parse_client_frame(r#"{"type":"item","streamId":"s1","value":1}"#).expect("item");
        assert_eq!(
            item,
            ClientFrame::Item {
                stream_id: "s1".to_owned(),
                value: Some(json!(1)),
            }
        );
        let bare_item = parse_client_frame(r#"{"type":"item","streamId":"s1"}"#).expect("item");
        assert_eq!(
            bare_item,
            ClientFrame::Item {
                stream_id: "s1".to_owned(),
                value: None,
            }
        );
        assert_eq!(
            parse_client_frame(r#"{"type":"end","streamId":"s1"}"#).expect("end"),
            ClientFrame::End {
                stream_id: "s1".to_owned()
            }
        );
        assert_eq!(
            parse_client_frame(r#"{"type":"cancel","streamId":"s1"}"#).expect("cancel"),
            ClientFrame::Cancel {
                stream_id: "s1".to_owned()
            }
        );

        // The three downlink frames parse back from the serialized wire text.
        for frame in [
            ServerFrame::Item {
                stream_id: "s1".to_owned(),
                value: Some(json!({"x":1})),
            },
            ServerFrame::Error {
                stream_id: "s1".to_owned(),
                error: RemoteStreamFailure {
                    code: "gateway/protocol".to_owned(),
                    message: "boom".to_owned(),
                    details: json!({"endpoint":"e"}),
                },
            },
            ServerFrame::End {
                stream_id: "s1".to_owned(),
            },
        ] {
            let text = frame.to_text().expect("serialize");
            assert_eq!(parse_server_frame(&text).expect("parse"), frame);
        }
    }

    #[test]
    fn exact_key_sets_reject_extra_and_missing_keys() {
        for text in [
            r#"{"type":"end","streamId":"s1","extra":1}"#,
            r#"{"type":"item","streamId":""}"#,
            r#"{"type":"open","streamId":"s1","endpoint":"e"}"#,
            r#"{"type":"cancel"}"#,
        ] {
            parse_client_frame(text).expect_err("invalid frame");
        }
        // `open` requires a non-empty endpoint.
        parse_client_frame(r#"{"type":"open","streamId":"s1","endpoint":"","payload":{}}"#)
            .expect_err("empty endpoint");
    }

    #[test]
    fn binary_and_malformed_frames_carry_close_codes() {
        assert_eq!(CLOSE_BINARY, 1003);
        assert_eq!(REASON_BINARY, "text messages required");
        assert_eq!(CLOSE_INVALID, 1008);
        assert_eq!(REASON_INVALID, "invalid Remote stream request");
        for text in ["not json", "[]", r#"{"type":"bogus","streamId":"s1"}"#] {
            parse_client_frame(text).expect_err("malformed frame");
        }
    }

    #[test]
    fn exact_keys_helper_is_strict() {
        let map = json!({"a":1,"b":2});
        let map = map.as_object().expect("object");
        assert!(has_exact_keys(map, &["a", "b"]));
        assert!(has_exact_keys(map, &["b", "a"]));
        assert!(!has_exact_keys(map, &["a"]));
        assert!(!has_exact_keys(map, &["a", "b", "c"]));
    }

    #[test]
    fn the_events_endpoint_name_is_verbatim() {
        assert_eq!(EVENTS_ENDPOINT, "$events");
    }
}
