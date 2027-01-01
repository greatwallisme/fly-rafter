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

#[test]
fn select_model_records_and_confirms_the_choice_for_a_resident_child() {
    let (seams, manager) = crate::manager_tests::harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = crate::manager_tests::start(
        &seams,
        &manager,
        &crate::manager_tests::spawn_request("research"),
    );
    let selected = manager
        .select_model(
            &receipt.child_id,
            &serde_json::json!({ "provider": "p2", "model": "m2", "reasoningEffort": "high" }),
            &crate::manager::InterruptAuthority::User,
        )
        .expect("the user selection records");
    assert_eq!(
        selected,
        serde_json::json!({ "provider": "p2", "model": "m2", "reasoningEffort": "high" })
    );
    let options = seams.set_options.lock().expect("set options lock").clone();
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].0, receipt.child_id);
    assert_eq!(options[0].1, selected);
    let appended = seams.appended(&receipt.child_id);
    assert!(
        appended
            .iter()
            .any(|(kind, data)| kind == "model/selection" && data == &selected),
        "the durable selection record lands: {appended:?}"
    );
    // A live ancestor may select; an outsider refuses.
    let ancestor = manager
        .select_model(
            &receipt.child_id,
            &serde_json::json!({ "provider": "p3", "model": "m3" }),
            &crate::manager::InterruptAuthority::Ancestor {
                agent: "parent-1".to_owned(),
            },
        )
        .expect("the live ancestor selects");
    assert_eq!(ancestor["provider"], serde_json::json!("p3"));
    seams
        .live
        .lock()
        .expect("live lock")
        .insert("outsider".to_owned());
    let error = manager
        .select_model(
            &receipt.child_id,
            &serde_json::json!({ "provider": "p3", "model": "m3" }),
            &crate::manager::InterruptAuthority::Ancestor {
                agent: "outsider".to_owned(),
            },
        )
        .expect_err("the outsider refuses");
    assert_eq!(error.code, "UNAUTHORIZED");
    assert_eq!(
        error.message,
        format!(
            "subagent \"{}\" is not a descendant of the selecting agent",
            receipt.child_id
        )
    );
}

#[test]
fn select_model_validates_the_route_and_reports_persistence_failures() {
    let (seams, manager) = crate::manager_tests::harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = crate::manager_tests::start(
        &seams,
        &manager,
        &crate::manager_tests::spawn_request("research"),
    );
    *seams.fail_prepare.lock().expect("fail prepare lock") = Some("unknown model".to_owned());
    let error = manager
        .select_model(
            &receipt.child_id,
            &serde_json::json!({ "provider": "p", "model": "missing" }),
            &crate::manager::InterruptAuthority::User,
        )
        .expect_err("the LLM validation refuses");
    assert_eq!(error.code, "MODEL_UNAVAILABLE");
    assert!(error.message.contains("unknown model"), "{error}");
    // The durable confirmation failure keeps PERSISTENCE_UNCONFIRMED.
    *seams.fail_prepare.lock().expect("fail prepare lock") = None;
    *seams
        .fail_model_selection_append
        .lock()
        .expect("fail model selection append lock") = true;
    let error = manager
        .select_model(
            &receipt.child_id,
            &serde_json::json!({ "provider": "p", "model": "m" }),
            &crate::manager::InterruptAuthority::User,
        )
        .expect_err("the missing record refuses");
    assert_eq!(error.code, "PERSISTENCE_UNCONFIRMED");
}

#[test]
fn list_models_reads_the_llm_catalog_seam() {
    let (seams, manager) = crate::manager_tests::harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    seams
        .model_catalogs
        .lock()
        .expect("model catalogs lock")
        .insert(
            "alpha".to_owned(),
            vec![serde_json::json!({ "id": "a-1", "name": "A One" })],
        );
    let models = manager.list_models("alpha").expect("the catalog lists");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["id"], serde_json::json!("a-1"));
}

#[test]
fn select_model_by_user_checks_the_provider_catalog() {
    let (seams, manager) = crate::manager_tests::harness(Config {
        max_depth: 1,
        max_active: 8,
    });
    let receipt = crate::manager_tests::start(
        &seams,
        &manager,
        &crate::manager_tests::spawn_request("research"),
    );
    seams
        .model_catalogs
        .lock()
        .expect("model catalogs lock")
        .insert(
            "alpha".to_owned(),
            vec![serde_json::json!({ "id": "a-1", "name": "A One" })],
        );
    let runtime = crate::runtime::Runtime::new(
        manager,
        crate::manager::ConfiguredDepth::HostDefault,
        false,
        false,
        crate::model_selection::ModelSelectionSettings::default(),
    );
    let reply = runtime
        .select_model_by_user(&serde_json::json!({
            "childSessionId": receipt.child_id,
            "provider": "alpha",
            "model": "a-1",
        }))
        .expect("the listed model selects");
    assert_eq!(
        reply["selected"],
        serde_json::json!({ "provider": "alpha", "model": "a-1" })
    );
    let error = runtime
        .select_model_by_user(&serde_json::json!({
            "childSessionId": receipt.child_id,
            "provider": "alpha",
            "model": "unlisted",
        }))
        .expect_err("an unlisted model refuses");
    assert_eq!(error.code, "MODEL_UNAVAILABLE");
    assert!(
        error.message.contains("does not list model \"unlisted\""),
        "{error}"
    );
}

/// The tree-work probe follows the dsh `waitForTreeWork` shape: an
/// unsettled failed/idle child is still work until its settlement
/// removes it, and an ordinary member (a resident child) answers false
/// while the root keeps reporting the tree's work.
#[test]
fn tree_work_probe_waits_for_failed_or_unsettled_children_and_ignores_members() {
    let (seams, manager) = harness(Config {
        max_depth: 2,
        max_active: 8,
    });
    parent_fixture(&seams);
    let child = manager
        .start_local(&spawn_request("research"))
        .expect("the child starts");
    // The child is resident and unsettled (its idle status has not been
    // settled yet): the tree still has work to join.
    assert!(
        manager.descendants_progressing("parent-1"),
        "an unsettled local child counts as tree work"
    );
    // An idle failure retains the child until its settlement claims it.
    manager.observe_error(&child.child_id);
    assert!(
        manager.descendants_progressing("parent-1"),
        "a failed idle child awaiting settlement still counts as tree work"
    );
    // The child itself is an ordinary member, not a tree root.
    assert!(
        !manager.descendants_progressing(&child.child_id),
        "an ordinary member answers false like the dsh waitForTreeWork root check"
    );
    // Settling the child removes the residency epoch: the root has no
    // work left.
    manager.settle_child(&child.child_id);
    assert!(
        !manager.descendants_progressing("parent-1"),
        "settled children stop reporting work"
    );
}
