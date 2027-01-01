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

/// The web runtime announces its provider registration through the dsh
/// `web/providers-changed` notification (payload-free args array).
#[test]
fn setup_announces_the_web_providers_change() {
    struct EmitLog {
        events: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
    }
    unsafe extern "C" fn recording_emit(
        host: *mut std::ffi::c_void,
        event: *const u8,
        event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the handle is the leaked EmitLog the test owns.
        let log = unsafe { &*host.cast::<EmitLog>() };
        // SAFETY: the host contract keeps both byte ranges readable.
        let event = unsafe { fr_host_link::read_host_slice(event, event_len) };
        // SAFETY: the host contract keeps both byte ranges readable.
        let payload = unsafe { fr_host_link::read_host_slice(payload, payload_len) };
        let event = String::from_utf8_lossy(event).into_owned();
        let payload: serde_json::Value =
            serde_json::from_slice(payload).unwrap_or(serde_json::Value::Null);
        log.events.lock().expect("emits").push((event, payload));
        dougong_abi::STATUS_OK
    }
    let log: &'static EmitLog = Box::leak(Box::new(EmitLog {
        events: std::sync::Mutex::new(Vec::new()),
    }));
    let exports = dougong_abi::HostExports {
        host_handle: std::ptr::from_ref(log)
            .cast::<std::ffi::c_void>()
            .cast_mut(),
        emit: recording_emit,
        ..fr_wire::vtable::inert_host_exports()
    };
    super::emit_web_providers_changed(&fr_host_link::HostLink::new(exports));
    let events = log.events.lock().expect("emits").clone();
    let web = events
        .iter()
        .find(|(event, _)| event == "web/providers-changed")
        .expect("web/providers-changed emitted");
    assert_eq!(web.1, serde_json::json!({ "args": [] }));
}
