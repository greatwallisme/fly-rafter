use super::{
    Cursor, after_cursor, decode_cursor, encode_cursor, initial_selection, same_directory,
};
use crate::model_control::{Selection, model_value};
use serde_json::json;

#[test]
fn cursors_round_trip_canonically_and_refuse_tampering() {
    let cursor = Cursor {
        created_at: 1_700_000_000_000,
        session_id: "session-1".to_owned(),
    };
    let encoded = encode_cursor(&cursor);
    assert!(!encoded.contains('='), "base64url is unpadded");
    assert_eq!(decode_cursor(&encoded).expect("decode"), cursor);
    let mut tampered = encoded;
    tampered.push('A');
    decode_cursor(&tampered).expect_err("tampered cursor");
    decode_cursor("bad+char").expect_err("bad alphabet");
    decode_cursor("").expect_err("empty cursor");
}

#[test]
fn cursor_order_is_newest_first_with_byte_tiebreak() {
    let cursor = Cursor {
        created_at: 10,
        session_id: "b".to_owned(),
    };
    let older = super::ListEntry {
        session_id: "z".to_owned(),
        cwd: "/w".to_owned(),
        created_at: 9,
    };
    let newer = super::ListEntry {
        session_id: "a".to_owned(),
        cwd: "/w".to_owned(),
        created_at: 11,
    };
    let same_time_after = super::ListEntry {
        session_id: "c".to_owned(),
        cwd: "/w".to_owned(),
        created_at: 10,
    };
    let same_time_before = super::ListEntry {
        session_id: "a".to_owned(),
        cwd: "/w".to_owned(),
        created_at: 10,
    };
    assert!(after_cursor(&older, &cursor));
    assert!(!after_cursor(&newer, &cursor));
    assert!(after_cursor(&same_time_after, &cursor));
    assert!(!after_cursor(&same_time_before, &cursor));
}

#[test]
fn directories_compare_physically_then_lexically() {
    let temp = std::env::temp_dir();
    let path = temp.to_string_lossy().into_owned();
    assert!(same_directory(Some(&path), &path));
    assert!(!same_directory(None, &path));
    assert!(same_directory(Some("/work/a/../a"), "/work/a"));
    assert!(!same_directory(Some("/work/a"), "/work/b"));
}

#[test]
fn initial_selection_requires_both_route_halves() {
    assert_eq!(initial_selection(None, None), None);
    assert_eq!(initial_selection(Some("p"), None), None);
    assert_eq!(initial_selection(None, Some("m")), None);
    assert_eq!(
        initial_selection(Some("p"), Some("m")),
        Some(Selection {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            reasoning_effort: None,
        })
    );
}

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::engine::{Connection, LineWriter, RecordingWriter};
use crate::link::ScriptedLink;
use fr_wire::acp::Id;
use fr_wire::services::{agent, fs, llm, mcp, session_persistence, session_projections, subagents};
use serde_json::Value;

