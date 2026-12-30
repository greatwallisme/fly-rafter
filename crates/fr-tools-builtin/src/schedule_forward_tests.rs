// Rust guideline compliant 2026-12-29
//! The schedule tool forwarding pins (dsh 0.4 `tool-schedule`).

use std::collections::BTreeMap;
use std::sync::Mutex;

use fr_wire::services::{
    agent, schedule as schedule_wire, session_persistence, session_projections, workspace,
};
use serde_json::{Value, json};

use crate::plugin_shell::HostLink;
use crate::schedule_forward::{execute_create, execute_edit, execute_list, execute_view};

/// The scripted host: method replies by `(service, method)`.
struct ScriptHost {
    replies: Mutex<BTreeMap<(String, u32), Value>>,
    calls: Mutex<Vec<(String, u32, Value)>>,
    depth: u64,
}

unsafe extern "C" fn script_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked script double the test owns.
    let script = unsafe { &*host.cast::<ScriptHost>() };
    // SAFETY: the host contract guarantees `service_len` readable bytes.
    let service = unsafe { std::slice::from_raw_parts(service, service_len) };
    let service = String::from_utf8_lossy(service).into_owned();
    let request: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: the host contract guarantees `in_len` readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(in_data, in_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    script
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((service.clone(), method, request));
    let reply = if service == session_persistence::SERVICE_NAME
        && method == session_persistence::METHOD_SESSION_READ
    {
        json!({
            "header": {
                "delegationDepth": script.depth,
                "cwd": "/work",
                "agentPreset": "standard",
            }
        })
    } else if service == session_projections::SERVICE_NAME
        && method == session_projections::METHOD_STATE_OF
    {
        json!({ "state": "standard" })
    } else if service == workspace::SERVICE_NAME && method == workspace::METHOD_BASELINE {
        json!({
            "items": [{
                "workspaceId": "w1",
                "path": "/work",
                "sessionIds": ["s1"],
            }],
            "archivedSessionIds": [],
            "pinnedSessionIds": [],
        })
    } else if service == agent::SERVICE_NAME && method == agent::METHOD_LIVE {
        json!({ "live": true })
    } else {
        script
            .replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(service, method))
            .cloned()
            .unwrap_or_else(|| json!({ "error": "unscripted" }))
    };
    let body = serde_json::to_vec(&reply).unwrap_or_default();
    if body.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: the host contract guarantees the `cap`-sized out-buffer and
    // the writable `len` slot; the checked body fits inside `cap`.
    unsafe {
        std::ptr::copy_nonoverlapping(body.as_ptr(), out, body.len());
        *out_len = body.len();
    }
    dougong_abi::STATUS_OK
}

fn script_host(replies: Vec<((&str, u32), Value)>, depth: u64) -> &'static ScriptHost {
    Box::leak(Box::new(ScriptHost {
        replies: Mutex::new(
            replies
                .into_iter()
                .map(|((service, method), reply)| ((service.to_owned(), method), reply))
                .collect(),
        ),
        calls: Mutex::new(Vec::new()),
        depth,
    }))
}

fn link_for(host: &'static ScriptHost) -> HostLink {
    let mut exports = fr_wire::vtable::inert_host_exports();
    exports.host_handle = std::ptr::from_ref(host)
        .cast_mut()
        .cast::<std::ffi::c_void>();
    exports.require = script_require;
    HostLink::new(exports)
}

fn schedule_calls(host: &'static ScriptHost) -> Vec<(u32, Value)> {
    host.calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|(service, _, _)| service == schedule_wire::SERVICE_NAME)
        .map(|(_, method, payload)| (*method, payload.clone()))
        .collect()
}

fn entry() -> Value {
    json!({
        "id": "schedule-1",
        "kind": "rrule",
        "title": "Report",
        "prompt": "write it",
        "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY",
        "scheduledAt": "2026-09-16T09:00:00.000Z",
        "scheduledAtLocal": "2026-09-16T09:00:00+00:00",
        "target": { "kind": "new_once", "sessionId": "session-new", "create": { "workspaceId": "w1" } },
        "involvedSessionIds": ["s1", "session-new"],
        "status": "active",
        "createdAt": "2026-09-16T00:00:00.000Z",
        "updatedAt": "2026-09-16T00:00:00.000Z",
    })
}

