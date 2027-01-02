// Rust guideline compliant 2026-12-31
//! The production service seams.
//!
//! Every driver action crosses the fr dynamic channel through one copied
//! host link (the dsh in-process `ctx.agents` / `ctx.goals` /
//! `ctx.sessions` calls projected onto the service wire).

use fr_host_link::HostLink;
use serde_json::{Value, json};

use crate::driver::{DriverSeams, GoalView};

/// The wire-backed seams over one copied host vtable.
pub struct WireSeams {
    link: HostLink,
}

impl std::fmt::Debug for WireSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireSeams").finish_non_exhaustive()
    }
}

impl WireSeams {
    /// Wraps one copied host link.
    #[must_use]
    pub const fn new(link: HostLink) -> Self {
        Self { link }
    }

    fn encode(payload: &Value) -> Result<Vec<u8>, String> {
        serde_json::to_vec(payload).map_err(|error| format!("request encode failed: {error}"))
    }

    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = Self::encode(payload)?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply).map_err(|error| format!("reply decode failed: {error}"))
    }

    fn require_ok(&self, service: &str, method: u32, payload: &Value) -> Result<(), String> {
        let bytes = Self::encode(payload)?;
        self.link.require(service, method, &bytes).map(|_| ())
    }

    /// Calls one goals method and unwraps the `{error: {code, message}}`
    /// domain envelope the service returns on its success channel.
    fn goals_call(&self, method: u32, payload: &Value) -> Result<Value, String> {
        let reply = self.call(fr_wire::services::goals::SERVICE_NAME, method, payload)?;
        if let Some(error) = reply.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("goal domain refusal")
                .to_owned();
            return Err(message);
        }
        Ok(reply)
    }

    /// Calls one agent method, unwrapping the host `{"error": ...}` detail
    /// into the refusal text (the fr-tools-builtin schedule precedent).
    fn agent_call(&self, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = Self::encode(payload)?;
        let reply = self
            .link
            .require(fr_wire::services::agent::SERVICE_NAME, method, &bytes)?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("agent reply decode failed: {error}"))?;
        if let Some(error) = parsed.get("error") {
            let message = error
                .as_str()
                .map(str::to_owned)
                .or_else(|| {
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| error.to_string());
            return Err(message);
        }
        Ok(parsed)
    }

    fn agent_ok(&self, method: u32, payload: &Value) -> Result<(), String> {
        self.agent_call(method, payload).map(|_| ())
    }
}

impl DriverSeams for WireSeams {
    fn agent_list(&self) -> Result<Vec<String>, String> {
        let reply = self.agent_call(fr_wire::services::agent::METHOD_LIST, &json!({}))?;
        Ok(reply
            .get("sessionIds")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }

    fn agent_status(&self, session: &str) -> Option<String> {
        let live = self
            .agent_call(
                fr_wire::services::agent::METHOD_LIVE,
                &json!({ "sessionId": session }),
            )
            .ok()?;
        if live.get("live").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let reply = self
            .agent_call(
                fr_wire::services::agent::METHOD_STATUS,
                &json!({ "sessionId": session }),
            )
            .ok()?;
        reply
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        self.agent_ok(
            fr_wire::services::agent::METHOD_FOLLOWUP,
            &json!({ "sessionId": session, "message": message }),
        )
    }

    fn cancel(&self, session: &str, cause: &Value, keep_inbox: bool) -> Result<(), String> {
        self.agent_ok(
            fr_wire::services::agent::METHOD_CANCEL,
            &json!({
                "sessionId": session,
                "cause": cause,
                "keepInbox": keep_inbox,
            }),
        )
    }

    fn inbox_remove(&self, session: &str, message_id: &str) -> Result<(), String> {
        self.agent_ok(
            fr_wire::services::agent::METHOD_INBOX_MUTATE,
            &json!({
                "sessionId": session,
                "itemId": message_id,
                "action": { "kind": "remove" },
            }),
        )
    }

    fn prepend(&self, session: &str, message: &Value) -> Result<(), String> {
        self.agent_ok(
            fr_wire::services::agent::METHOD_INBOX_PREPEND,
            &json!({ "sessionId": session, "message": message, "wakeup": true }),
        )
    }

    fn flush(&self, session: &str) -> Result<(), String> {
        self.require_ok(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_FLUSH,
            &json!({ "id": session }),
        )
    }

    fn goals_get(&self, session: &str) -> Result<Option<GoalView>, String> {
        let reply = self.goals_call(
            fr_wire::services::goals::METHOD_GET,
            &json!({ "agent": session }),
        )?;
        match reply.get("goal") {
            None | Some(Value::Null) => Ok(None),
            Some(goal) => GoalView::from_wire(goal)
                .map(Some)
                .ok_or_else(|| "goal view is malformed".to_owned()),
        }
    }

    fn goals_disarm(&self, session: &str) -> Result<(), String> {
        self.goals_call(
            fr_wire::services::goals::METHOD_DISARM,
            &json!({ "agent": session }),
        )
        .map(|_| ())
    }

    fn goals_pause(&self, session: &str, id: &str, revision: i64) -> Result<(), String> {
        self.goals_call(
            fr_wire::services::goals::METHOD_PAUSE,
            &json!({ "agent": session, "id": id, "revision": revision }),
        )
        .map(|_| ())
    }

    fn goals_block(
        &self,
        session: &str,
        id: &str,
        revision: i64,
        code: &str,
        message: &str,
    ) -> Result<(), String> {
        self.goals_call(
            fr_wire::services::goals::METHOD_BLOCK,
            &json!({
                "agent": session,
                "id": id,
                "revision": revision,
                "code": code,
                "message": message,
            }),
        )
        .map(|_| ())
    }

    fn subagent_progressing(&self, session: &str) -> Result<bool, String> {
        let reply = self.call(
            fr_wire::services::subagents::SERVICE_NAME,
            fr_wire::services::subagents::METHOD_WAIT_FOR_CHILDREN,
            &json!({ "sessionId": session }),
        )?;
        Ok(reply
            .get("progressing")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    fn warn(&self, message: &str) {
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "fr-goal-round-driver: {message}");
    }
}
