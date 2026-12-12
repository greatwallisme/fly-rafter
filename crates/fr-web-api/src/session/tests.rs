// Rust guideline compliant 2026-11-23
//! The `session` namespace adapter tests (real request shapes, a scripted
//! domain face — the real-setup + fake-vtable precedent, the vtable replaced
//! by a value fake).

use serde_json::{Value, json};
use std::collections::BTreeMap;

use fr_wire::services::{
    agent, agent_default_model, agent_presets, attachments, llm, session_persistence,
    session_projections, session_query, session_title,
};
use fr_wire::web_rpc::RpcResult;

use crate::services::{DirEntryRow, FileInfo, FsTarget, Services, SessionHeaderRow};

/// A scripted domain face: `(service, method)` → canned reply, plus a record
/// of every call it served.
#[derive(Default)]
struct Scripted {
    replies: BTreeMap<(String, u32), Result<Value, String>>,
    calls: std::sync::Mutex<Vec<(String, u32, Value)>>,
}

impl Scripted {
    fn with(mut self, service: &str, method: u32, reply: Result<Value, String>) -> Self {
        self.replies.insert((service.to_owned(), method), reply);
        self
    }
    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("lock").clone()
    }
}

impl Services for Scripted {
    fn fs_resolve(&self, _p: &str) -> Result<Result<FsTarget, String>, String> {
        Err("unused".to_owned())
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
        Err("unused".to_owned())
    }

    fn fs_list_dir(&self, _t: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
        Err("unused".to_owned())
    }
    fn content_type(&self, _p: &str) -> String {
        "application/octet-stream".to_owned()
    }
    fn session_export_text(&self, _id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn list_session_headers(&self) -> Result<Vec<SessionHeaderRow>, String> {
        Ok(Vec::new())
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

/// Runs one `session/*` call and unwraps the owned result.
fn run(services: &Scripted, method: &str, args: &Value) -> RpcResult {
    let endpoint = format!("session/{method}");
    super::dispatch(
        services,
        None,
        super::Call {
            endpoint: &endpoint,
            args,
        },
    )
    .expect("the session namespace owns the endpoint")
}

/// The result's error code, or `"ok"` for a success.
fn code(result: &RpcResult) -> &str {
    match result {
        RpcResult::Ok(_) => "ok",
        RpcResult::Err(failure) => &failure.error.code,
    }
}

/// The result's failure (panics on a success), for the error-path assertions.
fn failure_of(result: RpcResult) -> fr_wire::web_rpc::RpcFailure {
    match result {
        RpcResult::Err(failure) => failure,
        RpcResult::Ok(_) => panic!("expected a failure, got a success"),
    }
}

/// The result's value (panics on a failure).
fn value(result: RpcResult) -> Value {
    match result {
        RpcResult::Ok(success) => success.value.unwrap_or(Value::Null),
        RpcResult::Err(failure) => panic!("expected success, got {:?}", failure.error.code),
    }
}

/// The fork orchestration's baseline script: a seed reply, an Agent create
/// echo, an empty workspace baseline, and an empty provider catalog (so the
/// child is created without a route).
fn fork_script() -> Scripted {
    Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FORK_SEED,
            Ok(json!({
                "seed": [{ "type": "session/end-seed", "seq": 3, "time": 1, "data": { "inherited": true } }],
                "inheritedEventCount": 3,
                "cwd": "/repo",
                "parentSession": "s1",
                "agentPreset": "reviewer",
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-child" })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({ "items": [], "archivedSessionIds": [], "pinnedSessionIds": [] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [] })),
        )
}

#[test]
fn a_non_session_namespace_is_left_to_the_next_adapter() {
    let services = Scripted::default();
    let args = json!({});
    let handled = super::dispatch(
        &services,
        None,
        super::Call {
            endpoint: "commands/list",
            args: &args,
        },
    );
    assert!(handled.is_none(), "a foreign namespace is not claimed");
}

#[test]
fn list_reports_the_live_agent_and_running_flags() {
    // dsh's `summaryFor` carries live facts; the lineage's activity join reads
    // exactly these two fields, so a hardcoded `false` would render every
    // child as "not running" forever.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    {"header": {"id": "live-busy", "createdAt": 100, "cwd": "/a"}},
                    {"header": {"id": "live-idle", "createdAt": 200, "cwd": "/a"}},
                    {"header": {"id": "cold", "createdAt": 300, "cwd": "/a"}}
                ]
            })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "live-busy": true, "live-idle": true, "cold": false } })),
        );
    let services = services.with(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_STATUS,
        Ok(json!({ "status": "running" })),
    );
    let items = value(run(&services, "list", &json!({})))["items"]
        .as_array()
        .cloned()
        .expect("items");
    let of = |id: &str| {
        items
            .iter()
            .find(|row| row["sessionId"] == json!(id))
            .expect("row")
    };
    assert_eq!(of("live-busy")["agentAvailable"], json!(true));
    assert_eq!(of("live-busy")["running"], json!(true));
    assert_eq!(of("live-idle")["agentAvailable"], json!(true));
    assert_eq!(of("cold")["agentAvailable"], json!(false));
    assert_eq!(
        of("cold")["running"],
        json!(false),
        "a cold session never queries status (which would build a mailbox)"
    );
}

#[test]
fn list_answers_every_cwd_bearing_row_sorted_by_activity() {
    // dsh's `list` lists every persisted session (subagent children
    // included) and skips only records without a cwd; the browser hides
    // child rows itself (`sessionVisible`).
    let services = Scripted::default().with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        Ok(json!({
            "sessions": [
                {"header": {"id": "s1", "createdAt": 100, "cwd": "/a"}},
                {"header": {"id": "child", "createdAt": 200, "cwd": "/a",
                            "origin": "subagent", "parentSession": "s1"}},
                {"header": {"id": "nocwd", "createdAt": 400}}
            ]
        })),
    );
    let items = value(run(&services, "list", &json!({})))["items"]
        .as_array()
        .cloned()
        .expect("items");
    assert_eq!(items.len(), 2, "the cwd-less row is skipped");
    assert_eq!(items[0]["sessionId"], "child");
    assert_eq!(items[0]["origin"], "subagent");
    assert_eq!(items[0]["parentSessionId"], "s1");
    assert_eq!(items[1]["sessionId"], "s1");
    assert_eq!(items[1]["cwd"], "/a");
    assert_eq!(items[1]["agentAvailable"], false);
}

#[test]
fn list_reads_a_stored_row_title_from_the_projection_cache_never_the_log() {
    // The historical-log load stall: a stored row's title must come from the
    // persisted projection cache by header alone (dsh `summarizeCold` ->
    // `cachedPredecessorTitle(header)`), zero I/O. Reading the live title
    // service instead folds that row's WHOLE durable log, so a listing of N
    // stored sessions became N full log decodes (264 sessions -> ~24s). This
    // test pins the source: the cached block answers the title and the title
    // service is never consulted for a stored row.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    {"header": {"id": "stored", "createdAt": 100, "cwd": "/a"}}
                ]
            })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "stored": false } })),
        )
        .with(
            "session-projection-cache",
            0, // METHOD_CACHED_SNAPSHOT
            Ok(json!({
                "snapshot": { "asOfSeq": 18, "values": { "title": "Greeting" } }
            })),
        );
    let items = value(run(&services, "list", &json!({})))["items"]
        .as_array()
        .cloned()
        .expect("items");
    assert_eq!(items[0]["title"], "Greeting", "the cached title is served");
    let calls = services.calls();
    assert!(
        calls.iter().any(|(service, method, args)| {
            service == "session-projection-cache"
                && *method == 0
                && args["keys"] == json!(["title"])
        }),
        "the stored row's title is read from the projection cache by header"
    );
    assert!(
        !calls
            .iter()
            .any(|(service, _, _)| service == session_title::SERVICE_NAME),
        "a stored row must never fold its log through the title service"
    );
}

#[test]
fn list_reads_a_live_row_title_from_the_title_service() {
    // The other half of the dsh split: an attached (live) session's title
    // comes from the in-memory title fold, not the persisted cache — the
    // cache lags a live session's just-committed title.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    {"header": {"id": "live", "createdAt": 100, "cwd": "/a"}}
                ]
            })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "live": true } })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_STATUS,
            Ok(json!({ "status": "idle" })),
        )
        .with(
            session_title::SERVICE_NAME,
            session_title::METHOD_GET,
            Ok(json!({ "snapshot": { "title": "Live Title" } })),
        );
    let items = value(run(&services, "list", &json!({})))["items"]
        .as_array()
        .cloned()
        .expect("items");
    assert_eq!(items[0]["title"], "Live Title");
    let calls = services.calls();
    assert!(
        calls
            .iter()
            .any(|(service, _, _)| service == session_title::SERVICE_NAME),
        "a live row's title is read from the live title service"
    );
    assert!(
        !calls
            .iter()
            .any(|(service, _, _)| service == "session-projection-cache"),
        "a live row does not consult the persisted cache (it would lag)"
    );
}

