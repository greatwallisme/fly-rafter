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
    let (wire_method, requires) = match method {
        "list" => (wire::METHOD_LIST, &["sessionId"][..]),
        "put" => (
            wire::METHOD_PUT,
            &["sessionId", "messageId", "rating", "ifVersion"][..],
        ),
        "delete" => (
            wire::METHOD_DELETE,
            &["sessionId", "messageId", "ifVersion"][..],
        ),
        _ => return None,
    };
    if let Some(refusal) = missing_fields(args, requires) {
        return Some(refusal);
    }
    Some(call(services, wire::SERVICE_NAME, wire_method, args))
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

/// Calls one feedback face and maps only the transport refusal (the
/// business ok/failure envelope rides the reply body verbatim).
fn call(services: &dyn Services, service: &str, wire_method: u32, args: &Value) -> RpcResult {
    match services.call(service, wire_method, args) {
        Ok(reply) => RpcResult::value(reply),
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}
