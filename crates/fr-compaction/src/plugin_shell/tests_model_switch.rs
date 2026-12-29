//! The model-switch destination pressure check (dsh `compactPressure` with
//! `requireBelowThreshold` and the coded `MODEL_SWITCH_COMPACTION_FAILED`
//! refusal).

use dougong_abi::{STATUS_FAILED, STATUS_OK};

use super::EV_PRE_STEP;
use super::tests::{checkpoint_batch, drive, event_types, harness};

const SWITCH: &[u8] = br#"{"sessionId":"s1","messages":[],"turn":1,"step":1,"modelSelection":{"provider":"deepseek","model":"m2"}}"#;

#[test]
fn model_switch_compacts_the_destination_pressure() {
    let (_sessions_root, mut state, host) = harness(
        "model-switch",
        vec![checkpoint_batch("checkpoint body")],
        true,
    );
    let (status, reply) = drive(&mut state, EV_PRE_STEP, SWITCH);
    assert_eq!(status, STATUS_OK, "the destination compaction succeeds");
    assert_eq!(
        reply,
        SWITCH.to_vec(),
        "the untouched chain echoes the payload"
    );
    let types = event_types(&host);
    assert!(types.contains(&"compaction/start".to_owned()), "{types:?}");
    assert!(
        types.contains(&"compaction/summary".to_owned()),
        "{types:?}"
    );
    assert!(types.contains(&"compaction/end".to_owned()), "{types:?}");
    state.join_relay();
}

#[test]
fn model_switch_failure_refuses_with_the_coded_error() {
    let (_sessions_root, mut state, _host) = harness("model-switch-fail", vec![], true);
    let (status, reply) = drive(&mut state, EV_PRE_STEP, SWITCH);
    assert_eq!(
        status, STATUS_FAILED,
        "the failed destination compaction refuses the step"
    );
    let body: serde_json::Value = serde_json::from_slice(&reply).expect("error body");
    assert_eq!(body["code"], "MODEL_SWITCH_COMPACTION_FAILED");
    let message = body["error"].as_str().expect("error text");
    assert!(
        message.starts_with("Cannot switch to deepseek/m2: context compaction failed: "),
        "{message}"
    );
    assert!(
        message.contains("The previous request model is preserved; retry or select a model with a larger context window."),
        "{message}"
    );
    state.join_relay();
}
