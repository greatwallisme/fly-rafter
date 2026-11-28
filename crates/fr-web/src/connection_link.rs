// Rust guideline compliant 2026-11-23
//! The carrier's one-directional link to the `connection` service (appendix v3
//! §4; B-case lazy wiring).
//!
//! The carrier (this crate) owns every socket. Per `/api` and index request it
//! calls the `connection` endpoints through [`Caller`] exactly once; the
//! `connection` side never calls back into this crate inside a request (a dylib
//! instance call is closed to re-entry). The link is installed after the
//! `web/connection/attach` event grants it, so a carrier with no `connection`
//! row still serves its public assets (the index simply has no auth gate).
//!
//! The bridge cap and listener scheme are read once per request through
//! [`ConnectionLink::limits`]; the request facts travel as the same
//! `{headers, method, path, query, token, nowMillis}` document every face reads.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::documents::RouteReply;
use crate::endpoints::Caller;
use crate::routes::Endpoint;

/// The endpoint set one attach installs (the `connection` face selectors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionEndpoints {
    /// The `connection` service name.
    pub service: String,
    /// The admit selector.
    pub admit: u32,
    /// The index-authorization selector.
    pub authorize_index: u32,
    /// The `/connect` selector.
    pub connect: u32,
    /// The limits selector.
    pub limits: u32,
}

impl ConnectionEndpoints {
    /// The default selectors the fr-wire `connection` face pins.
    #[must_use]
    pub fn wire(service: &str) -> Self {
        Self {
            service: service.to_owned(),
            admit: fr_wire::services::connection::METHOD_ADMIT,
            authorize_index: fr_wire::services::connection::METHOD_AUTHORIZE_INDEX,
            connect: fr_wire::services::connection::METHOD_AUTHORIZE_CONNECT,
            limits: fr_wire::services::connection::METHOD_LIMITS,
        }
    }
}

/// The installed link: the caller plus the endpoint set.
#[derive(Clone)]
pub struct ConnectionLink {
    caller: Arc<dyn Caller>,
    endpoints: ConnectionEndpoints,
}

impl std::fmt::Debug for ConnectionLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionLink")
            .field("endpoints", &self.endpoints)
            .finish_non_exhaustive()
    }
}

/// The admit verdict the carrier acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admit {
    /// A live Peer (proceed).
    Peer(Value),
    /// An untrusted authority (`403`).
    Forbidden,
    /// A trusted but unauthenticated request (`401`).
    Unauthenticated,
}

/// The index-authorization outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexAuth {
    /// Serve the index bytes.
    Serve,
    /// Write this response instead of the index.
    Respond(RouteReply),
}

/// The per-request limits (the bridge cap and the listener scheme).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionLimits {
    /// The `/api` buffered body cap.
    pub max_request_body_bytes: usize,
    /// The listener scheme (`http:` / `https:`).
    pub scheme: String,
    /// The advertised root carrying the launch token, when the connection row
    /// has a surface to authenticate (the URL line reads it; `None` when the
    /// row answered without one).
    pub authenticated_url: Option<String>,
}

impl ConnectionLink {
    /// Installs the link.
    #[must_use]
    pub fn new(caller: Arc<dyn Caller>, endpoints: ConnectionEndpoints) -> Self {
        Self { caller, endpoints }
    }

    /// The endpoint for one selector off the connection service.
    fn endpoint(&self, method: u32) -> Endpoint {
        Endpoint {
            service: self.endpoints.service.clone(),
            method,
        }
    }

    /// Calls one face with the request document and parses the reply.
    fn call(&self, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
        let reply = self.caller.require(&self.endpoint(method), &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("connection reply is not JSON: {error}"))
    }

    /// Admits one request.
    ///
    /// # Errors
    ///
    /// An endpoint failure refuses (the carrier answers `401`); a malformed
    /// verdict refuses too.
    pub fn admit(&self, request: &Value) -> Result<Admit, String> {
        let reply = self.call(self.endpoints.admit, request)?;
        Ok(match reply.get("status").and_then(Value::as_u64) {
            Some(403) => Admit::Forbidden,
            Some(_) => Admit::Unauthenticated,
            None => reply
                .get("peer")
                .map_or(Admit::Unauthenticated, |peer| Admit::Peer(peer.clone())),
        })
    }

