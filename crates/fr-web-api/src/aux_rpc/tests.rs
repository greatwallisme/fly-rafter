use super::*;
use crate::descriptors::AUX_NAMESPACES;
use crate::services::{DirEntryRow, FileInfo, FsTarget, SessionHeaderRow};

/// The scripted [`Services`] fake (the real-request-shape + scripted
/// fake judgment; every domain call is recorded for the forward pins).
struct Scripted {
    replies: std::collections::BTreeMap<(String, u32), Result<Value, String>>,
    calls: std::sync::Mutex<Vec<(String, u32, Value)>>,
    list_dir: Option<Vec<DirEntryRow>>,
    resolve: Option<Result<FsTarget, String>>,
    headers: Vec<SessionHeaderRow>,
}

impl Default for Scripted {
    fn default() -> Self {
        Self {
            replies: std::collections::BTreeMap::new(),
            calls: std::sync::Mutex::new(Vec::new()),
            list_dir: None,
            resolve: None,
            headers: Vec::new(),
        }
    }
}

impl Scripted {
    fn with(mut self, service: &str, method: u32, reply: Result<Value, String>) -> Self {
        self.replies.insert((service.to_owned(), method), reply);
        self
    }
    fn with_headers(mut self, rows: Vec<SessionHeaderRow>) -> Self {
        self.headers = rows;
        self
    }
    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("lock").clone()
    }
    fn call_to(&self, service: &str, method: u32) -> Option<Value> {
        self.calls()
            .into_iter()
            .find(|(s, m, _)| s == service && *m == method)
            .map(|(_, _, payload)| payload)
    }
}

impl Services for Scripted {
    fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
        Ok(self.resolve.clone().unwrap_or_else(|| {
            Ok(FsTarget {
                target_key: path.to_owned(),
                display_path: path.to_owned(),
            })
        }))
    }
    fn fs_stat(&self, _t: &FsTarget) -> Result<Result<FileInfo, String>, String> {
        Err("unused".to_owned())
    }
    fn fs_read_bytes(&self, _t: &FsTarget, _m: u64) -> Result<Result<Vec<u8>, String>, String> {
        Err("unused".to_owned())
    }
    fn max_file_bytes(&self) -> u64 {
        0
    }
    fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
        unimplemented!("unused arm")
    }

    fn fs_list_dir(&self, _t: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
        Ok(Ok(self.list_dir.clone().unwrap_or_default()))
    }
    fn content_type(&self, _p: &str) -> String {
        "application/octet-stream".to_owned()
    }
    fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn list_session_headers(&self) -> Result<Vec<SessionHeaderRow>, String> {
        Ok(self.headers.clone())
    }
    fn read_file_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
        Err("unused".to_owned())
    }
    fn read_image_attachment(&self, _r: &Value) -> Result<Vec<u8>, String> {
        Err("unused".to_owned())
    }
    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        self.calls
            .lock()
            .expect("lock")
            .push((service.to_owned(), method, payload.clone()));
        self.replies
            .get(&(service.to_owned(), method))
            .cloned()
            .unwrap_or_else(|| Err(format!("{service}#{method} is not scripted")))
    }
}

/// Runs one aux call and unwraps the owned result.
fn run(services: &Scripted, endpoint: &str, args: &Value) -> RpcResult {
    dispatch(services, Call { endpoint, args }).expect("the aux namespace owns the endpoint")
}

/// The result's error code, or `"ok"` for a success.
fn code(result: &RpcResult) -> &str {
    match result {
        RpcResult::Ok(_) => "ok",
        RpcResult::Err(error) => &error.error.code,
    }
}

/// One persisted-list row for the known-session faces.
fn header_row(id: &str, cwd: &str) -> Value {
    json!({ "header": { "id": id, "cwd": cwd } })
}

