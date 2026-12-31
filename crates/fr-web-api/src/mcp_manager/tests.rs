// Rust guideline compliant 2026-12-31
//! The `mcpManager` namespace adapter tests: descriptor rows, unary
//! forwarding, refusal projection, watch-open/poll and the stream carrier.

use serde_json::{Value, json};

use fr_wire::services::mcp_manager as wire;
use fr_wire::web_rpc::RpcResult;

use crate::mcp_manager::{WATCH_STREAM_ID, dispatch, watch_open};
use crate::services::Services;
use crate::session::tests::{Scripted, failure_of, value};

fn run(services: &dyn Services, method: &str, args: &Value) -> RpcResult {
    dispatch(services, method, args).expect("the mcpManager namespace owns restart/probe")
}

#[test]
fn descriptors_cover_watch_restart_and_probe() {
    let documents = crate::descriptors::descriptors();
    let find = |namespace: &str, method: &str| -> Option<&Value> {
        documents
            .iter()
            .find(|document| document["namespace"] == namespace && document["method"] == method)
    };
    let watch = find("mcpManager", "watch").expect("mcpManager/watch descriptor");
    assert_eq!(watch["mode"], "stream");
    assert_eq!(watch["cancellation"], true);
    assert_eq!(watch["parameters"], json!([]));
    assert!(watch.get("resources").is_none());
    for method in ["restart", "probe"] {
        let document = find("mcpManager", method).expect("mcpManager unary descriptor");
        assert_eq!(document["mode"], "unary");
        assert_eq!(document["cancellation"], false);
        assert_eq!(
            document["parameters"],
            json!([{ "wire": "name", "required": true, "schema": { "kind": "string" } }])
        );
        assert!(document.get("resources").is_none());
    }
}

#[test]
fn restart_and_probe_forward_the_name_and_project_service_refusals() {
    let services = Scripted::default()
        .with(
            wire::SERVICE_NAME,
            wire::METHOD_RESTART,
            Ok(json!({ "restarted": true })),
        )
        .with(
            wire::SERVICE_NAME,
            wire::METHOD_PROBE,
            Ok(json!({
                "ok": true,
                "toolNames": [],
                "truncated": false,
                "closeConfirmed": true,
            })),
        );
    let restarted = value(run(&services, "restart", &json!({ "name": "github" })));
    assert_eq!(restarted, json!({ "restarted": true }));
    let probed = value(run(&services, "probe", &json!({ "name": "github" })));
    assert_eq!(probed["closeConfirmed"], json!(true));
    let calls = services.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, wire::SERVICE_NAME);
    assert_eq!(calls[0].1, wire::METHOD_RESTART);
    assert_eq!(calls[0].2, json!({ "name": "github" }));
    assert_eq!(calls[1].1, wire::METHOD_PROBE);

    let missing = run(&services, "restart", &json!({}));
    let fr_wire::web_rpc::RpcResult::Err(failure) = missing else {
        panic!("missing name must refuse");
    };
    assert_eq!(failure.error.code, "gateway/bad-request");
    assert!(
        failure.error.message.contains("name"),
        "{}",
        failure.error.message
    );

    let wrapped = json!({
        "code": "service_error",
        "class": "logic",
        "message": "dylib call(method=3) failed: {\"error\":{\"name\":\"Error\",\"message\":\"mcp-manager: unknown server \\\"ghost\\\" — it is neither configured nor registered\"}}",
    })
    .to_string();
    let refused = Scripted::default().with(wire::SERVICE_NAME, wire::METHOD_RESTART, Err(wrapped));
    let failure = failure_of(run(&refused, "restart", &json!({ "name": "ghost" })));
    assert_eq!(failure.error.code, "gateway/internal");
    assert_eq!(
        failure.error.message,
        "mcp-manager: unknown server \"ghost\" — it is neither configured nor registered"
    );

    let body_refusal = Scripted::default().with(
        wire::SERVICE_NAME,
        wire::METHOD_PROBE,
        Ok(json!({ "error": { "name": "Error", "message": "mcp-manager: cleanup is incomplete" } })),
    );
    let failure = failure_of(run(&body_refusal, "probe", &json!({ "name": "ghost" })));
    assert_eq!(failure.error.code, "gateway/internal");
    assert_eq!(failure.error.message, "mcp-manager: cleanup is incomplete");
    assert!(dispatch(&services, "watch", &json!({})).is_none());

    let host_refusal = json!({
        "code": "inactive_dependency",
        "class": "transport",
        "message": "cannot get required service \"mcpManager\" in inactive context",
    })
    .to_string();
    let refused =
        Scripted::default().with(wire::SERVICE_NAME, wire::METHOD_RESTART, Err(host_refusal));
    let failure = failure_of(run(&refused, "restart", &json!({ "name": "ghost" })));
    assert_eq!(failure.error.code, "gateway/internal");
    assert_eq!(
        failure.error.message,
        "inactive_dependency: cannot get required service \"mcpManager\" in inactive context"
    );
}

