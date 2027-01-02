use super::*;
use fr_session_data::{SessionDataCreateOptions, SessionDataService};
use fr_session_data_persisted::persist::SessionAccess;
use serde_json::json;

const ALL: u64 = fr_wire::ids::SAFE_INTEGER_MAX;

/// A scratch root that removes itself on drop — panic paths included
/// (temp-dir hygiene is the test's own duty; nothing outlives the run).
pub(super) struct TempRoot(std::path::PathBuf);

impl TempRoot {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "fr-session-service-{tag}-{nanos}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp root");
        Self(dir)
    }

    pub(super) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn temp_root(tag: &str) -> TempRoot {
    TempRoot::new(tag)
}

pub(super) fn make_service_at(root: &std::path::Path) -> SessionService {
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 1_000);
    let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
    SessionService::new(root, EventVocabulary::core(), clock, warn).expect("service")
}

pub(super) fn call(
    service: &mut SessionService,
    method: u32,
    body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let reply = dispatch(method, body.to_string().as_bytes(), service)?;
    serde_json::from_slice(&reply).map_err(|error| error.to_string())
}

fn user_message(text: &str) -> serde_json::Value {
    serde_json::json!({
        "role": "user", "id": "usr-1",
        "content": [{ "type": "text", "text": text }],
        "source": { "kind": "user" }
    })
}

#[test]
fn inbox_steer_atomically_moves_the_original_and_feeds_both_splices() {
    let root = temp_root("inbox-steer");
    let mut service = make_service_at(root.path());
    service
        .declare_types(&["agent/inbox/spliced".to_owned()])
        .expect("declare inbox");
    call(&mut service, METHOD_SESSION_CREATE, &json!({"id": "s1"})).expect("create");
    let first = json!({
        "role": "user", "id": "m1",
        "content": [{"type": "text", "text": "one"}],
        "source": {"kind": "user", "rpcId": "request-1"},
    });
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &json!({
            "id": "s1", "type": "agent/inbox/spliced",
            "data": {"target": "next-turn", "start": 0, "inserted": [first]}
        }),
    )
    .expect("queue row");
    let cheating = json!({
        "id": "s1", "type": "agent/inbox/spliced", "itemId": "m1", "message": {
            "role": "user", "id": "m1",
            "content": [{"type": "text", "text": "different"}],
            "source": {"kind": "user", "rpcId": "request-2"},
        },
    });
    let error = call(&mut service, METHOD_SESSION_APPEND, &cheating)
        .expect_err("the caller cannot substitute the occurrence");
    assert!(error.contains("differs"), "{error}");
    assert_eq!(
        service
            .store
            .get(&SessionId::new("s1"))
            .map_or(0, |session| session.events().len()),
        1
    );
    let reply = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &json!({"id": "s1", "type": "agent/inbox/spliced", "itemId": "m1", "message": first}),
    )
    .expect("steer");
    assert_eq!(reply["events"].as_array().map_or(0, Vec::len), 2);
    assert_eq!(reply["events"][0]["data"]["target"], "next-turn");
    assert_eq!(reply["events"][0]["data"]["removedCount"], 1);
    assert_eq!(reply["events"][1]["data"]["target"], "next-step");
    assert_eq!(
        reply["events"][1]["data"]["inserted"][0]["source"]["rpcId"],
        "request-1"
    );
    let drained = call(&mut service, METHOD_SESSION_DRAIN, &json!({})).expect("drain");
    assert_eq!(drained["records"].as_array().map_or(0, Vec::len), 4);
    assert_eq!(
        drained["records"][2]["payload"]["event"]["data"]["target"],
        "next-turn"
    );
    assert_eq!(
        drained["records"][3]["payload"]["event"]["data"]["target"],
        "next-step"
    );
}
#[test]
fn create_append_flush_mirror_round_trip() {
    let root = temp_root("round-trip");
    let mut service = make_service_at(root.path());
    let reply = call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    assert_eq!(reply["sessionId"], "s1");

    let appended = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "user/message",
            "data": user_message("hi"), "surfaceOp": "append"
        }),
    )
    .expect("append surface");
    assert_eq!(appended["event"]["seq"], 0);
    assert_eq!(appended["event"]["type"], "user/message");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append log-only");

    let flushed = call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("flush");
    assert_eq!(flushed["participated"], true);

    let handle = service
        .backend()
        .open(&SessionId::new("s1"), SessionAccess::Read)
        .expect("read open");
    let read = handle.read(0, ALL).expect("read");
    assert_eq!(read.events.len(), 2);
    assert_eq!(handle.header().cwd.as_deref(), Some("/repo"));

    let drained = call(&mut service, METHOD_SESSION_DRAIN, &serde_json::json!({})).expect("drain");
    let kinds: Vec<&str> = drained["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|record| record["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(kinds, vec!["created", "event", "event", "flush"]);
    assert_eq!(
        drained["records"][1]["payload"]["event"]["type"],
        "user/message"
    );
    assert_eq!(drained["records"][1]["payload"]["sessionId"], "s1");
    assert_eq!(drained["cursors"]["s1"], 4);

    let again = call(
        &mut service,
        METHOD_SESSION_DRAIN,
        &serde_json::json!({ "cursors": { "s1": 4 } }),
    )
    .expect("second drain");
    assert_eq!(again["records"], serde_json::json!([]));
}

#[test]
fn read_returns_slice_header_and_refuses_out_of_range() {
    let root = temp_root("read");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append 0");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
    )
    .expect("append 1");

    let full = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("full read");
    assert_eq!(full["total"], 2);
    assert_eq!(full["inheritedEventCount"], 0);
    assert_eq!(full["header"]["cwd"], "/repo");
    let types: Vec<&str> = full["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["type"].as_str().expect("type"))
        .collect();
    assert_eq!(types, vec!["turn/start", "turn/end"]);

    let tail = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({ "id": "s1", "from": 1 }),
    )
    .expect("tail read");
    assert_eq!(tail["total"], 2);
    assert_eq!(tail["events"][0]["type"], "turn/end");
    assert_eq!(tail["events"].as_array().expect("events").len(), 1);

    let empty = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({ "id": "s1", "from": 2, "to": 2 }),
    )
    .expect("empty slice");
    assert_eq!(empty["events"], serde_json::json!([]));
    assert_eq!(empty["total"], 2);

    let beyond = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({ "id": "s1", "from": 1, "to": 3 }),
    )
    .expect_err("to beyond total");
    assert_eq!(beyond, "session read range 1..3 is outside the log (0..2)");
    let inverted = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({ "id": "s1", "from": 1, "to": 0 }),
    )
    .expect_err("inverted range");
    assert_eq!(
        inverted,
        "session read range 1..0 is outside the log (0..2)"
    );
    let absent = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({ "id": "nope" }),
    )
    .expect_err("absent session");
    assert_eq!(absent, "session \"nope\" is not live in this store");
}