#[test]
fn interaction_commands_list_forwards_and_execute_unmatched_answers_null() {
    let services = Scripted::default().with(
        commands::SERVICE_NAME,
        commands::METHOD_LIST,
        Ok(json!({ "commands": [
            {"name": "clear", "description": "Clear"},
            {"name": "goal", "description": "Goal", "hint": "/goal"},
        ]})),
    );
    let result = run(&services, "commands/list", &json!({ "agentId": "s1" }));
    assert!(matches!(result, RpcResult::Ok(_)));
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => unreachable!(),
    };
    let value = value.expect("the list carries a value");
    assert_eq!(value["commands"].as_array().map(Vec::len), Some(2));
    // The forward carries the session id as `agent` (the domain key).
    assert_eq!(
        services.call_to(commands::SERVICE_NAME, commands::METHOD_LIST),
        Some(json!({ "agent": "s1" }))
    );

    // The unmatched execute answers null (the dsh `undefined`).
    let services = Scripted::default()
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE,
            Ok(json!({ "live": true })),
        )
        .with(
            commands::SERVICE_NAME,
            commands::METHOD_EXECUTE,
            Ok(json!({ "matched": false })),
        );
    let result = run(
        &services,
        "commands/execute",
        &json!({ "agentId": "s1", "line": "/bogus" }),
    );
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    };
    assert_eq!(
        value,
        Some(Value::Null),
        "an unmatched command answers the dsh undefined wire form"
    );
}

#[test]
fn interaction_commands_execute_projects_result_and_rejects_missing_agent() {
    let services = Scripted::default()
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE,
            Ok(json!({ "live": true })),
        )
        .with(
            commands::SERVICE_NAME,
            commands::METHOD_EXECUTE,
            Ok(json!({
                "matched": true,
                "commandId": "c-1",
                "result": {"kind": "text", "text": "cleared"},
            })),
        );
    let result = run(
        &services,
        "commands/execute",
        &json!({ "agentId": "s1", "line": "/clear", "submittedAttachments": [] }),
    );
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    assert_eq!(value["commandId"], "c-1");
    assert_eq!(value["result"]["kind"], "text");
    // The forward maps the wire fields onto the domain keys.
    assert_eq!(
        services.call_to(commands::SERVICE_NAME, commands::METHOD_EXECUTE),
        Some(json!({
            "agent": "s1",
            "rawInput": "/clear",
            "attachments": [],
        }))
    );

    // A missing agentId refuses before any domain call.
    let services = Scripted::default();
    let result = run(&services, "commands/execute", &json!({ "line": "/clear" }));
    assert_eq!(code(&result), fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert!(services.calls().is_empty(), "no domain call on refusal");
}

#[test]
fn interaction_commands_execute_resumes_a_cold_session_before_the_command() {
    // The dsh `commands.execute` takes a live Agent: the typert lookup
    // resumes a stored Session before the command lifecycle appends
    // `command/run`. Without the resume the append hits the live-only
    // persistence face and fails "is not live in this store".
    let services = Scripted::default()
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE,
            Ok(json!({ "live": false })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_RESUME,
            Ok(json!({ "sessionId": "s1" })),
        )
        .with(
            commands::SERVICE_NAME,
            commands::METHOD_EXECUTE,
            Ok(json!({
                "matched": true,
                "commandId": "c-1",
                "result": {"kind": "success", "text": "preset read-only"},
            })),
        );
    let result = run(
        &services,
        "commands/execute",
        &json!({ "agentId": "s1", "line": "/permission read-only" }),
    );
    assert_eq!(code(&result), "ok");
    let calls = services.calls();
    let resume = calls
        .iter()
        .position(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        })
        .expect("the cold session resumes before the command");
    let execute = calls
        .iter()
        .position(|(service, method, _)| {
            service == commands::SERVICE_NAME && *method == commands::METHOD_EXECUTE
        })
        .expect("the command executes after the resume");
    assert!(resume < execute, "resume precedes execute: {calls:?}");
}

#[test]
fn interaction_commands_execute_allows_a_live_subagent_child() {
    // dsh's `resolveAgent` returns a live Agent before the subagent
    // ownership check: a live continuable child can switch permission
    // through `commands.execute` without a resume.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [{"header": {"id": "child", "createdAt": 1, "cwd": "/a",
                                         "origin": "subagent", "parentSession": "parent-a"}}]
            })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE,
            Ok(json!({ "live": true })),
        )
        .with(
            commands::SERVICE_NAME,
            commands::METHOD_EXECUTE,
            Ok(json!({
                "matched": true,
                "commandId": "c-1",
                "result": {"kind": "success", "text": "preset read-only"},
            })),
        );
    let result = run(
        &services,
        "commands/execute",
        &json!({ "agentId": "child", "line": "/permission read-only" }),
    );
    assert_eq!(code(&result), "ok");
    let calls = services.calls();
    assert!(
        !calls.iter().any(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        }),
        "a live child never resumes: {calls:?}"
    );
}

