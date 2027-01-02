// Rust guideline compliant 2026-12-31
//! The adapter-tail poll and uplink helpers split out of the shell root.

use serde_json::{Value, json};

use super::{ShellState, link_of};
use crate::services::Services;

/// One adapter-tail increment poll (the W4-a adapter-poll tail): the
/// gateway hands `{streamId, cursor}` per mux-poll tick and the adapter
/// forwards to the workspace registry's follow queue. The reply is
/// `{frames, cursor, closed}` — the frames queued since `cursor`, the
/// new watermark, and `false` (the workspace generation has no natural
/// end; the carrier cancels it).
pub(super) fn stream_poll(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("stream-poll decode: {error}"))?;
    let cursor = document
        .get("cursor")
        .and_then(Value::as_u64)
        .ok_or_else(|| "stream-poll payload requires cursor".to_owned())?;
    let stream_id = document
        .get("streamId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if stream_id.starts_with("session-status-") {
        let reply = state
            .session_status
            .poll(cursor)
            .map_err(|error| format!("session-status poll: {}", error.message))?;
        return serde_json::to_vec(&reply)
            .map_err(|error| format!("session-status poll encode: {error}"));
    }
    let link = link_of(state)?;
    // The W4-c multi-domain routing (the stream-id prefix carries the
    // domain; the workspace tail keeps its legacy no-prefix shape).
    let (service, method, request) =
        if stream_id.starts_with(crate::session_auto_resume::WATCH_STREAM_PREFIX) {
            poll_route(
                fr_wire::services::session_auto_resume::SERVICE_NAME,
                fr_wire::services::session_auto_resume::METHOD_WATCH_POLL,
                json!({ "cursor": cursor }),
            )
        } else if stream_id == crate::mcp_manager::WATCH_STREAM_ID {
            poll_route(
                fr_wire::services::mcp_manager::SERVICE_NAME,
                fr_wire::services::mcp_manager::METHOD_WATCH_POLL,
                json!({ "cursor": cursor }),
            )
        } else if let Some(rest) = stream_id.strip_prefix("job-list-") {
            poll_route(
                fr_wire::services::jobs::SERVICE_NAME,
                fr_wire::services::jobs::METHOD_ROWS,
                json!({ "token": rest, "cursor": cursor }),
            )
        } else if let Some(rest) = stream_id.strip_prefix("job-follow-") {
            poll_route(
                fr_wire::services::jobs::SERVICE_NAME,
                fr_wire::services::jobs::METHOD_FOLLOW_POLL,
                json!({ "token": rest }),
            )
        } else if let Some(rest) = stream_id.strip_prefix("term-retain-") {
            poll_route(
                fr_wire::services::terminals_browser::SERVICE_NAME,
                fr_wire::services::terminals_browser::METHOD_RETAIN_POLL,
                json!({ "streamId": format!("term-retain-{rest}"), "cursor": cursor }),
            )
        } else if let Some(rest) = stream_id.strip_prefix("term-attach-") {
            poll_route(
                fr_wire::services::terminals_browser::SERVICE_NAME,
                fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
                json!({ "streamId": format!("term-attach-{rest}"), "cursor": cursor }),
            )
        } else if let Some(rest) = stream_id.strip_prefix("term-watch-") {
            poll_route(
                fr_wire::services::terminals_browser::SERVICE_NAME,
                fr_wire::services::terminals_browser::METHOD_WATCH_POLL,
                json!({ "streamId": format!("term-watch-{rest}"), "cursor": cursor }),
            )
        } else if let Some(rest) = stream_id.strip_prefix("search-stream-") {
            poll_route(
                fr_wire::services::session_search::SERVICE_NAME,
                fr_wire::services::session_search::METHOD_STREAM_POLL,
                json!({ "token": rest, "cursor": cursor }),
            )
        } else {
            poll_route(
                fr_wire::services::workspace::SERVICE_NAME,
                fr_wire::services::workspace::METHOD_FOLLOW_POLL,
                json!({ "cursor": cursor }),
            )
        };
    let reply = link
        .require(
            service,
            method,
            &serde_json::to_vec(&request)
                .map_err(|error| format!("stream-poll encode: {error}"))?,
        )
        .map_err(|error| format!("stream-poll require: {error}"))?;
    let mut parsed: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("stream-poll decode: {error}"))?;
    if let Some(object) = parsed.as_object_mut()
        && !object.contains_key("closed")
    {
        object.insert("closed".to_owned(), json!(false));
    }
    serde_json::to_vec(&parsed).map_err(|error| format!("stream-poll reply encode: {error}"))
}

