//! The chunked `SessionReadsClient::read_log` test (the 2026-12-28
//! huge-session resume fix): a fake host serves a bounded-window log and
//! refuses replies over the ceiling until the client halves its chunk.

use super::*;
use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK, write_out};
use std::ffi::c_void;

struct FakeLog {
    events: Vec<serde_json::Value>,
    surface: Vec<u64>,
    max_reply: usize,
    calls: std::sync::Mutex<Vec<(u64, u64)>>,
}

unsafe extern "C" fn require(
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
    // SAFETY: the test passes a live FakeLog pointer as host_handle and
    // valid byte buffers for their lengths.
    let fake = unsafe { &*(host as *const FakeLog) };
    // SAFETY: the host passes valid UTF-8 service bytes for service_len.
    let service =
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(service, service_len)) };
    if service != wire::SERVICE_NAME || method != wire::METHOD_SESSION_READ {
        // SAFETY: the out buffer is caller-owned with capacity cap.
        let _ = unsafe { write_out(br#"{"error":"unexpected"}"#, out_buf, cap, out_len) };
        return STATUS_FAILED;
    }
    // SAFETY: the host passes valid input bytes for in_len.
    let payload: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
            .expect("payload");
    let include_events = payload
        .get("includeEvents")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let total = fake.events.len() as u64;
    let reply = if include_events {
        let from = payload
            .get("from")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let to = payload
            .get("to")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(total);
        fake.calls.lock().expect("lock").push((from, to));
        let start = usize::try_from(from).unwrap_or(0).min(fake.events.len());
        let end = usize::try_from(to).unwrap_or(0).min(fake.events.len());
        serde_json::json!({
            "events": fake.events[start..end],
            "total": total,
            "header": {"id": "s1", "version": 4, "createdAt": 0, "cwd": "/"},
            "inheritedEventCount": 0,
            "surface": fake.surface,
        })
    } else {
        serde_json::json!({
            "events": [],
            "total": total,
            "header": {"id": "s1", "version": 4, "createdAt": 0, "cwd": "/"},
            "inheritedEventCount": 0,
            "surface": [],
        })
    };
    let bytes = serde_json::to_vec(&reply).expect("encode");
    if bytes.len() > fake.max_reply {
        let detail = br#"{"code":"ffi_status","class":"transport","message":"dylib call(method=9) output exceeds the 16777216 byte ABI reply ceiling"}"#;
        // SAFETY: the out buffer is caller-owned with capacity cap.
        let _ = unsafe { write_out(detail, out_buf, cap, out_len) };
        return STATUS_FAILED;
    }
    // SAFETY: the out buffer is caller-owned with capacity cap.
    if unsafe { write_out(&bytes, out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_FAILED
    }
}

#[test]
fn restore_reads_a_large_log_in_bounded_windows() {
    let events: Vec<serde_json::Value> = (0..20)
        .map(|seq| {
            serde_json::json!({
                "type": "x/test", "seq": seq, "time": seq + 1,
                "data": { "text": "x".repeat(100) }
            })
        })
        .collect();
    let fake = FakeLog {
        events,
        surface: vec![0, 1, 2],
        max_reply: 900,
        calls: std::sync::Mutex::new(Vec::new()),
    };
    let host = HostExports {
        host_handle: &raw const fake as *mut c_void,
        require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let client = SessionReadsClient::new(Outbound::new(host), "s1");
    let (events, surface) = client.read_log().expect("chunked read");
    assert_eq!(events.len(), 20);
    assert_eq!(surface.len(), 3);
    let calls = fake.calls.lock().expect("lock").clone();
    assert!(calls.len() > 1, "the read must chunk: {calls:?}");
    assert!(calls.iter().all(|(from, to)| to > from), "{calls:?}");
}
