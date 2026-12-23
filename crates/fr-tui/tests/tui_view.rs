//! Generic `tui-view` host contract tests.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use dougong_abi::STATUS_OK;
use fr_host_link::HostLink;
use fr_tui::tui_view::{FrameOutcome, TuiViewHost, abort_active, pull_frame, serve};
use fr_wire::services::tui_view::{
    Endpoint, FrameReply, FrameSpan, Key, MAX_FRAME_LINES, MAX_LINE_SPANS, METHOD_CLOSE,
    METHOD_OPEN, METHOD_REGISTER, Registration, ViewReply,
};
use serde_json::{Value, json};

const KEY_METHOD: u32 = 2;

#[derive(Debug, Default)]
struct Recorder {
    calls: Mutex<Vec<(String, u32, Value)>>,
}

unsafe extern "C" fn test_caller_activation(
    _host: *mut c_void,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let body = br#"{"activation":1}"#;
    // SAFETY: the host supplies a valid caller-owned output buffer.
    if unsafe { dougong_abi::write_out(body, out, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

unsafe extern "C" fn record_require(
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
    // SAFETY: the host handle points at the Recorder owned by the test.
    let recorder = unsafe { &*host.cast::<Recorder>() };
    // SAFETY: the host passes valid service and payload slices.
    let service =
        String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(service, service_len) })
            .into_owned();
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: in_len is nonzero and in_data is valid for in_len bytes.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    recorder
        .calls
        .lock()
        .expect("calls")
        .push((service.clone(), method, payload));
    let reply = match (service.as_str(), method) {
        ("view-host", KEY_METHOD) => serde_json::to_vec(&ViewReply {
            consumed: true,
            ..ViewReply::default()
        })
        .unwrap_or_default(),
        ("frame-host", 1) => {
            let mut lines: Vec<fr_wire::services::tui_view::FrameLine> = (0..2058)
                .map(|_| fr_wire::services::tui_view::FrameLine {
                    spans: vec![FrameSpan {
                        text: "x".to_owned(),
                        ..FrameSpan::default()
                    }],
                })
                .collect();
            lines[0].spans = (0..300)
                .map(|_| FrameSpan {
                    text: "x".to_owned(),
                    ..FrameSpan::default()
                })
                .collect();
            serde_json::to_vec(&FrameReply {
                unchanged: false,
                revision: 7,
                lines,
            })
            .unwrap_or_default()
        }
        _ => b"{}".to_vec(),
    };
    if reply.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: the out buffer is caller-owned and cap-sized.
    unsafe {
        std::ptr::copy_nonoverlapping(reply.as_ptr(), out, reply.len());
        *out_len = reply.len();
    }
    STATUS_OK
}

fn link(recorder: &Recorder) -> HostLink {
    let mut exports = fr_wire::vtable::inert_host_exports();
    exports.host_handle = std::ptr::from_ref(recorder).cast_mut().cast();
    exports.require = record_require;
    exports.caller_activation = test_caller_activation;
    HostLink::new(exports)
}

fn registration(id: &str, frame_service: &str, with_close: bool) -> Registration {
    let endpoint = |service: &str, method: u32| Endpoint {
        service: service.to_owned(),
        method,
    };
    Registration {
        id: id.to_owned(),
        title: None,
        frame: endpoint(frame_service, 1),
        key: endpoint("view-host", KEY_METHOD),
        mouse: endpoint("view-host", 3),
        close: with_close.then(|| endpoint("view-host", 9)),
    }
}

#[test]
fn registration_open_and_unregister_enforce_ownership() {
    let mut host = TuiViewHost::default();
    let token = host
        .register(Some(1), registration("studio", "frame-host", true))
        .expect("first owner registers");
    let error = host
        .register(Some(2), registration("studio", "frame-host", true))
        .expect_err("another activation cannot hijack the id");
    assert!(error.contains("already registered"), "{error}");
    assert!(
        host.open("studio", "s1", Some(2)).is_err(),
        "another activation cannot open the surface"
    );
    let _ = host.open("studio", "s1", Some(1)).expect("open");
    assert!(!host.unregister(token, Some(2)).0);
    assert!(host.unregister(token, Some(1)).0);
    let replacement = host
        .register(Some(1), registration("studio", "frame-host", true))
        .expect("same owner may re-register");
    assert_ne!(replacement, token);
}

#[test]
fn open_close_and_unregister_notify_the_surface_close_endpoint() {
    let recorder = Recorder::default();
    let link = link(&recorder);
    let host = Arc::new(Mutex::new(TuiViewHost::default()));
    {
        let mut guard = host.lock().expect("host");
        guard
            .register(Some(1), registration("studio", "frame-host", true))
            .expect("register");
    }
    let opened = serve(
        &host,
        &link,
        METHOD_OPEN,
        br#"{"surface":"studio","sessionId":"s1"}"#,
    )
    .expect("open");
    assert!(opened.1);
    let closed = serve(
        &host,
        &link,
        METHOD_CLOSE,
        br#"{"surface":"studio","sessionId":"s1"}"#,
    )
    .expect("close");
    assert!(closed.1);
    let calls = recorder.calls.lock().expect("calls").clone();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == "view-host"
            && *method == 9
            && payload["sessionId"] == json!("s1")
            && payload["reason"] == json!("closed")
    }));
    let shared = Some(Arc::clone(&host));
    assert!(!abort_active(&shared));
    {
        let mut guard = host.lock().expect("host");
        guard
            .open("studio", "s1", Some(1))
            .expect("re-open for abort");
    }
    assert!(abort_active(&shared));
    assert!(!abort_active(&shared));
}

