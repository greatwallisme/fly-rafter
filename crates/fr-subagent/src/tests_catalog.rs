//! The parent-owned catalog writers (dsh `2026-11-02-subagent-catalog-names`).

use std::sync::Arc;

use serde_json::{Value, json};

use crate::manager::{Config, Manager, Seams};
use crate::manager_tests::{FakeSeams, harness, spawn_request, start};
use crate::wire;

/// dsh `2026-11-02-subagent-catalog-names`: local creation writes version-3
/// rows whose default names are unique among the creator's children, and a
/// restarted manager (an empty in-flight registry) still reserves past the
/// names the committed catalog already holds.
#[test]
fn catalog_writer_emits_version_three_with_a_sibling_unique_default_name() {
    let config = Config {
        max_depth: 1,
        max_active: 8,
    };
    let (seams, manager) = harness(config);
    let first = start(&seams, &manager, &spawn_request("first"));
    let second = start(&seams, &manager, &spawn_request("second"));
    let rows: Vec<Value> = seams
        .appended("parent-1")
        .into_iter()
        .filter(|(kind, _)| kind == wire::CATALOG_EVENT)
        .map(|(_, row)| row)
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["childId"], json!(first.child_id));
    assert_eq!(rows[0]["version"], json!(3));
    assert_eq!(rows[0]["mode"], json!("continuable"));
    assert_eq!(rows[0]["name"], json!("agent-1"));
    assert_eq!(rows[1]["childId"], json!(second.child_id));
    assert_eq!(rows[1]["version"], json!(3));
    assert_eq!(rows[1]["name"], json!("agent-2"));
    // The committed names drive a fresh registry past the used defaults.
    let restarted = Manager::new(Arc::<FakeSeams>::clone(&seams) as Arc<dyn Seams>, config);
    assert_eq!(
        restarted
            .reserve_child_name("parent-1", None)
            .expect("seeded reservation"),
        "agent-3"
    );
    assert_eq!(
        restarted
            .reserve_child_name("parent-1", None)
            .expect("in-flight reservation"),
        "agent-4"
    );
}
