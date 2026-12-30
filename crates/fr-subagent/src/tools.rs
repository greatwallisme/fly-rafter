// Rust guideline compliant 2026-12-30
//! The model-facing subagent tool definitions (dsh 0.4.0-rc.1
//! `tool-subagent`, `tool-subagent-control`, and `list-models.ts` 1:1).
//!
//! The schema shapes, the verbatim descriptions, the render arms, and
//! the execution bodies over the runtime face. The definitions here are
//! pure data plus thin manager calls so the definition-level pins bind
//! without a loaded composition.

use serde_json::{Value, json};

use crate::manager::ConfiguredDepth;
use crate::tool_texts_v4 as texts;
use crate::wire;

/// The delegation execution mode (the dsh `isConcurrencySafe` faces):
/// `subagent` is parallel-safe; every control and discovery tool is
/// exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Sibling calls may overlap.
    Parallel,
    /// One call at a time, fail-closed.
    Exclusive,
}

/// One registered tool definition (the dsh `defineTool` wire form).
#[derive(Debug, Clone)]
pub struct ToolDefinition {
    /// The model-facing name.
    pub name: String,
    /// The model-facing description.
    pub description: String,
    /// The raw JSON-Schema parameters object.
    pub parameters: Value,
    /// The canonical output contract.
    pub output_schema: Value,
    /// The execution-mode classification.
    pub mode: ExecutionMode,
}

/// The inputs that derive one delegation tool's 0.4 definition.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "1:1 port of the dsh tool-subagent config flags; the flags travel as one configuration unit"
)]
pub struct DelegationSpec<'a> {
    /// The model-facing tool name (`subagent` or the configured name).
    pub name: &'a str,
    /// Whether the tool delegates to the fork (inherited-context) provider.
    pub fork: bool,
    /// Whether the provider seeds the parent conversation.
    pub inherits_parent_context: bool,
    /// Whether the provider is a local continuable backend.
    pub continuable: bool,
    /// Whether this instance exposes optional route fields.
    pub model_selection: bool,
    /// Whether this instance registers `list_subagent_models`.
    pub model_discovery: bool,
    /// The advertised preset ids (`allowedAgentPresets`).
    pub preset_choices: Option<&'a [String]>,
    /// The default preset id (`agentPreset`).
    pub preset_default: Option<&'a str>,
}

/// Builds the delegation tool definition (`subagent`/`subagent_fork`).
#[must_use]
pub fn delegation_definition(spec: &DelegationSpec<'_>) -> ToolDefinition {
    ToolDefinition {
        name: spec.name.to_owned(),
        description: texts::delegation_description(
            spec.inherits_parent_context,
            spec.continuable,
            spec.model_selection,
        ),
        parameters: texts::delegation_parameters(
            spec.fork,
            spec.preset_choices,
            spec.preset_default,
            spec.model_selection,
            spec.model_discovery,
        ),
        output_schema: texts::activation_output_schema(),
        mode: ExecutionMode::Parallel,
    }
}

/// The `send_message` definition (dsh tool-subagent-control, verbatim).
#[must_use]
pub fn send_message_definition() -> ToolDefinition {
    ToolDefinition {
        name: "send_message".to_owned(),
        description: texts::SEND_MESSAGE_DESCRIPTION.to_owned(),
        parameters: texts::send_message_parameters(),
        output_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "messageId": { "type": "string" },
            },
            "required": ["messageId"],
        }),
        mode: ExecutionMode::Exclusive,
    }
}

/// The `interrupt_agent` definition (dsh tool-subagent-control, verbatim).
#[must_use]
pub fn interrupt_agent_definition() -> ToolDefinition {
    ToolDefinition {
        name: "interrupt_agent".to_owned(),
        description: texts::INTERRUPT_AGENT_DESCRIPTION.to_owned(),
        parameters: texts::interrupt_agent_parameters(),
        output_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "accepted": { "type": "boolean" },
            },
            "required": ["accepted"],
        }),
        mode: ExecutionMode::Exclusive,
    }
}

