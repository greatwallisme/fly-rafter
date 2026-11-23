// Rust guideline compliant 2026-11-23
//! The wire documents the listener and its endpoint owners exchange
//! (appendix v3 §3 handler face).
//!
//! A dylib boundary carries no closures, so the request and response travel as
//! JSON: the listener sends [`RouteRequest`], the owning endpoint answers one
//! [`RouteReply`]. A reply status outside 100–599, or a malformed document, is
//! a handler failure and answers the per-request 400 face.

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
}

/// One handler reply document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteReply {
    /// The HTTP status code.
    pub status: u16,
    /// The response headers, name/value pairs in wire order.
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// The response body, base64-encoded (empty when absent).
    #[serde(default)]
    pub body: String,
}

impl RouteReply {
    /// A bodyless reply with one status.
    #[must_use]
    pub const fn status_only(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: String::new(),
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

#[cfg(test)]
mod tests {
    use super::RouteReply;

    #[test]
    fn header_lookup_is_case_insensitive() {
        let reply = RouteReply {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
            body: String::new(),
        };
        assert_eq!(reply.header("content-type"), Some("text/plain"));
        assert!(reply.has_valid_status());
        assert!(!RouteReply::status_only(700).has_valid_status());
    }
}