#[test]
fn read_filters_event_types_metadata_and_data_fields() {
    let root = temp_root("read-projection");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append 0");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
    )
    .expect("append 1");

    let filtered = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({
            "id": "s1",
            "types": ["turn/end"],
            "includeSurface": false,
        }),
    )
    .expect("filtered read");
    assert_eq!(filtered["total"], 2);
    assert_eq!(filtered["header"]["cwd"], "/repo");
    assert_eq!(filtered["surface"], serde_json::json!([]));
    assert_eq!(
        filtered["events"]
            .as_array()
            .expect("events")
            .iter()
            .map(|event| event["type"].as_str().expect("type"))
            .collect::<Vec<_>>(),
        vec!["turn/end"]
    );

    let meta_only = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({
            "id": "s1",
            "includeEvents": false,
            "includeSurface": false,
        }),
    )
    .expect("metadata read");
    assert_eq!(meta_only["total"], 2);
    assert_eq!(meta_only["header"]["cwd"], "/repo");
    assert_eq!(meta_only["events"], serde_json::json!([]));
    assert_eq!(meta_only["surface"], serde_json::json!([]));
    let bad_types = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({ "id": "s1", "types": "turn/end" }),
    )
    .expect_err("types must be an array");
    assert!(bad_types.contains("types must be an array of strings"));

    let projected = call(
        &mut service,
        METHOD_SESSION_READ,
        &serde_json::json!({
            "id": "s1",
            "types": ["turn/end"],
            "includeSurface": false,
            "dataFields": { "turn/end": [] },
        }),
    )
    .expect("projected read");
    let event = &projected["events"][0];
    assert_eq!(event["type"], "turn/end");
    assert_eq!(event["seq"], 1);
    assert_eq!(event["data"], serde_json::json!({}));
    assert!(event.get("time").is_some());
}

/// The request-context arm returns the folded last `request/context`
/// (null before any such event), and the system-nodes arm returns only
/// the surviving `system/message` surface nodes — never the
/// user/assistant/tool-result transcript or log-only rows.
#[test]
fn request_context_and_system_nodes_arms_serve_the_folded_views() {
    let root = temp_root("req-context");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    let id = "s1".to_owned();

    let before = call(
        &mut service,
        METHOD_REQUEST_CONTEXT,
        &serde_json::json!({ "id": id }),
    )
    .expect("before any context");
    assert_eq!(before["context"], serde_json::Value::Null);

    // A surface system node, a surface user message, and a log-only
    // context event. Only the system node belongs on the system-nodes
    // wire; the user message (transcript) and the context row must not.
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": id, "type": "system/message", "data": { "turn": 1, "step": 1, "message": { "role": "system", "id": "sys-1", "content": [{ "type": "text", "text": "be brief" }], "source": { "kind": "system-prompt" } } }, "surfaceOp": "append" }),
    )
    .expect("system message");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": id, "type": "user/message", "data": user_message("hi"), "surfaceOp": "append" }),
    )
    .expect("user message");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": id, "type": "request/context", "data": { "provider": "p", "model": "m", "contextWindow": 1000 } }),
    )
    .expect("context");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": id, "type": "request/context", "data": { "provider": "p", "model": "m2", "contextWindow": 2000 } }),
    )
    .expect("context 2");

    let after = call(
        &mut service,
        METHOD_REQUEST_CONTEXT,
        &serde_json::json!({ "id": id }),
    )
    .expect("last context wins");
    assert_eq!(after["context"]["model"], "m2");
    assert_eq!(after["context"]["contextWindow"], 2000);

    // The system-nodes arm carries only the system message: the user
    // transcript row and the two log-only context rows never cross it.
    let nodes = call(
        &mut service,
        METHOD_SYSTEM_NODES,
        &serde_json::json!({ "id": id }),
    )
    .expect("system nodes");
    let types: Vec<&str> = nodes["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["type"].as_str().expect("type"))
        .collect();
    assert_eq!(types, vec!["system/message"]);
}

/// The request-header face folds the log's latest header snapshot
/// (null before the first header) and refuses a non-live session
/// (the Q16b-1A route-gate seam).
#[test]
fn request_header_folds_the_latest_snapshot() {
    let root = temp_root("req-header");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("creates");
    let id = "s1".to_owned();

    let before = call(
        &mut service,
        METHOD_REQUEST_HEADER,
        &serde_json::json!({ "id": id }),
    )
    .expect("before any request");
    assert_eq!(before["header"], serde_json::Value::Null);

    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": id, "type": "request/header", "data": { "header": { "config": { "provider": "p", "model": "first" } }, "reason": "initial" } }),
    )
    .expect("header 0");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": id, "type": "request/header", "data": { "header": { "config": { "provider": "p", "model": "second" } }, "reason": "change" } }),
    )
    .expect("header 1");

    let routed = call(
        &mut service,
        METHOD_REQUEST_HEADER,
        &serde_json::json!({ "id": id }),
    )
    .expect("latest header");
    assert_eq!(routed["header"]["config"]["model"], "second");

    let absent = call(
        &mut service,
        METHOD_REQUEST_HEADER,
        &serde_json::json!({ "id": "nope" }),
    )
    .expect_err("absent session");
    assert_eq!(absent, "session \"nope\" is not live in this store");
}

#[test]
fn veto_rolls_back_without_residue() {
    let root = temp_root("veto");
    let mut service = make_service_at(root.path());
    let gate = service.store_mut().subscribe_created(Arc::new(|id| {
        if id.as_str() == "s-v" {
            Err("veto!".to_owned())
        } else {
            Ok(())
        }
    }));
    let error = call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s-v", "meta": { "cwd": "/repo" } }),
    )
    .expect_err("vetoed");
    assert_eq!(error, "veto!");

    // The created edge fired before the veto; the rollback still pairs
    // the disposal edge (dsh mark-before-emit).
    let drained = call(&mut service, METHOD_SESSION_DRAIN, &serde_json::json!({})).expect("drain");
    let kinds: Vec<&str> = drained["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|record| record["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(kinds, vec!["created", "disposed"]);

    // No residue: nothing stat-able, nothing pending — the id is free.
    let snapshot = service
        .backend()
        .stat(&SessionId::new("s-v"))
        .expect("stat");
    assert!(snapshot.is_none());
    assert!(service.store().get(&SessionId::new("s-v")).is_none());

    service.store_mut().unsubscribe(gate);
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s-v", "meta": { "cwd": "/repo" } }),
    )
    .expect("same id recreates");
}

#[test]
fn append_rejection_family() {
    let root = temp_root("reject");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("create");
    let error = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "user/message", "data": user_message("hi")
        }),
    )
    .expect_err("surface without marker");
    assert!(error.contains("is surface-eligible and requires a surfaceOp marker"));
    let error = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "turn/start",
            "data": { "turn": 0 }, "surfaceOp": "append"
        }),
    )
    .expect_err("non-surface with marker");
    assert!(error.contains("is not surface-eligible and cannot carry surfaceOp"));
    let error = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "plugin:alpha/beta",
            "data": {}, "surfaceOp": "append"
        }),
    )
    .expect_err("plugin with marker");
    assert!(error.contains("cannot carry surface metadata"));
    let error = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "turn/start",
            "data": { "turn": 0 }, "sourceEventSeqs": [0]
        }),
    )
    .expect_err("sources without marker");
    assert!(error.contains("cannot carry sourceEventSeqs without a surfaceOp"));
    let error = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "user/message", "data": { "turn": 0 }
        }),
    )
    .expect_err("data shape mismatch");
    assert!(error.contains("user/message"));
}

/// A beyond-cap member inside `session.append` sourceEventSeqs is a
/// range violation and must not be mislabeled as a shape violation
/// (`must be a seq array`); the offending value rides in the message
/// (Phase 7 gate finding, foundation.md item 9 adjacent).
#[test]
fn append_source_event_seqs_beyond_the_safe_integer_cap_reads_as_a_range_violation() {
    let root = temp_root("append_cap_range");
    let mut service = make_service_at(root.path());
    let error = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "turn/start",
            "data": { "turn": 0 }, "surfaceOp": "append",
            "sourceEventSeqs": [9_007_199_254_740_992_u64]
        }),
    )
    .expect_err("beyond-cap member");
    assert!(
        error.contains(
            "sourceEventSeqs SessionSeq must be a non-negative safe integer, got 9007199254740992"
        ),
        "range violation must carry the SessionSeq refusal with the value, got: {error}"
    );
    assert!(
        !error.contains("must be a seq array"),
        "range violation must not be mislabeled as a shape violation, got: {error}"
    );
}

