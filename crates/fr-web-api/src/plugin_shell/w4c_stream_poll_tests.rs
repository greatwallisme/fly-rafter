// Rust guideline compliant 2027-01-02
//! The W4-c adapter stream-poll routing pins.

use super::*;

/// The poll log records the (service, method, token/streamId) each
/// scripted require observed.
static POLLS: Mutex<Vec<(String, u32, String)>> = Mutex::new(Vec::new());

/// The shell state over a scripted vtable that records each poll and
/// answers per band (the W4-c routing judgment: one stream-id
/// prefix, one domain face).
fn routed_state() -> ShellState {
    extern "C" fn require(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
        };
        let request: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a valid pointer.
            serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        let key = request
            .get("token")
            .or_else(|| request.get("streamId"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        POLLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((service.to_owned(), method, key));
        let reply = match (service, method) {
            ("jobs", m) if m == fr_wire::services::jobs::METHOD_ROWS => {
                serde_json::json!({ "changed": true, "cursor": 3, "rows": [] })
            }
            ("jobs", m) if m == fr_wire::services::jobs::METHOD_FOLLOW_POLL => {
                serde_json::json!({ "frames": [], "cursor": 7, "closed": true })
            }
            ("terminals", m) if m == fr_wire::services::terminals_browser::METHOD_ATTACH_POLL => {
                serde_json::json!({ "frames": [], "cursor": 5, "closed": false })
            }
            ("terminals", m) if m == fr_wire::services::terminals_browser::METHOD_WATCH_POLL => {
                serde_json::json!({ "frames": [[{ "id": "t1" }]], "cursor": 6, "closed": false })
            }
            ("workspace", m) if m == fr_wire::services::workspace::METHOD_FOLLOW_POLL => {
                serde_json::json!({ "frames": [], "cursor": 2 })
            }
            ("session-search", m) if m == fr_wire::services::session_search::METHOD_STREAM_POLL => {
                serde_json::json!({ "frames": [], "cursor": 4, "closed": true })
            }
            _ => serde_json::json!({ "error": "unscripted" }),
        };
        let bytes = reply.to_string();
        if bytes.len() > cap {
            return 1; // STATUS_CAPACITY
        }
        // SAFETY: capacity was checked; the lengths are the host's contract.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
            *out_len = bytes.len();
        }
        0
    }
    let host = dougong_abi::HostExports {
        host_handle: std::ptr::null_mut(),
        require,
        ..fr_wire::vtable::inert_host_exports()
    };
    ShellState::new(Some(host), Value::Null)
}

#[test]
fn stream_poll_routes_by_prefix() {
    // Four streams ride one poll face: the stream-id prefix names
    // the domain (the W4-c multi-domain routing judgment); the
    // cursor stays independent per stream and a domain `closed`
    // rides through.
    POLLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    let state = routed_state();
    let poll = |stream_id: &str, cursor: u64| -> Value {
        let payload = serde_json::json!({ "streamId": stream_id, "cursor": cursor }).to_string();
        let reply =
            dispatch(&state, super::METHOD_STREAM_POLL, payload.as_bytes()).expect("poll answers");
        serde_json::from_slice(&reply).expect("poll JSON")
    };
    let rows = poll("job-list-9", 0);
    assert_eq!(rows["changed"], true, "{rows}");
    assert_eq!(rows["cursor"], 3);
    let follow = poll("job-follow-4", 0);
    assert_eq!(follow["closed"], true, "{follow}");
    let attach = poll("term-attach-2", 1);
    assert_eq!(attach["closed"], false, "{attach}");
    assert_eq!(attach["cursor"], 5);
    let watch = poll("term-watch-3", 0);
    assert_eq!(watch["closed"], false, "{watch}");
    assert_eq!(watch["cursor"], 6);
    assert_eq!(watch["frames"], json!([[{ "id": "t1" }]]));
    let workspace = poll("ws-legacy", 0);
    assert_eq!(workspace["cursor"], 2, "{workspace}");
    let search = poll("search-stream-t1", 1);
    assert_eq!(search["closed"], true, "{search}");
    assert_eq!(search["cursor"], 4);
    let recorded = POLLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(
        recorded.iter().any(|(service, method, key)| {
            service == fr_wire::services::session_search::SERVICE_NAME
                && *method == fr_wire::services::session_search::METHOD_STREAM_POLL
                && key == "t1"
        }),
        "{recorded:?}"
    );
    assert!(
        workspace.get("closed").is_some(),
        "the workspace tail answers closed"
    );
    // The recorded requires: exactly the four domain faces in order.
    let faces: Vec<(String, u32, String)> = POLLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        faces,
        vec![
            (
                "jobs".to_owned(),
                fr_wire::services::jobs::METHOD_ROWS,
                "9".to_owned()
            ),
            (
                "jobs".to_owned(),
                fr_wire::services::jobs::METHOD_FOLLOW_POLL,
                "4".to_owned()
            ),
            (
                "terminals".to_owned(),
                fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
                "term-attach-2".to_owned()
            ),
            (
                "terminals".to_owned(),
                fr_wire::services::terminals_browser::METHOD_WATCH_POLL,
                "term-watch-3".to_owned()
            ),
            (
                "workspace".to_owned(),
                fr_wire::services::workspace::METHOD_FOLLOW_POLL,
                String::new()
            ),
            (
                "session-search".to_owned(),
                fr_wire::services::session_search::METHOD_STREAM_POLL,
                "t1".to_owned()
            ),
        ],
        "each prefix routes to its own domain face: {faces:?}"
    );
}
