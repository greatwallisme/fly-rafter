//! Shell-level tests over a scripted host vtable: the `lsp` registration
//! sequence, its rollback, the query field validation, and the setup
//! refusal diagnostics.
//!
//! The provider core owns the behavioral matrix (its tests drive real trait
//! fakes); these pin the assembly layer the review found untested — the
//! register/grant/watch sequence, its failure rollback, and the refusals that
//! name their reason on the diagnostic sink.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::lsp::{METHOD_REGISTER_PROVIDER, METHOD_RELEASE_BY_OWNER};
use fr_wire::services::subprocess::METHOD_RESOLVE_EXECUTABLE;
use serde_json::{Value, json};

use super::{METHOD_QUERY, Shared, activate, dispatch, setup, teardown};

/// One outbound call the fake host saw.
#[derive(Debug, Clone, PartialEq)]
enum Call {
    Require {
        service: String,
        method: u32,
        payload: Value,
    },
    Grant {
        target: String,
        granted: String,
    },
    Watch {
        service: String,
        method: u32,
    },
}

impl Call {
    fn is_require(&self, wanted: u32) -> bool {
        matches!(self, Self::Require { method, .. } if *method == wanted)
    }
}

/// One scripted host: the recorded outbound calls and the registration
/// refusal arm (refuse the Nth registration, 1-based).
struct FakeHost {
    calls: Mutex<Vec<Call>>,
    refuse_registration: Option<usize>,
}

impl FakeHost {
    fn calls(&self) -> Vec<Call> {
        self.calls.lock().expect("calls lock").clone()
    }
}

unsafe fn host_of(host: *mut c_void) -> &'static FakeHost {
    // SAFETY: the test-owned host lives for the whole test.
    unsafe { &*host.cast::<FakeHost>() }
}

