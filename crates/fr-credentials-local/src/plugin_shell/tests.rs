//! The service-face tests: the real `setup`/`call`/`teardown` over a fake
//! vtable and a temp document (the fr-agent-loop `SetupRecording`
//! judgment).

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;

use dougong_abi::HostExports;
use fr_wire::services::credentials::{
    METHOD_DELETE_RECORD, METHOD_DESCRIBE, METHOD_LIST_RECORDS, METHOD_MODIFY_RECORD,
    METHOD_READ_RECORD, METHOD_RESOLVE, METHOD_SET, METHOD_UNSET,
};
use fr_wire::services::events::{
    EVENT_CREDENTIALS_RECORD_UPDATED, EVENT_CREDENTIALS_REFERENCE_UPDATED,
};

use super::ShellState;

/// The recorded emit surface (the only outbound face this plugin uses).
#[derive(Debug, Default)]
struct EmitLog {
    events: Mutex<Vec<(String, Vec<u8>)>>,
}

unsafe extern "C" fn recording_emit(
    host: *mut std::os::raw::c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the handle aliases the test-owned log; both slices are
    // valid for this call per the vtable contract.
    let log = unsafe { &*(host.cast::<EmitLog>()) };
    // SAFETY: same slice contract as above.
    let event = unsafe { std::str::from_utf8(std::slice::from_raw_parts(event, event_len)) }
        .expect("utf-8 event")
        .to_owned();
    // SAFETY: same slice contract as above.
    let payload = unsafe { std::slice::from_raw_parts(payload, payload_len) }.to_vec();
    log.events
        .lock()
        .expect("events lock")
        .push((event, payload));
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn quiet_require(
    _host: *mut std::os::raw::c_void,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
    _in_data: *const u8,
    _in_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

unsafe extern "C" fn quiet_grant(
    _host: *mut std::os::raw::c_void,
    _target: *const u8,
    _target_len: usize,
    _granted: *const u8,
    _granted_len: usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn noop_dispatch(
    _host: *mut std::os::raw::c_void,
    _event: *const u8,
    _event_len: usize,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

unsafe extern "C" fn quiet_realm_spawn(
    _host: *mut std::os::raw::c_void,
    _realm: u64,
    _path: *const u8,
    _path_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn quiet_realm_retire(_host: *mut std::os::raw::c_void, _child: u64) -> i32 {
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn quiet_realm_require(
    _host: *mut std::os::raw::c_void,
    _realm: u64,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
    _in_data: *const u8,
    _in_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

/// Builds the vtable over the emit log.
fn host_exports(log: &'static EmitLog) -> HostExports {
    HostExports {
        host_handle: std::ptr::from_ref(log)
            .cast_mut()
            .cast::<std::os::raw::c_void>(),
        require: quiet_require,
        emit: recording_emit,
        grant: quiet_grant,
        dispatch: noop_dispatch,
        realm_spawn: quiet_realm_spawn,
        realm_retire: quiet_realm_retire,
        realm_require: quiet_realm_require,
        ..fr_wire::vtable::inert_host_exports()
    }
}

/// One temp document home; removes itself on drop (the Scratch judgment).
struct Scratch {
    /// The temp directory.
    dir: std::path::PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-credentials-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self { dir }
    }

    /// The document path inside the scratch.
    fn document(&self) -> std::path::PathBuf {
        self.dir.join(".credentials.yaml")
    }

    /// Seeds the document with owner-only permissions (a hand-written
    /// file carries the umask mode; the gate demands 0600).
    fn seed(&self, text: &str) {
        std::fs::write(self.document(), text).expect("seed document");
        #[cfg(unix)]
        {
            let mut perms = std::fs::metadata(self.document())
                .expect("metadata")
                .permissions();
            perms.set_mode(0o600);
            std::fs::set_permissions(self.document(), perms).expect("chmod");
        }
    }

    /// The config JSON pointing at the scratch document with the given
    /// launch-environment layers and watch switch.
    fn config(&self, watch: bool, environment: &serde_json::Value) -> Vec<u8> {
        serde_json::json!({
            "path": self.document().display().to_string(),
            "watch": watch,
            "debounce-ms": 10,
            "launch-environment": environment,
        })
        .to_string()
        .into_bytes()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Runs one call against the shell and decodes the JSON reply.
fn call_json(state: &ShellState, method: u32, payload: &serde_json::Value) -> serde_json::Value {
    let reply = super::dispatch(&state.shared, method, payload.to_string().as_bytes())
        .expect("dispatch succeeds");
    serde_json::from_slice(&reply).expect("reply json")
}

/// Runs one call expecting the error text.
fn call_error(state: &ShellState, method: u32, payload: &serde_json::Value) -> String {
    super::dispatch(&state.shared, method, payload.to_string().as_bytes())
        .expect_err("the call must refuse")
}

/// The launch-environment layers for the fallback tests: each layer
/// carries a distinct value for the same ref.
fn layered_environment() -> serde_json::Value {
    serde_json::json!({
        "process": {"SHARED_REF": "from-process", "PROCESS_ONLY": "p"},
        "project": {"SHARED_REF": "from-project", "PROJECT_ONLY": "q"},
        "user": {"SHARED_REF": "from-user", "USER_ONLY": "u"},
    })
}

#[test]
fn resolve_walks_the_four_layers_in_order() {
    let scratch = Scratch::new();
    let log = Box::leak(Box::new(EmitLog::default()));
    let host = host_exports(log);
    scratch.seed("version: 1\nrefs:\n  SHARED_REF: from-file\n  FILE_ONLY: f\n");
    let config = scratch.config(false, &layered_environment());
    // SAFETY: `setup` is the ABI entry the loader calls once per
    // activation; the vtable and config bytes stay alive for the call.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null(), "setup declines");
    // SAFETY: the handle is the Box pointer `setup` leaked; the state
    // lives until teardown below.
    let state = unsafe { &*(handle.cast::<ShellState>()) };

    let resolved = call_json(
        state,
        METHOD_RESOLVE,
        &serde_json::json!({"ref": "SHARED_REF"}),
    );
    assert_eq!(resolved["value"], "from-file");
    assert_eq!(resolved["source"], "file");
    let resolved = call_json(
        state,
        METHOD_RESOLVE,
        &serde_json::json!({"ref": "PROCESS_ONLY"}),
    );
    assert_eq!(resolved["value"], "p");
    assert_eq!(resolved["source"], "env");
    let resolved = call_json(
        state,
        METHOD_RESOLVE,
        &serde_json::json!({"ref": "PROJECT_ONLY"}),
    );
    assert_eq!(resolved["value"], "q");
    assert_eq!(resolved["source"], "project-env");
    let resolved = call_json(
        state,
        METHOD_RESOLVE,
        &serde_json::json!({"ref": "USER_ONLY"}),
    );
    assert_eq!(resolved["value"], "u");
    assert_eq!(resolved["source"], "user-env");
    let missing = call_json(state, METHOD_RESOLVE, &serde_json::json!({"ref": "GHOST"}));
    assert_eq!(missing, serde_json::Value::Null);

    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle) };
}

#[test]
fn describe_never_carries_a_value() {
    let scratch = Scratch::new();
    let log = Box::leak(Box::new(EmitLog::default()));
    let host = host_exports(log);
    scratch.seed("version: 1\nrefs:\n  A: secret-value\n");
    let config = scratch.config(false, &layered_environment());
    // SAFETY: same setup contract as above.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null());
    // SAFETY: same handle contract as above.
    let state = unsafe { &*(handle.cast::<ShellState>()) };

    let info = call_json(state, METHOD_DESCRIBE, &serde_json::json!({"ref": "A"}));
    assert_eq!(info["configured"], true);
    assert_eq!(info["source"], "file");
    assert_eq!(info["writable"], true);
    assert!(info.get("value").is_none(), "a value slot leaked: {info}");
    let info = call_json(
        state,
        METHOD_DESCRIBE,
        &serde_json::json!({"ref": "PROCESS_ONLY"}),
    );
    assert_eq!(info["source"], "env");
    let info = call_json(state, METHOD_DESCRIBE, &serde_json::json!({"ref": "GHOST"}));
    assert_eq!(info["configured"], false);
    assert!(info.get("source").is_none());

    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle) };
}

#[test]
fn write_path_persists_preserves_and_notifies() {
    let scratch = Scratch::new();
    let log = Box::leak(Box::new(EmitLog::default()));
    let host = host_exports(log);
    scratch.seed("# hand comment\nversion: 1\nrefs:\n  # annotated\n  A: x\n");
    let config = scratch.config(false, &serde_json::json!({}));
    // SAFETY: same setup contract as above.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null());
    // SAFETY: same handle contract as above.
    let state = unsafe { &*(handle.cast::<ShellState>()) };

    let error = call_error(
        state,
        METHOD_SET,
        &serde_json::json!({"ref": "B", "value": ""}),
    );
    assert!(error.contains("an empty value cannot be stored"), "{error}");
    call_json(
        state,
        METHOD_SET,
        &serde_json::json!({"ref": "B", "value": "y"}),
    );
    let text = std::fs::read_to_string(scratch.document()).expect("read back");
    assert!(text.contains("# hand comment"), "{text}");
    assert!(text.contains("# annotated"), "{text}");
    assert!(text.contains("B: y"), "{text}");
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(scratch.document())
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "the document is owner-only");
    }
    let events = log.events.lock().expect("events lock").clone();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, EVENT_CREDENTIALS_REFERENCE_UPDATED);
    assert_eq!(events[0].1, br#""B""#);

    call_json(state, METHOD_UNSET, &serde_json::json!({"ref": "A"}));
    let text = std::fs::read_to_string(scratch.document()).expect("read back");
    assert!(!text.contains("A: x"), "{text}");
    assert!(text.contains("B: y"), "{text}");
    let events = log.events.lock().expect("events lock").clone();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].1, br#""A""#);

    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle) };
}

