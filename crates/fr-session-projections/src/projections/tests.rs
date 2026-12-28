use super::{
    ColdLog, ColdLogRead, FoldCaller, FoldEndpoint, METHOD_CHECKPOINT, METHOD_HYDRATE,
    METHOD_INVALIDATE, METHOD_REGISTER, METHOD_RELEASE_BY_OWNER, METHOD_STATE_OF, METHOD_UPDATE,
    METHOD_VIEW, OwnerProbe, Projections, ViewCaller, ViewEndpoint,
};
use serde_json::{Value, json};
use std::sync::Arc;

/// A scripted read source: one fixed log per id, `None` otherwise.
struct FixedRead {
    log: Option<ColdLog>,
}

impl ColdLogRead for FixedRead {
    fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
        Ok(self.log.clone())
    }
}

/// A live read source whose committed event list grows between drives (the
/// real shape: `SESSION_READ` sees only events committed so far), so an
/// advance test can seed then append.
struct GrowingRead {
    header: Value,
    events: std::sync::Mutex<Vec<Value>>,
}

impl ColdLogRead for GrowingRead {
    fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
        Ok(Some(ColdLog {
            header: self.header.clone(),
            inherited_event_count: 0,
            events: self.events.lock().expect("lock").clone(),
        }))
    }
}

/// A read source that counts its cold reads (the checkpoint-reads-once pin).
struct CountingRead {
    log: ColdLog,
    reads: Arc<std::sync::atomic::AtomicUsize>,
}

impl ColdLogRead for CountingRead {
    fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Some(self.log.clone()))
    }
}

/// A scripted fold caller recording the endpoint it served.
struct RecordingFold {
    state: Value,
    seen: std::sync::Mutex<Vec<(FoldEndpoint, ColdLog)>>,
    seeds: std::sync::Mutex<Vec<(Option<Value>, Option<i64>)>>,
}

impl FoldCaller for RecordingFold {
    fn call_fold(
        &self,
        endpoint: &FoldEndpoint,
        log: &ColdLog,
        seed: Option<&Value>,
        from_seq: Option<i64>,
    ) -> Result<Value, String> {
        self.seen
            .lock()
            .expect("lock")
            .push((endpoint.clone(), log.clone()));
        self.seeds
            .lock()
            .expect("lock")
            .push((seed.cloned(), from_seq));
        Ok(self.state.clone())
    }
}

fn projections(log: Option<ColdLog>, state: Value) -> (Projections, Arc<RecordingFold>) {
    let fold = Arc::new(RecordingFold {
        state,
        seen: std::sync::Mutex::new(Vec::new()),
        seeds: std::sync::Mutex::new(Vec::new()),
    });
    (
        Projections::new(
            Arc::new(FixedRead { log }),
            Arc::clone(&fold) as Arc<dyn FoldCaller>,
        ),
        fold,
    )
}

/// A scripted view caller: every endpoint answers `{value: state}` (the
/// registrant whose view is the identity, except where a test overrides).
#[derive(Debug, Default)]
struct IdentityView {
    seen: std::sync::Mutex<Vec<(ViewEndpoint, Value)>>,
}

impl ViewCaller for IdentityView {
    fn call_view(&self, endpoint: &ViewEndpoint, state: &Value) -> Result<Option<Value>, String> {
        self.seen
            .lock()
            .expect("lock")
            .push((endpoint.clone(), state.clone()));
        Ok(Some(state.clone()))
    }
}

/// Attaches the scripted identity view caller.
fn with_view(mut service: Projections) -> (Projections, Arc<IdentityView>) {
    let view = Arc::new(IdentityView::default());
    service.attach_view_caller(Arc::clone(&view) as Arc<dyn ViewCaller>);
    (service, view)
}

fn register(
    service: &mut Projections,
    key: &str,
    version: &Value,
    method: u32,
) -> Result<Vec<u8>, String> {
    let payload = json!({
        "key": key,
        "stateVersion": version,
        "fold": { "service": "permission-presets", "method": method },
        "view": { "service": "permission-presets", "method": method + 100 },
    });
    service.serve(METHOD_REGISTER, payload.to_string().as_bytes())
}

/// Registers one push-mode unit that declares a wire view.
fn register_push_view(
    service: &mut Projections,
    key: &str,
    version: u64,
) -> Result<Vec<u8>, String> {
    let payload = json!({
        "key": key,
        "stateVersion": version,
        "view": { "service": "unit-service", "method": 7 },
    });
    service.serve(METHOD_REGISTER, payload.to_string().as_bytes())
}
/// A fold caller that fails one endpoint and succeeds the other.
struct SelectiveFold;

impl FoldCaller for SelectiveFold {
    fn call_fold(
        &self,
        endpoint: &FoldEndpoint,
        _log: &ColdLog,
        _seed: Option<&Value>,
        _from_seq: Option<i64>,
    ) -> Result<Value, String> {
        if endpoint.method == 1 {
            Err("boom".to_owned())
        } else {
            Ok(json!({ "ok": true }))
        }
    }
}

/// A unit whose transition throws stops at its accepted prefix and reports
/// `meta.error`/`error` instead of failing the read; the other units keep
/// driving and the checkpoint still answers.
/// A batch update skips an unregistered key and still stores/publishes the
/// valid entries (no partial state without its frame).
#[test]
fn a_batch_update_skips_an_unregistered_key_and_publishes_the_valid_ones() {
    let (mut service, _fold) = projections(None, json!({}));
    register_push_view(&mut service, "todos", 1).expect("register");
    let (service, sink) = with_sink(service);
    let (mut service, _view) = with_view(service);
    let payload = json!({
        "id": "s1",
        "seq": 3,
        "changes": [
            { "key": "todos", "state": { "v": "t" }, "view": { "v": "t" } },
            { "key": "unknown", "state": {}, "view": {} },
        ],
    });
    service
        .serve(METHOD_UPDATE, payload.to_string().as_bytes())
        .expect("batch update");
    let changes = sink.changes.lock().expect("lock");
    assert_eq!(changes.len(), 1, "the valid entry still publishes");
    assert_eq!(changes[0].changes.len(), 1);
    assert_eq!(changes[0].changes[0].key, "todos");
}

