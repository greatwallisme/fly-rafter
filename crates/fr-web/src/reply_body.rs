// Rust guideline compliant 2026-11-23
//! Response-body chunk pull and streaming request-body pump (appendix v3 §4.4;
//! the W1-d carrier faces).
//!
//! A dylib reply is capped at 16 MiB (`dougong-dylib` `MAX_OUTPUT_BYTES`), so a
//! large response body (an `/api/file` image up to the 20 MiB image cap, or a
//! session-export ZIP of any size) cannot ride one `RouteReply`. The handler
//! answers a `bodyStream` cursor instead and the carrier pulls it in bounded
//! chunks, each a normal tiny reply. The same shape, in reverse, carries a
//! `streaming` route's request body: the carrier reads a chunk from the socket
//! and `require`s the handler with a [`BodyFrame`].
//!
//! Everything here is pure arithmetic over the `Caller` and the socket; the
//! listener owns the I/O and this module owns the chunking rules.

use base64::Engine as _;
use serde_json::{Value, json};

use crate::documents::{BodyFrame, BodyFrameReply, RouteReply};
use crate::endpoints::Caller;
use crate::routes::Endpoint;

/// The `webApi#body-chunk` selector (pinned against `fr-wire`).
pub const METHOD_BODY_CHUNK: u32 = fr_wire::services::web_api::METHOD_BODY_CHUNK;
/// The `webApi#cancel-body` selector.
pub const METHOD_CANCEL_BODY: u32 = fr_wire::services::web_api::METHOD_CANCEL_BODY;
/// The `webApi#body-frame` selector.
pub const METHOD_BODY_FRAME: u32 = fr_wire::services::web_api::METHOD_BODY_FRAME;
/// The response-body chunk ceiling (256 KiB).
pub const BODY_CHUNK_BYTES: usize = fr_wire::services::web_api::BODY_CHUNK_BYTES;

/// One pulled body chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PulledChunk {
    /// The chunk bytes.
    pub data: Vec<u8>,
    /// Whether this chunk ends the body.
    pub end: bool,
}

/// One early response a streaming handler returned before the request body
/// finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDecision {
    /// Whether the handler accepted the chunk.
    pub ack: bool,
    /// An early response: when present the carrier writes it (with
    /// `connection: close`) and stops the body pump.
    pub response: Option<RouteReply>,
}

/// The endpoint that owns the `webApi` body faces.
#[must_use]
pub fn web_api_endpoint(method: u32) -> Endpoint {
    Endpoint {
        service: fr_wire::services::web_api::SERVICE_NAME.to_owned(),
        method,
    }
}

/// Pulls one response-body chunk for a cursor.
///
/// # Errors
///
/// An endpoint failure or a malformed chunk document.
pub fn pull_chunk(caller: &dyn Caller, cursor: &str) -> Result<PulledChunk, String> {
    let payload = serde_json::to_vec(&json!({ "chunkId": cursor }))
        .map_err(|error| format!("body chunk encode: {error}"))?;
    let reply = caller.require(&web_api_endpoint(METHOD_BODY_CHUNK), &payload)?;
    let document: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("body chunk reply is not JSON: {error}"))?;
    let encoded = document
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| "body chunk reply carries no data".to_owned())?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| format!("body chunk data is not base64: {error}"))?;
    let end = document
        .get("end")
        .and_then(Value::as_bool)
        .ok_or_else(|| "body chunk reply carries no end flag".to_owned())?;
    Ok(PulledChunk { data, end })
}

/// Releases one response-body cursor (best effort: the carrier's write failed,
/// so a release failure must not mask the original diagnostic).
pub fn cancel_body(caller: &dyn Caller, cursor: &str) {
    if let Ok(payload) = serde_json::to_vec(&json!({ "chunkId": cursor })) {
        let _ = caller.require(&web_api_endpoint(METHOD_CANCEL_BODY), &payload);
    }
}

/// Hands one streaming request-body chunk to a handler and reads its decision.
///
/// # Errors
///
/// An endpoint failure or a malformed reply document.
pub fn send_body_frame(
    caller: &dyn Caller,
    route_path: &str,
    query: &str,
    conn: &str,
    seq: u64,
    chunk: &[u8],
    end: bool,
) -> Result<StreamDecision, String> {
    let frame = BodyFrame {
        route: route_path.to_owned(),
        seq,
        chunk: base64::engine::general_purpose::STANDARD.encode(chunk),
        end,
        query: query.to_owned(),
        conn: conn.to_owned(),
    };
    let payload =
        serde_json::to_vec(&frame).map_err(|error| format!("body frame encode: {error}"))?;
    // Every streaming route's body chunks reach the one `webApi#body-frame`
    // face; the `route` field names which route's handler consumes them.
    let reply = caller.require(&web_api_endpoint(METHOD_BODY_FRAME), &payload)?;
    let decision: BodyFrameReply = serde_json::from_slice(&reply)
        .map_err(|error| format!("body frame reply is not JSON: {error}"))?;
    Ok(StreamDecision {
        ack: decision.ack,
        response: decision.response,
    })
}

