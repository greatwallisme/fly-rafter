// Rust guideline compliant 2026-12-30
//! The subagent listener entry points (settlement watcher, error
//! boundary, and the scoped structured-output result observer).

use super::ShellState;
use serde_json::Value;

impl ShellState {
    /// The settlement watcher's event entries (the listen map's two
    /// ids): a status flip to idle settles a resident child; an error
    /// boundary marks the failure the result fold reads.
    pub fn on_status(&self, payload: &[u8]) {
        let Ok(payload) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(session_id) = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        if payload.get("status").and_then(Value::as_str) == Some("idle") {
            self.runtime.manager.settle_child(&session_id);
        }
    }

    /// The error-boundary entry: marks the live failure (dsh
    /// `observeLocalFailure`).
    pub fn on_error(&self, payload: &[u8]) {
        let Ok(payload) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(session_id) = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        self.runtime.manager.observe_error(&session_id);
    }

    /// The authoritative-result entry: observes the scoped
    /// structured-output runtime's staged capture (dsh
    /// `attachStructuredRuntime`'s `tools/result` listener arm; the
    /// payload is the fr-tools mirror `{call, result}`).
    pub fn on_tools_result(&self, payload: &[u8]) {
        let Ok(payload) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(call) = payload.get("call") else {
            return;
        };
        let (Some(agent_id), Some(tool_name), Some(execution)) = (
            call.get("agent").and_then(Value::as_str),
            call.get("name").and_then(Value::as_str),
            call.get("token").and_then(Value::as_u64),
        ) else {
            return;
        };
        let parent_execution = call
            .get("parent")
            .and_then(Value::as_u64)
            .map(|token| token.to_string());
        let is_error = payload
            .get("result")
            .and_then(|result| result.get("kind"))
            .and_then(Value::as_str)
            == Some("failure");
        self.runtime.manager.observe_tool_result(
            agent_id,
            tool_name,
            &execution.to_string(),
            parent_execution.as_deref(),
            is_error,
        );
    }
}
