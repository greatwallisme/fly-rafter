// Rust guideline compliant 2027-01-02
//! The streamed (`pipe`) subprocess output disposition: `readStream` drains
//! a raw child pipe with backpressure until EOF, and handles without a
//! streamed stream (or an invalid timeout) are refused.

use super::tests::danger_service;
use serde_json::{Value, json};

/// The streamed (`pipe`) output disposition: a raw child stdout is read in
/// bounded `readStream` chunks until EOF, with backpressure and no collector,
/// and a handle without a streamed stream refuses the call.
#[test]
fn subprocess_read_stream_drains_a_raw_pipe_until_eof() {
    let service = danger_service();
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "printf 'ab\\0cd'"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": "ignore",
                        "stdout": "pipe",
                        "stderr": { "max_bytes": 4096 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let handle = spawned["handle"].as_str().expect("handle").to_owned();
    let mut collected = Vec::new();
    let mut eof = false;
    for _ in 0..16 {
        let reply: Value = serde_json::from_slice(
            &service
                .serve(
                    11,
                    &serde_json::to_vec(&json!({
                        "handle": handle, "stream": "stdout", "timeout_ms": 5000.0
                    }))
                    .expect("encode"),
                )
                .expect("read-stream"),
        )
        .expect("decode");
        let data =
            fr_wire::base64::decode_base64(reply["data"].as_str().expect("data")).expect("base64");
        collected.extend_from_slice(&data);
        if reply["eof"].as_bool() == Some(true) {
            eof = true;
            break;
        }
    }
    assert!(eof, "the stream reached EOF");
    assert_eq!(collected, b"ab\0cd");
    // The raw pipe bytes reached `readStream` only: the collected face
    // (the dummy collector a mixed pipe/collect spawn carries) stays empty.
    let collected_read: Value = serde_json::from_slice(
        &service
            .serve(
                2,
                &serde_json::to_vec(&json!({ "handle": handle, "stream": "stdout", "from": 0 }))
                    .expect("encode"),
            )
            .expect("read"),
    )
    .expect("decode");
    assert_eq!(collected_read["text"], "");
    assert_eq!(collected_read["next_offset"], 0);
    let _ = service.serve(
        3,
        &serde_json::to_vec(&json!({ "handle": handle, "timeout_ms": 5000.0 })).expect("encode"),
    );
    service
        .serve(
            9,
            &serde_json::to_vec(&json!({ "handle": handle })).expect("encode"),
        )
        .expect("dispose");
}

/// A collector handle refuses `readStream` (nothing was streamed), and a
/// zero timeout is refused by the millisecond gate.
#[test]
fn subprocess_read_stream_refuses_collector_streams_and_bad_timeouts() {
    let service = danger_service();
    // A collector handle refuses `readStream` (nothing was streamed).
    let spawned: Value = serde_json::from_slice(
        &service
            .serve(
                1,
                &serde_json::to_vec(&json!({
                    "argv": ["/bin/sh", "-c", "true"],
                    "cwd": std::env::temp_dir().to_string_lossy(),
                    "stdio": {
                        "stdin": "ignore",
                        "stdout": { "max_bytes": 4096 },
                        "stderr": { "max_bytes": 4096 },
                    },
                    "grace_ms": 1000.0,
                }))
                .expect("encode"),
            )
            .expect("spawn"),
    )
    .expect("decode");
    let collected_handle = spawned["handle"].as_str().expect("handle").to_owned();
    let error = service
        .serve(
            11,
            &serde_json::to_vec(&json!({
                "handle": collected_handle, "stream": "stdout", "timeout_ms": 100.0
            }))
            .expect("encode"),
        )
        .expect_err("collector stdout has no pipe");
    assert!(error.contains("has no streamed stdout stream"), "{error}");
    let bad = service
        .serve(
            11,
            &serde_json::to_vec(&json!({
                "handle": collected_handle, "stream": "stdout", "timeout_ms": 0.0
            }))
            .expect("encode"),
        )
        .expect_err("zero timeout refuses");
    assert_eq!(
        bad,
        "invalid readStream timeout: expected a positive number of milliseconds, got 0"
    );
    let _ = service.serve(
        3,
        &serde_json::to_vec(&json!({ "handle": collected_handle, "timeout_ms": 5000.0 }))
            .expect("encode"),
    );
    service
        .serve(
            9,
            &serde_json::to_vec(&json!({ "handle": collected_handle })).expect("encode"),
        )
        .expect("dispose");
}
