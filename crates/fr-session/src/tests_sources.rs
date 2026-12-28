//! New user-message producer sources (dsh `2026-11-09-sdk-prompt-time-zone`,
//! `2026-11-24-session-auto-resume-source`, `2026-11-24-todo-reminder-source`,
//! `2026-11-25-latest-reminder-source`) decode and re-encode verbatim and stay
//! user input in derived model history; their producers belong to later
//! phases, so this pins the read side only.

use crate::Session;
use fr_wire::event::{AppendOp, SessionEvent, SessionHeader, SurfaceOp};
use fr_wire::ids::SessionId;
use fr_wire::message::Message;
use serde_json::{Value, json};

fn user_event(seq: u64, source: &Value) -> SessionEvent {
    let raw = json!({
        "type": "user/message",
        "seq": seq,
        "time": 1,
        "data": {
            "id": format!("u-{seq}"),
            "role": "user",
            "content": [{"type": "text", "text": "hello"}],
            "source": source
        }
    });
    serde_json::from_value(raw).expect("a user/message with this source decodes")
}

#[test]
fn new_user_message_sources_round_trip_verbatim() {
    let sources = [
        json!({"kind": "user", "clientTimeZone": "Asia/Shanghai"}),
        json!({"kind": "session-auto-resume"}),
        json!({
            "kind": "todo-reminder",
            "form": "snapshot",
            "sections": [{"name": "todo-reminder", "text": "1. [pending] \"x\""}]
        }),
        json!({
            "kind": "latest-reminder",
            "form": "snapshot",
            "sections": [{"name": "latest-reminder", "text": "2026-12-28,Monday,,Web,English"}]
        }),
    ];
    let events: Vec<SessionEvent> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let mut event = user_event(u64::try_from(index).unwrap_or(0), source);
            event.surface_op = Some(SurfaceOp::Append(AppendOp));
            event
        })
        .collect();
    for (event, source) in events.iter().zip(sources.iter()) {
        let back = serde_json::to_value(event).expect("the event re-encodes");
        assert_eq!(back["data"]["source"], *source);
    }
    let mut session = Session::from_seed(
        SessionHeader {
            version: 4,
            id: SessionId::new("s-sources".to_owned()),
            created_at: 1,
            cwd: None,
            parent_session: None,
            is_seeded: false,
            origin: None,
            delegation_depth: None,
            agent_preset: None,
        },
        events,
    )
    .expect("the seed replays");
    let derived = session.derive_messages();
    assert_eq!(
        derived.len(),
        sources.len(),
        "every source stays a user message"
    );
    for message in &derived {
        assert!(
            matches!(message, Message::Known(known) if known.role_name() == "user"),
            "a producer source keeps the message as user input"
        );
    }
}
