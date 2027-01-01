// Rust guideline compliant 2026-12-31
//! The `sessionAutoResume` adapter tests: descriptor rows, decision
//! validation and forwarding, watch open/poll routing, and refusal mapping.

use std::ffi::c_void;
use std::sync::Mutex;

use serde_json::{Value, json};

use fr_wire::services::session_auto_resume as wire;
use fr_wire::web_rpc::RpcResult;

use crate::services::Services;
use crate::session::tests::{Scripted, failure_of, value};
use crate::session_auto_resume::{WATCH_STREAM_PREFIX, dispatch, watch_open, watch_stream_open};

fn run(services: &dyn Services, args: &Value) -> RpcResult {
    dispatch(services, "sessionAutoResume/decide", args).expect("the namespace owns decide")
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario walks every decision shape and refusal arm in sequence"
)]
fn session_auto_resume_adapter_validates_and_forwards_decisions() {
    let documents = crate::descriptors::descriptors();
    let find = |namespace: &str, method: &str| -> Option<&Value> {
        documents
            .iter()
            .find(|document| document["namespace"] == namespace && document["method"] == method)
    };
    let watch = find("sessionAutoResume", "watch").expect("watch descriptor");
    assert_eq!(watch["mode"], "stream");
    assert_eq!(watch["cancellation"], true);
    assert_eq!(watch["parameters"], json!([]));
    assert!(watch.get("resources").is_none());
    let decide = find("sessionAutoResume", "decide").expect("decide descriptor");
    assert_eq!(decide["mode"], "unary");
    assert_eq!(decide["cancellation"], false);
    assert_eq!(decide["parameters"][0]["wire"], "decision");
    assert_eq!(decide["parameters"][0]["required"], true);
    assert_eq!(decide["parameters"][0]["schema"]["kind"], "any");
    assert!(decide.get("resources").is_none());

    let services = Scripted::default().with(wire::SERVICE_NAME, wire::METHOD_DECIDE, Ok(json!({})));
    let decision = json!({
        "resume": ["a"],
        "dismiss": ["b"],
        "acknowledge": ["r1"],
    });
    let outcome = value(run(&services, &json!({ "decision": decision })));
    assert_eq!(outcome, json!({}));
    let calls = services.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, wire::SERVICE_NAME);
    assert_eq!(calls[0].1, wire::METHOD_DECIDE);
    assert_eq!(calls[0].2, decision);

    for bad in [
        json!({}),
        json!({ "decision": "x" }),
        json!({ "decision": { "resume": ["a"] } }),
        json!({ "decision": { "resume": [], "dismiss": [], "other": [] } }),
        json!({ "decision": { "resume": "a", "dismiss": [] } }),
        json!({ "decision": { "resume": [1], "dismiss": [] } }),
        json!({ "decision": { "resume": [], "dismiss": [null] } }),
        json!({ "decision": { "resume": [], "dismiss": [], "acknowledge": ["a", 2] } }),
        json!({ "decision": { "resume": [], "dismiss": [], "acknowledge": "r1" } }),
    ] {
        let failure = failure_of(run(&services, &bad));
        assert_eq!(failure.error.code, "gateway/bad-request", "{bad}");
        assert!(
            failure.error.message.contains("sessionAutoResume/decide"),
            "{}",
            failure.error.message
        );
    }
    assert_eq!(
        services.calls().len(),
        1,
        "invalid decisions never reach the service"
    );

    let wrapped = json!({
        "code": "service_error",
        "class": "logic",
        "message": "dylib call(method=4) failed: {\"error\":{\"name\":\"Error\",\"message\":\"session auto-resume service is stopping\"}}",
    })
    .to_string();
    let refused = Scripted::default().with(wire::SERVICE_NAME, wire::METHOD_DECIDE, Err(wrapped));
    let failure = failure_of(run(
        &refused,
        &json!({ "decision": { "resume": [], "dismiss": [] } }),
    ));
    assert_eq!(failure.error.code, "gateway/internal");
    assert_eq!(
        failure.error.message,
        "session auto-resume service is stopping"
    );

    let body_refusal = Scripted::default().with(
        wire::SERVICE_NAME,
        wire::METHOD_DECIDE,
        Ok(json!({"error": {"name": "Error", "message": "sessionAutoResume refused"}})),
    );
    let failure = failure_of(run(
        &body_refusal,
        &json!({ "decision": { "resume": [], "dismiss": [] } }),
    ));
    assert_eq!(failure.error.code, "gateway/internal");
    assert_eq!(failure.error.message, "sessionAutoResume refused");

    let host_refusal = json!({
        "code": "undeclared_dependency",
        "class": "logic",
        "message": "cannot get property \"sessionAutoResume\" without inject",
    })
    .to_string();
    let refused =
        Scripted::default().with(wire::SERVICE_NAME, wire::METHOD_DECIDE, Err(host_refusal));
    let failure = failure_of(run(
        &refused,
        &json!({ "decision": { "resume": [], "dismiss": [] } }),
    ));
    assert_eq!(failure.error.code, "gateway/internal");
    assert!(
        failure
            .error
            .message
            .contains("undeclared_dependency: cannot get property")
    );

    assert!(dispatch(&services, "sessionAutoResume/watch", &json!({})).is_none());
    assert!(dispatch(&services, "other/decide", &json!({})).is_none());
}