/// The `list_agents` definition (dsh list-agents.ts, verbatim).
#[must_use]
pub fn list_agents_definition() -> ToolDefinition {
    ToolDefinition {
        name: "list_agents".to_owned(),
        description: texts::LIST_AGENTS_DESCRIPTION.to_owned(),
        parameters: json!({ "type": "object", "properties": {} }),
        output_schema: texts::list_agents_output_schema(),
        mode: ExecutionMode::Exclusive,
    }
}

/// The `wait_agent` definition (dsh wait-agent.ts, verbatim).
#[must_use]
pub fn wait_agent_definition() -> ToolDefinition {
    ToolDefinition {
        name: "wait_agent".to_owned(),
        description: texts::WAIT_AGENT_DESCRIPTION.to_owned(),
        parameters: texts::wait_agent_parameters(),
        output_schema: texts::wait_agent_output_schema(),
        mode: ExecutionMode::Exclusive,
    }
}

/// The `list_subagent_models` definition (dsh list-models.ts, verbatim).
#[must_use]
pub fn list_subagent_models_definition() -> ToolDefinition {
    ToolDefinition {
        name: "list_subagent_models".to_owned(),
        description: texts::LIST_SUBAGENT_MODELS_DESCRIPTION.to_owned(),
        parameters: texts::list_subagent_models_parameters(),
        output_schema: json!({ "type": "string" }),
        mode: ExecutionMode::Exclusive,
    }
}

/// One catalog model line (`${provider}/${id} — ${name}[: description]`).
fn model_line(provider: &str, model: &Value) -> String {
    let id = model.get("id").and_then(Value::as_str).unwrap_or_default();
    let name = model
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut line = format!("{provider}/{id} — {name}");
    if let Some(description) = model.get("description").and_then(Value::as_str) {
        line.push_str(": ");
        line.push_str(description);
    }
    line
}