/// One scripted host for the server handlers: workspace resolution,
/// creation, flush, listing, the recorded model selection, resume,
/// mounts, and the live probe.
fn host_link(rows: serde_json::Value, model_state: serde_json::Value) -> Arc<ScriptedLink> {
    let state = Arc::new(std::sync::Mutex::new(if model_state.is_null() {
        json!({ "lastUsed": null, "pending": null })
    } else {
        model_state
    }));
    ScriptedLink::new(move |service, method, payload| match (service, method) {
        (fs::SERVICE_NAME, fs::METHOD_RESOLVE) => Ok(json!({
            "target": {
                "target_key": payload["path"],
                "display_path": payload["path"]
            }
        })),
        (fs::SERVICE_NAME, fs::METHOD_PROCESS_PATH) => Ok(json!({
            "path": payload["target"]["target_key"]
        })),
        (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => {
            let current = crate::sync::lock(&state).clone();
            Ok(json!({ "state": current }))
        }
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_APPEND) => {
            if payload["type"].as_str() == Some("model/selection") {
                let mut current = crate::sync::lock(&state);
                current["pending"] = payload["data"].clone();
            }
            Ok(json!({}))
        }
        (
            agent::SERVICE_NAME,
            agent::METHOD_CREATE
            | agent::METHOD_RESUME
            | agent::METHOD_DISPOSE
            | agent::METHOD_CANCEL
            | agent::METHOD_SET_OPTIONS,
        )
        | (mcp::SERVICE_NAME, mcp::METHOD_MOUNT | mcp::METHOD_UNMOUNT)
        | (subagents::SERVICE_NAME, subagents::METHOD_DRAIN_DESCENDANTS) => Ok(json!({})),
        (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({ "live": false })),
        (agent::SERVICE_NAME, agent::METHOD_LIVE_SET) => {
            // Every asked id is dead: the batch arm answers the same
            // shape the single probe's "not live" does.
            let live = payload
                .get("sessionIds")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(|id| (id.to_owned(), Value::Bool(false)))
                        .collect::<serde_json::Map<String, Value>>()
                })
                .unwrap_or_default();
            Ok(json!({ "live": live }))
        }
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_FLUSH) => {
            Ok(json!({ "participated": true }))
        }
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_READ) => {
            Ok(json!({ "events": [] }))
        }
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_PERSISTED_LIST) => {
            Ok(json!({ "sessions": rows }))
        }
        (subagents::SERVICE_NAME, subagents::METHOD_WAIT_FOR_CHILDREN) => {
            Ok(json!({ "progressing": false }))
        }
        (llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS) => Ok(json!({
            "providers": [{ "id": "alpha", "name": "Alpha" }]
        })),
        (llm::SERVICE_NAME, llm::METHOD_LIST_MODELS) => Ok(json!({
            "models": [{ "id": "a-1", "name": "A One" }]
        })),
        (llm::SERVICE_NAME, llm::METHOD_RESOLVE_MODEL_INFO) => Ok(json!({
            "provider": payload["provider"],
            "id": payload["model"],
            "name": "A One",
            "inputModalities": ["text"],
            "reasoning": { "efforts": [{ "id": "low", "name": "Low" }] }
        })),
        _ => Err(format!("unscripted {service}/{method}")),
    })
}

/// One server over a scripted host and a recording writer.
fn server_at(
    link: Arc<ScriptedLink>,
    config: &Config,
) -> (Arc<super::Server>, Arc<RecordingWriter>) {
    let writer = RecordingWriter::new();
    let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
    let connection = Arc::new(Connection::new(line_writer));
    let service: Arc<dyn crate::link::Link> = link;
    (super::Server::new(service, connection, config), writer)
}

/// The default server (no deployment route, declared page size).
fn server_with(link: Arc<ScriptedLink>) -> (Arc<super::Server>, Arc<RecordingWriter>) {
    server_at(link, &Config::default())
}

#[test]
fn new_session_publishes_with_the_complete_config_options() {
    let (server, _writer) = server_with(host_link(json!([]), json!(null)));
    let result = server
        .new_session(&json!({ "cwd": "/", "mcpServers": [] }))
        .expect("the session publishes");
    let session_id = result["sessionId"].as_str().expect("the session id");
    assert_eq!(result["configOptions"], json!([]));
    assert!(
        server.session(session_id).is_some(),
        "the created session is retained"
    );
    assert_eq!(server.state.lock().expect("state lock").sessions.len(), 1);
    server.shutdown();
}