#[test]
fn interaction_goals_get_answers_view_and_remote_export_create_answers_ref() {
    let view = json!({
        "id": "goal-1", "revision": 2, "objective": "ship",
        "phase": "active", "maxGoalRounds": 8,
        "roundsStarted": 1, "createdAt": 1, "updatedAt": 2,
        "activation": "armed",
    });
    let services = Scripted::default().with(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        Ok(json!({ "goal": view })),
    );
    let result = run(&services, "goals/get", &json!({ "agentId": "s1" }));
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    assert_eq!(value["goal"]["id"], "goal-1");

    // A session without a goal answers null.
    let services = Scripted::default().with(
        goals::SERVICE_NAME,
        goals::METHOD_GET,
        Ok(json!({ "goal": Value::Null })),
    );
    let result = run(&services, "goals/get", &json!({ "agentId": "s1" }));
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    assert_eq!(value["goal"], Value::Null);

    // remoteExportCreate projects the ref identity only.
    let services = Scripted::default().with(
        goals::SERVICE_NAME,
        goals::METHOD_CREATE,
        Ok(json!({ "goal": view })),
    );
    let result = run(
        &services,
        "goals/remoteExportCreate",
        &json!({ "agentId": "s1", "request": {"objective": "ship"} }),
    );
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    assert_eq!(
        value,
        json!({ "ref": {"id": "goal-1", "revision": 2} }),
        "the create identity is the ref, never the full view"
    );
}

#[test]
fn interaction_goals_full_transition_chain_and_domain_error_passthrough() {
    let view = |revision: i64, phase: &str| {
        json!({
            "id": "goal-1", "revision": revision, "objective": "ship",
            "phase": phase, "maxGoalRounds": 8,
            "roundsStarted": 0, "createdAt": 1, "updatedAt": 2,
            "activation": "disarmed",
        })
    };
    let mut services = Scripted::default();
    for (method, revision, phase) in [
        (goals::METHOD_PAUSE, 2, "paused"),
        (goals::METHOD_RESUME, 3, "active"),
        (goals::METHOD_COMPLETE, 4, "complete"),
    ] {
        services = services.with(
            goals::SERVICE_NAME,
            method,
            Ok(json!({ "goal": view(revision, phase) })),
        );
    }
    services = services.with(goals::SERVICE_NAME, goals::METHOD_CLEAR, Ok(json!({})));
    for (method, revision) in [
        ("goals/pause", 1),
        ("goals/resume", 2),
        ("goals/complete", 3),
        ("goals/clear", 4),
    ] {
        let selector = match method {
            "goals/pause" => goals::METHOD_PAUSE,
            "goals/resume" => goals::METHOD_RESUME,
            "goals/complete" => goals::METHOD_COMPLETE,
            _ => goals::METHOD_CLEAR,
        };
        let _ = selector;
        let result = run(
            &services,
            method,
            &json!({ "agentId": "s1", "ref": {"id": "goal-1", "revision": revision} }),
        );
        assert_eq!(code(&result), "ok", "{method} answers");
    }
    // The transitions forwarded the exact ref fields.
    for (_, method, payload) in services.calls() {
        if method == goals::METHOD_PAUSE
            || method == goals::METHOD_RESUME
            || method == goals::METHOD_COMPLETE
            || method == goals::METHOD_CLEAR
        {
            assert_eq!(payload["agent"], "s1");
            assert_eq!(payload["id"], "goal-1");
        }
    }

    // A stale revision rides the domain code verbatim.
    let services = Scripted::default().with(
        goals::SERVICE_NAME,
        goals::METHOD_PAUSE,
        Ok(json!({
            "error": {"code": "GOAL_STALE_REVISION", "message": "stale", "name": "GoalError"},
        })),
    );
    let result = run(
        &services,
        "goals/pause",
        &json!({ "agentId": "s1", "ref": {"id": "goal-1", "revision": 1} }),
    );
    assert_eq!(code(&result), "GOAL_STALE_REVISION");
}

