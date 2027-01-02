// Rust guideline compliant 2026-12-31
//! Shell tests over a scripted host vtable: descriptor pins, activation
//! wiring (grants, projection registration, two-phase domain open, startup
//! settle write), the fold/watch/decide service face, and teardown close.

use std::ffi::c_void;
use std::sync::{Condvar, Mutex};

use dougong_abi::{HostExports, STATUS_FAILED, STATUS_INACTIVE, STATUS_OK};
use serde_json::{Value, json};

#[derive(Default)]
struct FakeHost {
    require_calls: Mutex<Vec<(String, u32, Value)>>,
    grants: Mutex<Vec<(String, String)>>,
    open_snapshot: Mutex<Value>,
    set_global_fail: Mutex<bool>,
    web_api_inactive: Mutex<usize>,
    web_api_fail: Mutex<bool>,
    web_api_granted: Mutex<usize>,
    web_api_granted_cv: Condvar,
}

impl FakeHost {
    fn with_snapshot(snapshot: Value) -> Self {
        let host = Self::default();
        *host.open_snapshot.lock().expect("lock") = snapshot;
        host
    }

    fn require_calls(&self) -> Vec<(String, u32, Value)> {
        self.require_calls.lock().expect("lock").clone()
    }

    fn grants(&self) -> Vec<(String, String)> {
        self.grants.lock().expect("lock").clone()
    }

    fn find(&self, service: &str, method: u32) -> Option<Value> {
        self.require_calls()
            .into_iter()
            .find(|(name, selector, _)| name == service && *selector == method)
            .map(|(_, _, payload)| payload)
    }

    fn count(&self, service: &str, method: u32) -> usize {
        self.require_calls()
            .iter()
            .filter(|(name, selector, _)| name == service && *selector == method)
            .count()
    }
}

