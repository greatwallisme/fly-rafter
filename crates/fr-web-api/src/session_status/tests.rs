use super::{
    Action, CODE_BAD_REQUEST, CODE_NOT_FOUND, CODE_UNAVAILABLE, SessionStatusState, dispatch,
    parse_action,
};
use crate::services::Services;
use fr_wire::services::{agent, session_persistence};
use fr_wire::web_rpc::RpcResult;
use serde_json::{Value, json};

fn turn_end(session_id: &str, turn: u64, kind: &str) -> Value {
    json!({
        "sessionId": session_id,
        "event": {
            "type": "turn/end",
            "data": { "turn": turn, "reason": { "kind": kind } }
        }
    })
}

#[test]
fn turn_end_completion_tracks_failure_and_mark_formulas() {
    let state = SessionStatusState::new();
    state.observe_session_event(&turn_end("s1", 2, "completed"));
    let (frames, _) = state.open().expect("open");
    let baseline = &frames[0];
    assert_eq!(baseline["items"][0]["completedTurn"], 2);
    assert_eq!(baseline["items"][0]["failed"], false);
    assert_eq!(baseline["items"][0]["readTurn"], 0);
    assert_eq!(baseline["items"][0]["manualUnread"], false);

    state
        .apply_mark("s1", Action::Acknowledge { through_turn: 1 })
        .expect("ack");
    state
        .apply_mark("s1", Action::Read { through_turn: 99 })
        .expect("read");
    state.apply_mark("s1", Action::Unread).expect("unread");
    state.observe_session_event(&turn_end("s1", 3, "error"));
    let (frames, _) = state.open().expect("open");
    let item = &frames[0]["items"][0];
    assert_eq!(item["completedTurn"], 3);
    assert_eq!(item["failed"], true);
    assert_eq!(item["readTurn"], 2, "read clamps to the ended turn");
    assert_eq!(item["manualUnread"], true);
    // A later successful turn overwrites failure and keeps manual unread.
    state.observe_session_event(&turn_end("s1", 4, "completed"));
    let (frames, _) = state.open().expect("open");
    let item = &frames[0]["items"][0];
    assert_eq!(item["completedTurn"], 4);
    assert_eq!(item["failed"], false);
    assert_eq!(item["manualUnread"], true);
}

#[test]
fn follow_poll_returns_changes_after_the_cursor_and_resyncs_closed_cursors() {
    let state = SessionStatusState::new();
    let (baseline, cursor) = state.open().expect("open");
    assert_eq!(baseline[0]["items"], json!([]));
    assert_eq!(cursor, 0);
    state.observe_session_event(&turn_end("s1", 1, "completed"));
    let polled = state.poll(cursor).expect("poll");
    assert_eq!(polled["frames"].as_array().expect("frames").len(), 1);
    assert_eq!(polled["frames"][0]["type"], "changed");
    assert_eq!(polled["frames"][0]["state"]["completedTurn"], 1);
    assert_eq!(polled["cursor"], 1);
    let empty = state.poll(1).expect("poll");
    assert_eq!(empty["frames"].as_array().expect("frames").len(), 0);
    state.close();
    let err = state.open().expect_err("closed");
    assert_eq!(err.code, CODE_UNAVAILABLE);
}

#[test]
fn action_parser_rejects_bad_shapes_and_accepts_safe_integers() {
    assert_eq!(
        parse_action(&json!({ "type": "unread" })).expect("unread"),
        Action::Unread
    );
    assert_eq!(
        parse_action(&json!({ "type": "read", "throughTurn": 7 })).expect("read"),
        Action::Read { through_turn: 7 }
    );
    assert_eq!(
        parse_action(&json!({ "type": "acknowledge", "throughTurn": 0 })).expect("ack"),
        Action::Acknowledge { through_turn: 0 }
    );
    for bad in [
        json!({}),
        json!({ "type": "unread", "throughTurn": 1 }),
        json!({ "type": "read" }),
        json!({ "type": "read", "throughTurn": -1 }),
        json!({ "type": "read", "throughTurn": 1.5 }),
        json!({ "type": "read", "throughTurn": 9_007_199_254_740_992_u64 }),
    ] {
        let error = parse_action(&bad).expect_err("invalid action");
        assert_eq!(error.code, CODE_BAD_REQUEST, "{bad}");
    }
}

