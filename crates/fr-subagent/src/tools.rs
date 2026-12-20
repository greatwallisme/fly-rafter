// Rust guideline compliant 2026-11-06
//! The six model-facing tool definitions (dsh `tool-subagent`,
//! `tool-subagent-control`, and `list-models.ts` 1:1).
//!
//! The schema shapes, the verbatim descriptions, the render arms, and
//! the execution bodies over the runtime face. The tool schemas ride the
//! dsh `docs/tool-catalog.md` rows the builtin-tools contract freezes;
//! the definitions here are pure data plus thin manager calls so the
//! definition-level pins bind without a loaded composition.

use serde_json::{Value, json};

use crate::manager::ConfiguredDepth;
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
    pub name: &'static str,
    /// The model-facing description.
    pub description: &'static str,
    /// The raw JSON-Schema parameters object.
    pub parameters: Value,
    /// The canonical output contract.
    pub output_schema: Value,
    /// The execution-mode classification.
    pub mode: ExecutionMode,
}

/// The spawn tool's standalone wording (dsh `providerWording(false)`,
/// verbatim; the generated catalog constant).
pub const SUBAGENT_DESCRIPTION: &str = crate::catalog_gen::SUBAGENT_DESCRIPTION;

/// The fork tool's inherited-context wording (dsh `providerWording(true)`,
/// verbatim).
pub const SUBAGENT_FORK_DESCRIPTION: &str = "Delegate a task to a subagent that inherits this \
conversation: a child agent seeded with all completed turns so far (it does not see the current \
in-flight turn). Use this when the subtask builds on this conversation's context — a follow-up \
analysis, a review, a continuation — without consuming this conversation's context for the work \
itself. You receive its result, not its intermediate steps. This tool starts an independently \
managed subagent and immediately returns its id. The runtime notifies you when it finishes. The \
child reports results with `send_message`; use `send_message` to steer it while running or \
continue its conversation after it finishes.";

/// One generated catalog table, decoded (the constant is compile-time
/// text, so a decode failure is unreachable by construction).
fn catalog_parameters(table: &str) -> Value {
    serde_json::from_str(table).expect("the generated tool table decodes")
}

/// The `subagent` tool parameters (dsh tool-subagent schema; the fork
/// twin shares the three-parameter shape in the headless composition).
///
/// The root object is implicitly open: dsh compiles the parameter map with
/// `parameterSchemaSpecToJsonSchema`, which emits no root
/// `additionalProperties` override (the JSON Schema open default).
#[must_use]
pub fn delegation_parameters() -> Value {
    catalog_parameters(crate::catalog_gen::SUBAGENT_PARAMETERS_JSON)
}

/// The fork twin's prompt parameter reuses the inherited wording (dsh
/// `providerWording(true).promptDescription`, verbatim).
pub const FORK_PROMPT_DESCRIPTION: &str = "The task for the subagent. It already sees this \
conversation's completed turns, so build on them freely and state only what is new.";

/// The activation output contract (dsh `subagent` output schema).
#[must_use]
pub fn activation_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "kind": { "type": "string", "const": "activation" },
            "subagentId": { "type": "string" },
        },
        "required": ["kind", "subagentId"],
    })
}

/// The `send_message` definition (dsh tool-subagent-control, verbatim).
#[must_use]
pub fn send_message_definition() -> ToolDefinition {
    ToolDefinition {
        name: "send_message",
        description: crate::catalog_gen::SEND_MESSAGE_DESCRIPTION,
        parameters: catalog_parameters(crate::catalog_gen::SEND_MESSAGE_PARAMETERS_JSON),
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
        name: "interrupt_agent",
        description: crate::catalog_gen::INTERRUPT_AGENT_DESCRIPTION,
        parameters: catalog_parameters(crate::catalog_gen::INTERRUPT_AGENT_PARAMETERS_JSON),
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
        name: "list_agents",
        description: crate::catalog_gen::LIST_AGENTS_DESCRIPTION,
        parameters: catalog_parameters(crate::catalog_gen::LIST_AGENTS_PARAMETERS_JSON),
        output_schema: json!({
            "type": "array",
        }),
        mode: ExecutionMode::Exclusive,
    }
}

