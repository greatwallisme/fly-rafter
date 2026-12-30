// Rust guideline compliant 2026-12-30
//! The tool-facing execute/render arms and the section/identity context
//! providers (the 0.4 subagent tool surface).

use super::{ShellState, delegation_start_body, error_text, provider_for, require_json};
use crate::wire;
use serde_json::{Value, json};

impl ShellState {
    /// Resolves the model's `agent_preset` choice against the configured
    /// default and allowlist (dsh `SubagentPresetSelection.resolve`).
    ///
    /// # Errors
    ///
    /// `PRESET_SELECTION_DISABLED` or `PRESET_NOT_ALLOWED`.
    fn resolve_agent_preset(
        &self,
        args: &Value,
        fork: bool,
    ) -> Result<Option<String>, crate::domain::SubagentError> {
        let requested = args.get("agent_preset").and_then(Value::as_str);
        if fork {
            // Fork inherits the parent's preset and never selects one.
            return match requested {
                Some(_) => Err(crate::domain::SubagentError::new(
                    "PRESET_SELECTION_DISABLED",
                    "agent_preset selection is disabled for this tool instance",
                )),
                None => Ok(None),
            };
        }
        let Some(requested) = requested else {
            return Ok(self.agent_preset.clone());
        };
        let Some(choices) = &self.allowed_agent_presets else {
            return Err(crate::domain::SubagentError::new(
                "PRESET_SELECTION_DISABLED",
                "agent_preset selection is disabled for this tool instance",
            ));
        };
        if !choices.iter().any(|choice| choice == requested) {
            return Err(crate::domain::SubagentError::new(
                "PRESET_NOT_ALLOWED",
                format!("agent_preset must be one of: {}", choices.join(", ")),
            ));
        }
        Ok(Some(requested.to_owned()))
    }
    /// The three tool execute arms: the two delegation tools, the
    /// adjacent-messaging tool, and the interrupt tool.
    ///
    /// # Errors
    ///
    /// The missing-field refusal or the coded domain refusal.
    pub(super) fn tool_execute(&self, method: u32, request: &Value) -> Result<Value, String> {
        // The tools pipeline's execute frame is `{call: WireExecution}` —
        // the caller is `call.agent` and the parsed arguments are
        // `call.arguments`.
        let call = request
            .get("call")
            .ok_or_else(|| "subagent tool execute frame requires call".to_owned())?;
        let caller = call
            .get("agent")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagent tool requires a calling agent".to_owned())?;
        match method {
            wire::METHOD_SUBAGENT_TOOL_EXECUTE | wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE => {
                let provider = provider_for(method, &self.default_provider);
                let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                let prompt = args
                    .get("prompt")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent payload requires prompt".to_owned())?;
                let description = args
                    .get("description")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent payload requires description".to_owned())?;
                let fork = method == wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE;
                let preset = match self.resolve_agent_preset(&args, fork) {
                    Ok(preset) => preset,
                    Err(error) => return Ok(tool_error(&error)),
                };
                let body = delegation_start_body(
                    provider,
                    caller,
                    &args,
                    prompt,
                    description,
                    self.runtime.resolve_max_depth(),
                    preset.as_deref(),
                );
                match self.runtime.start(&body) {
                    Ok(reply) => {
                        let name = reply
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        // The canonical tool value matches the declared
                        // output schema (the activation contract).
                        Ok(json!({ "value": { "kind": "activation", "name": name } }))
                    }
                    Err(error) => Ok(tool_error(&error)),
                }
            }
            wire::METHOD_SEND_MESSAGE_TOOL_EXECUTE => {
                let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                let agent = args
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "send_message payload requires agent".to_owned())?;
                let message = args
                    .get("message")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "send_message payload requires message".to_owned())?;
                let target = match self.runtime.manager.resolve_name(caller, agent) {
                    Ok(target) => target,
                    Err(error) => return Ok(tool_error(&error)),
                };
                match self.runtime.send(&json!({
                    "sender": caller,
                    "targetId": target,
                    "content": [{ "type": "text", "text": message }],
                })) {
                    Ok(reply) => Ok(json!({ "value": reply })),
                    Err(error) => Ok(tool_error(&error)),
                }
            }
            _ => {
                let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                let agent = args
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "interrupt_agent payload requires agent".to_owned())?;
                let target = match self.runtime.manager.resolve_name(caller, agent) {
                    Ok(target) => target,
                    Err(error) => return Ok(tool_error(&error)),
                };
                match self.runtime.interrupt(&json!({
                    "targetSessionId": target,
                    "authority": { "kind": "ancestor", "agent": caller },
                })) {
                    Ok(reply) => Ok(json!({ "value": reply })),
                    Err(error) => Ok(tool_error(&error)),
                }
            }
        }
    }

    /// The `tool:subagent` section text provider arm: the 0.4 guidance
    /// template with the scope's visible delegation tool names and the
    /// configured concurrency limit.
    ///
    /// # Errors
    ///
    /// The assemble-context shape refusal from the shared session reader.
    pub(super) fn delegation_section_text(&self, request: &Value) -> Result<Value, String> {
        let session_id = fr_wire::context::context_session(request)?;
        let visible = self.visible_delegation_names(session_id.as_deref());
        Ok(Value::String(crate::tools::delegation_section_text(
            &visible,
            self.max_active,
        )))
    }

    /// The visible delegation tool names for one scope: the configured
    /// tool name and the fork twin filtered by the tools service's
    /// available set (a failed probe falls back to the registered pair).
    pub(super) fn visible_delegation_names(&self, session_id: Option<&str>) -> Vec<String> {
        let available = session_id.and_then(|session| {
            let reply = require_json(
                self.outbound,
                fr_wire::services::tools::SERVICE_NAME,
                fr_wire::services::tools::METHOD_AVAILABLE_NAMES,
                &json!({ "agent": session }),
            )
            .ok()?;
            let names = reply.get("names").and_then(Value::as_array)?;
            Some(
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<std::collections::BTreeSet<_>>(),
            )
        });
        available.map_or_else(
            || self.delegation_tool_names.clone(),
            |available| {
                self.delegation_tool_names
                    .iter()
                    .filter(|name| available.contains(*name))
                    .cloned()
                    .collect()
            },
        )
    }

    /// The `subagent:identity` context provider arm (dsh
    /// `tool-subagent-control`): the caller's collaboration-tree names
    /// and messaging guidance, or the unavailable-root fallback.
    ///
    /// # Errors
    ///
    /// The assemble-context shape refusal or a non-unauthorized root read
    /// failure.
    pub(super) fn identity_context_text(&self, request: &Value) -> Result<Value, String> {
        let session_id = fr_wire::context::context_session(request)?;
        let Some(session_id) = session_id else {
            return Ok(Value::String(String::new()));
        };
        match self.runtime.manager.names_of(&session_id) {
            Ok(names) => Ok(Value::String(crate::tools::identity_text(
                Some(&names),
                &session_id,
            ))),
            Err(error) if error.code == "UNAUTHORIZED" => Ok(Value::String(
                crate::tools::identity_text(None, &session_id),
            )),
            Err(error) => Err(error_text(&error)),
        }
    }
}

