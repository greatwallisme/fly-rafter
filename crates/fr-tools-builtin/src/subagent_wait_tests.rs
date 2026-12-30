// Rust guideline compliant 2026-12-30
//! The `wait_agent` body unit tests.

use crate::subagent_wait::{DEFAULT_TIMEOUT_MS, WaitSeams, wait};
use std::cell::Cell;
use std::time::Duration;

#[test]
fn the_wait_returns_immediately_when_input_is_pending() {
    let now = Cell::new(0_u64);
    let paused = Cell::new(0_usize);
    let seams = WaitSeams {
        live: &|| true,
        pending: &|| Ok(true),
        aborted: &|| false,
        now_ms: &|| now.get(),
        pause: &|_| paused.set(paused.get() + 1),
    };
    let reply = wait(DEFAULT_TIMEOUT_MS, &seams);
    assert_eq!(reply, serde_json::json!({ "value": { "timedOut": false } }));
    assert_eq!(paused.get(), 0, "pending input returns without waiting");
}

#[test]
fn the_wait_times_out_on_the_deadline_and_reports_unavailable_states() {
    let now = Cell::new(0_u64);
    let pause = |_duration: Duration| now.set(now.get() + 30_000);
    let seams = WaitSeams {
        live: &|| true,
        pending: &|| Ok(false),
        aborted: &|| false,
        now_ms: &|| now.get(),
        pause: &pause,
    };
    let reply = wait(DEFAULT_TIMEOUT_MS, &seams);
    assert_eq!(reply, serde_json::json!({ "value": { "timedOut": true } }));

    let not_live = WaitSeams {
        live: &|| false,
        ..seams
    };
    let reply = wait(DEFAULT_TIMEOUT_MS, &not_live);
    assert_eq!(reply["error"]["code"], "WAIT_UNAVAILABLE");
    assert_eq!(
        reply["error"]["message"],
        "wait_agent requires the exact live calling agent"
    );

    let aborted = WaitSeams {
        aborted: &|| true,
        ..seams
    };
    let reply = wait(DEFAULT_TIMEOUT_MS, &aborted);
    assert_eq!(reply["error"]["code"], "WAIT_UNAVAILABLE");

    let broken = WaitSeams {
        pending: &|| Err("inbox unavailable".to_owned()),
        ..seams
    };
    let reply = wait(DEFAULT_TIMEOUT_MS, &broken);
    assert_eq!(reply["error"]["code"], "WAIT_UNAVAILABLE");
    assert_eq!(reply["error"]["message"], "inbox unavailable");
}
