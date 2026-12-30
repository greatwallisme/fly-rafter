// Rust guideline compliant 2026-12-30
//! The dsh 0.4.0-rc.1 subagent tool texts and schemas (source-verbatim).
//!
//! The generated `catalog_gen.rs` stays pinned to the 0.2.1 extraction
//! surface (Phase 12 regenerates it from the 0.4.0 anchor); this module
//! carries the 0.4.0-rc.1 texts and parameter tables the delegation and
//! control tools register today:
//!
//! - `tool-subagent/src/index.ts` (`providerWording`, the runtime
//!   suffix, the guidance section template, the route fields);
//! - `tool-subagent-control/src/index.ts` (`send_message`,
//!   `interrupt_agent`, the `subagent:identity` context);
//! - `tool-subagent-control/src/list-agents.ts` (`list_agents`);
//! - `tool-subagent-control/src/wait-agent.ts` (`wait_agent`);
//! - `tool-subagent/src/list-models.ts` (`list_subagent_models`).

/// The root agent's fixed name (dsh `ROOT_AGENT_NAME`).
pub const ROOT_AGENT_NAME: &str = "lead";

/// The `subagent` tool description before the runtime suffix
/// (`providerWording(false).description`).
pub const SPAWN_DESCRIPTION_BASE: &str = "Delegate a self-contained task to a subagent (a \
separate agent that works in its own context) to offload focused, independent work — research, a \
scoped implementation, an analysis — so it does not consume this conversation's context. The \
subagent returns its result, not its intermediate steps.";

/// The `subagent_fork` tool description before the runtime suffix
/// (`providerWording(true).description`).
pub const FORK_DESCRIPTION_BASE: &str = "Delegate a task to a subagent that inherits this \
conversation through the last completed step, including earlier tool results in this turn. Use it \
for follow-up analysis, review, or other work that needs this context.";

/// The runtime notice suffix every delegation description carries.
pub const RUNTIME_SUFFIX: &str = " This tool starts an independently managed subagent and \
immediately returns its name. If you are still online when it finishes, the runtime automatically \
delivers its completion notice. The notice includes the final answer unless the child sent you a \
message just before finishing.";

/// The continuable-backend suffix (`provider.continuable === true`).
pub const CONTINUABLE_SUFFIX: &str = " Use `send_message` to steer it while running or continue \
its conversation after it finishes.";

/// The external-backend suffix (`provider.continuable !== true`).
pub const NON_CONTINUABLE_SUFFIX: &str = " This backend does not accept follow-up messages.";

/// The fork route-change warning (`modelSelectionEnabled && inheritsParentContext`).
pub const INHERITED_ROUTE_WARNING: &str = " Changing the route can prevent provider-side reuse \
of the inherited conversation prefix.";

/// The spawn `prompt` parameter description (`providerWording(false)`).
pub const SPAWN_PROMPT_DESCRIPTION: &str = "The complete, self-contained task for the subagent. \
It does not share this conversation's context, so include everything it needs.";

/// The fork `prompt` parameter description (`providerWording(true)`).
pub const FORK_PROMPT_DESCRIPTION: &str = "The task for the subagent. Include any new \
instructions or context from the current step that it needs.";

/// The shared `description` parameter description.
pub const DESCRIPTION_PARAMETER_DESCRIPTION: &str = "A short (3-5 word) description of the \
delegated task, for display. Use the language of the user's current request.";

/// The shared `name` parameter description.
pub const NAME_PARAMETER_DESCRIPTION: &str = "Optional short name for the subagent, unique among \
the subagents you create: lower-case letters, digits, and hyphens, starting with a letter, at most \
32 characters; lead is reserved for the root agent. Omitted names default to agent-1, agent-2, and \
so on.";

/// The `agent_preset` parameter description fallback when the tool names
/// no default preset.
pub const PRESET_INHERIT_DESCRIPTION: &str = "Agent preset for this child. Omit to inherit the \
parent agent's current preset.";

/// The `agent_preset` parameter description when the tool names a default.
#[must_use]
pub fn preset_default_description(default: &str) -> String {
    format!("Agent preset for this child. Omit to use {default}.")
}

/// The `provider` parameter description when route discovery is absent.
pub const PROVIDER_PARAMETER_DESCRIPTION: &str = "LLM provider id for the subagent. Set it with \
`model` only when the task requires a specific model.";