unsafe fn read_text(pointer: *const u8, length: usize) -> String {
    if length == 0 || pointer.is_null() {
        return String::new();
    }
    // SAFETY: the host contract keeps the byte range readable for this call.
    let bytes = unsafe { fr_host_link::read_host_slice(pointer, length) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe fn write_reply(
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
    status: i32,
    body: &[u8],
) -> i32 {
    if body.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: capacity was checked and the caller owns `out`/`out_len`.
    unsafe {
        std::ptr::copy_nonoverlapping(body.as_ptr(), out, body.len());
        *out_len = body.len();
    }
    status
}

unsafe extern "C" fn fake_require(
    host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the live FakeHost pointer installed by the test.
    let host = unsafe { &*(host as *const FakeHost) };
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let service = unsafe { read_text(service, service_len) };
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: the caller passed a readable byte range.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    host.require_calls
        .lock()
        .expect("lock")
        .push((service.clone(), method, payload));
    let (status, body) = match (service.as_str(), method) {
        ("session-projections", 1000) => (STATUS_OK, json!({})),
        ("storage-domain", 1) => (STATUS_OK, host.open_snapshot.lock().expect("lock").clone()),
        ("storage-domain", 7) => {
            if *host.set_global_fail.lock().expect("lock") {
                (STATUS_FAILED, json!({"error": "storage write failed"}))
            } else {
                (STATUS_OK, json!({"ok": true}))
            }
        }
        ("storage-domain", 9..=11) => (STATUS_OK, json!({"ok": true})),
        _ => (
            STATUS_FAILED,
            json!({"error": format!("unexpected {service}#{method}")}),
        ),
    };
    let bytes = serde_json::to_vec(&body).unwrap_or_default();
    // SAFETY: the vtable copy remains live for the call.
    unsafe { write_reply(out_buf, cap, out_len, status, &bytes) }
}

unsafe extern "C" fn fake_grant(
    host: *mut c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: the handle is the live FakeHost pointer installed by the test.
    let host = unsafe { &*(host as *const FakeHost) };
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let target = unsafe { read_text(target, target_len) };
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let granted = unsafe { read_text(granted, granted_len) };
    host.grants
        .lock()
        .expect("lock")
        .push((target.clone(), granted.clone()));
    if target == "webApi" && granted == "sessionAutoResume" {
        if *host.web_api_fail.lock().expect("lock") {
            return STATUS_FAILED;
        }
        let mut remaining = host.web_api_inactive.lock().expect("lock");
        if *remaining > 0 {
            *remaining -= 1;
            drop(remaining);
            return STATUS_INACTIVE;
        }
        drop(remaining);
        let mut granted_count = host.web_api_granted.lock().expect("lock");
        *granted_count += 1;
        host.web_api_granted_cv.notify_all();
        drop(granted_count);
    }
    STATUS_OK
}

/// Waits for the background `webApi` grant lane to land its grant.
fn wait_for_web_api_grant(host: &FakeHost) {
    let (granted, outcome) = host
        .web_api_granted_cv
        .wait_timeout_while(
            host.web_api_granted.lock().expect("lock"),
            std::time::Duration::from_secs(5),
            |count| *count == 0,
        )
        .expect("lock");
    let landed = *granted > 0;
    drop(granted);
    assert!(
        !outcome.timed_out() && landed,
        "the webApi grant lane lands the grant"
    );
}

fn host_exports(host: &FakeHost) -> HostExports {
    HostExports {
        host_handle: std::ptr::from_ref(host).cast_mut().cast::<c_void>(),
        require: fake_require,
        grant: fake_grant,
        ..fr_wire::vtable::inert_host_exports()
    }
}

fn empty_snapshot() -> Value {
    json!({
        "records": { "running": {}, "runs": {} },
        "global": null,
    })
}

unsafe fn run_setup(host: &FakeHost, config: &[u8]) -> *mut c_void {
    let exports = host_exports(host);
    let (pointer, length) = if config.is_empty() {
        (std::ptr::null(), 0)
    } else {
        (config.as_ptr(), config.len())
    };
    // SAFETY: the exports and config buffers stay live for the call.
    unsafe { super::setup(&raw const exports, pointer, length) }
}

#[test]
fn descriptor_listens_only_to_the_auto_resume_face() {
    let descriptor: Value =
        serde_json::from_str(&super::descriptor_json()).expect("descriptor JSON");
    assert_eq!(
        descriptor["listen"],
        json!({"session/event-auto-resume": 1})
    );
}

#[test]
fn plugin_shell_opens_the_domain_registers_the_projection_and_grants_web_api() {
    let host = FakeHost::with_snapshot(empty_snapshot());
    *host.web_api_inactive.lock().expect("lock") = 1;
    let descriptor: Value =
        serde_json::from_str(&super::descriptor_json()).expect("descriptor JSON");
    assert_eq!(descriptor["name"], "fr-session-auto-resume");
    assert_eq!(descriptor["provide"], json!(["sessionAutoResume"]));
    for inject in [
        "storage-domain",
        "session-projections",
        "session-persistence",
        "agent",
        "session-title",
    ] {
        assert!(
            descriptor["inject"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row == inject)),
            "missing inject {inject}: {descriptor}"
        );
    }
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let raw = unsafe { run_setup(&host, b"{}") };
    assert!(!raw.is_null(), "setup succeeds");
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let state = unsafe { &*(raw.cast::<super::ShellState>()) };
    let register = host
        .find("session-projections", 1000)
        .expect("projection registration");
    assert_eq!(register["key"], "sessionAutoResumeTurn");
    assert_eq!(register["stateVersion"], 1);
    assert_eq!(
        register["fold"],
        json!({"service": "sessionAutoResume", "method": 1})
    );
    let open = host.find("storage-domain", 1).expect("domain open payload");
    assert_eq!(open["name"], "session_auto_resume");
    assert_eq!(open["version"], 1);
    assert_eq!(open["tables"], json!(["running", "runs"]));
    assert_eq!(open["hasGlobal"], true);
    assert_eq!(host.count("storage-domain", 10), 1, "commit once");
    let settle = host
        .find("storage-domain", 7)
        .expect("startup settle write");
    assert_eq!(settle["domain"], "session_auto_resume");
    assert_eq!(settle["value"], json!({"settled": false}));
    assert_eq!(
        host.count("storage-domain", 9),
        0,
        "no close before teardown"
    );
    wait_for_web_api_grant(&host);
    let grants = host.grants();
    assert!(
        grants
            .iter()
            .any(|(target, granted)| target == "session-projections"
                && granted == "sessionAutoResume"),
        "{grants:?}"
    );
    assert_eq!(
        grants
            .iter()
            .filter(|(target, granted)| target == "webApi" && granted == "sessionAutoResume")
            .count(),
        2,
        "one inactive retry then the successful grant: {grants:?}"
    );

    let described = super::serve(state, super::METHOD_DESCRIBE, &[]).expect("describe");
    let described: Value = serde_json::from_slice(&described).expect("JSON");
    assert_eq!(described["service"], "sessionAutoResume");
    assert_eq!(described["name"], "fr-session-auto-resume");

    let fold_request = serde_json::to_vec(&json!({
        "header": {},
        "inheritedEventCount": 0,
        "events": [
            {"type": "turn/start", "seq": 0, "time": 0, "data": {"turn": 1}},
            {"type": "session/title", "seq": 1, "time": 0,
             "data": {"title": "T", "messageSeqs": [], "source": {"kind": "fallback"}}},
        ],
        "seed": null,
        "fromSeq": null,
    }))
    .expect("fold request");
    let folded = super::serve(state, super::METHOD_FOLD, &fold_request).expect("fold");
    let folded: Value = serde_json::from_slice(&folded).expect("JSON");
    assert_eq!(folded["state"], json!({"latestTurn": "open", "title": "T"}));

    let opened = super::serve(state, super::METHOD_WATCH_OPEN, b"{}").expect("watch open");
    let opened: Value = serde_json::from_slice(&opened).expect("JSON");
    assert_eq!(opened["frames"].as_array().map(Vec::len), Some(1));
    assert_eq!(opened["frames"][0]["previousRun"], "settled");
    assert_eq!(opened["frames"][0]["selectionLimit"], 10);
    assert_eq!(opened["frames"][0]["items"], json!([]));
    assert_eq!(opened["frames"][0]["earlierRuns"], json!([]));
    assert_eq!(opened["cursor"], 1);

    // SAFETY: the raw handle came from setup and teardown runs exactly once.
    unsafe { super::teardown(raw) };
    let close = host
        .find("storage-domain", 9)
        .expect("domain close on teardown");
    assert_eq!(close["domain"], "session_auto_resume");
}

#[test]
fn plugin_shell_refuses_activation_on_bad_marker_or_settle_write_failure() {
    // A stored marker that fails the record schema refuses the prepared open.
    let host = FakeHost::with_snapshot(json!({
        "records": { "running": { "bad": { "title": 5 } }, "runs": {} },
        "global": null,
    }));
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let raw = unsafe { run_setup(&host, b"{}") };
    assert!(raw.is_null(), "invalid marker declines activation");
    assert!(
        host.find("storage-domain", 11).is_some(),
        "the prepared open is refused: {:?}",
        host.require_calls()
    );
    assert_eq!(host.count("storage-domain", 10), 0);
    assert_eq!(host.count("storage-domain", 7), 0);

    // The startup settled write failure declines activation and closes the
    // committed domain.
    let host = FakeHost::with_snapshot(empty_snapshot());
    *host.set_global_fail.lock().expect("lock") = true;
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let raw = unsafe { run_setup(&host, b"{}") };
    assert!(raw.is_null(), "settle write failure declines activation");
    assert_eq!(host.count("storage-domain", 10), 1);
    assert_eq!(host.count("storage-domain", 7), 1);
    assert_eq!(host.count("storage-domain", 9), 1);

    // A committed webApi that refuses the grant declines activation.
    let host = FakeHost::with_snapshot(empty_snapshot());
    *host.web_api_fail.lock().expect("lock") = true;
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let raw = unsafe { run_setup(&host, b"{}") };
    assert!(raw.is_null(), "webApi grant refusal declines activation");
    assert_eq!(host.count("session-projections", 1000), 0);
    assert_eq!(host.count("storage-domain", 1), 0);
}

#[test]
fn plugin_shell_retries_the_web_api_grant_until_the_provider_commits() {
    let host = FakeHost::with_snapshot(empty_snapshot());
    // The pre-fix bounded window gave up after 10 refused attempts and never
    // granted; the Web API can commit well after that on a loaded boot.
    *host.web_api_inactive.lock().expect("lock") = 10;
    // SAFETY: the fixture keeps the pointer and byte ranges live for the test call.
    let raw = unsafe { run_setup(&host, b"{}") };
    assert!(!raw.is_null(), "setup succeeds while the grant is pending");
    wait_for_web_api_grant(&host);
    let web_api_attempts = host
        .grants()
        .into_iter()
        .filter(|(target, granted)| target == "webApi" && granted == "sessionAutoResume")
        .count();
    assert_eq!(
        web_api_attempts, 11,
        "ten refused attempts then the successful grant"
    );

    // SAFETY: the raw handle came from setup and teardown runs exactly once.
    unsafe { super::teardown(raw) };
    assert!(
        host.find("storage-domain", 9).is_some(),
        "teardown closes the committed domain"
    );
}

#[test]
fn resume_refusal_classification_keeps_the_writer_held_code() {
    use crate::driver::ResolveError;
    let writer = crate::outbound::classify_resume_refusal(
        "session resume failed: require session-persistence.1001 failed with host status 1: {\"error\":\"session/writer-held: session \\\"s1\\\" is already owned by another writer\"}".to_owned(),
    );
    match writer {
        ResolveError::Coded { code, message } => {
            assert_eq!(code, "session/writer-held");
            assert_eq!(message, "session \"s1\" is already owned by another writer");
        }
        other => panic!("expected coded writer-held, got {other:?}"),
    }
    // A session id containing "not found" must not shadow the coded refusal.
    let shadowed = crate::outbound::classify_resume_refusal(
        "session resume failed: require session-persistence.1001 failed with host status 1: {\"error\":\"session/writer-held: session \\\"x not found y\\\" is already owned by another writer\"}".to_owned(),
    );
    assert!(matches!(
        shadowed,
        ResolveError::Coded { code, .. } if code == "session/writer-held"
    ));
}

#[test]
fn resume_refusal_classification_preserves_not_found_and_uncoded() {
    use crate::driver::ResolveError;
    assert!(matches!(
        crate::outbound::classify_resume_refusal("session \"s1\" not found".to_owned()),
        ResolveError::NotFound(_)
    ));
    assert!(matches!(
        crate::outbound::classify_resume_refusal("boom".to_owned()),
        ResolveError::Uncoded(_)
    ));
}
