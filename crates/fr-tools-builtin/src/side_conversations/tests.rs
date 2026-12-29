use super::{FORKED_RECORD, State};
use serde_json::json;

#[test]
fn side_conversations_fold_own_records_and_ignore_foreign_or_duplicate_ones() {
    let mut state = State::new("src");
    let record = |source: &str, child: &str| {
        json!({
            "type": FORKED_RECORD,
            "ignorable": true,
            "data": { "sourceId": source, "childId": child, "childCreatedAt": 10 },
        })
    };
    assert!(!state.apply(&json!({ "type": "turn/start", "data": {} })));
    assert!(state.apply(&record("src", "child-1")));
    assert!(!state.apply(&record("src", "child-1")), "duplicate ignored");
    assert!(
        !state.apply(&record("other", "child-2")),
        "foreign source ignored"
    );
    assert!(state.apply(&record("src", "child-2")));
    assert_eq!(state.view(), json!(["child-1", "child-2"]));
    let round_trip: State =
        serde_json::from_value(serde_json::to_value(&state).expect("state json"))
            .expect("state round trip");
    assert_eq!(round_trip, state);
    assert_eq!(
        serde_json::to_value(&state).expect("state json")["self"],
        json!("src")
    );
}