#[test]
fn watch_open_returns_frames_and_cursor_or_internal_failure() {
    let services = Scripted::default().with(
        wire::SERVICE_NAME,
        wire::METHOD_WATCH_OPEN,
        Ok(json!({
            "frames": [[{ "name": "github", "configured": true, "status": { "state": "disabled" } }]],
            "cursor": 7,
            "closed": false,
        })),
    );
    let opened = watch_open(&services).expect("watch open");
    assert_eq!(opened["cursor"], json!(7));
    assert_eq!(opened["frames"][0][0]["name"], json!("github"));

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
}

#[test]
fn web_api_opens_and_polls_the_mcp_manager_watch_stream() {
    use std::sync::atomic::AtomicBool;

    static SEEN: AtomicBool = AtomicBool::new(false);
    unsafe extern "C" fn require(
        _host: *mut std::os::raw::c_void,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        SEEN.store(true, std::sync::atomic::Ordering::SeqCst);
        let reply = br#"{"frames":[[{"name":"github","configured":true,"status":{"state":"disabled"}}]],"cursor":3,"closed":false}"#;
        if reply.len() > cap {
            return 1;
        }
        // SAFETY: capacity was checked; the lengths are the host's contract.
        unsafe {
            std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
            *out_len = reply.len();
        }
        0
    }
    let host = dougong_abi::HostExports {
        host_handle: std::ptr::null_mut(),
        require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let state = crate::plugin_shell::ShellState::new(Some(host), Value::Null);
    let opened = crate::plugin_shell::dispatch(
        &state,
        crate::plugin_shell::METHOD_STREAM_OPEN,
        br#"{"endpoint":"mcpManager/watch","args":{}}"#,
    )
    .expect("stream open");
    let opened: Value = serde_json::from_slice(&opened).expect("JSON");
    assert!(opened.get("error").is_none(), "no error: {opened}");
    assert_eq!(opened["frames"][0][0]["name"], json!("github"));
    assert_eq!(opened["tail"]["kind"], json!("adapter"));
    assert_eq!(opened["tail"]["streamId"], json!(WATCH_STREAM_ID));
    assert_eq!(opened["tail"]["cursor"], json!(3));
    let polled = crate::plugin_shell::dispatch(
        &state,
        crate::plugin_shell::METHOD_STREAM_POLL,
        br#"{"streamId":"mcp-watch","cursor":0}"#,
    )
    .expect("stream poll");
    let polled: Value = serde_json::from_slice(&polled).expect("JSON");
    assert_eq!(polled["frames"][0][0]["name"], json!("github"));
    assert_eq!(polled["cursor"], json!(3));
    assert_eq!(polled["closed"], json!(false));
    assert!(SEEN.load(std::sync::atomic::Ordering::SeqCst));
}