#[test]
fn list_leaves_a_stored_row_title_absent_on_a_cache_miss() {
    // A cache miss (never written, or evicted) leaves the title unknown —
    // never a fabricated value; the client falls back through
    // `displayTitleOf` to the cwd basename, then the id.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    {"header": {"id": "uncached", "createdAt": 100, "cwd": "/a"}}
                ]
            })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "uncached": false } })),
        )
        .with(
            "session-projection-cache",
            0,
            Ok(json!({ "snapshot": null })),
        );
    let items = value(run(&services, "list", &json!({})))["items"]
        .as_array()
        .cloned()
        .expect("items");
    assert!(
        items[0].get("title").is_none(),
        "no fabricated title on a miss"
    );
}

#[test]
fn search_answers_the_provider_absent_internal_text() {
    let services = Scripted::default();
    assert_eq!(
        code(&run(&services, "search", &json!({ "query": "  hit " }))),
        "gateway/internal"
    );
    assert_eq!(
        code(&run(&services, "search", &json!({ "query": "   " }))),
        "gateway/bad-request"
    );
}

#[test]
fn page_rejects_a_cursor_past_the_log_and_paginates_the_prefix() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(&json!({ "log": {
                "header": {"id": "s1"},
                "events": [
                    {"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}},
                    {"type": "user/message", "seq": 1, "time": 2, "data": {}, "surfaceOp": "append"},
                    {"type": "assistant/message", "seq": 2, "time": 3, "data": {}, "surfaceOp": "append"}
                ]
            } }))),
    );
    let page = value(run(
        &services,
        "page",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "throughSeq": 2 }),
    ));
    assert_eq!(page["records"].as_array().map(Vec::len), Some(3));
    // `throughSeq=-1` is the empty-prefix cut: no record is returned.
    let empty = value(run(
        &services,
        "page",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "throughSeq": -1 }),
    ));
    assert_eq!(empty["records"].as_array().map(Vec::len), Some(0));
    assert_eq!(
        code(&run(
            &services,
            "page",
            &json!({ "address": {"kind": "session", "sessionId": "s1"}, "throughSeq": 99 })
        )),
        "gateway/bad-request"
    );
}

#[test]
fn page_answers_not_found_for_an_absent_session() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(json!({})),
    );
    assert_eq!(
        code(&run(
            &services,
            "page",
            &json!({ "address": {"kind": "session", "sessionId": "ghost"}, "throughSeq": 0 })
        )),
        "session/not-found"
    );
}

#[test]
fn projections_read_the_live_checkpoint_block() {
    let services = Scripted::default()
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Ok(json!({ "rows": { "title": { "ver": 1, "seq": 5, "val": "T" } } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            Ok(json!({ "values": { "title": "T" }, "asOfSeq": 5 })),
        );
    let result = value(run(&services, "projections", &json!({ "sessionId": "s1" })));
    assert_eq!(result["kind"], "sequenced");
    assert_eq!(result["asOfSeq"], 5);
    assert_eq!(result["values"]["title"], "T");
}

#[test]
fn the_projections_read_serves_the_client_view_values() {
    // The registry's `view` face already serves each unit's WIRE value: the
    // registrant's own view endpoint ran on the owner side (the dsh
    // `viewCell`). This adapter must deliver them verbatim — a second crop
    // would re-derive `plan` from an already-cropped `{active, pending}`.
    let services = Scripted::default()
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Ok(json!({
                "rows": {
                    "plan": { "ver": 3, "seq": 7, "val": {
                        "active": true, "wanted": null, "running": null,
                        "activeAtLastHeader": false,
                    } },
                    "goal": { "ver": 6, "seq": 7, "val": { "current": null } },
                },
            })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            Ok(json!({
                "values": {
                    "plan": { "active": true, "pending": true },
                    "goal": null,
                },
                "asOfSeq": 7,
            })),
        );
    let result = value(run(&services, "projections", &json!({ "sessionId": "s1" })));
    assert_eq!(
        result["values"]["plan"],
        json!({ "active": true, "pending": true }),
        "the wire value passes through untouched"
    );
    assert_eq!(result["values"]["goal"], json!(null));
}

#[test]
fn projections_answer_null_for_an_absent_session() {
    let services = Scripted::default()
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Err("not live".to_owned()),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "sessions": [] })),
        );
    assert_eq!(
        value(run(
            &services,
            "projections",
            &json!({ "sessionId": "ghost" })
        )),
        Value::Null
    );
}

#[test]
fn model_catalog_composes_providers_models_and_reasoning() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [{ "id": "alpha", "name": "Alpha" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [{ "id": "a-1", "name": "A One" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({ "reasoning": { "efforts": [{"id": "high", "name": "High"}] } })),
        );
    let catalog = value(run(&services, "modelCatalog", &json!({})));
    assert_eq!(catalog["routableProviders"], json!(["alpha"]));
    let group = &catalog["groups"][0];
    assert_eq!(group["id"], "alpha");
    assert_eq!(group["models"][0]["id"], "a-1");
    assert_eq!(group["models"][0]["reasoning"]["efforts"][0]["id"], "high");
}

#[test]
fn can_open_and_workspace_applications_are_fr_true_unavailability() {
    let services = Scripted::default();
    assert_eq!(
        value(run(&services, "canOpenWorkspacePath", &json!({}))),
        json!(false)
    );
    assert_eq!(
        value(run(
            &services,
            "workspacePathApplications",
            &json!({ "path": "/x" })
        )),
        json!([])
    );
}

#[test]
fn create_rejects_workspace_and_cwd_together_and_forwards_a_create() {
    assert_eq!(
        code(&run(
            &Scripted::default(),
            "create",
            &json!({ "workspaceId": "w1", "cwd": "/x" })
        )),
        "gateway/bad-request"
    );

    // The composeAgent chain resolves the named preset through the
    // registry (the readDocument resolve face) before the create (W3-b).
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Ok(json!({"agentPreset": "p", "content": "plugins: []"})),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-fixed" })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Ok(json!({})),
        );
    let created = value(run(
        &services,
        "create",
        &json!({ "sessionId": "session-fixed", "cwd": "/work", "agentPreset": "p" }),
    ));
    assert_eq!(created["sessionId"], "session-fixed");
    assert_eq!(created["agentPreset"], "p");
    let (_, _, payload) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create forwarded");
    assert_eq!(payload["cwd"], "/work");
    assert_eq!(payload["meta"]["cwd"], "/work");
}

#[test]
fn create_resolves_the_workspace_path_and_attaches_the_session() {
    // The dsh `commands.ts:120-147` arm: a named workspace supplies the cwd
    // and accounts the created session; an unknown id refuses notch-found
    // before anything is created.
    let services = Scripted::default()
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [{ "workspaceId": "w1", "path": "/work/ws", "sessionIds": [] }],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-fixed" })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Ok(json!({ "workspace": { "workspaceId": "w1" } })),
        );
    let created = value(run(
        &services,
        "create",
        &json!({ "workspaceId": "w1", "sessionId": "session-fixed" }),
    ));
    assert_eq!(created["sessionId"], "session-fixed");
    let create_payload = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .map(|(_, _, payload)| payload)
        .expect("create forwarded");
    assert_eq!(
        create_payload["cwd"], "/work/ws",
        "the workspace path is the session cwd"
    );
    let attach = services
        .calls()
        .into_iter()
        .find(|(_, method, _)| *method == fr_wire::services::workspace::METHOD_ATTACH_SESSION)
        .map(|(_, _, payload)| payload)
        .expect("the session is attached");
    assert_eq!(attach["workspaceId"], "w1");
    assert_eq!(attach["sessionId"], "session-fixed");
}

#[test]
fn create_refuses_an_unknown_workspace_before_creation() {
    let services = Scripted::default().with(
        fr_wire::services::workspace::SERVICE_NAME,
        fr_wire::services::workspace::METHOD_BASELINE,
        Ok(json!({
            "items": [],
            "archivedSessionIds": [],
            "pinnedSessionIds": [],
        })),
    );
    assert_eq!(
        code(&run(
            &services,
            "create",
            &json!({ "workspaceId": "missing" })
        )),
        "workspace/not-found"
    );
    assert!(
        services
            .calls()
            .iter()
            .all(|(service, _, _)| { service != agent::SERVICE_NAME }),
        "no Agent is created for an unknown workspace"
    );
}

#[test]
fn create_answers_workspace_attach_failed_when_the_attach_refuses() {
    let services = Scripted::default()
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [{ "workspaceId": "w1", "path": "/work/ws", "sessionIds": [] }],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-fixed" })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Err("cwd does not resolve".to_owned()),
        );
    assert_eq!(
        code(&run(
            &services,
            "create",
            &json!({ "workspaceId": "w1", "sessionId": "session-fixed" })
        )),
        "session/workspace-attach-failed"
    );
}

#[test]
fn rename_maps_the_title_snapshot_and_title_invalid() {
    let services = Scripted::default().with(
        session_title::SERVICE_NAME,
        session_title::METHOD_RENAME,
        Ok(json!({ "snapshot": { "title": "Renamed", "eventSeq": 7 } })),
    );
    let renamed = value(run(
        &services,
        "rename",
        &json!({ "sessionId": "s1", "title": "Renamed" }),
    ));
    assert_eq!(renamed["title"], "Renamed");
    assert_eq!(renamed["seq"], 7);

    let invalid = Scripted::default().with(
        session_title::SERVICE_NAME,
        session_title::METHOD_RENAME,
        Err("session title must contain visible characters".to_owned()),
    );
    assert_eq!(
        code(&run(
            &invalid,
            "rename",
            &json!({ "sessionId": "s1", "title": " " })
        )),
        "session/title-invalid"
    );
}

