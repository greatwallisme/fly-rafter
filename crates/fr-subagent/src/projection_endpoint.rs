// Rust guideline compliant 2026-12-24
//! The pure subagent projection fold/view endpoints.
//!
//! Kept in their own module so the `fr-session-folds` activation can serve
//! them without linking the runtime/manager/tool faces of `plugin_shell`:
//! the session-projections relay calls these while holding its own lock,
//! and the zero-outbound activation must never wait on a stateful lock.

use serde_json::{Value, json};

use crate::wire;

/// Serves one pure projection fold/view endpoint over the owner's legacy
/// `subagents` method selectors (the pure `session-folds` activation
/// delegates here so the fold code stays single-sourced).
///
/// # Errors
///
/// The payload decode refusal or an unknown projection selector.
pub fn serve_projection_endpoint(method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("projection payload must be JSON: {error}"))?
    };
    let reply = match method {
        wire::METHOD_FOLD_CATALOG => fold_catalog(&request),
        wire::METHOD_VIEW_CATALOG => view_catalog(&request),
        wire::METHOD_VIEW_TIMING => view_timing(&request),
        wire::METHOD_VIEW_IDENTITY => view_identity(&request),
        wire::METHOD_VIEW_AGENT_PRESET => view_agent_preset(&request),
        wire::METHOD_FOLD_TIMING => fold_projection(&request, crate::projection::fold_timing),
        wire::METHOD_FOLD_IDENTITY => fold_projection(&request, crate::projection::fold_identity),
        wire::METHOD_FOLD_AGENT_PRESET => fold_agent_preset_projection(&request),
        other => {
            return Err(format!(
                "fr-subagent projection endpoint has no method {other}"
            ));
        }
    };
    serde_json::to_vec(&reply).map_err(|error| format!("projection reply encode: {error}"))
}

/// Folds the catalog projection state (the relay's read face).
pub(crate) fn fold_catalog(request: &Value) -> Value {
    let inherited = request
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let seed = request
        .get("seed")
        .filter(|value| !value.is_null())
        .cloned();
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let mut state: Option<Value> =
        seed.or_else(|| Some(json!({ "inheritedEventCount": inherited })));
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            if from_seq.is_some_and(|from| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            }) {
                continue;
            }
            state = Some(crate::catalog::fold(state, event, inherited));
        }
    }
    json!({ "state": state.unwrap_or(Value::Null) })
}

/// Folds one pure projection over the relay's cold-log request.
/// The shape one view request carries (`{state}`).
///
/// # Errors
///
/// Returns the shape refusal text when the payload carries no state.
pub(crate) fn view_state(request: &Value) -> Result<Value, String> {
    request
        .get("state")
        .cloned()
        .ok_or_else(|| "projection view requires a state".to_owned())
}

/// The `subagentCatalog` wire view: the chunked-list state materialized to
/// its direct-child rows (dsh `view: subagentCatalogEntries`).
///
/// A request without a state declines the row (no `value` key) instead of
/// answering an empty list: an empty answer would tell the browser the
/// session has no children, which is a claim this view cannot make.
pub(crate) fn view_catalog(request: &Value) -> Value {
    let Ok(state) = view_state(request) else {
        return json!({});
    };
    // A corrupt row makes the catalogue unreadable (dsh rejects it while
    // folding): decline the whole row rather than publish a shorter child list.
    let Ok(entries) = crate::catalog::entries(Some(&state)) else {
        return json!({});
    };
    let rows: Vec<Value> = entries
        .into_iter()
        .map(|entry| {
            let mut row = serde_json::Map::new();
            row.insert("id".to_owned(), json!(entry.id));
            row.insert("createdAt".to_owned(), json!(entry.created_at));
            row.insert("mode".to_owned(), json!(entry.mode));
            if let Some(label) = entry.label {
                row.insert("label".to_owned(), json!(label));
            }
            if let Some(name) = entry.name {
                row.insert("name".to_owned(), json!(name));
            }
            Value::Object(row)
        })
        .collect();
    json!({ "value": rows })
}

