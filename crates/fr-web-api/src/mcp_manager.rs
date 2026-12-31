// Rust guideline compliant 2026-12-31
//! The `mcpManager` Remote namespace (dsh `@deepseek-ai/dsh-mcp-manager`):
//! the management-surface list stream plus `restart` and `probe`.
//!
//! The adapter is a pure forwarder over the `mcpManager` service. The service
//! owns the fleet reconciliation and the cleanup-failure records; this layer
//! maps its plain thrown-`Error` refusals onto the dsh gateway's
//! `gateway/internal` failure and translates the stream into the adapter-poll
//! tail the gateway drains.

use fr_wire::services::mcp_manager as wire;
use fr_wire::web_rpc::{CODE_BAD_REQUEST, CODE_INTERNAL, RpcError, RpcResult};
use serde_json::{Value, json};

use crate::services::Services;

#[cfg(test)]
mod tests;

/// The adapter-tail stream id the opening frame names for `mcpManager/watch`.
/// The manager's list watermark is the cursor; the id carries no per-stream
/// state.
pub const WATCH_STREAM_ID: &str = "mcp-watch";

/// Dispatches one `mcpManager` unary method; `None` when the namespace or
/// method is outside this module (the stream opens through the stream carrier).
#[must_use]
pub fn dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    let wire_method = match method {
        "restart" => wire::METHOD_RESTART,
        "probe" => wire::METHOD_PROBE,
        _ => return None,
    };
    Some(forward(services, method, wire_method, args))
}

/// Forwards one name-addressed management call.
fn forward(services: &dyn Services, method: &str, wire_method: u32, args: &Value) -> RpcResult {
    let Some(name) = args.get("name").and_then(Value::as_str) else {
        return RpcResult::failure(RpcError::new(
            CODE_BAD_REQUEST,
            format!("mcpManager.{method} requires the name field"),
            json!({}),
        ));
    };
    match services.call(wire::SERVICE_NAME, wire_method, &json!({ "name": name })) {
        Ok(reply) => {
            if let Some(error) = reply.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("mcpManager request refused");
                return RpcResult::failure(RpcError::new(CODE_INTERNAL, message, json!({})));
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

/// Opens the `mcpManager/watch` stream: the opening complete server list and
/// the manager watermark the adapter tail resumes from.
///
/// # Errors
///
/// `gateway/internal` when the service is unreachable or answers malformed.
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
                "mcpManager watch-open reply carries no frames",
                json!({}),
            )
        })?;
    let cursor = reply.get("cursor").and_then(Value::as_u64).ok_or_else(|| {
        RpcError::new(
            CODE_INTERNAL,
            "mcpManager watch-open reply carries no cursor",
            json!({}),
        )
    })?;
    Ok(json!({ "frames": frames, "cursor": cursor }))
}

/// The `stream-open` reply for `mcpManager/watch`: the opening frames and the
/// adapter-poll tail the gateway drains.
#[must_use]
pub fn watch_stream_open(services: &dyn Services) -> Value {
    match watch_open(services) {
        Ok(open) => json!({
            "frames": open.get("frames").cloned().unwrap_or_else(|| json!([])),
            "tail": {
                "kind": "adapter",
                "streamId": WATCH_STREAM_ID,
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
/// envelope (the settings adapter's one-level unwrap).
fn error_message(text: &str) -> String {
    let mut candidate = serde_json::from_str::<Value>(text).ok();
    if let Some(document) = candidate.as_ref()
        && document.get("error").is_none()
        && let Some(message) = document.get("message").and_then(Value::as_str)
    {
        if let Some(position) = message.find("failed: ") {
            candidate = serde_json::from_str(&message[position + "failed: ".len()..]).ok();
        } else if message.trim_start().starts_with('{') {
            candidate = serde_json::from_str(message).ok();
        }
    }
    let Some(document) = candidate.as_ref() else {
        return text.to_owned();
    };
    if let Some(message) = document.pointer("/error/message").and_then(Value::as_str) {
        return message.to_owned();
    }
    if let Some(message) = document.get("message").and_then(Value::as_str) {
        return document
            .get("code")
            .and_then(Value::as_str)
            .map_or_else(|| message.to_owned(), |code| format!("{code}: {message}"));
    }
    text.to_owned()
}