#[test]
fn fork_builds_a_live_child_through_agent_create() {
    let services = fork_script();
    let forked = value(run(
        &services,
        "fork",
        &json!({ "sessionId": "s1", "atSeq": 3 }),
    ));
    assert_eq!(forked["sessionId"], "session-child");
    let calls = services.calls();
    let (_, _, seed_payload) = calls
        .iter()
        .find(|(_, method, _)| *method == session_persistence::METHOD_SESSION_FORK_SEED)
        .expect("the fork seed is read first");
    assert_eq!(seed_payload["boundary"], 3);
    assert_eq!(seed_payload["source"], "s1");
    let (_, _, create_payload) = calls
        .iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("the child Agent is created over the seed");
    assert_eq!(create_payload["inheritedEventCount"], 3);
    assert_eq!(create_payload["meta"]["isSeeded"], true);
    assert_eq!(create_payload["meta"]["parentSession"], "s1");
    assert_eq!(create_payload["meta"]["cwd"], "/repo");
    assert_eq!(create_payload["meta"]["agentPreset"], "reviewer");
    assert_eq!(
        create_payload["seed"].as_array().map(std::vec::Vec::len),
        Some(1)
    );
}

#[test]
fn fork_omits_cwd_when_the_source_has_none() {
    // dsh never substitutes the process cwd for a source that recorded none.
    let services = fork_script()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FORK_SEED,
            Ok(json!({
                "seed": [{ "type": "session/end-seed", "seq": 3, "time": 1, "data": { "inherited": true } }],
                "inheritedEventCount": 3,
                "parentSession": "s1",
            })),
        );
    value(run(&services, "fork", &json!({ "sessionId": "s1" })));
    let (_, _, create) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create");
    assert!(create.get("cwd").is_none(), "no cwd is substituted");
    assert!(
        create["meta"].get("cwd").is_none(),
        "no meta.cwd is substituted"
    );
}

#[test]
fn fork_maps_the_boundary_refusals() {
    let unavailable = Scripted::default().with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_FORK_SEED,
        Err("event 9 does not exist in session \"s1\" (last seq: 3)".to_owned()),
    );
    assert_eq!(
        code(&run(
            &unavailable,
            "fork",
            &json!({ "sessionId": "s1", "atSeq": 9 })
        )),
        "session/fork-unavailable"
    );

    let no_turn = Scripted::default().with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_FORK_SEED,
        Err("session \"s1\" has no completed turn to fork from".to_owned()),
    );
    assert_eq!(
        code(&run(&no_turn, "fork", &json!({ "sessionId": "s1" }))),
        "session/fork-unavailable"
    );

    let missing = Scripted::default().with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_FORK_SEED,
        Err("session \"s1\" not found".to_owned()),
    );
    assert_eq!(
        code(&run(&missing, "fork", &json!({ "sessionId": "s1" }))),
        "session/not-found"
    );
}

#[test]
fn fork_rejects_an_invalid_boundary_before_any_read() {
    let services = Scripted::default();
    assert_eq!(
        code(&run(
            &services,
            "fork",
            &json!({ "sessionId": "s1", "atSeq": -1 })
        )),
        "gateway/bad-request"
    );
    assert!(
        services.calls().is_empty(),
        "an invalid boundary must not read the source or create a child"
    );
}

#[test]
fn fork_attaches_the_child_to_the_source_workspace() {
    let services = fork_script()
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [{ "workspaceId": "w1", "sessionIds": ["s1"] }],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Ok(json!({ "workspace": { "workspaceId": "w1", "sessionIds": ["s1", "session-child"] } })),
        );
    let forked = value(run(&services, "fork", &json!({ "sessionId": "s1" })));
    assert_eq!(forked["sessionId"], "session-child");
    let (_, _, attach) = services
        .calls()
        .into_iter()
        .find(|(_, method, _)| *method == fr_wire::services::workspace::METHOD_ATTACH_SESSION)
        .expect("the child is attached");
    assert_eq!(attach["workspaceId"], "w1");
    assert_eq!(attach["sessionId"], "session-child");
}

#[test]
fn fork_walks_ancestors_for_a_subagent_source() {
    // The source is a subagent child with no account of its own; its parent
    // holds the Workspace. The walk reads the source header's parentSession
    // and resolves the parent's account.
    let services = fork_script()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FORK_SEED,
            Ok(json!({
                "seed": [{ "type": "session/end-seed", "seq": 3, "time": 1, "data": { "inherited": true } }],
                "inheritedEventCount": 3,
                "cwd": "/repo",
                "parentSession": "child-1",
                "origin": "subagent",
            })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [{ "workspaceId": "w2", "sessionIds": ["parent-1"] }],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    { "header": { "id": "child-1", "parentSession": "parent-1", "origin": "subagent" } },
                ],
            })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Ok(json!({ "workspace": { "workspaceId": "w2", "sessionIds": ["parent-1", "session-child"] } })),
        );
    value(run(&services, "fork", &json!({ "sessionId": "child-1" })));
    let (_, _, attach) = services
        .calls()
        .into_iter()
        .find(|(_, method, _)| *method == fr_wire::services::workspace::METHOD_ATTACH_SESSION)
        .expect("the child is attached to the ancestor's workspace");
    assert_eq!(attach["workspaceId"], "w2");
}

#[test]
fn fork_survives_a_missing_workspace() {
    // No account holds the source and its lineage has none: the child is
    // still built, and no attach is attempted.
    let services = fork_script();
    let forked = value(run(&services, "fork", &json!({ "sessionId": "s1" })));
    assert_eq!(forked["sessionId"], "session-child");
    assert!(
        services
            .calls()
            .iter()
            .all(|(_, method, _)| *method != fr_wire::services::workspace::METHOD_ATTACH_SESSION),
        "a workspace-less source must not attempt an attach"
    );
}

#[test]
fn fork_reports_a_workspace_attach_failure() {
    let services = fork_script()
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [{ "workspaceId": "w1", "sessionIds": ["s1"] }],
                "archivedSessionIds": [],
                "pinnedSessionIds": [],
            })),
        )
        .with(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_ATTACH_SESSION,
            Err("attach refused".to_owned()),
        );
    let failure = failure_of(run(&services, "fork", &json!({ "sessionId": "s1" })));
    assert_eq!(failure.error.code, "session/workspace-attach-failed");
    assert_eq!(failure.error.details["workspaceId"], "w1");
    assert_eq!(failure.error.details["sessionId"], "session-child");
}

#[test]
fn fork_reports_an_agent_create_failure() {
    let services = fork_script().with(
        agent::SERVICE_NAME,
        agent::METHOD_CREATE,
        Err("driver boot failed".to_owned()),
    );
    assert_eq!(
        code(&run(&services, "fork", &json!({ "sessionId": "s1" }))),
        "gateway/internal"
    );
}

#[test]
fn fork_omits_the_route_when_the_default_model_is_absent() {
    let services = fork_script();
    value(run(&services, "fork", &json!({ "sessionId": "s1" })));
    let (_, _, create) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create");
    assert!(
        create.get("provider").is_none(),
        "no route without the default-model service"
    );
    assert!(
        create.get("model").is_none(),
        "no route without the default-model service"
    );
}

#[test]
fn fork_carries_the_default_model_selection() {
    let services = fork_script().with(
        agent_default_model::SERVICE_NAME,
        agent_default_model::METHOD_CURRENT_SELECTION,
        Ok(json!({ "provider": "p1", "model": "m1", "reasoningEffort": "high" })),
    );
    value(run(&services, "fork", &json!({ "sessionId": "s1" })));
    let (_, _, create) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create");
    assert_eq!(create["provider"], "p1");
    assert_eq!(create["model"], "m1");
    assert_eq!(create["reasoningEffort"], "high");
}

#[test]
fn create_carries_the_default_model_selection() {
    // The W6-f defect: a web-created session carried no route, so its first
    // turn died on the driver's `has no provider/model` diagnostic. The
    // create arm now spreads the composition's default selection, exactly as
    // the dsh `agents.createSession` spreads `agentOptions`.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({ "items": [] })),
        )
        .with(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            Ok(json!({ "provider": "deepseek-official", "model": "deepseek-flash" })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-new" })),
        );
    value(run(
        &services,
        "create",
        &json!({ "sessionId": "session-new", "cwd": "/tmp" }),
    ));
    let (_, _, create) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create");
    assert_eq!(create["provider"], "deepseek-official");
    assert_eq!(create["model"], "deepseek-flash");
}

