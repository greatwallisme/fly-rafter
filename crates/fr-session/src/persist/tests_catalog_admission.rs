//! Native V4 stored admission of `subagent/catalog` rows (dsh
//! `nativeCatalogFact`, 0.4): named version-3 rows, malformed rows, repeated
//! sibling names, and historical rows.

use serde_json::{Value, json};

use super::v4_checks::restore_released_v4_artifact;
use crate::vocabulary::EventVocabulary;

fn vocabulary() -> EventVocabulary {
    let mut vocabulary = EventVocabulary::core();
    vocabulary
        .declare(&["subagent/catalog".to_owned()])
        .expect("declare the catalog type");
    vocabulary
}

fn row(seq: u64, data: &Value) -> Value {
    json!({"type": "subagent/catalog", "seq": seq, "time": 1_000, "data": data})
}

fn header() -> Value {
    json!({
        "version": 4, "id": "s-catalog", "createdAt": 1, "cwd": "/repo",
        "isSeeded": false, "delegationDepth": 0
    })
}

/// dsh `nativeCatalogFact` (0.4): a version-3 catalog row (named child)
/// admits under native V4, a malformed one refuses with the catalog-fact
/// text, a repeated sibling name refuses, and historical rows stay
/// readable.
#[test]
fn native_catalog_facts_accept_named_v3_rows_and_refuse_bad_ones() {
    let vocabulary = vocabulary();
    let header = header();
    let named = json!({
        "version": 3, "childId": "c1", "childCreatedAt": 1, "mode": "continuable",
        "label": "worker", "name": "agent-1"
    });
    restore_released_v4_artifact(&header, 0, &[row(0, &named)], &vocabulary)
        .expect("a named v3 row admits");
    let external = json!({
        "version": 3, "childId": "e1", "childCreatedAt": 1, "mode": "external", "name": "scout"
    });
    restore_released_v4_artifact(&header, 0, &[row(0, &external)], &vocabulary)
        .expect("a named external v3 row admits");
    let legacy = json!({"version": 2, "childId": "x", "childCreatedAt": 1, "mode": "external"});
    restore_released_v4_artifact(&header, 0, &[row(0, &legacy)], &vocabulary)
        .expect("a historical v2 row admits unnamed");
    let refusals: Vec<(Value, &str)> = vec![
        (
            json!({"version": 3, "childId": "c", "childCreatedAt": 1, "mode": "one-shot", "name": "agent-1"}),
            "v3 has no one-shot mode",
        ),
        (
            json!({"version": 3, "childId": "c", "childCreatedAt": 1, "mode": "continuable", "label": "l", "name": "Lead"}),
            "the name grammar",
        ),
        (
            json!({"version": 3, "childId": "c", "childCreatedAt": 1, "mode": "continuable", "label": "l", "name": "lead"}),
            "the reserved root name",
        ),
        (
            json!({"version": 3, "childId": "c", "childCreatedAt": 1, "mode": "continuable", "name": "agent-1"}),
            "a continuable row requires its label",
        ),
        (
            json!({"version": 3, "childId": "c", "childCreatedAt": 1, "mode": "continuable", "label": "l"}),
            "a v3 row requires its name",
        ),
    ];
    for (bad, why) in refusals {
        let error =
            restore_released_v4_artifact(&header, 0, &[row(0, &bad)], &vocabulary).expect_err(why);
        assert!(
            error
                .message()
                .contains("requires a supported versioned catalog fact"),
            "{why}: {}",
            error.message()
        );
    }
    // Sibling names are unique: a repeated name refuses.
    let sibling = json!({
        "version": 3, "childId": "c2", "childCreatedAt": 2, "mode": "continuable",
        "label": "w", "name": "agent-1"
    });
    let error =
        restore_released_v4_artifact(&header, 0, &[row(0, &named), row(1, &sibling)], &vocabulary)
            .expect_err("a duplicate sibling name refuses");
    assert!(
        error
            .message()
            .contains("duplicate catalog child name agent-1"),
        "{}",
        error.message()
    );
}