/// The coded tool failure arm (dsh `HarnessError` parity): the code stays
/// routable through the tools pipeline.
pub(super) fn tool_error(error: &crate::domain::SubagentError) -> Value {
    json!({
        "error": {
            "code": error.code,
            "name": "SubagentError",
            "message": error.message,
        },
    })
}

/// The four tool render arms (dsh `render` callbacks): the activation
/// pair reads `value.name`; the messaging pair reads `args.agent`; the
/// listing arm renders the capacity + agents object.
pub(super) fn tool_render(method: u32, request: &Value) -> Value {
    match method {
        wire::METHOD_SUBAGENT_TOOL_RENDER | wire::METHOD_SUBAGENT_FORK_TOOL_RENDER => {
            let value = request.get("value").cloned().unwrap_or_else(|| json!({}));
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            json!(crate::tools::render_activation(name))
        }
        wire::METHOD_SEND_MESSAGE_TOOL_RENDER => {
            let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
            let agent = args
                .get("agent")
                .and_then(Value::as_str)
                .unwrap_or_default();
            json!(crate::tools::render_delivered(agent))
        }
        wire::METHOD_INTERRUPT_TOOL_RENDER => {
            let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
            let agent = args
                .get("agent")
                .and_then(Value::as_str)
                .unwrap_or_default();
            json!(crate::tools::render_interrupt(agent))
        }
        wire::METHOD_LIST_AGENTS_TOOL_RENDER => {
            // The render arm consumes the execute arm's capacity + agents
            // object (dsh `render(args, value)`).
            let value = request.get("value").cloned().unwrap_or_else(|| json!({}));
            json!([{
                "type": "text",
                "text": crate::control::render_list_agents(&value),
            }])
        }
        _ => {
            let value = request.get("value").cloned().unwrap_or_else(|| json!([]));
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            json!([{ "type": "text", "text": text }])
        }
    }
}
