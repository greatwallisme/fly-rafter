//! Shell-level tests over a scripted host vtable: the tool row, the body
//! reply shaping, and the prompt section are pinned without a kernel.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use super::{
    Config, HostSeam, METHOD_EXECUTE, METHOD_PRESENT_CALL, METHOD_RENDER, PLUGIN_NAME, Shared,
    ShellState, call, dispatch, setup, teardown, tool_registration,
};

/// One scripted host: records requires and answers per service.
struct FakeHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    lsp_reply: Mutex<(i32, Vec<u8>)>,
    cwd_reply: Mutex<(i32, Vec<u8>)>,
}

fn fake_host() -> &'static FakeHost {
    Box::leak(Box::new(FakeHost {
        calls: Mutex::new(Vec::new()),
        lsp_reply: Mutex::new((
            STATUS_OK,
            br#"{"kind":"hover","hover":{"contents":"text here"}}"#.to_vec(),
        )),
        cwd_reply: Mutex::new((STATUS_OK, br#"{"cwd":"/ws"}"#.to_vec())),
    }))
}

extern "C" fn fake_grant(
    _host: *mut c_void,
    _target: *const u8,
    _target_len: usize,
    _granted: *const u8,
    _granted_len: usize,
) -> i32 {
    STATUS_OK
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
    // SAFETY: the test-owned host lives for the whole test; the vtable
    // input contract keeps every slice readable.
    let fake = unsafe { &*host.cast::<FakeHost>() };
    // SAFETY: vtable input contract (null pairs with length 0).
    // SAFETY: vtable input contract (null pairs with length 0).
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    // SAFETY: same input contract for the payload.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
    let service = String::from_utf8_lossy(service).into_owned();
    fake.calls.lock().expect("calls lock").push((
        service.clone(),
        method,
        serde_json::from_slice(payload).unwrap_or(Value::Null),
    ));
    let (status, body) = match service.as_str() {
        "lsp" => fake.lsp_reply.lock().expect("lsp lock").clone(),
        "tools" if method == fr_wire::services::tools::METHOD_REGISTER => {
            (STATUS_OK, br#"{"id":"lsp"}"#.to_vec())
        }
        "tools" | "system-prompt" => (STATUS_OK, b"{}".to_vec()),
        _ => fake.cwd_reply.lock().expect("cwd lock").clone(),
    };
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
        grant: fake_grant,
        ..fr_wire::vtable::inert_host_exports()
    };
    Shared {
        host: HostSeam { host },
        config: Config {
            max_locations: 100,
            max_result_chars: 16_000,
            timeout_ms: 60_000,
        },
        tool_id: Mutex::new(None),
        closed: AtomicBool::new(false),
    }
}

fn execute_frame(arguments: &Value, agent: Option<&str>) -> Vec<u8> {
    let mut call = json!({
        "token": 7,
        "call_id": "call-1",
        "name": "lsp",
        "arguments": arguments,
    });
    if let Some(agent) = agent {
        call["agent"] = json!(agent);
    }
    json!({ "call": call }).to_string().into_bytes()
}

/// The registered row pins the dsh declaration: description, catalog
/// parameters, the two-arm output union, the three endpoints, the timeout
/// budget, and the absent optional fields.
#[test]
fn lsp_registration_pins_the_row() {
    let config = Config {
        max_locations: 100,
        max_result_chars: 16_000,
        timeout_ms: 60_000,
    };
    let row = tool_registration(config);
    assert_eq!(row["name"], json!("lsp"));
    assert_eq!(
        row["description"],
        json!(crate::catalog_gen::LSP_DESCRIPTION)
    );
    assert_eq!(row["parameters"], crate::schema::lsp_parameters());
    assert_eq!(row["output"]["schema"], crate::schema::lsp_output_schema());
    assert_eq!(row["execute"]["service"], json!("lsp-tool"));
    assert_eq!(row["execute"]["method"], json!(METHOD_EXECUTE));
    assert_eq!(row["output"]["render"]["method"], json!(METHOD_RENDER));
    assert_eq!(row["presentCall"]["method"], json!(METHOD_PRESENT_CALL));
    assert_eq!(row["timeoutMs"], json!(60_000));
    for absent in ["isConcurrencySafe", "presentResult", "presentationMeta"] {
        assert!(row.get(absent).is_none(), "{absent} stays absent");
    }
}

/// The section registered at setup is `tool:lsp` at the dsh order with the
/// catalog text.
#[test]
fn lsp_section_registration_pins_the_row() {
    let fake = fake_host();
    let shared = shared_for(fake);
    super::register_face(&shared.host, shared.config, &shared.tool_id).expect("register");
    let calls = fake.calls.lock().expect("calls lock").clone();
    let (service, method, payload) = calls
        .iter()
        .find(|(_, _, payload)| payload.get("order").is_some())
        .expect("the section call");
    assert_eq!(service, "system-prompt");
    assert_eq!(
        *method,
        fr_wire::services::system_prompt::METHOD_REGISTER_SECTION
    );
    assert_eq!(payload["name"], json!("tool:lsp"));
    assert_eq!(payload["order"], json!(2200.0));
    assert_eq!(payload["text"], json!(crate::catalog_gen::LSP_SECTION_TEXT));
    // The tool row and the grant follow the section.
    assert!(calls.iter().any(|(service, method, _)| {
        service == "tools" && *method == fr_wire::services::tools::METHOD_REGISTER
    }));
    assert!(calls.iter().any(|(service, _, _)| service == "tools"));
}

/// A query forwards the one-based cursor converted to zero-based, the
/// workspace root from the working-directory ensure, and the timeout/token.
#[test]
fn lsp_execute_forwards_the_query() {
    let fake = fake_host();
    let shared = shared_for(fake);
    let reply = dispatch(
        &shared,
        METHOD_EXECUTE,
        &execute_frame(
            &json!({"operation": "hover", "file_path": "src/lib.rs", "line": 3, "character": 7}),
            Some("agent-1"),
        ),
    )
    .expect("execute");
    let doc: Value = serde_json::from_slice(&reply).expect("body reply");
    assert_eq!(doc["value"]["kind"], json!("hover"));
    let calls = fake.calls.lock().expect("calls lock").clone();
    let (service, method, payload) = calls
        .iter()
        .find(|(service, _, _)| service == "lsp")
        .expect("the query");
    assert_eq!(service, "lsp");
    assert_eq!(*method, fr_wire::services::lsp::METHOD_QUERY);
    assert_eq!(payload["file_path"], json!("src/lib.rs"));
    assert_eq!(payload["position"], json!({"line": 2, "character": 6}));
    assert_eq!(payload["workspace_root"], json!("/ws"));
    assert_eq!(payload["timeout_ms"], json!(60_000));
    assert_eq!(payload["abort_token"], json!(7));
}

/// A provider failure becomes the coded body error the fabric routes on;
/// a missing workspace answers `LSP_WORKSPACE_REQUIRED`.
#[test]
fn execute_refuses_unavailable_after_the_workspace_leg() {
    let fake = fake_host();
    *fake.lsp_reply.lock().expect("lsp lock") = (
        STATUS_FAILED,
        br#"{"code":"LSP_UNAVAILABLE","message":"no LSP provider handles \"a.py\""}"#.to_vec(),
    );
    let shared = shared_for(fake);
    let reply = dispatch(
        &shared,
        METHOD_EXECUTE,
        &execute_frame(
            &json!({"operation": "hover", "file_path": "a.py", "line": 1, "character": 1}),
            Some("agent-1"),
        ),
    )
    .expect("execute");
    let doc: Value = serde_json::from_slice(&reply).expect("body reply");
    assert_eq!(doc["error"]["code"], json!("LSP_UNAVAILABLE"));
    assert_eq!(doc["error"]["name"], json!("LspError"));
    // The missing-agent arm refuses before any query.
    let fake = fake_host();
    let shared = shared_for(fake);
    let reply = dispatch(
        &shared,
        METHOD_EXECUTE,
        &execute_frame(
            &json!({"operation": "hover", "file_path": "a.rs", "line": 1, "character": 1}),
            None,
        ),
    )
    .expect("execute");
    let doc: Value = serde_json::from_slice(&reply).expect("body reply");
    assert_eq!(doc["error"]["code"], json!("LSP_WORKSPACE_REQUIRED"));
    assert!(fake.calls.lock().expect("calls lock").is_empty());
}

/// The render and presentation endpoints answer the fabric shapes.
#[test]
fn render_and_present_serve_the_fabric_shapes() {
    let fake = fake_host();
    let shared = shared_for(fake);
    let reply = dispatch(
        &shared,
        METHOD_RENDER,
        json!({
            "args": {},
            "value": {"kind": "hover", "hover": {"contents": "text here"}},
        })
        .to_string()
        .as_bytes(),
    )
    .expect("render");
    let blocks: Value = serde_json::from_slice(&reply).expect("render reply");
    assert_eq!(blocks[0]["type"], json!("text"));
    assert_eq!(blocks[0]["text"], json!("text here"));
    let reply = dispatch(
        &shared,
        METHOD_PRESENT_CALL,
        json!({"args": {"operation": "hover", "file_path": "a.rs", "line": 2, "character": 3}})
            .to_string()
            .as_bytes(),
    )
    .expect("present");
    let card: Value = serde_json::from_slice(&reply).expect("card reply");
    assert_eq!(card["title"], json!("LSP hover a.rs:2:3"));
}

/// The render union is closed: a missing or unknown `kind` refuses instead
/// of falling through to the hover arm (session.md item 45).
#[test]
fn render_refuses_an_unknown_kind() {
    let fake = fake_host();
    let shared = shared_for(fake);
    for value in [
        json!({ "hover": {"contents": "x"} }),
        json!({ "kind": "locatons" }),
    ] {
        let failure = dispatch(
            &shared,
            METHOD_RENDER,
            json!({ "value": value }).to_string().as_bytes(),
        )
        .expect_err("a closed union refuses");
        let doc: Value = serde_json::from_slice(&failure.body).expect("error body");
        assert_eq!(doc["code"], json!("LSP_MALFORMED_RESPONSE"));
    }
    // Both real arms still render.
    for value in [
        json!({ "kind": "hover", "hover": {"contents": "text"} }),
        json!({ "kind": "locations", "locations": [], "resolvedWorkspaceUri": "file:///w" }),
    ] {
        let reply = dispatch(
            &shared,
            METHOD_RENDER,
            json!({ "value": value }).to_string().as_bytes(),
        )
        .expect("the real arm renders");
        let blocks: Value = serde_json::from_slice(&reply).expect("reply");
        assert_eq!(blocks[0]["type"], json!("text"));
    }
}

/// A disposed state refuses through the export entry: the `closed` flag is
/// only reachable through `call`, so the assertion runs the real boundary
/// instead of reading back the flag it just wrote.
#[test]
fn disposed_state_refuses() {
    let fake = fake_host();
    let state = ShellState {
        shared: shared_for(fake),
    };
    // SAFETY: the state outlives the call and `call` borrows it read-only.
    let status = unsafe {
        call_out(
            &state,
            METHOD_EXECUTE,
            &execute_frame(&json!({}), Some("a")),
        )
    };
    assert_eq!(status.0, STATUS_OK, "a live shell answers");
    state
        .shared
        .closed
        .store(true, std::sync::atomic::Ordering::Release);
    // SAFETY: as above; the closed flag only short-circuits the dispatch.
    let status = unsafe {
        call_out(
            &state,
            METHOD_EXECUTE,
            &execute_frame(&json!({}), Some("a")),
        )
    };
    assert_eq!(status.0, STATUS_FAILED);
    let body = String::from_utf8_lossy(&status.1);
    assert!(body.contains("LSP_DISPOSED"), "{body}");
}

/// Runs one `call` through the export boundary over a borrowed state.
///
/// # Safety
///
/// `state` must stay alive for the whole call.
unsafe fn call_out(state: &ShellState, method: u32, payload: &[u8]) -> (i32, Vec<u8>) {
    let mut out = vec![0_u8; 64 * 1024];
    let mut len = 0_usize;
    // SAFETY: the caller guarantees the state's lifetime; the buffers are
    // caller-owned.
    let status = unsafe {
        call(
            std::ptr::from_ref(state).cast_mut().cast(),
            method,
            payload.as_ptr(),
            payload.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    out.truncate(len);
    (status, out)
}

/// The setup/teardown sequence over a scripted host: section, tool row, then
/// grant on the way up; tool row, then section on the way down.
#[test]
fn lsp_setup_and_teardown_pin_the_sequence() {
    let fake = fake_host();
    let vtable = HostExports {
        host_handle: std::ptr::from_ref(fake).cast_mut().cast(),
        require: fake_require,
        grant: fake_grant,
        ..fr_wire::vtable::inert_host_exports()
    };
    // SAFETY: the vtable lives for the call and the config bytes are
    // readable for their stated length.
    let handle = unsafe { setup(std::ptr::from_ref(&vtable), std::ptr::null(), 0) };
    assert!(!handle.is_null(), "setup succeeds over a scripted host");
    let registered: Vec<(String, u32)> = fake
        .calls
        .lock()
        .expect("calls lock")
        .iter()
        .filter(|(_, method, _)| {
            *method == fr_wire::services::system_prompt::METHOD_REGISTER_SECTION
                || *method == fr_wire::services::tools::METHOD_REGISTER
        })
        .map(|(service, method, _)| (service.clone(), *method))
        .collect();
    assert_eq!(
        registered,
        [
            (
                "system-prompt".to_owned(),
                fr_wire::services::system_prompt::METHOD_REGISTER_SECTION
            ),
            (
                "tools".to_owned(),
                fr_wire::services::tools::METHOD_REGISTER
            ),
        ],
        "the section is registered before the tool row"
    );
    // SAFETY: the handle came from `setup` and is torn down exactly here.
    unsafe { teardown(handle) };
    let retired: Vec<(String, u32)> = fake
        .calls
        .lock()
        .expect("calls lock")
        .iter()
        .filter(|(_, method, _)| {
            *method == fr_wire::services::tools::METHOD_UNREGISTER
                || *method == fr_wire::services::system_prompt::METHOD_UNREGISTER
        })
        .map(|(service, method, _)| (service.clone(), *method))
        .collect();
    assert_eq!(
        retired,
        [
            (
                "tools".to_owned(),
                fr_wire::services::tools::METHOD_UNREGISTER
            ),
            (
                "system-prompt".to_owned(),
                fr_wire::services::system_prompt::METHOD_UNREGISTER
            ),
        ],
        "teardown retires the tool row before the section"
    );
}

/// A tool-row registration failure rolls the section back and reports the
/// refusal through `register_face`'s error (the loader's only channel is a
/// null handle, so the reason must exist where `setup` can write it).
#[test]
fn lsp_setup_rolls_the_section_back_and_reports_the_reason() {
    let fake = fake_host();
    let vtable = HostExports {
        host_handle: std::ptr::from_ref(fake).cast_mut().cast(),
        require: refuse_tool_require,
        grant: fake_grant,
        ..fr_wire::vtable::inert_host_exports()
    };
    // SAFETY: the vtable lives for the call; the config is absent.
    let handle = unsafe { setup(std::ptr::from_ref(&vtable), std::ptr::null(), 0) };
    assert!(handle.is_null(), "a refused tool row fails the setup");
    let calls = fake.calls.lock().expect("calls lock").clone();
    assert!(
        calls.iter().any(|(service, method, _)| {
            service == "system-prompt"
                && *method == fr_wire::services::system_prompt::METHOD_UNREGISTER
        }),
        "the section is rolled back: {calls:?}"
    );
    let host = super::HostSeam { host: vtable };
    let failure = super::register_face(
        &host,
        Config {
            max_locations: 100,
            max_result_chars: 16_000,
            timeout_ms: 60_000,
        },
        &Mutex::new(None),
    )
    .expect_err("the tool row is refused");
    assert!(
        failure.contains(PLUGIN_NAME) && failure.contains("tool registration failed"),
        "the refusal names the plugin and the step: {failure}"
    );
}

/// The host arm that refuses the tool row (the rollback trigger).
unsafe extern "C" fn refuse_tool_require(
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
    if method == fr_wire::services::tools::METHOD_REGISTER {
        // SAFETY: the test-owned host lives for the whole test.
        let fake = unsafe { &*host.cast::<FakeHost>() };
        // SAFETY: vtable input contract (null pairs with length 0).
        let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
        // SAFETY: same input contract for the payload.
        let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
        fake.calls.lock().expect("calls lock").push((
            String::from_utf8_lossy(service).into_owned(),
            method,
            serde_json::from_slice(payload).unwrap_or(Value::Null),
        ));
        // SAFETY: caller-owned buffer contract.
        let _ = unsafe { write_out(br#"{"error":"scripted refusal"}"#, out, cap, out_len) };
        return STATUS_FAILED;
    }
    // SAFETY: the same scripted host and buffer contracts as `fake_require`.
    unsafe {
        fake_require(
            host,
            service,
            service_len,
            method,
            in_data,
            in_len,
            out,
            cap,
            out_len,
        )
    }
}