/// One poll route (the prefix's domain face + payload; the const keeps
/// the routing table a pure projection).
const fn poll_route(
    service: &'static str,
    method: u32,
    request: Value,
) -> (&'static str, u32, Value) {
    (service, method, request)
}

/// One uplink deposit (the W4-c web terminal input face): the gateway
/// folds a browser `item` frame addressed to one adapter stream and
/// hands `{streamId, item}` here outside its lock. The deposit rides
/// the terminal attach poll face's queue (the `deposit` field); the
/// stream's own poll drains it against the domain's input validation.
pub(super) fn uplink_deposit(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("uplink decode: {error}"))?;
    let stream_id = document
        .get("streamId")
        .and_then(Value::as_str)
        .ok_or_else(|| "uplink payload requires streamId".to_owned())?;
    let Some(item) = document.get("item") else {
        return Err("uplink payload requires item".to_owned());
    };
    // The terminal attach streams are the one uplink face in this
    // build; the workspace follow and jobs feeds carry no client input.
    if !stream_id.starts_with("term-attach-") {
        return Err(format!("stream {stream_id} accepts no client uplink"));
    }
    let link = link_of(state)?;
    link.require(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
        &serde_json::to_vec(&json!({ "streamId": stream_id, "deposit": item }))
            .map_err(|error| format!("uplink encode: {error}"))?,
    )
    .map_err(|error| format!("uplink deposit: {error}"))?;
    serde_json::to_vec(&json!({})).map_err(|error| format!("uplink reply encode: {error}"))
}

/// Opens the `sessionStatus/follow` stream: the baseline frame list plus the
/// adapter-poll tail (the in-memory table needs no host link).
pub(super) fn session_status_open(state: &ShellState) -> Result<Vec<u8>, String> {
    let reply = match state.session_status.open() {
        Ok((frames, cursor)) => json!({
            "frames": frames,
            "tail": {
                "kind": "adapter",
                "streamId": format!("session-status-{}", uuid::Uuid::new_v4()),
                "cursor": cursor,
            },
        }),
        Err(error) => json!({
            "error": {
                "code": error.code,
                "message": error.message,
                "details": error.details,
            }
        }),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("stream-open reply encode: {error}"))
}

/// Opens the `mcpManager/watch` stream through the manager adapter.
pub(super) fn mcp_watch_open(services: &dyn Services) -> Result<Vec<u8>, String> {
    let reply = crate::mcp_manager::watch_stream_open(services);
    serde_json::to_vec(&reply).map_err(|error| format!("stream-open reply encode: {error}"))
}

/// Opens the `sessionAutoResume/watch` stream through the recovery adapter.
pub(super) fn session_auto_resume_open(services: &dyn Services) -> Result<Vec<u8>, String> {
    let reply = crate::session_auto_resume::watch_stream_open(services);
    serde_json::to_vec(&reply).map_err(|error| format!("stream-open reply encode: {error}"))
}

/// Opens the `workspace/follow` and `workspaceFiles/changes` streams through
/// the roster adapter.
pub(super) fn workspace_stream_open(
    services: &dyn Services,
    endpoint: &str,
    args: &Value,
) -> Result<Vec<u8>, String> {
    let reply = match crate::roster::workspace_stream_dispatch(services, endpoint, args) {
        Some(Ok(open)) => json!({ "frames": open.frames, "tail": open.tail }),
        Some(Err(error)) => json!({ "error": error }),
        None => json!({
            "error": {
                "code": fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                "message": "this build exports no such stream method",
                "details": { "endpoint": endpoint },
            }
        }),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("stream-open reply encode: {error}"))
}