#[test]
fn interaction_goals_edit_invalid_edit_and_non_integer_revision() {
    // A non-integer revision refuses before any domain call.
    let services = Scripted::default();
    let result = run(
        &services,
        "goals/edit",
        &json!({
            "agentId": "s1",
            "ref": {"id": "goal-1", "revision": "two"},
            "request": {"objective": "x"},
        }),
    );
    assert_eq!(code(&result), fr_wire::web_rpc::CODE_BAD_REQUEST);
    assert!(services.calls().is_empty(), "no domain call on refusal");

    // An invalid edit rides the domain code verbatim.
    let services = Scripted::default().with(
        goals::SERVICE_NAME,
        goals::METHOD_EDIT,
        Ok(json!({
            "error": {"code": "GOAL_INVALID_EDIT", "message": "nothing to edit", "name": "GoalError"},
        })),
    );
    let result = run(
        &services,
        "goals/edit",
        &json!({
            "agentId": "s1",
            "ref": {"id": "goal-1", "revision": 1},
            "request": {},
        }),
    );
    assert_eq!(code(&result), "GOAL_INVALID_EDIT");
}

#[test]
fn interaction_user_questions_answer_maps_cold_session_to_not_found() {
    let services = Scripted::default();
    let result = run(
        &services,
        "userQuestions/answer",
        &json!({
            "agentId": "cold",
            "callId": "c1",
            "answer": {"answers": []},
        }),
    );
    assert_eq!(code(&result), "session/not-found");
}

#[test]
fn interaction_attach_wait_without_pending_wait_ends_immediately() {
    let services = Scripted::default().with(
        user_questions::SERVICE_NAME,
        user_questions::METHOD_WAIT_STATUS,
        Ok(json!({ "wait": Value::Null })),
    );
    let open =
        attach_wait_open(&services, &json!({ "agentId": "s1", "callId": "c1" })).expect("opens");
    assert!(
        open.frames.is_empty(),
        "a wait-less stream ends with zero data frames"
    );
}

#[test]
fn interaction_attach_wait_emits_remaining_ms_then_ends_on_settle() {
    let services = Scripted::default().with(
        user_questions::SERVICE_NAME,
        user_questions::METHOD_WAIT_STATUS,
        Ok(json!({ "wait": {"deadlineMs": 5_000, "settled": false} })),
    );
    let open =
        attach_wait_open(&services, &json!({ "agentId": "s1", "callId": "c1" })).expect("opens");
    assert_eq!(open.frames.len(), 1);
    assert!(
        open.frames[0]["remainingMs"].is_number(),
        "the opening frame carries the host-clock remaining time"
    );

    // A settled read ends the stream.
    let services = Scripted::default().with(
        user_questions::SERVICE_NAME,
        user_questions::METHOD_WAIT_STATUS,
        Ok(json!({ "wait": {"deadlineMs": 1_000, "settled": true} })),
    );
    let settled = attach_wait_settled(&services, "s1", "c1").expect("reads");
    assert!(settled);
}

#[test]
fn interaction_permission_presets_catalog_projects_wire_keys() {
    let services = Scripted::default().with(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_CATALOG,
        Ok(json!({
            "options": [{"value": "read-only", "name": "Read-only"}],
            "default_options": [{"value": "workspace-write", "name": "Workspace"}],
            "default_preset": "workspace-write",
        })),
    );
    let result = run(&services, "permissionPresets/catalog", &json!({}));
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    // The dsh wire keys verbatim: the snake_case domain names project.
    assert_eq!(
        value["defaultOptions"][0]["value"], "workspace-write",
        "defaultOptions is the dsh wire key"
    );
    assert_eq!(value["defaultPreset"], "workspace-write");
    assert!(value.get("default_options").is_none());
    assert!(value.get("default_preset").is_none());
    assert_eq!(value["options"][0]["name"], "Read-only");
}

#[test]
fn interaction_skills_list_forwards_with_model_invocable_and_maps_not_found() {
    let mut services = Scripted::default().with_headers(vec![SessionHeaderRow {
        id: "s1".to_owned(),
        parent: None,
    }]);
    services = services.with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        Ok(json!({ "sessions": [header_row("s1", "/w")] })),
    );
    services = services.with(
        skills::SERVICE_NAME,
        skills::METHOD_LIST,
        Ok(json!({ "skills": [
            {"name": "review", "description": "Review", "whenToUse": "on review"},
        ]})),
    );
    let result = run(&services, "skills/list", &json!({ "sessionId": "s1" }));
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    let rows = value["skills"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]["modelInvocable"],
        json!(false),
        "the honest registry value"
    );
    assert_eq!(rows[0]["whenToUse"], "on review");
    assert_eq!(
        services.call_to(skills::SERVICE_NAME, skills::METHOD_LIST),
        Some(json!({ "session": "s1" }))
    );

    // An unknown session answers session/not-found before the skill call.
    let result = run(&services, "skills/list", &json!({ "sessionId": "cold" }));
    assert_eq!(code(&result), "session/not-found");
}

