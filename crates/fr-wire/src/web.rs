//! The Web entry's request/response wire documents (appendix v3 §3 handler
//! face, §4.4 body-mode).
//!
//! A dylib boundary carries no closures, so the carrier (`fr-web`) and a route
//! handler (`fr-web-api`, or any endpoint owner) exchange JSON: the carrier
//! sends [`RouteRequest`], the handler answers one [`RouteReply`]. A large
//! response body rides [`RouteReply::body_stream`] rather than one giant base64
//! payload, because a single dylib reply is capped at 16 MiB
//! ([`crate::outbound::MAX_REPLY_CAPACITY`]) and an `/api/file` image or a
//! session-export ZIP exceeds it. A `streaming` route's request body arrives as
//! [`BodyFrame`] chunks. These shapes live in `fr-wire` so both the carrier and
//! the API adapter link one definition and a domain crate never depends on the
//! entry crate.

use serde::{Deserialize, Serialize};

/// One inbound request document handed to a route handler endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteRequest {
    /// The HTTP method (uppercase, verbatim).
    pub method: String,
    /// The decoded pathname.
    pub path: String,
    /// The raw query string (`""` when absent).
    #[serde(default)]
    pub query: String,
    /// The request headers, name/value pairs in wire order.
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// The request body, base64-encoded (empty when absent).
    #[serde(default)]
    pub body: String,
    /// The Peer the carrier admitted this request as (the `/api` RPC seat's
    /// identity source; a route handler ignores it). Absent for an index or
    /// static request and for every scripted test document.
    ///
    /// The carrier fills this from the `connection#admit` verdict, so the
    /// gateway never has to re-authenticate a cookie and never trusts a
    /// request-body claim (appendix v3 §8.6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<serde_json::Value>,
}

impl RouteRequest {
    /// One header's first value by case-insensitive name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// One query parameter's decoded value (the last occurrence wins, the
    /// `URLSearchParams` `get` semantics).
    #[must_use]
    pub fn query_param(&self, name: &str) -> Option<String> {
        let mut found = None;
        for pair in self.query.split('&') {
            if let Some((key, value)) = pair.split_once('=')
                && key == name
            {
                found = Some(percent_decode(value));
            }
        }
        found
    }

    /// Every query pair in wire order, percent-decoded (the multi-value
    /// reads the upload route's `sessionId`/`name` compose).
    #[must_use]
    pub fn query_pairs(&self) -> Vec<(String, String)> {
        self.query
            .split('&')
            .filter_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                Some((key.to_owned(), percent_decode(value)))
            })
            .collect()
    }
}

/// Decodes `%XX` and `+` escapes in one query value (the minimal
/// application/x-www-form-urlencoded decoding a query value needs).
#[must_use]
pub fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                let high = (bytes[index + 1] as char).to_digit(16);
                let low = (bytes[index + 2] as char).to_digit(16);
                match (high, low) {
                    (Some(high), Some(low)) => {
                        out.push(u8::try_from(high * 16 + low).unwrap_or(bytes[index]));
                        index += 2;
                    }
                    _ => out.push(bytes[index]),
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One handler reply document.
///
/// A large response rides `body_stream`: when present, `body` is empty and the
/// carrier pulls `webApi#body-chunk` cursors until `end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteReply {
    /// The HTTP status code.
    pub status: u16,
    /// The response headers, name/value pairs in wire order.
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// The response body, base64-encoded (empty when absent or streamed).
    #[serde(default)]
    pub body: String,
    /// The body-stream cursor, when the response body is pulled in chunks.
    #[serde(
        default,
        rename = "bodyStream",
        skip_serializing_if = "Option::is_none"
    )]
    pub body_stream: Option<String>,
}

impl RouteReply {
    /// A bodyless reply with one status.
    #[must_use]
    pub const fn status_only(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: String::new(),
            body_stream: None,
        }
    }

    /// One header's first value by case-insensitive name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether this reply carries a valid HTTP status code.
    #[must_use]
    pub const fn has_valid_status(&self) -> bool {
        self.status >= 100 && self.status <= 599
    }
}

