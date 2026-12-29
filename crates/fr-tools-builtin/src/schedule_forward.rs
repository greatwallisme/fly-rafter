// Rust guideline compliant 2026-12-29
//! The four schedule tool bodies' wire forwarding (dsh 0.4
//! `tool-schedule/index.ts`): `schedule_create`, `schedule_list`,
//! `schedule_view`, and `schedule_edit` over the Host-wide
//! `schedule` service.
//!
//! Execution reads the acting Session, refuses delegated subagents,
//! resolves the model target choice to a destination request, and keeps
//! only declared Schedule input codes; every other failure becomes
//! `internal_error`.

use fr_wire::services::{
    schedule as schedule_wire, session_persistence, session_projections, workspace,
};
use serde_json::{Map, Value, json};

/// Errors every schedule tool can return (dsh `CALLER_ERRORS`).
const CALLER_ERRORS: [&str; 2] = ["subagent_session", "internal_error"];

/// Errors of a new title, prompt, or recurrence (dsh `CREATE_ERRORS`).
const CREATE_ERRORS: [&str; 7] = [
    "invalid_prompt",
    "invalid_rule",
    "invalid_time_zone",
    "not_future",
    "frequency_too_high",
    "subagent_session",
    "internal_error",
];

/// Errors of an invalid page request (dsh `LIST_ERRORS`).
const LIST_ERRORS: [&str; 3] = ["invalid_rule", "subagent_session", "internal_error"];

/// Errors of a changed field or an invalid field combination (dsh
/// `EDIT_ERRORS`).
const EDIT_ERRORS: [&str; 8] = [
    "invalid_selector",
    "invalid_prompt",
    "invalid_rule",
    "invalid_time_zone",
    "not_future",
    "frequency_too_high",
    "subagent_session",
    "internal_error",
];

/// The update-only patch fields (dsh `PATCH_FIELDS`).
const PATCH_FIELDS: [&str; 5] = ["title", "prompt", "rrule", "target", "active"];

/// The unavailable-face error (dsh `internalError`).
#[must_use]
fn internal_error() -> Value {
    json!({
        "code": "internal_error",
        "message": "The schedule operation failed.",
    })
}

/// Calls one schedule method and decodes its JSON reply.
fn forward(
    link: &crate::plugin_shell::HostLink,
    method: u32,
    payload: &Value,
) -> Result<Value, ()> {
    let bytes = serde_json::to_vec(payload).map_err(|_error| ())?;
    let reply = link
        .require(schedule_wire::SERVICE_NAME, method, &bytes)
        .map_err(|_error| ())?;
    serde_json::from_slice(&reply).map_err(|_error| ())
}

/// Calls one service method and decodes its JSON reply.
fn call(
    link: &crate::plugin_shell::HostLink,
    service: &str,
    method: u32,
    payload: &Value,
) -> Option<Value> {
    let bytes = serde_json::to_vec(payload).ok()?;
    let reply = link.require(service, method, &bytes).ok()?;
    serde_json::from_slice(&reply).ok()
}

/// Reads the live-or-stored session header, or `None` when absent.
fn session_header(link: &crate::plugin_shell::HostLink, session: &str) -> Option<Value> {
    if let Some(reply) = call(
        link,
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_READ,
        &json!({ "id": session, "includeEvents": false, "includeSurface": false }),
    ) {
        let header = reply.get("header").cloned().unwrap_or(Value::Null);
        if header.is_object() {
            return Some(header);
        }
    }
    let reply = call(
        link,
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_COLD_READ,
        &json!({ "id": session, "includeEvents": false }),
    )?;
    let header = reply
        .get("log")
        .and_then(|log| log.get("header"))
        .cloned()
        .unwrap_or(Value::Null);
    header.is_object().then_some(header)
}

/// The delegation depth of the calling Session.
fn delegation_depth(link: &crate::plugin_shell::HostLink, session: &str) -> u64 {
    session_header(link, session)
        .and_then(|header| header.get("delegationDepth").and_then(Value::as_u64))
        .unwrap_or(0)
}

/// The delegated-caller refusal (dsh `runForCaller` depth guard).
fn subagent_caller_refusal(link: &crate::plugin_shell::HostLink, session: &str) -> Option<Value> {
    (delegation_depth(link, session) > 0).then(|| {
        json!({
            "code": "subagent_session",
            "message": "A delegated subagent cannot use scheduled tasks.",
        })
    })
}