/// The dsh disposal tail: dispose releases the store entry and the
/// write lease, so the same service can resume the same id afterwards.
///
/// The old shape kept every `DetachHandle` nowhere, so `dispose` could
/// not run and a resume hit `AlreadyOwned` until process exit (the ACP
/// `session/close` -> `session/resume` combination, P0).
#[test]
fn dispose_releases_the_lease_so_resume_reopens_in_process() {
    let root = temp_root("dispose");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append");
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("flush");

    // The defect this pins: without the disposal tail the write lease
    // outlives the close, so a resume of the same id refuses.
    let refusal = call(
        &mut service,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("a live session still owns the write lease");
    assert!(
        refusal.contains("already owned") && refusal.starts_with("session/writer-held: "),
        "the refusal names the write lease: {refusal}"
    );

    let disposed = call(
        &mut service,
        METHOD_SESSION_DISPOSE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("dispose");
    assert_eq!(disposed["disposed"], true);
    assert!(
        service.store().get(&SessionId::new("s1")).is_none(),
        "the disposal removed the store entry"
    );

    // The disposal edge is on the mirror lane (the pump relays it), and
    // the write lease is gone, so the same service reopens the id.
    let resumed = call(
        &mut service,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("resume after dispose");
    assert_eq!(resumed["sessionId"], "s1");
    assert!(service.store().get(&SessionId::new("s1")).is_some());

    // A second dispose of the unknown id is a no-op, not an error: the
    // agent-side tail can follow a failed create.
    let again = call(
        &mut service,
        METHOD_SESSION_DISPOSE,
        &serde_json::json!({ "id": "nope" }),
    )
    .expect("unknown id is a no-op");
    assert_eq!(again["disposed"], false);
}

#[test]
fn plugin_record_round_trip() {
    let root = temp_root("plugin-record");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    let reply = call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "plugin:alpha/beta", "data": { "k": 1 } }),
    )
    .expect("plugin record");
    assert_eq!(reply["event"]["ignorable"], true);
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("flush");
    let handle = service
        .backend()
        .open(&SessionId::new("s1"), SessionAccess::Read)
        .expect("read open");
    let read = handle.read(0, ALL).expect("read");
    assert_eq!(read.events.len(), 1);
    assert_eq!(read.events[0].event_type(), "plugin:alpha/beta");
}

/// P1-8: a resumed session must carry the ordinary constructor end-seed
/// marker. Two consumers depend on it — the compaction stale-owner check
/// (`latest_end_seed_seq > unmatched_start_seq`) and the permission-preset
/// fold (`seeded`) — so a resume that omits it leaves a crashed compaction
/// permanently busy and lets a resumed session be treated as brand new.
#[test]
fn resume_appends_the_ordinary_end_seed_marker() {
    let root = temp_root("resume-marker");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "m1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "m1", "type": "turn/start", "data": { "turn": 1 }
        }),
    )
    .expect("turn start");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "m1", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
    )
    .expect("turn end");
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "m1" }),
    )
    .expect("flush");
    service.teardown().expect("teardown");
    drop(service);

    let mut resumed = make_service_at(root.path());
    call(
        &mut resumed,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "m1" }),
    )
    .expect("resume");
    let live = resumed.store().get(&SessionId::new("m1")).expect("live");
    let types: Vec<&str> = live.events().iter().map(SessionEvent::event_type).collect();
    assert_eq!(
        types.last().copied(),
        Some("session/end-seed"),
        "resume must close the log with the ordinary marker, got {types:?}"
    );
    // The marker is untagged: an `inherited` flag here would claim a fork
    // cut this session never had, and the reader refuses an unseeded log
    // carrying a tagged marker.
    let last = live.events().last().expect("marker");
    let SessionEventData::SessionEndSeed(data) = &last.data else {
        panic!("last event must be the end-seed marker");
    };
    assert!(
        data.inherited.is_none(),
        "the resume marker is untagged, not an inherited cut"
    );
    // A second resume of the same stored log is refused by the write
    // claim, so the marker is appended exactly once per lifecycle.
    let error = call(
        &mut resumed,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "m1" }),
    )
    .expect_err("second resume");
    assert!(error.starts_with("session/writer-held: "), "{error}");
}

/// The resume write must start past what the handle already stores: the
/// seed itself was just read back from disk, so replaying it re-emits
/// stored seqs and the contiguous append check refuses with
/// `expected N at index 0, got N+1`. This pins the fix that keeps only the
/// constructor's own suffix on the wire.
#[test]
fn resume_persists_only_the_constructor_suffix() {
    let root = temp_root("resume-suffix");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "sf1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "sf1", "type": "turn/start", "data": { "turn": 1 }
        }),
    )
    .expect("turn start");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "sf1", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
    )
    .expect("turn end");
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "sf1" }),
    )
    .expect("flush");
    service.teardown().expect("teardown");
    drop(service);

    let mut resumed = make_service_at(root.path());
    call(
        &mut resumed,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "sf1" }),
    )
    .expect("resume with an existing stored log");
    // Flushing the resumed session must succeed: a full-seed replay would
    // fail the contiguous append check here instead.
    call(
        &mut resumed,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "sf1" }),
    )
    .expect("flush after resume");
    service = resumed;
    service.teardown().expect("teardown twice");
    drop(service);

    // Reopen and confirm the on-disk log is dense and ends in the marker.
    let mut reopened = make_service_at(root.path());
    call(
        &mut reopened,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "sf1" }),
    )
    .expect("reopen");
    let live = reopened.store().get(&SessionId::new("sf1")).expect("live");
    let seqs: Vec<u64> = live.events().iter().map(|event| event.seq.get()).collect();
    assert_eq!(
        seqs,
        (0..seqs.len() as u64).collect::<Vec<_>>(),
        "the stored log stays dense across resume+flush cycles"
    );
    assert_eq!(
        live.events().last().map(SessionEvent::event_type),
        Some("session/end-seed"),
        "the marker survives the round trip"
    );
}

/// The marker is not re-appended when the stored log already ends in one,
/// which is what makes a resume of a resumed-and-flushed session stable.
#[test]
fn resume_does_not_duplicate_an_existing_end_seed() {
    let root = temp_root("resume-marker-once");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "m2", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "m2", "type": "session/end-seed", "data": {}
        }),
    )
    .expect("marker");
    for _ in 0..2 {
        call(
            &mut service,
            METHOD_SESSION_FLUSH,
            &serde_json::json!({ "id": "m2" }),
        )
        .expect("flush");
        service.teardown().expect("teardown");
        drop(service);
        service = make_service_at(root.path());
        call(
            &mut service,
            METHOD_SESSION_RESUME,
            &serde_json::json!({ "id": "m2" }),
        )
        .expect("resume");
    }
    let live = service.store().get(&SessionId::new("m2")).expect("live");
    let markers = live
        .events()
        .iter()
        .filter(|event| event.event_type() == "session/end-seed")
        .count();
    assert_eq!(markers, 1, "a resume must not stack markers: {markers}");
}

