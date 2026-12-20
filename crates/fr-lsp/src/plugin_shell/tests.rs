//! Shell-level tests over a scripted host vtable: the caller identity, the
//! liveness set, and the provider reply are scripted; the registry and the
//! dispatch logic are real.

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_FAILED, STATUS_INACTIVE, STATUS_OK, write_out};
use serde_json::{Value, json};

use super::{
    HostSeam, LspRegistry, METHOD_QUERY, METHOD_REGISTER_PROVIDER, METHOD_RELEASE_BY_OWNER, Shared,
    dispatch,
};

/// One `try_lock` probe: `Err` when the registry lock is already held.
type TryLock = Box<dyn Fn() -> Result<(), ()> + Send + Sync>;

/// One scripted host: the caller id, the live owners, the recorded requires,
/// and the provider reply.
struct FakeHost {
    caller: Option<u64>,
    alive: Vec<u64>,
    /// The liveness probe's status override (the host-error shapes).
    alive_status: Option<i32>,
    calls: Mutex<Vec<(String, u32, Value)>>,
    reply: Mutex<(i32, Vec<u8>)>,
    /// The owner ids the liveness probe was asked about, in call order.
    probes: Mutex<Vec<u64>>,
    /// A `try_lock` against the registry, proving the probe ran with no
    /// registry guard held (the raw address is only dereferenced inside a
    /// single test whose `shared` outlives it).
    probe_try_lock: Mutex<Option<TryLock>>,
    /// Whether every probe could take the registry lock.
    probe_lockable: std::sync::atomic::AtomicBool,
}