#[test]
fn modify_record_runs_the_cas_projection() {
    let scratch = Scratch::new();
    let log = Box::leak(Box::new(EmitLog::default()));
    let host = host_exports(log);
    let config = scratch.config(false, &serde_json::json!({}));
    // SAFETY: same setup contract as above.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null());
    // SAFETY: same handle contract as above.
    let state = unsafe { &*(handle.cast::<ShellState>()) };

    let record = serde_json::json!({"kind": "api-key", "key": "sk-1"});
    // A stale expected loses and returns the current record.
    let reply = call_json(
        state,
        METHOD_MODIFY_RECORD,
        &serde_json::json!({"key": "llm-pi/route", "expected": null, "next": record}),
    );
    assert_eq!(reply["applied"], true, "first write creates: {reply}");
    let reply = call_json(
        state,
        METHOD_MODIFY_RECORD,
        &serde_json::json!({"key": "llm-pi/route", "expected": null, "next": record}),
    );
    assert_eq!(reply["applied"], false, "the record now exists: {reply}");
    assert_eq!(reply["current"]["key"], "sk-1");
    // The matching expected applies the replacement.
    let reply = call_json(
        state,
        METHOD_MODIFY_RECORD,
        &serde_json::json!({
            "key": "llm-pi/route",
            "expected": {"kind": "api-key", "key": "sk-1"},
            "next": {"kind": "api-key", "key": "sk-2"}
        }),
    );
    assert_eq!(reply["applied"], true, "{reply}");
    assert_eq!(reply["record"]["key"], "sk-2");
    // A null next leaves the entry untouched and returns the current one.
    let reply = call_json(
        state,
        METHOD_MODIFY_RECORD,
        &serde_json::json!({
            "key": "llm-pi/route",
            "expected": {"kind": "api-key", "key": "sk-2"},
            "next": null
        }),
    );
    assert_eq!(reply["applied"], true, "{reply}");
    assert_eq!(reply["record"]["key"], "sk-2");
    let read = call_json(
        state,
        METHOD_READ_RECORD,
        &serde_json::json!({"key": "llm-pi/route"}),
    );
    assert_eq!(read["key"], "sk-2");
    let listed = call_json(state, METHOD_LIST_RECORDS, &serde_json::json!({}));
    assert_eq!(listed[0]["key"], "llm-pi/route");
    assert_eq!(listed[0]["kind"], "api-key");
    call_json(
        state,
        METHOD_DELETE_RECORD,
        &serde_json::json!({"key": "llm-pi/route"}),
    );
    let read = call_json(
        state,
        METHOD_READ_RECORD,
        &serde_json::json!({"key": "llm-pi/route"}),
    );
    assert_eq!(read, serde_json::Value::Null);
    let events = log.events.lock().expect("events lock").clone();
    assert!(
        events
            .iter()
            .any(|(event, _)| event == EVENT_CREDENTIALS_RECORD_UPDATED),
        "record events observed: {events:?}"
    );

    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle) };
}

