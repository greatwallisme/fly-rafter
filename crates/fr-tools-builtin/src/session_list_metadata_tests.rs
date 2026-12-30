// Rust guideline compliant 2026-12-30
//! Tests for the `sessionListMetadata` projection fold.
use crate::session_list_metadata::{SessionListMetadata, fold_request, state_value};
use serde_json::json;

#[test]
fn the_fold_starts_blank_and_clears_on_the_first_turn() {
    assert_eq!(
        state_value(&SessionListMetadata::default()),
        json!({
            "blank": true,
            "lastPromptAt": null,
        })
    );
    let state = fold_request(&json!({
        "events": [
            { "type": "user/message", "time": 10, "data": { "source": { "kind": "user" } } },
            { "type": "turn/start", "time": 20, "data": {} },
        ],
    }));
    assert_eq!(
        state,
        SessionListMetadata {
            blank: false,
            last_prompt_at: Some(10)
        }
    );
}

#[test]
fn only_human_prompts_move_the_recency() {
    let state = fold_request(&json!({
        "seed": { "blank": false, "lastPromptAt": 100 },
        "events": [
            { "type": "user/message", "time": 200, "data": { "source": { "kind": "agent-message" } } },
            { "type": "assistant/message", "time": 300, "data": {} },
        ],
    }));
    assert_eq!(
        state,
        SessionListMetadata {
            blank: false,
            last_prompt_at: Some(100)
        }
    );
    let moved = fold_request(&json!({
        "seed": { "blank": false, "lastPromptAt": 100 },
        "events": [
            { "type": "user/message", "time": 400, "data": { "source": { "kind": "user" } } },
        ],
    }));
    assert_eq!(moved.last_prompt_at, Some(400));
}

#[test]
fn a_malformed_seed_falls_back_to_the_initial_state() {
    let state = fold_request(&json!({ "seed": "not-an-object", "events": [] }));
    assert_eq!(state, SessionListMetadata::default());
}

#[test]
fn the_registration_payload_names_the_fold_and_view_endpoints() {
    let payload = crate::session_list_metadata::registration_payload();
    assert_eq!(payload["key"], serde_json::json!("sessionListMetadata"));
    assert_eq!(payload["stateVersion"], serde_json::json!(1));
    assert_eq!(payload["fold"]["method"], serde_json::json!(932));
    assert_eq!(payload["view"]["method"], serde_json::json!(933));
    assert_eq!(
        payload["eventTypes"],
        serde_json::json!(["turn/start", "user/message"])
    );
    assert_eq!(
        payload["dataFields"],
        serde_json::json!({
            "turn/start": [],
            "user/message": ["source"],
        })
    );
}