#[test]
fn new_session_records_the_canonical_workspace_directory() {
    let created = Arc::new(std::sync::Mutex::new(Value::Null));
    let recorder = Arc::clone(&created);
    let link = ScriptedLink::new(move |service, method, payload| match (service, method) {
        (fs::SERVICE_NAME, fs::METHOD_RESOLVE) => {
            assert_eq!(payload["path"], json!("/requested/workspace"));
            Ok(json!({
                "target": {
                    "target_key": "/canonical/workspace",
                    "display_path": "/requested/workspace"
                }
            }))
        }
        (fs::SERVICE_NAME, fs::METHOD_PROCESS_PATH) => {
            assert_eq!(
                payload["target"]["target_key"],
                json!("/canonical/workspace")
            );
            Ok(json!({ "path": "/canonical/workspace" }))
        }
        (agent::SERVICE_NAME, agent::METHOD_CREATE) => {
            *crate::sync::lock(&recorder) = payload.clone();
            Ok(json!({}))
        }
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_FLUSH) => {
            Ok(json!({ "participated": true }))
        }
        (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => Ok(json!({})),
        _ => Err(format!("unscripted {service}/{method}")),
    });
    let (server, _writer) = server_with(link);
    let result = server
        .new_session(&json!({ "cwd": "/requested/workspace", "mcpServers": [] }))
        .expect("the session publishes");
    let payload = crate::sync::lock(&created).clone();
    assert_eq!(payload["sessionId"], result["sessionId"]);
    assert_eq!(payload["cwd"], json!("/canonical/workspace"));
    assert_eq!(payload["meta"]["cwd"], json!("/canonical/workspace"));
    server.shutdown();
}

/// `fs` is optional (descriptor `optional`, ABI v11): without a provider
/// the session/new header keeps the requested cwd spelling (dsh
/// `fs === undefined ? options.cwd : ...`).
#[test]
fn new_session_keeps_the_requested_cwd_when_fs_is_absent() {
    let created = Arc::new(std::sync::Mutex::new(Value::Null));
    let recorder = Arc::clone(&created);
    let link = ScriptedLink::new(move |service, method, payload| {
        match (service, method) {
        (fs::SERVICE_NAME, _) => Err(
            "require fs.0 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"fs\\\" in inactive context\"}"
                .to_owned(),
        ),
        (agent::SERVICE_NAME, agent::METHOD_CREATE) => {
            *crate::sync::lock(&recorder) = payload.clone();
            Ok(json!({}))
        }
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_FLUSH) => {
            Ok(json!({ "participated": true }))
        }
        (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => Ok(json!({})),
        _ => Err(format!("unscripted {service}/{method}")),
    }
    });
    let (server, _writer) = server_with(link);
    let result = server
        .new_session(&json!({ "cwd": "/requested/workspace", "mcpServers": [] }))
        .expect("the session publishes without fs");
    let payload = crate::sync::lock(&created).clone();
    assert_eq!(payload["sessionId"], result["sessionId"]);
    assert_eq!(payload["cwd"], json!("/requested/workspace"));
    assert_eq!(payload["meta"]["cwd"], json!("/requested/workspace"));
    server.shutdown();
}

/// A provider that withdraws between resolve and process-path fails loud
/// instead of silently recording the unresolved spelling.
#[test]
fn new_session_fails_loud_when_fs_disappears_before_process_path() {
    let created = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&created);
    let link = ScriptedLink::new(move |service, method, payload| {
        match (service, method) {
        (fs::SERVICE_NAME, fs::METHOD_RESOLVE) => Ok(json!({
            "target": {
                "target_key": "/canonical/workspace",
                "display_path": payload["path"]
            }
        })),
        (fs::SERVICE_NAME, fs::METHOD_PROCESS_PATH) => Err(
            "require fs.1 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"fs\\\" in inactive context\"}"
                .to_owned(),
        ),
        (agent::SERVICE_NAME, agent::METHOD_CREATE) => {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(json!({}))
        }
        _ => Err(format!("unscripted {service}/{method}")),
    }
    });
    let (server, _writer) = server_with(link);
    let error = server
        .new_session(&json!({ "cwd": "/requested/workspace", "mcpServers": [] }))
        .expect_err("the withdrawn fs fails the canonicalization");
    assert!(
        error.message.contains("workspace process-path failed")
            && error.message.contains("inactive_dependency"),
        "{error:?}"
    );
    assert_eq!(
        created.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no Agent is created after the fs failure"
    );
    server.shutdown();
}