#[test]
fn resume_repairs_interrupted_turn() {
    let root = temp_root("resume");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append");
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("flush");
    service.teardown().expect("teardown");
    drop(service);

    let mut resumed = make_service_at(root.path());
    call(
        &mut resumed,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("resume");
    let live = resumed.store().get(&SessionId::new("s1")).expect("live");
    // turn/start + the synthetic turn/end closer + the ordinary end-seed
    // marker the dsh restore constructor appends (the log did not end in
    // one), in that order.
    assert_eq!(live.seq(), 3);
    assert_eq!(
        live.event_at(1).map(SessionEvent::event_type),
        Some("turn/end")
    );
    assert_eq!(
        live.event_at(2).map(SessionEvent::event_type),
        Some("session/end-seed")
    );

    // A live session refuses a second resume; another claimant refuses
    // while the resumed handle holds the write claim.
    let error = call(
        &mut resumed,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("double resume");
    assert!(error.contains("already owned"));
    let mut third = make_service_at(root.path());
    let error = call(
        &mut third,
        METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("concurrent claim");
    assert!(error.contains("already owned"));
}

#[test]
fn fork_stores_child_and_inherits() {
    let root = temp_root("fork");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "user/message",
            "data": user_message("hi"), "surfaceOp": "append"
        }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "p" }),
    )
    .expect("flush");

    let reply = call(
        &mut service,
        METHOD_SESSION_FORK,
        &serde_json::json!({ "source": "p", "childId": "c1", "boundary": 1 }),
    )
    .expect("fork");
    assert_eq!(reply["sessionId"], "c1");
    // The seed carries the fork protocol: the inherited prefix, the
    // tagged end-seed cut marker, and the forked closer for the open
    // turn the boundary cut (build_fork_seed).
    let child = service.store().get(&SessionId::new("c1")).expect("child");
    let child_types: Vec<&str> = child
        .events()
        .iter()
        .map(SessionEvent::event_type)
        .collect();
    assert_eq!(
        child_types,
        vec!["turn/start", "user/message", "session/end-seed", "turn/end"]
    );
    assert_eq!(child.inherited_event_count(), 2);

    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "c1" }),
    )
    .expect("child flush");
    let handle = service
        .backend()
        .open(&SessionId::new("c1"), SessionAccess::Read)
        .expect("child read open");
    assert!(handle.header().is_seeded);
    // An ordinary fork is an independent Session: no recorded lineage.
    assert_eq!(handle.header().parent_session, None);
    assert_eq!(handle.inherited_event_count(), 2);
}

#[test]
fn fork_mints_child_when_absent() {
    let root = temp_root("fork-mint");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    let reply = call(
        &mut service,
        METHOD_SESSION_FORK,
        &serde_json::json!({ "source": "p" }),
    )
    .expect("fork mints");
    let child = SessionId::new(reply["sessionId"].as_str().expect("id"));
    let live = service.store().get(&child).expect("minted child live");
    assert_eq!(
        live.seq(),
        1,
        "the empty-source fork carries its inherited marker"
    );
    assert!(matches!(
        &live.events()[0].data,
        fr_wire::event::SessionEventData::SessionEndSeed(data) if data.inherited.is_some()
    ));
    assert_eq!(live.header().parent_session, None);
}

#[test]
fn fork_seed_cuts_an_explicit_boundary_and_marks_the_seed() {
    let root = temp_root("fork-seed-explicit");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "user/message",
            "data": user_message("hi"), "surfaceOp": "append"
        }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
        serde_json::json!({ "id": "p", "type": "session/title", "data": { "title": "after" } }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    let reply = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p", "boundary": 2 }),
    )
    .expect("fork seed");
    assert_eq!(reply["inheritedEventCount"], 3);
    assert_eq!(reply["parentSession"], "p");
    assert_eq!(reply["cwd"], "/repo");
    let seed = reply["seed"].as_array().expect("seed array");
    let last = seed.last().expect("seed non-empty");
    assert_eq!(last["type"], "session/end-seed");
    assert_eq!(last["data"]["inherited"], true);
}

#[test]
fn fork_seed_closes_an_open_turn_with_forked_closers() {
    let root = temp_root("fork-seed-closers");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "user/message",
            "data": user_message("hi"), "surfaceOp": "append"
        }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    let reply = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p", "boundary": 1 }),
    )
    .expect("fork seed");
    assert_eq!(reply["inheritedEventCount"], 2);
    let seed = reply["seed"].as_array().expect("seed array");
    let marker = seed
        .iter()
        .position(|row| row["type"] == "session/end-seed")
        .expect("marker present");
    assert_eq!(marker, 2, "the marker sits right after the copied prefix");
    let closer = seed.last().expect("closer");
    assert_eq!(closer["type"], "turn/end");
    assert_eq!(closer["data"]["reason"]["kind"], "forked");
}

#[test]
fn fork_seed_default_boundary_swallows_standalone_tail_events() {
    let root = temp_root("fork-seed-default-tail");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
        serde_json::json!({ "id": "p", "type": "session/title", "data": { "title": "after" } }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    let reply = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p" }),
    )
    .expect("fork seed");
    assert_eq!(
        reply["inheritedEventCount"], 3,
        "the standalone session/title after the completed turn stays in the prefix"
    );
}

#[test]
fn fork_seed_default_boundary_stops_at_the_next_turn_start() {
    let root = temp_root("fork-seed-default-stop");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 2 } }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    let reply = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p" }),
    )
    .expect("fork seed");
    assert_eq!(
        reply["inheritedEventCount"], 2,
        "the next turn/start is not swallowed into the prefix"
    );
}

#[test]
fn fork_seed_default_boundary_stops_at_pending_input() {
    let root = temp_root("fork-seed-default-pending");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
        serde_json::json!({
            "id": "p", "type": "user/message",
            "data": user_message("queued"), "surfaceOp": "append"
        }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    let reply = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p" }),
    )
    .expect("fork seed");
    assert_eq!(
        reply["inheritedEventCount"], 2,
        "an appended user/message is not swallowed into the prefix"
    );
}

#[test]
fn fork_seed_reports_no_completed_turn() {
    let root = temp_root("fork-seed-no-turn");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append");
    let error = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p" }),
    )
    .expect_err("no completed turn");
    assert_eq!(error, "session \"p\" has no completed turn to fork from");
}

#[test]
fn fork_seed_rejects_a_boundary_past_the_log() {
    let root = temp_root("fork-seed-past");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    let error = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p", "boundary": 999 }),
    )
    .expect_err("past the log");
    assert_eq!(
        error,
        "event 999 does not exist in session \"p\" (last seq: 1)"
    );
}

#[test]
fn fork_seed_reads_a_cold_source_without_writing_it() {
    let root = temp_root("fork-seed-cold");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "p", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    for body in [
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "user/message",
            "data": user_message("hi"), "surfaceOp": "append"
        }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "p" }),
    )
    .expect("flush");
    service.teardown().expect("teardown");
    drop(service);

    let mut cold = make_service_at(root.path());
    let reply = call(
        &mut cold,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p" }),
    )
    .expect("cold fork seed");
    assert_eq!(reply["inheritedEventCount"], 3);
    assert!(
        cold.store().get(&SessionId::new("p")).is_none(),
        "the cold read must not make the source live"
    );
    let stored = cold
        .backend()
        .cold_read(&SessionId::new("p"))
        .expect("cold read")
        .expect("still stored");
    assert_eq!(stored.events.len(), 3, "the port must not write the source");
}

#[test]
fn fork_seed_inherits_the_source_preset_advanced_by_a_selection() {
    // The creation header names "reviewer"; a later `agent-preset/selected`
    // switches to "review"; the child must inherit the CURRENT preset (the
    // dsh `presetForObservation` reads the projected value, not the header).
    let root = temp_root("fork-seed-preset");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({
            "id": "p",
            "meta": { "cwd": "/repo", "agentPreset": "reviewer" }
        }),
    )
    .expect("create");
    for body in [
        serde_json::json!({
            "id": "p", "type": "agent-preset/selected",
            "data": { "agentPreset": "review" }
        }),
        serde_json::json!({ "id": "p", "type": "turn/start", "data": { "turn": 1 } }),
        serde_json::json!({
            "id": "p", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } }
        }),
    ] {
        call(&mut service, METHOD_SESSION_APPEND, &body).expect("append");
    }
    let reply = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "p" }),
    )
    .expect("fork seed");
    assert_eq!(reply["agentPreset"], "review");
}

