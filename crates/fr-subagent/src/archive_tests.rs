// Rust guideline compliant 2026-12-31
//! Archive admission tests for the subagent family.

use serde_json::json;

use crate::manager::{Config, Manager};
use crate::manager_tests::{FakeSeams, harness, parent_fixture, spawn_request, start};

fn live(
    seams: &FakeSeams,
    id: &str,
    header: serde_json::Value,
    inherited: u64,
    status: &'static str,
) {
    seams.script(id, header, inherited, Vec::new());
    seams.live.lock().expect("live lock").insert(id.to_owned());
    seams.set_status(id, status);
}

fn manager_with_parent() -> (std::sync::Arc<FakeSeams>, Manager) {
    let (seams, manager) = harness(Config {
        max_depth: 2,
        max_active: 8,
    });
    parent_fixture(&seams);
    (seams, manager)
}

#[test]
fn archive_activity_reports_running_descendants_with_own_labels() {
    let (seams, manager) = manager_with_parent();
    live(
        &seams,
        "child-a",
        json!({"delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1"}),
        0,
        "running",
    );
    seams.set_projection(
        "child-a",
        "subagent",
        json!({"mode": "continuable", "label": "reviewer", "seq": 5}),
    );
    live(
        &seams,
        "child-b",
        json!({"delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1"}),
        3,
        "running",
    );
    seams.set_projection(
        "child-b",
        "subagent",
        json!({"mode": "continuable", "label": "ancestor", "seq": 1}),
    );
    live(
        &seams,
        "child-c",
        json!({"delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1"}),
        0,
        "running",
    );
    live(
        &seams,
        "idle-child",
        json!({"delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1"}),
        0,
        "idle",
    );
    live(
        &seams,
        "fork",
        json!({"delegationDepth": 0, "parentSession": "parent-1"}),
        0,
        "running",
    );

    assert_eq!(
        manager.archive_activity("parent-1"),
        vec![json!({
            "kind": "subagent",
            "items": [
                { "id": "child-a", "label": "reviewer" },
                { "id": "child-b" },
                { "id": "child-c" },
            ],
        })],
        "own labels appear, inherited/invalid descriptors fall back to the id, forks stay out"
    );
    assert_eq!(
        manager.archive_activity("fork"),
        Vec::<serde_json::Value>::new()
    );
    assert_eq!(
        manager.archive_activity("cold-or-unknown"),
        Vec::<serde_json::Value>::new()
    );
}

#[test]
fn archive_stop_cancels_unmanaged_descendants_and_disposes_resident_children() {
    let (seams, manager) = manager_with_parent();
    let resident = start(&seams, &manager, &spawn_request("worker"));
    seams.set_status(&resident.child_id, "running");
    live(
        &seams,
        "orphan",
        json!({"delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1"}),
        0,
        "running",
    );
    live(
        &seams,
        "idle-orphan",
        json!({"delegationDepth": 1, "origin": "subagent", "parentSession": "parent-1"}),
        0,
        "idle",
    );

    manager
        .archive_stop(&["parent-1".to_owned()])
        .expect("stop succeeds");

    let cancels = seams.cancels();
    assert!(
        cancels.contains(&("orphan".to_owned(), json!({ "kind": "parent" }), false)),
        "an unmanaged running descendant is cancelled as its parent without keeping the inbox: {cancels:?}"
    );
    assert!(
        !cancels.iter().any(|(id, _, _)| id == "idle-orphan"),
        "an idle descendant is left alone"
    );
    assert!(
        cancels.contains(&(resident.child_id.clone(), json!({ "kind": "parent" }), true)),
        "the resident child is cancelled by its disposal"
    );
    assert!(
        seams.disposes().contains(&resident.child_id),
        "the resident managed activation is disposed"
    );
}

#[test]
fn archive_pre_step_rejects_steps_beneath_archived_ancestors() {
    let (seams, manager) = manager_with_parent();
    live(
        &seams,
        "child",
        json!({"origin": "subagent", "parentSession": "offline-parent"}),
        0,
        "idle",
    );
    live(
        &seams,
        "fork",
        json!({"parentSession": "offline-parent"}),
        0,
        "idle",
    );
    live(
        &seams,
        "loop-a",
        json!({"origin": "subagent", "parentSession": "loop-b"}),
        0,
        "idle",
    );
    live(
        &seams,
        "loop-b",
        json!({"origin": "subagent", "parentSession": "loop-a"}),
        0,
        "idle",
    );
    seams
        .archived
        .lock()
        .expect("archived lock")
        .extend(["offline-parent".to_owned(), "loop-b".to_owned()]);

    assert!(manager.archive_pre_step_rejects("child"));
    assert!(!manager.archive_pre_step_rejects("fork"));
    assert!(
        manager.archive_pre_step_rejects("loop-a"),
        "a cyclic lineage terminates and finds the archived ancestor"
    );
    assert!(!manager.archive_pre_step_rejects("parent-1"));

    seams.archived.lock().expect("archived lock").clear();
    assert!(!manager.archive_pre_step_rejects("child"));
    assert!(!manager.archive_pre_step_rejects("fork"));
}