#[test]
fn a_failing_unit_stops_at_its_prefix_and_other_units_continue() {
    let log = ColdLog {
        header: json!({"version": 4, "id": "s1", "createdAt": 1, "isSeeded": false}),
        inherited_event_count: 0,
        events: vec![json!({"seq": 0, "type": "turn/start", "data": {"turn": 1}})],
    };
    let mut service = Projections::new(
        Arc::new(FixedRead { log: Some(log) }),
        Arc::new(SelectiveFold),
    );
    register(&mut service, "failing", &json!(1), 1).expect("register failing");
    register(&mut service, "healthy", &json!(1), 2).expect("register healthy");
    let reply = service
        .serve(METHOD_STATE_OF, br#"{"id":"s1","key":"failing"}"#)
        .expect("state-of does not fail");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["meta"]["error"], true);
    assert_eq!(reply["error"], "boom");
    let reply = service
        .serve(METHOD_STATE_OF, br#"{"id":"s1","key":"healthy"}"#)
        .expect("healthy state");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["state"], json!({ "ok": true }));
    let reply = service
        .serve(METHOD_CHECKPOINT, br#"{"id":"s1"}"#)
        .expect("checkpoint does not fail");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert!(reply["rows"].get("failing").is_some());
    assert!(reply["rows"].get("healthy").is_some());
}

#[test]
fn wire_constants_match_the_fr_wire_table() {
    assert_eq!(
        super::SERVICE_NAME,
        fr_wire::services::session_projections::SERVICE_NAME
    );
    assert_eq!(
        super::METHOD_REGISTER,
        fr_wire::services::session_projections::METHOD_REGISTER
    );
    assert_eq!(
        super::METHOD_STATE_OF,
        fr_wire::services::session_projections::METHOD_STATE_OF
    );
    assert_eq!(
        super::METHOD_UPDATE,
        fr_wire::services::session_projections::METHOD_UPDATE
    );
    assert_eq!(
        super::METHOD_CHECKPOINT,
        fr_wire::services::session_projections::METHOD_CHECKPOINT
    );
    assert_eq!(
        super::METHOD_HYDRATE,
        fr_wire::services::session_projections::METHOD_HYDRATE
    );
    assert_eq!(
        super::METHOD_RELEASE_BY_OWNER,
        fr_wire::services::session_projections::METHOD_RELEASE_BY_OWNER
    );
    assert_eq!(
        super::METHOD_INVALIDATE,
        fr_wire::services::session_projections::METHOD_INVALIDATE
    );
}

#[derive(Debug)]
struct TestProbe {
    id: std::sync::atomic::AtomicU64,
    alive: std::sync::atomic::AtomicBool,
}

impl OwnerProbe for TestProbe {
    fn caller_activation(&self) -> Option<u64> {
        Some(self.id.load(std::sync::atomic::Ordering::SeqCst))
    }

    fn activation_alive(&self, _id: u64) -> bool {
        self.alive.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[test]
fn release_by_owner_unwinds_shared_references() {
    let (mut service, _fold) = projections(None, json!("unused"));
    let probe = Arc::new(TestProbe {
        id: std::sync::atomic::AtomicU64::new(1),
        alive: std::sync::atomic::AtomicBool::new(true),
    });
    service.attach_owner_probe(Arc::clone(&probe) as Arc<dyn OwnerProbe>);
    register(&mut service, "shared", &json!(2), 2).expect("owner 1 registers");
    probe.id.store(2, std::sync::atomic::Ordering::SeqCst);
    register(&mut service, "shared", &json!(2), 2).expect("owner 2 shares");
    service
        .serve(METHOD_RELEASE_BY_OWNER, br#"{"owner":1}"#)
        .expect("release owner 1");
    let error = register(&mut service, "shared", &json!(3), 2)
        .expect_err("the unit survives through owner 2");
    assert!(error.contains("already registered"), "{error}");
    service
        .serve(METHOD_RELEASE_BY_OWNER, br#"{"owner":2}"#)
        .expect("release owner 2");
    register(&mut service, "shared", &json!(3), 2).expect("the unit is gone");
    service
        .serve(METHOD_RELEASE_BY_OWNER, br#"{"owner":2}"#)
        .expect("an unknown owner is a no-op");
}

#[test]
fn register_accepts_a_unit_and_rejects_bad_versions() {
    let (mut service, _fold) = projections(None, json!("unused"));
    register(&mut service, "permissions", &json!(2), 2).expect("first register");
    // The same version re-registers (the dsh refs-sharing rule).
    register(&mut service, "permissions", &json!(2), 2).expect("re-register shares");
    // The JSON form 2.0 is the JS number 2.
    register(&mut service, "other", &json!(2.0), 4).expect("integer-valued float passes");

    let error = register(&mut service, "bad", &json!(-1), 2).expect_err("negative");
    assert_eq!(
        error,
        "session projection \"bad\" stateVersion must be a non-negative integer, got -1"
    );
    let error = register(&mut service, "bad", &json!(2.5), 2).expect_err("fraction");
    assert_eq!(
        error,
        "session projection \"bad\" stateVersion must be a non-negative integer, got 2.5"
    );
    let error = register(&mut service, "bad", &json!("2"), 2).expect_err("string");
    assert_eq!(
        error,
        "session projection \"bad\" stateVersion must be a non-negative integer, got 2"
    );
    let error = register(&mut service, "bad", &json!(u64::MAX), 2).expect_err("unsafe range");
    assert!(
        error.ends_with("must be a non-negative integer, got 18446744073709552000"),
        "over-safe-integer renders its full f64 digits: {error}"
    );
}

#[test]
fn register_refuses_a_version_conflict_verbatim() {
    let (mut service, _fold) = projections(None, json!("unused"));
    register(&mut service, "permissions", &json!(2), 2).expect("first register");
    let error = register(&mut service, "permissions", &json!(3), 2).expect_err("conflict");
    assert_eq!(
        error,
        "session projection key \"permissions\" is already registered at stateVersion 2; refusing to share it with stateVersion 3"
    );
}

#[test]
fn state_of_relays_the_full_log_to_the_fold_endpoint() {
    let log = ColdLog {
        header: json!({ "id": "s1" }),
        inherited_event_count: 0,
        events: vec![json!({ "type": "permission/preset", "data": { "preset": "read-only" } })],
    };
    let (mut service, fold) = projections(Some(log), json!({ "preset": "read-only" }));
    register(&mut service, "permissions", &json!(2), 2).expect("register");

    let reply = service
        .serve(
            METHOD_STATE_OF,
            json!({ "id": "s1", "key": "permissions" })
                .to_string()
                .as_bytes(),
        )
        .expect("relay");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({ "state": { "preset": "read-only" } })
    );
    let seen = fold.seen.lock().expect("lock");
    assert_eq!(seen.len(), 1, "exactly one fold call");
    assert_eq!(seen[0].0.service, "permission-presets");
    assert_eq!(seen[0].0.method, 2);
    assert_eq!(seen[0].1.events.len(), 1);
}

#[test]
fn state_of_answers_absence_and_unknown_sessions() {
    let (mut service, _fold) = projections(None, json!("unused"));
    register(&mut service, "permissions", &json!(2), 2).expect("register");

    // An unregistered key folds to the omitted-state reply.
    let reply = service
        .serve(
            METHOD_STATE_OF,
            json!({ "id": "s1", "key": "nope" }).to_string().as_bytes(),
        )
        .expect("absence");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({})
    );

    // A registered fold key over a session the persistence layer has no
    // stored log for answers the fresh-log arm (the dsh
    // `materializeCells` init reading): the omitted-state reply, and
    // the caller's init reading applies.
    let reply = service
        .serve(
            METHOD_STATE_OF,
            json!({ "id": "s1", "key": "permissions" })
                .to_string()
                .as_bytes(),
        )
        .expect("fresh-log arm");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({})
    );
}

#[test]
fn invalidate_drops_fold_and_push_cells_for_a_deleted_session() {
    let log = ColdLog {
        header: json!({ "id": "s1" }),
        inherited_event_count: 0,
        events: vec![json!({ "seq": 0 })],
    };
    let (mut service, fold) = projections(Some(log), json!({ "title": "old" }));
    register(&mut service, "title", &json!(1), 3).expect("register fold");
    service
        .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
        .expect("register push");
    let state_of = |service: &mut Projections, key: &str| -> Value {
        serde_json::from_slice::<Value>(
            &service
                .serve(
                    METHOD_STATE_OF,
                    json!({ "id": "s1", "key": key }).to_string().as_bytes(),
                )
                .expect("state-of"),
        )
        .expect("json")
    };
    assert_eq!(
        state_of(&mut service, "title"),
        json!({ "state": { "title": "old" } })
    );
    service
        .serve(
            METHOD_UPDATE,
            json!({
                "id": "s1", "key": "todos", "seq": 5, "state": { "items": ["one"] }
            })
            .to_string()
            .as_bytes(),
        )
        .expect("push cell");
    assert_eq!(
        state_of(&mut service, "todos"),
        json!({ "state": { "items": ["one"] } })
    );
    let first = serde_json::from_slice::<Value>(
        &service
            .serve(METHOD_INVALIDATE, br#"{"id":"s1"}"#)
            .expect("invalidate"),
    )
    .expect("json");
    assert_eq!(first, json!({ "invalidated": true }));
    assert_eq!(
        state_of(&mut service, "title"),
        json!({ "state": { "title": "old" } }),
        "the fold refills from the log after invalidation"
    );
    assert_eq!(
        fold.seeds.lock().expect("lock").last(),
        Some(&(None, None)),
        "the refilled fold starts fresh rather than from the stale cell"
    );
    assert_eq!(
        state_of(&mut service, "todos"),
        json!({}),
        "the push cell for the deleted session is gone"
    );
    let second = serde_json::from_slice::<Value>(
        &service
            .serve(METHOD_INVALIDATE, br#"{"id":"s1"}"#)
            .expect("invalidate again"),
    )
    .expect("json");
    assert_eq!(
        second,
        json!({ "invalidated": true }),
        "the refilled cell is invalidated too"
    );
    let absent = serde_json::from_slice::<Value>(
        &service
            .serve(METHOD_INVALIDATE, br#"{"id":"missing"}"#)
            .expect("invalidate absent"),
    )
    .expect("json");
    assert_eq!(absent, json!({ "invalidated": false }));
}

#[test]
fn malformed_payloads_and_unknown_methods_fail_with_text() {
    let (mut service, _fold) = projections(None, json!("unused"));
    assert!(
        service
            .serve(METHOD_REGISTER, b"not json")
            .expect_err("bad json")
            .contains("register payload must be JSON")
    );
    assert!(
        service
            .serve(METHOD_STATE_OF, b"not json")
            .expect_err("bad json")
            .contains("state-of payload must be JSON")
    );
    assert_eq!(
        service.serve(1003, b"{}").expect_err("unknown method"),
        "unknown session-projections method 1003"
    );
    // The 3A push ruling: update stores the registrant-held state
    // and state-of answers it without a fold relay.
    service
        .serve(METHOD_REGISTER, br#"{"key":"plan","stateVersion":3}"#)
        .expect("the push-mode registration");
    service
        .serve(
            METHOD_UPDATE,
            br#"{"id":"s1","key":"plan","state":{"mode":"plan"},"seq":3}"#,
        )
        .expect("the state push");
    let reply = service
        .serve(METHOD_STATE_OF, br#"{"id":"s1","key":"plan"}"#)
        .expect("the pushed read");
    let parsed: Value = serde_json::from_slice(&reply).expect("the reply decodes");
    assert_eq!(parsed["state"], serde_json::json!({ "mode": "plan" }));
}

#[test]
fn checkpoint_answers_per_session_rows_and_keeps_sessions_isolated() {
    let log = ColdLog {
        header: json!({ "id": "s1" }),
        inherited_event_count: 0,
        events: vec![
            json!({ "type": "a", "seq": 1 }),
            json!({ "type": "b", "seq": 3 }),
        ],
    };
    let fold = Arc::new(RecordingFold {
        state: json!({ "folded": true }),
        seen: std::sync::Mutex::new(Vec::new()),
        seeds: std::sync::Mutex::new(Vec::new()),
    });
    let mut service = Projections::new(
        Arc::new(FixedRead { log: Some(log) }),
        Arc::clone(&fold) as Arc<dyn FoldCaller>,
    );
    service
        .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
        .expect("push registration");
    register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
    service
        .serve(
            METHOD_UPDATE,
            br#"{"id":"s1","key":"todos","state":{"a":1},"seq":2}"#,
        )
        .expect("s1 push");
    service
        .serve(
            METHOD_UPDATE,
            br#"{"id":"s2","key":"todos","state":{"b":2},"seq":1}"#,
        )
        .expect("s2 push");
    let reply = service
        .serve(METHOD_CHECKPOINT, br#"{"id":"s1"}"#)
        .expect("s1 checkpoint");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["rows"]["todos"],
        json!({ "ver": 2, "seq": 2, "val": { "a": 1 } })
    );
    assert_eq!(
        parsed["rows"]["permissions"],
        json!({ "ver": 2, "seq": 3, "val": { "folded": true } }),
        "the fold unit materializes at the log end"
    );
    let reply = service
        .serve(METHOD_CHECKPOINT, br#"{"id":"s2"}"#)
        .expect("s2 checkpoint");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["rows"]["todos"],
        json!({ "ver": 2, "seq": 1, "val": { "b": 2 } }),
        "the other session's cell is untouched"
    );
    let mut read = |id: &str| -> Value {
        let payload = json!({ "id": id, "key": "todos" });
        let reply = service
            .serve(METHOD_STATE_OF, payload.to_string().as_bytes())
            .expect("state-of");
        serde_json::from_slice(&reply).expect("json")
    };
    assert_eq!(read("s1")["state"], json!({ "a": 1 }));
    assert_eq!(read("s2")["state"], json!({ "b": 2 }));
}

#[test]
fn hydrate_seeds_push_rows_and_advances_fold_units() {
    let fold = Arc::new(RecordingFold {
        state: json!({ "folded": true }),
        seen: std::sync::Mutex::new(Vec::new()),
        seeds: std::sync::Mutex::new(Vec::new()),
    });
    let mut service = Projections::new(
        Arc::new(FixedRead { log: None }),
        Arc::clone(&fold) as Arc<dyn FoldCaller>,
    );
    service
        .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
        .expect("push registration");
    register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
    let payload = json!({
        "id": "s1",
        "header": {},
        "inheritedEventCount": 0,
        "events": [
            { "type": "a", "seq": 2 },
            { "type": "b", "seq": 3 }
        ],
        "rows": {
            "todos": { "ver": 2, "seq": 2, "val": { "a": 1 } },
            "permissions": { "ver": 1, "seq": 1, "val": { "old": true } }
        }
    });
    let reply = service
        .serve(METHOD_HYDRATE, payload.to_string().as_bytes())
        .expect("hydrate");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["rows"]["todos"],
        json!({ "ver": 2, "seq": 2, "val": { "a": 1 } }),
        "the push row seeds at its watermark"
    );
    assert_eq!(
        parsed["rows"]["permissions"],
        json!({ "ver": 2, "seq": 3, "val": { "folded": true } }),
        "the version-mismatched fold row refolds the log"
    );
    assert_eq!(parsed["asOfSeq"], json!(2), "the lowest served watermark");
    let read = service
        .serve(METHOD_STATE_OF, br#"{"id":"s1","key":"todos"}"#)
        .expect("state-of");
    let parsed: Value = serde_json::from_slice(&read).expect("json");
    assert_eq!(parsed["state"], json!({ "a": 1 }));
}

#[test]
fn view_serves_only_version_matching_view_bearing_rows_at_the_lowest_watermark() {
    let (service, _fold) = projections(None, json!("unused"));
    let (mut service, view) = with_view(service);
    register_push_view(&mut service, "todos", 2).expect("push registration");
    register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
    // A host-only unit: no view endpoint means no delivery edge serves it
    // (the dsh `ProjectionDefinition.wire` absent arm).
    service
        .serve(
            METHOD_REGISTER,
            br#"{"key":"turnBoundary","stateVersion":2}"#,
        )
        .expect("host-only registration");
    let payload = json!({
        "rows": {
            "todos": {"ver": 2, "seq": 4, "val": {"a": 1}},
            "permissions": {"ver": 1, "seq": 9, "val": {"old": true}},
            "turnBoundary": {"ver": 2, "seq": 2, "val": {"lastTurn": 3}},
            "unknown": {"ver": 2, "seq": 1, "val": {"x": 1}}
        }
    });
    let reply = service
        .serve(METHOD_VIEW, payload.to_string().as_bytes())
        .expect("view");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["values"], json!({"todos": {"a": 1}}));
    assert_eq!(parsed["asOfSeq"], json!(4), "the lowest served watermark");
    let seen = view.seen.lock().expect("lock");
    assert_eq!(seen.len(), 1, "only the served row's view ran");
    assert_eq!(seen[0].0.service, "unit-service");
    assert_eq!(seen[0].0.method, 7);
    assert_eq!(seen[0].1, json!({"a": 1}));
}

/// One unit's view changes the delivered shape: the delivery edge serves
/// what the registrant's view returned, never the fold state.
#[test]
fn view_delivers_the_registrant_view_not_the_fold_state() {
    #[derive(Debug)]
    struct CroppedView;

    impl ViewCaller for CroppedView {
        fn call_view(
            &self,
            _endpoint: &ViewEndpoint,
            state: &Value,
        ) -> Result<Option<Value>, String> {
            Ok(Some(state.get("totals").cloned().unwrap_or(Value::Null)))
        }
    }

    let (service, _fold) = projections(None, json!("unused"));
    let mut service = service;
    service.attach_view_caller(Arc::new(CroppedView) as Arc<dyn ViewCaller>);
    register_push_view(&mut service, "tokenUsage", 2).expect("registration");
    let payload = json!({
        "rows": {"tokenUsage": {"ver": 2, "seq": 5,
            "val": {"totals": {"outputTokens": 3}, "last": {"turn": 1}}}}
    });
    let reply = service
        .serve(METHOD_VIEW, payload.to_string().as_bytes())
        .expect("view");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["values"]["tokenUsage"],
        json!({"outputTokens": 3}),
        "the wire value is the view output"
    );
}

/// A declining view omits the key rather than publishing a shape the
/// browser schema would reject (the dsh view-throws arm).
#[test]
fn a_declining_view_omits_the_row() {
    #[derive(Debug)]
    struct DecliningView;

    impl ViewCaller for DecliningView {
        fn call_view(
            &self,
            _endpoint: &ViewEndpoint,
            _state: &Value,
        ) -> Result<Option<Value>, String> {
            Ok(None)
        }
    }

    let mut service = projections(None, json!("unused")).0;
    service.attach_view_caller(Arc::new(DecliningView) as Arc<dyn ViewCaller>);
    register_push_view(&mut service, "subagent", 2).expect("registration");
    let payload = json!({
        "rows": {"subagent": {"ver": 2, "seq": 3, "val": {"identity": null}}}
    });
    let reply = service
        .serve(METHOD_VIEW, payload.to_string().as_bytes())
        .expect("view");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["values"], json!({}));
    assert_eq!(parsed["asOfSeq"], json!(-1));
}

/// One unit's refusing view omits only its own row: every other unit's
/// value still arrives (the dsh `viewSchema.parse` throw arm never fails
/// the whole read).
#[test]
fn one_refusing_view_keeps_the_other_units_readable() {
    /// Refuses the `goal` state (the damaged-projection arm) and passes
    /// everything else through.
    #[derive(Debug)]
    struct RefuseGoal;

    impl ViewCaller for RefuseGoal {
        fn call_view(
            &self,
            _endpoint: &ViewEndpoint,
            state: &Value,
        ) -> Result<Option<Value>, String> {
            Ok(state.get("goal").is_none().then(|| state.clone()))
        }
    }

    let mut service = projections(None, json!("unused")).0;
    service.attach_view_caller(Arc::new(RefuseGoal) as Arc<dyn ViewCaller>);
    register_push_view(&mut service, "plan", 3).expect("plan");
    register_push_view(&mut service, "goal", 6).expect("goal");
    let payload = json!({
        "rows": {
            "plan": {"ver": 3, "seq": 7, "val": {"active": true, "pending": false}},
            "goal": {"ver": 6, "seq": 7, "val": {"goal": {"id": "g"}}}
        }
    });
    let reply = service
        .serve(METHOD_VIEW, payload.to_string().as_bytes())
        .expect("the read still succeeds");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["values"]["plan"],
        json!({"active": true, "pending": false}),
        "the healthy unit still arrives: {parsed}"
    );
    assert!(
        parsed["values"].get("goal").is_none(),
        "the refusing unit's row is omitted: {parsed}"
    );
    assert_eq!(
        parsed["asOfSeq"],
        json!(7),
        "the omitted row does not drag the watermark down"
    );
}

/// An endpoint-side refusal (a transport/service error, not a decline)
/// drops only that key: the persisted-checkpoint readers must still get
/// the other units' values instead of losing the whole block.
#[test]
fn an_endpoint_error_drops_only_that_key() {
    /// Refuses the `permissions` endpoint with a transport error and
    /// answers the rest.
    #[derive(Debug)]
    struct FailingPermissions;

    impl ViewCaller for FailingPermissions {
        fn call_view(
            &self,
            _endpoint: &ViewEndpoint,
            state: &Value,
        ) -> Result<Option<Value>, String> {
            if state.get("permissions").is_some() {
                return Err("sandbox-policy is unavailable".to_owned());
            }
            Ok(Some(state.clone()))
        }
    }

    let mut service = projections(None, json!("unused")).0;
    service.attach_view_caller(Arc::new(FailingPermissions) as Arc<dyn ViewCaller>);
    register_push_view(&mut service, "plan", 3).expect("plan");
    register_push_view(&mut service, "permissions", 2).expect("permissions");
    let payload = json!({
        "rows": {
            "plan": {"ver": 3, "seq": 9, "val": {"active": false, "pending": false}},
            "permissions": {"ver": 2, "seq": 9, "val": {"permissions": {"preset": "read-only"}}}
        }
    });
    let reply = service
        .serve(METHOD_VIEW, payload.to_string().as_bytes())
        .expect("the read still succeeds");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["values"]["plan"],
        json!({"active": false, "pending": false}),
        "the healthy key survives: {parsed}"
    );
    assert!(
        parsed["values"].get("permissions").is_none(),
        "the failing key is omitted, not fatal: {parsed}"
    );
}

/// A shared key must agree on its client visibility: two registrants
/// disagreeing about the wire view would make the delivered shape depend
/// on activation order.
#[test]
fn register_refuses_a_view_declaration_mismatch() {
    let mut service = projections(None, json!("unused")).0;
    register_push_view(&mut service, "todos", 2).expect("first registration");
    let mismatch = service
        .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
        .expect_err("a viewless re-registration must be refused");
    assert!(
        mismatch.contains("already registered with a view endpoint"),
        "{mismatch}"
    );
    // The same declaration re-registers as a shared reference.
    register_push_view(&mut service, "todos", 2).expect("matching registration");
}

#[test]
fn hydrate_passes_the_seed_and_watermark_to_fold_units() {
    let fold = Arc::new(RecordingFold {
        state: json!({ "tail": true }),
        seen: std::sync::Mutex::new(Vec::new()),
        seeds: std::sync::Mutex::new(Vec::new()),
    });
    let mut service = Projections::new(
        Arc::new(FixedRead { log: None }),
        Arc::clone(&fold) as Arc<dyn FoldCaller>,
    );
    register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
    let payload = json!({
        "id": "s1",
        "header": {},
        "inheritedEventCount": 0,
        "events": [{"type": "a", "seq": 1}, {"type": "b", "seq": 2}],
        "rows": {"permissions": {"ver": 2, "seq": 1, "val": "seeded"}},
    });
    let reply = service
        .serve(METHOD_HYDRATE, payload.to_string().as_bytes())
        .expect("hydrate");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["rows"]["permissions"]["val"],
        json!({ "tail": true }),
        "the fold unit advances to the log end"
    );
    let seeds = fold.seeds.lock().expect("lock");
    assert_eq!(seeds.as_slice(), &[(Some(json!("seeded")), Some(1))]);
}

#[test]
fn checkpoint_skips_push_units_without_a_cell() {
    let (mut service, _fold) = projections(None, json!("unused"));
    service
        .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
        .expect("push registration");
    let reply = service
        .serve(METHOD_CHECKPOINT, br#"{"id":"s1"}"#)
        .expect("checkpoint");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["rows"], json!({}), "no cell, no row");
}
/// A late (out-of-order) push must not rewind the observed watermark:
/// after seq=50 folds, a straggling seq=30 is dropped so the next
/// checkpoint cannot record the stale水位 (session.md item 12).
#[test]
fn out_of_order_updates_do_not_rewind_the_watermark() {
    let (mut service, _fold) = projections(None, json!({}));
    register(&mut service, "todos", &json!(1), 3).expect("register");
    let push = |seq: i64| {
        json!({ "id": "s1", "key": "todos", "seq": seq, "state": { "seq": seq } }).to_string()
    };
    service
        .serve(METHOD_UPDATE, push(50).as_bytes())
        .expect("the newer push lands");
    let stale = service
        .serve(METHOD_UPDATE, push(30).as_bytes())
        .expect_err("the stale push is refused");
    assert!(
        stale.contains("stale"),
        "the refusal names the stale watermark, got: {stale}"
    );
    // The checkpoint row carries the durable watermark: it must be the
    // newer seq, never the straggler's 30.
    let rows = service
        .serve(
            METHOD_CHECKPOINT,
            json!({ "id": "s1" }).to_string().as_bytes(),
        )
        .expect("checkpoint");
    let rows: Value = serde_json::from_slice(&rows).expect("json");
    assert_eq!(
        rows["rows"]["todos"]["seq"],
        json!(50),
        "the checkpoint watermark stays at the newer seq"
    );
    assert_eq!(rows["rows"]["todos"]["val"]["seq"], json!(50));
}

/// A stale push whose state matches the already-folded cell is an
/// idempotent no-op: a concurrent cold fold advanced the watermark past
/// the owner's append seq while the filter folded the same transition.
#[test]
fn a_stale_push_with_the_folded_state_is_accepted_but_never_rewinds() {
    let (mut service, _fold) = projections(None, json!({}));
    register(&mut service, "todos", &json!(1), 3).expect("register");
    let push = |seq: i64, state: Value| {
        json!({ "id": "s1", "key": "todos", "seq": seq, "state": state }).to_string()
    };
    let folded = json!({ "queue": [] });
    service
        .serve(METHOD_UPDATE, push(4, folded.clone()).as_bytes())
        .expect("newer push lands");
    service
        .serve(METHOD_UPDATE, push(2, folded.clone()).as_bytes())
        .expect("same folded state is redundant, not a failure");
    let different = service
        .serve(
            METHOD_UPDATE,
            push(3, json!({ "queue": ["other"] })).as_bytes(),
        )
        .expect_err("a different stale state stays refused");
    assert!(different.contains("stale"), "{different}");
    let rows = service
        .serve(
            METHOD_CHECKPOINT,
            json!({ "id": "s1" }).to_string().as_bytes(),
        )
        .expect("checkpoint");
    let rows: Value = serde_json::from_slice(&rows).expect("json");
    assert_eq!(rows["rows"]["todos"]["seq"], json!(4));
    assert_eq!(rows["rows"]["todos"]["val"], folded);
}

/// The legacy `seq = -1` sentinel means "this producer has no seq to
/// cite" (the seed-adoption leg and the session-created push both send
/// it). Comparing it against a folded watermark refused every such push
/// forever once any event had folded, so the producer could never
/// advance past its seed; the sentinel must adopt the existing
/// watermark instead — neither rewinding it nor being refused.
#[test]
fn a_legacy_minus_one_seq_adopts_the_folded_watermark() {
    let (mut service, _fold) = projections(None, json!({}));
    register(&mut service, "todos", &json!(1), 3).expect("register");
    let push = |seq: i64, state: &str| {
        json!({ "id": "s1", "key": "todos", "seq": seq, "state": state }).to_string()
    };
    service
        .serve(METHOD_UPDATE, push(40, "folded").as_bytes())
        .expect("the first push lands");
    // A producer without a seq pushes the sentinel: it must be accepted
    // and must not disturb the folded watermark.
    service
        .serve(METHOD_UPDATE, push(-1, "seedless").as_bytes())
        .expect("the legacy sentinel push must not be refused");
    let rows = service
        .serve(
            METHOD_CHECKPOINT,
            json!({ "id": "s1" }).to_string().as_bytes(),
        )
        .expect("checkpoint");
    let rows: Value = serde_json::from_slice(&rows).expect("json");
    assert_eq!(
        rows["rows"]["todos"]["seq"],
        json!(40),
        "the sentinel adopts the folded watermark instead of rewinding it"
    );
    assert_eq!(
        rows["rows"]["todos"]["val"],
        json!("seedless"),
        "the state still advances"
    );
    // A real stale push after that is still refused.
    let stale = service
        .serve(METHOD_UPDATE, push(10, "late").as_bytes())
        .expect_err("a genuine straggler is still refused");
    assert!(stale.contains("stale"), "{stale}");
}

/// A change sink that records every published change.
#[derive(Debug, Default)]
struct RecordingSink {
    changes: std::sync::Mutex<Vec<super::ProjectionChange>>,
}

impl super::ChangeSink for RecordingSink {
    fn publish(&self, change: &super::ProjectionChange) {
        self.changes.lock().expect("lock").push(change.clone());
    }
}

/// A change sink whose underlying `emit` fails (the bus refuses the event);
/// the contract is that a refused emit never fails or rewinds the publish.
#[derive(Debug)]
struct FailingSink;

impl super::ChangeSink for FailingSink {
    fn publish(&self, _change: &super::ProjectionChange) {
        // Real sinks swallow the emit status entirely; a sink that did
        // propagate it would still not let `serve_update` fail, because the
        // trait returns `()`. This type documents that no fallible path leaks.
    }
}

fn with_sink(mut service: Projections) -> (Projections, Arc<RecordingSink>) {
    let sink = Arc::new(RecordingSink::default());
    service.attach_change_sink(Arc::clone(&sink) as Arc<dyn super::ChangeSink>);
    (service, sink)
}

fn push_value(key: &str, seq: i64, value: &str) -> String {
    json!({
        "id": "s1",
        "key": key,
        "seq": seq,
        "state": { "v": value },
        "view": { "v": value },
    })
    .to_string()
}

/// A push for a unit that carries the host fold state but declares no wire
/// view (the host-only arm).
fn push_state_only(key: &str, seq: i64, value: &str) -> String {
    json!({ "id": "s1", "key": key, "seq": seq, "state": { "v": value } }).to_string()
}

#[test]
fn update_emits_only_when_the_value_changes() {
    let (mut service, _fold) = projections(None, json!({}));
    register_push_view(&mut service, "todos", 1).expect("register");
    let (service, sink) = with_sink(service);
    let (mut service, _view) = with_view(service);
    service
        .serve(METHOD_UPDATE, push_value("todos", 1, "v1").as_bytes())
        .expect("first publish");
    // A same-value push must not emit (dsh `!Object.is(prev, next)`).
    service
        .serve(METHOD_UPDATE, push_value("todos", 2, "v1").as_bytes())
        .expect("same value");
    service
        .serve(METHOD_UPDATE, push_value("todos", 3, "v2").as_bytes())
        .expect("changed publish");
    let changes = sink.changes.lock().expect("lock");
    assert_eq!(changes.len(), 2, "only the two real changes emit");
    assert_eq!(changes[0].changes[0].val, json!({ "v": "v1" }));
    assert_eq!(changes[0].seq, 1);
    assert_eq!(changes[0].session_id, "s1");
    assert_eq!(changes[0].changes[0].key, "todos");
    assert_eq!(changes[1].changes[0].val, json!({ "v": "v2" }));
    assert_eq!(changes[1].seq, 3);
}

/// A wire-value transition publishes even when the deep state also moved:
/// the `plan` unit's `{active, pending}` crop flips while the host state
/// keeps its extra keys, and that flip MUST reach the browser.
/// The batch update form publishes ONE frame carrying every changed
/// client-visible unit, tagged with the log watermark.
#[test]
fn a_batch_update_publishes_one_frame_with_every_changed_unit() {
    let (mut service, _fold) = projections(None, json!({}));
    register_push_view(&mut service, "todos", 1).expect("register");
    register_push_view(&mut service, "goal", 1).expect("register");
    let (service, sink) = with_sink(service);
    let (mut service, _view) = with_view(service);
    let payload = json!({
        "id": "s1",
        "seq": 7,
        "changes": [
            { "key": "todos", "state": { "v": "t" }, "view": { "v": "t" } },
            { "key": "goal", "state": { "v": "g" }, "view": { "v": "g" } },
        ],
    });
    service
        .serve(METHOD_UPDATE, payload.to_string().as_bytes())
        .expect("batch update");
    let changes = sink.changes.lock().expect("lock");
    assert_eq!(changes.len(), 1, "one frame per driven event");
    assert_eq!(changes[0].seq, 7);
    assert_eq!(changes[0].changes.len(), 2);
    assert_eq!(changes[0].changes[0].key, "todos");
    assert_eq!(changes[0].changes[1].key, "goal");
}

#[test]
fn a_wire_transition_publishes() {
    /// The plan-shaped view: `{active, pending}` derived from the state.
    #[derive(Debug)]
    struct PlanView;

    impl ViewCaller for PlanView {
        fn call_view(
            &self,
            _endpoint: &ViewEndpoint,
            state: &Value,
        ) -> Result<Option<Value>, String> {
            let active = state
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let wanted = state.get("wanted").and_then(Value::as_bool);
            Ok(Some(json!({
                "active": active,
                "pending": wanted.is_some_and(|wanted| Some(wanted) != Some(active)),
            })))
        }
    }

    let mut service = projections(None, json!("unused")).0;
    service.attach_view_caller(Arc::new(PlanView) as Arc<dyn ViewCaller>);
    register_push_view(&mut service, "plan", 3).expect("register");
    let (service, sink) = with_sink(service);
    let mut service = service;
    service
        .serve(METHOD_UPDATE, json!({ "id": "s1", "key": "plan", "seq": 1,
            "state": { "active": false, "wanted": true, "running": null, "activeAtLastHeader": false },
            "view": { "active": false, "pending": true } }).to_string().as_bytes())
        .expect("first");
    service
        .serve(METHOD_UPDATE, json!({ "id": "s1", "key": "plan", "seq": 2,
            "state": { "active": true, "wanted": null, "running": null, "activeAtLastHeader": true },
            "view": { "active": true, "pending": false } }).to_string().as_bytes())
        .expect("the flip");
    let changes = sink.changes.lock().expect("lock");
    assert_eq!(changes.len(), 2, "the wire flip publishes: {changes:?}");
    assert_eq!(
        changes[1].changes[0].val,
        json!({ "active": true, "pending": false })
    );
}

/// A push that moves only host bookkeeping delivers an identical wire
/// value and must publish nothing (dsh gates on `!Object.is(prevView,
/// nextView)`, not on the host state).
#[test]
fn a_host_only_change_with_an_identical_view_publishes_nothing() {
    /// The `goal`-shaped view: the delivered value is the state's
    /// `current`, so `seenGoalIds` changes never reach the browser.
    #[derive(Debug)]
    struct CurrentView;

    impl ViewCaller for CurrentView {
        fn call_view(
            &self,
            _endpoint: &ViewEndpoint,
            state: &Value,
        ) -> Result<Option<Value>, String> {
            Ok(Some(state.get("current").cloned().unwrap_or(Value::Null)))
        }
    }

    let mut service = projections(None, json!("unused")).0;
    service.attach_view_caller(Arc::new(CurrentView) as Arc<dyn ViewCaller>);
    register_push_view(&mut service, "goal", 6).expect("register");
    let (service, sink) = with_sink(service);
    let mut service = service;
    let push = |seq: i64, seen: Value| {
        json!({ "id": "s1", "key": "goal", "seq": seq,
                "state": { "current": { "goal": { "id": "g" } }, "seenGoalIds": seen },
                "view": { "goal": { "id": "g" } } })
        .to_string()
    };
    service
        .serve(METHOD_UPDATE, push(1, json!(["g"])).as_bytes())
        .expect("first publish");
    // Only `seenGoalIds` grows; the delivered value is unchanged.
    service
        .serve(METHOD_UPDATE, push(2, json!(["g", "h"])).as_bytes())
        .expect("accepted but silent");
    let changes = sink.changes.lock().expect("lock");
    assert_eq!(
        changes.len(),
        1,
        "the bookkeeping-only push publishes nothing: {changes:?}"
    );
    assert_eq!(changes[0].seq, 1);
}

/// A unit whose wire value IS `null` still publishes: a cleared goal is a
/// real transition the browser must see, so presence of the `view` key
/// decides — never its nullness.
#[test]
fn a_null_view_value_still_publishes() {
    let (mut service, _fold) = projections(None, json!({}));
    register_push_view(&mut service, "goal", 6).expect("register");
    let (service, sink) = with_sink(service);
    let mut service = service;
    service
        .serve(
            METHOD_UPDATE,
            json!({ "id": "s1", "key": "goal", "seq": 4,
                    "state": { "current": { "goal": { "id": "g" } } },
                    "view": { "goal": { "id": "g" } } })
            .to_string()
            .as_bytes(),
        )
        .expect("first publish");
    // The clear: the state changes AND the wire value is null.
    service
        .serve(
            METHOD_UPDATE,
            json!({ "id": "s1", "key": "goal", "seq": 5,
                    "state": { "current": null }, "view": null })
            .to_string()
            .as_bytes(),
        )
        .expect("the clear publishes");
    let changes = sink.changes.lock().expect("lock");
    assert_eq!(
        changes.len(),
        2,
        "the clear is a real transition: {changes:?}"
    );
    assert_eq!(
        changes[1].changes[0].val,
        json!(null),
        "the null view is published as-is"
    );
    assert_eq!(changes[1].seq, 5);
}

/// A host-only unit publishes nothing: dsh skips viewless units in the
/// change feed exactly as it skips them in snapshots.
#[test]
fn a_viewless_unit_publishes_no_change_frame() {
    let (mut service, _fold) = projections(None, json!({}));
    service
        .serve(
            METHOD_REGISTER,
            br#"{"key":"turnBoundary","stateVersion":2}"#,
        )
        .expect("host-only register");
    let (mut service, sink) = with_sink(service);
    service
        .serve(
            METHOD_UPDATE,
            push_state_only("turnBoundary", 1, "v1").as_bytes(),
        )
        .expect("push accepted");
    assert_eq!(sink.changes.lock().expect("lock").len(), 0);
}

/// The change frame carries the WIRE value, not the pushed fold state.
#[test]
fn a_change_frame_carries_the_viewed_value() {
    let (mut service, _fold) = projections(None, json!({}));
    register_push_view(&mut service, "todos", 1).expect("register");
    let (service, sink) = with_sink(service);
    let (mut service, _view) = with_view(service);
    service
        .serve(METHOD_UPDATE, push_value("todos", 1, "wire").as_bytes())
        .expect("publish");
    let changes = sink.changes.lock().expect("lock");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].changes[0].val, json!({ "v": "wire" }));
}

