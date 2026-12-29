use std::collections::BTreeMap;

use serde_json::{Value, json};

use fr_wire::services::{
    agent, session_persistence, session_projections, session_title, workspace,
};
use fr_wire::web_rpc::RpcResult;

use crate::services::{DirEntryRow, FileInfo, FsTarget, Services};

use super::{FORKED_RECORD, dispatch, record_side_conversation};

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
    fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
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

fn source_log(origin: Option<&str>, events: &Value) -> Value {
    json!({
        "header": {
            "version": 4,
            "id": "src",
            "createdAt": 100,
            "isSeeded": false,
            "delegationDepth": 0,
            "cwd": "/w",
            "origin": origin,
        },
        "events": events,
        "inheritedEventCount": 0,
        "total": 3,
    })
}

fn fork_services(origin: Option<&str>, events: &Value) -> Scripted {
    Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            Ok(source_log(origin, events)),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FORK_SEED,
            Ok(json!({
                "seed": [{ "type": "turn/start", "seq": 0, "time": 1, "data": { "turn": 1 } }],
                "inheritedEventCount": 1,
                "cwd": "/w",
            })),
        )
        .with(
            agent::SERVICE_NAME,
            agent::METHOD_CREATE_FROM_DATA,
            Ok(json!({ "sessionId": "child-1" })),
        )
        .with(
            session_title::SERVICE_NAME,
            session_title::METHOD_RENAME,
            Ok(json!({ "snapshot": { "title": "Side conversation", "eventSeq": 2 } })),
        )
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": null })),
        )
        .with(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            Ok(json!({
                "items": [{ "workspaceId": "w1", "sessionIds": ["src"] }],
                "archivedSessionIds": [],
            })),
        )
        .with(
            workspace::SERVICE_NAME,
            workspace::METHOD_ATTACH_SESSION,
            Ok(json!({})),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Ok(json!({ "event": {} })),
        )
}

fn ok_value(result: RpcResult) -> Value {
    match result {
        RpcResult::Ok(success) => success.value.unwrap_or(Value::Null),
        RpcResult::Err(failure) => panic!("expected success, got {failure:?}"),
    }
}

fn failure_code(result: RpcResult) -> (String, String) {
    match result {
        RpcResult::Err(failure) => (failure.error.code, failure.error.message),
        RpcResult::Ok(success) => panic!("expected failure, got {success:?}"),
    }
}

#[test]
fn sidechat_fork_creates_a_side_child_with_the_initial_title_and_inherited_state_cleared() {
    let services = fork_services(
        None,
        &json!([
            { "type": "turn/start", "seq": 0, "time": 1, "data": { "turn": 1 } },
            { "type": "user/message", "seq": 1, "time": 2, "data": { "source": { "kind": "user" } } },
        ]),
    );
    let value = ok_value(
        dispatch(&services, "sidechat/fork", &json!({ "sessionId": "src" })).expect("owned"),
    );
    assert_eq!(value["sessionId"], json!("child-1"));
    let calls = services.calls();
    let create = calls
        .iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE_FROM_DATA
        })
        .expect("create call");
    assert_eq!(create.2["meta"]["origin"], json!("side"));
    assert_eq!(create.2["meta"]["parentSession"], json!("src"));
    assert_eq!(create.2["meta"]["isSeeded"], json!(true));
    assert_eq!(create.2["inheritedEventCount"], json!(1));
    let rename = calls
        .iter()
        .find(|(service, method, _)| {
            service == session_title::SERVICE_NAME && *method == session_title::METHOD_RENAME
        })
        .expect("rename call");
    assert_eq!(rename.2["title"], json!("Side conversation"));
    let seed = calls
        .iter()
        .find(|(service, method, _)| {
            service == session_persistence::SERVICE_NAME
                && *method == session_persistence::METHOD_SESSION_FORK_SEED
        })
        .expect("fork seed call");
    assert_eq!(
        seed.2["boundary"],
        json!(1),
        "the cut is the latest stored event"
    );
}