#[test]
fn interaction_file_references_directory_route_and_index_route() {
    let mut services = Scripted::default().with_headers(vec![SessionHeaderRow {
        id: "s1".to_owned(),
        parent: None,
    }]);
    services = services.with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        Ok(json!({ "sessions": [header_row("s1", "/w")] })),
    );
    services.list_dir = Some(vec![
        DirEntryRow {
            display_path: "/w/a.md".to_owned(),
            kind: "file".to_owned(),
        },
        DirEntryRow {
            display_path: "/w/notes".to_owned(),
            kind: "directory".to_owned(),
        },
    ]);
    // The directory route lists doc/ children with kinds.
    let result = run(
        &services,
        "fileReferences/list",
        &json!({ "agentId": "s1", "query": "/" }),
    );
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    let rows = value.as_array().expect("rows");
    assert!(
        rows.iter().any(|row| row["kind"] == "file"),
        "the directory route reports file candidates: {rows:?}"
    );
    assert!(
        rows.iter().any(|row| row["kind"] == "directory"),
        "the directory route keeps completion open on directories"
    );
}

#[test]
fn interaction_file_references_empty_query_and_cold_session() {
    let mut services = Scripted::default().with_headers(vec![SessionHeaderRow {
        id: "s1".to_owned(),
        parent: None,
    }]);
    services = services.with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        Ok(json!({ "sessions": [header_row("s1", "/w")] })),
    );
    // An empty query answers an empty list without any fs walk.
    let result = run(
        &services,
        "fileReferences/list",
        &json!({ "agentId": "s1", "query": "" }),
    );
    let value = match result {
        RpcResult::Ok(success) => success.value,
        RpcResult::Err(_) => panic!("expected a value"),
    }
    .expect("the success carries a value");
    assert_eq!(value, json!([]));

    // A cold session answers session/not-found.
    let result = run(
        &services,
        "fileReferences/list",
        &json!({ "agentId": "cold", "query": "a" }),
    );
    assert_eq!(code(&result), "session/not-found");
}

#[test]
fn interaction_dispatch_leaves_other_namespaces_and_answers_unavailable() {
    let services = Scripted::default();
    // A session endpoint is left to the session adapter.
    assert!(
        dispatch(
            &services,
            Call {
                endpoint: "session/list",
                args: &json!({}),
            },
        )
        .is_none(),
        "session/list is not an aux endpoint"
    );
    // An unexported method in an owned namespace answers unavailable.
    let result = run(&services, "goals/bogus", &json!({}));
    assert_eq!(code(&result), "gateway/invocation-unavailable");
}

#[test]
fn interaction_session_resource_reads_agent_id_field() {
    let resources = crate::session::session_resource(&[json!({ "agentId": "s1" })]);
    assert_eq!(resources["resources"], json!(["s1"]));
    // The session field still wins for the session-namespace methods.
    let resources = crate::session::session_resource(&[json!({
        "sessionId": "s2",
        "agentId": "s1",
    })]);
    assert_eq!(resources["resources"], json!(["s2"]));
}

/// The methods the commands adapter answers (the descriptor table's
/// equality twin; a new arm must add its row here).
fn commands_dispatch_owned() -> Vec<(String, String)> {
    ["list", "execute"]
        .into_iter()
        .map(|method| ("commands".to_owned(), method.to_owned()))
        .collect()
}
/// The goals adapter's exported methods (the descriptor table's twin).
fn goals_dispatch_owned() -> Vec<(String, String)> {
    [
        "get",
        "edit",
        "pause",
        "resume",
        "complete",
        "clear",
        "remoteExportCreate",
    ]
    .into_iter()
    .map(|method| ("goals".to_owned(), method.to_owned()))
    .collect()
}
/// Appends one namespace's method rows from a whitespace-separated list.
fn push_methods(dispatcher: &mut Vec<(String, String)>, namespace: &str, methods: &str) {
    dispatcher.extend(
        methods
            .split_whitespace()
            .map(|method| (namespace.to_owned(), method.to_owned())),
    );
}