#[test]
fn fork_seed_reports_a_missing_source() {
    let root = temp_root("fork-seed-missing");
    let mut service = make_service_at(root.path());
    let error = call(
        &mut service,
        METHOD_SESSION_FORK_SEED,
        &serde_json::json!({ "source": "nope" }),
    )
    .expect_err("missing source");
    assert_eq!(error, "session \"nope\" not found");
}

#[test]
fn restore_rebuilds_in_memory_without_persistence() {
    let root = temp_root("restore");
    let mut service = make_service_at(root.path());
    // The dsh constructor refuses an inherited cut whose next event is
    // not the tagged marker: the marker sits at the cut index, so the
    // seed leads with the copied event and marks the cut behind it.
    call(
        &mut service,
        METHOD_SESSION_RESTORE,
        &serde_json::json!({
            "id": "r1", "meta": { "cwd": "/repo", "isSeeded": true }, "inheritedEventCount": 1,
            "seed": [
                { "type": "turn/start", "seq": 0, "time": 5, "data": { "turn": 0 } },
                { "type": "session/end-seed", "seq": 1, "time": 6, "data": { "inherited": true } }
            ]
        }),
    )
    .expect("restore");
    let live = service.store().get(&SessionId::new("r1")).expect("live");
    assert_eq!(live.seq(), 2);
    assert_eq!(live.inherited_event_count(), 1);
    let snapshot = service.backend().stat(&SessionId::new("r1")).expect("stat");
    assert!(snapshot.is_none());
}

#[test]
fn drain_cursor_floors_are_per_session() {
    let root = temp_root("drain");
    let mut service = make_service_at(root.path());
    for id in ["a", "b"] {
        call(
            &mut service,
            METHOD_SESSION_CREATE,
            &serde_json::json!({ "id": id }),
        )
        .expect("create");
    }
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "a", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append a1");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "a", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
    )
    .expect("append a2");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "b", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("append b1");

    // a's floor 2 drops a's created(1) and first event(2) but keeps its
    // second event(3); b's lane is untouched.
    let drained = call(
        &mut service,
        METHOD_SESSION_DRAIN,
        &serde_json::json!({ "cursors": { "a": 2 } }),
    )
    .expect("drain");
    let seen: Vec<(String, &str, u64)> = drained["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|record| {
            (
                record["sessionId"].as_str().expect("id").to_owned(),
                record["kind"].as_str().expect("kind"),
                record["cursor"].as_u64().expect("cursor"),
            )
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            ("b".to_owned(), "created", 1),
            ("a".to_owned(), "event", 3),
            ("b".to_owned(), "event", 2),
        ]
    );
    assert_eq!(drained["cursors"]["a"], 3);
    assert_eq!(drained["cursors"]["b"], 2);

    let emptied = call(
        &mut service,
        METHOD_SESSION_DRAIN,
        &serde_json::json!({ "cursors": { "a": 3, "b": 2 } }),
    )
    .expect("second drain");
    assert_eq!(emptied["records"], serde_json::json!([]));
}

#[test]
fn unknown_methods_and_malformed_payloads_fail_with_text() {
    let root = temp_root("unknown");
    let mut service = make_service_at(root.path());
    let error = dispatch(99, b"{}", &mut service).expect_err("unknown method");
    assert!(error.contains("unknown session-persistence method 99"));
    let error = dispatch(METHOD_SESSION_FLUSH, b"not json", &mut service).expect_err("bad json");
    assert!(error.contains("session service payload must be JSON"));
}
#[test]
fn service_face_constants_match_the_wire_table() {
    use super::{
        METHOD_DECLARE_EVENT_TYPES, METHOD_DECLARE_EVENT_TYPES_ENSURE, METHOD_DESCRIBE,
        METHOD_SESSION_APPEND, METHOD_SESSION_CREATE, METHOD_SESSION_DRAIN, METHOD_SESSION_FLUSH,
        METHOD_SESSION_FORK, METHOD_SESSION_READ, METHOD_SESSION_RESTORE, METHOD_SESSION_RESUME,
        SERVICE_NAME,
    };
    use fr_wire::services::session_persistence as wire;
    assert_eq!(SERVICE_NAME, wire::SERVICE_NAME);
    assert_eq!(METHOD_DECLARE_EVENT_TYPES, wire::METHOD_DECLARE_EVENT_TYPES);
    assert_eq!(
        METHOD_DECLARE_EVENT_TYPES_ENSURE,
        wire::METHOD_DECLARE_EVENT_TYPES_ENSURE
    );
    assert_eq!(METHOD_DESCRIBE, wire::METHOD_DESCRIBE);
    assert_eq!(METHOD_SESSION_CREATE, wire::METHOD_SESSION_CREATE);
    assert_eq!(METHOD_SESSION_APPEND, wire::METHOD_SESSION_APPEND);
    assert_eq!(METHOD_SESSION_FLUSH, wire::METHOD_SESSION_FLUSH);
    assert_eq!(METHOD_SESSION_FORK, wire::METHOD_SESSION_FORK);
    assert_eq!(METHOD_SESSION_RESUME, wire::METHOD_SESSION_RESUME);
    assert_eq!(METHOD_SESSION_RESTORE, wire::METHOD_SESSION_RESTORE);
    assert_eq!(METHOD_SESSION_DISPOSE, wire::METHOD_SESSION_DISPOSE);
    assert_eq!(METHOD_SESSION_DRAIN, wire::METHOD_SESSION_DRAIN);
    assert_eq!(METHOD_SESSION_READ, wire::METHOD_SESSION_READ);
    assert_eq!(super::METHOD_PERSISTED_LIST, wire::METHOD_PERSISTED_LIST);
    assert_eq!(super::METHOD_PERSISTED_STAT, wire::METHOD_PERSISTED_STAT);
    assert_eq!(
        super::METHOD_PERSISTED_IDENTITY,
        wire::METHOD_PERSISTED_IDENTITY
    );
    assert_eq!(
        super::METHOD_PERSISTED_CAPABILITIES,
        wire::METHOD_PERSISTED_CAPABILITIES
    );
    assert_eq!(
        super::METHOD_PERSISTED_RESERVE_DELETION,
        wire::METHOD_PERSISTED_RESERVE_DELETION
    );
    assert_eq!(
        super::METHOD_PERSISTED_RESERVATION_DELETE,
        wire::METHOD_PERSISTED_RESERVATION_DELETE
    );
    assert_eq!(
        super::METHOD_PERSISTED_RESERVATION_RELEASE,
        wire::METHOD_PERSISTED_RESERVATION_RELEASE
    );
    assert_eq!(
        super::METHOD_PERSISTED_COLD_READ,
        wire::METHOD_PERSISTED_COLD_READ
    );
    assert_eq!(
        super::METHOD_PERSISTED_DELETE,
        wire::METHOD_PERSISTED_DELETE
    );
    assert_eq!(
        super::METHOD_PERSISTED_COLD_APPEND,
        wire::METHOD_PERSISTED_COLD_APPEND
    );
    assert_eq!(super::METHOD_REQUEST_CONTEXT, wire::METHOD_REQUEST_CONTEXT);
    assert_eq!(super::METHOD_SYSTEM_NODES, wire::METHOD_SYSTEM_NODES);
}