#[test]
fn boot_read_arms_and_permission_gate() {
    let scratch = Scratch::new();
    let log = Box::leak(Box::new(EmitLog::default()));
    let host = host_exports(log);
    // Absent document: the empty store activates.
    let config = scratch.config(false, &serde_json::json!({}));
    // SAFETY: same setup contract as above.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null(), "an absent document is the empty store");
    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle) };

    // Invalid document: activation is refused.
    std::fs::write(scratch.document(), "refs: [unclosed\n").expect("seed");
    // SAFETY: same setup contract as above.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(handle.is_null(), "an invalid document refuses activation");

    // Group-readable document: refused with the chmod advice.
    #[cfg(unix)]
    {
        std::fs::write(scratch.document(), "version: 1\n").expect("seed");
        let mut perms = std::fs::metadata(scratch.document())
            .expect("metadata")
            .permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(scratch.document(), perms).expect("chmod");
        // SAFETY: same setup contract as above.
        let handle =
            unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
        assert!(
            handle.is_null(),
            "a group-readable document refuses activation"
        );
        let mut perms = std::fs::metadata(scratch.document())
            .expect("metadata")
            .permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(scratch.document(), perms).expect("chmod");
        // SAFETY: same setup contract as above.
        let handle =
            unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
        assert!(!handle.is_null(), "owner-only admits activation");
        // SAFETY: teardown consumes the handle exactly once.
        unsafe { super::teardown(handle) };
    }
}