/// The userQuestions adapter's exported methods.
fn user_questions_dispatch_owned() -> Vec<(String, String)> {
    ["answer", "attachWait"]
        .into_iter()
        .map(|method| ("userQuestions".to_owned(), method.to_owned()))
        .collect()
}
/// The permissionPresets adapter's exported methods.
fn permission_presets_dispatch_owned() -> Vec<(String, String)> {
    vec![("permissionPresets".to_owned(), "catalog".to_owned())]
}
/// The skills adapter's exported methods.
fn skills_dispatch_owned() -> Vec<(String, String)> {
    vec![("skills".to_owned(), "list".to_owned())]
}
/// The fileReferences adapter's exported methods.
fn file_references_dispatch_owned() -> Vec<(String, String)> {
    vec![("fileReferences".to_owned(), "list".to_owned())]
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the dispatcher agreement table mirrors the export table one entry per method"
)]
fn interaction_table_and_dispatcher_agree_exactly() {
    // Every descriptor row needs a dispatch arm and vice versa (the
    // session namespace pins the same equality via `exported_methods()`);
    // the W4-a roster rows dispatch from the roster adapter, not here.
    let table: std::collections::BTreeSet<(String, String)> = crate::descriptors::AUX_NAMESPACES
        .iter()
        .filter(|(namespace, _)| {
            let name: &str = namespace;
            name != "workspace" && name != "workspaceFiles"
        })
        .map(|(namespace, method)| ((*namespace).to_owned(), (*method).to_owned()))
        .collect();
    let mut dispatcher = commands_dispatch_owned();
    dispatcher.extend(goals_dispatch_owned());
    dispatcher.extend(user_questions_dispatch_owned());
    dispatcher.extend(permission_presets_dispatch_owned());
    dispatcher.extend(skills_dispatch_owned());
    dispatcher.extend(file_references_dispatch_owned());
    dispatcher.push(("fileUploads".to_owned(), "upload".to_owned()));
    dispatcher.push(("fileUploads".to_owned(), "limits".to_owned()));
    // The sidechat rows dispatch from their own adapter (the
    // `client-ui-sidechat` host half).
    dispatcher.push(("sidechat".to_owned(), "fork".to_owned()));
    dispatcher.push(("sidechat".to_owned(), "archiveUnused".to_owned()));
    // The settings namespace dispatches from its own adapter (W3-a); the
    // five descriptor rows must equal its `METHODS` list exactly.
    dispatcher.extend(
        crate::settings::METHODS
            .iter()
            .map(|method| ("settings".to_owned(), (*method).to_owned())),
    );
    // The W3-b config batch dispatches from its own adapter; its
    // claimed rows must equal the descriptor rows exactly.
    dispatcher.extend([
        ("credentials".to_owned(), "describe".to_owned()),
        ("credentials".to_owned(), "set".to_owned()),
        ("credentials".to_owned(), "unset".to_owned()),
        ("llm".to_owned(), "listProviders".to_owned()),
        ("llm".to_owned(), "listConfigurableProviders".to_owned()),
        ("llm".to_owned(), "remoteDiscoverModels".to_owned()),
        ("agentPresets".to_owned(), "remoteExportList".to_owned()),
        ("agentPresets".to_owned(), "compositionInventory".to_owned()),
        ("agentPresets".to_owned(), "readDocument".to_owned()),
        ("agentPresets".to_owned(), "select".to_owned()),
        ("models".to_owned(), "catalog".to_owned()),
        ("models".to_owned(), "initializeDefaultModel".to_owned()),
    ]);
    dispatcher.extend(
        "create list catalog view history edit deleteInactive run deliveryLimits"
            .split_whitespace()
            .map(|method| ("schedule".to_owned(), method.to_owned())),
    );
    dispatcher.extend([
        // The W4-c terminal/job rows dispatch from the roster adapter.
        ("terminal".to_owned(), "environment".to_owned()),
        ("terminal".to_owned(), "shells".to_owned()),
        ("terminal".to_owned(), "list".to_owned()),
        ("terminal".to_owned(), "create".to_owned()),
        ("terminal".to_owned(), "rename".to_owned()),
        ("terminal".to_owned(), "handBack".to_owned()),
        ("terminal".to_owned(), "close".to_owned()),
        ("terminal".to_owned(), "retain".to_owned()),
        ("terminal".to_owned(), "attach".to_owned()),
        ("terminal".to_owned(), "watch".to_owned()),
        ("job".to_owned(), "list".to_owned()),
        ("job".to_owned(), "follow".to_owned()),
        ("job".to_owned(), "kill".to_owned()),
        ("messageFeedback".to_owned(), "list".to_owned()),
        ("messageFeedback".to_owned(), "put".to_owned()),
        ("messageFeedback".to_owned(), "delete".to_owned()),
        ("sessionFeedback".to_owned(), "record".to_owned()),
        ("subagents".to_owned(), "prompt".to_owned()),
        ("subagents".to_owned(), "interruptByParent".to_owned()),
        ("directoryPicker".to_owned(), "pick".to_owned()),
        ("directoryPicker".to_owned(), "list".to_owned()),
        ("directoryPicker".to_owned(), "createDirectory".to_owned()),
        (
            "sessionReferenceResolver".to_owned(),
            "remoteExportCandidates".to_owned(),
        ),
        ("officeKit".to_owned(), "render".to_owned()),
        ("officeKit".to_owned(), "generation".to_owned()),
        ("pluginInventory".to_owned(), "list".to_owned()),
        (
            "pluginManager".to_owned(),
            "listVersionExemptions".to_owned(),
        ),
        ("pluginManager".to_owned(), "setVersionExemption".to_owned()),
        ("pluginManager".to_owned(), "listPlugins".to_owned()),
        ("pluginManager".to_owned(), "listBundles".to_owned()),
        ("pluginManager".to_owned(), "registries".to_owned()),
        ("pluginManager".to_owned(), "inspect".to_owned()),
        ("pluginManager".to_owned(), "setPluginEnabled".to_owned()),
        ("pluginManager".to_owned(), "setBundleEnabled".to_owned()),
        ("pluginManager".to_owned(), "installBundle".to_owned()),
        ("pluginManager".to_owned(), "waitForInstall".to_owned()),
        ("pluginManager".to_owned(), "cancelInstall".to_owned()),
        ("pluginManager".to_owned(), "removeBundle".to_owned()),
        ("pluginRegistryProbe".to_owned(), "fastest".to_owned()),
        ("mcpManager".to_owned(), "watch".to_owned()),
        ("mcpManager".to_owned(), "restart".to_owned()),
        ("mcpManager".to_owned(), "probe".to_owned()),
    ]);
    push_methods(&mut dispatcher, "sessionStatus", "mark follow");
    push_methods(&mut dispatcher, "sessionAutoResume", "watch decide");
    let dispatcher = dispatcher
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        table, dispatcher,
        "the AUX descriptor table and the aux dispatch arms drifted"
    );
}