/// Runs one Schedule operation for the root Agent that dispatched the
/// call (dsh `runForCaller`): delegation guard first, then the
/// operation, keeping only declared input codes.
fn run_for_caller(
    link: Option<&crate::plugin_shell::HostLink>,
    session: Option<&str>,
    codes: &[&str],
    operation: impl FnOnce(&crate::plugin_shell::HostLink, &str) -> Value,
) -> Value {
    let Some(session) = session else {
        return internal_error();
    };
    let Some(link) = link else {
        return internal_error();
    };
    if let Some(refusal) = subagent_caller_refusal(link, session) {
        return refusal;
    }
    let value = operation(link, session);
    match (
        value.get("code").and_then(Value::as_str),
        value.get("message").and_then(Value::as_str),
    ) {
        (Some(code), Some(_)) => {
            if code == "internal_error" {
                internal_error()
            } else if codes.contains(&code) {
                value
            } else {
                internal_error()
            }
        }
        _ => value,
    }
}

/// Reads one session's composed agent preset (the projection state,
/// falling back to the header's `agentPreset`).
fn read_agent_preset(link: &crate::plugin_shell::HostLink, session: &str) -> Option<String> {
    if let Some(reply) = call(
        link,
        session_projections::SERVICE_NAME,
        session_projections::METHOD_STATE_OF,
        &json!({ "id": session, "key": "agentPreset" }),
    ) && let Some(state) = reply
        .get("state")
        .and_then(Value::as_str)
        .filter(|state| !state.is_empty())
    {
        return Some(state.to_owned());
    }
    session_header(link, session)
        .and_then(|header| {
            header
                .get("agentPreset")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .filter(|preset| !preset.is_empty())
}

/// Resolves one model target choice to a destination request (dsh
/// `targetFor`).
fn target_for(link: &crate::plugin_shell::HostLink, session: &str, choice: &str) -> Value {
    if choice == "this_session" {
        return json!({ "kind": "session", "sessionId": session });
    }
    let workspace_id = call(
        link,
        workspace::SERVICE_NAME,
        workspace::METHOD_BASELINE,
        &json!({}),
    )
    .and_then(|baseline| {
        baseline
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|item| {
                item.get("sessionIds")
                    .and_then(Value::as_array)
                    .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(session)))
            })
            .and_then(|item| {
                item.get("workspaceId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
    });
    let cwd = if workspace_id.is_some() {
        None
    } else {
        session_header(link, session)
            .and_then(|header| header.get("cwd").and_then(Value::as_str).map(str::to_owned))
    };
    let preset = read_agent_preset(link, session);
    let mut create = Map::new();
    if let Some(workspace_id) = workspace_id {
        create.insert("workspaceId".to_owned(), json!(workspace_id));
    } else if let Some(cwd) = cwd {
        create.insert("cwd".to_owned(), json!(cwd));
    }
    if let Some(preset) = preset {
        create.insert("agentPreset".to_owned(), json!(preset));
    }
    json!({ "kind": choice, "create": Value::Object(create) })
}

/// Projects one service entry onto the model task (dsh `modelTask`):
/// keeps timing, destination, status, and edit revision while
/// withholding Host bookkeeping.
#[must_use]
pub fn model_task(task: &Value) -> Value {
    let mut object = task.as_object().cloned().unwrap_or_default();
    for key in [
        "involvedSessionIds",
        "createdAt",
        "executionActive",
        "deliveryFloorEndsAt",
    ] {
        object.remove(key);
    }
    if let Some(delivery) = object.get("lastDelivery").cloned() {
        object.insert(
            "lastDelivery".to_owned(),
            json!({
                "scheduledAt": delivery.get("scheduledAt").cloned().unwrap_or(Value::Null),
                "deliveredAt": delivery.get("deliveredAt").cloned().unwrap_or(Value::Null),
                "targetSessionId": delivery.get("targetSessionId").cloned().unwrap_or(Value::Null),
            }),
        );
    }
    Value::Object(object)
}

/// Executes one `schedule_create` (dsh execute).
#[must_use]
pub fn execute_create(
    link: Option<&crate::plugin_shell::HostLink>,
    arguments: &Value,
    session: Option<&str>,
) -> Value {
    run_for_caller(link, session, &CREATE_ERRORS, |link, session| {
        let target = target_for(
            link,
            session,
            arguments
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let request = json!({
            "title": arguments.get("title").cloned().unwrap_or(Value::Null),
            "prompt": arguments.get("prompt").cloned().unwrap_or(Value::Null),
            "timing": {
                "kind": "rrule",
                "rrule": arguments.get("rrule").cloned().unwrap_or(Value::Null),
            },
            "target": target,
        });
        let payload = json!({ "request": request, "actorSessionId": session });
        match forward(link, schedule_wire::METHOD_CREATE, &payload) {
            Ok(entry) if entry.get("kind").is_some() => model_task(&entry),
            Ok(other) => other,
            Err(()) => internal_error(),
        }
    })
}

/// Executes one `schedule_list` (dsh execute).
#[must_use]
pub fn execute_list(
    link: Option<&crate::plugin_shell::HostLink>,
    arguments: &Value,
    session: Option<&str>,
) -> Value {
    run_for_caller(link, session, &LIST_ERRORS, |link, _session| {
        let mut request = Map::new();
        for key in ["active", "limit", "offset"] {
            if let Some(value) = arguments.get(key) {
                request.insert(key.to_owned(), value.clone());
            }
        }
        let payload = json!({ "request": Value::Object(request) });
        match forward(link, schedule_wire::METHOD_LIST, &payload) {
            Ok(mut page) if page.get("items").is_some_and(Value::is_array) => {
                if let Some(items) = page.get_mut("items").and_then(Value::as_array_mut) {
                    for item in items.iter_mut() {
                        *item = model_task(item);
                    }
                }
                page
            }
            Ok(other) => other,
            Err(()) => internal_error(),
        }
    })
}

/// Executes one `schedule_view` (dsh execute).
#[must_use]
pub fn execute_view(
    link: Option<&crate::plugin_shell::HostLink>,
    arguments: &Value,
    session: Option<&str>,
) -> Value {
    run_for_caller(link, session, &CALLER_ERRORS, |link, _session| {
        let payload = json!({ "id": arguments.get("id").cloned().unwrap_or(Value::Null) });
        match forward(link, schedule_wire::METHOD_VIEW, &payload) {
            Ok(entry) if entry.get("kind").is_some() => model_task(&entry),
            Ok(other) => other,
            Err(()) => internal_error(),
        }
    })
}

/// Executes one `schedule_edit` (dsh execute).
#[must_use]
pub fn execute_edit(
    link: Option<&crate::plugin_shell::HostLink>,
    arguments: &Value,
    session: Option<&str>,
) -> Value {
    run_for_caller(link, session, &EDIT_ERRORS, |link, session| {
        let id = arguments.get("id").cloned().unwrap_or(Value::Null);
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut request = Map::new();
        request.insert("id".to_owned(), id);
        request.insert("action".to_owned(), json!(action));
        if let Some(expected) = arguments.get("expectedUpdatedAt") {
            request.insert("expectedUpdatedAt".to_owned(), expected.clone());
        }
        if action == "delete" {
            if PATCH_FIELDS
                .iter()
                .any(|field| arguments.get(*field).is_some())
            {
                return json!({
                    "code": "invalid_selector",
                    "message": "delete accepts only id, action, and expectedUpdatedAt.",
                });
            }
        } else {
            let mut patch = Map::new();
            if let Some(title) = arguments.get("title") {
                patch.insert("title".to_owned(), title.clone());
            }
            if let Some(prompt) = arguments.get("prompt") {
                patch.insert("prompt".to_owned(), prompt.clone());
            }
            if let Some(rrule) = arguments.get("rrule") {
                patch.insert(
                    "timing".to_owned(),
                    json!({ "kind": "rrule", "rrule": rrule }),
                );
            }
            if let Some(target) = arguments.get("target") {
                patch.insert(
                    "target".to_owned(),
                    target_for(link, session, target.as_str().unwrap_or("")),
                );
            }
            if let Some(active) = arguments.get("active") {
                patch.insert("active".to_owned(), active.clone());
            }
            if patch.is_empty() {
                return json!({
                    "code": "invalid_selector",
                    "message": "update requires at least one of title, prompt, rrule, target, or active.",
                });
            }
            request.insert("patch".to_owned(), Value::Object(patch));
        }
        let payload = json!({
            "request": Value::Object(request),
            "actorSessionId": session,
        });
        match forward(link, schedule_wire::METHOD_EDIT, &payload) {
            Ok(entry) if entry.get("kind").is_some() => model_task(&entry),
            Ok(other) => other,
            Err(()) => internal_error(),
        }
    })
}

/// Renders one canonical output value onto the model-facing text block
/// (dsh `renderValue`: the `JSON.stringify` of the view or error).
#[must_use]
pub fn render(_arguments: &Value, value: &Value) -> Vec<Value> {
    vec![json!({ "type": "text", "text": value.to_string() })]
}

/// The generic pending presentation (dsh `present`).
fn present(title: &str, kind: &str, raw_input: Option<Value>) -> Value {
    let mut view = json!({ "card": "generic", "title": title, "kind": kind });
    if let Some(raw_input) = raw_input {
        view["rawInput"] = raw_input;
    }
    view
}

/// The `schedule_create` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_create(arguments: &Value) -> Value {
    present(
        "Create scheduled task",
        "other",
        arguments.get("title").cloned(),
    )
}

/// The `schedule_list` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_list(_arguments: &Value) -> Value {
    present("List scheduled tasks", "read", None)
}

/// The `schedule_view` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_view(arguments: &Value) -> Value {
    present("View scheduled task", "read", arguments.get("id").cloned())
}