/// The discovery pointer appended to the `provider` parameter description
/// when this instance registers `list_subagent_models`.
pub const PROVIDER_DISCOVERY_SUFFIX: &str = " Use a provider id listed by `list_subagent_models`.";

/// The `model` parameter description.
pub const MODEL_PARAMETER_DESCRIPTION: &str = "Model id within that provider; requires `provider`.";

/// The `reasoning_effort` parameter description.
pub const REASONING_EFFORT_PARAMETER_DESCRIPTION: &str = "Reasoning effort id; requires `provider` \
and `model`. Omit to use that model's default effort.";

/// The guidance section template's opening.
pub const GUIDANCE_HEAD: &str = "Start independent delegations with ";

/// The guidance section template between the visible tool names and the
/// concurrency limit.
pub const GUIDANCE_AFTER_NAMES: &str = " together in one assistant message and continue useful \
work while they run. The concurrency limit of all the subagents is ";

/// The guidance section template after the concurrency limit.
pub const GUIDANCE_TAIL: &str = ". When only waiting for their results remains, end your turn \
instead of sleeping or polling; the next result starts a new turn. Collect the subagent results \
required to complete the task before giving the user a final answer.\n\nBash, formatters, code \
generators, and scripts can overwrite concurrent edits without conflict detection; coordinate \
their changes explicitly. The agent integrating the work must review the final diff and run \
relevant tests.";

/// Composes the `tool:subagent` guidance text for the visible delegation
/// tool names and the configured concurrency limit.
#[must_use]
pub fn guidance_text(visible_names: &[String], max_active: u64) -> String {
    let names = visible_names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(" or ");
    format!("{GUIDANCE_HEAD}{names}{GUIDANCE_AFTER_NAMES}{max_active}{GUIDANCE_TAIL}")
}

/// The `send_message` tool description.
pub const SEND_MESSAGE_DESCRIPTION: &str = "Send a message to an agent. A working agent receives \
it at its next step; an idle agent starts a new turn with it. Returns delivery confirmation.";

/// The `interrupt_agent` tool description.
pub const INTERRUPT_AGENT_DESCRIPTION: &str = "Ask a subagent to stop its current work. This \
call returns without waiting for it to stop. You can continue a local subagent's conversation \
later with send_message. External executions stop permanently and cannot receive follow-ups. \
Subagents it started will keep running.";

/// The `list_agents` tool description.
pub const LIST_AGENTS_DESCRIPTION: &str = "List your entire subagent tree: the root agent and all \
reachable continuable descendants, including yourself. Shared capacity reports running/limit; do \
not spawn more agents when capacity is limited. Rows carry names, descriptions, and status. A \
descendant's name is its path from the root, such as reviewer/checker. You can message any other \
agent in the subagent tree. running means it is working; inactive means no turn is executing; it \
does not indicate task completion, success, or failure. corrupt, unsupported, or unavailable means \
this row's own descendants could not be read; the row itself is still a member you can message. \
While you remain active, you will be notified when a direct child finishes; there is no need to \
keep checking its status. Use send_message to continue the conversation.";

/// The `wait_agent` tool description.
pub const WAIT_AGENT_DESCRIPTION: &str = "Wait for input at your next step, including agent \
messages, completion notifications, and user steering. Returns immediately if new input is \
pending. `timedOut: false` means new input is pending. Pending input is delivered to the model \
after code execution finishes.";

/// The `list_subagent_models` tool description.
pub const LIST_SUBAGENT_MODELS_DESCRIPTION: &str = "Inspect the routes available for explicit \
subagent model selection. No arguments: authorized providers. `provider`: that provider's \
authorized models. `provider` + `model`: that model and its reasoning efforts.";

/// The `send_message` `agent` parameter description.
pub const SEND_MESSAGE_AGENT_DESCRIPTION: &str = "The name of another agent in your subagent \
tree, as shown by list_agents.";

/// The `send_message` `message` parameter description.
pub const SEND_MESSAGE_MESSAGE_DESCRIPTION: &str = "The message to deliver to the agent.";

/// The `interrupt_agent` `agent` parameter description.
pub const INTERRUPT_AGENT_AGENT_DESCRIPTION: &str = "The name of an agent created under you: \
your direct child or a deeper descendant.";

