//! The `agent/status` listener (dsh `unrecorded-session-preset`): an Agent
//! composed from a preset that enters `running` records one
//! `agent-preset/selected` for a Session with no recorded preset, before
//! the Session's first turn.

use dougong_abi::{STATUS_CAPACITY, STATUS_OK, write_out};
use serde_json::Value;

use super::{AGENT_PRESET_KEY, ShellState};

/// The descriptor listen id for `agent/status` (the unrecorded-preset
/// record: a composed Agent entering `running` records its preset before
/// the first turn; dsh `unrecorded-session-preset`).
pub const EV_STATUS: u32 = 3;

/// Extracts the session id from an `agent/pre-step` or `session/disposed`
/// event payload, preserving the decode/field reason for diagnostics.
pub(super) fn payload_session(payload: &[u8]) -> Result<String, String> {
    let parsed: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("event payload is invalid: {error}"))?;
    parsed
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "event payload requires a string sessionId".to_owned())
}

impl ShellState {
    /// dsh `recordComposition` (`unrecorded-session-preset`): when an Agent
    /// composed from a preset enters `running`, a Session with no recorded
    /// preset gets one `agent-preset/selected` before its first turn; a
    /// Session that already records one, or an Agent composed from nothing,
    /// records nothing. Answers whether a record was appended.
    pub(super) fn record_composition(&self, session_id: &str) -> Result<bool, String> {
        let composed = self
            .composed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned();
        record_composition_with(
            composed,
            || self.projection_state(session_id, AGENT_PRESET_KEY),
            |agent_preset| self.append_selection(session_id, agent_preset),
        )
    }
}

/// The pure core of [`ShellState::record_composition`]: `state_of` reads
/// the `agentPreset` projection (`None`/null = unrecorded; its init is the
/// header's preset), `append` writes the durable record.
pub(super) fn record_composition_with(
    composed: Option<String>,
    state_of: impl FnOnce() -> Result<Option<Value>, String>,
    append: impl FnOnce(&str) -> Result<(), String>,
) -> Result<bool, String> {
    let Some(composed) = composed else {
        return Ok(false);
    };
    if state_of()?.is_some_and(|state| !state.is_null()) {
        return Ok(false);
    }
    append(&composed)?;
    Ok(true)
}

/// The `agent/status` payload's `(sessionId, status)` pair.
pub(super) fn payload_status(payload: &[u8]) -> Result<(String, String), String> {
    let session = payload_session(payload)?;
    let parsed: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("event payload is invalid: {error}"))?;
    let status = parsed
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| "event payload requires a string status".to_owned())?;
    Ok((session, status.to_owned()))
}

/// The `agent/status` listener body: `running` triggers the record; any
/// refusal is a stderr diagnostic (the status feed is notify-only and never
/// bails the agent's own chain).
pub(super) fn serve_status(state: &ShellState, payload: &[u8]) {
    let Ok((session, status)) = payload_status(payload) else {
        return;
    };
    // `running` is entered before `turn/start`, so the record (when one is
    // due) precedes the Session's first turn.
    if status == "running"
        && let Err(error) = state.record_composition(&session)
    {
        eprintln!("fr-agent-preset: session \"{session}\" running: preset record failed: {error}");
    }
}

/// Drops the composed-preset fact of a disposed session (the map is bounded
/// by the live sessions, not by every session ever).
pub(super) fn forget_composed(state: &ShellState, session: &str) {
    state
        .composed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session);
}

/// The notify-only listeners' empty object reply (the host buffer contract).
///
/// # Safety
///
/// `out`/`out_len` follow the host out-buffer contract for this call.
pub(super) unsafe fn empty_reply(out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    // SAFETY: the caller's host out-buffer contract.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}
