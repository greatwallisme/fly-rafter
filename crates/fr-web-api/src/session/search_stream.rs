//! The `session.searchStream` stream endpoint (dsh
//! `SessionController.searchStream`): streamed ranked hits over
//! `ctx.sessionSearch`, ending with one `done` frame.

use serde_json::{Value, json};

use fr_wire::web_rpc::RpcResult;

use crate::services::Services;
use crate::session::{StreamOpen, StreamTail, bad_request, internal};

/// The dsh session-search query cap in UTF-16 code units.
const SEARCH_QUERY_MAX_CHARS: usize = 500;

/// Hits requested for the first page of a streamed session search (dsh
/// `SESSION_SEARCH_RESULT_LIMIT`).
const SESSION_SEARCH_RESULT_LIMIT: u64 = 20;

/// Maximum hits requested per expanded continuation window (dsh
/// `searchExpandedLimit` default).
const SEARCH_EXPANDED_LIMIT: u64 = 100;

/// The `session.searchStream` stream endpoint (dsh
/// `SessionController.searchStream`): streamed ranked hits over
/// `ctx.sessionSearch`, ending with one `done` frame.
///
/// The provider computes the frames once (the work dsh's generator does on
/// its first iteration) and answers the opening frame plus a poll token; the
/// adapter returns that frame and an `Adapter` tail whose polls drain the
/// remaining frames one at a time (the gateway forwards each as it arrives).
/// A deployment without a usable search provider answers the dsh
/// `available: false` done frame rather than fabricating hits.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
pub(super) fn search_stream(
    services: &dyn Services,
    args: &Value,
) -> Result<StreamOpen, RpcResult> {
    let query = validate_query(args)?;
    let archived = validate_archived(args)?;
    let expanded = args.get("expanded").and_then(Value::as_bool) == Some(true);
    let continuation = args.get("continuation").and_then(Value::as_bool) == Some(true);
    let seen: Vec<String> = args
        .get("seen")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let Some(capabilities) = search_capabilities(services) else {
        return Ok(StreamOpen {
            frames: vec![json!({
                "type": "done",
                "hasMore": false,
                "available": false,
                "complete": true,
            })],
            tail: None,
        });
    };
    let archived_ids = archived_session_ids(services);
    let request = build_request(
        query,
        archived,
        expanded,
        continuation,
        &seen,
        &archived_ids,
        capabilities.max_limit,
    );
    let reply = services
        .call(
            fr_wire::services::session_search::SERVICE_NAME,
            fr_wire::services::session_search::METHOD_STREAM_OPEN,
            &request,
        )
        .map_err(|error| internal(format!("session search failed: {error}")))?;
    let frame = reply
        .get("frame")
        .and_then(map_frame)
        .ok_or_else(|| internal("session search ended without a result"))?;
    let closed = reply.get("closed").and_then(Value::as_bool).unwrap_or(true);
    let token = reply
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let cursor = reply.get("cursor").and_then(Value::as_u64).unwrap_or(1);
    let tail = if closed || token.is_empty() {
        None
    } else {
        Some(StreamTail::Adapter {
            stream_id: format!("search-stream-{token}"),
            cursor,
        })
    };
    Ok(StreamOpen {
        frames: vec![frame],
        tail,
    })
}

/// Validates and trims the search query (dsh `normalizeSearchQuery`).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn validate_query(args: &Value) -> Result<&str, RpcResult> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if query.is_empty() {
        return Err(bad_request("session search query must not be empty"));
    }
    if query.encode_utf16().count() > SEARCH_QUERY_MAX_CHARS {
        return Err(bad_request(format!(
            "session search query must contain at most {SEARCH_QUERY_MAX_CHARS} UTF-16 code units"
        )));
    }
    if query.contains('\0') {
        return Err(bad_request("session search query must not contain NUL"));
    }
    Ok(query)
}

/// Validates the archived-session choice.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn validate_archived(args: &Value) -> Result<&str, RpcResult> {
    let archived = args
        .get("archived")
        .and_then(Value::as_str)
        .unwrap_or("exclude");
    if !matches!(archived, "exclude" | "include" | "only") {
        return Err(bad_request(
            "session search archived must be exclude, include, or only",
        ));
    }
    Ok(archived)
}

