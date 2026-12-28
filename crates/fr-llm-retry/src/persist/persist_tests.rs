//! The chunked `read_events_chunked` test (the 2026-12-28 huge-session
//! fix): a fake require serves a bounded-window log and refuses replies over
//! the ceiling until the client halves its chunk.

use super::*;

#[test]
fn read_events_chunks_under_the_reply_ceiling() {
    let events: Vec<serde_json::Value> = (0..20)
        .map(|seq| serde_json::json!({ "seq": seq, "text": "x".repeat(100) }))
        .collect();
    let mut calls = Vec::new();
    let result = read_events_chunked(
        |_method, payload| {
            let request: serde_json::Value = serde_json::from_slice(payload).expect("payload");
            let include_events = request
                .get("includeEvents")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let total = events.len() as u64;
            let reply = if include_events {
                let from = request
                    .get("from")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                let to = request
                    .get("to")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(total);
                calls.push((from, to));
                serde_json::json!({
                    "events": events[usize::try_from(from).unwrap_or(0)..usize::try_from(to).unwrap_or(events.len())],
                    "total": total,
                })
            } else {
                serde_json::json!({ "events": [], "total": total })
            };
            let bytes = serde_json::to_vec(&reply).expect("encode");
            if bytes.len() > 900 {
                return Err(
                    "dylib call(method=9) output exceeds the 16777216 byte ABI reply ceiling"
                        .to_owned(),
                );
            }
            Ok(bytes)
        },
        "s1",
    )
    .expect("chunked read");
    assert_eq!(result.len(), 20);
    assert!(calls.len() > 1, "the read must chunk: {calls:?}");
}