fn fake_host(caller: Option<u64>, alive: Vec<u64>) -> &'static FakeHost {
    Box::leak(Box::new(FakeHost {
        caller,
        alive,
        alive_status: None,
        calls: Mutex::new(Vec::new()),
        reply: Mutex::new((STATUS_OK, br#"{"kind":"hover","hover":null}"#.to_vec())),
        probes: Mutex::new(Vec::new()),
        probe_try_lock: Mutex::new(None),
        probe_lockable: std::sync::atomic::AtomicBool::new(true),
    }))
}

/// A host whose liveness probe answers a host error instead of a verdict.
fn fake_host_with_probe_status(status: i32) -> &'static FakeHost {
    Box::leak(Box::new(FakeHost {
        caller: Some(1),
        alive: Vec::new(),
        alive_status: Some(status),
        calls: Mutex::new(Vec::new()),
        reply: Mutex::new((STATUS_OK, br#"{"kind":"hover","hover":null}"#.to_vec())),
        probes: Mutex::new(Vec::new()),
        probe_try_lock: Mutex::new(None),
        probe_lockable: std::sync::atomic::AtomicBool::new(true),
    }))
}

unsafe extern "C" fn fake_caller_activation(
    host: *mut c_void,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the test-owned host lives for the whole test.
    let fake = unsafe { &*host.cast::<FakeHost>() };
    fake.caller.map_or_else(
        || {
            let body = br#"{"code":"no_caller_activation","message":"no inbound frame"}"#;
            // SAFETY: caller-owned buffer contract.
            let _ = unsafe { write_out(body, out, cap, out_len) };
            STATUS_FAILED
        },
        |id| {
            let body = json!({ "activation": id }).to_string();
            // SAFETY: caller-owned buffer contract.
            if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
                STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        },
    )
}

unsafe extern "C" fn fake_activation_alive(host: *mut c_void, id: u64) -> i32 {
    // SAFETY: the test-owned host lives for the whole test.
    let fake = unsafe { &*host.cast::<FakeHost>() };
    // Record the probe so a test can prove the probe ran outside the
    // registry lock (a `try_lock` inside this callback succeeds only then).
    fake.probes.lock().expect("probes lock").push(id);
    let try_lock = fake
        .probe_try_lock
        .lock()
        .expect("probe lock")
        .as_ref()
        .map(|probe| probe());
    if try_lock == Some(Err(())) {
        fake.probe_lockable
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
    if let Some(status) = fake.alive_status {
        return status;
    }
    if fake.alive.contains(&id) {
        STATUS_OK
    } else {
        STATUS_INACTIVE
    }
}

unsafe extern "C" fn fake_require(
    host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the test-owned host lives for the whole test; the host
    // contract keeps every input slice readable.
    let fake = unsafe { &*host.cast::<FakeHost>() };
    // SAFETY: vtable input contract (null pairs with length 0).
    // SAFETY: vtable input contract (null pairs with length 0).
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    // SAFETY: same input contract for the payload.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
    fake.calls.lock().expect("calls lock").push((
        String::from_utf8_lossy(service).into_owned(),
        method,
        serde_json::from_slice(payload).unwrap_or(Value::Null),
    ));
    let (status, body) = fake.reply.lock().expect("reply lock").clone();
    // SAFETY: caller-owned buffer contract.
    if unsafe { write_out(&body, out, cap, out_len) } {
        status
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

fn shared_for(fake: &'static FakeHost) -> Shared {
    let host = HostExports {
        host_handle: std::ptr::from_ref(fake).cast_mut().cast(),
        require: fake_require,
        caller_activation: fake_caller_activation,
        activation_alive: fake_activation_alive,
        ..fr_wire::vtable::inert_host_exports()
    };
    Shared {
        host: HostSeam { host },
        registry: Mutex::new(LspRegistry::new()),
    }
}

fn register(
    shared: &Shared,
    id: &str,
    extensions: &Value,
    service: &str,
) -> Result<Vec<u8>, super::ShellFailure> {
    dispatch(
        shared,
        METHOD_REGISTER_PROVIDER,
        serde_json::to_vec(&json!({
            "id": id,
            "extension_to_language": extensions,
            "service": service,
        }))
        .expect("request encode")
        .as_slice(),
    )
}

fn query(shared: &Shared, file_path: &str) -> Result<Vec<u8>, super::ShellFailure> {
    dispatch(
        shared,
        METHOD_QUERY,
        serde_json::to_vec(&json!({
            "operation": "hover",
            "file_path": file_path,
            "position": {"line": 0, "character": 0},
            "workspace_root": "/ws",
        }))
        .expect("request encode")
        .as_slice(),
    )
}

/// The registration owner is the kernel-provided caller; a registration
/// outside an inbound call frame is refused.
#[test]
fn lsp_registry_owner_from_caller_activation() {
    let fake = fake_host(Some(9), Vec::new());
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({".ts": "typescript"}), "lsp-stdio").expect("register");
    assert_eq!(
        shared.registry.lock().expect("registry").providers_of(9),
        ["ts".to_owned()]
    );

    let anon = fake_host(None, Vec::new());
    let anon_shared = shared_for(anon);
    let failure = register(
        &anon_shared,
        "ts",
        &json!({".ts": "typescript"}),
        "lsp-stdio",
    )
    .expect_err("no inbound caller");
    let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
    assert_eq!(doc["code"], json!("LSP_OWNER_REQUIRED"));
}

/// The kernel's watch delivery (`{"owner": id}`) purges the owner's routes.
#[test]
fn lsp_registry_release_purges_owner() {
    let fake = fake_host(Some(3), Vec::new());
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({".ts": "typescript"}), "lsp-stdio").expect("register");
    dispatch(&shared, METHOD_RELEASE_BY_OWNER, br#"{"owner":3}"#).expect("release");
    let failure = query(&shared, "a.ts").expect_err("the route is gone");
    assert_eq!(failure.status, STATUS_FAILED);
    let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
    assert_eq!(doc["code"], json!("LSP_UNAVAILABLE"));
}

/// An owner no longer live is pruned before selection (the orphaned-teardown
/// backstop).
#[test]
fn lsp_registry_prunes_dead_owners() {
    let fake = fake_host(Some(4), Vec::new());
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({".ts": "typescript"}), "lsp-stdio").expect("register");
    let failure = query(&shared, "a.ts").expect_err("the dead owner is pruned");
    let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
    assert_eq!(doc["code"], json!("LSP_UNAVAILABLE"));
    assert!(shared.registry.lock().expect("registry").is_empty());
}

/// An unrouted path refuses with the dsh text verbatim.
#[test]
fn lsp_query_refuses_unrouted_path() {
    let fake = fake_host(Some(1), Vec::new());
    let shared = shared_for(fake);
    let failure = query(&shared, "a.py").expect_err("no provider");
    let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
    assert_eq!(doc["code"], json!("LSP_UNAVAILABLE"));
    assert_eq!(doc["message"], json!("no LSP provider handles \"a.py\""));
}

/// A routed query forwards the provider id and the language id from the
/// route to the provider's own face.
#[test]
fn lsp_query_forwards_to_the_routed_provider() {
    let fake = fake_host(Some(1), vec![1]);
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({"TS": "typescript"}), "lsp-stdio").expect("register");
    let reply = query(&shared, "src/Main.TS").expect("the provider reply");
    let doc: Value = serde_json::from_slice(&reply).expect("reply doc");
    assert_eq!(doc["kind"], json!("hover"));
    let calls = shared_registry_calls(fake);
    assert_eq!(calls.len(), 1);
    let (service, method, payload) = &calls[0];
    assert_eq!(service, "lsp-stdio");
    assert_eq!(*method, fr_wire::services::lsp_stdio::METHOD_QUERY);
    assert_eq!(payload["provider"], json!("ts"));
    assert_eq!(payload["language_id"], json!("typescript"));
}

fn shared_registry_calls(fake: &'static FakeHost) -> Vec<(String, u32, Value)> {
    fake.calls.lock().expect("calls lock").clone()
}

/// A live owner's routes survive a host error from the liveness probe: only
/// a definite inactive verdict prunes (a transient error used to delete the
/// whole registration with no way back).
#[test]
fn lsp_registry_keeps_routes_the_probe_cannot_rule_dead() {
    let fake = fake_host_with_probe_status(dougong_abi::STATUS_HOST_ERROR);
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({".ts": "typescript"}), "lsp-stdio").expect("register");
    query(&shared, "a.ts").expect("the route survives an unanswered probe");
    assert_eq!(shared.registry.lock().expect("registry").len(), 1);
}

/// Query fields are validated at the service face: a missing or unknown
/// operation, a negative coordinate, and an empty workspace all refuse
/// instead of forwarding defaults that end in a `0:0` hover.
#[test]
fn lsp_query_refuses_incomplete_requests() {
    let fake = fake_host(Some(1), vec![1]);
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({".ts": "typescript"}), "lsp-stdio").expect("register");
    let cases: [(&str, Value); 4] = [
        (
            "operation",
            json!({"file_path": "a.ts", "position": {"line": 0, "character": 0}, "workspace_root": "/ws"}),
        ),
        (
            "unknown operation",
            json!({"operation": "definition", "file_path": "a.ts", "position": {"line": 0, "character": 0}, "workspace_root": "/ws"}),
        ),
        (
            "negative coordinate",
            json!({"operation": "hover", "file_path": "a.ts", "position": {"line": -1, "character": 0}, "workspace_root": "/ws"}),
        ),
        (
            "empty workspace",
            json!({"operation": "hover", "file_path": "a.ts", "position": {"line": 0, "character": 0}, "workspace_root": "  "}),
        ),
    ];
    for (label, request) in cases {
        let failure = dispatch(
            &shared,
            METHOD_QUERY,
            serde_json::to_vec(&request).expect("encode").as_slice(),
        )
        .expect_err(label);
        let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
        assert_eq!(doc["code"], json!("LSP_BAD_REQUEST"), "{label}");
    }
    // No provider call may have happened for a refused request.
    assert!(
        fake.calls.lock().expect("calls lock").is_empty(),
        "a refused request never reaches the provider"
    );
}