/// The `subagentTiming` wire view: the three published fields, with the
/// host-only `pendingTurnStart`/`descriptorSeen` keys left behind.
///
/// A request without a state declines the row (no `value` key): the dsh
/// schema requires `settledMs`, so an absent state has no valid wire value.
pub(crate) fn view_timing(request: &Value) -> Value {
    let Ok(state) = view_state(request) else {
        return json!({});
    };
    // `settledMs` is REQUIRED by the dsh wire schema: a state without it has
    // no valid wire value, so the row is declined instead of published with a
    // fabricated `0` (which would render a real-looking duration).
    let Some(settled_ms) = state.get("settledMs").cloned() else {
        return json!({});
    };
    let mut view = serde_json::Map::new();
    view.insert("settledMs".to_owned(), settled_ms);
    if let Some(active) = state.get("active").filter(|value| !value.is_null()) {
        view.insert("active".to_owned(), active.clone());
    }
    if let Some(completed) = state
        .get("lastTurnCompleted")
        .filter(|value| !value.is_null())
    {
        view.insert("lastTurnCompleted".to_owned(), completed.clone());
    }
    json!({ "value": Value::Object(view) })
}

/// The `subagent` identity wire view (dsh `view: state => state.identity
/// ?? null`).
///
/// dsh wraps the identity in an `IdentityState` (`{identity?: ...}`), while
/// this crate's registered fold answers the identity BARE (`{mode, label,
/// seq}` or JSON `null`, see [`crate::projection::fold_identity`]). The view
/// therefore serves the state itself: the wire value is the identity object,
/// or `null` when no valid descriptor has been folded.
pub(crate) fn view_identity(request: &Value) -> Value {
    json!({ "value": desired_identity(&view_state(request)) })
}

/// The identity a `subagent` state carries: the bare fold output, or the
/// dsh-shaped `state.identity` when a state of that shape arrives.
pub(crate) fn desired_identity(state: &Result<Value, String>) -> Value {
    state.as_ref().map_or(Value::Null, |state| {
        state
            .get("identity")
            .cloned()
            .unwrap_or_else(|| state.clone())
    })
}

/// The `agentPreset` wire view (dsh `view: state => state`).
pub(crate) fn view_agent_preset(request: &Value) -> Value {
    json!({ "value": view_state(request).unwrap_or(Value::Null) })
}

pub(crate) fn fold_projection(request: &Value, fold: fn(Option<Value>, &Value) -> Value) -> Value {
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let mut state: Option<Value> = request
        .get("seed")
        .or_else(|| request.get("state"))
        .filter(|value| !value.is_null())
        .cloned();
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            if from_seq.is_some_and(|from| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            }) {
                continue;
            }
            state = Some(fold(state, event));
        }
    }
    json!({ "state": state.unwrap_or(Value::Null) })
}

/// The `agentPreset` fold with its header init (the dsh
/// `init: header => header.agentPreset ?? null`).
///
/// A create- or fork-carried preset lives on the session header, not in
/// a synthetic `agent-preset/selected` record, so a bare fold over the
/// event list alone answers `null` for exactly those sessions and the
/// driver mount (which reads this projection) would skip their preset.
/// The header seeds the state when no seed/cell exists; the fold's
/// last-wins semantics then let a later selection record advance it
/// (the dsh `apply` arm), and a seed from an existing cell still wins
/// over the header so incremental passes never rewind.
pub(crate) fn fold_agent_preset_projection(request: &Value) -> Value {
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let mut state: Option<Value> = request
        .get("seed")
        .or_else(|| request.get("state"))
        .filter(|value| !value.is_null())
        .cloned()
        .or_else(|| {
            request
                .get("header")
                .and_then(|header| header.get("agentPreset"))
                .filter(|value| !value.is_null())
                .cloned()
        });
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            if from_seq.is_some_and(|from| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            }) {
                continue;
            }
            state = Some(crate::projection::fold_agent_preset(state, event));
        }
    }
    json!({ "state": state.unwrap_or(Value::Null) })
}