unsafe extern "C" fn fake_self_activation(
    _host: *mut c_void,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: caller-owned buffer contract.
    if unsafe { write_out(br#"{"activation":41}"#, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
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
    let fake = unsafe { host_of(host) };
    // SAFETY: vtable input contract (null pairs with length 0).
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    // SAFETY: same input contract for the payload.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
    let payload: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
    let service = String::from_utf8_lossy(service).into_owned();
    let prior_registrations = {
        let calls = fake.calls.lock().expect("calls lock");
        calls
            .iter()
            .filter(|call| call.is_require(METHOD_REGISTER_PROVIDER))
            .count()
    };
    // Executable resolution runs through the same `subprocess` face; the
    // assembly must see a resolved path for every configured server.
    if method == METHOD_RESOLVE_EXECUTABLE {
        let command = payload
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("/bin/true");
        let reply = json!({ "path": command }).to_string();
        fake.calls.lock().expect("calls lock").push(Call::Require {
            service,
            method,
            payload,
        });
        // SAFETY: caller-owned buffer contract.
        return if unsafe { write_out(reply.as_bytes(), out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    }
    fake.calls.lock().expect("calls lock").push(Call::Require {
        service,
        method,
        payload,
    });
    if method == METHOD_REGISTER_PROVIDER
        && fake.refuse_registration == Some(prior_registrations + 1)
    {
        // SAFETY: caller-owned buffer contract.
        let _ = unsafe {
            write_out(
                br#"{"code":"LSP_CONFLICT","message":"scripted refusal"}"#,
                out,
                cap,
                out_len,
            )
        };
        return STATUS_FAILED;
    }
    // The output-read face answers a deliberately incomplete reply: the
    // seam must refuse it rather than default the missing fields (a default
    // sends the reader into a 10 Hz spin against a stream that never
    // advances).
    if method == fr_wire::services::subprocess::METHOD_WAIT_OUTPUT {
        let reply = br#"{"read":{"text":""}}"#;
        // SAFETY: caller-owned buffer contract.
        return if unsafe { write_out(reply, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        };
    }
    // SAFETY: caller-owned buffer contract.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn fake_grant(
    host: *mut c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: the test-owned host lives for the whole test.
    let fake = unsafe { host_of(host) };
    // SAFETY: vtable input contract (null pairs with length 0).
    let target = unsafe { fr_host_link::read_host_slice(target, target_len) };
    // SAFETY: same input contract.
    let granted = unsafe { fr_host_link::read_host_slice(granted, granted_len) };
    fake.calls.lock().expect("calls lock").push(Call::Grant {
        target: String::from_utf8_lossy(target).into_owned(),
        granted: String::from_utf8_lossy(granted).into_owned(),
    });
    STATUS_OK
}

unsafe extern "C" fn fake_watch(
    host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
) -> i32 {
    // SAFETY: the test-owned host lives for the whole test.
    let fake = unsafe { host_of(host) };
    // SAFETY: vtable input contract (null pairs with length 0).
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    fake.calls.lock().expect("calls lock").push(Call::Watch {
        service: String::from_utf8_lossy(service).into_owned(),
        method,
    });
    STATUS_OK
}

fn vtable_for(fake: &'static FakeHost) -> HostExports {
    HostExports {
        host_handle: std::ptr::from_ref(fake).cast_mut().cast(),
        require: fake_require,
        self_activation: fake_self_activation,
        grant: fake_grant,
        watch: fake_watch,
        ..fr_wire::vtable::inert_host_exports()
    }
}

fn fake_host(refuse_registration: Option<usize>) -> &'static FakeHost {
    Box::leak(Box::new(FakeHost {
        calls: Mutex::new(Vec::new()),
        refuse_registration,
    }))
}

/// Two configured servers (the assembly must handle more than one).
fn row_config() -> Vec<u8> {
    json!({
        "servers": {
            "rust": {
                "command": "/usr/bin/rust-analyzer",
                "extension-to-language": {".rs": "rust"},
            },
            "ts": {
                "command": "/usr/bin/ts-ls",
                "extension-to-language": {".ts": "typescript"},
            },
        },
    })
    .to_string()
    .into_bytes()
}

fn run_setup(fake: &'static FakeHost, config: &[u8]) -> *mut c_void {
    let vtable = vtable_for(fake);
    // SAFETY: the vtable lives for the call and the bytes are readable for
    // their stated length.
    unsafe { setup(std::ptr::from_ref(&vtable), config.as_ptr(), config.len()) }
}

fn shared_for(fake: &'static FakeHost) -> Shared {
    Shared {
        entries: Mutex::new(BTreeMap::new()),
        probe: super::ToolsProbe {
            host: super::HostSeam {
                host: vtable_for(fake),
            },
        },
    }
}

/// The assembly sequence: every provider registers, then the grant, then the
/// kernel teardown watch (`lsp` release-by-owner).
#[test]
fn lsp_stdio_setup_registers_grants_and_watches() {
    let fake = fake_host(None);
    let handle = run_setup(fake, &row_config());
    assert!(!handle.is_null(), "setup succeeds over a scripted host");
    let calls = fake.calls();
    let registered = calls
        .iter()
        .filter(|call| call.is_require(METHOD_REGISTER_PROVIDER))
        .count();
    assert_eq!(registered, 2, "one registration per configured server");
    assert!(
        matches!(
            &calls[calls.len() - 2],
            Call::Grant { target, granted } if target == "lsp" && granted == "lsp-stdio"
        ),
        "the grant follows the registrations: {calls:?}"
    );
    assert!(
        matches!(
            &calls[calls.len() - 1],
            Call::Watch { service, method } if service == "lsp" && *method == METHOD_RELEASE_BY_OWNER
        ),
        "the teardown watch is last: {calls:?}"
    );
    // SAFETY: the handle came from `setup` and is torn down exactly here.
    unsafe { teardown(handle) };
}

/// A registration failure releases the owner: the routes the registry
/// already holds must not survive into a face that will never tear down.
#[test]
fn lsp_stdio_setup_rolls_back_partial_registration() {
    let fake = fake_host(Some(2));
    let handle = run_setup(fake, &row_config());
    assert!(
        handle.is_null(),
        "the second registration refuses the setup"
    );
    let releases: Vec<Call> = fake
        .calls()
        .into_iter()
        .filter(|call| call.is_require(METHOD_RELEASE_BY_OWNER))
        .collect();
    assert_eq!(
        releases.len(),
        1,
        "the failure arm releases the owner exactly once"
    );
    assert!(matches!(
        &releases[0],
        Call::Require { service, payload, .. }
            if service == "lsp" && payload["owner"] == json!(41)
    ));
}

/// Query fields are validated at the provider face: a missing operation
/// refuses instead of defaulting to `0:0` hover, and a negative coordinate or
/// an empty language id refuses too.
#[test]
fn lsp_stdio_query_refuses_incomplete_requests() {
    let fake = fake_host(None);
    let shared = shared_for(fake);
    let cases: [(&str, Value); 4] = [
        (
            "missing operation",
            json!({"provider": "rust", "file_path": "a.rs", "position": {"line": 0, "character": 0}, "workspace_root": "/ws", "language_id": "rust"}),
        ),
        (
            "unknown operation",
            json!({"provider": "rust", "operation": "definition", "file_path": "a.rs", "position": {"line": 0, "character": 0}, "workspace_root": "/ws", "language_id": "rust"}),
        ),
        (
            "negative coordinate",
            json!({"provider": "rust", "operation": "hover", "file_path": "a.rs", "position": {"line": -1, "character": 0}, "workspace_root": "/ws", "language_id": "rust"}),
        ),
        (
            "empty language id",
            json!({"provider": "rust", "operation": "hover", "file_path": "a.rs", "position": {"line": 0, "character": 0}, "workspace_root": "/ws", "language_id": "  "}),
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
    assert!(
        fake.calls().is_empty(),
        "a refused query never reaches the fs or subprocess faces"
    );
}

/// A refused activation carries its reason: the loader can only report
/// "setup returned null", so the reason must exist somewhere the operator
/// (and a test) can read it. `activate` returns it, and `setup` writes it.
#[test]
fn lsp_stdio_setup_refusals_reach_the_operator() {
    let fake = fake_host(None);
    let host = super::HostSeam {
        host: vtable_for(fake),
    };
    let cases: [(&str, &[u8], &str); 4] = [
        (
            "malformed JSON",
            b"{not json",
            "config decode failed",
        ),
        (
            "schema refusal",
            br#"{"servers":{}}"#,
            "servers must contain at least one server",
        ),
        (
            "schema bound",
            br#"{"servers":{"rust":{"command":"/bin/ls","extension-to-language":{".rs":"rust"},"max-message-bytes":0}}}"#,
            "fr-lsp-stdio config:",
        ),
        (
            "domain refusal",
            br#"{"servers":{"rust":{"command":"","extension-to-language":{".rs":"rust"}}}}"#,
            "servers.rust.command is required",
        ),
    ];
    for (label, config, expected) in cases {
        let Err(failure) = activate(&host, config) else {
            panic!("{label}: the activation must refuse");
        };
        assert!(
            failure.to_string().contains(expected),
            "{label}: the refusal must carry {expected:?}, got {:?}",
            failure.to_string()
        );
    }
    // The refusal also reaches stderr through `setup` (the loader's only
    // channel): a null handle plus a written line.
    let handle = run_setup(fake, br#"{"servers":{}}"#);
    assert!(handle.is_null());
}

/// The subprocess seam refuses an output reply that omits `next_offset` or
/// `sealed`: defaulting them would make the reader poll a stream that never
/// advances (session.md item 26).
#[test]
fn lsp_stdio_output_read_requires_every_field() {
    let fake = fake_host(None);
    let seam = super::SubprocessSeam {
        host: super::HostSeam {
            host: vtable_for(fake),
        },
    };
    let error = super::SubprocessFace::read_output(&seam, "h", 0, 10)
        .expect_err("an incomplete reply refuses");
    assert!(
        error.contains("next_offset") || error.contains("sealed"),
        "names the missing field: {error}"
    );
}