/// Reads the provider capabilities; `None` when no usable provider is
/// mounted.
fn search_capabilities(
    services: &dyn Services,
) -> Option<fr_wire::session_search::SessionSearchCapabilities> {
    services
        .call(
            fr_wire::services::session_search::SERVICE_NAME,
            fr_wire::services::session_search::METHOD_CAPABILITIES,
            &json!({}),
        )
        .ok()
        .and_then(|reply| {
            serde_json::from_value::<fr_wire::session_search::SessionSearchCapabilities>(reply).ok()
        })
        .filter(|capabilities| capabilities.enabled)
}

/// Reads the archived session ids from the workspace baseline.
fn archived_session_ids(services: &dyn Services) -> Vec<String> {
    services
        .call(
            fr_wire::services::workspace::SERVICE_NAME,
            fr_wire::services::workspace::METHOD_BASELINE,
            &json!({}),
        )
        .ok()
        .and_then(|reply| {
            reply
                .get("archivedSessionIds")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
        })
        .unwrap_or_default()
}

/// Builds the `session-search` stream request from the wire arguments.
fn build_request(
    query: &str,
    archived: &str,
    expanded: bool,
    continuation: bool,
    seen: &[String],
    archived_ids: &[String],
    max_limit: u64,
) -> Value {
    let bound = if expanded {
        SEARCH_EXPANDED_LIMIT
    } else {
        SESSION_SEARCH_RESULT_LIMIT
    };
    let limit = bound.min(max_limit);
    let mut exclude: Vec<String> = if archived == "exclude" {
        archived_ids.to_vec()
    } else {
        Vec::new()
    };
    exclude.extend(seen.iter().cloned());
    let mut query_doc = json!({
        "query": query,
        "origins": [null, "rewind"],
        "requireCwd": true,
        "limit": limit,
        "excludeSessionIds": exclude,
    });
    if archived == "only" {
        query_doc["includeSessionIds"] = json!(archived_ids);
    }
    json!({
        "query": query_doc,
        "options": {
            "preferContentExcerpt": true,
            "continuation": continuation,
        },
    })
}

/// Maps one provider frame onto the wire `SessionSearchFrame` shape.
fn map_frame(frame: &Value) -> Option<Value> {
    match frame.get("type").and_then(Value::as_str) {
        Some("matches") => Some(map_matches(frame)),
        Some("done") => Some(map_done(frame)),
        _ => None,
    }
}

/// Maps one `matches` frame's items onto the wire `SessionSearchItem` shape.
fn map_matches(frame: &Value) -> Value {
    let items = frame
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mapped: Vec<Value> = items
        .into_iter()
        .map(|hit| {
            let mut item = serde_json::Map::new();
            item.insert(
                "sessionId".to_owned(),
                hit.get("sessionId").cloned().unwrap_or(Value::Null),
            );
            if let Some(title) = hit.get("title") {
                item.insert("title".to_owned(), title.clone());
            }
            if let Some(matched) = hit.get("match") {
                item.insert(
                    "field".to_owned(),
                    matched.get("field").cloned().unwrap_or(Value::Null),
                );
                item.insert(
                    "snippet".to_owned(),
                    matched.get("snippet").cloned().unwrap_or(Value::Null),
                );
                item.insert(
                    "highlights".to_owned(),
                    matched.get("highlights").cloned().unwrap_or(json!([])),
                );
            }
            Value::Object(item)
        })
        .collect();
    json!({ "type": "matches", "items": mapped })
}

/// Maps one `done` frame onto the wire `done` shape (only the coverage
/// state leaves the host).
fn map_done(frame: &Value) -> Value {
    let mut done = serde_json::Map::new();
    done.insert("type".to_owned(), json!("done"));
    done.insert(
        "hasMore".to_owned(),
        frame.get("hasMore").cloned().unwrap_or(json!(false)),
    );
    done.insert("available".to_owned(), json!(true));
    done.insert(
        "complete".to_owned(),
        frame.get("complete").cloned().unwrap_or(json!(true)),
    );
    if let Some(state) = frame
        .get("progress")
        .and_then(|progress| progress.get("state"))
    {
        done.insert("progress".to_owned(), json!({ "state": state }));
    }
    Value::Object(done)
}