/// The advisory LLM route discovery behind `list_subagent_models`
/// (dsh `list-models.ts`): authorized providers, one provider's
/// authorized models, or one exact model's reasoning efforts.
///
/// `policy` is the Host allowlist (`None` when the setting is disabled,
/// which permits only the current parent route).
///
/// # Errors
///
/// `INVALID_ARGS`, `MODEL_ROUTE_NOT_ALLOWED`, `LLM_PROVIDER_NOT_FOUND`,
/// `MODEL_UNAVAILABLE` (the verbatim dsh texts).
#[expect(
    clippy::too_many_lines,
    reason = "the three catalog answer arms share one argument parse"
)]
pub fn list_subagent_models(
    require: &dyn Fn(&str, u32, &Value) -> Result<Value, String>,
    arguments: &Value,
    policy: Option<&[crate::model_selection::AllowedRoute]>,
    parent_selection: Option<&crate::manager::ChildRoute>,
) -> Result<String, crate::domain::SubagentError> {
    use crate::domain::SubagentError;
    use crate::model_selection::AllowedRoute;
    let selection_enabled = policy.is_some();
    let routes: Vec<AllowedRoute> = match policy {
        Some(routes) => routes.to_vec(),
        None => match parent_selection {
            Some(selection)
                if selection.provider.as_deref().is_some_and(|p| !p.is_empty())
                    && selection.model.as_deref().is_some_and(|m| !m.is_empty()) =>
            {
                vec![AllowedRoute {
                    provider: selection.provider.clone().unwrap_or_default(),
                    model: selection.model.clone().unwrap_or_default(),
                }]
            }
            _ => {
                return Err(SubagentError::new(
                    "MODEL_UNAVAILABLE",
                    "cannot discover child LLM routes without a parent provider and model",
                ));
            }
        },
    };
    let provider = arguments.get("provider").and_then(Value::as_str);
    let model = arguments.get("model").and_then(Value::as_str);
    if model.is_some() && provider.is_none() {
        return Err(SubagentError::new(
            "INVALID_ARGS",
            "`model` requires `provider`",
        ));
    }
    let require_json = |method: u32, body: &Value| -> Result<Value, SubagentError> {
        require(fr_wire::services::llm::SERVICE_NAME, method, body)
            .map_err(|detail| SubagentError::new("MODEL_UNAVAILABLE", detail))
    };
    let reply = require_json(fr_wire::services::llm::METHOD_LIST_PROVIDERS, &json!({}))?;
    let providers = reply
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let allowed_providers = |id: &str| routes.iter().any(|route| route.provider == id);
    let Some(provider) = provider else {
        let listed: Vec<&Value> = providers
            .iter()
            .filter(|candidate| {
                candidate
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(allowed_providers)
            })
            .collect();
        if listed.is_empty() {
            return Ok("(no LLM providers)".to_owned());
        }
        return Ok(listed
            .iter()
            .map(|candidate| {
                let id = candidate
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let name = candidate
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                format!("{id} — {name}")
            })
            .collect::<Vec<_>>()
            .join("\n"));
    };
    if provider.is_empty() {
        return Err(SubagentError::new(
            "INVALID_ARGS",
            "`provider` must be non-empty",
        ));
    }
    if !allowed_providers(provider) {
        return Err(SubagentError::new(
            "MODEL_ROUTE_NOT_ALLOWED",
            format!(
                "LLM provider \"{provider}\" is not allowed by the current subagent model selection setting"
            ),
        ));
    }
    if !providers
        .iter()
        .any(|candidate| candidate.get("id").and_then(Value::as_str) == Some(provider))
    {
        let available: Vec<&str> = providers
            .iter()
            .filter_map(|candidate| candidate.get("id").and_then(Value::as_str))
            .filter(|id| allowed_providers(id))
            .collect();
        let available = if available.is_empty() {
            "(none)".to_owned()
        } else {
            available.join(", ")
        };
        return Err(SubagentError::new(
            "LLM_PROVIDER_NOT_FOUND",
            format!(
                "LLM provider \"{provider}\" is not registered; available providers: {available}"
            ),
        ));
    }
    let allowed_models: Vec<&str> = routes
        .iter()
        .filter(|route| route.provider == provider)
        .map(|route| route.model.as_str())
        .collect();
    let Some(model) = model else {
        if selection_enabled {
            let reply = require_json(
                fr_wire::services::llm::METHOD_LIST_MODELS,
                &json!({ "provider": provider }),
            )?;
            let models: Vec<Value> = reply
                .get("models")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|candidate| {
                    candidate
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| allowed_models.contains(&id))
                })
                .collect();
            if models.is_empty() {
                return Ok(format!("(no advertised models for {provider})"));
            }
            return Ok(models
                .iter()
                .map(|candidate| model_line(provider, candidate))
                .collect::<Vec<_>>()
                .join("\n"));
        }
        let Some(first) = allowed_models.first() else {
            return Ok(format!("(no advertised models for {provider})"));
        };
        let info = require_json(
            fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
            &json!({ "provider": provider, "model": first }),
        )?;
        return Ok(model_line(provider, &info));
    };
    if model.is_empty() {
        return Err(SubagentError::new(
            "INVALID_ARGS",
            "`model` must be non-empty",
        ));
    }
    if !allowed_models.contains(&model) {
        return Err(SubagentError::new(
            "MODEL_ROUTE_NOT_ALLOWED",
            format!(
                "child LLM route \"{provider}/{model}\" is not allowed by the current subagent model selection setting"
            ),
        ));
    }
    let info = require_json(
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        &json!({ "provider": provider, "model": model }),
    )?;
    let default = info
        .pointer("/reasoning/defaultEffort")
        .and_then(Value::as_str);
    let efforts: Vec<String> = info
        .pointer("/reasoning/efforts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|effort| {
            let id = effort.get("id").and_then(Value::as_str).unwrap_or_default();
            let mut line = format!(
                "{id}{} — {}",
                if default == Some(id) {
                    " (default)"
                } else {
                    ""
                },
                effort
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            );
            if let Some(description) = effort.get("description").and_then(Value::as_str) {
                line.push_str(": ");
                line.push_str(description);
            }
            line
        })
        .collect();
    let efforts = if efforts.is_empty() {
        "(no advertised reasoning efforts)".to_owned()
    } else {
        efforts.join("\n")
    };
    Ok(format!(
        "{}\nReasoning efforts:\n{efforts}",
        model_line(provider, &info)
    ))
}