#[test]
fn prompt_rejects_blank_content_and_invalid_zone() {
    let services = Scripted::default();
    assert_eq!(
        code(&run(
            &services,
            "prompt",
            &json!({ "sessionId": "s1", "content": [{"type": "text", "text": "  "}] })
        )),
        "gateway/bad-request"
    );
    assert_eq!(
        code(&run(
            &services,
            "prompt",
            &json!({
                "sessionId": "s1",
                "content": [{"type": "text", "text": "hi"}],
                "clientTimeZone": "Mars"
            })
        )),
        "session/invalid-time-zone"
    );
}

#[test]
fn prompt_promotes_images_and_forwards_a_followup() {
    let services = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": true })),
        )
        .with(
            attachments::SERVICE_NAME,
            attachments::METHOD_SAVE_IMAGES,
            Ok(json!({ "refs": [{ "attachmentId": "img-1", "mediaType": "image/png" }] })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            Ok(json!({ "queued": true })),
        );
    let accepted = value(run(
        &services,
        "prompt",
        &json!({
            "sessionId": "s1",
            "requestId": "req-1",
            "mode": "queue",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image", "mediaType": "image/png", "data": "AAAA"}
            ]
        }),
    ));
    assert_eq!(accepted["accepted"], true);
    let (_, _, payload) = services
        .calls()
        .into_iter()
        .find(|(_, method, _)| *method == agent::METHOD_FOLLOWUP)
        .expect("followup forwarded");
    let content = payload["message"]["content"].as_array().expect("content");
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["attachment"]["attachmentId"], "img-1");
    assert_eq!(payload["message"]["source"]["rpcId"], "req-1");
}

#[test]
fn prompt_rejects_a_file_part_without_a_staged_receipt() {
    // A `file` part names a staged-upload receipt only the upload carrier can
    // resolve; without it the dsh `FILE_NOT_STAGED` refusal wins.
    let services = Scripted::default();
    assert_eq!(
        code(&run(
            &services,
            "prompt",
            &json!({
                "sessionId": "s1",
                "content": [{"type": "file", "receiptId": "r1"}]
            })
        )),
        "session/attachment-invalid"
    );
}

#[test]
fn a_cold_session_resumes_before_a_prompt_is_admitted() {
    // A session that is not live resumes first (the dsh `resolveAgent` step):
    // the resume carries the stored request route, then the followup lands.
    let services = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": false })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
            Ok(json!({ "header": { "config": { "provider": "p", "model": "m" } } })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_RESUME,
            Ok(json!({ "sessionId": "s1" })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            Ok(json!({ "queued": true })),
        );
    let accepted = value(run(
        &services,
        "prompt",
        &json!({ "sessionId": "s1", "content": [{"type": "text", "text": "hi"}] }),
    ));
    assert_eq!(accepted["accepted"], true);
    let (_, _, resume) = services
        .calls()
        .into_iter()
        .find(|(_, method, _)| *method == agent::METHOD_RESUME)
        .expect("resume forwarded");
    assert_eq!(resume["provider"], "p");
    assert_eq!(resume["model"], "m");
}

#[test]
fn a_cold_session_resume_failure_maps_to_not_found() {
    let services = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": false })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
            Ok(json!({})),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_RESUME,
            Err("session \"s1\" not found".to_owned()),
        );
    assert_eq!(
        code(&run(
            &services,
            "prompt",
            &json!({ "sessionId": "s1", "content": [{"type": "text", "text": "hi"}] })
        )),
        "session/not-found"
    );
}

#[test]
fn cancel_answers_not_found_when_the_session_is_not_live() {
    let services = Scripted::default().with(
        agent::SERVICE_NAME,
        agent::METHOD_LIVE,
        Ok(json!({ "live": false })),
    );
    assert_eq!(
        code(&run(&services, "cancel", &json!({ "sessionId": "s1" }))),
        "session/not-found"
    );
}

#[test]
fn cancel_forwards_keep_inbox_when_live() {
    let services = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": true })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CANCEL,
            Ok(json!({ "queued": true })),
        );
    assert_eq!(
        value(run(&services, "cancel", &json!({ "sessionId": "s1" })))["accepted"],
        true
    );
    let (_, _, payload) = services
        .calls()
        .into_iter()
        .find(|(_, method, _)| *method == agent::METHOD_CANCEL)
        .expect("cancel forwarded");
    assert_eq!(payload["keepInbox"], true);
    assert_eq!(payload["cause"]["kind"], "user");
}

#[test]
fn update_queue_maps_found_and_not_found() {
    let found = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({"live": false})),
        )
        .with(agent::SERVICE_NAME, agent::METHOD_RESUME, Ok(json!({})))
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_INBOX_MUTATE,
            Ok(json!({ "accepted": true, "found": true })),
        );
    assert_eq!(
        value(run(
            &found,
            "updateQueue",
            &json!({
                "sessionId": "s1",
                "itemId": "m1",
                "action": { "kind": "edit", "content": [{"type": "text", "text": "new"}] }
            })
        ))["accepted"],
        true
    );

    let gone = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({"live": false})),
        )
        .with(agent::SERVICE_NAME, agent::METHOD_RESUME, Ok(json!({})))
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_INBOX_MUTATE,
            Ok(json!({ "accepted": false, "found": false })),
        );
    assert_eq!(
        code(&run(
            &gone,
            "updateQueue",
            &json!({ "sessionId": "s1", "itemId": "m1", "action": { "kind": "remove" } })
        )),
        "session/queue-item-not-found"
    );
}

#[test]
fn update_queue_resumes_an_ordinary_cold_session_and_fences_children() {
    let ordinary = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({"live": false})),
        )
        .with(agent::SERVICE_NAME, agent::METHOD_RESUME, Ok(json!({})))
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_INBOX_MUTATE,
            Ok(json!({"accepted": true, "found": true})),
        );
    assert_eq!(
        value(run(
            &ordinary,
            "updateQueue",
            &json!({
                "sessionId": "s1", "itemId": "m1", "action": {"kind": "remove"},
            })
        ))["accepted"],
        true
    );
    assert!(
        ordinary
            .calls()
            .iter()
            .any(|(_, method, _)| *method == agent::METHOD_RESUME),
        "queue mutation uses the ordinary resumable-write path"
    );

    for mode in ["one-shot", "unknown"] {
        let child = Scripted::default()
            .with(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_LIST,
                Ok(json!({"sessions": [{"header": {"id": "c1", "origin": "subagent"}}]})),
            )
            .with(
                session_projections::SERVICE_NAME,
                session_projections::METHOD_STATE_OF,
                Ok(json!({"state": {"mode": mode}})),
            )
            .with(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                Ok(json!({"live": true})),
            );
        assert_eq!(
            code(&run(
                &child,
                "updateQueue",
                &json!({
                    "sessionId": "c1", "itemId": "m1", "action": {"kind": "remove"},
                })
            )),
            "session/agent-busy"
        );
        assert!(
            !child
                .calls()
                .iter()
                .any(|(_, method, _)| *method == agent::METHOD_INBOX_MUTATE),
            "{mode} child queue mutations never reach the child realm"
        );
        assert!(
            !child
                .calls()
                .iter()
                .any(|(_, method, _)| *method == agent::METHOD_RESUME),
            "a child is never resumed through the generic face"
        );
    }
}

#[test]
fn update_queue_rejects_non_text_edits_and_maps_steer_unavailability() {
    let services = Scripted::default();
    assert_eq!(
        code(&run(
            &services,
            "updateQueue",
            &json!({
                "sessionId": "s1",
                "itemId": "m1",
                "action": { "kind": "edit", "content": [{"type": "image", "attachment": {}}] }
            })
        )),
        "session/attachment-invalid"
    );
    let unavailable = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": false })),
        )
        .with(agent::SERVICE_NAME, agent::METHOD_RESUME, Ok(json!({})))
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_INBOX_MUTATE,
            Ok(json!({ "accepted": false, "found": true, "steerUnavailable": true })),
        );
    assert_eq!(
        code(&run(
            &unavailable,
            "updateQueue",
            &json!({ "sessionId": "s1", "itemId": "m1", "action": { "kind": "steer" } })
        )),
        "session/steer-unavailable"
    );
    let steered = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": false })),
        )
        .with(agent::SERVICE_NAME, agent::METHOD_RESUME, Ok(json!({})))
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_INBOX_MUTATE,
            Ok(json!({ "accepted": true, "found": true })),
        );
    assert_eq!(
        value(run(
            &steered,
            "updateQueue",
            &json!({ "sessionId": "s1", "itemId": "m1", "action": { "kind": "steer" } })
        ))["accepted"],
        true
    );
}

#[test]
fn select_model_forwards_set_options_and_reports_unavailable() {
    let services = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": true })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_SET_OPTIONS,
            Ok(json!({})),
        );
    let selected = value(run(
        &services,
        "selectModel",
        &json!({ "sessionId": "s1", "provider": "p", "model": "m", "reasoningEffort": "high" }),
    ));
    assert_eq!(selected["selected"]["provider"], "p");
    assert_eq!(selected["selected"]["reasoningEffort"], "high");

    let missing = Scripted::default()
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": true })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_SET_OPTIONS,
            Err("unknown session".to_owned()),
        );
    assert_eq!(
        code(&run(
            &missing,
            "selectModel",
            &json!({ "sessionId": "s1", "provider": "p", "model": "m" })
        )),
        "session/model-unavailable"
    );
}