/// The `list_subagent_models` definition (dsh list-models.ts, verbatim).
#[must_use]
pub fn list_subagent_models_definition() -> ToolDefinition {
    ToolDefinition {
        name: "list_subagent_models",
        description: crate::catalog_gen::LIST_SUBAGENT_MODELS_DESCRIPTION,
        parameters: catalog_parameters(crate::catalog_gen::LIST_SUBAGENT_MODELS_PARAMETERS_JSON),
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
/// (dsh `list-models.ts`): providers, one provider's advertised models,
/// or one exact model's reasoning efforts over the live catalog.
///
/// # Errors
///
/// The argument-shape refusals and the unknown-provider refusal (the
/// verbatim dsh texts).
#[expect(
    clippy::too_many_lines,
    reason = "the three catalog answer arms share one argument parse"
)]
pub fn list_subagent_models(
    require: &dyn Fn(&str, u32, &Value) -> Result<Value, String>,
    arguments: &Value,
) -> Result<String, String> {
    let provider = arguments.get("provider").and_then(Value::as_str);
    let model = arguments.get("model").and_then(Value::as_str);
    if model.is_some() && provider.is_none() {
        return Err("`model` requires `provider`".to_owned());
    }
    let reply = require(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        &json!({}),
    )?;
    let providers = reply
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(provider) = provider else {
        if providers.is_empty() {
            return Ok("(no LLM providers)".to_owned());
        }
        return Ok(providers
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
        return Err("`provider` must be non-empty".to_owned());
    }
    if !providers
        .iter()
        .any(|candidate| candidate.get("id").and_then(Value::as_str) == Some(provider))
    {
        let available: Vec<&str> = providers
            .iter()
            .filter_map(|candidate| candidate.get("id").and_then(Value::as_str))
            .collect();
        let available = if available.is_empty() {
            "(none)".to_owned()
        } else {
            available.join(", ")
        };
        return Err(format!(
            "LLM provider \"{provider}\" is not registered; available providers: {available}"
        ));
    }
    let Some(model) = model else {
        let reply = require(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_LIST_MODELS,
            &json!({ "provider": provider }),
        )?;
        let models = reply
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if models.is_empty() {
            return Ok(format!("(no advertised models for {provider})"));
        }
        return Ok(models
            .iter()
            .map(|candidate| model_line(provider, candidate))
            .collect::<Vec<_>>()
            .join("\n"));
    };
    if model.is_empty() {
        return Err("`model` must be non-empty".to_owned());
    }
    let info = require(
        fr_wire::services::llm::SERVICE_NAME,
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

/// The `subagent` tool definition (the spawn provider binding).
#[must_use]
pub fn subagent_definition() -> ToolDefinition {
    ToolDefinition {
        name: "subagent",
        description: SUBAGENT_DESCRIPTION,
        parameters: delegation_parameters(),
        output_schema: activation_output_schema(),
        mode: ExecutionMode::Parallel,
    }
}

/// The `subagent_fork` tool definition (the fork provider binding).
#[must_use]
pub fn subagent_fork_definition() -> ToolDefinition {
    ToolDefinition {
        name: "subagent_fork",
        description: SUBAGENT_FORK_DESCRIPTION,
        parameters: fork_parameters(),
        output_schema: activation_output_schema(),
        mode: ExecutionMode::Parallel,
    }
}

/// The fork twin's parameters (the shared shape with the inherited
/// prompt wording).
#[must_use]
pub fn fork_parameters() -> Value {
    let mut parameters = delegation_parameters();
    parameters["properties"]["prompt"]["description"] = json!(FORK_PROMPT_DESCRIPTION);
    parameters
}

/// The `subagent` render arm (dsh: `started subagent <id>`).
#[must_use]
pub fn render_activation(subagent_id: &str) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": format!("started subagent {subagent_id}"),
    })]
}

