// Rust guideline compliant 2026-11-09
//! `/permission`: the preset catalog read and switch (dsh
//! `permission-presets` command face; the behavior lives in the
//! permission-presets service).

use serde_json::{Value, json};

use crate::builtins::call;
use crate::types::{CommandDefinition, CommandResult, Invocation};

/// The `/permission` command definition.
#[must_use]
pub fn definition() -> CommandDefinition {
    CommandDefinition {
        definition_id: Some("fr-command-permission".to_owned()),
        name: "permission".to_owned(),
        description: "Switch the permission preset (sandbox mode + approval policy)".to_owned(),
        hint: Some("<preset>".to_owned()),
        attachments: false,
        record_input: true,
        handler: std::sync::Arc::new(handler),
    }
}

/// The `/permission` handler.
fn handler(invocation: &Invocation<'_>) -> Result<CommandResult, String> {
    let reply = call(
        invocation.host,
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_COMMAND,
        &json!({
            "agent": invocation.agent,
            "rawInput": invocation.raw_input,
        }),
    )?;
    let kind = reply
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "permission command reply lacks kind".to_owned())?;
    let text = reply
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Ok(if kind == "success" {
        CommandResult::success(text)
    } else {
        CommandResult::error(text)
    })
}
