// Rust guideline compliant 2026-12-29
//! The `fr-tool-worktree` plugin shell tests.

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use super::{
    HostSeam, METHOD_EXECUTE, METHOD_EXIT_EXECUTE, METHOD_EXIT_PRESENT_CALL, METHOD_PRESENT_CALL,
    METHOD_RENDER, Shared, dispatch, tool_registrations,
};

/// One scripted host: records requires and answers per service.
struct FakeHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    /// Queued worktrees replies; the last one repeats.
    worktree_replies: Mutex<std::collections::VecDeque<(i32, Vec<u8>)>>,
}

fn fake_host() -> &'static FakeHost {
    Box::leak(Box::new(FakeHost {
            calls: Mutex::new(Vec::new()),
            worktree_replies: Mutex::new(std::collections::VecDeque::from([(
                STATUS_OK,
                br#"{"path":"/repo/.agents/worktrees/topic","branch":"topic","baseCommit":"abc","repositoryRoot":"/repo"}"#.to_vec(),
            )])),
        }))
}

impl FakeHost {
    fn next_reply(&self) -> (i32, Vec<u8>) {
        let mut replies = self
            .worktree_replies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if replies.len() > 1 {
            replies.pop_front().expect("queued reply")
        } else {
            replies.front().cloned().expect("a default reply")
        }
    }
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
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    // SAFETY: same input contract for the payload.
    let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
    let service = String::from_utf8_lossy(service).into_owned();
    fake.calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((
            service.clone(),
            method,
            serde_json::from_slice(payload).unwrap_or(Value::Null),
        ));
    let (status, body) = match service.as_str() {
        "worktrees" => fake.next_reply(),
        "tools" if method == fr_wire::services::tools::METHOD_REGISTER => {
            let name = serde_json::from_slice::<Value>(payload)
                .ok()
                .and_then(|value| value["name"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "tool".to_owned());
            (STATUS_OK, json!({ "id": name }).to_string().into_bytes())
        }
        "tools" => (STATUS_OK, b"{}".to_vec()),
        _ => (STATUS_FAILED, b"{}".to_vec()),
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
        tool_ids: Mutex::new(Vec::new()),
        closed: std::sync::atomic::AtomicBool::new(false),
    }
}

fn execute_frame(tool: &str, arguments: &Value, agent: Option<&str>) -> Vec<u8> {
    let mut call = json!({
        "token": 7,
        "call_id": "call-1",
        "root_call_id": "call-1",
        "name": tool,
        "arguments": arguments,
    });
    if let Some(agent) = agent {
        call["agent"] = json!(agent);
    }
    json!({ "call": call }).to_string().into_bytes()
}

#[test]
fn service_failure_parser_peels_host_wrapping() {
    let inner = "{\"error\":\"WORKTREE_NOT_FOUND: cannot enter worktree \\\"topic\\\": /pool holds no registered worktree of that name\"}";
    let plain = format!("dylib call(method=2) failed: {inner}");
    let wrapped = json!({ "error": plain }).to_string();
    let host = json!({
        "code": "service_error",
        "class": "logic",
        "message": plain,
    })
    .to_string();
    for body in [inner.to_owned(), plain, wrapped, host] {
        let (code, message) = super::parse_service_failure(body.as_bytes());
        assert_eq!(code.as_deref(), Some("WORKTREE_NOT_FOUND"), "body: {body}");
        assert!(message.starts_with("cannot enter worktree"), "{message}");
    }
    let object = br#"{"error":{"message":"worktree name must be a relative path inside the worktree pool","code":"WORKTREE_INVALID_ARGUMENT"}}"#;
    let (code, message) = super::parse_service_failure(object);
    assert_eq!(code.as_deref(), Some("WORKTREE_INVALID_ARGUMENT"));
    assert_eq!(
        message,
        "worktree name must be a relative path inside the worktree pool"
    );
}

/// The two registered rows pin the dsh declarations: descriptions,
/// parameters, output schemas, endpoints, and absent optional fields.
#[test]
fn worktree_registrations_pin_the_rows() {
    let [enter, exit] = tool_registrations();
    assert_eq!(enter["name"], json!("enter_worktree"));
    assert_eq!(
        enter["description"],
        json!(crate::tool_texts_v4::ENTER_WORKTREE_DESCRIPTION)
    );
    assert_eq!(
        enter["parameters"],
        crate::schema::enter_worktree_parameters()
    );
    assert_eq!(
        enter["output"]["schema"],
        crate::schema::enter_worktree_output_schema()
    );
    assert_eq!(enter["execute"]["method"], json!(METHOD_EXECUTE));
    assert_eq!(enter["output"]["render"]["method"], json!(METHOD_RENDER));
    assert_eq!(enter["presentCall"]["method"], json!(METHOD_PRESENT_CALL));
    assert_eq!(exit["name"], json!("exit_worktree"));
    assert_eq!(
        exit["description"],
        json!(crate::tool_texts_v4::EXIT_WORKTREE_DESCRIPTION)
    );
    assert_eq!(
        exit["parameters"],
        crate::schema::exit_worktree_parameters()
    );
    assert_eq!(
        exit["output"]["schema"],
        crate::schema::exit_worktree_output_schema()
    );
    assert_eq!(exit["execute"]["method"], json!(METHOD_EXIT_EXECUTE));
    assert_eq!(
        exit["presentCall"]["method"],
        json!(METHOD_EXIT_PRESENT_CALL)
    );
    for row in [&enter, &exit] {
        for absent in [
            "isConcurrencySafe",
            "presentResult",
            "presentationMeta",
            "timeoutMs",
        ] {
            assert!(row.get(absent).is_none(), "{absent} stays absent");
        }
    }
}

/// A create fall-through forwards the agent, request, token, and
/// tool-call binding and reports `created: true`.
#[test]
fn enter_without_existing_worktree_creates_and_marks_created() {
    let fake = fake_host();
    *fake.worktree_replies.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = std::collections::VecDeque::from([
            (
                STATUS_FAILED,
                br#"{"error":{"message":"cannot enter worktree \"topic\": /repo/.agents/worktrees holds no registered worktree of that name","code":"WORKTREE_NOT_FOUND"}}"#.to_vec(),
            ),
            (
                STATUS_OK,
                br#"{"path":"/repo/.agents/worktrees/topic","branch":"topic","baseCommit":"abc","repositoryRoot":"/repo"}"#.to_vec(),
            ),
        ]);
    let shared = shared_for(fake);
    let payload = execute_frame("enter_worktree", &json!({ "name": "topic" }), Some("s1"));
    let reply = dispatch(&shared, METHOD_EXECUTE, &payload).expect("reply");
    // The first call (enter) fails NOT_FOUND, the fallback create is
    // the second; both forwarded the envelope.
    let calls = fake
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let worktree_calls: Vec<&(String, u32, Value)> = calls
        .iter()
        .filter(|(service, _, _)| service == "worktrees")
        .collect();
    assert_eq!(worktree_calls.len(), 2);
    assert_eq!(
        worktree_calls[0].1,
        fr_wire::services::worktrees::METHOD_ENTER
    );
    assert_eq!(worktree_calls[0].2["request"], json!({ "name": "topic" }));
    assert_eq!(worktree_calls[0].2["agent"], json!("s1"));
    assert_eq!(worktree_calls[0].2["token"], json!(7));
    assert_eq!(
        worktree_calls[0].2["tool_call"],
        json!({ "call_id": "call-1", "root_call_id": "call-1" })
    );
    assert_eq!(
        worktree_calls[1].1,
        fr_wire::services::worktrees::METHOD_CREATE
    );
    drop(calls);
    let body: Value = serde_json::from_slice(&reply).expect("body");
    // The fake create reply carries the created record shape.
    assert_eq!(body["value"]["created"], json!(true));
    assert_eq!(body["value"]["branch"], json!("topic"));
}

/// Entering an existing worktree skips the create call and reports
/// `created: false`.
#[test]
fn enter_with_an_existing_worktree_does_not_create() {
    let fake = fake_host();
    *fake
        .worktree_replies
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = std::collections::VecDeque::from([(
        STATUS_OK,
        br#"{"path":"/repo/.agents/worktrees/topic","branch":"topic","repositoryRoot":"/repo"}"#
            .to_vec(),
    )]);
    let shared = shared_for(fake);
    let payload = execute_frame("enter_worktree", &json!({ "name": "topic" }), Some("s1"));
    let reply = dispatch(&shared, METHOD_EXECUTE, &payload).expect("reply");
    let calls = fake
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let worktree_calls: Vec<&(String, u32, Value)> = calls
        .iter()
        .filter(|(service, _, _)| service == "worktrees")
        .collect();
    assert_eq!(worktree_calls.len(), 1);
    assert_eq!(
        worktree_calls[0].1,
        fr_wire::services::worktrees::METHOD_ENTER
    );
    drop(calls);
    let body: Value = serde_json::from_slice(&reply).expect("body");
    assert_eq!(body["value"]["created"], json!(false));
    assert_eq!(body["value"]["repositoryRoot"], json!("/repo"));
}

/// `from` forces creation without trying the existing-worktree entry.
#[test]
fn enter_with_from_creates_directly() {
    let fake = fake_host();
    let shared = shared_for(fake);
    let payload = execute_frame(
        "enter_worktree",
        &json!({ "name": "topic", "from": "HEAD~1" }),
        Some("s1"),
    );
    let reply = dispatch(&shared, METHOD_EXECUTE, &payload).expect("reply");
    let calls = fake
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let worktree_calls: Vec<&(String, u32, Value)> = calls
        .iter()
        .filter(|(service, _, _)| service == "worktrees")
        .collect();
    assert_eq!(worktree_calls.len(), 1);
    assert_eq!(
        worktree_calls[0].1,
        fr_wire::services::worktrees::METHOD_CREATE
    );
    assert_eq!(
        worktree_calls[0].2["request"],
        json!({ "name": "topic", "from": "HEAD~1" })
    );
    drop(calls);
    let body: Value = serde_json::from_slice(&reply).expect("body");
    assert_eq!(body["value"]["created"], json!(true));
}

/// The exit tool forwards the envelope to `worktrees.exit` and returns
/// the left record.
#[test]
fn exit_forwards_to_the_service() {
    let fake = fake_host();
    let shared = shared_for(fake);
    let payload = execute_frame("exit_worktree", &json!({}), Some("s1"));
    let reply = dispatch(&shared, METHOD_EXIT_EXECUTE, &payload).expect("reply");
    let calls = fake
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let worktree_calls: Vec<&(String, u32, Value)> = calls
        .iter()
        .filter(|(service, _, _)| service == "worktrees")
        .collect();
    assert_eq!(worktree_calls.len(), 1);
    assert_eq!(
        worktree_calls[0].1,
        fr_wire::services::worktrees::METHOD_EXIT
    );
    drop(calls);
    let body: Value = serde_json::from_slice(&reply).expect("body");
    assert_eq!(
        body["value"]["path"],
        json!("/repo/.agents/worktrees/topic")
    );
}

/// A missing calling agent refuses with the dsh text before any
/// service call.
#[test]
fn both_tools_require_a_calling_agent() {
    let fake = fake_host();
    let shared = shared_for(fake);
    let enter = dispatch(
        &shared,
        METHOD_EXECUTE,
        &execute_frame("enter_worktree", &json!({}), None),
    )
    .expect("reply");
    let body: Value = serde_json::from_slice(&enter).expect("body");
    assert_eq!(
        body["error"]["message"],
        json!("enter_worktree requires a calling agent")
    );
    let exit = dispatch(
        &shared,
        METHOD_EXIT_EXECUTE,
        &execute_frame("exit_worktree", &json!({}), None),
    )
    .expect("reply");
    let body: Value = serde_json::from_slice(&exit).expect("body");
    assert_eq!(
        body["error"]["message"],
        json!("exit_worktree requires a calling agent")
    );
    assert!(
        fake.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
}

/// A service failure other than `WORKTREE_NOT_FOUND` does not fall
/// through to creation.
#[test]
fn enter_reports_non_not_found_errors_without_creating() {
    let fake = fake_host();
    *fake.worktree_replies.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = std::collections::VecDeque::from([(
            STATUS_FAILED,
            br#"{"error":{"message":"worktree name must be a relative path inside the worktree pool","code":"WORKTREE_INVALID_ARGUMENT"}}"#.to_vec(),
        )]);
    let shared = shared_for(fake);
    let payload = execute_frame("enter_worktree", &json!({ "name": "../x" }), Some("s1"));
    let reply = dispatch(&shared, METHOD_EXECUTE, &payload).expect("reply");
    let calls = fake
        .calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let worktree_calls = calls
        .iter()
        .filter(|(service, _, _)| service == "worktrees")
        .count();
    assert_eq!(worktree_calls, 1);
    drop(calls);
    let body: Value = serde_json::from_slice(&reply).expect("body");
    assert_eq!(
        body["error"]["message"],
        json!("worktree name must be a relative path inside the worktree pool")
    );
}

/// The render and presentation endpoints pin their shapes.
#[test]
fn render_and_present_calls_pin_the_shapes() {
    let fake = fake_host();
    let shared = shared_for(fake);
    let frame = json!({ "value": { "path": "/a", "created": true } }).to_string();
    let rendered = dispatch(&shared, METHOD_RENDER, frame.as_bytes()).expect("render");
    let blocks: Value = serde_json::from_slice(&rendered).expect("blocks");
    assert_eq!(blocks[0]["type"], json!("text"));
    assert_eq!(
        blocks[0]["text"],
        json!("{\"path\":\"/a\",\"created\":true}")
    );
    let present = json!({ "args": { "name": "topic" } }).to_string();
    let card = dispatch(&shared, METHOD_PRESENT_CALL, present.as_bytes()).expect("card");
    let card: Value = serde_json::from_slice(&card).expect("card json");
    assert_eq!(card["title"], json!("enter_worktree"));
    let exit_card = dispatch(&shared, METHOD_EXIT_PRESENT_CALL, present.as_bytes()).expect("card");
    let exit_card: Value = serde_json::from_slice(&exit_card).expect("card json");
    assert_eq!(exit_card["title"], json!("exit_worktree"));
}
