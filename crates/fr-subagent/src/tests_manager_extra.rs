//! Manager seam tests moved out of `manager_tests.rs` (the size ratchet).

use serde_json::json;

use crate::manager::{Config, Seams};
use crate::manager_tests::{harness, parent_fixture, spawn_request, start};
use crate::wire;

#[test]
fn observe_from_refuses_a_start_beyond_the_log() {
    let (seams, _manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    parent_fixture(&seams);
    let error = seams
        .observe_from("parent-1", 1)
        .expect_err("a start beyond the log refuses");
    assert!(error.contains("is outside the log"), "{error}");
}

#[test]
#[rustfmt::skip]
fn send_message_follow_up_queues_instead_of_steering() {
    let (seams, manager) = harness(Config { max_depth: 1, max_active: 8 });
    let child = start(&seams, &manager, &spawn_request("research")).child_id;
    let content = [json!({"type":"text","text":"later"})];
    manager.send_message_with_delivery("parent-1", &child, &content, crate::manager::Delivery::Queue).expect("queues");
    let followups = seams.followups.lock().expect("lock");
    assert_eq!(followups[&child].len(), 2, "initial plus queued follow-up");
    assert!(followups[&child].iter().any(|m| m["content"].as_array().is_some_and(|b| b.iter().any(|b| b["text"] == "later"))));
    drop(followups);
    assert!(!seams.steers.lock().expect("lock").contains_key(&child));
}
#[test] #[rustfmt::skip]
fn parent_follow_up_failure_keeps_the_seam_detail() {
    let (seams, manager) = harness(Config { max_depth: 1, max_active: 8 }); let child = start(&seams, &manager, &spawn_request("research")).child_id; *seams.fail_followup.lock().expect("lock") = true;
    let error = manager.send_message_with_delivery(&child, "parent-1", &[json!({"type":"text","text":"later"})], crate::manager::Delivery::Queue).expect_err("refused");
    assert_eq!(error.code, "PARENT_UNAVAILABLE"); assert!(error.message.contains("scripted followup failure"), "{error}");
}

#[test]
fn list_children_bounds_the_catalog_cache() {
    let (seams, manager) = harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    for index in 0..=crate::manager::CATALOG_CACHE_CAP {
        let id = format!("parent-{index}");
        seams.script(
            &id,
            json!({ "delegationDepth": 0 }),
            0,
            vec![json!({
                "type": wire::CATALOG_EVENT,
                "seq": 0,
                "data": crate::catalog::local_row(
                    &format!("child-{index}"),
                    u64::try_from(index).expect("fixture index fits u64"),
                    "row",
                    &format!("agent-{index}"),
                ),
            })],
        );
        manager
            .list_children(&id)
            .expect("the catalog read succeeds");
    }
    seams
        .observe_starts
        .lock()
        .expect("observe starts lock")
        .clear();
    let oldest = "parent-0".to_owned();
    let newest = format!("parent-{}", crate::manager::CATALOG_CACHE_CAP);
    manager
        .list_children(&oldest)
        .expect("the evicted catalog re-reads");
    manager
        .list_children(&newest)
        .expect("the cached catalog reads");
    let starts: Vec<(String, u64)> = seams
        .observe_starts
        .lock()
        .expect("observe starts lock")
        .clone();
    assert_eq!(
        starts,
        vec![(oldest, 0), (newest, 1)],
        "the oldest entry is evicted and the newest still advances from its tail"
    );
}

#[test]
fn the_name_path_helpers_match_the_dsh_shapes() {
    assert_eq!(crate::names::join_path("", "reviewer"), "reviewer");
    assert_eq!(
        crate::names::join_path("reviewer", "checker"),
        "reviewer/checker"
    );
    assert_eq!(crate::names::address(Some(""), "root-1"), "lead");
    assert_eq!(
        crate::names::address(Some("reviewer/checker"), "c1"),
        "reviewer/checker"
    );
    assert_eq!(crate::names::address(None, "c1"), "c1");
    assert_eq!(crate::names::parent_agent_path("reviewer"), Some(""));
    assert_eq!(
        crate::names::parent_agent_path("reviewer/checker"),
        Some("reviewer")
    );
    assert_eq!(crate::names::parent_agent_path("a/b/c"), Some("a/b"));
}