#[test]
fn new_session_reports_the_fs_error_body() {
    let link = ScriptedLink::new(move |service, method, _payload| match (service, method) {
        (fs::SERVICE_NAME, fs::METHOD_RESOLVE) => Ok(json!({
            "error": {
                "code": "FS_NOT_FOUND",
                "message": "cannot resolve \"/etc/passwd/x\": a parent path segment is not a directory",
                "name": "FsError"
            }
        })),
        _ => Err(format!("unscripted {service}/{method}")),
    });
    let (server, _writer) = server_with(link);
    let error = server
        .new_session(&json!({ "cwd": "/etc/passwd/x", "mcpServers": [] }))
        .expect_err("the fs refusal is surfaced");
    assert!(
        error.message.contains("FS_NOT_FOUND")
            && error
                .message
                .contains("a parent path segment is not a directory"),
        "{error:?}"
    );
    assert!(
        error.message.contains("workspace resolve failed"),
        "{error:?}"
    );
    server.shutdown();
}

#[test]
fn new_session_refuses_before_publishing_invalid_declarations() {
    let link = host_link(json!([]), json!(null));
    let (server, _writer) = server_with(Arc::clone(&link));
    let error = server
        .new_session(&json!({ "cwd": "relative", "mcpServers": [] }))
        .expect_err("a relative cwd refuses");
    assert!(error.message.contains("cwd must be an absolute path"));
    let error = server
        .new_session(&json!({
            "cwd": "/",
            "mcpServers": [
                { "name": "dup", "command": "/bin/true" },
                { "name": "dup", "command": "/bin/true" }
            ]
        }))
        .expect_err("duplicate MCP names refuse");
    assert!(error.message.contains("duplicate"), "{error:?}");
    assert!(
        !link.calls().iter().any(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
        }),
        "no agent was created before validation"
    );
    assert!(
        server.state.lock().expect("state lock").sessions.is_empty(),
        "no session was published"
    );
    server.shutdown();
}

#[test]
fn list_sessions_filters_and_pages_newest_first() {
    let rows = json!([
        { "header": { "id": "s-new", "cwd": "/w", "createdAt": 30 } },
        { "header": { "id": "s-old", "cwd": "/w", "createdAt": 10 } },
        { "header": { "id": "s-mid", "cwd": "/w", "createdAt": 20 } },
        { "header": { "id": "s-sub", "cwd": "/w", "createdAt": 40, "origin": "subagent" } },
        { "header": { "id": "s-fork", "cwd": "/w", "createdAt": 41, "parentSession": "p" } },
        { "header": { "id": "s-relative", "cwd": "rel", "createdAt": 42 } },
        { "header": { "id": "s-no-cwd", "createdAt": 43 } }
    ]);
    let (server, _writer) = server_at(
        host_link(rows, json!(null)),
        &Config {
            session_list_page_size: 2,
            ..Config::default()
        },
    );
    let first = server.list_sessions(&json!({})).expect("page one");
    assert_eq!(
        first["sessions"],
        json!([
            { "sessionId": "s-fork", "cwd": "/w" },
            { "sessionId": "s-new", "cwd": "/w" }
        ]),
        "an ordinary fork with legacy parent metadata is listed, the subagent is not"
    );
    let cursor = first["nextCursor"].as_str().expect("the next cursor");
    let second = server
        .list_sessions(&json!({ "cursor": cursor }))
        .expect("page two");
    assert_eq!(
        second["sessions"],
        json!([
            { "sessionId": "s-mid", "cwd": "/w" },
            { "sessionId": "s-old", "cwd": "/w" }
        ])
    );
    assert!(
        second["nextCursor"].is_null(),
        "the last page carries no cursor"
    );
    server.shutdown();
    // Same-instant entries break the tie by session-id byte order.
    let ties = json!([
        { "header": { "id": "b", "cwd": "/w", "createdAt": 5 } },
        { "header": { "id": "a", "cwd": "/w", "createdAt": 5 } },
        { "header": { "id": "c", "cwd": "/w", "createdAt": 6 } }
    ]);
    let (tie_server, _tie_writer) = server_with(host_link(ties, json!(null)));
    let ordered = tie_server.list_sessions(&json!({})).expect("the tie order");
    assert_eq!(
        ordered["sessions"],
        json!([
            { "sessionId": "c", "cwd": "/w" },
            { "sessionId": "a", "cwd": "/w" },
            { "sessionId": "b", "cwd": "/w" }
        ])
    );
    tie_server.shutdown();
}

