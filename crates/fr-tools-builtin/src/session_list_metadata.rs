// Rust guideline compliant 2026-12-30
//! The `sessionListMetadata` projection (dsh
//! `session-query/src/list-metadata.ts`, call-for-call): blankness and
//! latest human-prompt recency folded per Session.
//!
//! The unit is host-only (`wire` absent in dsh): the projection cache
//! stores its checkpoint rows so a listing can summarize cold Sessions
//! without opening their logs, while no client delivery edge serves it.

use serde_json::Value;
use serde_json::json;

/// The projection key (dsh `sessionListMetadata`).
pub const PROJECTION_KEY: &str = "sessionListMetadata";

/// The projection format version (dsh `stateVersion: 1`).
pub const STATE_VERSION: u64 = 1;

/// The projection fold method selector on the `builtin-tools` service face.
pub const METHOD_FOLD: u32 = 932;
/// The projection wire-view method selector on the `builtin-tools` service
/// face.
pub const METHOD_VIEW: u32 = 933;

/// Whether one selector belongs to this projection's endpoints.
#[must_use]
pub const fn handles(method: u32) -> bool {
    method == METHOD_FOLD || method == METHOD_VIEW
}

/// The projection registration payload (`session-projections#register`):
/// the fold and identity view endpoints plus the two event types the unit
/// folds.
#[must_use]
pub fn registration_payload() -> Value {
    json!({
        "key": PROJECTION_KEY,
        "stateVersion": STATE_VERSION,
        "fold": {
            "service": crate::service::SERVICE_NAME,
            "method": METHOD_FOLD,
        },
        "view": {
            "service": crate::service::SERVICE_NAME,
            "method": METHOD_VIEW,
        },
        "eventTypes": [
            fr_wire::event::event_type::TURN_START,
            fr_wire::event::event_type::USER_MESSAGE,
        ],
        "dataFields": {
            fr_wire::event::event_type::TURN_START: [],
            fr_wire::event::event_type::USER_MESSAGE: ["source"],
        },
    })
}

/// Serves one projection endpoint (the fold or the identity wire view).
///
/// # Errors
///
/// The view-state decode refusal.
pub fn serve(method: u32, request: &Value) -> Result<Value, String> {
    if method == METHOD_VIEW {
        Ok(json!({ "value": crate::render::state_of(request)? }))
    } else {
        Ok(json!({ "state": state_value(&fold_request(request)) }))
    }
}

/// The fold state: whether the folded prefix contains no turn, and the
/// latest human-authored prompt time in milliseconds (dsh
/// `SessionListMetadata`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListMetadata {
    /// Whether the folded prefix contains no `turn/start`.
    pub blank: bool,
    /// Latest human-authored prompt time in epoch milliseconds, or `None`.
    pub last_prompt_at: Option<i64>,
}

impl Default for SessionListMetadata {
    fn default() -> Self {
        Self {
            blank: true,
            last_prompt_at: None,
        }
    }
}

impl SessionListMetadata {
    /// Applies one session event (dsh `applySessionListMetadata`).
    ///
    /// The blankness clears on the first `turn/start`; the recency moves
    /// on every `user/message` whose source kind is `user` (a model or
    /// producer-authored message never counts as human activity).
    pub fn apply_event(&mut self, event: &Value) {
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind == fr_wire::event::event_type::TURN_START {
            self.blank = false;
        }
        if kind == fr_wire::event::event_type::USER_MESSAGE
            && event.pointer("/data/source/kind").and_then(Value::as_str) == Some("user")
            && let Some(time) = event.get("time").and_then(Value::as_i64)
        {
            self.last_prompt_at = Some(time);
        }
    }
}

/// Folds a batch of stored events over an optional seed (the projection
/// fold endpoint payload: `{seed?, events}`).
#[must_use]
pub fn fold_request(request: &Value) -> SessionListMetadata {
    let mut state = request
        .get("seed")
        .filter(|seed| !seed.is_null())
        .cloned()
        .and_then(|seed| serde_json::from_value::<SessionListMetadata>(seed).ok())
        .unwrap_or_default();
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            state.apply_event(event);
        }
    }
    state
}

/// The fold state as the projection value document.
#[must_use]
pub fn state_value(state: &SessionListMetadata) -> Value {
    json!({
        "blank": state.blank,
        "lastPromptAt": state.last_prompt_at,
    })
}