/// The `schedule_edit` pending card (dsh `presentCall`).
#[must_use]
pub fn present_call_edit(arguments: &Value) -> Value {
    let title = if arguments.get("action").and_then(Value::as_str) == Some("delete") {
        "Delete scheduled task"
    } else {
        "Edit scheduled task"
    };
    present(title, "other", arguments.get("id").cloned())
}

#[cfg(test)]
mod tests {
    use super::{model_task, present_call_create, present_call_edit};

    #[test]
    fn model_task_withholds_host_bookkeeping_and_keeps_local_time() {
        let entry = serde_json::json!({
            "id": "schedule-1",
            "kind": "rrule",
            "title": "T",
            "prompt": "p",
            "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY",
            "scheduledAt": "2026-09-16T09:00:00.000Z",
            "scheduledAtLocal": "2026-09-16T09:00:00+00:00",
            "target": { "kind": "session", "sessionId": "s1" },
            "involvedSessionIds": ["s1"],
            "status": "active",
            "createdAt": "2026-09-16T00:00:00.000Z",
            "updatedAt": "2026-09-16T00:00:00.000Z",
            "executionActive": true,
            "deliveryFloorEndsAt": "2026-09-16T00:01:00.000Z",
            "lastDelivery": {
                "scheduledAt": "2026-09-16T09:00:00.000Z",
                "deliveredAt": "2026-09-16T09:00:01.000Z",
                "messageId": "m1",
                "targetSessionId": "s1",
            },
        });
        let task = model_task(&entry);
        assert!(task.get("involvedSessionIds").is_none());
        assert!(task.get("createdAt").is_none());
        assert!(task.get("executionActive").is_none());
        assert!(task.get("deliveryFloorEndsAt").is_none());
        assert_eq!(task["scheduledAtLocal"], entry["scheduledAtLocal"]);
        assert_eq!(
            task["lastDelivery"],
            serde_json::json!({
                "scheduledAt": "2026-09-16T09:00:00.000Z",
                "deliveredAt": "2026-09-16T09:00:01.000Z",
                "targetSessionId": "s1",
            })
        );
    }

    #[test]
    fn pending_cards_match_the_dsh_titles_and_raw_inputs() {
        assert_eq!(
            present_call_create(&serde_json::json!({ "title": "Report" })),
            serde_json::json!({
                "card": "generic",
                "title": "Create scheduled task",
                "kind": "other",
                "rawInput": "Report",
            })
        );
        assert_eq!(
            present_call_edit(&serde_json::json!({ "id": "s1", "action": "delete" })),
            serde_json::json!({
                "card": "generic",
                "title": "Delete scheduled task",
                "kind": "other",
                "rawInput": "s1",
            })
        );
    }
}
