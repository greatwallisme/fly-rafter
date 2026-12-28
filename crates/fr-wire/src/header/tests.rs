//! Header codec tests: the `SessionOrigin` values round-trip by name and an
//! unknown value refuses instead of collapsing into `subagent`.

use serde_json::json;

use super::{Origin, SessionHeader};
use crate::ids::SessionId;

fn header(origin: Option<Origin>) -> SessionHeader {
    SessionHeader {
        version: 4,
        id: SessionId::new("s-origin".to_owned()),
        created_at: 1000,
        cwd: Some("/repo".to_owned()),
        parent_session: None,
        is_seeded: false,
        origin,
        delegation_depth: None,
        agent_preset: None,
    }
}

#[test]
fn header_round_trips_side_and_rewind_origins_and_refuses_unknown() {
    for origin in [Origin::Subagent, Origin::Side, Origin::Rewind] {
        let value = serde_json::to_value(header(Some(origin))).expect("serialize header");
        assert_eq!(value["origin"], json!(origin.as_str()));
        let back: SessionHeader = serde_json::from_value(value).expect("deserialize header");
        assert_eq!(back.origin, Some(origin));
        assert_eq!(Origin::from_wire(origin.as_str()), Some(origin));
    }
    // Absent origin: no key on the wire and `None` after decoding.
    let value = serde_json::to_value(header(None)).expect("serialize header");
    assert!(value.get("origin").is_none());
    let back: SessionHeader = serde_json::from_value(value).expect("deserialize header");
    assert_eq!(back.origin, None);
    // An unknown value refuses rather than guessing a classification.
    let mut raw = serde_json::to_value(header(None)).expect("serialize header");
    raw["origin"] = json!("other");
    serde_json::from_value::<SessionHeader>(raw).expect_err("an unknown origin refuses");
    assert_eq!(Origin::from_wire("other"), None);
    // Only `subagent` classifies a subagent child.
    assert!(Origin::Subagent.is_subagent());
    assert!(!Origin::Side.is_subagent());
    assert!(!Origin::Rewind.is_subagent());
}
