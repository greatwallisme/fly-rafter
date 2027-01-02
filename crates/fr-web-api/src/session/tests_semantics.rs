//! The Phase 4 session semantics: the `session/events` history face (dsh
//! `SessionEventsPage`), the `session.follow` activation flag (dsh
//! `session-follow-activation`), and the independent ordinary fork.

use serde_json::{Value, json};

use super::tests::Scripted;
use super::tests::{
    code, failure_of, fork_script, run, run_stream, stored_faces, stream_code, three_event_log,
    value,
};
use fr_wire::services::{
    agent, session_persistence, session_projections, session_search, workspace,
};
use fr_wire::web_rpc::RpcResult;

/// A stored log with three messages inside one turn: the history quota
/// counts `user/message`/`assistant/message` appends.
fn three_message_log() -> Value {
    json!({
        "log": {
            "header": {"id": "s1", "version": 4, "createdAt": 0, "cwd": "/"},
            "events": [
                {"type": "turn/start", "seq": 0, "time": 1, "data": {"turn": 1}},
                {"type": "user/message", "seq": 1, "time": 2, "data": {}, "surfaceOp": "append"},
                {"type": "assistant/message", "seq": 2, "time": 3, "data": {}, "surfaceOp": "append"},
                {"type": "user/message", "seq": 3, "time": 4, "data": {}, "surfaceOp": "append"},
                {"type": "turn/end", "seq": 4, "time": 5, "data": {"turn": 1, "reason": {"kind": "completed"}}}
            ]
        }
    })
}

#[test]
fn session_events_returns_records_cursor_and_has_more() {
    let services = stored_faces(&three_message_log());
    // An omitted `throughSeq` selects the observed log end; `cursor` is that
    // end (the last seq), the records stay chronological, and a two-message
    // quota leaves the third behind.
    let reply = value(run(
        &services,
        "events",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "maxMessages": 2 }),
    ));
    assert_eq!(reply["cursor"], json!(4), "{reply}");
    assert_eq!(reply["hasMore"], json!(true));
    let seqs: Vec<u64> = reply["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|row| row["event"]["seq"].as_u64().expect("seq"))
        .collect();
    assert!(
        seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "records stay chronological: {seqs:?}"
    );
    assert_eq!(reply["records"][0]["type"], json!("event"));
    // A supplied `throughSeq` is the cursor.
    let reply = value(run(
        &services,
        "events",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "throughSeq": 1 }),
    ));
    assert_eq!(reply["cursor"], json!(1));
    assert_eq!(reply["hasMore"], json!(false));
}

#[test]
fn session_events_validates_cursors_and_windows_as_bad_request() {
    let services = stored_faces(&three_event_log());
    let address = json!({"kind": "session", "sessionId": "s1"});
    let bad_requests: Vec<(&str, Value)> = vec![
        ("throughSeq", json!(-2)),
        ("throughSeq", json!(1.5)),
        ("beforeSeq", json!(-1)),
        ("beforeSeq", json!(0.5)),
        ("maxMessages", json!(0)),
        ("maxMessages", json!(-3)),
        ("maxMessages", json!(1.5)),
        ("maxMessages", json!("2")),
    ];
    for (key, bad) in bad_requests {
        let mut args = json!({ "address": address });
        args[key] = bad.clone();
        assert_eq!(
            code(&run(&services, "events", &args)),
            "gateway/bad-request",
            "{key}: {bad}"
        );
    }
    let args = json!({
        "address": address,
        "maxMessages": 2,
        "turnWindow": { "minMessages": 3, "minTurns": 1 }
    });
    assert_eq!(
        code(&run(&services, "events", &args)),
        "gateway/bad-request"
    );
    let args = json!({
        "address": address,
        "turnWindow": { "minMessages": 1, "minTurns": 0 }
    });
    assert_eq!(
        code(&run(&services, "events", &args)),
        "gateway/bad-request"
    );
    for window in [
        json!({ "minTurns": 1 }),
        json!({ "minMessages": 1 }),
        json!({ "minMessages": 1.5, "minTurns": 1 }),
        json!({ "minMessages": 1, "minTurns": 1.5 }),
    ] {
        let args = json!({ "address": address, "turnWindow": window });
        assert_eq!(
            code(&run(&services, "events", &args)),
            "gateway/bad-request",
            "{window}"
        );
    }
}

#[test]
fn session_events_refuses_a_cut_above_the_observed_cursor() {
    let services = stored_faces(&three_event_log());
    let failure = failure_of(run(
        &services,
        "events",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "throughSeq": 9 }),
    ));
    assert_eq!(failure.error.code, "gateway/bad-request");
    assert!(
        failure
            .error
            .message
            .contains("through seq 9 is past cursor 2"),
        "{}",
        failure.error.message
    );
}