struct Keyed {
    inner: Scripted,
}
impl Services for Keyed {
    fn fs_resolve(&self, path: &str) -> Result<Result<FsTarget, String>, String> {
        self.inner.fs_resolve(path)
    }
    fn fs_stat(&self, target: &FsTarget) -> Result<Result<FileInfo, String>, String> {
        self.inner.fs_stat(target)
    }
    fn fs_read_bytes(
        &self,
        target: &FsTarget,
        max_bytes: u64,
    ) -> Result<Result<Vec<u8>, String>, String> {
        self.inner.fs_read_bytes(target, max_bytes)
    }
    fn max_file_bytes(&self) -> u64 {
        0
    }
    fn fs_mkdir(&self, path: &str) -> Result<(), String> {
        self.inner.fs_mkdir(path)
    }
    fn fs_list_dir(&self, target: &FsTarget) -> Result<Result<Vec<DirEntryRow>, String>, String> {
        self.inner.fs_list_dir(target)
    }
    fn content_type(&self, display_path: &str) -> String {
        self.inner.content_type(display_path)
    }
    fn session_export_text(&self, session_id: &str) -> Result<Option<String>, String> {
        self.inner.session_export_text(session_id)
    }
    fn list_session_headers(&self) -> Result<Vec<crate::services::SessionHeaderRow>, String> {
        self.inner.list_session_headers()
    }
    fn read_file_attachment(&self, reference: &Value) -> Result<Vec<u8>, String> {
        self.inner.read_file_attachment(reference)
    }
    fn read_image_attachment(&self, reference: &Value) -> Result<Vec<u8>, String> {
        self.inner.read_image_attachment(reference)
    }
    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        if service == session_projections::SERVICE_NAME
            && method == session_projections::METHOD_STATE_OF
        {
            self.inner.calls.lock().expect("lock").push((
                service.to_owned(),
                method,
                payload.clone(),
            ));
            return Ok(match payload.get("key").and_then(Value::as_str) {
                Some("todos") => json!({ "state": [{ "content": "x", "status": "pending" }] }),
                Some("plan") => json!({ "state": { "active": true } }),
                Some("goal") => {
                    json!({ "state": { "current": { "goal": { "id": "g1", "revision": 2 }, "updatedAt": 5 } } })
                }
                Some("sideConversations") => {
                    json!({ "state": { "self": "src", "ids": ["old-side"] } })
                }
                _ => json!({ "state": null }),
            });
        }
        self.inner.call(service, method, payload)
    }
}

#[test]
fn sidechat_fork_numbers_the_initial_title_and_clears_inherited_todo_plan_and_goal() {
    let services = fork_services(
        None,
        &json!([
            { "type": "turn/start", "seq": 0, "time": 1, "data": { "turn": 1 } },
            { "type": "todo/write", "seq": 1, "time": 2, "data": { "todos": [{ "content": "x", "status": "pending" }] } },
        ]),
    );
    let keyed = Keyed { inner: services };
    let value =
        ok_value(dispatch(&keyed, "sidechat/fork", &json!({ "sessionId": "src" })).expect("owned"));
    assert_eq!(value["sessionId"], json!("child-1"));
    let calls = keyed.inner.calls();
    let rename = calls
        .iter()
        .find(|(service, method, _)| {
            service == session_title::SERVICE_NAME && *method == session_title::METHOD_RENAME
        })
        .expect("rename call");
    assert_eq!(
        rename.2["title"],
        json!("Side conversation (1)"),
        "numbered after the existing side conversation"
    );
    let appends: Vec<&Value> = calls
        .iter()
        .filter(|(service, method, _)| {
            service == session_persistence::SERVICE_NAME
                && *method == session_persistence::METHOD_SESSION_APPEND
        })
        .map(|(_, _, payload)| payload)
        .collect();
    assert!(appends.iter().any(|payload| {
        payload["type"] == json!("todo/write") && payload["data"]["todos"] == json!([])
    }));
    assert!(appends.iter().any(|payload| {
        payload["type"] == json!("plan/mode") && payload["data"]["active"] == json!(false)
    }));
    let goal = appends
        .iter()
        .find(|payload| payload["type"] == json!("goal/change"))
        .expect("goal clear appended");
    assert_eq!(goal["data"]["operation"], json!("clear"));
    assert_eq!(goal["data"]["cleared"]["id"], json!("g1"));
    assert_eq!(goal["data"]["cleared"]["revision"], json!(3));
}

