// Rust guideline compliant 2026-11-23
//! The endpoint call face the listener uses (appendix v3 §3 handler face).
//!
//! A dylib boundary carries no closures, so every route, upgrade, index
//! contributor, and index tap names a `{service, method}` endpoint. The
//! listener reaches those endpoints through the [`Caller`] trait: the shell
//! implements it over the host vtable, tests implement it with a scripted fake
//! (the real-setup + fake-vtable pattern), and the listener stays testable
//! without a host.

use serde::de::DeserializeOwned;

use crate::documents::{RouteReply, RouteRequest};
use crate::index_inject::Injection;
use crate::routes::Endpoint;

/// One endpoint call face: the payload bytes in, the reply bytes out.
pub trait Caller: Send + Sync {
    /// Calls one endpoint; the reply is the endpoint's raw JSON bytes.
    ///
    /// # Errors
    ///
    /// The endpoint failure text (the host `require` diagnostic, or the
    /// scripted fake's refusal).
    fn require(&self, endpoint: &Endpoint, payload: &[u8]) -> Result<Vec<u8>, String>;
}

/// One index tap's reply: the transformed html.
#[derive(serde::Deserialize)]
struct TapReply {
    html: String,
}

fn call_typed<T: DeserializeOwned>(
    caller: &dyn Caller,
    endpoint: &Endpoint,
    payload: &[u8],
) -> Result<T, String> {
    let bytes = caller.require(endpoint, payload)?;
    serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "endpoint {}#{} replied a malformed document: {error}",
            endpoint.service, endpoint.method
        )
    })
}

/// Calls one route handler with a request document.
///
/// # Errors
///
/// An endpoint failure, or a reply whose status is outside 100–599, refuses
/// (the per-request 400 face).
pub fn call_route(
    caller: &dyn Caller,
    endpoint: &Endpoint,
    request: &RouteRequest,
) -> Result<RouteReply, String> {
    let payload =
        serde_json::to_vec(request).map_err(|error| format!("request encode: {error}"))?;
    let reply: RouteReply = call_typed(caller, endpoint, &payload)?;
    if !reply.has_valid_status() {
        return Err(format!(
            "endpoint {}#{} replied status {} outside 100-599",
            endpoint.service, endpoint.method, reply.status
        ));
    }
    Ok(reply)
}

/// Calls one index contributor for its current rows (fresh per render).
///
/// # Errors
///
/// An endpoint failure or a malformed rows document refuses.
pub fn call_rows(caller: &dyn Caller, endpoint: &Endpoint) -> Result<Vec<Injection>, String> {
    call_typed(caller, endpoint, b"{}")
}

/// Calls one raw index tap with the rendered html and answers the transformed
/// html.
///
/// # Errors
///
/// An endpoint failure or a malformed reply document refuses.
pub fn call_tap(caller: &dyn Caller, endpoint: &Endpoint, html: &str) -> Result<String, String> {
    let payload = serde_json::to_vec(&serde_json::json!({ "html": html }))
        .map_err(|error| error.to_string())?;
    let reply: TapReply = call_typed(caller, endpoint, &payload)?;
    Ok(reply.html)
}

/// Asks one fallback endpoint's index gate whether the index may be served.
///
/// A missing gate answer admits (the served form's default); an explicit
/// `{"allow": false}` refuses. An endpoint failure also refuses, because the
/// gate is a security boundary (fail-closed).
#[must_use]
pub fn authorize_index(caller: &dyn Caller, endpoint: &Endpoint, request: &RouteRequest) -> bool {
    let Ok(payload) = serde_json::to_vec(request) else {
        return false;
    };
    let Ok(bytes) = caller.require(endpoint, &payload) else {
        return false;
    };
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|value| value.get("allow").and_then(serde_json::Value::as_bool))
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::{Caller, authorize_index, call_route, call_rows, call_tap};
    use crate::documents::{RouteReply, RouteRequest};
    use crate::index_inject::Injection;
    use crate::routes::Endpoint;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// A scripted caller: one canned reply per method, the payloads recorded.
    #[derive(Debug, Default)]
    struct FakeCaller {
        replies: Mutex<BTreeMap<u32, Result<Vec<u8>, String>>>,
    }

    impl FakeCaller {
        fn script(&self, method: u32, reply: Result<Vec<u8>, String>) {
            self.replies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(method, reply);
        }
    }

    impl Caller for FakeCaller {
        fn require(&self, endpoint: &Endpoint, _payload: &[u8]) -> Result<Vec<u8>, String> {
            self.replies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&endpoint.method)
                .cloned()
                .unwrap_or_else(|| Err("unscripted".to_owned()))
        }
    }

    fn endpoint(method: u32) -> Endpoint {
        Endpoint {
            service: "test".to_owned(),
            method,
        }
    }

    fn request() -> RouteRequest {
        RouteRequest {
            method: "GET".to_owned(),
            path: "/x".to_owned(),
            query: String::new(),
            headers: Vec::new(),
            body: String::new(),
            peer: None,
        }
    }

    #[test]
    fn route_calls_parse_replies_and_refuse_bad_statuses() {
        let caller = FakeCaller::default();
        caller.script(1, Ok(br#"{"status":200,"headers":[],"body":""}"#.to_vec()));
        let reply = call_route(&caller, &endpoint(1), &request()).expect("route reply");
        assert_eq!(reply.status, 200);

        caller.script(2, Ok(br#"{"status":700,"headers":[],"body":""}"#.to_vec()));
        call_route(&caller, &endpoint(2), &request()).expect_err("a bad status refuses");

        caller.script(3, Ok(b"not json".to_vec()));
        call_route(&caller, &endpoint(3), &request()).expect_err("malformed JSON refuses");
    }

    #[test]
    fn rows_come_back_as_injections() {
        let caller = FakeCaller::default();
        caller.script(
            1,
            Ok(br#"[{"kind":"script","placement":"body","text":"window.x=1"}]"#.to_vec()),
        );
        let rows = call_rows(&caller, &endpoint(1)).expect("rows");
        assert_eq!(rows.len(), 1);
        assert!(matches!(rows[0], Injection::Script { .. }));
    }

    #[test]
    fn taps_receive_html_and_answer_html() {
        let caller = FakeCaller::default();
        caller.script(1, Ok(br#"{"html":"<p>tapped</p>"}"#.to_vec()));
        let out = call_tap(&caller, &endpoint(1), "<p>x</p>").expect("tap");
        assert_eq!(out, "<p>tapped</p>");
    }

    #[test]
    fn the_index_gate_defaults_to_admit_and_refuses_on_failure() {
        let caller = FakeCaller::default();
        caller.script(1, Ok(br"{}".to_vec()));
        assert!(authorize_index(&caller, &endpoint(1), &request()));
        caller.script(2, Ok(br#"{"allow":false}"#.to_vec()));
        assert!(!authorize_index(&caller, &endpoint(2), &request()));
        caller.script(3, Err("failed".to_owned()));
        assert!(!authorize_index(&caller, &endpoint(3), &request()));
        assert!(!authorize_index(&caller, &endpoint(99), &request()));
    }

    #[test]
    fn a_reply_document_round_trips() {
        let reply = RouteReply {
            status: 201,
            headers: vec![("x".to_owned(), "y".to_owned())],
            body: "AA==".to_owned(),
            body_stream: None,
        };
        let bytes = serde_json::to_vec(&reply).expect("encode");
        let back: RouteReply = serde_json::from_slice(&bytes).expect("decode");
        assert_eq!(back, reply);
    }
}