#[test]
fn open_workspace_path_requires_a_path_and_reports_no_native_opener() {
    let services = Scripted::default();
    assert_eq!(
        code(&run(&services, "openWorkspacePath", &json!({ "path": "" }))),
        "gateway/bad-request"
    );
    assert_eq!(
        code(&run(
            &services,
            "openWorkspacePath",
            &json!({ "path": "/x" })
        )),
        "gateway/internal"
    );
}

#[test]
fn an_unknown_session_method_is_invocation_unavailable() {
    assert_eq!(
        code(&run(&Scripted::default(), "bogus", &json!({}))),
        "gateway/invocation-unavailable"
    );
}

#[test]
fn initialize_default_model_picks_the_first_routable_model() {
    let services = Scripted::default()
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_PROVIDERS,
            Ok(json!({ "providers": [{ "id": "alpha", "name": "Alpha" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            Ok(json!({ "models": [{ "id": "a-1", "name": "A One" }] })),
        )
        .with(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            Ok(json!({})),
        );
    let selected = value(run(&services, "initializeDefaultModel", &json!({})));
    assert_eq!(selected["selected"]["provider"], "alpha");
    assert_eq!(selected["selected"]["model"], "a-1");

    let none = Scripted::default().with(
        llm::SERVICE_NAME,
        llm::METHOD_LIST_PROVIDERS,
        Ok(json!({ "providers": [] })),
    );
    assert_eq!(
        code(&run(&none, "initializeDefaultModel", &json!({}))),
        "session/provider-models-unavailable"
    );
}

#[test]
fn time_zone_gate_accepts_utc_and_area_location() {
    assert!(super::valid_time_zone("UTC"));
    assert!(super::valid_time_zone("America/New_York"));
    assert!(super::valid_time_zone("Asia/Tokyo"));
    assert!(!super::valid_time_zone(""));
    assert!(!super::valid_time_zone(" UTC"));
    assert!(!super::valid_time_zone("Mars"));
    assert!(!super::valid_time_zone("Mars/"));
    assert!(!super::valid_time_zone("1Mars/Base"));
}

// ---- stream endpoints (W2-c1) ---------------------------------------

/// A cold log with three events (max seq 2).
fn three_event_log() -> Value {
    json!({
        "log": {
            "header": {"id": "s1", "version": 4, "createdAt": 0, "cwd": "/"},
            "events": [
                {"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}},
                {"type": "user/message", "seq": 1, "time": 2, "data": {}, "surfaceOp": "append"},
                {"type": "assistant/message", "seq": 2, "time": 3, "data": {}, "surfaceOp": "append"}
            ]
        }
    })
}

/// Reshapes one legacy `{log: {header, events}}` fixture into the observation
/// shape `session-query#observe` answers (`{source, header, inheritedEventCount,
/// events}`), so the follow/page stubs exercise the live-first read.
fn observation_of(stored: &Value) -> Value {
    let log = stored.get("log").cloned().unwrap_or(Value::Null);
    json!({
        "source": "live",
        "header": log.get("header").cloned().unwrap_or(Value::Null),
        "inheritedEventCount": log.get("inheritedEventCount").cloned().unwrap_or_else(|| json!(0)),
        "events": log.get("events").cloned().unwrap_or_else(|| json!([])),
    })
}

/// Runs one stream endpoint and unwraps the opening frames plus subscription.
fn run_stream(services: &Scripted, method: &str, args: &Value) -> super::StreamOpen {
    let endpoint = format!("session/{method}");
    super::dispatch_stream(
        services,
        super::Call {
            endpoint: &endpoint,
            args,
        },
    )
    .expect("the session namespace owns the endpoint")
    .expect("the stream open succeeds")
}

/// The follow subscription of an open `session.follow` (a non-follow tail is a
/// test bug).
fn follow_of(open: super::StreamOpen) -> crate::descriptors::FollowSubscription {
    match open.tail {
        Some(super::StreamTail::Follow(follow)) => follow,
        other => panic!("expected a follow tail, got {other:?}"),
    }
}

/// The code of a failed stream open.
fn stream_code(services: &Scripted, method: &str, args: &Value) -> String {
    let endpoint = format!("session/{method}");
    match super::dispatch_stream(
        services,
        super::Call {
            endpoint: &endpoint,
            args,
        },
    )
    .expect("the session namespace owns the endpoint")
    {
        Ok(_) => "ok".to_owned(),
        Err(error) => error.code,
    }
}

#[test]
fn follow_answers_a_snapshot_matching_the_page_shape() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(&three_event_log())),
    );
    let open = run_stream(
        &services,
        "follow",
        &json!({ "address": {"kind": "session", "sessionId": "s1"} }),
    );
    assert_eq!(open.frames.len(), 1);
    let snapshot = &open.frames[0];
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["cursor"], 2);
    // The records/hasMore are the same pagination the `page` arm produces at
    // `throughSeq=cursor`.
    let page = value(run(
        &services,
        "page",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "throughSeq": 2 }),
    ));
    assert_eq!(snapshot["records"], page["records"]);
    assert_eq!(snapshot["hasMore"], page["hasMore"]);
    assert_eq!(snapshot["projections"], json!({"asOfSeq": 2, "values": {}}));
    let follow = follow_of(open);
    assert_eq!(follow.session_id, "s1");
    assert_eq!(follow.next_seq, 3);
    assert!(!follow.include_assistant);
}

#[test]
fn an_absent_session_maps_the_observation_not_found_to_session_not_found() {
    // The observation face answers a not-found ERROR (not an empty document);
    // `read_log` must translate that one code back to `Ok(None)` so the page
    // and follow arms keep answering `session/not-found` rather than
    // `gateway/internal`.
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Err("SESSION_QUERY_SESSION_NOT_FOUND: session \"ghost\" not found".to_owned()),
    );
    assert_eq!(
        code(&run(
            &services,
            "page",
            &json!({ "address": {"kind": "session", "sessionId": "ghost"}, "throughSeq": 0 })
        )),
        "session/not-found"
    );
}

#[test]
fn a_transport_failure_still_reports_internal() {
    // Any other observation failure is a real fault and must not be laundered
    // into not-found.
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Err("transport down".to_owned()),
    );
    assert_eq!(
        code(&run(
            &services,
            "page",
            &json!({ "address": {"kind": "session", "sessionId": "s1"}, "throughSeq": 0 })
        )),
        "gateway/internal"
    );
}

#[test]
fn follow_rejects_a_missing_session() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(json!({})),
    );
    let endpoint = "session/follow";
    let args = json!({ "address": {"kind": "session", "sessionId": "ghost"} });
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint,
            args: &args,
        },
    )
    .expect("owned")
    .expect_err("a missing session fails");
    assert_eq!(error.code, "session/not-found");
    assert_eq!(error.details["sessionId"], "ghost");
}

#[test]
fn follow_rejects_a_foreign_subagent_parent() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(&json!({ "log": {
                "header": {"id": "child", "version": 4, "createdAt": 0, "cwd": "/", "origin": "subagent", "parentSession": "parent-a"},
                "events": [{"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}}]
            } }))),
    );
    let endpoint = "session/follow";
    let args = json!({
        "address": {"kind": "subagent", "childSessionId": "child", "parentSessionId": "parent-b"}
    });
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint,
            args: &args,
        },
    )
    .expect("owned")
    .expect_err("a foreign parent fails");
    assert_eq!(error.code, "subagent/unauthorized");
    assert_eq!(error.details["childSessionId"], "child");
}

#[test]
fn a_fork_inherited_descriptor_is_not_the_childs_own() {
    // dsh's second `validateAddress` diagnostic arm: an identity folded from an
    // inherited ancestor descriptor (`seq < inheritedEventCount`) is
    // `unsupported` until the child writes its own.
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(&json!({ "log": {
                    "header": {"id": "child", "version": 4, "createdAt": 0, "cwd": "/",
                               "origin": "subagent", "parentSession": "parent-a"},
                    "inheritedEventCount": 10,
                    "events": [{"type": "turn/start", "seq": 10, "time": 1, "data": {"turn": 1}}]
                } }))),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "mode": "continuable", "label": "ancestor", "seq": 3 } })),
        );
    let args = json!({
        "address": {"kind": "subagent", "childSessionId": "child",
                    "parentSessionId": "parent-a", "mode": "continuable"}
    });
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint: "session/follow",
            args: &args,
        },
    )
    .expect("owned")
    .expect_err("an inherited descriptor does not authorize the child");
    assert_eq!(error.code, "subagent/catalog-diagnostic");
    assert_eq!(error.details["reason"], "unsupported");
}

#[test]
fn a_identity_read_failure_is_not_reported_as_a_corrupt_child() {
    // A wiring fault (the projections relay unreachable) must stay a wiring
    // fault: reporting it as `corrupt` would point the operator at a healthy
    // log forever.
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(&json!({ "log": {
                    "header": {"id": "child", "version": 4, "createdAt": 0, "cwd": "/",
                               "origin": "subagent", "parentSession": "parent-a"},
                    "events": [{"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}}]
                } }))),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Err("the projections relay is unavailable".to_owned()),
        );
    let args = json!({
        "address": {"kind": "subagent", "childSessionId": "child",
                    "parentSessionId": "parent-a", "mode": "continuable"}
    });
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint: "session/follow",
            args: &args,
        },
    )
    .expect("owned")
    .expect_err("a transport failure is not a corrupt child");
    assert_eq!(error.code, "gateway/internal");
    assert!(
        error.message.contains("identity read failed"),
        "the wiring fault survives: {}",
        error.message
    );
}

