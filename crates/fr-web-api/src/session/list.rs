// Rust guideline compliant 2026-12-31
//! The `session/list` read face (dsh `ApiSessionList.list`): stored-session
//! rows with live liveness/running facts, the summary projection block, and
//! the cold-safe title source.

use serde_json::{Value, json};

use fr_wire::services::{agent, session_persistence, session_projections, session_title};
use fr_wire::web_rpc::RpcResult;

use super::{internal, projection_cache, view_rows};
use crate::services::Services;

/// Reads the visible stored-session rows (the dsh `ApiSessionList.list`).
///
/// Every persisted session is listed, subagent children included: dsh's
/// `list` never filters by origin (only sessions without a `cwd` are
/// skipped), and the browser hides child rows itself
/// (`sessionVisible: session.origin === 'subagent' -> false`). The child
/// rows are what lets the sidebar resolve a child's parent title and what
/// makes a child selectable as a read-only addressed conversation.
pub(super) fn list(services: &dyn Services) -> RpcResult {
    let Ok(listing) = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    ) else {
        return internal("session listing failed: the session-persistence read is unavailable");
    };
    let rows = listing
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // The liveness of every listed session in one round trip (the dsh
    // `ctx.sessions.get(...)` probe): `agentAvailable` is a live fact, and
    // `running` is only meaningful for a live one.
    let candidate_ids: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.get("header"))
        .filter(|header| header.get("cwd").is_some_and(|cwd| !cwd.is_null()))
        .filter_map(|header| header.get("id").and_then(Value::as_str))
        .collect();
    let live = services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": candidate_ids }),
        )
        .ok()
        .and_then(|reply| reply.get("live").cloned())
        .unwrap_or_else(|| json!({}));
    let mut items: Vec<Value> = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(header) = row.get("header") else {
            continue;
        };
        let Some(session_id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        // dsh `list` skips a record without a cwd: such a row has no
        // display title and no workspace to attach to.
        if header.get("cwd").is_none_or(Value::is_null) {
            continue;
        }
        let available = live
            .get(session_id)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // The title source follows the dsh listing split (list.ts):
        // `projectionsFor(header, session)` reads a LIVE session's title from
        // the live title service (its just-committed fold, which the persisted
        // cache lags), and a STORED session's title from the persisted
        // projection cache by header alone (zero I/O; never a log decode).
        // Reading the live service for a stored row would fold its whole log —
        // the historical-log load stall.
        let title = if available {
            session_title_of(services, session_id)
        } else {
            session_title_hint(services, header)
        };
        // The summary projection block: blankness and latest human-prompt
        // recency fold from `sessionListMetadata`, and the same block feeds
        // the client's `projectionValues` (dsh `projectionsFor`).
        let hints = projection_hints(services, header, session_id, available);
        items.push(session_summary(
            header,
            session_id,
            available,
            available && session_running(services, session_id),
            title,
            hints,
        ));
    }
    items.sort_by(|left, right| {
        let left_at = left
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let right_at = right
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        right_at.cmp(&left_at)
    });
    RpcResult::value(json!({ "items": items }))
}

/// Reads one list row's projection summary block (the dsh `projectionsFor`):
/// a live session's sequenced block through the projection registry's
/// checkpoint, or a stored session's cached block through the projection
/// cache (title-only fallback for an older record). A failed read serves the
/// row without the block instead of failing the whole listing.
pub(super) fn projection_hints(
    services: &dyn Services,
    header: &Value,
    session_id: &str,
    live: bool,
) -> Option<Value> {
    if live {
        let reply = match services.call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_CHECKPOINT,
            &json!({ "id": session_id }),
        ) {
            Ok(reply) => reply,
            Err(error) => {
                eprintln!(
                    "fr-web-api: session list: the projection checkpoint for \"{session_id}\" failed; serving the row without it: {error}"
                );
                return None;
            }
        };
        let (values, as_of) = view_rows(services, reply.get("rows"))?;
        return Some(json!({
            "kind": "sequenced",
            "asOfSeq": as_of,
            "values": values,
        }));
    }
    let snapshot = |payload: Value| -> Option<Value> {
        match services.call(
            projection_cache::SERVICE_NAME,
            projection_cache::METHOD_GET_PROJECTIONS_FROM_CACHE,
            &payload,
        ) {
            Ok(reply) => reply
                .get("snapshot")
                .filter(|value| !value.is_null())
                .cloned(),
            Err(error) => {
                eprintln!(
                    "fr-web-api: session list: the projection cache read for \"{session_id}\" failed; serving the row without it: {error}"
                );
                None
            }
        }
    };
    let snapshot = snapshot(json!({ "header": header })).or_else(|| {
        snapshot(json!({
            "header": header,
            "keys": ["title"],
            "acceptLowerFormatVersion": true,
        }))
    })?;
    let values = snapshot
        .get("values")
        .filter(|value| value.as_object().is_some_and(|map| !map.is_empty()))?
        .clone();
    let as_of = snapshot
        .get("asOfSeq")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    Some(json!({
        "kind": "cached",
        "asOfSeq": as_of,
        "values": values,
    }))
}