/// Stores one session whose log ends on an open turn (the
/// persisted-face fixtures' builder; the flush checkpoints the open
/// tail the same way a crashed writer would).
pub(super) fn store_session(service: &mut SessionService, id: &str) {
    call(
        service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": id, "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": id, "type": "user/message",
            "data": user_message("stored text"), "surfaceOp": "append"
        }),
    )
    .expect("append");
    call(
        service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": id, "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("open turn");
    call(
        service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": id }),
    )
    .expect("flush");
}

/// Stores and disposes one session with an explicit header meta so cascade
/// deletion can exercise subagent and fork lineage.
pub(super) fn store_disposed_session(
    service: &mut SessionService,
    id: &str,
    meta: &serde_json::Value,
) {
    call(
        service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": id, "meta": meta }),
    )
    .expect("create");
    call(
        service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": id, "type": "user/message",
            "data": user_message("stored text"), "surfaceOp": "append"
        }),
    )
    .expect("append");
    call(
        service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": id }),
    )
    .expect("flush");
    call(
        service,
        METHOD_SESSION_DISPOSE,
        &serde_json::json!({ "id": id }),
    )
    .expect("dispose");
}

#[test]
fn persisted_list_answers_stored_headers_and_empty_deployments() {
    let root = temp_root("persisted-list");
    let mut service = make_service_at(root.path());
    let empty = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("empty listing");
    assert_eq!(empty["sessions"], serde_json::json!([]));

    store_session(&mut service, "s1");
    let listing = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("listing");
    let rows = listing["sessions"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["header"]["id"], "s1");
    assert_eq!(rows[0]["header"]["cwd"], "/repo");
}

#[test]
fn persisted_stat_answers_one_header_and_absence() {
    let root = temp_root("persisted-stat");
    let mut service = make_service_at(root.path());
    let absent = call(
        &mut service,
        super::METHOD_PERSISTED_STAT,
        &serde_json::json!({ "id": "gone" }),
    )
    .expect("stat absence");
    assert_eq!(absent, serde_json::json!({}));
    store_session(&mut service, "s1");
    let reply = call(
        &mut service,
        super::METHOD_PERSISTED_STAT,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("stat");
    assert_eq!(reply["header"]["id"], "s1");
    assert_eq!(reply["header"]["cwd"], "/repo");
}

#[test]
fn persisted_cold_read_answers_balanced_log_and_absence() {
    let root = temp_root("persisted-cold");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "gone" }),
    )
    .expect("absence");

    store_session(&mut service, "s1");
    let reply = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("cold read");
    let log = &reply["log"];
    assert_eq!(log["header"]["id"], "s1");
    assert_eq!(log["inheritedEventCount"], 0);
    let events = log["events"].as_array().expect("events");
    let types: Vec<&str> = events
        .iter()
        .map(|event| event["type"].as_str().expect("type"))
        .collect();
    assert_eq!(
        types.last().copied(),
        Some("turn/end"),
        "the interrupted closer balances the open turn: {types:?}"
    );
    assert_eq!(types.first().copied(), Some("user/message"));
    assert!(
        log.get("total").is_none(),
        "the legacy {{id}} reply keeps its exact shape"
    );
    assert!(
        log.get("revision").is_none(),
        "the legacy {{id}} reply keeps its exact shape"
    );

    let probe = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1", "includeEvents": false }),
    )
    .expect("cold probe");
    assert_eq!(
        probe["log"]["total"],
        serde_json::json!(events.len() as u64)
    );
    assert_eq!(probe["log"]["events"], serde_json::json!([]));
    assert_eq!(probe["log"]["header"]["id"], "s1");
    let revision = probe["log"]["revision"]
        .as_str()
        .expect("paged cold read reports its artifact revision");
    assert_ne!(revision, "");

    let page = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1", "from": 1, "to": 2 }),
    )
    .expect("cold page");
    let page_events = page["log"]["events"].as_array().expect("page events");
    assert_eq!(page_events.len(), 1);
    assert_eq!(page_events[0]["seq"], events[1]["seq"]);
    assert_eq!(page["log"]["total"], serde_json::json!(events.len() as u64));
    assert_eq!(page["log"]["revision"].as_str(), Some(revision));

    let tail_start = events.len() - 1;
    let tail = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1", "from": tail_start, "to": events.len() }),
    )
    .expect("closer-only cold tail");
    let tail_events = tail["log"]["events"].as_array().expect("tail events");
    assert_eq!(tail_events.len(), 1);
    assert_eq!(tail_events[0]["seq"], events[tail_start]["seq"]);
    assert_eq!(tail["log"]["revision"].as_str(), Some(revision));

    let outside = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1", "from": 0, "to": 99 }),
    )
    .expect_err("out-of-range page refuses");
    assert!(outside.contains("outside the log"), "{outside}");
}

#[test]
fn persisted_cold_read_filters_types_and_keeps_raw_total() {
    let root = temp_root("persisted-cold-filter");
    let mut service = make_service_at(root.path());
    store_session(&mut service, "s1");
    let raw = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("raw cold read");
    let raw_events = raw["log"]["events"].as_array().expect("raw events");
    let expected: Vec<serde_json::Value> = raw_events
        .iter()
        .filter(|event| event["type"] == "user/message")
        .cloned()
        .collect();
    let filtered = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1", "types": ["user/message"] }),
    )
    .expect("filtered cold read");
    let events = filtered["log"]["events"]
        .as_array()
        .expect("filtered events");
    assert_eq!(events, &expected);
    assert_eq!(
        filtered["log"]["total"],
        serde_json::json!(raw_events.len() as u64)
    );
    assert!(filtered["log"]["revision"].is_string());

    let probe = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1", "includeEvents": false, "types": ["user/message"] }),
    )
    .expect("filtered probe");
    assert_eq!(probe["log"]["events"], serde_json::json!([]));
    assert_eq!(
        probe["log"]["total"],
        serde_json::json!(raw_events.len() as u64)
    );
}

/// The cold append persists a log-only event on a stored session and
/// the value reads back through the cold read: the messageFeedback
/// write arm's postcondition. A declared plugin-owned type stays
/// verbatim (`Unknown` retention), an absent id refuses with the
/// persistence not-found family, and the live claim excludes the
/// arm until the dispose released it. The fixture log ends closed
/// (turn/end appended), so the cold read's balanced view and the
/// raw stored length agree — the dsh cold-read/cold-append seq
/// base split is invisible.
#[test]
fn persisted_cold_append_lands_and_reads_back() {
    let root = temp_root("persisted-cold-append");
    let mut service = make_service_at(root.path());
    service
        .declare_types(&["feedback/message-put".to_owned()])
        .expect("declare");
    let refused = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_APPEND,
        &serde_json::json!({
            "id": "gone", "type": "feedback/message-put",
            "data": { "sessionId": "gone", "item": {} },
        }),
    )
    .expect_err("absent id refuses");
    assert!(refused.contains("not found"), "{refused}");

    store_session(&mut service, "s1");
    call(
        &mut service,
        super::METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/end", "data": { "turn": 1, "reason": { "kind": "completed" } } }),
    )
    .expect("close turn");
    call(
        &mut service,
        super::METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("flush");
    let cold = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("cold read");
    let before = cold["log"]["events"].as_array().expect("events").len();
    // The cold arm takes the same single-writer lease the live owner
    // holds, so the created session's claim refuses first (the dsh
    // claimWrite exclusion) and the append lands after the dispose
    // released it.
    let claimed = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "feedback/message-put",
            "data": { "sessionId": "s1", "item": {} },
        }),
    )
    .expect_err("live claim refuses");
    assert!(claimed.contains("already owned"), "{claimed}");
    call(
        &mut service,
        super::METHOD_SESSION_DISPOSE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("dispose releases the claim");
    let reply = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "feedback/message-put",
            "data": {
                "sessionId": "s1",
                "item": { "messageId": "msg-1", "rating": "positive", "version": "v-1" },
            },
        }),
    )
    .expect("cold append");
    assert_eq!(reply["seq"], serde_json::json!(before as u64));

    let reread = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("reread");
    let events = reread["log"]["events"].as_array().expect("events");
    assert_eq!(events.len(), before + 1);
    let last = events.last().expect("appended event");
    assert_eq!(last["type"], serde_json::json!("feedback/message-put"));
    assert_eq!(last["seq"], serde_json::json!(before as u64));
    assert_eq!(
        last["data"]["item"]["messageId"],
        serde_json::json!("msg-1")
    );
}