#[test]
fn schedule_tool_answers_internal_error_when_the_face_is_absent() {
    let args = json!({
        "title": "T", "prompt": "p",
        "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY",
        "target": "this_session",
    });
    let absent = execute_create(None, &args, Some("s1"));
    assert_eq!(absent["code"], json!("internal_error"));
    assert_eq!(absent["message"], json!("The schedule operation failed."));
    let host = script_host(Vec::new(), 0);
    let inert = HostLink::new(fr_wire::vtable::inert_host_exports());
    let _ = link_for(host);
    let failed = execute_create(Some(&inert), &args, Some("s1"));
    assert_eq!(failed["code"], json!("internal_error"));
}

#[test]
fn subagent_callers_are_refused_before_any_schedule_call() {
    let host = script_host(Vec::new(), 1);
    let link = link_for(host);
    let value = execute_list(Some(&link), &json!({}), Some("child"));
    assert_eq!(value["code"], json!("subagent_session"));
    assert_eq!(
        value["message"],
        json!("A delegated subagent cannot use scheduled tasks.")
    );
    assert_eq!(schedule_calls(host), Vec::new());
}

#[test]
fn create_resolves_the_target_and_projects_the_model_task() {
    let host = script_host(
        vec![(
            (schedule_wire::SERVICE_NAME, schedule_wire::METHOD_CREATE),
            entry(),
        )],
        0,
    );
    let link = link_for(host);
    let value = execute_create(
        Some(&link),
        &json!({
            "title": "Report",
            "prompt": "write it",
            "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY",
            "target": "new_once",
        }),
        Some("s1"),
    );
    assert_eq!(value["id"], json!("schedule-1"));
    assert_eq!(
        value["scheduledAtLocal"],
        json!("2026-09-16T09:00:00+00:00")
    );
    assert!(value.get("involvedSessionIds").is_none());
    assert!(value.get("createdAt").is_none());
    let calls = schedule_calls(host);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, schedule_wire::METHOD_CREATE);
    assert_eq!(
        calls[0].1["request"]["target"],
        json!({
            "kind": "new_once",
            "create": { "workspaceId": "w1", "agentPreset": "standard" },
        })
    );
    assert_eq!(calls[0].1["actorSessionId"], json!("s1"));
}

#[test]
fn edit_argument_checks_run_before_the_service_call() {
    let host = script_host(Vec::new(), 0);
    let link = link_for(host);
    let delete = execute_edit(
        Some(&link),
        &json!({ "id": "schedule-1", "action": "delete", "title": "x" }),
        Some("s1"),
    );
    assert_eq!(delete["code"], json!("invalid_selector"));
    assert_eq!(
        delete["message"],
        json!("delete accepts only id, action, and expectedUpdatedAt.")
    );
    let empty = execute_edit(
        Some(&link),
        &json!({ "id": "schedule-1", "action": "update" }),
        Some("s1"),
    );
    assert_eq!(empty["code"], json!("invalid_selector"));
    assert_eq!(
        empty["message"],
        json!("update requires at least one of title, prompt, rrule, target, or active.")
    );
    assert_eq!(schedule_calls(host), Vec::new());
}

#[test]
fn edit_delete_forwards_and_view_passes_the_not_found_value() {
    let host = script_host(
        vec![
            (
                (schedule_wire::SERVICE_NAME, schedule_wire::METHOD_EDIT),
                json!({ "id": "schedule-1", "deleted": true }),
            ),
            (
                (schedule_wire::SERVICE_NAME, schedule_wire::METHOD_VIEW),
                json!({ "id": "missing", "code": "schedule_not_found" }),
            ),
        ],
        0,
    );
    let link = link_for(host);
    let deleted = execute_edit(
        Some(&link),
        &json!({ "id": "schedule-1", "action": "delete" }),
        Some("s1"),
    );
    assert_eq!(deleted, json!({ "id": "schedule-1", "deleted": true }));
    let missing = execute_view(Some(&link), &json!({ "id": "missing" }), Some("s1"));
    assert_eq!(missing["code"], json!("schedule_not_found"));
}