/// The listing filters live sessions with ONE batch liveness call:
/// the per-header probe it replaced cost a cross-plugin round trip per
/// stored row.
#[test]
fn list_sessions_asks_liveness_once_for_the_whole_page() {
    let rows = json!([
        { "header": { "id": "s-live", "cwd": "/w", "createdAt": 30 } },
        { "header": { "id": "s-dead", "cwd": "/w", "createdAt": 20 } },
        { "header": { "id": "s-also-dead", "cwd": "/w", "createdAt": 10 } }
    ]);
    let link = ScriptedLink::new(move |service, method, payload| {
        match (service, method) {
            (agent::SERVICE_NAME, agent::METHOD_LIVE_SET) => {
                // One id is live; the other two are not.
                let live = payload
                    .get("sessionIds")
                    .and_then(Value::as_array)
                    .map(|ids| {
                        ids.iter()
                            .filter_map(Value::as_str)
                            .map(|id| (id.to_owned(), Value::Bool(id == "s-live")))
                            .collect::<serde_json::Map<String, Value>>()
                    })
                    .unwrap_or_default();
                Ok(json!({ "live": live }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_PERSISTED_LIST) => {
                Ok(json!({ "sessions": rows }))
            }
            _ => Err(format!("unscripted {service}/{method}")),
        }
    });
    let (server, _writer) = server_with(Arc::clone(&link));
    let page = server.list_sessions(&json!({})).expect("the listing");
    assert_eq!(
        page["sessions"],
        json!([
            { "sessionId": "s-dead", "cwd": "/w" },
            { "sessionId": "s-also-dead", "cwd": "/w" }
        ]),
        "the live session is filtered out of the listing"
    );
    let calls = link.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE_SET
            })
            .count(),
        1,
        "the batch arm answers the whole page"
    );
    assert!(
        !calls.iter().any(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE
        }),
        "no per-header probe remains"
    );
    let batch = calls
        .iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE_SET
        })
        .map(|(_, _, payload)| payload)
        .expect("the batch call");
    assert_eq!(
        batch["sessionIds"],
        json!(["s-live", "s-dead", "s-also-dead"]),
        "the batch carries the plausible candidates in stored order"
    );
    server.shutdown();
}

/// A refused batch chunk falls back to the per-id probe for its ids, so
/// one failed call cannot fail the whole listing open (a live session
/// would otherwise be listed as resumable).
#[test]
fn a_refused_liveness_batch_falls_back_to_the_single_probe() {
    let rows = json!([
        { "header": { "id": "s-live", "cwd": "/w", "createdAt": 30 } },
        { "header": { "id": "s-dead", "cwd": "/w", "createdAt": 20 } }
    ]);
    let link = ScriptedLink::new(move |service, method, payload| match (service, method) {
        (agent::SERVICE_NAME, agent::METHOD_LIVE_SET) => {
            Err("live-set is not served by this host".to_owned())
        }
        (agent::SERVICE_NAME, agent::METHOD_LIVE) => {
            let live = payload["sessionId"] == "s-live";
            Ok(json!({ "live": live }))
        }
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_PERSISTED_LIST) => {
            Ok(json!({ "sessions": rows }))
        }
        _ => Err(format!("unscripted {service}/{method}")),
    });
    let (server, _writer) = server_with(Arc::clone(&link));
    let page = server.list_sessions(&json!({})).expect("the listing");
    assert_eq!(
        page["sessions"],
        json!([{ "sessionId": "s-dead", "cwd": "/w" }]),
        "the live session is still filtered out through the fallback probe"
    );
    assert!(
        link.calls().iter().any(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE
        }),
        "the fallback probe ran"
    );
    server.shutdown();
}

