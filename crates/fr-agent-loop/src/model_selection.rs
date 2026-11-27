// Rust guideline compliant 2026-11-26
//! The durable model-selection group (dsh
//! `api/session-controller/src/model-selection-projection.ts` verbatim).
//!
//! The fold advances on two event types: `model/selection` records the
//! user's next-request pick as `pending`, and every `request/header`
//! publishes the route actually sent as `lastUsed` (clearing `pending` when
//! it agrees). The wire view answers `{lastUsed, next}` where `next` is the
//! pending pick falling back to the last used route — the value the model
//! selection picker parks its highlight on.
//!
//! `model/selection` is appended by the picker's submit path (the fr
//! `fr-web-api` `selectModel` adapter, the dsh session-controller
//! counterpart); this group only folds.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

use fr_wire::event::event_type;

/// The projection key (dsh `modelSelectionProjection.key`).
pub const PROJECTION_KEY: &str = "modelSelection";

/// The projection state version (dsh `stateVersion: 2`).
pub const STATE_VERSION: u32 = 2;

/// The view's endpoint method selector (this activation's `agent`
/// service). Kept clear of the other endpoint selectors.
pub const METHOD_VIEW_MODEL_SELECTION: u32 = 21;

/// The fold's endpoint method selector.
pub const METHOD_FOLD_MODEL_SELECTION: u32 = 22;

/// One model selection (`{provider, model, reasoningEffort?}`).
pub type ModelSelection = Map<String, Value>;

/// The folded state (`{lastUsed, pending}`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelSelectionState {
    /// The last route actually sent in a request header.
    pub last_used: Option<ModelSelection>,
    /// The user's pick waiting for the next request header.
    pub pending: Option<ModelSelection>,
}

/// The initial state (dsh `init: () => ({lastUsed: null, pending: null})`).
#[must_use]
pub fn init() -> ModelSelectionState {
    ModelSelectionState::default()
}

/// Compares two selections field-for-field (dsh `sameSelection`).
fn same_selection(left: Option<&ModelSelection>, right: Option<&ModelSelection>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// A selection document from an untyped JSON value: only the three known
/// fields are taken, and a missing `provider`/`model` declines it.
fn selection_of(value: &Value) -> Option<ModelSelection> {
    let object = value.as_object()?;
    let provider = object.get("provider").and_then(Value::as_str)?;
    let model = object.get("model").and_then(Value::as_str)?;
    let mut selection = Map::new();
    selection.insert("provider".to_owned(), json!(provider));
    selection.insert("model".to_owned(), json!(model));
    if let Some(effort) = object.get("reasoningEffort").and_then(Value::as_str) {
        selection.insert("reasoningEffort".to_owned(), json!(effort));
    }
    Some(selection)
}

/// The selection one `request/header` row carries (dsh reads
/// `event.data.header.config.{provider,model,reasoningEffort}`).
fn header_selection(data: &Value) -> Option<ModelSelection> {
    let config = data.get("header")?.get("config")?;
    let provider = config.get("provider").and_then(Value::as_str)?;
    let model = config.get("model").and_then(Value::as_str)?;
    let mut selection = Map::new();
    selection.insert("provider".to_owned(), json!(provider));
    selection.insert("model".to_owned(), json!(model));
    if let Some(effort) = config.get("reasoningEffort").and_then(Value::as_str) {
        selection.insert("reasoningEffort".to_owned(), json!(effort));
    }
    Some(selection)
}

/// Advances the state by one event type plus its data (dsh
/// `applyModelSelectionProjection`).
#[must_use]
pub fn apply(state: &ModelSelectionState, kind: &str, data: &Value) -> ModelSelectionState {
    if kind == event_type::MODEL_SELECTION {
        return match selection_of(data) {
            Some(selection) if !same_selection(state.pending.as_ref(), Some(&selection)) => {
                ModelSelectionState {
                    last_used: state.last_used.clone(),
                    pending: Some(selection),
                }
            }
            _ => state.clone(),
        };
    }
    if kind != event_type::REQUEST_HEADER {
        return state.clone();
    }
    let Some(last_used) = header_selection(data) else {
        return state.clone();
    };
    let pending = if same_selection(state.pending.as_ref(), Some(&last_used)) {
        None
    } else {
        state.pending.clone()
    };
    ModelSelectionState {
        last_used: Some(last_used),
        pending,
    }
}

/// The wire view (dsh `view: state => ({lastUsed, next})`).
#[must_use]
pub fn view(state: &ModelSelectionState) -> Value {
    let next = state.pending.as_ref().or(state.last_used.as_ref());
    json!({
        "lastUsed": state.last_used.as_ref().map_or(Value::Null, |value| Value::Object(value.clone())),
        "next": next.map_or(Value::Null, |value| Value::Object(value.clone())),
    })
}

/// Encodes the pooled state (`{lastUsed, pending}`) for the relay.
#[must_use]
pub fn encode_state(state: &ModelSelectionState) -> Value {
    json!({
        "lastUsed": state.last_used.as_ref().map_or(Value::Null, |value| Value::Object(value.clone())),
        "pending": state.pending.as_ref().map_or(Value::Null, |value| Value::Object(value.clone())),
    })
}

/// Decodes a seed document written by [`encode_state`]; an unreadable seed
/// declines the fold so the caller reports it.
///
/// # Errors
///
/// The seed is not an object or carries a malformed selection.
pub fn decode_state(value: &Value) -> Result<ModelSelectionState, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "modelSelection seed must be an object".to_owned())?;
    let read = |key: &str| -> Result<Option<ModelSelection>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(field) => selection_of(field)
                .map(Some)
                .ok_or_else(|| format!("modelSelection seed field {key} is malformed")),
        }
    };
    Ok(ModelSelectionState {
        last_used: read("lastUsed")?,
        pending: read("pending")?,
    })
}