/// The `send_message` render arm (dsh: `message delivered to agent <id>`).
#[must_use]
pub fn render_delivered(agent_id: &str) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": format!("message delivered to agent {agent_id}"),
    })]
}

/// The `interrupt_agent` render arm (dsh: `interrupt requested for agent <id>`).
#[must_use]
pub fn render_interrupt(agent_id: &str) -> Vec<Value> {
    vec![json!({
        "type": "text",
        "text": format!("interrupt requested for agent {agent_id}"),
    })]
}

/// The delegation-batch system-prompt section text (dsh
/// `tool:subagent` section, the M1 visible set verbatim).
#[must_use]
pub const fn delegation_section_text() -> &'static str {
    "Start independent delegations with `subagent` or `subagent_fork` together in one assistant \
message and continue useful work while they run."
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
    Ok(())
}

/// The adjacent-tool mark this plugin's `send_message` carries (dsh
/// `markAdjacentAgentSendMessageTool`): the manager reads the mark to
/// decide the return-guidance arm.
pub const ADJACENT_TOOL_MARK: &str = "dsh.subagent.adjacentAgentSendMessageTool";

/// Lists the six tool wire registrations for the setup arm (the
/// registration documents the tools service consumes; the execute and
/// render endpoints point back at this plugin's service selectors).
#[must_use]
pub fn tool_registration_specs(tool_name: &str) -> Vec<Value> {
    let endpoint = |method: u32| json!({ "service": wire::SERVICE_NAME, "method": method });
    let spec = |name: &str, definition: &ToolDefinition, execute: u32, render: u32| {
        json!({
            "name": name,
            "description": definition.description,
            "parameters": definition.parameters,
            "output": {
                "schema": definition.output_schema,
                "render": endpoint(render),
            },
            "execute": endpoint(execute),
            "isConcurrencySafe": definition.mode == ExecutionMode::Parallel,
        })
    };
    vec![
        spec(
            tool_name,
            &subagent_definition(),
            wire::METHOD_SUBAGENT_TOOL_EXECUTE,
            wire::METHOD_SUBAGENT_TOOL_RENDER,
        ),
        spec(
            "subagent_fork",
            &subagent_fork_definition(),
            wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE,
            wire::METHOD_SUBAGENT_FORK_TOOL_RENDER,
        ),
        spec(
            "send_message",
            &send_message_definition(),
            wire::METHOD_SEND_MESSAGE_TOOL_EXECUTE,
            wire::METHOD_SEND_MESSAGE_TOOL_RENDER,
        ),
        spec(
            "interrupt_agent",
            &interrupt_agent_definition(),
            wire::METHOD_INTERRUPT_TOOL_EXECUTE,
            wire::METHOD_INTERRUPT_TOOL_RENDER,
        ),
        spec(
            "list_agents",
            &list_agents_definition(),
            wire::METHOD_LIST_AGENTS_TOOL_EXECUTE,
            wire::METHOD_LIST_AGENTS_TOOL_RENDER,
        ),
        spec(
            "list_subagent_models",
            &list_subagent_models_definition(),
            wire::METHOD_LIST_SUBAGENT_MODELS_TOOL_EXECUTE,
            wire::METHOD_LIST_SUBAGENT_MODELS_TOOL_RENDER,
        ),
    ]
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
    let request = json!({
        "provider": provider,
        "label": args.get("description").and_then(Value::as_str).unwrap_or_default(),
        "request": {
            "parentId": caller,
            "prompt": [{ "type": "text", "text": prompt }],
            "cwd": args.get("cwd").and_then(Value::as_str),
        },
    });
    let reply = runtime.start(&request).map_err(|error| error.message)?;
    let child_id = reply
        .get("childId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(json!({ "kind": "activation", "subagentId": child_id }))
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

    /// The tool parameter roots are implicitly open: dsh compiles the
    /// parameter map through `parameterSchemaSpecToJsonSchema`, which
    /// emits no root `additionalProperties` override, so a closed root
    /// here would reject arguments dsh accepts.
    #[test]
    fn parameter_roots_are_open() {
        for (name, parameters) in [
            ("subagent", delegation_parameters()),
            ("send_message", send_message_definition().parameters),
            ("interrupt_agent", interrupt_agent_definition().parameters),
            ("list_agents", list_agents_definition().parameters),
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
    fn subagent_family_pins_the_catalog_tables() {
        let frozen = |table: &str| {
            serde_json::from_str::<Value>(table).expect("the generated catalog table parses")
        };
        let cases = [
            (
                super::subagent_definition(),
                crate::catalog_gen::SUBAGENT_DESCRIPTION,
                crate::catalog_gen::SUBAGENT_PARAMETERS_JSON,
            ),
            (
                super::send_message_definition(),
                crate::catalog_gen::SEND_MESSAGE_DESCRIPTION,
                crate::catalog_gen::SEND_MESSAGE_PARAMETERS_JSON,
            ),
            (
                super::interrupt_agent_definition(),
                crate::catalog_gen::INTERRUPT_AGENT_DESCRIPTION,
                crate::catalog_gen::INTERRUPT_AGENT_PARAMETERS_JSON,
            ),
            (
                super::list_agents_definition(),
                crate::catalog_gen::LIST_AGENTS_DESCRIPTION,
                crate::catalog_gen::LIST_AGENTS_PARAMETERS_JSON,
            ),
            (
                super::list_subagent_models_definition(),
                crate::catalog_gen::LIST_SUBAGENT_MODELS_DESCRIPTION,
                crate::catalog_gen::LIST_SUBAGENT_MODELS_PARAMETERS_JSON,
            ),
        ];
        for (definition, description, parameters) in cases {
            assert_eq!(
                definition.description, description,
                "{} carries the catalog description verbatim",
                definition.name
            );
            assert_eq!(
                definition.parameters,
                frozen(parameters),
                "{} carries the catalog parameter table",
                definition.name
            );
        }
        assert_eq!(
            super::subagent_definition().mode,
            super::ExecutionMode::Parallel
        );
        assert_eq!(
            super::subagent_fork_definition().mode,
            super::ExecutionMode::Parallel
        );
        for definition in [
            super::send_message_definition(),
            super::interrupt_agent_definition(),
            super::list_agents_definition(),
            super::list_subagent_models_definition(),
        ] {
            assert_eq!(
                definition.mode,
                super::ExecutionMode::Exclusive,
                "{} is fail-closed exclusive",
                definition.name
            );
        }
        // The section text composes the dsh template with the visible pair.
        let composed = format!(
            "{}`subagent` or `subagent_fork`{}",
            crate::catalog_gen::SUBAGENT_SECTION_TEXT_HEAD,
            crate::catalog_gen::SUBAGENT_SECTION_TEXT_TAIL
        );
        assert_eq!(super::delegation_section_text(), composed);
        assert!(
            (1000.0..=3000.0).contains(&crate::outbound::DELEGATION_SECTION_ORDER),
            "the tool:subagent section order sits in the catalog band"
        );
    }

    #[test]
    fn list_subagent_models_answers_the_live_catalog() {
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
            super::list_subagent_models(&reply, &json!({})).expect("the provider listing"),
            "alpha — Alpha\nbeta — Beta"
        );
        assert_eq!(
            super::list_subagent_models(&reply, &json!({ "provider": "alpha" }))
                .expect("the model listing"),
            "alpha/a-1 — A One: fast"
        );
        assert_eq!(
            super::list_subagent_models(&reply, &json!({ "provider": "alpha", "model": "a-1" }))
                .expect("the exact model"),
            "alpha/a-1 — A One\nReasoning efforts:\nlow — Low\nhigh (default) — High: deep"
        );
        let error = super::list_subagent_models(&reply, &json!({ "model": "a-1" }))
            .expect_err("model without provider");
        assert_eq!(error, "`model` requires `provider`");
        let error = super::list_subagent_models(&reply, &json!({ "provider": "gamma" }))
            .expect_err("unknown provider");
        assert_eq!(
            error,
            "LLM provider \"gamma\" is not registered; available providers: alpha, beta"
        );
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
