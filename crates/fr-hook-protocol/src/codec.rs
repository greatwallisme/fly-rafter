// Rust guideline compliant 2026-12-18
//! Hook process outcome decoding for both dialects (dsh
//! `hook-protocol/src/codec.ts`).

use serde_json::{Map, Value};

use crate::types::{HookDecision, HookOutput};

/// The exit code a hook uses to signal a blocking error.
const BLOCKING_EXIT_CODE: i32 = 2;

/// Reads a string field from an object.
fn string_field<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

/// Reads a boolean field from an object.
fn bool_field(object: &Map<String, Value>, key: &str) -> Option<bool> {
    object.get(key).and_then(Value::as_bool)
}

/// Reads an object field, ignoring non-object values.
fn object_field<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    object.get(key).and_then(Value::as_object)
}

/// The legacy top-level `decision` is only `approve`/`block`.
fn top_level_decision(value: Option<&str>) -> Option<HookDecision> {
    match value {
        Some("approve") => Some(HookDecision::Approve),
        Some("block") => Some(HookDecision::Block),
        _ => None,
    }
}

/// `hookSpecificOutput.permissionDecision` is `allow`/`deny`/`ask` only.
fn permission_decision(value: Option<&str>) -> Option<HookDecision> {
    match value {
        Some("allow") => Some(HookDecision::Allow),
        Some("deny") => Some(HookDecision::Deny),
        Some("ask") => Some(HookDecision::Ask),
        _ => None,
    }
}

/// Decode one process outcome into the dialect-neutral hook output.
///
/// # Errors
///
/// This function is total and returns no `Result`; malformed JSON stays
/// plain stdout. The helper exists for symmetry with the bridge contract.
#[must_use]
pub fn parse_hook_output(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    expected_event_name: Option<&str>,
) -> HookOutput {
    let trimmed_err = stderr.trim().to_owned();
    let trimmed_out = stdout.trim().to_owned();
    let mut output = HookOutput {
        exit_code,
        stderr: trimmed_err,
        stdout: trimmed_out,
        continue_run: None,
        stop_reason: None,
        decision: None,
        reason: None,
        hook_event_name: None,
        additional_context: None,
        system_message: None,
        updated_input: None,
    };
    if exit_code == Some(BLOCKING_EXIT_CODE) {
        output.decision = Some(HookDecision::Block);
        if !output.stderr.is_empty() {
            output.reason = Some(output.stderr.clone());
        }
    }
    if exit_code == Some(0)
        && output.stdout.starts_with('{')
        && let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(&output.stdout)
    {
        apply_structured(&mut output, &parsed, expected_event_name);
    }
    output
}

/// Fold a parsed structured stdout object into the output.
fn apply_structured(
    output: &mut HookOutput,
    parsed: &Map<String, Value>,
    expected_event_name: Option<&str>,
) {
    if let Some(value) = bool_field(parsed, "continue") {
        output.continue_run = Some(value);
    }
    if let Some(value) = string_field(parsed, "stopReason") {
        output.stop_reason = Some(value.to_owned());
    }
    if let Some(value) = string_field(parsed, "systemMessage") {
        output.system_message = Some(value.to_owned());
    }
    if let Some(value) = top_level_decision(string_field(parsed, "decision")) {
        output.decision = Some(value);
    }
    if let Some(value) = string_field(parsed, "reason") {
        output.reason = Some(value.to_owned());
    }
    let Some(specific) = object_field(parsed, "hookSpecificOutput") else {
        return;
    };
    let event_name = string_field(specific, "hookEventName");
    if let Some(name) = event_name {
        output.hook_event_name = Some(name.to_owned());
    }
    if let Some(expected) = expected_event_name
        && event_name != Some(expected)
    {
        return;
    }
    if let Some(value) = permission_decision(string_field(specific, "permissionDecision")) {
        output.decision = Some(value);
    }
    if let Some(value) = string_field(specific, "permissionDecisionReason") {
        output.reason = Some(value.to_owned());
    }
    if let Some(value) = string_field(specific, "additionalContext") {
        output.additional_context = Some(value.to_owned());
    }
    if let Some(value) = object_field(specific, "updatedInput") {
        output.updated_input = Some(value.clone());
    }
}