/// The cold append's admission gates: an undeclared event type
/// refuses at the wire decode (before any lease is taken), and a
/// surface-eligible type without a marker refuses the log-only gate.
/// The write-lease exclusion itself is pinned by
/// [`Self::persisted_cold_append_lands_and_reads_back`] (the claim
/// refusal against a live session).
#[test]
fn persisted_cold_append_refuses_undeclared_and_ungated() {
    let root = temp_root("persisted-cold-append-gates");
    let mut service = make_service_at(root.path());
    store_session(&mut service, "s1");
    call(
        &mut service,
        super::METHOD_SESSION_DISPOSE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("dispose releases the claim");

    let undeclared = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "feedback/message-delete",
            "data": { "sessionId": "s1", "messageId": "msg-1" },
        }),
    )
    .expect_err("undeclared type refuses");
    assert!(undeclared.contains("unknown event type"), "{undeclared}");

    let surfaced = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_APPEND,
        &serde_json::json!({
            "id": "s1", "type": "user/message",
            "data": user_message("cold write"),
        }),
    )
    .expect_err("surface-eligible type refuses");
    assert!(surfaced.contains("surfaceOp"), "{surfaced}");
}

/// The export face answers the canonical JSONL text the backend
/// reads back: a physical header line (with `type` and the constant
/// version) plus one line per event, balanced by the interrupted-turn
/// closer, and the empty object for an absent session.
#[test]
fn persisted_export_text_answers_a_readable_log() {
    let root = temp_root("persisted-export");
    let mut service = make_service_at(root.path());
    let absent = call(
        &mut service,
        super::METHOD_PERSISTED_EXPORT_TEXT,
        &serde_json::json!({ "id": "gone" }),
    )
    .expect("absence");
    assert_eq!(absent, serde_json::json!({}));

    store_session(&mut service, "s1");
    let reply = call(
        &mut service,
        super::METHOD_PERSISTED_EXPORT_TEXT,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("export");
    let text = reply["text"]
        .as_str()
        .expect("the reply carries the log text");
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() >= 2, "header plus events: {text}");
    let header: serde_json::Value = serde_json::from_str(lines[0]).expect("header json");
    assert_eq!(
        header["type"],
        serde_json::json!("session"),
        "the exported header carries the physical discriminant"
    );
    assert_eq!(
        header["version"],
        serde_json::json!(fr_session_data_persisted::persist::SESSION_FORMAT_VERSION)
    );
    assert_eq!(header["delegationDepth"], serde_json::json!(0));
    assert!(text.ends_with('\n'), "the log ends with a newline");
    // The text is a log the backend reads back: strict scanning
    // recovers the same session and every event line is typed.
    let scan = fr_session_data_persisted::persist::read::scan_log(
        text.as_bytes(),
        fr_session_data_persisted::persist::read::Recovery::Strict,
        fr_session::vocabulary::EventVocabulary::core(),
    )
    .expect("the exported text scans as a stored log");
    assert_eq!(scan.meta.id.as_str(), "s1");
    let last = serde_json::from_str::<serde_json::Value>(lines.last().expect("last"))
        .expect("last line json");
    assert_eq!(
        last["type"],
        serde_json::json!("turn/end"),
        "the closer balances the open turn"
    );
}

/// The stored request-header face folds the cold log's last snapshot
/// and answers the empty object for an absent session (the ACP resume
/// route preference).
#[test]
fn persisted_request_header_folds_the_last_snapshot() {
    let root = temp_root("persisted-req-header");
    let mut service = make_service_at(root.path());
    let absent = call(
        &mut service,
        super::METHOD_PERSISTED_REQUEST_HEADER,
        &serde_json::json!({ "id": "gone" }),
    )
    .expect("absence");
    assert_eq!(absent, serde_json::json!({}));

    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1", "meta": { "cwd": "/repo" } }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }),
    )
    .expect("open turn");
    for (model, reason) in [("first", "initial"), ("second", "change")] {
        call(
            &mut service,
            METHOD_SESSION_APPEND,
            &serde_json::json!({
                "id": "s1", "type": "request/header",
                "data": {
                    "header": { "config": { "provider": "p", "model": model } },
                    "reason": reason
                }
            }),
        )
        .expect("header");
    }
    call(
        &mut service,
        METHOD_SESSION_FLUSH,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("flush");

    let reply = call(
        &mut service,
        super::METHOD_PERSISTED_REQUEST_HEADER,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("persisted header");
    assert_eq!(reply["header"]["config"]["provider"], "p");
    assert_eq!(reply["header"]["config"]["model"], "second");
}

#[test]
fn persisted_cold_read_refuses_unknown_methods_only() {
    let root = temp_root("persisted-bands");
    let mut service = make_service_at(root.path());
    let error = call(&mut service, 1004, &serde_json::json!({}))
        .expect_err("unknown session-persistence method");
    assert_eq!(error, "unknown session-persistence method 1004");
}
/// A create whose persistence hook fails leaves no live entry and no
/// pending handle: the id is free again for a same-id retry (session.md
/// item 10).
#[test]
fn a_failed_creation_rolls_back_so_a_same_id_retry_succeeds() {
    let root = temp_root("ghost-rollback");
    let mut service = make_service_at(root.path());
    let provider = Arc::clone(service.provider());
    let header = fr_wire::event::SessionHeader {
        version: 4,
        id: SessionId::new("ghost"),
        created_at: 1_000,
        cwd: None,
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
    };
    let data = provider
        .create(header, SessionDataCreateOptions::default())
        .expect("the provider creates the data");
    let error = service
        .store_mut()
        .create_with_data(data.into_session_log(), |_| {
            let _ = provider.close_session(&SessionId::new("ghost"));
            Err("storage down".to_owned())
        })
        .expect_err("the hook refuses");
    assert_eq!(error.to_string(), "storage down");
    assert!(service.store().get(&SessionId::new("ghost")).is_none());
    // The id is free again: a same-id create succeeds.
    let retry = call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "ghost" }),
    )
    .expect("a same-id retry after the rollback succeeds");
    assert_eq!(retry["sessionId"], "ghost");
}

