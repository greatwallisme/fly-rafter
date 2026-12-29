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

/// The descriptor declares the two completion-notice events, the
/// session-mirror events, and the disposal edge with their dispatch ids
/// (the fr-agent-loop listen-map judgment), and the event ids stay
/// paired with the on-event dispatch constants.
#[test]
fn descriptor_declares_the_notice_events() {
    let parsed: serde_json::Value =
        serde_json::from_str(super::DESCRIPTOR).expect("descriptor json");
    assert_eq!(
        parsed["listen"],
        serde_json::json!({
            "job/settled": 1,
            "agent/inbox/claimed": 2,
            "session/event-projection": 3,
            "session/created": 4,
            "session/disposed": 6,
        })
    );
    assert_eq!(super::EV_JOB_SETTLED, 1);
    assert_eq!(super::EV_INBOX_CLAIMED, 2);
    assert_eq!(super::EV_SESSION_EVENT, 3);
    assert_eq!(super::EV_SESSION_CREATED, 4);
    assert_eq!(super::EVENT_JOB_SETTLED, "job/settled");
    assert_eq!(super::EVENT_INBOX_CLAIMED, "agent/inbox/claimed");
    assert_eq!(
        super::EVENT_SESSION_EVENT,
        fr_wire::services::events::EVENT_SESSION
    );
    // The provided-service face: the skill pre-step seam is the
    // sixth provide row (the 16f batch-2 service band).
    assert_eq!(
        parsed["provide"],
        serde_json::json!([
            "builtin-tools",
            "fs",
            "user-questions",
            "plan-mode",
            "goals",
            "session-query",
            "skills"
        ])
    );
    // The consumed-service face: the projection-cache push/seed face
    // rides a declared inject (an undeclared require is rejected by
    // the kernel's grant gate, which silently starved the producer
    // side of the projection cache).
    assert_eq!(
        parsed["inject"],
        serde_json::json!([
            "tools",
            "shell",
            "jobs",
            "sandbox-policy",
            "approval",
            "session-persistence",
            "system-prompt",
            "subprocess",
            "attachments",
            "llm",
            "session-projections",
            "session-projection-cache",
            "storage-domain",
            "terminals",
            "working-directory"
        ])
    );
}