    /// Authorizes one index request.
    ///
    /// # Errors
    ///
    /// An endpoint failure refuses (the carrier answers `401`).
    pub fn authorize_index(&self, request: &Value) -> Result<IndexAuth, String> {
        let reply = self.call(self.endpoints.authorize_index, request)?;
        if reply.get("serve").and_then(Value::as_bool) == Some(true) {
            return Ok(IndexAuth::Serve);
        }
        let status = reply
            .get("status")
            .and_then(Value::as_u64)
            .and_then(|status| u16::try_from(status).ok())
            .ok_or_else(|| "connection index reply carries no status".to_owned())?;
        let headers = reply
            .get("headers")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| {
                        let pair = row.as_array()?;
                        Some((
                            pair.first()?.as_str()?.to_owned(),
                            pair.get(1)?.as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let body = reply
            .get("body")
            .and_then(Value::as_str)
            .map(|text| base64::engine::general_purpose::STANDARD.encode(text.as_bytes()))
            .unwrap_or_default();
        Ok(IndexAuth::Respond(RouteReply {
            status,
            headers,
            body,
            body_stream: None,
        }))
    }

    /// Exchanges the `/connect` token for the API redirect.
    ///
    /// # Errors
    ///
    /// An endpoint failure refuses (the carrier answers `401`).
    pub fn connect(&self, request: &Value) -> Result<RouteReply, String> {
        let reply = self.call(self.endpoints.connect, request)?;
        if let Some(response) = reply.get("response") {
            return response_from_value(response);
        }
        response_from_value(&reply)
    }

    /// Reads the bridge cap and listener scheme.
    ///
    /// # Errors
    ///
    /// An endpoint failure refuses (the carrier falls back to the W1-a 1 MiB
    /// cap and the plain scheme).
    pub fn limits(&self) -> Result<ConnectionLimits, String> {
        self.limits_for(None)
    }

    /// Reads the bridge cap, the listener scheme, and the authenticated URL for
    /// one advertised root (the URL line passes `publicUrl ?? listener origin`).
    ///
    /// # Errors
    ///
    /// An endpoint failure or a reply without the bridge cap.
    pub fn limits_for(&self, base: Option<&str>) -> Result<ConnectionLimits, String> {
        let request = base.map_or_else(|| json!({}), |base| json!({ "base": base }));
        let reply = self.call(self.endpoints.limits, &request)?;
        let max_request_body_bytes = reply
            .get("maxRequestBodyBytes")
            .and_then(Value::as_u64)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or_else(|| "connection limits reply carries no maxRequestBodyBytes".to_owned())?;
        let scheme = reply
            .get("scheme")
            .and_then(Value::as_str)
            .unwrap_or("http:")
            .to_owned();
        let authenticated_url = reply
            .get("authenticatedUrl")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(ConnectionLimits {
            max_request_body_bytes,
            scheme,
            authenticated_url,
        })
    }
}

/// Builds one [`RouteReply`] from a response value (`{status, headers, body}`).
fn response_from_value(value: &Value) -> Result<RouteReply, String> {
    let status = value
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|status| u16::try_from(status).ok())
        .ok_or_else(|| "connection response carries no status".to_owned())?;
    let headers = value
        .get("headers")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let pair = row.as_array()?;
                    Some((
                        pair.first()?.as_str()?.to_owned(),
                        pair.get(1)?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let body = value
        .get("body")
        .and_then(Value::as_str)
        .map(|text| base64::engine::general_purpose::STANDARD.encode(text.as_bytes()))
        .unwrap_or_default();
    Ok(RouteReply {
        status,
        headers,
        body,
        body_stream: None,
    })
}

/// The request document every connection face reads, built once per request.
#[must_use]
pub fn request_document(
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    token: Option<&str>,
    now_millis: u64,
) -> Value {
    json!({
        "method": method,
        "path": path,
        "query": query,
        "headers": headers,
        "token": token,
        "nowMillis": now_millis,
    })
}

/// The `/connect` route the carrier registers and the connection link serves.
#[must_use]
pub const fn mux_connect_path() -> &'static str {
    fr_web_connect_path()
}

/// The `/connect` path constant (kept off the fr-web-connection crate so the
/// carrier does not link the connection artifact's rlib).
const fn fr_web_connect_path() -> &'static str {
    "/connect"
}

/// The `?token=` value from a raw query string, when present (the launch
/// token channel; the carrier forwards it to the index gate only).
#[must_use]
pub fn query_token(query: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == "token")
        .map(|(_, value)| value.to_owned())
}

/// Whether a declared buffered body crosses the cap (the `413` +
/// `connection: close` arm).
#[must_use]
pub fn precheck(declared: Option<usize>, max_bytes: usize) -> bool {
    declared.is_some_and(|length| length > max_bytes)
}

/// The current Unix time in milliseconds (saturating at zero on a clock that
/// predates the epoch).
#[must_use]
pub fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::{query_token, request_document};

    #[test]
    fn query_token_extracts_the_launch_token() {
        assert_eq!(query_token("token=abc"), Some("abc".to_owned()));
        assert_eq!(query_token("a=1&token=xyz&b=2"), Some("xyz".to_owned()));
        assert_eq!(query_token(""), None);
        assert_eq!(query_token("other=1"), None);
    }

    #[test]
    fn request_document_carries_the_token_field() {
        let document = request_document(
            "GET",
            "/",
            "token=abc",
            &[("host".to_owned(), "127.0.0.1".to_owned())],
            query_token("token=abc").as_deref(),
            42,
        );
        assert_eq!(document["token"], "abc");
        assert_eq!(document["nowMillis"], 42);
    }
}