#[cfg(test)]
mod tests {
    use super::{BODY_CHUNK_BYTES, cancel_body, pull_chunk, send_body_frame};
    use crate::endpoints::Caller;
    use crate::routes::Endpoint;
    use base64::Engine as _;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeCaller {
        handlers: Mutex<BTreeMap<u32, Vec<Value>>>,
        seen: Mutex<Vec<(u32, Value)>>,
    }

    impl FakeCaller {
        fn script(&self, method: u32, replies: Vec<Value>) {
            self.handlers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(method, replies);
        }

        fn seen(&self) -> Vec<(u32, Value)> {
            self.seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    impl Caller for FakeCaller {
        fn require(&self, endpoint: &Endpoint, payload: &[u8]) -> Result<Vec<u8>, String> {
            let request: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
            self.seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((endpoint.method, request));
            let mut handlers = self
                .handlers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let queue = handlers
                .get_mut(&endpoint.method)
                .ok_or_else(|| format!("endpoint {} is unscripted", endpoint.method))?;
            if queue.is_empty() {
                return Err("no more scripted replies".to_owned());
            }
            let next = queue.remove(0);
            drop(handlers);
            serde_json::to_vec(&next).map_err(|error| error.to_string())
        }
    }

    const CHUNK: u32 = fr_wire::services::web_api::METHOD_BODY_CHUNK;
    const FRAME: u32 = fr_wire::services::web_api::METHOD_BODY_FRAME;
    const CANCEL: u32 = fr_wire::services::web_api::METHOD_CANCEL_BODY;

    #[test]
    fn the_chunk_ceiling_is_256_kib() {
        assert_eq!(BODY_CHUNK_BYTES, 256 * 1024);
    }

    #[test]
    fn pull_chunk_decodes_the_bytes_and_end_flag() {
        let caller = FakeCaller::default();
        let data = base64::engine::general_purpose::STANDARD.encode(b"hello");
        caller.script(
            CHUNK,
            vec![
                json!({ "data": data, "end": false }),
                json!({ "data": "", "end": true }),
            ],
        );
        let first = pull_chunk(&caller, "c1").expect("first chunk");
        assert_eq!(&first.data, b"hello");
        assert!(!first.end);
        assert_eq!(caller.seen()[0], (CHUNK, json!({ "chunkId": "c1" })));
        let last = pull_chunk(&caller, "c1").expect("last chunk");
        assert_eq!(last.data, Vec::<u8>::new());
        assert!(last.end);
    }

    #[test]
    fn pull_chunk_rejects_missing_fields() {
        let caller = FakeCaller::default();
        caller.script(CHUNK, vec![json!({ "end": true })]);
        pull_chunk(&caller, "c1").expect_err("missing data refuses");
    }

    #[test]
    fn cancel_body_is_best_effort() {
        // No scripted reply: the require fails, and cancel swallows it.
        let caller = FakeCaller::default();
        cancel_body(&caller, "c9");
        // A scripted reply records the call.
        let caller = FakeCaller::default();
        caller.script(CANCEL, vec![json!({})]);
        cancel_body(&caller, "c9");
        assert_eq!(caller.seen()[0], (CANCEL, json!({ "chunkId": "c9" })));
    }

    #[test]
    fn send_body_frame_carries_the_chunk_and_reads_the_decision() {
        let caller = FakeCaller::default();
        caller.script(
            FRAME,
            vec![
                json!({ "ack": true }),
                json!({ "ack": false, "response": { "status": 413, "headers": [], "body": "" } }),
            ],
        );
        let first =
            send_body_frame(&caller, "/api/upload", "", "", 0, b"abc", false).expect("frame");
        assert!(first.ack);
        assert!(first.response.is_none());
        let second = send_body_frame(&caller, "/api/upload", "", "", 1, b"", true).expect("frame");
        assert!(!second.ack);
        assert_eq!(second.response.expect("early response").status, 413);
        let recorded = caller.seen();
        assert_eq!(recorded[0].1["seq"], 0);
        assert_eq!(recorded[0].1["end"], false);
    }

    #[test]
    fn the_web_api_endpoint_names_the_face() {
        let endpoint = super::web_api_endpoint(2);
        assert_eq!(endpoint.service, "webApi");
        assert_eq!(endpoint.method, 2);
    }
}