#[cfg(test)]
mod tests {
    use super::{ModelSelectionState, apply, decode_state, encode_state, init, view};
    use serde_json::json;

    fn selection(provider: &str, model: &str) -> serde_json::Value {
        json!({ "provider": provider, "model": model })
    }

    /// A `model/selection` row records the pick as pending (dsh first arm).
    #[test]
    fn a_selection_row_becomes_pending() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        assert_eq!(
            state.pending,
            Some(serde_json::from_value(selection("openai", "gpt-x")).expect("map"))
        );
        assert!(state.last_used.is_none());
    }

    /// Re-applying the same pick is a no-op (dsh `sameSelection` short cut).
    #[test]
    fn an_unchanged_pick_keeps_the_state() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let again = apply(&state, "model/selection", &selection("openai", "gpt-x"));
        assert_eq!(state, again);
    }

    /// A request header publishes lastUsed and retires a matching pending.
    #[test]
    fn a_matching_header_retires_the_pending_pick() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let header = json!({
            "header": { "config": { "provider": "openai", "model": "gpt-x" } },
        });
        let state = apply(&state, "request/header", &header);
        assert!(state.pending.is_none());
        assert_eq!(
            state.last_used,
            Some(serde_json::from_value(selection("openai", "gpt-x")).expect("map"))
        );
    }

    /// A header naming a different route keeps the still-pending pick.
    #[test]
    fn a_divergent_header_keeps_the_pending_pick() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let header = json!({
            "header": { "config": { "provider": "deepseek", "model": "deepseek-chat" } },
        });
        let state = apply(&state, "request/header", &header);
        assert_eq!(
            state.pending,
            Some(serde_json::from_value(selection("openai", "gpt-x")).expect("map"))
        );
        assert_eq!(
            state.last_used,
            Some(serde_json::from_value(selection("deepseek", "deepseek-chat")).expect("map"))
        );
    }

    /// The view's `next` falls back to lastUsed when nothing is pending.
    #[test]
    fn the_view_falls_back_to_the_last_used_route() {
        let header = json!({
            "header": { "config": { "provider": "deepseek", "model": "deepseek-chat" } },
        });
        let state = apply(&init(), "request/header", &header);
        let value = view(&state);
        assert_eq!(value["next"], selection("deepseek", "deepseek-chat"));
        assert_eq!(value["lastUsed"], selection("deepseek", "deepseek-chat"));
    }

    /// An empty state views two nulls, never a fabricated selection.
    #[test]
    fn an_empty_state_views_nulls() {
        let value = view(&init());
        assert!(value["lastUsed"].is_null());
        assert!(value["next"].is_null());
    }

    /// The encoded state round-trips through the decoder.
    #[test]
    fn the_state_round_trips() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let encoded = encode_state(&state);
        assert_eq!(decode_state(&encoded).expect("decode"), state);
    }

    /// A malformed seed declines the fold rather than silently resetting.
    #[test]
    fn a_malformed_seed_is_refused() {
        decode_state(&json!({ "lastUsed": { "provider": 3 } })).unwrap_err();
        decode_state(&json!([])).unwrap_err();
    }

    /// A `request/header` without a usable config leaves the state alone.
    #[test]
    fn a_header_without_a_config_is_ignored() {
        let state = ModelSelectionState::default();
        assert_eq!(apply(&state, "request/header", &json!({})), state);
    }
}
