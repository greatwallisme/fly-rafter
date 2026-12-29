//! The subagent tree root and child-route inheritance (dsh `rootOf` and
//! `resolveChildAgentOptions`).

use serde_json::json;

use crate::manager::Config;
use crate::manager_tests::{harness, spawn_request, start};

#[test]
fn root_of_resolves_resident_children_and_refuses_delegated_orphans() {
    let (seams, manager) = harness(Config {
        max_depth: 2,
        max_active: 8,
    });
    let child = start(&seams, &manager, &spawn_request("child")).child_id;
    // The live top-level parent is its own root.
    assert_eq!(manager.root_of("parent-1").expect("root"), "parent-1");
    // A resident child resolves to its activation's root.
    assert_eq!(manager.root_of(&child).expect("root"), "parent-1");
    // A delegated session without an active runtime owner refuses.
    seams.script(
        "orphan",
        json!({ "origin": "subagent", "parentSession": "parent-1" }),
        0,
        Vec::new(),
    );
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("orphan".to_owned());
    let error = manager.root_of("orphan").expect_err("orphan refuses");
    assert_eq!(error.code, "UNAUTHORIZED");
    assert_eq!(error.message, "agent has no active runtime owner");
    // A non-live caller refuses with the exact-live-caller message.
    let error = manager.root_of("ghost").expect_err("ghost refuses");
    assert_eq!(error.code, "UNAUTHORIZED");
    assert_eq!(
        error.message,
        "subagent tree access requires the exact live caller"
    );
    // A live top-level session with no delegation header is its own root.
    seams.script("top", json!({ "delegationDepth": 0 }), 0, Vec::new());
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("top".to_owned());
    assert_eq!(manager.root_of("top").expect("root"), "top");
    // A resident child whose root is no longer live has no active runtime
    // owner (dsh `ctx.agents.get(root.id) === root`).
    seams.live.lock().expect("live lock").remove("parent-1");
    let error = manager.root_of(&child).expect_err("dead root refuses");
    assert_eq!(error.code, "UNAUTHORIZED");
    assert_eq!(error.message, "agent has no active runtime owner");
}

#[test]
fn parent_route_reads_the_model_selection_and_max_tokens() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    seams.script_model_selection(
        "parent-1",
        json!({
            "lastUsed": { "provider": "p1", "model": "m1", "reasoningEffort": "high" },
            "pending": { "provider": "p2", "model": "m2" },
        }),
    );
    seams.script_max_tokens("parent-1", 4096);
    let receipt = start(&seams, &manager, &spawn_request("child"));
    let route = {
        let creates = seams.creates.lock().expect("creates lock");
        creates
            .iter()
            .find(|create| create.session_id == receipt.child_id)
            .expect("created")
            .route
            .clone()
    };
    assert_eq!(route.provider.as_deref(), Some("p2"));
    assert_eq!(route.model.as_deref(), Some("m2"));
    assert_eq!(route.reasoning_effort, None);
    assert_eq!(route.max_tokens, Some(4096));
    // Without a pending pick the last logged route is used.
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    seams.script_model_selection(
        "parent-1",
        json!({
            "lastUsed": { "provider": "p1", "model": "m1", "reasoningEffort": "low" },
            "pending": null,
        }),
    );
    let receipt = start(&seams, &manager, &spawn_request("child"));
    let route = {
        let creates = seams.creates.lock().expect("creates lock");
        creates
            .iter()
            .find(|create| create.session_id == receipt.child_id)
            .expect("created")
            .route
            .clone()
    };
    assert_eq!(route.provider.as_deref(), Some("p1"));
    assert_eq!(route.model.as_deref(), Some("m1"));
    assert_eq!(route.reasoning_effort, Some(json!("low")));
    assert_eq!(route.max_tokens, None);
}
