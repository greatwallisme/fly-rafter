// Rust guideline compliant 2026-12-31
//! Domain-level tests: the turn projection fold, the strict stored shapes,
//! the kebab-key config resolution, and the verbatim continuation constants.

use crate::domain::{
    Config, LatestTurn, Policy, ReportItem, ReportStatus, RunReport, RunningMarker, TurnState,
    UNFLUSHED_CODE, apply_turn_event, fold_turn_events, was_interrupted,
};
use serde_json::{Value, json};

#[expect(
    clippy::needless_pass_by_value,
    reason = "the event helper takes owned JSON values at the call sites"
)]
fn event(kind: &str, data: Value) -> Value {
    json!({ "type": kind, "seq": 0, "time": 0, "data": data })
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one table-driven scenario covers every turn-end classification arm"
)]
fn turn_projection_classifies_interrupted_turns_and_keeps_title() {
    let cases = [
        (vec![event("turn/start", json!({"turn": 1}))], true),
        (
            vec![
                event("turn/start", json!({"turn": 1})),
                event(
                    "turn/end",
                    json!({"turn": 1, "reason": {"kind": "interrupted"}}),
                ),
            ],
            true,
        ),
        (
            vec![
                event("turn/start", json!({"turn": 1})),
                event(
                    "turn/end",
                    json!({"turn": 1, "reason": {"kind": "aborted", "reason": {"kind": "disposed"}}}),
                ),
            ],
            true,
        ),
        (
            vec![
                event("turn/start", json!({"turn": 1})),
                event(
                    "turn/end",
                    json!({"turn": 1, "reason": {"kind": "completed"}}),
                ),
            ],
            false,
        ),
        (
            vec![
                event("turn/start", json!({"turn": 1})),
                event(
                    "turn/end",
                    json!({"turn": 1, "reason": {"kind": "error", "error": {"message": "boom"}}}),
                ),
            ],
            false,
        ),
        (
            vec![
                event("turn/start", json!({"turn": 1})),
                event(
                    "turn/end",
                    json!({"turn": 1, "reason": {"kind": "blocked"}}),
                ),
            ],
            false,
        ),
        (
            vec![
                event("turn/start", json!({"turn": 1})),
                event(
                    "turn/end",
                    json!({"turn": 1, "reason": {"kind": "aborted", "reason": {"kind": "user"}}}),
                ),
            ],
            false,
        ),
        (vec![], false),
    ];
    for (events, interrupted) in cases {
        let state = fold_turn_events(TurnState::none(), &events);
        assert_eq!(was_interrupted(&state), interrupted, "{events:?}");
    }
    let open = fold_turn_events(
        TurnState::none(),
        &[event("turn/start", json!({"turn": 1}))],
    );
    let unchanged = apply_turn_event(open.clone(), &event("user/message", json!({})));
    assert_eq!(unchanged, open);
    let titled = apply_turn_event(
        open,
        &event(
            "session/title",
            json!({"title": "Alpha", "messageSeqs": []}),
        ),
    );
    assert_eq!(
        titled,
        TurnState {
            latest_turn: LatestTurn::Open,
            title: Some("Alpha".to_owned()),
        }
    );
    let same = apply_turn_event(
        titled.clone(),
        &event(
            "session/title",
            json!({"title": "Alpha", "messageSeqs": []}),
        ),
    );
    assert_eq!(same, titled);
    let ended = apply_turn_event(
        titled,
        &event("turn/end", json!({"reason": {"kind": "completed"}})),
    );
    assert_eq!(ended.latest_turn, LatestTurn::Ended);
    assert_eq!(ended.title.as_deref(), Some("Alpha"));
    assert_eq!(
        ended.to_value(),
        json!({"latestTurn": "ended", "title": "Alpha"})
    );
    assert_eq!(
        TurnState::none().to_value(),
        json!({"latestTurn": "none", "title": null})
    );
    assert_eq!(TurnState::from_value(&ended.to_value()), Some(ended));
}

#[test]
fn marker_and_report_shapes_validate_strictly_and_config_uses_kebab_keys() {
    let marker = RunningMarker {
        title: Some("T".to_owned()),
        awaiting_decision: true,
    };
    assert_eq!(
        marker.to_value(),
        json!({"title": "T", "awaitingDecision": true})
    );
    assert_eq!(
        RunningMarker::from_value(&marker.to_value()).expect("valid"),
        marker
    );
    for bad in [
        json!([]),
        json!({"title": 1}),
        json!({"awaitingDecision": false}),
        json!({"extra": true}),
    ] {
        let _ = RunningMarker::from_value(&bad).expect_err("invalid marker");
    }
    let report = RunReport {
        started_at: 42,
        items: vec![ReportItem {
            session_id: "s1".to_owned(),
            title: None,
            status: ReportStatus::Resumed,
            error: None,
            error_code: Some(UNFLUSHED_CODE.to_owned()),
        }],
    };
    assert_eq!(
        RunReport::from_value(&report.to_value()).expect("valid"),
        report
    );
    let _ = RunReport::from_value(&json!({"startedAt": 1, "items": [], "x": 1}));
    let _ = RunReport::from_value(&json!({
        "startedAt": 1,
        "items": [{"sessionId": "s", "status": "queued"}],
    }))
    .expect_err("queued report status is rejected");
    let config = Config::from_value(&json!({
        "policy": "off",
        "unsettled-policy": "resume",
        "settle-ms": 5,
        "concurrency": 3,
        "selection-limit": 0,
    }))
    .expect("config");
    assert_eq!(config.policy, Policy::Off);
    assert_eq!(config.unsettled_policy, Policy::Resume);
    assert_eq!(config.settle_ms, 5);
    assert_eq!(config.concurrency, 3);
    assert_eq!(config.selection_limit, 0);
    let defaults = Config::from_value(&Value::Null).expect("defaults");
    assert_eq!(defaults.policy, Policy::Resume);
    assert_eq!(defaults.unsettled_policy, Policy::Ask);
    assert_eq!(defaults.settle_ms, 60_000);
    assert_eq!(defaults.concurrency, 2);
    assert_eq!(defaults.selection_limit, 10);
    for bad in [
        json!({"policy": "never"}),
        json!({"concurrency": 0}),
        json!({"settle-ms": -1}),
        json!({"selection-limit": 1.5}),
        json!({"unknown": true}),
    ] {
        let _ = Config::from_value(&bad).expect_err("invalid config");
    }
}

#[test]
fn continuation_text_and_unflushed_code_match_dsh() {
    assert_eq!(
        crate::domain::CONTINUATION_TEXT,
        "The Harness was restarted while you were working in this session. The user wants you to continue the previous work. Review the conversation, check the outcome of any interrupted tool calls before repeating them, and continue from where you stopped. Subagents that were running were interrupted too and will not reply on their own; continue them or delegate again if you still need their results."
    );
    assert_eq!(UNFLUSHED_CODE, "SESSION_AUTO_RESUME_UNFLUSHED");
    let message = crate::driver::continuation_message("m1");
    assert_eq!(message["role"], "user");
    assert_eq!(message["id"], "m1");
    assert_eq!(message["source"], json!({"kind": "session-auto-resume"}));
    assert_eq!(
        message["content"],
        json!([{"type": "text", "text": crate::domain::CONTINUATION_TEXT}])
    );
}