#[test]
fn a_child_prompt_is_refused_by_the_generic_session_face() {
    // dsh's `resolveAgent` answers `session/agent-busy` for a subagent-owned
    // session before any resume or delivery; the browser continues a child
    // only through `subagents.prompt` (which carries the parent authority).
    let services = Scripted::default().with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        Ok(json!({
            "sessions": [{"header": {"id": "child", "createdAt": 1, "cwd": "/a",
                                     "origin": "subagent", "parentSession": "parent-a"}}]
        })),
    );
    let failure = failure_of(run(
        &services,
        "prompt",
        &json!({ "sessionId": "child", "requestId": "r1", "mode": "queue",
                 "content": [{ "type": "text", "text": "hi" }] }),
    ));
    assert_eq!(failure.error.code, "session/agent-busy");
    assert_eq!(
        failure.error.details["reason"],
        "use subagent delivery for this child session"
    );
}

#[test]
fn a_plain_address_never_names_a_subagent_child() {
    // dsh `validateAddress`: a `session` address on a child is
    // `session/agent-busy` with the routing reason — the child's timeline is
    // read through its durable parent address.
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(&json!({ "log": {
                "header": {"id": "child", "version": 4, "createdAt": 0, "cwd": "/",
                           "origin": "subagent", "parentSession": "parent-a"},
                "events": [{"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}}]
            } }))),
    );
    let args = json!({ "address": {"kind": "session", "sessionId": "child"} });
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint: "session/follow",
            args: &args,
        },
    )
    .expect("owned")
    .expect_err("a plain child address fails");
    assert_eq!(error.code, "session/agent-busy");
    assert_eq!(
        error.details["reason"],
        "use subagent delivery for this child session"
    );
}

#[test]
fn a_subagent_address_rejects_a_mode_the_descriptor_does_not_carry() {
    // dsh `validateAddress`: the address mode must match the folded
    // descriptor identity unless the caller states `unknown`.
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(&json!({ "log": {
                    "header": {"id": "child", "version": 4, "createdAt": 0, "cwd": "/",
                               "origin": "subagent", "parentSession": "parent-a"},
                    "events": [{"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}}]
                } }))),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "mode": "continuable", "label": "worker", "seq": 2 } })),
        );
    let mismatch = json!({
        "address": {"kind": "subagent", "childSessionId": "child",
                    "parentSessionId": "parent-a", "mode": "one-shot"}
    });
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint: "session/follow",
            args: &mismatch,
        },
    )
    .expect("owned")
    .expect_err("a mode mismatch fails");
    assert_eq!(error.code, "subagent/unauthorized");

    // The stated `unknown` never disagrees, so the read proceeds.
    let unknown = json!({
        "address": {"kind": "subagent", "childSessionId": "child",
                    "parentSessionId": "parent-a", "mode": "unknown"}
    });
    super::dispatch_stream(
        &services,
        super::Call {
            endpoint: "session/follow",
            args: &unknown,
        },
    )
    .expect("owned")
    .expect("the unknown mode reads through");
}

#[test]
fn a_subagent_address_without_a_descriptor_answers_the_catalog_diagnostic() {
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(&json!({ "log": {
                    "header": {"id": "child", "version": 4, "createdAt": 0, "cwd": "/",
                               "origin": "subagent", "parentSession": "parent-a"},
                    "events": [{"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}}]
                } }))),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": null })),
        );
    let args = json!({
        "address": {"kind": "subagent", "childSessionId": "child",
                    "parentSessionId": "parent-a", "mode": "continuable"}
    });
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint: "session/follow",
            args: &args,
        },
    )
    .expect("owned")
    .expect_err("a null descriptor fails");
    assert_eq!(error.code, "subagent/catalog-diagnostic");
    assert_eq!(error.details["reason"], "corrupt");
}

#[test]
fn follow_omits_the_assistant_stream_baseline_unless_requested() {
    // The adapter never emits the assistant baseline itself (the gateway folds it);
    // it only reports the opt-in on the subscription so the gateway knows to
    // forward assistant frames.
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(&three_event_log())),
    );
    let default = run_stream(
        &services,
        "follow",
        &json!({ "address": {"kind": "session", "sessionId": "s1"} }),
    );
    assert!(
        default.frames[0].get("assistantStream").is_none(),
        "no assistant baseline without opt-in"
    );
    assert!(!follow_of(default).include_assistant);
    let opt_in = run_stream(
        &services,
        "follow",
        &json!({
            "address": {"kind": "session", "sessionId": "s1"},
            "assistantStream": true
        }),
    );
    assert!(follow_of(opt_in).include_assistant);
}

#[test]
fn follow_rejects_an_invalid_history_window() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(&three_event_log())),
    );
    assert_eq!(
        stream_code(
            &services,
            "follow",
            &json!({
                "address": {"kind": "session", "sessionId": "s1"},
                "maxMessages": 0
            })
        ),
        "gateway/bad-request"
    );
    assert_eq!(
        stream_code(
            &services,
            "follow",
            &json!({
                "address": {"kind": "session", "sessionId": "s1"},
                "maxMessages": 2,
                "turnWindow": {"minMessages": 5, "minTurns": 1}
            })
        ),
        "gateway/bad-request"
    );
    // The window is validated before the log is read: no observation was issued.
    let reads = services
        .calls()
        .iter()
        .filter(|(service, method, _)| {
            service == session_query::SERVICE_NAME && *method == session_query::METHOD_OBSERVE
        })
        .count();
    assert_eq!(reads, 0, "a rejected window never reads the log");
}

#[test]
fn a_stream_method_is_not_answered_by_the_unary_dispatch() {
    // `follow` reached through the unary dispatch answers signature-invalid, and
    // an unknown stream method answers invocation-unavailable.
    let services = Scripted::default();
    assert_eq!(
        code(&run(&services, "follow", &json!({ "address": {} }))),
        "gateway/signature-invalid"
    );
    let args = json!({});
    let endpoint = "session/bogus";
    let error = super::dispatch_stream(
        &services,
        super::Call {
            endpoint,
            args: &args,
        },
    )
    .expect("owned namespace")
    .expect_err("unknown stream method");
    assert_eq!(error.code, "gateway/invocation-unavailable");
}

// ---- W2-c2: session.control + session.attachment -----------------------

/// The baseline block map of an opened control stream (panics unless the open
/// carries exactly one baseline frame and a control tail).
fn control_baseline(open: &super::StreamOpen) -> Value {
    assert!(
        matches!(open.tail, Some(super::StreamTail::Control)),
        "control opens a host-wide control tail"
    );
    assert_eq!(open.frames.len(), 1, "exactly one baseline frame");
    let baseline = &open.frames[0];
    assert_eq!(baseline["type"], "baseline");
    baseline["value"]["projections"].clone()
}

#[test]
fn control_opens_with_a_baseline_of_every_live_session() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    {"header": {"id": "s1"}},
                    {"header": {"id": "s2"}},
                ]
            })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "s1": true, "s2": true } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Ok(json!({"rows": {"plan": {"ver": 1, "seq": 4, "val": {
                "active": false, "wanted": null, "running": null,
                "activeAtLastHeader": false,
            }}}})),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            Ok(json!({"values": {"plan": {"active": false, "pending": false}}, "asOfSeq": 4})),
        );
    let blocks = control_baseline(&run_stream(&services, "control", &json!({})));
    let blocks = blocks.as_object().expect("projections is an object");
    assert_eq!(blocks.len(), 2, "every live session gets a block");
    // The baseline carries the registry's wire values verbatim (the view ran
    // on the owner side); the gateway/adapter never crop again.
    assert_eq!(
        blocks["s1"],
        json!({"asOfSeq": 4, "values": {"plan": {"active": false, "pending": false}}})
    );
    assert_eq!(
        blocks["s2"],
        json!({"asOfSeq": 4, "values": {"plan": {"active": false, "pending": false}}})
    );
}

#[test]
fn control_skips_a_stored_session_without_checkpointing_it() {
    // The boot stall: a STORED session's block must NOT come from a
    // checkpoint (which materializes by cold-reading its whole log). The
    // control baseline covers live sessions only (dsh `control.ts::baseline`
    // walks the live store); a stored row is skipped and its checkpoint is
    // never called.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({
                "sessions": [
                    {"header": {"id": "stored"}},
                ]
            })),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "stored": false } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Ok(json!({"rows": {}})),
        );
    let blocks = control_baseline(&run_stream(&services, "control", &json!({})));
    assert_eq!(blocks, json!({}), "a stored session is not in the baseline");
    let calls = services.calls();
    assert!(
        !calls.iter().any(|(service, method, _)| {
            service == session_projections::SERVICE_NAME
                && *method == session_projections::METHOD_CHECKPOINT
        }),
        "a stored session's checkpoint is never called (no log decode)"
    );
}