#[test]
fn list_sessions_refuses_tampered_cursors_and_filters_by_cwd() {
    let rows = json!([
        { "header": { "id": "s-a", "cwd": "/w", "createdAt": 10 } },
        { "header": { "id": "s-b", "cwd": "/other", "createdAt": 20 } }
    ]);
    let (server, _writer) = server_with(host_link(rows, json!(null)));
    let mut tampered = encode_cursor(&Cursor {
        created_at: 10,
        session_id: "s-a".to_owned(),
    });
    tampered.push('A');
    let error = server
        .list_sessions(&json!({ "cursor": tampered }))
        .expect_err("a tampered cursor refuses");
    assert!(error.message.contains("cursor is invalid"));
    let error = server
        .list_sessions(&json!({ "cwd": "relative" }))
        .expect_err("a relative filter refuses");
    assert!(error.message.contains("cwd must be an absolute path"));
    let filtered = server
        .list_sessions(&json!({ "cwd": "/w" }))
        .expect("the cwd filter");
    assert_eq!(
        filtered["sessions"],
        json!([{ "sessionId": "s-a", "cwd": "/w" }])
    );
    server.shutdown();
}

#[test]
fn resume_restores_the_recorded_selection_without_replaying_updates() {
    let rows = json!([{ "header": { "id": "s1", "cwd": "/w", "createdAt": 1 } }]);
    let state = json!({
        "lastUsed": { "provider": "alpha", "model": "a-1" },
        "pending": null
    });
    let link = host_link(rows, state);
    let (server, writer) = server_with(Arc::clone(&link));
    let result = server
        .resume_session(&json!({ "sessionId": "s1", "cwd": "/w", "mcpServers": [] }))
        .expect("the session resumes");
    let config_options = result["configOptions"].as_array().expect("options");
    assert_eq!(
        config_options[0]["currentValue"],
        json!(model_value("alpha", "a-1")),
        "the recorded route is the advertised current model"
    );
    assert!(server.session("s1").is_some(), "the session is published");
    let calls = link.calls();
    let resumed = calls
        .iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_RESUME
        })
        .expect("the resume call");
    assert_eq!(resumed.2["provider"], json!("alpha"));
    assert_eq!(resumed.2["model"], json!("a-1"));
    assert!(
        !resumed
            .2
            .get("reasoningEffort")
            .is_some_and(serde_json::Value::is_string),
        "a materialized adapter default is not replayed: {resumed:?}"
    );
    assert_eq!(
        resumed.2["selectionRecorded"],
        json!(true),
        "the recorded selection is authoritative at resume"
    );
    assert!(
        !calls.iter().any(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_SET_OPTIONS
        }),
        "the recorded selection rides the resume request, not a second write"
    );
    assert!(
        writer
            .lines()
            .iter()
            .all(|line| !line.contains("session/update")),
        "resume does not replay pre-resume updates"
    );
    server.shutdown();
}