/// A cold stored session whose `agent#live` answers not-live: `agent#resume`
/// is scripted to succeed so an activation that is requested completes.
fn cold_faces(origin: Option<&str>) -> Scripted {
    let mut log = three_message_log();
    if let Some(origin) = origin {
        log["log"]["header"]["origin"] = json!(origin);
        log["log"]["header"]["parentSession"] = json!("parent-a");
    }
    let faces = stored_faces(&log)
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            Ok(json!({ "live": false })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_RESUME,
            Ok(json!({ "sessionId": "s1" })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
            Ok(json!({})),
        );
    // A subagent address reads the child's descriptor identity from the
    // parent's catalog projection before the stream opens.
    if origin.is_some() {
        faces.with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "mode": "continuable", "label": "worker", "seq": 2 } })),
        )
    } else {
        faces
    }
}

fn resume_calls(services: &Scripted) -> usize {
    services
        .calls()
        .iter()
        .filter(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_RESUME
        })
        .count()
}

/// dsh `session-follow-activation`: `activate: true` resumes a cold ordinary
/// Agent once the opening snapshot is computed; the snapshot still opens and
/// never acknowledges Agent readiness.
#[test]
fn follow_activate_resumes_a_cold_ordinary_session_after_the_snapshot() {
    let services = cold_faces(None);
    let open = run_stream(
        &services,
        "follow",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "activate": true }),
    );
    assert_eq!(open.frames.len(), 1);
    assert_eq!(open.frames[0]["type"], "snapshot");
    assert_eq!(
        resume_calls(&services),
        1,
        "activation starts after the snapshot"
    );
    // An activation failure is contained: the stream still opens.
    let refusing = cold_faces(None).with(
        agent::SERVICE_NAME,
        agent::METHOD_RESUME,
        Err("agent unavailable".to_owned()),
    );
    let open = run_stream(
        &refusing,
        "follow",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "activate": true }),
    );
    assert_eq!(open.frames[0]["type"], "snapshot");
    assert_eq!(resume_calls(&refusing), 1);
}

#[test]
fn follow_without_activate_stays_passive() {
    let services = cold_faces(None);
    let _ = run_stream(
        &services,
        "follow",
        &json!({ "address": {"kind": "session", "sessionId": "s1"} }),
    );
    assert_eq!(resume_calls(&services), 0, "omitted activate never resumes");
    let explicit = cold_faces(None);
    let _ = run_stream(
        &explicit,
        "follow",
        &json!({ "address": {"kind": "session", "sessionId": "s1"}, "activate": false }),
    );
    assert_eq!(
        resume_calls(&explicit),
        0,
        "an explicit false stays passive"
    );
}

#[test]
fn follow_activate_never_targets_a_subagent_session() {
    let services = cold_faces(Some("subagent"));
    let open = run_stream(
        &services,
        "follow",
        &json!({
            "address": {
                "kind": "subagent", "childSessionId": "s1", "parentSessionId": "parent-a",
                "mode": "continuable"
            },
            "activate": true
        }),
    );
    assert_eq!(open.frames[0]["type"], "snapshot");
    assert_eq!(
        resume_calls(&services),
        0,
        "subagent Sessions never use ordinary Agent activation"
    );
}

/// dsh 0.4 `session-fork-origin-removed` / independent forks: the child
/// Agent's meta carries `isSeeded` but no `parentSession` (and the endpoint
/// accepts no `origin`), so an ordinary fork is an independent Session.
#[test]
fn session_fork_records_no_parent_session_for_an_ordinary_fork() {
    let services = fork_script();
    value(run(&services, "fork", &json!({ "sessionId": "s1" })));
    let calls = services.calls();
    let (_, _, create_payload) = calls
        .iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE_FROM_DATA
        })
        .expect("the child Agent is created over the seed");
    assert_eq!(create_payload["meta"]["isSeeded"], true);
    assert!(create_payload["meta"].get("parentSession").is_none());
    assert!(create_payload["meta"].get("origin").is_none());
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
fn search_stream_answers_the_provider_absent_done_frame_and_maps_frames() {
    let services = Scripted::default();
    // No session-search provider: the dsh available:false done frame.
    let open = run_stream(&services, "searchStream", &json!({ "query": "  hit " }));
    assert_eq!(
        open.frames,
        vec![json!({
            "type": "done",
            "hasMore": false,
            "available": false,
            "complete": true,
        })]
    );
    assert!(open.tail.is_none());
    assert_eq!(
        stream_code(&services, "searchStream", &json!({ "query": "   " })),
        "gateway/bad-request"
    );
    assert_eq!(
        stream_code(
            &services,
            "searchStream",
            &json!({ "query": "x", "archived": "bogus" })
        ),
        "gateway/bad-request"
    );
}

