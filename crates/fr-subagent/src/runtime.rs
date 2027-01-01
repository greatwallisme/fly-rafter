// Rust guideline compliant 2026-11-06
//! The service face over the continuation manager (dsh
//! `SubagentRuntime`'s published methods that cross the wire).
//!
//! Start, interrupt, send, the join probe, and the two listing faces —
//! each a JSON-in/JSON-out arm the plugin shell dispatches.

use serde_json::{Value, json};

use crate::control;
use crate::domain::SubagentError;
use crate::manager::{ConfiguredDepth, DeliveryMode, InterruptAuthority, Manager, StartRequest};
use crate::model_selection::ModelSelectionSettings;
use crate::{catalog, depth, descriptor};

/// The service state: the manager plus the tool-depth configuration.
#[derive(Debug)]
pub struct Runtime {
    /// The continuation manager.
    pub manager: Manager,
    /// The delegation tool's configured depth policy.
    tool_depth: ConfiguredDepth,
    /// The model-selection capability (the delegation tool's route fields).
    model_selection: bool,
    /// The model-discovery capability (the `list_subagent_models`
    /// mount decision).
    model_discovery: bool,
    /// The Host model-selection setting (the composed settings row).
    settings: ModelSelectionSettings,
}

impl Runtime {
    /// One runtime over a built manager.
    #[must_use]
    pub const fn new(
        manager: Manager,
        tool_depth: ConfiguredDepth,
        model_selection: bool,
        model_discovery: bool,
        settings: ModelSelectionSettings,
    ) -> Self {
        Self {
            manager,
            tool_depth,
            model_selection,
            model_discovery,
            settings,
        }
    }

    /// Resolves the tool's depth policy against the host setting (dsh
    /// `resolveMaxDepth`).
    #[must_use]
    pub const fn resolve_max_depth(&self) -> Option<u64> {
        self.tool_depth.resolve(self.manager.config().max_depth)
    }

    /// Whether the delegation tool exposes route fields (dsh
    /// `modelSelection`).
    #[must_use]
    pub const fn model_selection_enabled(&self) -> bool {
        self.model_selection
    }

    /// Whether the discovery tool mounts (dsh `modelDiscovery`).
    #[must_use]
    pub const fn model_discovery_enabled(&self) -> bool {
        self.model_discovery
    }

    /// The Host model-selection setting.
    #[must_use]
    pub const fn settings(&self) -> &ModelSelectionSettings {
        &self.settings
    }

    /// Serves `startActivation` (`METHOD_START`).
    ///
    /// # Errors
    ///
    /// The coded refusal JSON body.
    pub fn start(&self, request: &Value) -> Result<Value, SubagentError> {
        let provider = string_field(request, "provider")?;
        let label = string_field(request, "label")?;
        let body = request.get("request").cloned().unwrap_or_else(|| json!({}));
        let parent_id = string_field(&body, "parentId")?.to_owned();
        let prompt = body
            .get("prompt")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let start = StartRequest {
            provider: provider.to_owned(),
            label: label.to_owned(),
            name: optional_string(request, "name"),
            child_id: optional_string(request, "childId"),
            parent_id,
            prompt,
            cwd: optional_string(&body, "cwd"),
            agent_preset: optional_string(&body, "agentPreset"),
            route: crate::manager::ChildRoute {
                provider: optional_string(&body, "routeProvider"),
                model: optional_string(&body, "routeModel"),
                reasoning_effort: body.get("routeReasoningEffort").cloned(),
                max_tokens: body.get("routeMaxTokens").and_then(Value::as_u64),
            },
            output_schema: body.get("outputSchema").cloned(),
            clear_inherited_effort: body
                .get("clearInheritedEffort")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            // The cap arrives as raw JSON. Decode it through the dsh
            // `assertSubagentMaxDepth` check so a fractional or
            // out-of-range value refuses instead of degrading to a
            // capless delegation (dsh throws a TypeError here).
            max_depth: depth::assert_max_depth(body.get("maxDepth"))
                .map_err(|text| SubagentError::new("BAD_REQUEST", text))?,
            delivery: match request.get("delivery") {
                None | Some(serde_json::Value::Null) => DeliveryMode::Parent,
                Some(serde_json::Value::String(word)) if word == "parent" => DeliveryMode::Parent,
                Some(serde_json::Value::String(word)) if word == "caller" => DeliveryMode::Caller,
                Some(_) => {
                    return Err(SubagentError::new(
                        "BAD_REQUEST",
                        "subagent delivery must be \"parent\" or \"caller\"",
                    ));
                }
            },
        };
        // The dsh dispatch: an out-of-process provider returns one
        // execution handle; a continuable provider seeds a local child.
        let receipt = if self.manager.provider_is_external(&start.provider)? {
            self.manager.start_external(&start)?
        } else {
            self.manager.start_local(&start)?
        };
        Ok(json!({
            "childId": receipt.child_id,
            "name": receipt.name,
            "messageId": receipt.message_id,
        }))
    }