#[test]
fn resume_restores_a_pending_selection_without_a_request_header() {
    let rows = json!([{ "header": { "id": "s1", "cwd": "/w", "createdAt": 1 } }]);
    let state = json!({
        "lastUsed": null,
        "pending": {
            "provider": "alpha",
            "model": "a-1",
            "reasoningEffort": "low"
        }
    });
    let link = host_link(rows, state);
    let (server, _writer) = server_with(Arc::clone(&link));
    let result = server
        .resume_session(&json!({ "sessionId": "s1", "cwd": "/w", "mcpServers": [] }))
        .expect("the pending selection restores");
    let config_options = result["configOptions"].as_array().expect("options");
    assert_eq!(
        config_options[0]["currentValue"],
        json!(model_value("alpha", "a-1"))
    );
    let config_options = config_options
        .iter()
        .find(|option| option["id"] == "reasoning_effort")
        .expect("the reasoning option");
    assert_eq!(config_options["currentValue"], json!("low"));
    let resumed = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_RESUME
        })
        .expect("the resume call");
    assert_eq!(resumed.2["provider"], json!("alpha"));
    assert_eq!(resumed.2["model"], json!("a-1"));
    assert_eq!(resumed.2["reasoningEffort"], json!("low"));
    assert_eq!(resumed.2["selectionRecorded"], json!(true));
    server.shutdown();
}

#[test]
fn resume_refuses_active_sessions_and_subagents_but_admits_ordinary_forks() {
    let rows = json!([
        { "header": { "id": "s-active", "cwd": "/w", "createdAt": 1 } },
        { "header": { "id": "s-sub", "cwd": "/w", "createdAt": 2, "origin": "subagent" } },
        { "header": { "id": "s-fork", "cwd": "/w", "createdAt": 3, "parentSession": "p" } },
        { "header": { "id": "s-cwd", "cwd": "/w", "createdAt": 4 } }
    ]);
    let link = host_link(rows, json!(null));
    let (server, _writer) = server_with(Arc::clone(&link));
    let created = server
        .new_session(&json!({ "cwd": "/", "mcpServers": [] }))
        .expect("the active session");
    let active_id = created["sessionId"].as_str().expect("id");
    let error = server
        .resume_session(&json!({ "sessionId": active_id, "cwd": "/", "mcpServers": [] }))
        .expect_err("an active session refuses");
    assert!(error.message.contains("already active"));
    let error = server
        .resume_session(&json!({ "sessionId": "s-sub", "cwd": "/w", "mcpServers": [] }))
        .expect_err("a subagent session refuses");
    assert!(error.message.contains("not resumable"), "{error:?}");
    server
        .resume_session(&json!({ "sessionId": "s-fork", "cwd": "/w", "mcpServers": [] }))
        .expect("an ordinary fork with legacy parent metadata resumes");
    assert!(server.session("s-fork").is_some());
    let error = server
        .resume_session(&json!({ "sessionId": "s-cwd", "cwd": "/elsewhere", "mcpServers": [] }))
        .expect_err("a mismatched cwd refuses");
    assert!(error.message.contains("cwd does not match"));
    server.shutdown();
}