#[test]
fn list_projects_each_item_and_keeps_the_page_fields() {
    let host = script_host(
        vec![(
            (schedule_wire::SERVICE_NAME, schedule_wire::METHOD_LIST),
            json!({
                "items": [entry()],
                "shown": 1,
                "total": 1,
                "limit": 100,
                "offset": 0,
            }),
        )],
        0,
    );
    let link = link_for(host);
    let page = execute_list(Some(&link), &json!({ "active": true }), Some("s1"));
    assert_eq!(page["total"], json!(1));
    assert_eq!(page["items"][0]["id"], json!("schedule-1"));
    assert!(page["items"][0].get("involvedSessionIds").is_none());
    assert_eq!(
        schedule_calls(host)[0].1,
        json!({ "request": { "active": true } })
    );
}

#[test]
fn undeclared_service_error_codes_become_internal_error() {
    let host = script_host(
        vec![(
            (schedule_wire::SERVICE_NAME, schedule_wire::METHOD_CREATE),
            json!({ "code": "schedule_not_found", "message": "unexpected" }),
        )],
        0,
    );
    let link = link_for(host);
    let value = execute_create(
        Some(&link),
        &json!({
            "title": "T", "prompt": "p",
            "rrule": "DTSTART:20260916T090000Z\nRRULE:FREQ=DAILY",
            "target": "this_session",
        }),
        Some("s1"),
    );
    assert_eq!(value["code"], json!("internal_error"));
}

#[test]
fn schedule_create_parameters_name_the_configured_spacing() {
    let default = crate::schema::schedule_create_parameters();
    let default_target = default["properties"]["target"]["description"]
        .as_str()
        .expect("target description");
    assert!(
        !default_target.contains("at most once every"),
        "the 60 s default adds no spacing clause: {default_target}"
    );
    for (seconds, spacing) in [
        (900, ", at most once every 15 minutes"),
        (90, ", at most once every 90 seconds"),
    ] {
        let params = crate::schema::schedule_create_parameters_with(seconds);
        let target = params["properties"]["target"]["description"]
            .as_str()
            .expect("target description");
        assert!(target.contains(spacing), "{target}");
    }
    let registration = crate::plugin_shell::schedule_create_registration_with(900);
    let target = registration["parameters"]["properties"]["target"]["description"]
        .as_str()
        .expect("target description");
    assert!(
        target.contains(", at most once every 15 minutes"),
        "{target}"
    );
}

#[test]
fn schedule_limits_selector_matches_the_wire_contract() {
    assert_eq!(
        crate::service::METHOD_SCHEDULE_LIMITS,
        fr_wire::services::builtin::METHOD_SCHEDULE_LIMITS
    );
}

#[test]
fn refresh_schedule_create_replaces_the_registration_with_the_spacing() {
    let host = script_host(
        vec![
            (
                (
                    fr_wire::services::tools::SERVICE_NAME,
                    fr_wire::services::tools::METHOD_UNREGISTER,
                ),
                json!({ "removed": true }),
            ),
            (
                (
                    fr_wire::services::tools::SERVICE_NAME,
                    fr_wire::services::tools::METHOD_REGISTER,
                ),
                json!({ "id": "schedule_create" }),
            ),
        ],
        0,
    );
    let link = link_for(host);
    assert!(crate::plugin_shell::refresh_schedule_create(&link, 900).is_some());
    let calls = host
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0].1,
        fr_wire::services::tools::METHOD_UNREGISTER,
        "the old registration is removed first"
    );
    assert_eq!(calls[0].2, json!({ "id": "schedule_create" }));
    assert_eq!(
        calls[1].1,
        fr_wire::services::tools::METHOD_REGISTER,
        "the refreshed registration is installed second"
    );
    let target = calls[1].2["parameters"]["properties"]["target"]["description"]
        .as_str()
        .unwrap_or_default();
    assert!(
        target.contains(", at most once every 15 minutes"),
        "{target}"
    );
    drop(calls);
}
