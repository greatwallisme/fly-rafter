// Rust guideline compliant 2027-01-02
//! Phase 10.6 shell tests: the `terminal/watch` whole-roster wire face
//! and the terminal-panel low-level spawn working-directory seam.

use super::service_shell::panel_working_directory;
use super::tests::{danger_service, terminals_call};
use serde_json::{Value, json};

/// The dsh `terminal/watch` whole-roster stream over the wire: the
/// opening value is the current roster, an unchanged poll keeps the
/// cursor, teardown closes the generation cleanly, and an unknown
/// stream refuses.
#[test]
fn browser_watch_stream_opens_polls_and_closes_on_teardown() {
    let service = danger_service();
    let opened = terminals_call(&service, 4013, &json!({ "sessionId": "agent-watch" }));
    let stream_id = opened["stream"]["streamId"]
        .as_str()
        .expect("watch stream id")
        .to_owned();
    assert!(stream_id.starts_with("term-watch-"));
    assert_eq!(opened["stream"]["open"], json!([]));
    let unchanged = terminals_call(
        &service,
        4014,
        &json!({ "streamId": stream_id, "cursor": 0 }),
    );
    assert_eq!(unchanged["frames"], json!([]));
    assert_eq!(unchanged["cursor"], json!(1));
    assert_eq!(unchanged["closed"], json!(false));
    service.dispose();
    let closed = terminals_call(
        &service,
        4014,
        &json!({ "streamId": stream_id, "cursor": 1 }),
    );
    assert_eq!(closed["frames"], json!([]));
    assert_eq!(closed["closed"], json!(true));
    let error = service
        .serve(
            4014,
            &serde_json::to_vec(&json!({ "streamId": "term-watch-missing", "cursor": 0 }))
                .expect("encode"),
        )
        .expect_err("unknown watch stream refuses");
    assert!(error.contains("is not open"), "{error}");
}

/// The terminal-panel low-level spawn cwd seam: the optional
/// `working-directory` service's committed directory wins over the
/// persisted Session header (observing runtime switches), and an absent
/// optional service falls back to the persisted header.
#[test]
fn panel_working_directory_prefers_the_committed_directory_then_the_header() {
    fn write_reply(reply: &Value, out_buf: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
        let bytes = reply.to_string();
        if bytes.len() > cap {
            return 1;
        }
        // SAFETY: capacity was checked; the lengths are the host contract.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
            *out_len = bytes.len();
        }
        0
    }

    extern "C" fn with_working_directory(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
        };
        let reply = match (service, method) {
            ("working-directory", fr_wire::services::working_directory::METHOD_GET) => {
                json!({ "cwd": "/committed/now" })
            }
            (
                "session-persistence",
                fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
            ) => json!({ "sessions": [{ "header": { "id": "agent", "cwd": "/header/stale" } }] }),
            _ => json!({ "error": "unscripted" }),
        };
        write_reply(&reply, out_buf, cap, out_len)
    }

    extern "C" fn without_working_directory(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
        };
        if service == "working-directory" {
            return 1; // the optional capability is absent (inactive)
        }
        let reply = match (service, method) {
            (
                "session-persistence",
                fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
            ) => json!({ "sessions": [{ "header": { "id": "agent", "cwd": "/header/stale" } }] }),
            _ => json!({ "error": "unscripted" }),
        };
        write_reply(&reply, out_buf, cap, out_len)
    }

    let host = dougong_abi::HostExports {
        host_handle: std::ptr::null_mut(),
        require: with_working_directory,
        ..fr_wire::vtable::inert_host_exports()
    };
    let link = crate::plugin_shell::HostLink::new(host);
    assert_eq!(
        panel_working_directory(Some(&link), "agent").expect("committed cwd"),
        "/committed/now"
    );
    let host = dougong_abi::HostExports {
        host_handle: std::ptr::null_mut(),
        require: without_working_directory,
        ..fr_wire::vtable::inert_host_exports()
    };
    let link = crate::plugin_shell::HostLink::new(host);
    assert_eq!(
        panel_working_directory(Some(&link), "agent").expect("header fallback"),
        "/header/stale"
    );
}
