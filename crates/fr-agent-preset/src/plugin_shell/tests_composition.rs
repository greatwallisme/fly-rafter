//! The `agent/status` record tests (dsh `unrecorded-session-preset`).

use dougong_abi::STATUS_OK;
use serde_json::{Value, json};
use std::sync::Mutex;

use super::EV_STATUS;
use super::composition::{payload_status, record_composition_with};

/// dsh `unrecorded-session-preset`: an Agent composed from a preset
/// entering `running` records one `agent-preset/selected` for a Session
/// with no recorded preset; a recorded Session, an Agent composed from
/// nothing, and a status other than `running` record nothing.
#[test]
fn record_composition_appends_agent_preset_selected_before_the_first_turn_once() {
    let appended = Mutex::new(Vec::new());
    let state = Mutex::new(None::<Value>);
    let record = |composed: Option<&str>| {
        let recorded = state.lock().expect("state").clone();
        let writes = &appended;
        record_composition_with(
            composed.map(str::to_owned),
            || Ok(recorded),
            |preset| {
                writes.lock().expect("appended").push(preset.to_owned());
                Ok(())
            },
        )
        .expect("the record never fails here")
    };
    // Nothing composed: nothing recorded.
    assert!(!record(None));
    // Unrecorded (null projection): one durable record of the composed
    // preset, which the projection then carries.
    assert!(record(Some("reviewer")));
    assert_eq!(*appended.lock().expect("appended"), vec!["reviewer"]);
    *state.lock().expect("state") = Some(json!("reviewer"));
    // Recorded: a second `running` records nothing more.
    assert!(!record(Some("reviewer")));
    assert_eq!(appended.lock().expect("appended").len(), 1);
    // The status feed: `running` triggers the record; `idle` does not,
    // and a payload without `status` refuses.
    let (session, status) =
        payload_status(br#"{"sessionId":"s1","status":"running"}"#).expect("status payload");
    assert_eq!((session.as_str(), status.as_str()), ("s1", "running"));
    payload_status(br#"{"sessionId":"s1"}"#).expect_err("a status payload requires status");
    let mut out = [0_u8; 16];
    let mut out_len = 0_usize;
    let bare = super::tests::bare_state();
    // SAFETY: the test owns `bare` for the call's duration and the
    // out-buffer is live; the notify-only listener writes `{}`.
    let status = unsafe {
        super::on_event(
            std::ptr::from_ref(&bare).cast_mut().cast(),
            EV_STATUS,
            0,
            br#"{"sessionId":"s1","status":"idle"}"#.as_ptr(),
            br#"{"sessionId":"s1","status":"idle"}"#.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut out_len,
        )
    };
    assert_eq!(status, STATUS_OK);
    assert_eq!(&out[..out_len], b"{}");
    // A bare state composes nothing, and `idle` is not `running`: the
    // status feed records nothing (the one record above is the pure
    // core's, made before the event).
    assert_eq!(appended.lock().expect("appended").len(), 1);
}
