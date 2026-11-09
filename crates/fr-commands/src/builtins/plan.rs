// Rust guideline compliant 2026-11-09
//! `/plan`: enter or leave plan mode (dsh `plan-mode` command face; the
//! pending selection and narration live in the plan-mode controller).

use serde_json::{Value, json};

use crate::builtins::{call, send_user_message};
use crate::types::{CommandDefinition, CommandResult, Invocation};

/// The `/plan off` attachment refusal (dsh verbatim).
pub const ATTACHMENT_REJECT: &str = "Attachments cannot accompany /plan off.";

/// The `/plan` command definition.
#[must_use]
pub fn definition() -> CommandDefinition {
    CommandDefinition {
        definition_id: Some("fr-command-plan".to_owned()),
        name: "plan".to_owned(),
        description: "Enter or leave plan mode".to_owned(),
        hint: Some("[off|message]".to_owned()),
        attachments: true,
        record_input: true,
        handler: std::sync::Arc::new(handler),
    }
}

/// Selects the target state and returns the controller's outcome word.
fn set(invocation: &Invocation<'_>, active: bool) -> Result<String, String> {
    let reply = call(
        invocation.host,
        fr_wire::services::plan_mode::SERVICE_NAME,
        fr_wire::services::plan_mode::METHOD_SET,
        &json!({ "agent": invocation.agent, "active": active }),
    )?;
    reply
        .get("outcome")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "plan-mode set reply lacks outcome".to_owned())
}

/// Reads the logged mode.
fn logged_active(invocation: &Invocation<'_>) -> Result<bool, String> {
    let reply = call(
        invocation.host,
        fr_wire::services::plan_mode::SERVICE_NAME,
        fr_wire::services::plan_mode::METHOD_GET,
        &json!({ "agent": invocation.agent }),
    )?;
    Ok(reply
        .get("active")
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

/// The `/plan` handler.
fn handler(invocation: &Invocation<'_>) -> Result<CommandResult, String> {
    let message = invocation.raw_input.trim();
    if message == "off" && !invocation.attachments.is_empty() {
        return Ok(CommandResult::error(ATTACHMENT_REJECT));
    }
    if message == "off" {
        let outcome = set(invocation, false)?;
        return Ok(match outcome.as_str() {
            "committed" => CommandResult::success("Plan mode off."),
            "queued" => CommandResult::success("Leaving plan mode (applies from the next step)."),
            "cancelled" => CommandResult::success("Plan mode entry cancelled."),
            "noop" => {
                if logged_active(invocation)? {
                    CommandResult::success("Leaving plan mode (applies from the next step).")
                } else {
                    CommandResult::success("Plan mode is already inactive.")
                }
            }
            other => {
                return Err(format!(
                    "plan-mode set returned unknown outcome \"{other}\""
                ));
            }
        });
    }
    let outcome = set(invocation, true)?;
    if !message.is_empty() || !invocation.attachments.is_empty() {
        let mut content = invocation.attachments.to_vec();
        if !message.is_empty() {
            content.push(json!({ "type": "text", "text": message }));
        }
        send_user_message(
            invocation.host,
            invocation.agent,
            fr_wire::services::agent::METHOD_STEER,
            &content,
            &json!({ "kind": "user" }),
        )?;
    }
    Ok(match outcome.as_str() {
        "committed" => CommandResult::success("Plan mode on. Use /plan off to leave."),
        "queued" => CommandResult::success(
            "Entering plan mode (applies from the next step). Use /plan off to leave.",
        ),
        other => {
            return Err(format!(
                "plan-mode set returned unknown outcome \"{other}\""
            ));
        }
    })
}