#[test]
fn search_stream_closes_with_the_done_frame_alone() {
    let services = Scripted::default()
        .with(
            session_search::SERVICE_NAME,
            session_search::METHOD_CAPABILITIES,
            Ok(json!({
                "enabled": true,
                "indexedFields": ["title"],
                "maxLimit": 100,
            })),
        )
        .with(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            Ok(json!({ "archivedSessionIds": [] })),
        )
        .with(
            session_search::SERVICE_NAME,
            session_search::METHOD_STREAM_OPEN,
            Ok(json!({
                "token": "",
                "frame": {
                    "type": "done",
                    "hasMore": false,
                    "complete": true,
                },
                "cursor": 1,
                "closed": true,
            })),
        );
    let open = run_stream(&services, "searchStream", &json!({ "query": "hit" }));
    assert_eq!(
        open.frames,
        vec![json!({
            "type": "done",
            "hasMore": false,
            "available": true,
            "complete": true,
        })]
    );
    assert!(open.tail.is_none(), "a closed stream has no adapter tail");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one stream-open scenario asserting the mapped frame, the adapter tail, and every forwarded filter"
)]
fn search_stream_maps_frames_and_passes_the_filters() {
    // An enabled provider maps its frames onto the wire shape and passes
    // the archived/seen/limit/options filters through.
    let services = Scripted::default()
        .with(
            session_search::SERVICE_NAME,
            session_search::METHOD_CAPABILITIES,
            Ok(json!({
                "enabled": true,
                "indexedFields": ["title"],
                "maxLimit": 100,
            })),
        )
        .with(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            Ok(json!({ "archivedSessionIds": ["arch"] })),
        )
        .with(
            session_search::SERVICE_NAME,
            session_search::METHOD_STREAM_OPEN,
            Ok(json!({
                "token": "t1",
                "frame": {
                    "type": "matches",
                    "items": [{
                        "sessionId": "s1",
                        "title": "T",
                        "cwd": "/w",
                        "createdAt": 1,
                        "match": {
                            "field": "title",
                            "seq": 2,
                            "time": 3,
                            "snippet": "snip",
                            "highlights": [{ "start": 0, "end": 1 }],
                        },
                    }],
                },
                "cursor": 1,
                "closed": false,
            })),
        )
        .with(
            session_search::SERVICE_NAME,
            session_search::METHOD_STREAM_POLL,
            Ok(json!({
                "frames": [{
                    "type": "done",
                    "hasMore": true,
                    "complete": false,
                    "progress": { "state": "indexing" },
                }],
                "cursor": 2,
                "closed": true,
            })),
        );
    let open = run_stream(
        &services,
        "searchStream",
        &json!({
            "query": "hit",
            "archived": "only",
            "expanded": true,
            "seen": ["seen1"],
            "continuation": true,
        }),
    );
    assert_eq!(
        open.frames[0],
        json!({
            "type": "matches",
            "items": [{
                "sessionId": "s1",
                "title": "T",
                "field": "title",
                "snippet": "snip",
                "highlights": [{ "start": 0, "end": 1 }],
            }],
        })
    );
    match open.tail {
        Some(super::StreamTail::Adapter { stream_id, cursor }) => {
            assert_eq!(stream_id, "search-stream-t1");
            assert_eq!(cursor, 1);
        }
        other => panic!("expected an adapter tail, got {other:?}"),
    }
    let calls = services.calls();
    let stream_call = calls
        .iter()
        .find(|(service, method, _)| {
            service == session_search::SERVICE_NAME && *method == session_search::METHOD_STREAM_OPEN
        })
        .expect("stream call");
    assert_eq!(stream_call.2["query"]["includeSessionIds"], json!(["arch"]));
    assert_eq!(
        stream_call.2["query"]["excludeSessionIds"],
        json!(["seen1"])
    );
    assert_eq!(stream_call.2["query"]["limit"], json!(100));
    assert_eq!(stream_call.2["query"]["requireCwd"], json!(true));
    assert_eq!(stream_call.2["query"]["origins"], json!([null, "rewind"]));
    assert_eq!(
        stream_call.2["options"]["preferContentExcerpt"],
        json!(true)
    );
    assert_eq!(stream_call.2["options"]["continuation"], json!(true));
}

#[test]
fn a_cold_session_resume_failure_maps_writer_held() {
    // Another Host process owns the session's write lease: dsh surfaces
    // `session/writer-held` (details `{sessionId}`) instead of an internal
    // error, so the client localizes "another instance is using this session".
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
            Err(
                "session resume failed: require session-persistence.1001 failed with host status 1: {\"error\":\"session/writer-held: session \\\"s1\\\" is already owned by another writer\"}"
                    .to_owned(),
            ),
        );
    let result = run(
        &services,
        "prompt",
        &json!({ "sessionId": "s1", "content": [{"type": "text", "text": "hi"}] }),
    );
    let failure = match result {
        RpcResult::Err(failure) => failure,
        RpcResult::Ok(_) => panic!("the resume refusal must surface"),
    };
    assert_eq!(failure.error.code, "session/writer-held");
    assert_eq!(
        failure.error.message,
        "session \"s1\" is already owned by another writer"
    );
    assert_eq!(failure.error.details["sessionId"], "s1");
}

#[test]
fn a_cold_session_resume_failure_remains_internal_for_unknown_errors() {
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
            Err("boom".to_owned()),
        );
    assert_eq!(
        code(&run(
            &services,
            "prompt",
            &json!({ "sessionId": "s1", "content": [{"type": "text", "text": "hi"}] })
        )),
        "gateway/internal"
    );
}
