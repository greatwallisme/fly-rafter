//! Descriptor pins split out of the main plugin-shell test module.

/// The descriptor must carry the disposal crossing: a listen map without
/// it means the host never routes the edge and the reclamation above can
/// never run.
#[test]
fn the_descriptor_listens_to_the_disposal_edge() {
    let parsed: serde_json::Value =
        serde_json::from_str(super::DESCRIPTOR).expect("descriptor json");
    assert_eq!(
        parsed["listen"]["session/disposed"],
        serde_json::json!(super::EV_SESSION_DISPOSED),
        "the disposal edge is declared with its dispatch id"
    );
    assert_eq!(super::EV_SESSION_DISPOSED, 6);
}