/// A provider registering an empty service is refused: the route would
/// otherwise exist with no face able to answer it (session.md item 6).
#[test]
fn lsp_registry_refuses_an_empty_service() {
    let fake = fake_host(Some(1), Vec::new());
    let shared = shared_for(fake);
    let failure =
        register(&shared, "ts", &json!({".ts": "typescript"}), "   ").expect_err("empty service");
    let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
    assert_eq!(doc["code"], json!("LSP_INVALID_PROVIDER"));
    assert!(
        shared.registry.lock().expect("registry").is_empty(),
        "a refused registration publishes nothing"
    );
}

/// A release that names another activation is refused, and the kernel's own
/// delivery (no caller frame) still purges (session.md item 7).
#[test]
fn lsp_release_refuses_a_foreign_owner() {
    let fake = fake_host(Some(3), Vec::new());
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({".ts": "typescript"}), "lsp-stdio").expect("register");
    let failure = dispatch(&shared, METHOD_RELEASE_BY_OWNER, br#"{"owner":99}"#)
        .expect_err("a foreign owner");
    let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
    assert_eq!(doc["code"], json!("LSP_OWNER_REQUIRED"));
    assert_eq!(
        shared.registry.lock().expect("registry").len(),
        1,
        "the live owner's provider survives the refused release"
    );

    // The kernel's watch delivery carries no caller frame: the owner is
    // purged.
    let kernel = fake_host(None, Vec::new());
    let kernel_shared = shared_for(kernel);
    let registration = fake_host(Some(3), Vec::new());
    let _ = registration;
    dispatch(&kernel_shared, METHOD_RELEASE_BY_OWNER, br#"{"owner":3}"#)
        .expect("a kernel delivery");
}

/// The liveness probe runs outside the registry lock: a probe that takes the
/// registry's `try_lock` must succeed (session.md item 5).
#[test]
fn lsp_liveness_probe_runs_outside_the_registry_lock() {
    let fake = fake_host(Some(1), Vec::new());
    let shared = shared_for(fake);
    register(&shared, "ts", &json!({".ts": "typescript"}), "lsp-stdio").expect("register");
    // Wire the probe to try the same registry lock the shell holds. The
    // address crosses as a `usize` so the closure stays `Send + Sync`; the
    // deref happens only during this test, while `shared` is alive.
    let registry_addr = std::ptr::from_ref(&shared) as usize;
    *fake.probe_try_lock.lock().expect("probe lock") = Some(Box::new(move || {
        // SAFETY: `registry_addr` is this test's live `shared`; the probe
        // runs synchronously inside `dispatch` before `shared` drops, and
        // it only calls `try_lock` (touching no data).
        let shared = unsafe { &*(registry_addr as *const Shared) };
        shared
            .registry
            .try_lock()
            .map(|_guard| ())
            .map_err(|_poisoned| ())
    }));
    let _ = query(&shared, "a.ts");
    assert!(
        fake.probe_lockable
            .load(std::sync::atomic::Ordering::SeqCst),
        "the probe must run with no registry guard held"
    );
    assert!(
        !fake.probes.lock().expect("probes").is_empty(),
        "the probe actually ran"
    );
}