/// One streaming request-body frame the carrier hands a `streaming` route's
/// handler endpoint (appendix v3 §4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyFrame {
    /// The route pathname the body belongs to.
    pub route: String,
    /// The zero-based chunk index.
    pub seq: u64,
    /// The chunk bytes, base64-encoded (empty for an empty body's single frame).
    pub chunk: String,
    /// Whether this frame ends the request body.
    pub end: bool,
    /// The request's raw query string (the streaming seat's URL half; default
    /// `""` so the W1-d frame documents stay valid).
    #[serde(default)]
    pub query: String,
    /// The carrier's per-connection token (the accumulator's isolation key:
    /// two concurrent uploads must not merge their frames; default `""` for
    /// the W1-d frame documents and the single-connection tests).
    #[serde(default)]
    pub conn: String,
}

/// The handler's answer to one [`BodyFrame`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BodyFrameReply {
    /// Whether the chunk was accepted.
    #[serde(default)]
    pub ack: bool,
    /// An early response: when present the carrier writes it (with
    /// `connection: close`) and stops reading the request body.
    #[serde(default)]
    pub response: Option<RouteReply>,
}

#[cfg(test)]
mod tests {
    use super::{BodyFrame, RouteReply, RouteRequest, percent_decode};

    #[test]
    fn reply_header_lookup_is_case_insensitive() {
        let reply = RouteReply {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
            body: String::new(),
            body_stream: None,
        };
        assert_eq!(reply.header("content-type"), Some("text/plain"));
        assert!(reply.has_valid_status());
        assert!(!RouteReply::status_only(700).has_valid_status());
    }

    #[test]
    fn a_reply_round_trips_and_body_stream_is_optional() {
        let reply = RouteReply {
            status: 201,
            headers: vec![("x".to_owned(), "y".to_owned())],
            body: "AA==".to_owned(),
            body_stream: None,
        };
        let bytes = serde_json::to_vec(&reply).expect("encode");
        assert!(!String::from_utf8_lossy(&bytes).contains("bodyStream"));
        let back: RouteReply = serde_json::from_slice(&bytes).expect("decode");
        assert_eq!(back, reply);

        let streamed = RouteReply {
            body_stream: Some("c1".to_owned()),
            ..reply
        };
        let bytes = serde_json::to_vec(&streamed).expect("encode streamed");
        assert!(String::from_utf8_lossy(&bytes).contains("bodyStream"));
    }

    #[test]
    fn query_params_decode_percent_and_plus() {
        let request = RouteRequest {
            method: "GET".to_owned(),
            path: "/api/file".to_owned(),
            query: "path=%2Ftmp%2Fa%20b&x=1&x=2&name=a+b".to_owned(),
            headers: Vec::new(),
            body: String::new(),
            peer: None,
        };
        assert_eq!(request.query_param("path").as_deref(), Some("/tmp/a b"));
        assert_eq!(request.query_param("x").as_deref(), Some("2"), "last wins");
        assert_eq!(request.query_param("name").as_deref(), Some("a b"));
        assert_eq!(request.query_param("absent"), None);
    }

    #[test]
    fn percent_decode_handles_malformed_escapes() {
        assert_eq!(percent_decode("%2Ftmp"), "/tmp");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("a%"), "a%");
        assert_eq!(percent_decode("50%25"), "50%");
    }

    #[test]
    fn a_body_frame_round_trips() {
        let frame = BodyFrame {
            route: "/api/upload".to_owned(),
            seq: 3,
            chunk: "AAEC".to_owned(),
            end: false,
            query: String::new(),
            conn: String::new(),
        };
        let bytes = serde_json::to_vec(&frame).expect("encode");
        let back: BodyFrame = serde_json::from_slice(&bytes).expect("decode");
        assert_eq!(back, frame);
    }
}