/// Whether one LIVE session's loop reports `Running` (the dsh
/// `agents.get(id)?.status === 'running'`). Only asked for a session the
/// batch liveness read already proved live: `METHOD_STATUS` builds a mailbox,
/// which must never happen for a cold session.
fn session_running(services: &dyn Services, session_id: &str) -> bool {
    services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_STATUS,
            &json!({ "sessionId": session_id }),
        )
        .ok()
        .and_then(|reply| {
            reply
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s == "running")
        })
        .unwrap_or(false)
}

/// One `SessionSummary` row (the dsh `summarizeCold` projection, plus the
/// live facts the dsh `summaryFor` arm carries).
fn session_summary(
    header: &Value,
    session_id: &str,
    agent_available: bool,
    running: bool,
    title: Option<String>,
    projections: Option<Value>,
) -> Value {
    let metadata = projections
        .as_ref()
        .and_then(|projections| projections.pointer("/values/sessionListMetadata"));
    let blank = metadata
        .and_then(|metadata| metadata.get("blank"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let last_prompt_at = metadata
        .and_then(|metadata| metadata.get("lastPromptAt"))
        .and_then(Value::as_i64)
        .unwrap_or_default();
    let updated_at = header
        .get("createdAt")
        .and_then(Value::as_i64)
        .unwrap_or_default()
        .max(last_prompt_at);
    let mut summary = serde_json::Map::new();
    summary.insert("sessionId".to_owned(), json!(session_id));
    summary.insert("updatedAt".to_owned(), json!(updated_at));
    summary.insert("agentAvailable".to_owned(), json!(agent_available));
    summary.insert("running".to_owned(), json!(running));
    summary.insert("blank".to_owned(), json!(blank));
    if let Some(projections) = projections {
        summary.insert("projections".to_owned(), projections);
    }
    // The durable `session/title` fold (the dsh `summarizeCold` title field):
    // a session that has folded no title yet omits the field so the client's
    // `displayTitleOf` chain falls back to the cwd basename, then the id —
    // never a fabricated title.
    if let Some(title) = title {
        summary.insert("title".to_owned(), json!(title));
    }
    for (wire, key) in [
        ("parentSessionId", "parentSession"),
        ("origin", "origin"),
        ("cwd", "cwd"),
    ] {
        if let Some(value) = header.get(key).filter(|value| !value.is_null()) {
            summary.insert(wire.to_owned(), value.clone());
        }
    }
    Value::Object(summary)
}

/// Reads one session's folded title through the title service (the dsh
/// `sessionTitle.get`; the `session/title` log fold). A session that has
/// folded no title yet answers `None`.
///
/// The read is best-effort for the listing: a title-service refusal never
/// fails the whole list — the row simply carries no title and the client
/// falls back through `displayTitleOf`. This mirrors the dsh listing, where
/// a session without a folded title renders the cwd basename.
fn session_title_of(services: &dyn Services, session_id: &str) -> Option<String> {
    let reply = services
        .call(
            session_title::SERVICE_NAME,
            session_title::METHOD_GET,
            &json!({ "id": session_id }),
        )
        .ok()?;
    reply
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("title"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Reads one stored session's title from the persisted projection cache by
/// header alone — the dsh `list.ts::summarizeCold` /
/// `sessionProjections.getProjectionsFromCache(header, keys, {acceptLowerFormatVersion: true})` arm.
///
/// Zero I/O (an in-memory storage-domain read) and never a log decode. A
/// cache miss answers `None`, and the client falls through `displayTitleOf`
/// to the cwd basename. This is the listing's correct title source for a
/// STORED row: the live title service would fold that row's whole log, turning
/// a listing of N stored sessions into N full-log cold reads (the
/// historical-log load stall).
///
/// A cache READ failure (unreachable service, malformed header) still leaves
/// the row titleless — never a failure of the whole listing — but it leaves a
/// diagnostic trace (the dsh `projectionsFor` warn-and-serve-without-it arm),
/// so a failing cache is visible instead of silently blanking every title.
fn session_title_hint(services: &dyn Services, header: &Value) -> Option<String> {
    let reply = match services.call(
        projection_cache::SERVICE_NAME,
        projection_cache::METHOD_GET_PROJECTIONS_FROM_CACHE,
        &json!({ "header": header, "keys": ["title"], "acceptLowerFormatVersion": true }),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            let session_id = header.get("id").and_then(Value::as_str).unwrap_or_default();
            eprintln!(
                "fr-web-api: session list: the projection cache title read for \"{session_id}\" \
failed; serving the row without it: {error}"
            );
            return None;
        }
    };
    reply
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("values"))
        .and_then(|values| values.get("title"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}