#[test]
fn sidechat_fork_refuses_subagent_side_and_unstarted_sources() {
    let subagent = fork_services(Some("subagent"), &json!([]));
    let (code, message) = failure_code(
        dispatch(&subagent, "sidechat/fork", &json!({ "sessionId": "src" })).expect("owned"),
    );
    assert_eq!(code, "gateway/bad-request");
    assert_eq!(
        message,
        "a subagent Session cannot be the source of a side conversation"
    );
    let side = fork_services(Some("side"), &json!([]));
    let (code, message) = failure_code(
        dispatch(&side, "sidechat/fork", &json!({ "sessionId": "src" })).expect("owned"),
    );
    assert_eq!(code, "gateway/bad-request");
    assert_eq!(
        message,
        "a side conversation cannot be the source of another side conversation"
    );
    let unstarted = fork_services(
        None,
        &json!([{ "type": "user/message", "seq": 0, "time": 1, "data": {} }]),
    );
    let (code, message) = failure_code(
        dispatch(&unstarted, "sidechat/fork", &json!({ "sessionId": "src" })).expect("owned"),
    );
    assert_eq!(code, "session/fork-unavailable");
    assert!(message.contains("no started turn"), "{message}");
}

#[test]
fn sidechat_archive_unused_archives_a_child_without_usage_and_keeps_a_used_one() {
    let unused = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            Ok(json!({
                "header": { "version": 4, "id": "side-1", "createdAt": 100, "isSeeded": true, "delegationDepth": 0, "origin": "side", "parentSession": "src" },
                "events": [
                    { "type": "session/end-seed", "seq": 0, "time": 1, "data": { "inherited": true } },
                    { "type": "session/title", "seq": 1, "time": 2, "data": { "title": "Side conversation" } },
                ],
                "inheritedEventCount": 0,
            })),
        )
        .with(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            Ok(json!({ "items": [], "archivedSessionIds": [] })),
        )
        .with(
            workspace::SERVICE_NAME,
            workspace::METHOD_ARCHIVE_SESSION,
            Ok(json!({})),
        );
    let value = ok_value(
        dispatch(
            &unused,
            "sidechat/archiveUnused",
            &json!({ "sessionId": "side-1" }),
        )
        .expect("owned"),
    );
    assert_eq!(value["archived"], json!(true));
    let calls = unused.calls();
    assert!(calls.iter().any(|(service, method, _)| {
        service == workspace::SERVICE_NAME && *method == workspace::METHOD_ARCHIVE_SESSION
    }));

    let used = Scripted::default()
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            Ok(json!({
                "header": { "version": 4, "id": "side-1", "createdAt": 100, "isSeeded": true, "delegationDepth": 0, "origin": "side", "parentSession": "src" },
                "events": [
                    { "type": "session/end-seed", "seq": 0, "time": 1, "data": { "inherited": true } },
                    { "type": "turn/start", "seq": 1, "time": 2, "data": { "turn": 1 } },
                ],
                "inheritedEventCount": 0,
            })),
        )
        .with(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            Ok(json!({ "items": [], "archivedSessionIds": [] })),
        );
    let value = ok_value(
        dispatch(
            &used,
            "sidechat/archiveUnused",
            &json!({ "sessionId": "side-1" }),
        )
        .expect("owned"),
    );
    assert_eq!(value["archived"], json!(false));
    let calls = used.calls();
    assert!(!calls.iter().any(|(service, method, _)| {
        service == workspace::SERVICE_NAME && *method == workspace::METHOD_ARCHIVE_SESSION
    }));

    let not_side = Scripted::default().with(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_READ,
        Ok(json!({
            "header": { "version": 4, "id": "s1", "createdAt": 100, "isSeeded": false, "delegationDepth": 0 },
            "events": [],
            "inheritedEventCount": 0,
        })),
    );
    let (code, message) = failure_code(
        dispatch(
            &not_side,
            "sidechat/archiveUnused",
            &json!({ "sessionId": "s1" }),
        )
        .expect("owned"),
    );
    assert_eq!(code, "gateway/bad-request");
    assert_eq!(
        message,
        "only a side conversation can be auto-archived as unused"
    );
}