#[test]
fn interaction_descriptors_cover_every_method_with_modes() {
    let documents = crate::descriptors::aux_descriptors();
    assert_eq!(documents.len(), AUX_NAMESPACES.len());
    for document in &documents {
        assert!(document["namespace"].as_str().is_some());
    }
    let attach_wait = documents
        .iter()
        .find(|document| document["method"] == "attachWait")
        .expect("the attachWait row");
    assert_eq!(attach_wait["mode"], "stream");
    assert_eq!(attach_wait["cancellation"], json!(true));
    let unary = documents
        .iter()
        .find(|document| document["method"] == "get")
        .expect("the goals.get row");
    assert_eq!(unary["mode"], "unary");
    assert_eq!(unary["cancellation"], json!(false));
}

#[test]
fn excluded_directories_pin_the_dsh_list() {
    assert!(is_excluded_directory("node_modules"));
    assert!(is_excluded_directory(".git"));
    assert!(!is_excluded_directory("lib"));
}
#[test]
fn visible_for_global_query_gates_hidden_segments() {
    assert!(!visible_for_global_query("a/.hidden", "q"));
    assert!(visible_for_global_query("a/.hidden", ".h"));
    assert!(visible_for_global_query("plain/file", "f"));
}
#[test]
fn score_candidate_follows_the_dsh_table() {
    assert_eq!(score_candidate("doc/a.md", false, "a.md"), Some(1_000));
    assert_eq!(score_candidate("doc/abc.md", false, "ab"), Some(900));
    assert_eq!(score_candidate("doc/ab.md", true, "ab"), Some(925));
    assert_eq!(score_candidate("doc/ab.md", false, "zzz"), None);
}