/// The `list_subagent_models` `provider` parameter description.
pub const LIST_MODELS_PROVIDER_DESCRIPTION: &str = "Provider id from the no-argument listing.";

/// The `list_subagent_models` `model` parameter description.
pub const LIST_MODELS_MODEL_DESCRIPTION: &str = "Exact model id; requires provider.";

/// The `wait_agent` `timeout_ms` parameter description.
pub const WAIT_TIMEOUT_DESCRIPTION: &str = "Wait duration in milliseconds, from 10000 through \
3600000. Defaults to 30000.";

/// The `subagent:identity` root line prefix.
pub const IDENTITY_ROOT_PREFIX: &str = "You are the root agent. Your name is ";

/// The `subagent:identity` subagent line prefix.
pub const IDENTITY_SUBAGENT_PREFIX: &str = "You are a subagent delegated by agent ";

/// The `subagent:identity` name line separator.
pub const IDENTITY_NAME_SEPARATOR: &str = ".\nYour name is ";

/// The `subagent:identity` tree-root line prefix.
pub const IDENTITY_TREE_ROOT_PREFIX: &str = ".\nThe root agent of your collaboration tree is ";

/// The `subagent:identity` messaging guidance line.
pub const IDENTITY_GUIDANCE_MESSAGE: &str = "To message other agents, use send_message({ agent: \
\"<agent-name>\", message: \"...\" }).";

/// The `subagent:identity` delegation-result guidance line.
pub const IDENTITY_GUIDANCE_RESULT: &str = "When you finish, use send_message to send a \
self-contained result to the agent that delegated you. Message any agent as soon as a finding \
changes what it should do next; sending a message does not end your turn.";

/// The `subagent:identity` discovery guidance line.
pub const IDENTITY_GUIDANCE_LIST: &str = "Use list_agents({}) to find your collaborator agents and \
their names.";

/// The `subagent:identity` unavailable-root prefix.
pub const IDENTITY_UNAVAILABLE_PREFIX: &str = "Your agent id is ";

/// The `subagent:identity` unavailable-root suffix.
pub const IDENTITY_UNAVAILABLE_SUFFIX: &str = ". Your subagent tree root is unavailable. Continue \
independent work; subagent discovery and messaging require an active root.";

/// The `wait_agent` invalid-timeout refusal (dsh `WAIT_INVALID_TIMEOUT`).
pub const WAIT_INVALID_TIMEOUT: &str = "timeout_ms must be an integer from 10000 through 3600000";

/// The `wait_agent` unavailable refusal (dsh `WAIT_UNAVAILABLE`).
pub const WAIT_REQUIRES_CALLER: &str = "wait_agent requires a calling agent";

/// The `wait_agent` exact-live-agent refusal.
pub const WAIT_REQUIRES_LIVE: &str = "wait_agent requires the exact live calling agent";

/// The `wait_agent` disposed refusal.
pub const WAIT_DISPOSED: &str = "wait_agent ended because the calling agent was disposed";

/// The `wait_agent` unloaded refusal.
pub const WAIT_UNLOADED: &str = "wait_agent ended because its plugin was unloaded";

/// Builds the delegation tool description from the provider wording and
/// the capability suffixes (dsh `tool-subagent` `defineTool` description).
#[must_use]
pub fn delegation_description(
    inherits_parent_context: bool,
    continuable: bool,
    model_selection: bool,
) -> String {
    let base = if inherits_parent_context {
        FORK_DESCRIPTION_BASE
    } else {
        SPAWN_DESCRIPTION_BASE
    };
    let mut description = format!(
        "{base}{RUNTIME_SUFFIX}{}",
        if continuable {
            CONTINUABLE_SUFFIX
        } else {
            NON_CONTINUABLE_SUFFIX
        }
    );
    if model_selection && inherits_parent_context {
        description.push_str(INHERITED_ROUTE_WARNING);
    }
    description
}

/// One parameter entry of the delegation tool schema.
#[derive(Debug, Clone)]
pub struct DelegationParameter {
    /// Parameter name.
    pub name: &'static str,
    /// JSON Schema object for this parameter.
    pub schema: serde_json::Value,
    /// Whether the parameter is required.
    pub required: bool,
}

