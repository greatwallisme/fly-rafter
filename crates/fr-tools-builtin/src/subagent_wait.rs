// Rust guideline compliant 2026-12-30
//! The `wait_agent` tool body (dsh `tool-subagent-control/wait-agent.ts`).
//!
//! The body runs on the fr-tools-builtin activation so its instance lock
//! stays off the inbox wake path (`send_message` → `subagents` → `agent`):
//! it polls the caller's `inbox` projection state through the
//! session-projections relay, and checks the calling agent's liveness
//! through the live `SESSION_READ` probe.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::plugin_shell::HostLink;
use fr_wire::services::{session_persistence, session_projections, tools};

/// Method selector: the `wait_agent` tool body (mirrors
/// `fr_wire::services::builtin::METHOD_SUBAGENT_WAIT`).
pub const METHOD_SUBAGENT_WAIT: u32 = fr_wire::services::builtin::METHOD_SUBAGENT_WAIT;

/// The default wait duration (dsh `timeout_ms ?? 30_000`).
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// The minimum accepted timeout (dsh `10000`).
pub const MIN_TIMEOUT_MS: u64 = 10_000;
/// The maximum accepted timeout (dsh `3600000`).
pub const MAX_TIMEOUT_MS: u64 = 3_600_000;
/// One poll slice (the bounded wait slice; never a full-duration sleep).
const POLL_SLICE: Duration = Duration::from_millis(50);

/// The seam closures one wait polls.
pub struct WaitSeams<'a> {
    /// Whether the calling agent is still the exact live agent.
    pub live: &'a dyn Fn() -> bool,
    /// Whether new inbox input is pending at the next step.
    pub pending: &'a dyn Fn() -> Result<bool, String>,
    /// Whether the caller's execution was aborted.
    pub aborted: &'a dyn Fn() -> bool,
    /// The current epoch time in milliseconds.
    pub now_ms: &'a dyn Fn() -> u64,
    /// Waits one bounded slice.
    pub pause: &'a dyn Fn(Duration),
}

impl std::fmt::Debug for WaitSeams<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaitSeams").finish_non_exhaustive()
    }
}

/// The coded wait failure body (`AgentWaitError`).
fn error(code: &str, message: &str) -> Value {
    json!({
        "error": { "code": code, "name": "AgentWaitError", "message": message },
    })
}

/// Runs one inbox wait over the seam closures (dsh `waitForInput`).
#[must_use]
pub fn wait(timeout_ms: u64, seams: &WaitSeams<'_>) -> Value {
    let deadline = (seams.now_ms)().saturating_add(timeout_ms);
    loop {
        if (seams.aborted)() {
            return error("WAIT_UNAVAILABLE", "wait_agent was cancelled");
        }
        if !(seams.live)() {
            return error(
                "WAIT_UNAVAILABLE",
                "wait_agent requires the exact live calling agent",
            );
        }
        match (seams.pending)() {
            Ok(true) => return json!({ "value": { "timedOut": false } }),
            Ok(false) => {}
            Err(message) => return error("WAIT_UNAVAILABLE", &message),
        }
        let now = (seams.now_ms)();
        if now >= deadline {
            return json!({ "value": { "timedOut": true } });
        }
        let remaining = deadline.saturating_sub(now);
        (seams.pause)(POLL_SLICE.min(Duration::from_millis(remaining)));
    }
}

/// Serves the tool body over the copied host link.
#[must_use]
pub fn execute(link: &HostLink, call: &Value) -> Value {
    let Some(agent) = call.get("agent").and_then(Value::as_str) else {
        return error("WAIT_UNAVAILABLE", "wait_agent requires a calling agent");
    };
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let timeout_ms = match arguments.get("timeout_ms") {
        None | Some(Value::Null) => DEFAULT_TIMEOUT_MS,
        Some(value) => match value.as_u64() {
            Some(ms) if (MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&ms) => ms,
            _ => {
                return error(
                    "WAIT_INVALID_TIMEOUT",
                    "timeout_ms must be an integer from 10000 through 3600000",
                );
            }
        },
    };
    let token = call.get("token").and_then(Value::as_u64);
    let live = || probe_live(link, agent);
    let pending = || inbox_pending(link, agent);
    let aborted = || token.is_some_and(|token| probe_aborted(link, token));
    let now_ms = epoch_ms;
    let pause = |duration: Duration| std::thread::park_timeout(duration);
    wait(
        timeout_ms,
        &WaitSeams {
            live: &live,
            pending: &pending,
            aborted: &aborted,
            now_ms: &now_ms,
            pause: &pause,
        },
    )
}

/// The epoch-millisecond clock (dsh `Date.now()` carrier).
fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Whether the session is live: the `SESSION_READ` probe answers only for
/// attached sessions (a stored one refuses with the `not live` family).
fn probe_live(link: &HostLink, agent: &str) -> bool {
    let request = json!({
        "id": agent,
        "includeEvents": false,
        "includeSurface": false,
    });
    let Ok(bytes) = serde_json::to_vec(&request) else {
        return false;
    };
    match link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_READ,
        &bytes,
    ) {
        Ok(_) => true,
        Err(text) => !text.contains("is not live in this store"),
    }
}

/// Whether the caller's inbox has pending input at the next step or the
/// next turn (a completion notice queued while the caller is in this tool
/// call lands on the next turn).
fn inbox_pending(link: &HostLink, agent: &str) -> Result<bool, String> {
    let request = json!({ "id": agent, "key": "inbox" });
    let bytes = serde_json::to_vec(&request)
        .map_err(|error| format!("wait_agent inbox request encode failed: {error}"))?;
    let reply = link
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &bytes,
        )
        .map_err(|error| format!("wait_agent inbox state unavailable: {error}"))?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("wait_agent inbox reply decode failed: {error}"))?;
    let state = value.get("state").cloned().unwrap_or(Value::Null);
    let pending = |field: &str| {
        state
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    };
    Ok(pending("next-step") || pending("next-turn"))
}

/// Whether the calling tool execution was aborted (best effort: a probe
/// failure never aborts the wait).
fn probe_aborted(link: &HostLink, token: u64) -> bool {
    let Ok(bytes) = serde_json::to_vec(&json!({ "token": token })) else {
        return false;
    };
    let Ok(reply) = link.require(tools::SERVICE_NAME, tools::METHOD_ABORT_STATE, &bytes) else {
        return false;
    };
    serde_json::from_slice::<Value>(&reply)
        .ok()
        .and_then(|value| value.get("aborted").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// Serves the `wait_agent` tool body over the copied host link (`None`
/// answers the unavailable error body).
///
/// # Errors
///
/// The reply encode refusal.
pub fn serve(link: Option<&HostLink>, request: &Value) -> Result<Vec<u8>, String> {
    let reply = request.get("call").map_or_else(
        || error("WAIT_UNAVAILABLE", "wait_agent requires a calling agent"),
        |call| {
            link.map_or_else(
                || error("WAIT_UNAVAILABLE", "wait_agent requires the host link"),
                |link| execute(link, call),
            )
        },
    );
    serde_json::to_vec(&reply).map_err(|error| format!("wait_agent reply encode failed: {error}"))
}