#[test]
fn pull_frame_clamps_rows_and_spans_and_key_dispatch_reaches_the_surface() {
    let recorder = Recorder::default();
    let link = link(&recorder);
    let host = Arc::new(Mutex::new(TuiViewHost::default()));
    {
        let mut guard = host.lock().expect("host");
        let token = guard
            .register(Some(1), registration("studio", "frame-host", true))
            .expect("register");
        guard.open("studio", "s1", Some(1)).expect("open");
        assert_eq!(token, 1);
        drop(guard);
    }
    let shared = Some(Arc::clone(&host));
    let outcome = pull_frame(&shared, &link, 80, 24, 1_000).expect("pull");
    assert_eq!(outcome, FrameOutcome::Changed);
    let guard = host.lock().expect("host");
    let frame = guard.cached_frame().expect("cached frame");
    assert_eq!(frame.lines.len(), MAX_FRAME_LINES);
    assert_eq!(frame.lines[0].spans.len(), MAX_LINE_SPANS);
    drop(guard);
    let key = Key {
        code: "char".to_owned(),
        ch: Some("p".to_owned()),
        ctrl: false,
        alt: false,
        shift: false,
    };
    let reply = fr_tui::tui_view::dispatch_key(&shared, &link, &key)
        .expect("dispatch")
        .expect("reply");
    assert!(reply.consumed);
    assert!(
        recorder
            .calls
            .lock()
            .expect("calls")
            .iter()
            .any(|(service, method, payload)| {
                service == "view-host"
                    && *method == KEY_METHOD
                    && payload["key"]["ch"] == json!("p")
            })
    );
}

#[test]
fn register_through_the_service_round_trips_and_close_returns_boolean() {
    let recorder = Recorder::default();
    let link = link(&recorder);
    let host = Arc::new(Mutex::new(TuiViewHost::default()));
    let bytes = serde_json::to_vec(&registration("studio", "frame-host", false)).expect("reg");
    let reply = serve(&host, &link, METHOD_REGISTER, &bytes).expect("register");
    let body: Value = serde_json::from_slice(&reply.0).expect("reply");
    assert!(body["token"].as_u64().is_some());
    let closed = serve(&host, &link, METHOD_CLOSE, br#"{"surface":"studio"}"#).expect("close");
    let body: Value = serde_json::from_slice(&closed.0).expect("body");
    assert_eq!(body["closed"], json!(false));
}
