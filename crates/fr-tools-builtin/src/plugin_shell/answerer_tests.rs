use std::collections::VecDeque;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK};
use serde_json::{Value, json};

use super::answer_via_endpoints;
use super::goal_and_plan::ask_caller_seams;
use crate::user_questions::{AnswererEndpoint, Answerers, Question, UserQuestionError};

struct ScriptedHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    replies: Mutex<VecDeque<Result<Value, String>>>,
}

unsafe extern "C" fn scripted_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked ScriptedHost this test owns.
    let host = unsafe { &*host.cast::<ScriptedHost>() };
    // SAFETY: service_len bytes are readable per the host contract.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = std::str::from_utf8(service)
        .expect("service utf8")
        .to_owned();
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: in_len bytes are readable per the host contract.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .expect("payload JSON")
    };
    host.calls
        .lock()
        .expect("calls")
        .push((service, method, payload));
    let reply = host
        .replies
        .lock()
        .expect("replies")
        .pop_front()
        .expect("a scripted endpoint reply");
    match reply {
        Ok(value) => {
            let bytes = serde_json::to_vec(&value).expect("reply encode");
            if bytes.len() > cap {
                return STATUS_CAPACITY;
            }
            // SAFETY: the capacity was checked; both buffers follow the host contract.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
                *out_len = bytes.len();
            }
            STATUS_OK
        }
        Err(detail) => {
            let bytes = detail.as_bytes();
            let count = bytes.len().min(cap);
            // SAFETY: the copy is bounded by the output capacity.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, count);
                *out_len = count;
            }
            STATUS_FAILED
        }
    }
}

fn host_link(host: &'static ScriptedHost) -> super::HostLink {
    let exports = HostExports {
        host_handle: std::ptr::from_ref(host)
            .cast_mut()
            .cast::<std::ffi::c_void>(),
        require: scripted_require,
        ..fr_wire::vtable::inert_host_exports()
    };
    super::HostLink::new(exports)
}

fn question() -> Question {
    Question {
        id: "q".to_owned(),
        question: "Pick".to_owned(),
        detail: None,
        header: None,
        options: None,
        multi_select: None,
        intent: None,
    }
}

fn chain() -> Answerers {
    let chain = Answerers::new();
    for method in [1, 2] {
        chain.register(AnswererEndpoint {
            service: "sdk-answerer".to_owned(),
            method,
        });
    }
    chain
}

type EndpointCalls = Vec<(String, u32, Value)>;

fn run(
    replies: Vec<Result<Value, String>>,
    agent: Option<&str>,
) -> (Result<Value, UserQuestionError>, EndpointCalls) {
    let host: &'static ScriptedHost = Box::leak(Box::new(ScriptedHost {
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(replies.into_iter().collect()),
    }));
    let link = host_link(host);
    let request = crate::user_questions::AskRequest {
        questions: vec![question()],
        agent: agent.map(str::to_owned),
        ..crate::user_questions::AskRequest::default()
    };
    let result = answer_via_endpoints(link, &chain(), &request);
    let calls = host.calls.lock().expect("calls").clone();
    (result, calls)
}