    /// Serves the provider-existence probe (`METHOD_PROVIDER_EXISTS`).
    ///
    /// # Errors
    ///
    /// The missing-provider-field refusal.
    pub fn provider_exists(&self, request: &Value) -> Result<Value, SubagentError> {
        let provider = string_field(request, "provider")?;
        Ok(json!({ "exists": self.manager.provider_exists(provider) }))
    }

    /// Serves a caller-delivery activation result read (`METHOD_ACTIVATION_RESULT`).
    ///
    /// # Errors
    ///
    /// The missing-field or unknown-activation refusal.
    pub fn activation_result(&self, request: &Value) -> Result<Value, SubagentError> {
        let child_id = string_field(request, "childId")?;
        match self.manager.activation_result(child_id)? {
            None => Ok(json!({ "status": "pending" })),
            Some(result) => Ok(json!({
                "status": "done",
                "result": {
                    "output": result.output,
                    "structured": result.structured,
                    "stopReason": result.stop_reason.as_str(),
                    "diagnostic": result.diagnostic,
                },
            })),
        }
    }

    /// Serves exact activation disposal (`METHOD_ACTIVATION_DISPOSE`).
    ///
    /// # Errors
    ///
    /// The missing-field or dispose failure refusal.
    pub fn activation_dispose(&self, request: &Value) -> Result<Value, SubagentError> {
        let child_id = string_field(request, "childId")?;
        self.manager.dispose_activation(child_id)?;
        Ok(json!({}))
    }

    /// Serves `selectModel` (`METHOD_SELECT_MODEL`): a trusted user or
    /// live-ancestor model choice for one continuable child.
    ///
    /// # Errors
    ///
    /// The authorization, validation, or persistence refusal.
    pub fn select_model(&self, request: &Value) -> Result<Value, SubagentError> {
        let child_id = string_field(request, "childSessionId")?.to_owned();
        let selection = request
            .get("selection")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let authority = request.get("authority").cloned().unwrap_or(Value::Null);
        let authority = match authority.get("kind").and_then(Value::as_str) {
            Some("user") | None => InterruptAuthority::User,
            _ => InterruptAuthority::Ancestor {
                agent: string_field(&authority, "agent")?.to_owned(),
            },
        };
        let selected = self
            .manager
            .select_model(&child_id, &selection, &authority)?;
        Ok(json!({ "selected": selected }))
    }

    /// Serves the Remote `selectModelByUser` face (`METHOD_SELECT_MODEL_BY_USER`):
    /// a trusted user choice restricted to the provider's listed catalog.
    ///
    /// # Errors
    ///
    /// `MODEL_UNAVAILABLE` when the model is unlisted, or the selection
    /// refusal.
    pub fn select_model_by_user(&self, request: &Value) -> Result<Value, SubagentError> {
        let child_id = string_field(request, "childSessionId")?.to_owned();
        let provider = string_field(request, "provider")?.to_owned();
        let model = string_field(request, "model")?.to_owned();
        let effort = optional_string(request, "reasoningEffort");
        let models = self.manager.list_models(&provider)?;
        if !models
            .iter()
            .any(|candidate| candidate.get("id").and_then(Value::as_str) == Some(model.as_str()))
        {
            return Err(SubagentError::new(
                "MODEL_UNAVAILABLE",
                format!("provider \"{provider}\" does not list model \"{model}\""),
            ));
        }
        let mut selection = json!({ "provider": provider, "model": model });
        if let Some(effort) = effort {
            selection["reasoningEffort"] = json!(effort);
        }
        let selected =
            self.manager
                .select_model(&child_id, &selection, &InterruptAuthority::User)?;
        Ok(json!({ "selected": selected }))
    }

    /// Serves `interrupt` (`METHOD_INTERRUPT`).
    ///
    /// # Errors
    ///
    /// The authority refusal JSON body.
    pub fn interrupt(&self, request: &Value) -> Result<Value, SubagentError> {
        let target = string_field(request, "targetSessionId")?.to_owned();
        let authority = request.get("authority").cloned().unwrap_or(Value::Null);
        let authority = match authority.get("kind").and_then(Value::as_str) {
            Some("user") => InterruptAuthority::User,
            _ => InterruptAuthority::Ancestor {
                agent: string_field(&authority, "agent")?.to_owned(),
            },
        };
        self.manager.interrupt(&target, &authority)?;
        Ok(json!({ "accepted": true }))
    }

