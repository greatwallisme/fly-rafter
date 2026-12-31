// Rust guideline compliant 2026-12-31
//! The terminal tool schema family (dsh `experimental/tool-terminal`).

use serde_json::{Value, json};
// The terminal family (dsh `experimental/tool-terminal/index.ts`): the
// parameter tables freeze the catalog rows outright; the output
// contracts ride the dsh source shapes (the schemastery row form with
// property-level `required`, `oneOf` unions, `const` discriminators).

/// The shared terminal session status union (the dsh
/// `SESSION_STATUS_SCHEMA`): running, or exited with code and signal.
#[must_use]
pub fn terminal_session_status_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "running" },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "exited" },
                    "exitCode": {
                        "required": true,
                        "oneOf": [{ "type": "integer" }, { "type": "null" }],
                    },
                    "signal": {
                        "required": true,
                        "oneOf": [{ "type": "string" }, { "type": "null" }],
                    },
                },
            },
        ],
    })
}

/// The shared session-snapshot property rows (the dsh
/// `SESSION_SNAPSHOT_PROPERTIES`); the caller folds them into the
/// snapshot object or the array items.
#[must_use]
pub fn terminal_snapshot_properties() -> serde_json::Map<String, Value> {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "sessionId".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert("name".to_owned(), json!({ "type": "string" }));
    properties.insert(
        "type".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert("pid".to_owned(), json!({ "type": "integer" }));
    properties.insert(
        "status".to_owned(),
        json!({ "oneOf": terminal_session_status_schema()["oneOf"], "required": true }),
    );
    properties.insert(
        "control".to_owned(),
        json!({ "type": "string", "enum": ["agent", "user"] }),
    );
    properties
}

/// The `terminal_open` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn terminal_open_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_OPEN_PARAMETERS_JSON)
        .expect("the frozen terminal_open table parses")
}

/// The `terminal_open` output contract (the snapshot plus the required
/// motd, the dsh spread shape).
#[must_use]
pub fn terminal_open_output_schema() -> Value {
    let mut properties = terminal_snapshot_properties();
    properties.insert(
        "motd".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": properties,
    })
}

/// The `terminal_send` tool description (the composed source
/// conditional: the background sentence rides while the composition
/// bakes the knob on, which the catalog documents).
#[must_use]
pub fn terminal_send_description(background: bool) -> String {
    let base = "Send text to a persistent terminal. By default Enter is submitted and the call waits for a prompt, stdin wait, output silence, timeout, or session exit.";
    if background {
        format!("{base} Background mode returns a job id for job_output/job_kill.")
    } else {
        base.to_owned()
    }
}

/// The `terminal_send` parameter table (the catalog-frozen base; the
/// background key rides while the composition bakes the knob on).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts (the generation gate
/// keeps the constant in sync).
#[must_use]
pub fn terminal_send_parameters(background: bool) -> Value {
    let mut table =
        serde_json::from_str::<Value>(crate::catalog_gen::TERMINAL_SEND_PARAMETERS_JSON)
            .expect("the frozen terminal_send table parses");
    if !background {
        table["properties"]
            .as_object_mut()
            .expect("the frozen table carries properties")
            .remove("run_in_background");
    }
    table
}

/// The `terminal_send` output contract (the dsh oneOf: the background
/// acknowledgement or the foreground result).
#[must_use]
pub fn terminal_send_output_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "background" },
                    "jobId": { "type": "string", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "foreground" },
                    "viewport": { "type": "string", "required": true },
                    "waitReason": {
                        "type": "string",
                        "required": true,
                        "enum": ["stdin_read", "inferred_idle", "timeout", "session_exit"],
                    },
                    "sessionStatus": {
                        "oneOf": terminal_session_status_schema()["oneOf"],
                        "required": true,
                    },
                    "truncated": { "type": "boolean", "required": true },
                },
            },
        ],
    })
}

/// The `terminal_read` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_read_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_READ_PARAMETERS_JSON)
        .expect("the frozen terminal_read table parses")
}

/// The `terminal_read` output contract (the bounded scrollback page).
#[must_use]
pub fn terminal_read_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "text": { "type": "string", "required": true },
            "totalLines": { "type": "integer", "required": true },
            "lineBegin": { "type": "integer", "required": true },
            "lineEnd": { "type": "integer", "required": true },
            "truncated": { "type": "boolean", "required": true },
        },
    })
}

/// The `terminal_signal` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_signal_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_SIGNAL_PARAMETERS_JSON)
        .expect("the frozen terminal_signal table parses")
}

/// The `terminal_signal` output contract (the delivered fact).
#[must_use]
pub fn terminal_signal_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "delivered": { "type": "boolean", "required": true, "const": true },
            "targetPgid": { "type": "integer", "required": true },
        },
    })
}

/// The `terminal_close` parameter table (the catalog-frozen base).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_close_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_CLOSE_PARAMETERS_JSON)
        .expect("the frozen terminal_close table parses")
}

/// The `terminal_close` output contract (the closed outcome word).
#[must_use]
pub fn terminal_close_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "sessionId": { "type": "string", "required": true },
            "outcome": {
                "type": "string",
                "required": true,
                "enum": ["closed", "already-closing"],
            },
        },
    })
}

/// The `terminal_list` parameter table (the catalog-frozen base; no
/// rows).
///
/// # Panics
///
/// Panics when the frozen catalog JSON drifts.
#[must_use]
pub fn terminal_list_parameters() -> Value {
    serde_json::from_str(crate::catalog_gen::TERMINAL_LIST_PARAMETERS_JSON)
        .expect("the frozen terminal_list table parses")
}

/// The `terminal_list` output contract (the snapshot array).
#[must_use]
pub fn terminal_list_output_schema() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "properties": terminal_snapshot_properties(),
        },
    })
}