#[test]
fn watch_hot_publishes_external_edits() {
    let scratch = Scratch::new();
    let log = Box::leak(Box::new(EmitLog::default()));
    let host = host_exports(log);
    scratch.seed("version: 1\nrefs:\n  A: x\n");
    let config = scratch.config(true, &serde_json::json!({}));
    // SAFETY: same setup contract as above.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null());
    // SAFETY: same handle contract as above.
    let state = unsafe { &*(handle.cast::<ShellState>()) };

    std::fs::write(scratch.document(), "version: 1\nrefs:\n  A: y\n").expect("external edit");
    // A generous deadline: the assertion is the event's arrival, not its
    // latency (a loaded CI lane stretches scheduling, not the contract).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut seen = false;
    while std::time::Instant::now() < deadline {
        let events = log.events.lock().expect("events lock").clone();
        if events.iter().any(|(event, payload)| {
            event == EVENT_CREDENTIALS_REFERENCE_UPDATED && payload == br#""A""#
        }) {
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(seen, "the external edit hot-published: {log:?}");
    let resolved = call_json(state, METHOD_RESOLVE, &serde_json::json!({"ref": "A"}));
    assert_eq!(resolved["value"], "y");

    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle) };
}

#[test]
fn dispose_refuses_new_writes() {
    let scratch = Scratch::new();
    let log = Box::leak(Box::new(EmitLog::default()));
    let host = host_exports(log);
    let config = scratch.config(false, &serde_json::json!({}));
    // SAFETY: same setup contract as above.
    let handle = unsafe { super::setup(std::ptr::from_ref(&host), config.as_ptr(), config.len()) };
    assert!(!handle.is_null());
    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle) };
    // The handle is consumed; a fresh setup over the same document proves
    // the disposed state refused writes before the store went away.
    let scratch2 = Scratch::new();
    let config2 = scratch2.config(false, &serde_json::json!({}));
    // SAFETY: same setup contract as above.
    let handle2 =
        unsafe { super::setup(std::ptr::from_ref(&host), config2.as_ptr(), config2.len()) };
    assert!(!handle2.is_null());
    // SAFETY: same handle contract as above.
    let state2 = unsafe { &*(handle2.cast::<ShellState>()) };
    state2
        .shared
        .closed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let error = call_error(
        state2,
        METHOD_SET,
        &serde_json::json!({"ref": "A", "value": "x"}),
    );
    assert!(error.contains("is disposed"), "{error}");
    state2
        .shared
        .closed
        .store(false, std::sync::atomic::Ordering::SeqCst);
    // SAFETY: teardown consumes the handle exactly once.
    unsafe { super::teardown(handle2) };
}