#[test]
fn sidechat_usage_event_records_the_forked_record_on_the_source() {
    let services = Scripted::default()
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "self": "src", "ids": [] } })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            Ok(json!({ "event": {} })),
        );
    record_side_conversation(&services, "child-1", "src", 7);
    let calls = services.calls();
    let append = calls
        .iter()
        .find(|(service, method, _)| {
            service == session_persistence::SERVICE_NAME
                && *method == session_persistence::METHOD_SESSION_APPEND
        })
        .expect("append call");
    assert_eq!(append.2["type"], json!(FORKED_RECORD));
    assert_eq!(append.2["data"]["sourceId"], json!("src"));
    assert_eq!(append.2["data"]["childId"], json!("child-1"));
    assert_eq!(append.2["data"]["childCreatedAt"], json!(7));

    let recorded = Scripted::default().with(
        session_projections::SERVICE_NAME,
        session_projections::METHOD_STATE_OF,
        Ok(json!({ "state": { "self": "src", "ids": ["child-1"] } })),
    );
    record_side_conversation(&recorded, "child-1", "src", 7);
    assert!(!recorded.calls().iter().any(|(service, method, _)| {
        service == session_persistence::SERVICE_NAME
            && *method == session_persistence::METHOD_SESSION_APPEND
    }));
}

#[test]
fn sidechat_usage_events_match_the_dsh_classification() {
    for usage in [
        json!({ "type": "turn/start" }),
        json!({ "type": "user/message" }),
        json!({ "type": "command/run" }),
        json!({ "type": "compaction/summary" }),
        json!({ "type": "agent/inbox/spliced", "data": { "inserted": [{ "source": { "kind": "user" } }] } }),
    ] {
        assert!(super::is_usage_event(&usage), "{usage}");
    }
    for quiet in [
        json!({ "type": "session/title" }),
        json!({ "type": "model/selection" }),
        json!({ "type": "agent/inbox/spliced", "data": { "inserted": [{ "source": { "kind": "goal" } }] } }),
    ] {
        assert!(!super::is_usage_event(&quiet), "{quiet}");
    }
}

#[test]
fn sidechat_fork_clears_inherited_plan_and_goal_from_the_source_events_when_cold() {
    // The cold-source arm: the foldless projection registrations answer no
    // state for a cold session, so the source's own records decide.
    let services = fork_services(
        None,
        &json!([
            { "type": "turn/start", "seq": 0, "time": 1, "data": { "turn": 1 } },
            { "type": "plan/mode", "seq": 1, "time": 2, "data": { "active": true } },
            {
                "type": "goal/change",
                "seq": 2,
                "time": 3,
                "data": {
                    "kind": "goal/change",
                    "version": 1,
                    "operation": "create",
                    "goal": { "id": "g7", "revision": 1, "objective": "ship" },
                    "roundsStarted": 0,
                    "createdAt": 3,
                    "updatedAt": 9,
                },
            },
        ]),
    );
    let value = ok_value(
        dispatch(&services, "sidechat/fork", &json!({ "sessionId": "src" })).expect("owned"),
    );
    assert_eq!(value["sessionId"], json!("child-1"));
    let calls = services.calls();
    let appends: Vec<&Value> = calls
        .iter()
        .filter(|(service, method, _)| {
            service == session_persistence::SERVICE_NAME
                && *method == session_persistence::METHOD_SESSION_APPEND
        })
        .map(|(_, _, payload)| payload)
        .collect();
    assert!(appends.iter().any(|payload| {
        payload["type"] == json!("plan/mode") && payload["data"]["active"] == json!(false)
    }));
    let goal = appends
        .iter()
        .find(|payload| payload["type"] == json!("goal/change"))
        .expect("goal clear appended");
    assert_eq!(goal["data"]["operation"], json!("clear"));
    assert_eq!(goal["data"]["cleared"]["id"], json!("g7"));
    assert_eq!(goal["data"]["cleared"]["revision"], json!(2));
}

#[test]
fn sidechat_record_guard_checks_the_source_log_before_appending() {
    // The projection state lags the append; the source log is authoritative.
    let services = Scripted::default()
        .with(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            Ok(json!({ "state": { "self": "src", "ids": [] } })),
        )
        .with(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            Ok(json!({
                "header": { "id": "src" },
                "events": [{
                    "type": FORKED_RECORD,
                    "ignorable": true,
                    "data": { "sourceId": "src", "childId": "child-1", "childCreatedAt": 7 },
                }],
            })),
        );
    record_side_conversation(&services, "child-1", "src", 7);
    assert!(!services.calls().iter().any(|(service, method, _)| {
        service == session_persistence::SERVICE_NAME
            && *method == session_persistence::METHOD_SESSION_APPEND
    }));
}