#[test]
fn a_failed_emit_does_not_roll_back_the_published_cell() {
    let (mut service, _fold) = projections(None, json!({}));
    register_push_view(&mut service, "todos", 1).expect("register");
    service.attach_change_sink(Arc::new(FailingSink) as Arc<dyn super::ChangeSink>);
    service.attach_view_caller(Arc::new(IdentityView::default()) as Arc<dyn ViewCaller>);
    service
        .serve(METHOD_UPDATE, push_value("todos", 5, "kept").as_bytes())
        .expect("serve_update succeeds despite the failing sink");
    // The cell is authoritative: state-of reads the new value.
    let reply = service
        .serve(
            METHOD_STATE_OF,
            json!({ "id": "s1", "key": "todos" }).to_string().as_bytes(),
        )
        .expect("state-of");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["state"], json!({ "v": "kept" }));
}

#[test]
fn an_emit_without_an_attached_sink_is_a_no_op() {
    let (mut service, _fold) = projections(None, json!({}));
    register_push_view(&mut service, "todos", 1).expect("register");
    // No sink attached: the publish still succeeds (the notification is the
    // only thing skipped).
    service
        .serve(METHOD_UPDATE, push_value("todos", 1, "v1").as_bytes())
        .expect("publish without a sink");
}

#[test]
fn the_projection_changed_event_name_matches_the_wire_constant() {
    // The gateway listens on the fr-wire name; a local drift would silently
    // stop the broadcast. Pin the one shared constant the shell emits with.
    assert_eq!(
        fr_wire::services::session_projections::EVENT_CHANGED,
        "session-projection/changed"
    );
}

