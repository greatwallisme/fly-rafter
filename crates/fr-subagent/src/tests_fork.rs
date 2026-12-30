// Rust guideline compliant 2026-12-30
//! The 0.4 fork-step tests (dsh `forkPoint` + the fork child's inbox clear).

use crate::manager::{Config, StartRequest};
use crate::manager_tests::{harness, parent_live_and_dir, spawn_request};
use serde_json::json;

#[test]
fn fork_seeds_the_completed_turn_prefix_and_stamps_depth() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_live_and_dir(&seams);
    let prefix = vec![
        json!({ "type": "turn/start", "seq": 0 }),
        json!({ "type": "assistant/message", "seq": 1, "data": { "message": { "content": [
            { "type": "text", "text": "earlier work" }
        ] } } }),
        json!({ "type": "turn/end", "seq": 2, "data": { "reason": { "kind": "completed" } } }),
        json!({ "type": "user/message", "seq": 3 }),
    ];
    seams.script("parent-1", json!({ "delegationDepth": 0 }), 0, prefix);
    let request = StartRequest {
        provider: "fork".to_owned(),
        ..spawn_request("continuation")
    };
    let receipt = manager.start_local(&request).expect("the fork starts");

    let create = {
        let creates = seams.creates.lock().expect("creates lock");
        creates
            .iter()
            .find(|create| create.session_id == receipt.child_id)
            .cloned()
            .expect("the fork create")
    };
    // The 0.4 fork point inherits every event recorded at delegation
    // when no step is in progress (the trailing queued input stays in
    // the inherited log; the child's inbox is cleared after creation).
    let seed = create.seed.as_ref().expect("the fork seed");
    assert_eq!(seed.len(), 4, "{seed:?}");
    assert_eq!(
        seed.last().expect("the seed tail")["type"],
        json!("user/message")
    );
    assert_eq!(create.inherited_event_count, 4);
    assert_eq!(create.meta["parentSession"], json!("parent-1"));
    assert_eq!(create.meta["isSeeded"], json!(true));
    assert_eq!(create.meta["origin"], json!("subagent"));
    assert_eq!(create.meta["delegationDepth"], json!(1));
}

#[test]
fn fork_with_no_completed_turn_starts_empty() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_live_and_dir(&seams);
    seams.script(
        "parent-1",
        json!({ "delegationDepth": 0 }),
        0,
        vec![json!({ "type": "turn/start", "seq": 0 })],
    );
    let request = StartRequest {
        provider: "fork".to_owned(),
        ..spawn_request("fresh")
    };
    let receipt = manager.start_local(&request).expect("the fork starts");

    let create = {
        let creates = seams.creates.lock().expect("creates lock");
        creates
            .iter()
            .find(|create| create.session_id == receipt.child_id)
            .cloned()
            .expect("the fork create")
    };
    // The parent is inside its first turn before any step boundary: the
    // inherited log keeps the turn/start (which locks the child's preset).
    let seed = create.seed.as_ref().expect("the open turn is inherited");
    assert_eq!(seed.len(), 1, "{seed:?}");
    assert_eq!(seed[0]["type"], json!("turn/start"));
    assert_eq!(create.inherited_event_count, 1);
    assert_eq!(create.meta["isSeeded"], json!(true));
}

#[test]
fn the_fork_point_excludes_the_step_in_progress() {
    let events = vec![
        json!({ "type": "turn/start", "seq": 0 }),
        json!({ "type": "assistant/message", "seq": 1 }),
        json!({ "type": "step/start", "seq": 2 }),
        json!({ "type": "tool/call", "seq": 3 }),
        json!({ "type": "step/end", "seq": 4 }),
        json!({ "type": "assistant/message", "seq": 5 }),
        json!({ "type": "step/start", "seq": 6 }),
        json!({ "type": "assistant/message", "seq": 7 }),
    ];
    let seed = crate::plugin_shell::providers::fork_point(&events).expect("the open step prefix");
    assert_eq!(seed.len(), 6, "{seed:?}");
    assert_eq!(seed.last().expect("tail")["seq"], json!(5));
    // A closed turn and a completed last step inherit the whole log.
    let closed = vec![
        json!({ "type": "turn/start", "seq": 0 }),
        json!({ "type": "step/start", "seq": 1 }),
        json!({ "type": "step/end", "seq": 2 }),
    ];
    assert_eq!(
        crate::plugin_shell::providers::fork_point(&closed)
            .expect("the whole closed log")
            .len(),
        3
    );
    assert!(crate::plugin_shell::providers::fork_point(&[]).is_none());
}
