// Rust guideline compliant 2026-12-31
//! The `sessionAutoResume` Remote namespace (dsh
//! `@deepseek-ai/dsh-session-auto-resume`): the recovery card's `watch`
//! whole-view stream and `decide` unary.
//!
//! The adapter is a pure forwarder over the optional `sessionAutoResume`
//! service. `fr-web-api` does not statically inject the service: the plugin
//! grants the `webApi` provider access at its own setup, and a composition
//! without the plugin answers `gateway/internal` truthfully so the browser
//! card stays hidden and retries with its backoff.

use serde_json::{Value, json};

use fr_wire::services::session_auto_resume as wire;
use fr_wire::web_rpc::{CODE_BAD_REQUEST, CODE_INTERNAL, RpcError, RpcResult};

use crate::services::Services;

/// The adapter-tail stream id prefix for `sessionAutoResume/watch`.
pub const WATCH_STREAM_PREFIX: &str = "session-auto-resume-";

#[cfg(test)]
mod tests;

/// Dispatches one `sessionAutoResume` unary call; the watch stream opens
/// through the stream carrier (`webApi#stream-open`).
pub fn dispatch(services: &dyn Services, endpoint: &str, args: &Value) -> Option<RpcResult> {
    if endpoint != "sessionAutoResume/decide" {
        return None;
    }
    Some(decide(services, args))
}

fn decide(services: &dyn Services, args: &Value) -> RpcResult {
    let decision = match validate_decision(args) {
        Ok(decision) => decision,
        Err(error) => return RpcResult::failure(error),
    };
    match services.call(wire::SERVICE_NAME, wire::METHOD_DECIDE, decision) {
        Ok(reply) => {
            if let Some(error) = reply.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .or_else(|| error.as_str())
                    .unwrap_or("sessionAutoResume request refused");
                return RpcResult::failure(RpcError::new(
                    CODE_INTERNAL,
                    message.to_owned(),
                    json!({}),
                ));
            }
            RpcResult::value(reply)
        }
        Err(text) => RpcResult::failure(RpcError::new(
            CODE_INTERNAL,
            error_message(&text),
            json!({}),
        )),
    }
}

/// Validates one `SessionAutoResumeDecision` document (the service re-checks
/// the same shape on its side).
fn validate_decision(args: &Value) -> Result<&Value, RpcError> {
    let Some(decision) = args.get("decision") else {
        return Err(bad_request(
            "sessionAutoResume/decide requires a decision object",
        ));
    };
    let Some(object) = decision.as_object() else {
        return Err(bad_request(
            "sessionAutoResume/decide requires a decision object",
        ));
    };
    for key in object.keys() {
        if !matches!(key.as_str(), "resume" | "dismiss" | "acknowledge") {
            return Err(bad_request(format!(
                "sessionAutoResume/decide: decision carries unknown key \"{key}\""
            )));
        }
    }
    for field in ["resume", "dismiss"] {
        if !object.contains_key(field) {
            return Err(bad_request(format!(
                "sessionAutoResume/decide: decision.{field} is required"
            )));
        }
    }
    for field in ["resume", "dismiss", "acknowledge"] {
        if let Some(value) = object.get(field) {
            let valid = value
                .as_array()
                .is_some_and(|entries| entries.iter().all(Value::is_string));
            if !valid {
                return Err(bad_request(format!(
                    "sessionAutoResume/decide: decision.{field} must be an array of strings"
                )));
            }
        }
    }
    Ok(decision)
}

fn bad_request(message: impl Into<String>) -> RpcError {
    RpcError::new(CODE_BAD_REQUEST, message.into(), json!({}))
}

/// Opens the `sessionAutoResume/watch` stream through the service.
///
/// # Errors
///
/// `gateway/internal` when the service is absent or answers malformed.
pub fn watch_open(services: &dyn Services) -> Result<Value, RpcError> {
    let reply = services
        .call(wire::SERVICE_NAME, wire::METHOD_WATCH_OPEN, &json!({}))
        .map_err(|text| RpcError::new(CODE_INTERNAL, error_message(&text), json!({})))?;
    let frames = reply
        .get("frames")
        .filter(|frames| frames.is_array())
        .cloned()
        .ok_or_else(|| {
            RpcError::new(
                CODE_INTERNAL,
                "sessionAutoResume watch-open reply carries no frames",
                json!({}),
            )
        })?;
    let cursor = reply.get("cursor").and_then(Value::as_u64).ok_or_else(|| {
        RpcError::new(
            CODE_INTERNAL,
            "sessionAutoResume watch-open reply carries no cursor",
            json!({}),
        )
    })?;
    Ok(json!({ "frames": frames, "cursor": cursor }))
}

/// The `stream-open` reply for `sessionAutoResume/watch`: the opening whole
/// view plus the adapter-poll tail the gateway drains.
pub fn watch_stream_open(services: &dyn Services) -> Value {
    match watch_open(services) {
        Ok(open) => json!({
            "frames": open.get("frames").cloned().unwrap_or_else(|| json!([])),
            "tail": {
                "kind": "adapter",
                "streamId": format!("{WATCH_STREAM_PREFIX}{}", uuid::Uuid::new_v4()),
                "cursor": open.get("cursor").cloned().unwrap_or_else(|| json!(0)),
            },
        }),
        Err(error) => json!({
            "error": {
                "code": error.code,
                "message": error.message,
                "details": error.details,
            }
        }),
    }
}

/// Extracts the service's own refusal message from the host's `service_error`
/// envelope (the mcpManager adapter's one-level unwrap).
fn error_message(text: &str) -> String {
    let mut candidate = serde_json::from_str::<Value>(text).ok();
    if let Some(document) = candidate.as_ref()
        && document.get("error").is_none()
        && let Some(message) = document.get("message").and_then(Value::as_str)
    {
        if let Some(position) = message.find("failed: ") {
            candidate = serde_json::from_str(message[position + "failed: ".len()..].trim()).ok();
        } else if message.trim_start().starts_with('{') {
            candidate = serde_json::from_str(message.trim()).ok();
        }
    }
    let Some(document) = candidate.as_ref() else {
        return text.to_owned();
    };
    if let Some(message) = document.get("error") {
        if let Some(message) = message.get("message").and_then(Value::as_str) {
            return message.to_owned();
        }
        if let Some(message) = message.as_str() {
            return message.to_owned();
        }
    }
    if let Some(message) = document.get("message").and_then(Value::as_str) {
        return document
            .get("code")
            .and_then(Value::as_str)
            .map_or_else(|| message.to_owned(), |code| format!("{code}: {message}"));
    }
    text.to_owned()
}