struct StreamHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
}

unsafe extern "C" fn fixture_require(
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
    // SAFETY: the fixture pointer stays live for the test body.
    let host = unsafe { &*(host as *const StreamHost) };
    let service = if service_len == 0 || service.is_null() {
        String::new()
    } else {
        // SAFETY: readable range from the host contract.
        String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(service, service_len) })
            .into_owned()
    };
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: readable range from the host contract.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    host.calls
        .lock()
        .expect("lock")
        .push((service, method, payload));
    let reply = match method {
        m if m == wire::METHOD_WATCH_OPEN => json!({
            "frames": [[{
                "previousRun": "settled",
                "selectionLimit": 10,
                "items": [],
                "earlierRuns": [],
            }]],
            "cursor": 3,
        }),
        m if m == wire::METHOD_WATCH_POLL => json!({
            "frames": [{
                "previousRun": "settled",
                "selectionLimit": 10,
                "items": [],
                "earlierRuns": [],
            }],
            "cursor": 4,
            "closed": false,
        }),
        _ => json!({"error": format!("unexpected method {method}")}),
    };
    let bytes = serde_json::to_vec(&reply).unwrap_or_default();
    if bytes.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: capacity was checked and the caller owns the out buffer.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
        *out_len = bytes.len();
    }
    dougong_abi::STATUS_OK
}

fn fixture_host(host: &StreamHost) -> dougong_abi::HostExports {
    dougong_abi::HostExports {
        host_handle: std::ptr::from_ref(host).cast_mut().cast::<c_void>(),
        require: fixture_require,
        ..fr_wire::vtable::inert_host_exports()
    }
}

#[test]
fn session_auto_resume_watch_open_and_poll_route_through_the_service() {
    let services = Scripted::default().with(
        wire::SERVICE_NAME,
        wire::METHOD_WATCH_OPEN,
        Ok(json!({
            "frames": [{
                "previousRun": "unsettled",
                "selectionLimit": 4,
                "items": [{"sessionId": "s1", "status": "awaiting-decision"}],
                "earlierRuns": [],
            }],
            "cursor": 7,
        })),
    );
    let opened = watch_open(&services).expect("watch open");
    assert_eq!(opened["cursor"], 7);
    assert_eq!(opened["frames"][0]["items"][0]["sessionId"], "s1");
    let stream = watch_stream_open(&services);
    assert_eq!(stream["tail"]["kind"], "adapter");
    assert!(
        stream["tail"]["streamId"]
            .as_str()
            .is_some_and(|id| id.starts_with(WATCH_STREAM_PREFIX)),
        "{stream}"
    );
    assert_eq!(stream["tail"]["cursor"], 7);

    let malformed = Scripted::default().with(
        wire::SERVICE_NAME,
        wire::METHOD_WATCH_OPEN,
        Ok(json!({ "frames": [], "cursor": "seven" })),
    );
    let error = watch_open(&malformed).expect_err("cursor must be u64");
    assert_eq!(error.code, "gateway/internal");
    assert!(error.message.contains("cursor"), "{}", error.message);

    let unavailable = Scripted::default();
    let error = watch_open(&unavailable).expect_err("unreachable service");
    assert_eq!(error.code, "gateway/internal");
    assert!(error.message.contains("not scripted"), "{}", error.message);

    let host = StreamHost {
        calls: Mutex::new(Vec::new()),
    };
    let exports = fixture_host(&host);
    let state = crate::plugin_shell::ShellState::new(Some(exports), Value::Null);
    let raw_open = crate::plugin_shell::dispatch(
        &state,
        crate::plugin_shell::METHOD_STREAM_OPEN,
        br#"{"endpoint":"sessionAutoResume/watch","args":{}}"#,
    )
    .expect("stream open");
    let opened: Value = serde_json::from_slice(&raw_open).expect("JSON");
    assert!(opened.get("error").is_none(), "no error: {opened}");
    assert_eq!(opened["frames"][0][0]["previousRun"], "settled");
    assert_eq!(opened["tail"]["kind"], "adapter");
    assert!(
        opened["tail"]["streamId"]
            .as_str()
            .is_some_and(|id| id.starts_with(WATCH_STREAM_PREFIX)),
        "{opened}"
    );
    assert_eq!(opened["tail"]["cursor"], 3);
    let stream_id = opened["tail"]["streamId"]
        .as_str()
        .expect("stream id")
        .to_owned();
    let poll_payload = json!({
        "streamId": stream_id,
        "cursor": 3,
    })
    .to_string();
    let raw_poll = crate::plugin_shell::dispatch(
        &state,
        crate::plugin_shell::METHOD_STREAM_POLL,
        poll_payload.as_bytes(),
    )
    .expect("stream poll");
    let polled: Value = serde_json::from_slice(&raw_poll).expect("JSON");
    assert_eq!(polled["frames"][0]["previousRun"], "settled");
    assert_eq!(polled["cursor"], 4);
    assert_eq!(polled["closed"], false);
    let calls = host.calls.lock().expect("lock").clone();
    let poll = calls
        .iter()
        .find(|(service, method, _)| {
            service == wire::SERVICE_NAME && *method == wire::METHOD_WATCH_POLL
        })
        .expect("poll routed to the service");
    assert_eq!(poll.2, json!({ "cursor": 3 }));
}
