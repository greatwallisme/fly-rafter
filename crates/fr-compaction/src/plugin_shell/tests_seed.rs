use super::tests::TestHost;
use fr_session_store::service::dispatch as session_dispatch;

/// Builds one user/message event body carrying `count` image
/// attachments (the decision writer's target shape).
pub(super) fn image_user_body(id: &str, count: usize) -> serde_json::Value {
    serde_json::json!({
        "role": "user",
        "id": id,
        "content": (0..count)
            .map(|index| serde_json::json!({
                "type": "image",
                "attachment": {
                    "attachmentId": format!("a-{id}-{index}"),
                    "mediaType": "image/png",
                    "bytes": 10,
                    "width": 1,
                    "height": 1,
                },
            }))
            .collect::<Vec<_>>(),
        "source": { "kind": "user" },
    })
}

/// Appends one assistant reply to the live session (the answered-history
/// boundary the dsh 0.4 selection requires).
pub(super) fn seed_assistant_reply(host: &TestHost) {
    let mut sessions = host.sessions.lock().expect("host session lock");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        serde_json::json!({
            "id": "s1", "type": "assistant/message",
            "data": {
                "turn": 1, "step": 2,
                "message": {
                    "role": "assistant",
                    "id": "asst-after",
                    "content": [{ "type": "text", "text": "after" }],
                    "source": { "kind": "model", "provider": "deepseek", "model": "m1" },
                },
            },
            "surfaceOp": "append",
        })
        .to_string()
        .as_bytes(),
        &mut sessions,
    )
    .expect("seed assistant reply");
}

/// Appends one plain text user message to the live session.
pub(super) fn seed_plain_user(host: &TestHost) {
    let mut sessions = host.sessions.lock().expect("host session lock");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        serde_json::json!({
            "id": "s1", "type": "user/message",
            "data": {
                "role": "user",
                "id": "usr-trailer",
                "content": [{ "type": "text", "text": "after" }],
                "source": { "kind": "user" },
            },
            "surfaceOp": "append",
        })
        .to_string()
        .as_bytes(),
        &mut sessions,
    )
    .expect("seed plain user");
}

/// Appends one image-carrying user message to the live session.
pub(super) fn seed_image_user(host: &TestHost, id: &str, count: usize) {
    let mut sessions = host.sessions.lock().expect("host session lock");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        serde_json::json!({
            "id": "s1", "type": "user/message", "data": image_user_body(id, count),
            "surfaceOp": "append",
        })
        .to_string()
        .as_bytes(),
        &mut sessions,
    )
    .expect("seed image user");
}

/// The failing summary batch: a terminal error finish carrying the
/// `IMAGE_OFFLOAD_REQUIRED` failure facts.
pub(super) fn offload_fail_batch(count: u64) -> serde_json::Value {
    serde_json::json!({
        "generationId": "g1",
        "chunks": [
            { "type": "finish", "reason": { "kind": "error", "failure": {
                "message": "offload", "code": "IMAGE_OFFLOAD_REQUIRED",
                "offloadImages": count,
            } } },
        ],
        "done": true,
    })
}