#[test]
fn persisted_delete_removes_stored_session_and_refuses_live_ones() {
    let root = temp_root("persisted-delete");
    let mut service = make_service_at(root.path());
    store_session(&mut service, "s1");
    let refused = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("a live session cannot be deleted");
    assert!(refused.contains("live and cannot be deleted"), "{refused}");
    call(
        &mut service,
        super::METHOD_SESSION_DISPOSE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("dispose");
    let dir = root
        .path()
        .read_dir()
        .expect("root entries")
        .filter_map(Result::ok)
        .flat_map(|project| project.path().read_dir().into_iter().flatten())
        .filter_map(Result::ok)
        .find(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .expect("stored session directory");
    let lease = fr_session_data_persisted::persist::lease::SessionWriteLease::acquire(
        &dir,
        &SessionId::new("s1"),
    )
    .expect("external writer lease");
    let contested = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("another process holds the write lease");
    assert!(
        contested.contains("excluded") || contested.contains("owned"),
        "{contested}"
    );
    assert!(
        contested.contains("s1"),
        "the error names the id: {contested}"
    );
    drop(lease);
    let deleted = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("delete");
    assert_eq!(deleted["deleted"], serde_json::json!(true));
    let listing = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("listing");
    assert_eq!(listing["sessions"], serde_json::json!([]));
    let absent = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("delete absent");
    assert_eq!(absent["deleted"], serde_json::json!(false));
}

#[test]
fn persisted_delete_cascades_subagent_descendants_and_keeps_forks() {
    let root = temp_root("persisted-delete-cascade");
    let mut service = make_service_at(root.path());
    store_disposed_session(
        &mut service,
        "parent",
        &serde_json::json!({ "cwd": "/repo" }),
    );
    store_disposed_session(
        &mut service,
        "child",
        &serde_json::json!({
            "cwd": "/repo", "origin": "subagent", "parentSession": "parent"
        }),
    );
    store_disposed_session(
        &mut service,
        "grandchild",
        &serde_json::json!({
            "cwd": "/repo", "origin": "subagent", "parentSession": "child"
        }),
    );
    store_disposed_session(
        &mut service,
        "fork",
        &serde_json::json!({ "cwd": "/repo", "parentSession": "parent" }),
    );
    let deleted = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "parent" }),
    )
    .expect("cascade delete");
    assert_eq!(deleted["deleted"], serde_json::json!(true));
    let listing = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("listing");
    let ids: Vec<&str> = listing["sessions"]
        .as_array()
        .expect("sessions")
        .iter()
        .filter_map(|row| row["header"]["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["fork"], "subagents go, fork stays: {ids:?}");
}

#[test]
fn persisted_delete_cleans_leftover_directory_after_partial_delete() {
    let root = temp_root("persisted-delete-leftover");
    let mut service = make_service_at(root.path());
    store_session(&mut service, "s1");
    call(
        &mut service,
        super::METHOD_SESSION_DISPOSE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("dispose");
    let cached = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("cold read");
    assert!(cached.get("log").is_some(), "cache the cold read");
    let dir = root
        .path()
        .read_dir()
        .expect("root entries")
        .filter_map(Result::ok)
        .flat_map(|project| project.path().read_dir().into_iter().flatten())
        .filter_map(Result::ok)
        .find(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .expect("stored session directory");
    for entry in std::fs::read_dir(&dir).expect("session entries") {
        let entry = entry.expect("entry");
        if entry.file_name() != "session.lock" {
            std::fs::remove_file(entry.path()).expect("drop generation log");
        }
    }
    std::fs::write(dir.join("leftover.tmp"), b"partial").expect("leftover file");
    let deleted = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("delete cleans leftover directory");
    assert_eq!(deleted["deleted"], serde_json::json!(true));
    assert!(!dir.exists(), "leftover session directory is removed");
    let cold = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("cold read after delete");
    assert_eq!(cold, serde_json::json!({}), "cold cache is invalidated");
}

/// The `session-data` State Map face: the kernel `requestHeader` state is
/// readable and checkpointed, a pushed state mirrors into the map, hydrate
/// returns the rows, and expire refuses later creates.
#[test]
fn session_data_state_map_serves_kernel_states_and_checkpoints() {
    let root = temp_root("session-data-map");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("create");
    call(
        &mut service,
        METHOD_SESSION_APPEND,
        &serde_json::json!({
            "id": "s1",
            "type": "request/header",
            "data": {
                "header": {
                    "config": { "provider": "p", "model": "m", "controls": {} }
                },
                "reason": "initial"
            }
        }),
    )
    .expect("append header");
    let reply = service
        .dispatch_data(
            super::METHOD_DATA_GET_STATE,
            br#"{"id":"s1","key":"requestHeader"}"#,
        )
        .expect("get-state");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["state"]["config"]["provider"], "p");
    assert_eq!(reply["meta"]["seq"], 0);
    assert_eq!(reply["meta"]["stateVersion"], 1);
    let reply = service
        .dispatch_data(super::METHOD_DATA_CHECKPOINT, br#"{"id":"s1"}"#)
        .expect("checkpoint");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert!(reply["rows"].get("requestHeader").is_some());
    service
        .dispatch_data(
            super::METHOD_DATA_UPDATE_STATE,
            br#"{"id":"s1","key":"todos","state":[1],"seq":0,"stateVersion":1}"#,
        )
        .expect("update-state");
    let reply = service
        .dispatch_data(
            super::METHOD_DATA_GET_STATE,
            br#"{"id":"s1","key":"todos"}"#,
        )
        .expect("pushed state");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["state"], serde_json::json!([1]));
    let reply = service
        .dispatch_data(super::METHOD_DATA_CHECKPOINT, br#"{"id":"s1"}"#)
        .expect("checkpoint with push");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert!(reply["rows"].get("todos").is_some());
    let events = service
        .store()
        .get(&SessionId::new("s1"))
        .map(|session| session.events().to_vec())
        .unwrap_or_default();
    let hydrate = serde_json::json!({
        "rows": reply["rows"],
        "header": { "version": 4, "id": "s1", "createdAt": 1000, "isSeeded": false },
        "inheritedEventCount": 0,
        "events": events,
    });
    let reply = service
        .dispatch_data(super::METHOD_DATA_HYDRATE, hydrate.to_string().as_bytes())
        .expect("hydrate");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert!(reply["rows"].get("todos").is_some());
    service
        .dispatch_data(super::METHOD_DATA_EXPIRE, b"{}")
        .expect("expire");
    assert!(service.provider().is_expired());
    let error = call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s2" }),
    )
    .expect_err("expired create refuses");
    assert!(error.contains("needs a live"), "{error}");
}

/// `session-data` invalidate is the deleted-session cleanup: a live session
/// keeps its State Map binding and pushed states.
#[test]
fn session_data_invalidate_keeps_a_live_session_binding() {
    let root = temp_root("session-data-invalidate");
    let mut service = make_service_at(root.path());
    call(
        &mut service,
        METHOD_SESSION_CREATE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("create");
    service
        .dispatch_data(
            super::METHOD_DATA_UPDATE_STATE,
            br#"{"id":"s1","key":"todos","state":[1],"seq":0,"stateVersion":1}"#,
        )
        .expect("update-state");
    let reply = service
        .dispatch_data(super::METHOD_DATA_INVALIDATE, br#"{"id":"s1"}"#)
        .expect("invalidate");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["invalidated"], false);
    let reply = service
        .dispatch_data(
            super::METHOD_DATA_GET_STATE,
            br#"{"id":"s1","key":"todos"}"#,
        )
        .expect("pushed state");
    let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["state"], serde_json::json!([1]));
}

#[test]
fn persisted_identity_and_list_revision_answer_the_store_identity() {
    let root = temp_root("persisted-identity");
    let mut service = make_service_at(root.path());
    let identity = call(
        &mut service,
        super::METHOD_PERSISTED_IDENTITY,
        &serde_json::json!({}),
    )
    .expect("identity");
    let persistence_id = identity["persistenceId"].as_str().expect("persistenceId");
    let parsed: serde_json::Value =
        serde_json::from_str(persistence_id).expect("the identity is the [kind, root] pair");
    assert_eq!(parsed[0], serde_json::json!("zstd"));
    assert_eq!(parsed[1], serde_json::json!(root.path().to_string_lossy()));

    store_session(&mut service, "s1");
    let listing = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("listing");
    let rows = listing["sessions"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0]["revision"]
            .as_str()
            .is_some_and(|revision| !revision.is_empty()),
        "the listing row carries the persistence revision"
    );
}