#[test]
fn control_baseline_is_present_even_with_no_sessions() {
    let services = Scripted::default().with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        Ok(json!({"sessions": []})),
    );
    let blocks = control_baseline(&run_stream(&services, "control", &json!({})));
    assert_eq!(blocks, json!({}), "the baseline frame is not omitted");
}

#[test]
fn a_live_session_without_projections_gets_an_empty_block() {
    // A present live session whose checkpoint is empty still yields a block key.
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({"sessions": [{"header": {"id": "s1"}}]})),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "s1": true } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Ok(json!({"rows": {}})),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            Ok(json!({"values": {}, "asOfSeq": 0})),
        );
    let blocks = control_baseline(&run_stream(&services, "control", &json!({})));
    assert_eq!(blocks["s1"], json!({"asOfSeq": 0, "values": {}}));
}

#[test]
fn a_live_subagent_child_is_also_a_control_session() {
    let services = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            Ok(json!({"sessions": [
                {"header": {"id": "s1"}},
                {"header": {"id": "child", "origin": "subagent", "parentSession": "s1"}},
            ]})),
        )
        .with(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE_SET,
            Ok(json!({ "live": { "s1": true, "child": true } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            Ok(json!({"rows": {}})),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            Ok(json!({"values": {}, "asOfSeq": 0})),
        );
    let blocks = control_baseline(&run_stream(&services, "control", &json!({})));
    // dsh `control.baseline` walks all live sessions (including subagent children),
    // so a later broadcast about `child` has a matching baseline block.
    assert!(
        blocks.get("child").is_some(),
        "a live subagent child still gets a baseline block"
    );
    assert!(blocks.get("s1").is_some());
}

#[test]
fn control_refuses_the_unary_seat() {
    let services = Scripted::default();
    let error = super::dispatch(
        &services,
        None,
        super::Call {
            endpoint: "session/control",
            args: &json!({}),
        },
    )
    .expect("owned namespace");
    let error = failure_of(error);
    assert_eq!(error.error.code, "gateway/signature-invalid");
}

/// One log event carrying an image content block for `attachment_id`.
fn image_event(attachment_id: &str) -> Value {
    json!({
        "type": "user/message",
        "seq": 0,
        "data": { "content": [{
            "type": "image",
            "attachment": {"attachmentId": attachment_id, "mediaType": "image/png"}
        }]}
    })
}

fn log_with(events: &[Value]) -> Value {
    json!({"header": {"id": "s1"}, "inheritedEventCount": 0, "events": events})
}

#[test]
fn attachment_reads_an_image_the_log_references() {
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(
                &json!({ "log": log_with(&[image_event("att-1")]) }),
            )),
        )
        .with(
            attachments::SERVICE_NAME,
            attachments::METHOD_READ_IMAGE,
            Ok(json!({
                "ref": {"attachmentId": "att-1", "mediaType": "image/png"},
                "data": "aGVsbG8="
            })),
        );
    let value = value(run(
        &services,
        "attachment",
        &json!({"sessionId": "s1", "attachmentId": "att-1"}),
    ));
    assert_eq!(value["data"], "aGVsbG8=");
    assert_eq!(value["attachment"]["attachmentId"], "att-1");
}

#[test]
fn attachment_finds_an_image_nested_in_a_tool_result() {
    // A tool-produced image lives at `data.message.content`; the reference scan
    // must look there (dsh `imageInEvent` for `tool/result`), not only at
    // `data.content`.
    let tool_result = json!({
        "type": "tool/result",
        "seq": 1,
        "data": { "message": { "content": [{
            "type": "image",
            "attachment": {"attachmentId": "att-9", "mediaType": "image/png"}
        }]}}
    });
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(&json!({ "log": log_with(&[tool_result]) }))),
        )
        .with(
            attachments::SERVICE_NAME,
            attachments::METHOD_READ_IMAGE,
            Ok(json!({"ref": {"attachmentId": "att-9"}, "data": "aGk="})),
        );
    let value = value(run(
        &services,
        "attachment",
        &json!({"sessionId": "s1", "attachmentId": "att-9"}),
    ));
    assert_eq!(value["data"], "aGk=");
}

#[test]
fn attachment_rejects_an_unreferenced_id() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(
            &json!({ "log": log_with(&[image_event("att-1")]) }),
        )),
    );
    let error = failure_of(run(
        &services,
        "attachment",
        &json!({"sessionId": "s1", "attachmentId": "att-2"}),
    ));
    assert_eq!(error.error.code, "session/attachment-invalid");
    assert_eq!(error.error.details["reason"], "ATTACHMENT_NOT_REFERENCED");
}

#[test]
fn attachment_reports_a_missing_session() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(json!({})),
    );
    let error = failure_of(run(
        &services,
        "attachment",
        &json!({"sessionId": "ghost", "attachmentId": "att-1"}),
    ));
    assert_eq!(error.error.code, "session/not-found");
    assert_eq!(error.error.details["sessionId"], "ghost");
}

#[test]
fn attachment_maps_a_log_read_failure_to_internal() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Err("transport down".to_owned()),
    );
    let error = failure_of(run(
        &services,
        "attachment",
        &json!({"sessionId": "s1", "attachmentId": "att-1"}),
    ));
    assert_eq!(error.error.code, "gateway/internal");
    assert!(
        error
            .error
            .message
            .contains("attachment authorization unavailable for session"),
        "got {}",
        error.error.message
    );
}

#[test]
fn attachment_maps_an_attachment_error_to_invalid() {
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(&json!({ "log": log_with(&[image_event("att-1")]) }))),
        )
        .with(
            attachments::SERVICE_NAME,
            attachments::METHOD_READ_IMAGE,
            // The read face's real failure body (fr-attachment `attachmentError`).
            Err(r#"{"attachmentError":{"code":"ATTACHMENT_DIGEST_MISMATCH","message":"digest mismatch"}}"#.to_owned()),
        );
    let error = failure_of(run(
        &services,
        "attachment",
        &json!({"sessionId": "s1", "attachmentId": "att-1"}),
    ));
    assert_eq!(error.error.code, "session/attachment-invalid");
    assert_eq!(error.error.details["reason"], "ATTACHMENT_DIGEST_MISMATCH");
}

#[test]
fn attachment_maps_an_unknown_read_failure_to_internal_without_paths() {
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(
                &json!({ "log": log_with(&[image_event("att-1")]) }),
            )),
        )
        .with(
            attachments::SERVICE_NAME,
            attachments::METHOD_READ_IMAGE,
            Err("attachment store exploded at /secret/host/path".to_owned()),
        );
    let error = failure_of(run(
        &services,
        "attachment",
        &json!({"sessionId": "s1", "attachmentId": "att-1"}),
    ));
    assert_eq!(error.error.code, "gateway/internal");
    assert_eq!(error.error.message, "Unable to read image attachment.");
    assert!(
        !error.error.message.contains("/secret"),
        "no host path is echoed"
    );
}

#[test]
fn attachment_has_no_write_side_effects() {
    let services = Scripted::default()
        .with(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            Ok(observation_of(
                &json!({ "log": log_with(&[image_event("att-1")]) }),
            )),
        )
        .with(
            attachments::SERVICE_NAME,
            attachments::METHOD_READ_IMAGE,
            Ok(json!({"ref": {"attachmentId": "att-1"}, "data": "aGk="})),
        );
    value(run(
        &services,
        "attachment",
        &json!({"sessionId": "s1", "attachmentId": "att-1"}),
    ));
    let calls = services.calls();
    let services_seen: Vec<&str> = calls
        .iter()
        .map(|(service, _, _)| service.as_str())
        .collect();
    assert!(
        services_seen.iter().all(|service| {
            *service == session_query::SERVICE_NAME || *service == attachments::SERVICE_NAME
        }),
        "only the read faces are touched: {services_seen:?}"
    );
    // The observation face is a live-first read, never a persistence append.
    let query_methods: Vec<u32> = calls
        .iter()
        .filter(|(service, _, _)| service == session_query::SERVICE_NAME)
        .map(|(_, method, _)| *method)
        .collect();
    assert_eq!(query_methods, vec![session_query::METHOD_OBSERVE]);
}

/// The follow snapshot must come from the live-first observation face, not the
/// persistence cold read: the cold read serves lagging disk batches and
/// synthesizes open-turn closers, so a snapshot taken from it hands the gateway
/// a cursor the next live event then skips past (the
/// `session event stream skipped seq N` failure the browser lane hit).
#[test]
fn follow_reads_the_live_first_observation_not_the_cold_read() {
    let services = Scripted::default().with(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        Ok(observation_of(&three_event_log())),
    );
    let open = run_stream(
        &services,
        "follow",
        &json!({ "address": {"kind": "session", "sessionId": "s1"} }),
    );
    assert_eq!(open.frames[0]["cursor"], 2);
    let calls = services.calls();
    assert!(
        calls.iter().any(
            |(service, method, _)| *service == session_query::SERVICE_NAME
                && *method == session_query::METHOD_OBSERVE
        ),
        "the follow snapshot rides the observation face: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(service, _, _)| *service == session_persistence::SERVICE_NAME),
        "the cold read is never consulted: {calls:?}"
    );
}