/// The `subagent` render arm (dsh: `started subagent <name>`).
#[must_use]
pub fn render_activation(name: &str) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": format!("started subagent {name}"),
    })]
}

/// The `send_message` render arm (dsh: `message delivered to agent <agent>`).
#[must_use]
pub fn render_delivered(agent: &str) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": format!("message delivered to agent {agent}"),
    })]
}

/// The `interrupt_agent` render arm (dsh: `interrupt requested for agent <agent>`).
#[must_use]
pub fn render_interrupt(agent: &str) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": format!("interrupt requested for agent {agent}"),
    })]
}

/// The `wait_agent` render arm (dsh: `JSON.stringify(value)`).
#[must_use]
pub fn render_wait(value: &Value) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned()),
    })]
}

/// The delegation-batch system-prompt section text for the visible
/// delegation tool names and the configured concurrency limit (dsh
/// `tool:subagent` guidance template).
#[must_use]
pub fn delegation_section_text(visible_names: &[String], max_active: u64) -> String {
    texts::guidance_text(visible_names, max_active)
}

/// The depth-context text at the cap (dsh `tool:subagent:depth` text).
///
/// Empty below the cap, and empty when the provider owns the budget:
/// dsh returns `''` for an `undefined` cap rather than announcing a cap
/// of zero.
#[must_use]
pub fn depth_context_text(tool_name: &str, depth: u64, max_depth: Option<u64>) -> String {
    let Some(max_depth) = max_depth else {
        return String::new();
    };
    if depth < max_depth {
        return String::new();
    }
    format!(
        "Delegation depth for `{tool_name}`: current {depth}, maximum {max_depth}, remaining \
         levels 0. Do not call `{tool_name}` at this depth; carry out the work directly."
    )
}

/// The `subagent:identity` context text (dsh `tool-subagent-control`):
/// the member's name and creator in the collaboration tree, or the
/// unavailable-root fallback carrying the raw agent id.
#[must_use]
pub fn identity_text(names: Option<&crate::manager::MemberNames>, agent_id: &str) -> String {
    let encoded = |value: &str| serde_json::to_string(value).unwrap_or_default();
    let Some(names) = names else {
        return format!(
            "{}{}{}",
            texts::IDENTITY_UNAVAILABLE_PREFIX,
            encoded(agent_id),
            texts::IDENTITY_UNAVAILABLE_SUFFIX
        );
    };
    let mut text = names.parent.as_ref().map_or_else(
        || {
            format!(
                "{}{}.",
                texts::IDENTITY_ROOT_PREFIX,
                encoded(&names.self_name)
            )
        },
        |parent| {
            format!(
                "{}{}{}{}{}{}.",
                texts::IDENTITY_SUBAGENT_PREFIX,
                encoded(parent),
                texts::IDENTITY_NAME_SEPARATOR,
                encoded(&names.self_name),
                texts::IDENTITY_TREE_ROOT_PREFIX,
                encoded(texts::ROOT_AGENT_NAME)
            )
        },
    );
    let mut guidance = vec![texts::IDENTITY_GUIDANCE_MESSAGE.to_owned()];
    if names.parent.is_some() {
        guidance.push(texts::IDENTITY_GUIDANCE_RESULT.to_owned());
    }
    guidance.push(texts::IDENTITY_GUIDANCE_LIST.to_owned());
    text.push_str("\n\n");
    text.push_str(&guidance.join("\n"));
    text
}

