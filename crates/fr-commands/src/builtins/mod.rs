// Rust guideline compliant 2026-11-09
//! The five built-in commands and their shared service-call helpers.

pub mod compact;
pub mod feedback;
pub mod goal;
pub mod permission;
pub mod plan;

use serde_json::{Value, json};

use crate::registry::Registry;
use crate::types::{CommandDefinition, CommandHost};

/// The feedback domain's log-only event type.
pub const FEEDBACK_EVENT: &str = "feedback/record";

/// One service operation's failure: a domain refusal (mapped to the
/// command's fixed guidance) or a transport failure (propagated).
#[derive(Debug, Clone)]
pub enum OpError {
    /// The service answered its structured error envelope.
    Domain,
    /// The transport or decode refusal.
    Transport(String),
}

/// One service reply: the domain value or its structured error envelope.
#[derive(Debug, Clone)]
pub enum Reply {
    /// The service's value body.
    Value(Value),
    /// A domain refusal (`{"error": {code, message, name}}`).
    Domain(Value),
}

impl Reply {
    /// Classifies an envelope reply.
    #[must_use]
    pub fn of(value: Value) -> Self {
        if value.get("error").is_some_and(Value::is_object) {
            Self::Domain(value)
        } else {
            Self::Value(value)
        }
    }

    /// The value body, or the domain error's message.
    ///
    /// # Errors
    ///
    /// The domain error's rendered message.
    pub fn value(self) -> Result<Value, String> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Domain(value) => Err(value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("command service refused the call")
                .to_owned()),
        }
    }
}

/// Performs one service call and decodes its JSON reply.
///
/// # Errors
///
/// The transport refusal, the encode failure, or the decode failure.
pub fn call(
    host: &dyn CommandHost,
    service: &str,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("command service payload encode failed: {error}"))?;
    let reply = host.require(service, method, &bytes)?;
    serde_json::from_slice(&reply)
        .map_err(|error| format!("command service reply decode failed: {error}"))
}

/// Sends one user message through the agent service (the goal/plan
/// attachment carriers).
///
/// # Errors
///
/// The transport refusal or a non-envelope refusal body.
pub fn send_user_message(
    host: &dyn CommandHost,
    session: &str,
    method: u32,
    content: &[Value],
    source: &Value,
) -> Result<(), String> {
    call(
        host,
        fr_wire::services::agent::SERVICE_NAME,
        method,
        &json!({
            "sessionId": session,
            "message": {
                "role": "user",
                // The inbox splice validation requires a stable message id.
                "id": uuid::Uuid::new_v4().to_string(),
                "content": content,
                "source": source,
            },
        }),
    )
    .map(|_| ())
}

/// Every built-in definition, in registration order.
#[must_use]
pub fn definitions() -> Vec<CommandDefinition> {
    vec![
        goal::definition(),
        compact::definition(),
        feedback::definition(),
        permission::definition(),
        plan::definition(),
    ]
}

/// Registers every built-in into the global layer, calling `on_change`
/// once per successful registration (the `commands/change` broadcast).
///
/// # Errors
///
/// A duplicate or validation refusal.
pub fn register_builtins_with(
    registry: &mut Registry,
    mut on_change: impl FnMut(),
) -> Result<(), String> {
    for definition in definitions() {
        registry.register_global(definition)?;
        on_change();
    }
    Ok(())
}

/// Registers every built-in into the global layer.
///
/// # Errors
///
/// A duplicate or validation refusal.
pub fn register_builtins(registry: &mut Registry) -> Result<(), String> {
    register_builtins_with(registry, || ())
}

#[cfg(test)]
mod tests {
    /// The built-in surface is exactly the five dsh commands — no
    /// credential/login command exists (spec: TUI bundle 挂行与无命令面).
    #[test]
    fn credential_surface_tui_has_no_command() {
        let names: Vec<String> = super::definitions()
            .iter()
            .map(|definition| definition.name.clone())
            .collect();
        assert_eq!(
            names,
            vec!["goal", "compact", "feedback", "permission", "plan"],
            "no credential command joins the built-in surface"
        );
    }
}