// ---- W3-b composeAgent 链（create 带 preset 的 resolve/conflict）----

#[test]
fn create_resolves_the_preset_and_stamps_the_meta() {
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Ok(json!({"agentPreset": "minimal", "content": "plugins: []"})),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-new" })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Ok(json!({})),
        );
    let created = value(run(
        &services,
        "create",
        &json!({ "cwd": "/work", "agentPreset": "minimal" }),
    ));
    assert_eq!(created["agentPreset"], "minimal");
    let (_, _, payload) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create forwarded");
    assert_eq!(payload["meta"]["agentPreset"], "minimal");
    // The resolve face ran before the create.
    let preset_calls: Vec<_> = services
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            service == agent_presets::SERVICE_NAME && *method == agent_presets::METHOD_READ_DOCUMENT
        })
        .collect();
    assert_eq!(preset_calls.len(), 1);
    assert_eq!(preset_calls[0].2, json!({"agentPreset": "minimal"}));
}

#[test]
fn an_unknown_create_preset_refuses_without_creating() {
    let services = Scripted::default().with(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_READ_DOCUMENT,
        Err("{\"error\":{\"code\":\"agent-preset/not-found\",\"message\":\"Unknown agent preset: no-such\",\"details\":{\"agentPreset\":\"no-such\",\"available\":[]}}}".to_owned()),
    );
    let failure = failure_of(run(
        &services,
        "create",
        &json!({ "cwd": "/work", "agentPreset": "no-such" }),
    ));
    assert_eq!(failure.error.code, "agent-preset/not-found");
    assert_eq!(failure.error.message, "Unknown agent preset: no-such");
    // The create never ran (the resolve precedes it).
    assert!(
        !services
            .calls()
            .iter()
            .any(|(service, method, _)| service == agent::SERVICE_NAME
                && *method == agent::METHOD_CREATE),
        "no create without a resolved preset"
    );
}

#[test]
fn reusing_a_started_session_with_a_named_preset_conflicts() {
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Ok(json!({"agentPreset": "ptc", "content": "plugins: []"})),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({"state": {"openTurnStartSeq": 4, "lastTurn": 1}})),
        );
    let failure = failure_of(run(
        &services,
        "create",
        &json!({ "sessionId": "session-started", "cwd": "/work", "agentPreset": "ptc" }),
    ));
    assert_eq!(failure.error.code, "agent-preset/conflict");
    assert_eq!(
        failure.error.message,
        "the deployment composes no agent preset roster, so session \"session-started\" cannot run preset \"ptc\""
    );
    assert_eq!(
        failure.error.details,
        json!({"sessionId": "session-started", "requestedPreset": "ptc"})
    );
    // The create never ran.
    assert!(
        !services
            .calls()
            .iter()
            .any(|(service, method, _)| service == agent::SERVICE_NAME
                && *method == agent::METHOD_CREATE),
        "no create past the conflict"
    );
}

#[test]
fn create_without_a_preset_resolves_the_roster_default() {
    // The dsh composeAgent(undefined) arm: the roster's isDefault stamp
    // resolves, and the created session runs the deployment default.
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_ROSTER,
            Ok(json!({"presets": [
                {"id": "ptc", "isDefault": false},
                {"id": "standard", "isDefault": true}
            ]})),
        )
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Ok(json!({"agentPreset": "standard", "content": "plugins: []"})),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-new" })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Ok(json!({})),
        );
    let created = value(run(&services, "create", &json!({ "cwd": "/work" })));
    assert_eq!(created["agentPreset"], "standard");
    let resolve_calls: Vec<_> = services
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            service == agent_presets::SERVICE_NAME && *method == agent_presets::METHOD_READ_DOCUMENT
        })
        .collect();
    assert_eq!(resolve_calls.len(), 1);
    assert_eq!(resolve_calls[0].2, json!({"agentPreset": "standard"}));
    let (_, _, payload) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        })
        .expect("create forwarded");
    assert_eq!(payload["meta"]["agentPreset"], "standard");
    // The durable selection record rides the create (the dsh
    // `agent.ts:537` append): the agentPreset projection advances from
    // it, so the driver mount and the header chip both resolve the
    // session's preset.
    let (service, method, append) = services
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == session_persistence::SERVICE_NAME
                && *method == session_persistence::METHOD_SESSION_APPEND
        })
        .expect("selection record appended");
    assert_eq!(service, session_persistence::SERVICE_NAME);
    assert_eq!(method, session_persistence::METHOD_SESSION_APPEND);
    assert_eq!(append["id"], "session-new");
    assert_eq!(append["type"], "agent-preset/selected");
    assert_eq!(append["data"]["agentPreset"], "standard");
}

#[test]
fn create_with_an_empty_roster_stays_plain_native() {
    // The dsh `presets === undefined` arm: zero declared groups answer
    // no default, so the session composes no preset head.
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_ROSTER,
            Ok(json!({"presets": []})),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-new" })),
        );
    let created = value(run(&services, "create", &json!({ "cwd": "/work" })));
    assert!(
        created.get("agentPreset").is_none(),
        "no preset head without a default: {created}"
    );
    assert!(
        !services.calls().iter().any(
            |(service, method, _)| service == agent_presets::SERVICE_NAME
                && *method == agent_presets::METHOD_READ_DOCUMENT
        ),
        "no resolve without a default"
    );
    assert!(
        !services.calls().iter().any(|(service, method, _)| service
            == session_persistence::SERVICE_NAME
            && *method == session_persistence::METHOD_SESSION_APPEND),
        "no selection record without a preset"
    );
}

#[test]
fn a_roster_with_no_default_stamp_refuses_the_presetless_create() {
    // A selected-default (or registry default id) that left the
    // declarations: the roster is non-empty but stamps no default. The
    // dsh `resolve(undefined)` throws not-found here — a silent
    // plain-native downgrade would strip the composition from every
    // new session with no operator signal.
    let services = Scripted::default().with(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_ROSTER,
        Ok(json!({"presets": [{"id": "standard", "isDefault": false}]})),
    );
    let failure = failure_of(run(&services, "create", &json!({ "cwd": "/work" })));
    assert_eq!(failure.error.code, "agent-preset/not-found");
    assert_eq!(
        failure.error.message,
        "the deployment composes no default agent preset"
    );
    assert_eq!(failure.error.details, json!({ "available": ["standard"] }));
    assert!(
        !services
            .calls()
            .iter()
            .any(|(service, method, _)| service == agent::SERVICE_NAME
                && *method == agent::METHOD_CREATE),
        "no create past the refused default"
    );
}

#[test]
fn create_with_an_unreadable_roster_degrades_to_plain_native() {
    // The transport-failure judgment: the registry being unreachable
    // never fabricates a preset — the session composes plain native.
    // The degradation prints a stderr line (the repair-surface
    // judgment: an operator debugging why every session lost its
    // default composition has a line to find).
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_ROSTER,
            Err("registry transport failure".to_owned()),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-new" })),
        );
    let created = value(run(&services, "create", &json!({ "cwd": "/work" })));
    assert!(created.get("agentPreset").is_none());
    assert!(
        services
            .calls()
            .iter()
            .any(|(service, method, _)| service == agent::SERVICE_NAME
                && *method == agent::METHOD_CREATE),
        "the create still ran"
    );
}

#[test]
fn a_broken_default_preset_refuses_the_presetless_create() {
    // The named arm's refusal verbatim: a default the assembly no
    // longer activates (a selected-default left the roster) refuses
    // like an explicitly named unknown id (the dsh resolve throw).
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_ROSTER,
            Ok(json!({"presets": [{"id": "standard", "isDefault": true}]})),
        )
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Err("{\"error\":{\"code\":\"agent-preset/not-found\",\"message\":\"Unknown agent preset: standard\",\"details\":{\"agentPreset\":\"standard\",\"available\":[]}}}".to_owned()),
        );
    let failure = failure_of(run(&services, "create", &json!({ "cwd": "/work" })));
    assert_eq!(failure.error.code, "agent-preset/not-found");
    assert!(
        !services
            .calls()
            .iter()
            .any(|(service, method, _)| service == agent::SERVICE_NAME
                && *method == agent::METHOD_CREATE),
        "no create past the refused default"
    );
}

#[test]
fn a_failing_selection_append_refuses_the_create_reply() {
    // The metadata-lie gate: a create whose selection record cannot be
    // committed must not answer success — the header and reply would
    // claim a preset the projection can never resolve.
    let services = Scripted::default()
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_ROSTER,
            Ok(json!({"presets": [{"id": "standard", "isDefault": true}]})),
        )
        .with(
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_READ_DOCUMENT,
            Ok(json!({"agentPreset": "standard", "content": "plugins: []"})),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE,
            Ok(json!({ "sessionId": "session-new" })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Err("append failed".to_owned()),
        );
    let failure = failure_of(run(&services, "create", &json!({ "cwd": "/work" })));
    assert_eq!(failure.error.code, "gateway/internal");
    assert!(
        failure.error.message.contains("session preset selection"),
        "{failure:?}"
    );
}
