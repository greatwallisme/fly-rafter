// Rust guideline compliant 2026-12-29
//! The dsh 0.4 `tool-schedule` parameter and output schemas.

use serde_json::{Value, json};

// The schedule family (dsh 0.4 `tool-schedule/index.ts`): the four
// parameter tables follow the 0.4 tool definitions; the output
// contracts ride the dsh source shapes (property-level `required`).

/// Errors every schedule tool can return (dsh `CALLER_ERRORS`).
const SCHEDULE_CALLER_ERRORS: [&str; 2] = ["subagent_session", "internal_error"];

/// Errors of a new title, prompt, or recurrence (dsh `CREATE_ERRORS`).
const SCHEDULE_CREATE_ERRORS: [&str; 7] = [
    "invalid_prompt",
    "invalid_rule",
    "invalid_time_zone",
    "not_future",
    "frequency_too_high",
    "subagent_session",
    "internal_error",
];

/// Errors of an invalid page request (dsh `LIST_ERRORS`).
const SCHEDULE_LIST_ERRORS: [&str; 3] = ["invalid_rule", "subagent_session", "internal_error"];

/// Errors of a changed field or an invalid field combination (dsh
/// `EDIT_ERRORS`).
const SCHEDULE_EDIT_ERRORS: [&str; 8] = [
    "invalid_selector",
    "invalid_prompt",
    "invalid_rule",
    "invalid_time_zone",
    "not_future",
    "frequency_too_high",
    "subagent_session",
    "internal_error",
];

/// The `schedule_create` parameter table (dsh `defineTool` parameters)
/// for the default `new`-target spacing (60 s).
#[must_use]
pub fn schedule_create_parameters() -> Value {
    schedule_create_parameters_with(60)
}

/// The `schedule_create` parameter table for a configured `new`-target
/// spacing (dsh `targetHelp(ctx.schedule.deliveryLimits().newSessionIntervalSeconds)`).
#[must_use]
pub fn schedule_create_parameters_with(new_session_interval_seconds: i64) -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "description": crate::schedule_texts::TITLE_HELP,
            },
            "prompt": {
                "type": "string",
                "description": "Instruction delivered at each occurrence.",
            },
            "rrule": {
                "type": "string",
                "description": crate::schedule_texts::RRULE_HELP,
            },
            "target": {
                "type": "string",
                "description": crate::schedule_texts::target_help(new_session_interval_seconds),
                "enum": ["this_session", "new_once", "new"],
            },
        },
        "required": ["title", "prompt", "rrule", "target"],
    })
}

/// The `schedule_list` parameter table (dsh `defineTool` parameters).
#[must_use]
pub fn schedule_list_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "active": {
                "type": "boolean",
                "description": "true for active tasks only; false for paused and ended tasks only; omitted for all tasks.",
            },
            "limit": {
                "type": "integer",
                "description": "Page size from 1 to 500; defaults to 100.",
            },
            "offset": {
                "type": "integer",
                "description": "Number of tasks to skip; defaults to 0.",
            },
        },
    })
}

/// The `schedule_view` parameter table (dsh `defineTool` parameters).
#[must_use]
pub fn schedule_view_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {
                "type": "string",
                "description": "Task id.",
            },
        },
        "required": ["id"],
    })
}

/// The `schedule_edit` parameter table (dsh `defineTool` parameters).
#[must_use]
pub fn schedule_edit_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {
                "type": "string",
                "description": "Task id.",
            },
            "action": {
                "type": "string",
                "description": "update applies the provided fields, at least one; delete removes the task.",
                "enum": ["update", "delete"],
            },
            "title": {
                "type": "string",
                "description": crate::schedule_texts::TITLE_HELP,
            },
            "prompt": {
                "type": "string",
                "description": "New instruction delivered at each occurrence.",
            },
            "rrule": {
                "type": "string",
                "description": "New recurrence in the schedule_create rrule format.",
            },
            "target": {
                "type": "string",
                "description": crate::schedule_texts::EDIT_TARGET_HELP,
                "enum": ["this_session", "new_once", "new"],
            },
            "active": {
                "type": "boolean",
                "description": "false pauses the task; true resumes only if its timing has a future occurrence. Otherwise provide a new rrule.",
            },
            "expectedUpdatedAt": {
                "type": "string",
                "description": "updatedAt from the latest result that returned this task; if the task changed after that result, the result is schedule_conflict and nothing changes.",
            },
        },
        "required": ["id", "action"],
    })
}

/// The `TARGET_SCHEMA` output union (dsh source).
fn schedule_target_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "session" },
                    "sessionId": { "type": "string", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "new_once" },
                    "sessionId": { "type": "string", "required": true },
                    "create": {
                        "type": "object",
                        "required": true,
                        "additionalProperties": false,
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "cwd": { "type": "string" },
                            "agentPreset": { "type": "string" },
                        },
                    },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "new" },
                    "create": {
                        "type": "object",
                        "required": true,
                        "additionalProperties": false,
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "cwd": { "type": "string" },
                            "agentPreset": { "type": "string" },
                        },
                    },
                },
            },
        ]
    })
}