/// Builds the delegation parameter table (`subagent`/`subagent_fork`).
#[must_use]
pub fn delegation_parameters(
    fork: bool,
    preset_choices: Option<&[String]>,
    preset_default: Option<&str>,
    model_selection: bool,
    model_discovery: bool,
) -> serde_json::Value {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "description".to_owned(),
        serde_json::json!({
            "type": "string",
            "description": DESCRIPTION_PARAMETER_DESCRIPTION,
        }),
    );
    properties.insert(
        "name".to_owned(),
        serde_json::json!({
            "type": "string",
            "description": NAME_PARAMETER_DESCRIPTION,
        }),
    );
    properties.insert(
        "prompt".to_owned(),
        serde_json::json!({
            "type": "string",
            "description": if fork {
                FORK_PROMPT_DESCRIPTION
            } else {
                SPAWN_PROMPT_DESCRIPTION
            },
        }),
    );
    if let Some(choices) = preset_choices {
        let description = preset_default.map_or_else(
            || PRESET_INHERIT_DESCRIPTION.to_owned(),
            preset_default_description,
        );
        properties.insert(
            "agent_preset".to_owned(),
            serde_json::json!({
                "type": "string",
                "enum": choices,
                "description": description,
            }),
        );
    }
    if model_selection {
        let provider_description = if model_discovery {
            format!("{PROVIDER_PARAMETER_DESCRIPTION}{PROVIDER_DISCOVERY_SUFFIX}")
        } else {
            PROVIDER_PARAMETER_DESCRIPTION.to_owned()
        };
        properties.insert(
            "provider".to_owned(),
            serde_json::json!({
                "type": "string",
                "description": provider_description,
            }),
        );
        properties.insert(
            "model".to_owned(),
            serde_json::json!({
                "type": "string",
                "description": MODEL_PARAMETER_DESCRIPTION,
            }),
        );
        properties.insert(
            "reasoning_effort".to_owned(),
            serde_json::json!({
                "type": "string",
                "description": REASONING_EFFORT_PARAMETER_DESCRIPTION,
            }),
        );
    }
    serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": ["description", "prompt"],
    })
}

/// The activation output schema (`{kind:'activation', name}`).
#[must_use]
pub fn activation_output_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "kind": { "type": "string", "const": "activation" },
            "name": { "type": "string" },
        },
        "required": ["kind", "name"],
    })
}

/// The `send_message` parameters.
#[must_use]
pub fn send_message_parameters() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "agent": {
                "type": "string",
                "description": SEND_MESSAGE_AGENT_DESCRIPTION,
            },
            "message": {
                "type": "string",
                "description": SEND_MESSAGE_MESSAGE_DESCRIPTION,
            },
        },
        "required": ["agent", "message"],
    })
}

/// The `interrupt_agent` parameters.
#[must_use]
pub fn interrupt_agent_parameters() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "agent": {
                "type": "string",
                "description": INTERRUPT_AGENT_AGENT_DESCRIPTION,
            },
        },
        "required": ["agent"],
    })
}

/// The `list_agents` output schema (capacity + rows).
#[must_use]
pub fn list_agents_output_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "running": { "type": "integer" },
            "limit": { "type": "integer" },
            "agents": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "name": { "type": "string" },
                        "status": {
                            "type": "string",
                            "enum": ["running", "inactive", "corrupt", "unsupported", "unavailable"],
                        },
                        "description": { "type": "string" },
                    },
                    "required": ["name", "status"],
                },
            },
        },
        "required": ["running", "limit", "agents"],
    })
}

/// The `wait_agent` parameters.
#[must_use]
pub fn wait_agent_parameters() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "timeout_ms": {
                "type": "integer",
                "description": WAIT_TIMEOUT_DESCRIPTION,
            },
        },
    })
}

/// The `wait_agent` output schema.
#[must_use]
pub fn wait_agent_output_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "timedOut": { "type": "boolean" },
        },
        "required": ["timedOut"],
    })
}

/// The `list_subagent_models` parameters.
#[must_use]
pub fn list_subagent_models_parameters() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "provider": {
                "type": "string",
                "description": LIST_MODELS_PROVIDER_DESCRIPTION,
            },
            "model": {
                "type": "string",
                "description": LIST_MODELS_MODEL_DESCRIPTION,
            },
        },
    })
}
