//! Footer context-pressure resolution: the token-meter measurement total
//! with the `contextPressure` projection fallback.
//!
//! The measurement performs synchronous cross-plugin requires whose plugin
//! instance locks can be held across a tool approval wait (the original
//! deadlock chain traversed the LLM file resolver into `fr-tools-builtin`'s
//! `fs` face; the resolver no longer requires it, but the measurement still
//! blocks on plugin locks). The UI loop therefore runs these blocking reads
//! on a worker thread and folds only the plain update values on the UI
//! thread.

use fr_wire::services::{session_projections, token_meter};
use serde_json::{Value, json};

use crate::model::Model;
use crate::plugin_shell::HostLink;

/// Reads the `contextPressure` projection through the projections relay,
/// then materializes it with the token-meter owner's view. `None` when the
/// unit has not published a cell yet or either face refused.
pub fn fetch_context_pressure(
    link: &HostLink,
    session: &str,
) -> Option<(u64, Option<u64>, Option<u64>)> {
    let state_reply = link
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": session, "key": "contextPressure" })
                .to_string()
                .into_bytes(),
        )
        .ok()?;
    let state_value: Value = serde_json::from_slice(&state_reply).ok()?;
    let state = state_value.get("state").filter(|state| !state.is_null())?;
    let view_reply = link
        .require(
            token_meter::SERVICE_NAME,
            token_meter::METHOD_VIEW_CONTEXT_PRESSURE,
            &json!({ "state": state }).to_string().into_bytes(),
        )
        .ok()?;
    let view: Value = serde_json::from_slice(&view_reply).ok()?;
    let value = view.get("value").unwrap_or(&view);
    let pressure = value.get("pressureTokens").and_then(Value::as_u64);
    let projected = value.get("projectedTokens").and_then(Value::as_u64);
    let window = value.get("contextWindow").and_then(Value::as_u64);
    Some((pressure?, projected, window))
}

/// Reads the token-meter measurement total: the exact numerator automatic
/// compaction compares against its threshold. `None` when the service
/// refused or answered without `totalTokens`.
pub fn fetch_context_measure(link: &HostLink, session: &str) -> Option<u64> {
    let reply = link
        .require(
            fr_wire::services::token_meter::SERVICE_NAME,
            fr_wire::services::token_meter::METHOD_MEASURE,
            &json!({ "id": session, "includeNodes": false })
                .to_string()
                .into_bytes(),
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    value.get("totalTokens").and_then(Value::as_u64)
}

/// One resolved context-pressure sample, ready to fold into the model on
/// the UI thread. Kept as plain values so the blocking service reads can
/// run on a background worker without touching the model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextPressureUpdate {
    /// The token-meter measurement total, when that face answered.
    pub measured: Option<u64>,
    /// The `contextPressure` projection's provider pressure sample.
    pub pressure: Option<u64>,
    /// The `contextPressure` projection's projected next-request tokens.
    pub projected: Option<u64>,
    /// The route's declared context window, when the projection carries it.
    pub window: Option<u64>,
}

/// Reads the footer context numerator from the token-meter measurement,
/// falling back to the `contextPressure` projection when the measurement
/// face is unavailable. This performs synchronous cross-plugin `require`
/// calls (the token-meter measurement can traverse the LLM file resolver),
/// so the UI loop must only call it on a blocking worker thread.
pub fn fetch_context_pressure_update(link: &HostLink, session: &str) -> ContextPressureUpdate {
    if let Some(total) = fetch_context_measure(link, session) {
        return ContextPressureUpdate {
            measured: Some(total),
            ..ContextPressureUpdate::default()
        };
    }
    if let Some((pressure, projected, window)) = fetch_context_pressure(link, session) {
        return ContextPressureUpdate {
            measured: None,
            pressure: Some(pressure),
            projected,
            window,
        };
    }
    ContextPressureUpdate::default()
}

/// Folds one resolved context-pressure sample into the model. A missing
/// sample leaves every field untouched, preserving the provider-usage
/// fallback.
pub const fn apply_context_pressure(model: &mut Model, update: ContextPressureUpdate) {
    if let Some(total) = update.measured {
        model.ctx_measured = Some(total);
        return;
    }
    if let Some(pressure) = update.pressure {
        model.ctx_pressure = Some(pressure);
        model.ctx_projected = update.projected;
        if model.ctx_window == 0
            && let Some(window) = update.window
        {
            model.ctx_window = window;
        }
    }
}

/// Resolves the footer context numerator from the token-meter measurement,
/// falling back to the `contextPressure` projection when the measurement
/// face is unavailable. A missing projection leaves the provider-usage
/// fallback intact.
///
/// Test-only synchronous helper; the live UI loop routes the same reads
/// through a background worker so the UI thread never parks on plugin
/// instance locks held across an approval wait.
#[cfg(test)]
pub fn resolve_context_pressure(link: &HostLink, model: &mut Model) {
    let update = fetch_context_pressure_update(link, &model.session_id);
    apply_context_pressure(model, update);
}