#[test]
fn resume_fails_when_the_recorded_selection_cannot_be_read() {
    let rows = json!([{ "header": { "id": "s1", "cwd": "/w", "createdAt": 1 } }]);
    let link = ScriptedLink::new(move |service, method, _payload| match (service, method) {
        (session_persistence::SERVICE_NAME, session_persistence::METHOD_PERSISTED_LIST) => {
            Ok(json!({ "sessions": rows }))
        }
        (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => {
            Err("projection offline".to_owned())
        }
        (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({ "live": false })),
        _ => Err(format!("unscripted {service}/{method}")),
    });
    let (server, _writer) = server_with(link);
    let error = server
        .resume_session(&json!({ "sessionId": "s1", "cwd": "/w", "mcpServers": [] }))
        .expect_err("the selection read failure is surfaced");
    assert!(
        error.message.contains("model selection read failed")
            && error.message.contains("projection offline"),
        "{error:?}"
    );
    assert!(server.session("s1").is_none());
    server.shutdown();
}

#[test]
fn set_config_option_records_the_selection_and_answers_the_complete_state() {
    let link = host_link(json!([]), json!(null));
    let config = Config {
        provider: Some("alpha".to_owned()),
        model: Some("a-1".to_owned()),
        ..Config::default()
    };
    let (server, _writer) = server_at(Arc::clone(&link), &config);
    let created = server
        .new_session(&json!({ "cwd": "/", "mcpServers": [] }))
        .expect("the session publishes");
    let session_id = created["sessionId"].as_str().expect("id").to_owned();
    let result = server
        .set_config_option(&json!({
            "sessionId": session_id,
            "configId": "reasoning_effort",
            "value": "low"
        }))
        .expect("the selection applies");
    let reasoning = result["configOptions"]
        .as_array()
        .expect("options")
        .iter()
        .find(|option| option["id"] == "reasoning_effort")
        .expect("the reasoning option");
    assert_eq!(reasoning["currentValue"], json!("low"));
    let calls = link.calls();
    let live = calls
        .iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_SET_OPTIONS
        })
        .expect("the live selection update");
    assert_eq!(
        live.2,
        json!({
            "sessionId": session_id,
            "provider": "alpha",
            "model": "a-1",
            "reasoningEffort": "low"
        })
    );
    let appended = calls
        .iter()
        .find(|(service, method, _)| {
            service == session_persistence::SERVICE_NAME
                && *method == session_persistence::METHOD_SESSION_APPEND
        })
        .expect("the durable selection record");
    assert_eq!(appended.2["id"], json!(session_id));
    assert_eq!(appended.2["type"], json!("model/selection"));
    assert_eq!(
        appended.2["data"],
        json!({
            "provider": "alpha",
            "model": "a-1",
            "reasoningEffort": "low"
        })
    );
    let error = server
        .set_config_option(&json!({
            "sessionId": session_id,
            "configId": "temperature",
            "value": "1"
        }))
        .expect_err("an unknown option refuses");
    assert!(
        error.message.contains("unknown session config option"),
        "{error:?}"
    );
    let error = server
        .set_config_option(&json!({
            "sessionId": session_id,
            "configId": "reasoning_effort",
            "value": 5
        }))
        .expect_err("a non-string value refuses");
    assert!(
        error.message.contains("requires a select value"),
        "{error:?}"
    );
    server.shutdown();
}

#[test]
fn approval_asks_gate_and_round_trip_through_the_client() {
    let (server, writer) = server_with(host_link(json!([]), json!(null)));
    let created = server
        .new_session(&json!({ "cwd": "/", "mcpServers": [] }))
        .expect("the session");
    let session_id = created["sessionId"].as_str().expect("id").to_owned();
    assert_eq!(
        server
            .approval_ask(&json!({ "agent": session_id }))
            .expect("a call without an id delegates"),
        json!({ "answer": "delegate" })
    );
    assert_eq!(
        server
            .approval_ask(&json!({ "agent": "ghost", "call_id": "c" }))
            .expect("a foreign session delegates"),
        json!({ "answer": "delegate" })
    );
    let conn = Arc::clone(&server.conn);
    let ask_server = Arc::clone(&server);
    let ask_id = session_id;
    let responder = std::thread::spawn(move || {
        ask_server.approval_ask(&json!({ "agent": ask_id, "call_id": "call-1" }))
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let request = loop {
        if let Some(line) = writer
            .lines()
            .into_iter()
            .find(|line| line.contains("session/request_permission"))
        {
            break line;
        }
        assert!(
            Instant::now() < deadline,
            "the permission request goes down"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    let frame: serde_json::Value = serde_json::from_str(&request).expect("the frame");
    let request_id: Id = serde_json::from_value(frame["id"].clone()).expect("the request id");
    assert_eq!(frame["params"]["options"][0]["kind"], "allow_once");
    assert_eq!(frame["params"]["options"][1]["kind"], "reject_once");
    conn.route_response(
        &request_id,
        Ok(json!({ "outcome": "selected", "optionId": "allow-once" })),
    );
    let answer = responder
        .join()
        .expect("the ask thread")
        .expect("the answer");
    assert_eq!(answer, json!({ "answer": "allowed-once" }));
    server.shutdown();
}