/// The mount-time provider configuration assertion (dsh
/// `assertSubagentProviderConfiguration`): a numeric maxDepth requires
/// the depthLimit capability.
///
/// # Errors
///
/// The verbatim mount refusal.
pub fn assert_provider_configuration(
    provider_name: &str,
    capabilities: crate::manager::Capabilities,
    tool_depth: ConfiguredDepth,
    host_max_depth: u64,
    wants_model_selection: bool,
    wants_agent_options: bool,
) -> Result<(), String> {
    if tool_depth.resolve(host_max_depth).is_some() && !capabilities.depth_limit {
        return Err(format!(
            "tool-subagent: provider \"{provider_name}\" cannot enforce maxDepth (no depthLimit \
             capability) — set maxDepth: 'provider-managed' to leave the recursion budget to the \
             provider"
        ));
    }
    if wants_model_selection && !capabilities.agent_options {
        return Err(format!(
            "tool-subagent: provider \"{provider_name}\" does not support child model selection"
        ));
    }
    if wants_agent_options && !capabilities.agent_options {
        return Err(format!(
            "tool-subagent: provider \"{provider_name}\" does not support child agentOptions"
        ));
    }
    Ok(())
}

/// The adjacent-tool mark this plugin's `send_message` carries (dsh
/// `markAdjacentAgentSendMessageTool`): the manager reads the mark to
/// decide the return-guidance arm.
pub const ADJACENT_TOOL_MARK: &str = "dsh.subagent.adjacentAgentSendMessageTool";

/// Lists the tool wire registrations for the setup arm (the
/// registration documents the tools service consumes; the execute and
/// render endpoints point back at this plugin's service selectors).
#[must_use]
pub fn tool_registration_specs(
    spec: &DelegationSpec<'_>,
    fork_name: &str,
    interrupt: bool,
    model_discovery: bool,
) -> Vec<Value> {
    let endpoint = |service: &str, method: u32| json!({ "service": service, "method": method });
    let subagent_endpoint = |method: u32| endpoint(wire::SERVICE_NAME, method);
    let spec_value = |definition: &ToolDefinition, execute: Value, render: Value| {
        json!({
            "name": definition.name,
            "description": definition.description,
            "parameters": definition.parameters,
            "output": {
                "schema": definition.output_schema,
                "render": render,
            },
            "execute": execute,
            "isConcurrencySafe": definition.mode == ExecutionMode::Parallel,
        })
    };
    let mut specs = vec![
        spec_value(
            &delegation_definition(spec),
            subagent_endpoint(wire::METHOD_SUBAGENT_TOOL_EXECUTE),
            subagent_endpoint(wire::METHOD_SUBAGENT_TOOL_RENDER),
        ),
        spec_value(
            &delegation_definition(&DelegationSpec {
                name: fork_name,
                fork: true,
                inherits_parent_context: true,
                continuable: true,
                model_selection: false,
                model_discovery: false,
                preset_choices: None,
                preset_default: None,
            }),
            subagent_endpoint(wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE),
            subagent_endpoint(wire::METHOD_SUBAGENT_FORK_TOOL_RENDER),
        ),
        spec_value(
            &send_message_definition(),
            subagent_endpoint(wire::METHOD_SEND_MESSAGE_TOOL_EXECUTE),
            subagent_endpoint(wire::METHOD_SEND_MESSAGE_TOOL_RENDER),
        ),
        spec_value(
            &list_agents_definition(),
            subagent_endpoint(wire::METHOD_LIST_AGENTS_TOOL_EXECUTE),
            subagent_endpoint(wire::METHOD_LIST_AGENTS_TOOL_RENDER),
        ),
    ];
    if interrupt {
        specs.push(spec_value(
            &interrupt_agent_definition(),
            subagent_endpoint(wire::METHOD_INTERRUPT_TOOL_EXECUTE),
            subagent_endpoint(wire::METHOD_INTERRUPT_TOOL_RENDER),
        ));
    }
    // The inbox wait body lives in fr-tools-builtin (its instance lock is
    // off the inbox wake path); the render stays on this plugin.
    specs.push(spec_value(
        &wait_agent_definition(),
        endpoint(
            fr_wire::services::builtin::SERVICE_NAME,
            fr_wire::services::builtin::METHOD_SUBAGENT_WAIT,
        ),
        subagent_endpoint(wire::METHOD_WAIT_AGENT_TOOL_RENDER),
    ));
    if model_discovery {
        specs.push(spec_value(
            &list_subagent_models_definition(),
            subagent_endpoint(wire::METHOD_LIST_SUBAGENT_MODELS_TOOL_EXECUTE),
            subagent_endpoint(wire::METHOD_LIST_SUBAGENT_MODELS_TOOL_RENDER),
        ));
    }
    specs
}