#[test]
fn user_question_endpoints_carry_agent_and_propagate_claimed_errors() {
    // A claimed error stops the chain and preserves the code and message.
    let (result, calls) = run(
        vec![
            Ok(json!({
                "error": {
                    "code": "BAD_ANSWER",
                    "message": "bad host answer",
                    "name": "UserQuestionError"
                }
            })),
            Ok(json!({ "answers": [{ "id": "q", "selected": ["A"] }] })),
        ],
        Some("sess-1"),
    );
    let error = result.expect_err("the claimed error propagates");
    assert_eq!(error.code, "BAD_ANSWER");
    assert_eq!(error.message, "bad host answer");
    assert_eq!(calls.len(), 1, "later endpoints are not consulted");
    assert_eq!(calls[0].0, "sdk-answerer");
    assert_eq!(calls[0].1, 1);
    assert_eq!(calls[0].2["agent"], json!("sess-1"));
    assert_eq!(calls[0].2["questions"][0]["id"], json!("q"));

    // An unknown claimed code maps to PROVIDER_ERROR.
    let (result, _) = run(
        vec![Ok(
            json!({ "error": { "code": "WEIRD", "message": "opaque" } }),
        )],
        Some("sess-1"),
    );
    let error = result.expect_err("unknown code maps");
    assert_eq!(error.code, "PROVIDER_ERROR");
    assert_eq!(error.message, "opaque");

    // Delegate and transport failures continue to the next endpoint.
    let (result, calls) = run(
        vec![
            Ok(json!({ "delegate": true })),
            Ok(json!({ "answers": [{ "id": "q", "selected": ["A"] }] })),
        ],
        Some("sess-1"),
    );
    assert_eq!(
        result.expect("the second endpoint claims"),
        json!({ "answers": [{ "id": "q", "selected": ["A"] }] })
    );
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1, 2);
    assert_eq!(calls[1].2["agent"], json!("sess-1"));

    let (result, calls) = run(
        vec![
            Err("dead endpoint".to_owned()),
            Ok(json!({ "answers": [{ "id": "q", "selected": ["B"] }] })),
        ],
        None,
    );
    assert_eq!(
        result.expect("transport failure delegates"),
        json!({ "answers": [{ "id": "q", "selected": ["B"] }] })
    );
    assert_eq!(calls.len(), 2);
    assert!(
        calls[0].2["agent"].is_null(),
        "absent agent serializes null"
    );

    // Explicit cancellation keeps the ASK_CANCELLED mapping.
    let (result, calls) = run(vec![Ok(json!({ "cancelled": true }))], Some("sess-1"));
    let error = result.expect_err("cancelled settles");
    assert_eq!(error.code, "ASK_CANCELLED");
    assert_eq!(calls.len(), 1);
}

#[test]
fn wire_ask_caller_seams_validate_liveness_and_root() {
    let host: &'static ScriptedHost = Box::leak(Box::new(ScriptedHost {
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            [
                Ok(json!({ "live": false })),
                Ok(json!({ "live": true })),
                Ok(json!({ "header": { "origin": "user" } })),
                Ok(json!({ "live": true })),
                Ok(json!({ "header": { "origin": "subagent" } })),
                Ok(json!({ "live": true })),
                Err("header read failed".to_owned()),
            ]
            .into_iter()
            .collect(),
        ),
    }));
    assert_eq!(ask_caller_seams(host_link(host), None), (true, true));
    assert_eq!(
        ask_caller_seams(host_link(host), Some("dead")),
        (false, false)
    );
    assert_eq!(
        ask_caller_seams(host_link(host), Some("root")),
        (true, true)
    );
    assert_eq!(
        ask_caller_seams(host_link(host), Some("child")),
        (true, false)
    );
    assert_eq!(
        ask_caller_seams(host_link(host), Some("broken")),
        (true, false)
    );
    let calls = host.calls.lock().expect("calls").clone();
    assert_eq!(calls.len(), 7, "{calls:?}");
    assert_eq!(calls[0].0, "agent");
    assert_eq!(calls[0].1, fr_wire::services::agent::METHOD_LIVE);
}

#[test]
fn user_question_endpoint_payload_carries_the_ask_token() {
    let host: &'static ScriptedHost = Box::leak(Box::new(ScriptedHost {
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            vec![Ok(json!({ "answers": [{ "id": "q", "selected": ["A"] }] }))]
                .into_iter()
                .collect(),
        ),
    }));
    let link = host_link(host);
    let request = crate::user_questions::AskRequest {
        questions: vec![question()],
        agent: Some("sess-1".to_owned()),
        token: Some(42),
        ..crate::user_questions::AskRequest::default()
    };
    let answer = answer_via_endpoints(link, &chain(), &request).expect("answers");
    assert_eq!(
        answer,
        json!({ "answers": [{ "id": "q", "selected": ["A"] }] })
    );
    let calls = host.calls.lock().expect("calls").clone();
    assert_eq!(calls[0].2["token"], json!(42));
}