/// The registry advances a fold-unit cell forward on a READ (the dsh
/// `cellFor`/`advanceCell`), so the cached checkpoint tracks the log
/// instead of freezing at the first materialization — the historical-log
/// load stall's root.
///
/// The advance runs on the read thread (never the event thread), so it may
/// `require` a registrant's fold endpoint without a reentrancy ring.
#[test]
fn advance_folds_the_tail_and_reuses_a_covering_cell() {
    /// One recorded fold: the seed, the fromSeq, and the log length.
    type FoldCall = (Option<Value>, Option<i64>, u32);

    #[derive(Debug)]
    struct CounterFold {
        seen: std::sync::Mutex<Vec<FoldCall>>,
    }
    impl FoldCaller for CounterFold {
        fn call_fold(
            &self,
            _endpoint: &FoldEndpoint,
            log: &ColdLog,
            seed: Option<&Value>,
            from_seq: Option<i64>,
        ) -> Result<Value, String> {
            let start = seed.and_then(Value::as_u64).unwrap_or(0);
            let added = log
                .events
                .iter()
                .filter(|event| {
                    !from_seq.is_some_and(|from| {
                        event
                            .get("seq")
                            .and_then(Value::as_i64)
                            .is_some_and(|seq| seq <= from)
                    })
                })
                .count() as u64;
            self.seen.lock().expect("lock").push((
                seed.cloned(),
                from_seq,
                u32::try_from(log.events.len()).unwrap_or(u32::MAX),
            ));
            Ok(json!(start + added))
        }
    }
    let read = Arc::new(GrowingRead {
        header: json!({ "id": "s1" }),
        events: std::sync::Mutex::new(vec![json!({ "seq": 0 })]),
    });
    let fold = Arc::new(CounterFold {
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let mut service = Projections::new(
        Arc::clone(&read) as Arc<dyn ColdLogRead>,
        Arc::clone(&fold) as Arc<dyn FoldCaller>,
    );
    register(&mut service, "todos", &json!(1), 3).expect("register");
    // First advance on a missing cell folds the whole log (seq 0).
    let first = service
        .advance("s1", "todos")
        .expect("advance")
        .expect("cell");
    assert_eq!(first.state, json!(1));
    assert_eq!(first.observed_seq, 0);
    // The log grows; the next advance folds only the new tail with a seed.
    read.events.lock().expect("lock").push(json!({ "seq": 1 }));
    let second = service
        .advance("s1", "todos")
        .expect("advance")
        .expect("cell");
    assert_eq!(
        second.state,
        json!(2),
        "the fold starts from the seeded state"
    );
    assert_eq!(second.observed_seq, 1);
    {
        let seen = fold.seen.lock().expect("lock");
        assert_eq!(seen.len(), 2, "a full fold + a tail fold");
        assert_eq!(seen[0].0, None, "the first fold has no seed");
        assert_eq!(seen[0].2, 1, "the first fold folds the whole log");
        assert_eq!(
            seen[1].0,
            Some(json!(1)),
            "the tail fold seeds the folded state"
        );
        assert_eq!(seen[1].1, Some(0), "the tail fold skips at or below seq 0");
        assert_eq!(
            seen[1].2, 2,
            "the tail fold still carries the whole log + fromSeq"
        );
    }
    // A third advance over an unchanged log reuses the cell (no fold).
    service.advance("s1", "todos").expect("advance");
    assert_eq!(
        fold.seen.lock().expect("lock").len(),
        2,
        "a covering cell is not re-folded"
    );
}

/// The read advance folds a push unit nowhere: its registrant owns the tail.
#[test]
fn advance_leaves_a_push_unit_to_its_registrant() {
    let (mut service, fold) = projections(
        Some(ColdLog {
            header: json!({ "id": "s1" }),
            inherited_event_count: 0,
            events: vec![json!({ "seq": 0 })],
        }),
        json!("state"),
    );
    // A push unit (no fold endpoint).
    register_push_view(&mut service, "todos", 1).expect("register");
    service.advance("s1", "todos").expect("advance");
    assert!(
        fold.seen.lock().expect("lock").is_empty(),
        "a push unit's cell is never folded on read"
    );
}

/// A live registry folds the tail on EVERY read (the dsh `advanceCell`): a
/// stored checkpoint after several turns reflects the log end, not the
/// first materialization.
#[test]
fn a_checkpoint_reads_the_advanced_cell() {
    let read = Arc::new(GrowingRead {
        header: json!({ "id": "s1" }),
        events: std::sync::Mutex::new(vec![json!({ "seq": 0 })]),
    });
    let mut service = Projections::new(
        Arc::clone(&read) as Arc<dyn ColdLogRead>,
        Arc::new(RecordingFold {
            state: json!("v0"),
            seen: std::sync::Mutex::new(Vec::new()),
            seeds: std::sync::Mutex::new(Vec::new()),
        }) as Arc<dyn FoldCaller>,
    );
    register(&mut service, "todos", &json!(1), 3).expect("register");
    // First checkpoint folds seq 0.
    let rows: Value = serde_json::from_slice(
        &service
            .serve(
                METHOD_CHECKPOINT,
                json!({ "id": "s1" }).to_string().as_bytes(),
            )
            .expect("checkpoint"),
    )
    .expect("json");
    assert_eq!(rows["rows"]["todos"]["seq"], json!(0));
    // The log grows; the next checkpoint reads seq 1 (fresh).
    read.events.lock().expect("lock").push(json!({ "seq": 1 }));
    let rows: Value = serde_json::from_slice(
        &service
            .serve(
                METHOD_CHECKPOINT,
                json!({ "id": "s1" }).to_string().as_bytes(),
            )
            .expect("checkpoint"),
    )
    .expect("json");
    assert_eq!(
        rows["rows"]["todos"]["seq"],
        json!(1),
        "the checkpoint tracks the log end (no freeze)"
    );
}

/// A checkpoint over several registered units reads the log ONCE (the
/// per-unit advance must not re-serialize the whole log per key — the
/// historical-log-load cost the fix exists to remove).
#[test]
fn a_checkpoint_reads_the_log_once_for_every_unit() {
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut service = Projections::new(
        Arc::new(CountingRead {
            log: ColdLog {
                header: json!({ "id": "s1" }),
                inherited_event_count: 0,
                events: vec![json!({ "seq": 0 })],
            },
            reads: Arc::clone(&reads),
        }) as Arc<dyn ColdLogRead>,
        Arc::new(RecordingFold {
            state: json!("v0"),
            seen: std::sync::Mutex::new(Vec::new()),
            seeds: std::sync::Mutex::new(Vec::new()),
        }) as Arc<dyn FoldCaller>,
    );
    register(&mut service, "a", &json!(1), 3).expect("register a");
    register(&mut service, "b", &json!(1), 3).expect("register b");
    register(&mut service, "c", &json!(1), 3).expect("register c");
    service
        .serve(
            METHOD_CHECKPOINT,
            json!({ "id": "s1" }).to_string().as_bytes(),
        )
        .expect("checkpoint");
    assert_eq!(
        reads.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "three units, one log read"
    );
}
/// A tail-aware read source: records every requested start offset and
/// returns only events at or after it (the live `SESSION_READ {from}` shape).
struct TailRead {
    header: Value,
    events: std::sync::Mutex<Vec<Value>>,
    starts: std::sync::Mutex<Vec<i64>>,
}

impl ColdLogRead for TailRead {
    fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
        Ok(Some(ColdLog {
            header: self.header.clone(),
            inherited_event_count: 0,
            events: self.events.lock().expect("lock").clone(),
        }))
    }

    fn cold_read_from(&self, _id: &str, from_seq: i64) -> Result<Option<ColdLog>, String> {
        self.starts.lock().expect("lock").push(from_seq);
        let events = self
            .events
            .lock()
            .expect("lock")
            .iter()
            .filter(|event| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_none_or(|seq| seq >= from_seq)
            })
            .cloned()
            .collect();
        Ok(Some(ColdLog {
            header: self.header.clone(),
            inherited_event_count: 0,
            events,
        }))
    }
}