/// The structured-output tool registration (mounted per requesting
/// session through the scoped tools provider, not the global registry).
#[must_use]
pub fn structured_tool_schema(runtime: &crate::structured::StructuredRuntime) -> Value {
    runtime.tool_schema()
}

/// The manager seam the tool bodies call (kept as a free function so
/// the definition module stays pure).
pub trait ToolRuntime {
    /// Starts one activation (the `subagent`/`subagent_fork` bodies).
    ///
    /// # Errors
    ///
    /// The coded provider-resolution, capability, or start refusal.
    fn start(&self, request: &Value) -> Result<Value, crate::domain::SubagentError>;
    /// The calling agent id of one execution context.
    ///
    /// # Errors
    ///
    /// The context-shape refusal when the caller id cannot be resolved.
    fn caller(&self, context: &Value) -> Result<String, String>;
}

/// Executes the `subagent` tool body (dsh tool-subagent `execute`).
///
/// # Errors
///
/// The provider-resolution, capability, or start refusal.
pub fn execute_delegation(
    runtime: &dyn ToolRuntime,
    context: &Value,
    args: &Value,
    provider: &str,
) -> Result<Value, String> {
    let caller = runtime.caller(context)?;
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut request = json!({
        "provider": provider,
        "label": args.get("description").and_then(Value::as_str).unwrap_or_default(),
        "request": {
            "parentId": caller,
            "prompt": [{ "type": "text", "text": prompt }],
        },
    });
    if let Some(name) = args.get("name").and_then(Value::as_str) {
        request["name"] = json!(name);
    }
    let reply = runtime.start(&request).map_err(|error| error.message)?;
    let name = reply
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(json!({ "kind": "activation", "name": name }))
}

/// The `structured_output` guard check the manager's admission arm
/// consults (dsh `tools.guard` composition).
///
/// # Panics
///
/// Panics when the scoped runtime's lock is poisoned; the runtime is
/// scoped to one child and never holds the lock across an await point,
/// so poisoning indicates a prior panic escaping a guard body.
#[must_use]
pub fn structured_guard_text(
    structured: Option<&std::sync::Mutex<crate::structured::StructuredRuntime>>,
) -> Option<String> {
    structured.and_then(|runtime| {
        runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .guard()
    })
}

/// The tool name constant for the adjacent-messaging check.
#[must_use]
pub const fn adjacent_tool_name() -> &'static str {
    "send_message"
}

