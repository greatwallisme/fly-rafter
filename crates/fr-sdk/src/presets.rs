//! The SDK agent-preset composition face (the dsh `sdk-preset` profile):
//! resolves the registry default or recorded identity and mounts it for the
//! session.
//!
//! The agentPresets service reports failures as structured
//! `{error:{code,message}}` documents (possibly wrapped by the host
//! transport); [`preset_error_message`] extracts the dsh message
//! (`Unknown agent preset: <id>`).

use serde_json::{Value, json};

use crate::link::Link;
use fr_wire::services::{agent_presets, session_persistence};

/// Extracts the inner refusal message from one agentPresets failure text.
///
/// The service failure travels as `{error:{code,message}}`, wrapped by the
/// host transport (`require ... failed with host status N: ...` or the
/// `service_error` envelope with a `dylib call(method=N) failed: ...`
/// message); the loop peels those layers until the dsh message surfaces.
#[must_use]
pub fn preset_error_message(error: &str) -> String {
    let mut text = error.to_owned();
    for _ in 0..6 {
        if let Some(position) = text.find("host status")
            && let Some(colon) = text[position..].find(": ")
        {
            text = text[position + colon + 2..].to_owned();
            continue;
        }
        let trimmed = text.trim();
        if let Ok(document) = serde_json::from_str::<Value>(trimmed) {
            if let Some(message) = document.pointer("/error/message").and_then(Value::as_str) {
                return message.to_owned();
            }
            if let Some(inner) = document.get("error").and_then(Value::as_str) {
                inner.clone_into(&mut text);
                continue;
            }
            if let Some(message) = document.get("message").and_then(Value::as_str) {
                if let Some((_, rest)) = message.split_once("failed: ") {
                    rest.clone_into(&mut text);
                    continue;
                }
                if message.trim_start().starts_with('{') {
                    message.clone_into(&mut text);
                    continue;
                }
            }
            break;
        }
        if let Some((_, rest)) = trimmed.split_once("failed: ")
            && rest.trim_start().starts_with('{')
        {
            text = rest.to_owned();
            continue;
        }
        if let Some(at) = trimmed.find("{\"error\"") {
            text = trimmed[at..].to_owned();
            continue;
        }
        break;
    }
    let unwrapped = fr_wire::outbound::error_message(error);
    nested_message(&unwrapped).unwrap_or(unwrapped)
}

/// Pulls `/error/message` out of one JSON document embedded in `text`.
fn nested_message(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let journal = trimmed
        .find("{\"error\"")
        .map_or(trimmed, |at| &trimmed[at..]);
    let parsed = serde_json::from_str::<Value>(journal).ok()?;
    parsed
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Resolves one preset identity (the requested id, else the registry
/// default) and answers the committed id.
///
/// # Errors
///
/// Returns the registry's message (`Unknown agent preset: <id>`) or a reply
/// decode refusal.
pub fn resolve(link: &dyn Link, id: Option<&str>) -> Result<String, String> {
    let payload = id.map_or_else(|| json!({}), |id| json!({ "agentPreset": id }));
    let reply = link
        .require(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_RESOLVE,
            &payload,
        )
        .map_err(|error| preset_error_message(&error))?;
    reply
        .get("agentPreset")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "agentPresets resolve reply carries no agentPreset".to_owned())
}

/// Mounts one explicit preset for the session (the dsh
/// preset mount(agentCtx, id) call).
///
/// # Errors
///
/// Returns the registry refusal message when the identity cannot mount.
pub fn mount(link: &dyn Link, session_id: &str, preset: &str) -> Result<(), String> {
    link.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_MOUNT,
        &json!({ "sessionId": session_id, "agentPreset": preset }),
    )
    .map_err(|error| preset_error_message(&error))?;
    Ok(())
}

/// Reads the preset a stored session records: its header's creation-time
/// preset advanced by the last durable `agent-preset/selected` record.
///
/// # Errors
///
/// Returns the log-read refusal or the malformed-record diagnostic.
pub fn recorded_preset(link: &dyn Link, session_id: &str) -> Result<Option<String>, String> {
    let reply = link
        .require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &json!({
                "id": session_id,
                "types": ["agent-preset/selected"],
                "includeSurface": false,
            }),
        )
        .map_err(|error| {
            format!(
                "session log read failed: {}",
                fr_wire::outbound::error_message(&error)
            )
        })?;
    let mut preset = reply
        .pointer("/header/agentPreset")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if let Some(events) = reply.get("events").and_then(Value::as_array) {
        for event in events {
            if event.get("type").and_then(Value::as_str) != Some("agent-preset/selected") {
                continue;
            }
            match event.pointer("/data/agentPreset").and_then(Value::as_str) {
                Some(value) if !value.is_empty() => preset = Some(value.to_owned()),
                _ => {
                    return Err(format!(
                        "session \"{session_id}\" records a malformed agent-preset/selected event"
                    ));
                }
            }
        }
    }
    Ok(preset)
}