#[test]
fn checkpoint_resumes_from_the_folded_watermark_and_only_folds_new_rows() {
    let read = Arc::new(TailRead {
        header: json!({ "id": "s1" }),
        events: std::sync::Mutex::new(vec![
            json!({ "seq": 0, "type": "permission/preset", "data": {} }),
            json!({ "seq": 1, "type": "permission/preset", "data": {} }),
        ]),
        starts: std::sync::Mutex::new(Vec::new()),
    });
    let fold = Arc::new(RecordingFold {
        state: json!({ "preset": "workspace-write" }),
        seen: std::sync::Mutex::new(Vec::new()),
        seeds: std::sync::Mutex::new(Vec::new()),
    });
    let mut service = Projections::new(
        Arc::clone(&read) as Arc<dyn ColdLogRead>,
        Arc::clone(&fold) as Arc<dyn FoldCaller>,
    );
    service
        .serve(
            METHOD_REGISTER,
            br#"{"key":"permissions","stateVersion":2,"fold":{"service":"permission-presets","method":2}}"#,
        )
        .expect("register fold unit");
    let payload = json!({ "id": "s1" }).to_string();
    service
        .serve(METHOD_CHECKPOINT, payload.as_bytes())
        .expect("first checkpoint");
    assert_eq!(*read.starts.lock().expect("lock"), vec![0]);
    assert_eq!(fold.seen.lock().expect("lock").len(), 1);
    assert_eq!(fold.seen.lock().expect("lock")[0].1.events.len(), 2);

    // No new events: resume at the watermark, no fold call, no full read.
    service
        .serve(METHOD_CHECKPOINT, payload.as_bytes())
        .expect("idle checkpoint");
    assert_eq!(*read.starts.lock().expect("lock"), vec![0, 2]);
    assert_eq!(fold.seen.lock().expect("lock").len(), 1);

    // Two new events: only those two cross the fold call.
    read.events.lock().expect("lock").extend([
        json!({ "seq": 2, "type": "permission/preset", "data": {} }),
        json!({ "seq": 3, "type": "permission/preset", "data": {} }),
    ]);
    let reply = service
        .serve(METHOD_CHECKPOINT, payload.as_bytes())
        .expect("incremental checkpoint");
    assert_eq!(*read.starts.lock().expect("lock"), vec![0, 2, 2]);
    let seen = fold.seen.lock().expect("lock");
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].1.events.len(), 2);
    assert_eq!(
        seen[1]
            .1
            .events
            .iter()
            .filter_map(|event| event.get("seq").and_then(Value::as_i64))
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    let seeds = fold.seeds.lock().expect("lock");
    assert_eq!(seeds[1].1, Some(1));
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["rows"]["permissions"]["seq"], 3);
}