/// The `DELIVERY_SCHEMA` output object (dsh source).
fn schedule_delivery_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "scheduledAt": { "type": "string", "required": true },
            "deliveredAt": { "type": "string", "required": true },
            "targetSessionId": { "type": "string", "required": true },
        },
    })
}

/// The shared task property rows (dsh `TASK_PROPERTIES`).
fn schedule_task_properties() -> serde_json::Map<String, Value> {
    let mut target = schedule_target_schema();
    if let Some(object) = target.as_object_mut() {
        object.insert("required".to_owned(), json!(true));
    }
    let delivery = schedule_delivery_schema();
    let mut properties = serde_json::Map::new();
    properties.insert(
        "id".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert(
        "title".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert(
        "prompt".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert(
        "scheduledAt".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert(
        "scheduledAtLocal".to_owned(),
        json!({ "type": "string", "required": true }),
    );
    properties.insert("target".to_owned(), target);
    properties.insert(
        "status".to_owned(),
        json!({ "type": "string", "required": true, "enum": ["active", "paused", "ended"] }),
    );
    properties.insert("updatedAt".to_owned(), json!({ "type": "string" }));
    properties.insert("lastDelivery".to_owned(), delivery);
    properties
}

/// One `TASK_SCHEMA` variant with the rule rows appended.
fn schedule_task_variant(rule_rows: Value) -> Value {
    let mut properties = schedule_task_properties();
    if let Value::Object(rule) = rule_rows {
        for (key, value) in rule {
            properties.insert(key, value);
        }
    }
    let mut object = serde_json::Map::new();
    object.insert("type".to_owned(), json!("object"));
    object.insert("additionalProperties".to_owned(), json!(false));
    object.insert("properties".to_owned(), Value::Object(properties));
    Value::Object(object)
}

/// The `TASK_SCHEMA` output union (dsh source).
fn schedule_task_schema() -> Value {
    json!({
        "oneOf": [
            schedule_task_variant(json!({
                "kind": { "type": "string", "required": true, "const": "rrule" },
                "rrule": { "type": "string", "required": true },
            })),
            schedule_task_variant(json!({
                "kind": { "type": "string", "required": true, "const": "cron" },
                "expression": { "type": "string", "required": true },
                "timeZone": { "type": "string", "required": true },
            })),
            schedule_task_variant(json!({
                "kind": { "type": "string", "required": true, "const": "every" },
                "everySeconds": { "type": "integer", "required": true },
            })),
            schedule_task_variant(json!({
                "kind": { "type": "string", "required": true, "const": "after" },
                "afterSeconds": { "type": "integer", "required": true },
            })),
            schedule_task_variant(json!({
                "kind": { "type": "string", "required": true, "const": "at" },
            })),
            schedule_task_variant(json!({
                "kind": { "type": "string", "required": true, "const": "daily" },
                "time": { "type": "string", "required": true },
                "timeZone": { "type": "string", "required": true },
            })),
            schedule_task_variant(json!({
                "kind": { "type": "string", "required": true, "const": "weekly" },
                "time": { "type": "string", "required": true },
                "timeZone": { "type": "string", "required": true },
                "weekdays": {
                    "type": "array",
                    "required": true,
                    "items": { "type": "integer" },
                },
            })),
        ]
    })
}

/// One exact two-field error schema with a code enum (dsh `errorSchema`).
fn schedule_error_schema(codes: &[&str]) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "code": { "type": "string", "required": true, "enum": codes },
            "message": { "type": "string", "required": true },
        },
    })
}

/// The `schedule_create` output contract (dsh `CREATE_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_create_output_schema() -> Value {
    json!({
        "oneOf": [
            schedule_task_schema(),
            schedule_error_schema(&SCHEDULE_CREATE_ERRORS),
        ]
    })
}

/// The `schedule_list` output contract (dsh `LIST_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_list_output_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "items": {
                        "type": "array",
                        "required": true,
                        "items": schedule_task_schema(),
                    },
                    "shown": { "type": "integer", "required": true },
                    "total": { "type": "integer", "required": true },
                    "limit": { "type": "integer", "required": true },
                    "offset": { "type": "integer", "required": true },
                },
            },
            schedule_error_schema(&SCHEDULE_LIST_ERRORS),
        ]
    })
}

/// The `schedule_view` output contract (dsh `VIEW_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_view_output_schema() -> Value {
    json!({
        "oneOf": [
            schedule_task_schema(),
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "string", "required": true },
                    "code": { "type": "string", "required": true, "const": "schedule_not_found" },
                },
            },
            schedule_error_schema(&SCHEDULE_CALLER_ERRORS),
        ]
    })
}

/// The `schedule_edit` output contract (dsh `EDIT_OUTPUT_SCHEMA`).
#[must_use]
pub fn schedule_edit_output_schema() -> Value {
    json!({
        "oneOf": [
            schedule_task_schema(),
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "string", "required": true },
                    "deleted": { "type": "boolean", "required": true, "const": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "string", "required": true },
                    "code": { "type": "string", "required": true, "const": "schedule_not_found" },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "string", "required": true },
                    "code": { "type": "string", "required": true, "const": "schedule_conflict" },
                },
            },
            schedule_error_schema(&SCHEDULE_EDIT_ERRORS),
        ]
    })
}