struct Scripted {
    live: bool,
    stored: bool,
    unavailable: bool,
}

impl Services for Scripted {
    fn fs_resolve(&self, _path: &str) -> Result<Result<crate::services::FsTarget, String>, String> {
        Err("unused".to_owned())
    }
    fn fs_stat(
        &self,
        _target: &crate::services::FsTarget,
    ) -> Result<Result<crate::services::FileInfo, String>, String> {
        Err("unused".to_owned())
    }
    fn fs_read_bytes(
        &self,
        _target: &crate::services::FsTarget,
        _max_bytes: u64,
    ) -> Result<Result<Vec<u8>, String>, String> {
        Err("unused".to_owned())
    }
    fn fs_mkdir(&self, _path: &str) -> Result<(), String> {
        Err("unused".to_owned())
    }
    fn max_file_bytes(&self) -> u64 {
        0
    }
    fn content_type(&self, _display_path: &str) -> String {
        String::new()
    }
    fn session_export_text(&self, _session_id: &str) -> Result<Option<String>, String> {
        Err("unused".to_owned())
    }
    fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
        Err("unused".to_owned())
    }
    fn read_file_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
        Err("unused".to_owned())
    }
    fn read_image_attachment(&self, _reference: &Value) -> Result<Vec<u8>, String> {
        Err("unused".to_owned())
    }
    fn fs_list_dir(
        &self,
        _target: &crate::services::FsTarget,
    ) -> Result<Result<Vec<crate::services::DirEntryRow>, String>, String> {
        Err("unused".to_owned())
    }
    fn call(&self, service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
        if self.unavailable {
            return Err("down".to_owned());
        }
        if service == agent::SERVICE_NAME && method == agent::METHOD_LIVE_SET {
            return Ok(json!({ "live": { "s1": self.live } }));
        }
        if service == session_persistence::SERVICE_NAME
            && method == session_persistence::METHOD_PERSISTED_LIST
        {
            return Ok(json!({
                "sessions": if self.stored {
                    vec![json!({ "header": { "id": "s1" } })]
                } else {
                    Vec::<Value>::new()
                }
            }));
        }
        Err("unused".to_owned())
    }
}

#[test]
fn mark_checks_session_existence_and_maps_not_found_unavailable() {
    let state = SessionStatusState::new();
    let args = json!({ "sessionId": "s1", "action": { "type": "read", "throughTurn": 1 } });
    let live = Scripted {
        live: true,
        stored: false,
        unavailable: false,
    };
    assert_eq!(
        dispatch(&live, &state, "sessionStatus/mark", &args),
        Some(RpcResult::void())
    );
    let stored = Scripted {
        live: false,
        stored: true,
        unavailable: false,
    };
    assert_eq!(
        dispatch(&stored, &state, "sessionStatus/mark", &args),
        Some(RpcResult::void())
    );
    let missing = Scripted {
        live: false,
        stored: false,
        unavailable: false,
    };
    let outcome = dispatch(&missing, &state, "sessionStatus/mark", &args).expect("claimed");
    let RpcResult::Err(failure) = outcome else {
        panic!("missing session must fail");
    };
    assert_eq!(failure.error.code, CODE_NOT_FOUND);
    assert_eq!(failure.error.details, json!({ "sessionId": "s1" }));
    let down = Scripted {
        live: false,
        stored: false,
        unavailable: true,
    };
    let outcome = dispatch(&down, &state, "sessionStatus/mark", &args).expect("claimed");
    let RpcResult::Err(failure) = outcome else {
        panic!("unavailable service must fail");
    };
    assert_eq!(failure.error.code, CODE_UNAVAILABLE);
    assert_eq!(dispatch(&live, &state, "session/list", &args), None);
}