    /// Serves `sendMessage` (`METHOD_SEND`).
    ///
    /// # Errors
    ///
    /// The adjacency or admission refusal JSON body.
    pub fn send(&self, request: &Value) -> Result<Value, SubagentError> {
        let sender = string_field(request, "sender")?.to_owned();
        let target = string_field(request, "targetId")?.to_owned();
        let content = request
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let delivery = match request.get("delivery") {
            None | Some(Value::Null) => crate::manager::Delivery::Steer,
            Some(Value::String(mode)) if mode == "steer" => crate::manager::Delivery::Steer,
            Some(Value::String(mode)) if mode == "followUp" => crate::manager::Delivery::Queue,
            Some(other) => {
                return Err(SubagentError::new(
                    "BAD_REQUEST",
                    format!("delivery must be \"steer\" or \"followUp\", got {other}"),
                ));
            }
        };
        let message_id = self
            .manager
            .send_message_with_delivery(&sender, &target, &content, delivery)?;
        Ok(json!({ "messageId": message_id }))
    }

    /// Serves the tree-work probe (`METHOD_WAIT_FOR_CHILDREN`; the dsh
    /// `waitForTreeWork` non-blocking projection): non-root members answer
    /// false, resident unsettled/failed/closing epochs and in-flight
    /// settlement deliveries answer true.
    #[must_use]
    pub fn wait_for_children(&self, request: &Value) -> Value {
        let session_id = request
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        json!({ "progressing": self.manager.descendants_progressing(session_id) })
    }

    /// Serves `listChildren` (`METHOD_LIST_CHILDREN`).
    ///
    /// # Errors
    ///
    /// The query refusal JSON body.
    pub fn list_children(&self, request: &Value) -> Result<Value, SubagentError> {
        let parent = string_field(request, "parentSessionId")?.to_owned();
        let entries = self.manager.list_children(&parent)?;
        Ok(json!({ "entries": entries
            .iter()
            .map(catalog_entry_json)
            .collect::<Vec<_>>() }))
    }

    /// Serves `listDescendants` (`METHOD_LIST_DESCENDANTS`).
    ///
    /// # Errors
    ///
    /// The root query refusal JSON body.
    pub fn list_descendants(&self, request: &Value) -> Result<Value, SubagentError> {
        let root = string_field(request, "rootSessionId")?.to_owned();
        let rows = self.manager.list_descendants(&root)?;
        Ok(json!({ "entries": rows.iter().map(control::output_row).collect::<Vec<_>>() }))
    }

    /// Serves `rootOf` (`METHOD_ROOT_OF`): the live subagent tree root of
    /// one caller.
    ///
    /// # Errors
    ///
    /// The unauthorized refusal JSON body.
    pub fn root_of(&self, request: &Value) -> Result<Value, SubagentError> {
        let caller = string_field(request, "agent")?.to_owned();
        let root = self.manager.root_of(&caller)?;
        Ok(json!({ "root": root }))
    }

    /// Serves the `list_agents` tool body (`METHOD_LIST_AGENTS_TOOL_EXECUTE`):
    /// the caller's entire subagent tree plus shared capacity (dsh
    /// `list-agents.ts` `execute`).
    ///
    /// # Errors
    ///
    /// The listing or root refusal JSON body.
    pub fn list_agents_execute(&self, request: &Value) -> Result<Value, SubagentError> {
        let caller = string_field(request, "agent")?.to_owned();
        let root = self.manager.root_of(&caller)?;
        let capacity = self.manager.capacity_of(&caller)?;
        let mut agents = vec![control::root_entry(self.manager.is_running(&root))];
        for row in self.manager.list_descendants(&root)? {
            let running = match &row {
                control::Row::Child(child) => self.manager.is_running(&child.id),
                control::Row::Diagnostic(_) => false,
            };
            if let Some(entry) = control::list_agents_entry(&row, running) {
                agents.push(entry);
            }
        }
        Ok(json!({
            "running": capacity.running,
            "limit": capacity.limit,
            "agents": agents,
        }))
    }
}

/// The catalog entry's tool-wire shape.
fn catalog_entry_json(entry: &catalog::CatalogEntry) -> Value {
    let mut value = json!({
        "id": entry.id,
        "createdAt": entry.created_at,
        "mode": entry.mode,
    });
    if let Some(label) = &entry.label {
        value["label"] = json!(label);
    }
    if let Some(name) = &entry.name {
        value["name"] = json!(name);
    }
    value
}

/// Reads one required string field.
fn string_field<'a>(request: &'a Value, field: &str) -> Result<&'a str, SubagentError> {
    request
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| SubagentError::new("BAD_REQUEST", format!("payload requires {field}")))
}

/// Reads one optional string field.
fn optional_string(request: &Value, field: &str) -> Option<String> {
    request
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Re-exports the pure helpers the tool arms compose (the depth and
/// descriptor vocabulary the tests pin through the runtime face).
pub use depth::{delegation_depth_of, resolve_child_depth};
pub use descriptor::{DESCRIPTOR_VERSION, fold as fold_descriptor};
