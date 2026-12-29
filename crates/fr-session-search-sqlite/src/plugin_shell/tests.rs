use super::*;

#[test]
fn descriptor_provides_session_search_and_injects_persistence() {
    let descriptor: Value = serde_json::from_str(DESCRIPTOR).expect("descriptor JSON");
    assert_eq!(descriptor["name"], PLUGIN_NAME);
    assert_eq!(descriptor["provide"], json!(["session-search"]));
    assert_eq!(descriptor["inject"], json!(["session-persistence"]));
    assert_eq!(
        descriptor["listen"],
        json!({ "session/created": 1, "session/event": 2, "session/disposed": 3 })
    );
}
