// Rust guideline compliant 2026-11-26
//! The W5 feedback roster adapters (appendix v3 §8.5 rows 8-9): the
//! `messageFeedback` three-method band and the `sessionFeedback`
//! record, forwarded verbatim to the `fr-feedback` domain faces.
//!
//! The adapter is the pure transport seam (the schedule judgment): the
//! domain answers every business refusal on its own ok/failure envelope,
//! so this module only maps the transport refusal onto
//! `gateway/internal` and never fabricates a business value.

use fr_wire::services::{message_feedback as wire, session_feedback};
use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// Dispatches one `messageFeedback/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn message_feedback_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    // The dsh `MessageFeedbackPutRequest.ifVersion` is `Version | null`:
    // `null` is the requirement "no item may exist yet" (the first
    // rating), so a present key with a `null` value is a valid argument,
    // not a missing one. A present-but-illegal value (a number, an empty
    // string) stays a refusal. `delete`'s version is a bare
    // `MessageFeedbackVersion` (dsh types.ts), so it keeps the string-only
    // gate below.
    match method {
        "list" => {
            if let Some(refusal) = missing_fields(args, &["sessionId"]) {
                return Some(refusal);
            }
            Some(call(services, wire::SERVICE_NAME, wire::METHOD_LIST, args))
        }
        "put" => {
            if let Some(refusal) = missing_fields(args, &["sessionId", "messageId", "rating"]) {
                return Some(refusal);
            }
            // The dsh `MessageFeedbackPutRequest.ifVersion` is a REQUIRED
            // field of type `Version | null`: `null` is the demand "no item
            // may exist yet" (the first rating), so the key must be
            // present and its value must be `null` or a non-empty string.
            // A missing key or an illegal value is refused here. `delete`'s
            // version is a bare `MessageFeedbackVersion` (dsh types.ts), so
            // it keeps the string-only gate above.
            if !version_is_legal(args) {
                return Some(version_refusal());
            }
            Some(call(services, wire::SERVICE_NAME, wire::METHOD_PUT, args))
        }
        "delete" => {
            if let Some(refusal) = missing_fields(args, &["sessionId", "messageId", "ifVersion"]) {
                return Some(refusal);
            }
            Some(call(
                services,
                wire::SERVICE_NAME,
                wire::METHOD_DELETE,
                args,
            ))
        }
        _ => None,
    }
}

/// Whether the put's required `ifVersion` holds a legal argument (the dsh
/// `Version | null`): an explicit `null` is the cold-write demand and a
/// non-empty string is the observed token; a missing key or any other value
/// is not. The value itself rides through verbatim to the domain face, so
/// this gate only decides admission.
fn version_is_legal(args: &Value) -> bool {
    match args.get("ifVersion") {
        Some(Value::Null) => true,
        Some(Value::String(text)) => !text.is_empty(),
        None | Some(_) => false,
    }
}

/// The refusal for an `ifVersion` that is missing or neither `null` nor a
/// non-empty string.
fn version_refusal() -> RpcResult {
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_BAD_REQUEST,
        "messageFeedback.put requires ifVersion to be a non-empty string or null".to_owned(),
        json!({ "fields": ["ifVersion"] }),
    ))
}

/// Dispatches one `sessionFeedback/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn session_feedback_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "record" => {
            if let Some(refusal) = missing_fields(args, &["sessionId"]) {
                return Some(refusal);
            }
            Some(call(
                services,
                session_feedback::SERVICE_NAME,
                session_feedback::METHOD_RECORD,
                args,
            ))
        }
        _ => None,
    }
}

/// The required-field gate (the dsh exact-named-args schema's
/// missing-field arm): every named field must be a non-empty string.
fn missing_fields(args: &Value, requires: &[&str]) -> Option<RpcResult> {
    let missing: Vec<&str> = requires
        .iter()
        .copied()
        .filter(|field| {
            args.get(field)
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        })
        .collect();
    if missing.is_empty() {
        return None;
    }
    Some(RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_BAD_REQUEST,
        format!(
            "messageFeedback call requires non-empty string fields: {}",
            missing.join(", ")
        ),
        json!({ "fields": missing }),
    )))
}

/// The coded live-resolution refusals the feedback engine raises on the
/// failure channel (the dsh `liveSession` `RemoteError` codes).
const LIVE_RESOLUTION_CODES: [&str; 2] = ["session/not-found", "session/agent-busy"];

/// Extracts one coded live-resolution refusal from a transport failure
/// text (the service body carries `{"error": "<code>: <message>"}`).
pub(super) fn coded_live_failure(error: &str) -> Option<(&'static str, String)> {
    let start = error.find("{\"error\":")?;
    let doc: Value = serde_json::from_str(&error[start..]).ok()?;
    let text = doc.get("error")?.as_str()?;
    for code in LIVE_RESOLUTION_CODES {
        if let Some(message) = text.strip_prefix(&format!("{code}: ")) {
            return Some((code, message.to_owned()));
        }
    }
    None
}

/// Calls one feedback face and maps the transport refusal: the coded
/// live-resolution failures keep their dsh `RemoteError` codes, every
/// other transport fault is `gateway/internal` (the business ok/failure
/// envelope rides the reply body verbatim).
fn call(services: &dyn Services, service: &str, wire_method: u32, args: &Value) -> RpcResult {
    match services.call(service, wire_method, args) {
        Ok(reply) => RpcResult::value(reply),
        Err(error) => {
            if let Some((code, message)) = coded_live_failure(&error) {
                return RpcResult::failure(RpcError::new(code, message, json!({})));
            }
            RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                error,
                json!({}),
            ))
        }
    }
}