/// The wire vocabulary re-export the registration specs compose.
#[must_use]
pub const fn service_name() -> &'static str {
    wire::SERVICE_NAME
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, fork: bool) -> DelegationSpec<'_> {
        DelegationSpec {
            name,
            fork,
            inherits_parent_context: fork,
            continuable: true,
            model_selection: false,
            model_discovery: false,
            preset_choices: None,
            preset_default: None,
        }
    }

    /// The tool parameter roots are implicitly open: dsh compiles the
    /// parameter map through `parameterSchemaSpecToJsonSchema`, which
    /// emits no root `additionalProperties` override, so a closed root
    /// here would reject arguments dsh accepts.
    #[test]
    fn parameter_roots_are_open() {
        for (name, parameters) in [
            (
                "subagent",
                texts::delegation_parameters(false, None, None, false, false),
            ),
            ("send_message", send_message_definition().parameters),
            ("interrupt_agent", interrupt_agent_definition().parameters),
            ("list_agents", list_agents_definition().parameters),
            ("wait_agent", wait_agent_definition().parameters),
            (
                "list_subagent_models",
                list_subagent_models_definition().parameters,
            ),
        ] {
            assert!(
                parameters.get("additionalProperties").is_none(),
                "{name} root must stay implicitly open"
            );
        }
    }

    #[test]
    fn the_delegation_description_carries_the_runtime_suffix() {
        let spawn = delegation_definition(&spec("subagent", false));
        assert!(spawn.description.starts_with(texts::SPAWN_DESCRIPTION_BASE));
        assert!(spawn.description.ends_with(texts::CONTINUABLE_SUFFIX));
        assert!(spawn.description.contains(texts::RUNTIME_SUFFIX));
        let fork = delegation_definition(&spec("subagent_fork", true));
        assert!(fork.description.starts_with(texts::FORK_DESCRIPTION_BASE));
        let external = delegation_definition(&DelegationSpec {
            continuable: false,
            ..spec("subagent", false)
        });
        assert!(
            external
                .description
                .ends_with(texts::NON_CONTINUABLE_SUFFIX)
        );
    }

    #[test]
    fn the_delegation_parameters_follow_the_provider_wording() {
        let spawn = texts::delegation_parameters(false, None, None, false, false);
        assert!(spawn["properties"].get("name").is_some());
        assert!(spawn["properties"].get("cwd").is_none());
        assert_eq!(spawn["required"], json!(["description", "prompt"]));
        assert_eq!(
            spawn["properties"]["prompt"]["description"],
            json!(texts::SPAWN_PROMPT_DESCRIPTION)
        );
        let fork = texts::delegation_parameters(true, None, None, false, false);
        assert_eq!(
            fork["properties"]["prompt"]["description"],
            json!(texts::FORK_PROMPT_DESCRIPTION)
        );
    }

    #[test]
    fn the_list_agents_definition_has_no_parameters_and_capacity_output() {
        let definition = list_agents_definition();
        assert_eq!(
            definition.parameters,
            json!({ "type": "object", "properties": {} })
        );
        assert_eq!(
            definition.output_schema["required"],
            json!(["running", "limit", "agents"])
        );
    }

    #[test]
    fn the_identity_text_matches_the_dsh_shapes() {
        let root = crate::manager::MemberNames {
            self_name: "lead".to_owned(),
            parent: None,
        };
        assert_eq!(
            identity_text(Some(&root), "root-1"),
            "You are the root agent. Your name is \"lead\".\n\n\
             To message other agents, use send_message({ agent: \"<agent-name>\", message: \"...\" }).\n\
             Use list_agents({}) to find your collaborator agents and their names."
        );
        let child = crate::manager::MemberNames {
            self_name: "reviewer/checker".to_owned(),
            parent: Some("reviewer".to_owned()),
        };
        assert_eq!(
            identity_text(Some(&child), "c1"),
            "You are a subagent delegated by agent \"reviewer\".\n\
             Your name is \"reviewer/checker\".\n\
             The root agent of your collaboration tree is \"lead\".\n\n\
             To message other agents, use send_message({ agent: \"<agent-name>\", message: \"...\" }).\n\
             When you finish, use send_message to send a self-contained result to the agent that delegated you. Message any agent as soon as a finding changes what it should do next; sending a message does not end your turn.\n\
             Use list_agents({}) to find your collaborator agents and their names."
        );
        assert_eq!(
            identity_text(None, "c1"),
            "Your agent id is \"c1\". Your subagent tree root is unavailable. Continue independent work; subagent discovery and messaging require an active root."
        );
    }

    #[test]
    fn list_subagent_models_answers_the_live_catalog() {
        let parent = crate::manager::ChildRoute {
            provider: Some("alpha".to_owned()),
            model: Some("a-1".to_owned()),
            ..crate::manager::ChildRoute::default()
        };
        let reply = |service: &str, method: u32, payload: &Value| -> Result<Value, String> {
            if service != fr_wire::services::llm::SERVICE_NAME {
                return Err(format!("unexpected service {service}"));
            }
            match method {
                fr_wire::services::llm::METHOD_LIST_PROVIDERS => Ok(json!({
                    "providers": [
                        { "id": "alpha", "name": "Alpha" },
                        { "id": "beta", "name": "Beta" }
                    ]
                })),
                fr_wire::services::llm::METHOD_LIST_MODELS => Ok(json!({
                    "models": [{ "id": "a-1", "name": "A One", "description": "fast" }]
                })),
                fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO => Ok(json!({
                    "provider": payload["provider"],
                    "id": payload["model"],
                    "name": "A One",
                    "inputModalities": ["text"],
                    "reasoning": {
                        "efforts": [
                            { "id": "low", "name": "Low" },
                            { "id": "high", "name": "High", "description": "deep" }
                        ],
                        "defaultEffort": "high"
                    }
                })),
                other => Err(format!("unexpected llm method {other}")),
            }
        };
        assert_eq!(
            super::list_subagent_models(&reply, &json!({}), None, Some(&parent))
                .expect("the provider listing"),
            "alpha — Alpha"
        );
        assert_eq!(
            super::list_subagent_models(
                &reply,
                &json!({ "provider": "alpha" }),
                None,
                Some(&parent)
            )
            .expect("the model listing"),
            "alpha/a-1 — A One"
        );
        assert_eq!(
            super::list_subagent_models(
                &reply,
                &json!({ "provider": "alpha", "model": "a-1" }),
                None,
                Some(&parent)
            )
            .expect("the exact model"),
            "alpha/a-1 — A One\nReasoning efforts:\nlow — Low\nhigh (default) — High: deep"
        );
        let error =
            super::list_subagent_models(&reply, &json!({ "model": "a-1" }), None, Some(&parent))
                .expect_err("model without provider");
        assert_eq!(error.code, "INVALID_ARGS");
        assert_eq!(error.message, "`model` requires `provider`");
        let error = super::list_subagent_models(
            &reply,
            &json!({ "provider": "gamma" }),
            None,
            Some(&parent),
        )
        .expect_err("unknown provider");
        assert_eq!(error.code, "MODEL_ROUTE_NOT_ALLOWED");
    }

    #[test]
    fn provider_configuration_requires_the_depthlimit_for_numeric_caps() {
        let no_depth = crate::manager::Capabilities {
            depth_limit: false,
            ..crate::manager::Capabilities::default()
        };
        let error = super::assert_provider_configuration(
            "acp",
            no_depth,
            crate::manager::ConfiguredDepth::HostDefault,
            1,
            false,
            false,
        )
        .expect_err("the host default cap is numeric");
        assert!(error.contains("cannot enforce maxDepth"), "{error}");
        assert!(error.contains("provider-managed"), "{error}");
        super::assert_provider_configuration(
            "acp",
            no_depth,
            crate::manager::ConfiguredDepth::ProviderManaged,
            1,
            false,
            false,
        )
        .expect("the provider-managed depth passes");
        let depth = crate::manager::Capabilities {
            depth_limit: true,
            ..crate::manager::Capabilities::default()
        };
        super::assert_provider_configuration(
            "spawn",
            depth,
            crate::manager::ConfiguredDepth::Numeric(2),
            1,
            false,
            false,
        )
        .expect("a depth-capable provider passes the numeric cap");
    }

    /// The depth vocabularies were two enums each re-deriving the same
    /// three-way mapping; this pins the single face every consumer now
    /// shares (the runtime, the mount assertion, and the context text).
    #[test]
    fn the_single_depth_resolution_covers_every_policy() {
        use crate::manager::ConfiguredDepth;
        assert_eq!(ConfiguredDepth::HostDefault.resolve(7), Some(7));
        assert_eq!(ConfiguredDepth::Numeric(3).resolve(7), Some(3));
        assert_eq!(ConfiguredDepth::ProviderManaged.resolve(7), None);
    }

    /// dsh returns no depth-context text at all when the provider owns
    /// the budget (`maxDepth === undefined`), so the cap of zero must
    /// never reach the model as "remaining levels 0".
    #[test]
    fn a_provider_managed_budget_stays_silent_at_any_depth() {
        assert_eq!(super::depth_context_text("subagent", 0, None), "");
        assert_eq!(super::depth_context_text("subagent", 5, None), "");
        // A numeric cap still speaks at the cap and stays quiet below it.
        assert_eq!(super::depth_context_text("subagent", 0, Some(1)), "");
        assert_eq!(
            super::depth_context_text("subagent", 1, Some(1)),
            "Delegation depth for `subagent`: current 1, maximum 1, remaining levels 0. \
             Do not call `subagent` at this depth; carry out the work directly."
        );
    }
}
