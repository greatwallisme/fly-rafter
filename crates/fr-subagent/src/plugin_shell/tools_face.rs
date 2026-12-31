// Rust guideline compliant 2026-12-30
//! The tool-facing execute/render arms and the section/identity context
//! providers (the 0.4 subagent tool surface).

use super::providers::require_json;
use super::{ShellState, error_text, provider_for};
use crate::wire;
use serde_json::{Value, json};

/// The route resolution one delegation call carries to its start body.
pub(super) struct ResolvedRoute {
    /// The effective child route.
    pub(super) requested: crate::manager::ChildRoute,
    /// Whether an explicit provider/model pair clears inherited effort.
    pub(super) clear_effort: bool,
    /// The parent's current selection (the disabled-setting fallback).
    pub(super) parent_selection: Option<crate::manager::ChildRoute>,
    /// Whether the Host setting supplied a default route.
    settings_route: bool,
}

impl ShellState {
    /// The delegation tool arm: resolves the preset and child route,
    /// preflights external routes, and starts the activation.
    fn execute_delegation_tool(
        &self,
        method: u32,
        caller: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let provider = provider_for(method, &self.default_provider);
        let prompt = args
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagent payload requires prompt".to_owned())?;
        let description = args
            .get("description")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagent payload requires description".to_owned())?;
        let fork = method == wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE;
        let preset = match self.resolve_agent_preset(args, fork) {
            Ok(preset) => preset,
            Err(error) => return Ok(tool_error(&error)),
        };
        let model_request = crate::model_selection::delegation_model_request(args);
        let resolved = match self.resolve_delegation_route(caller, &model_request, fork) {
            Ok(resolved) => resolved,
            Err(error) => return Ok(tool_error(&error)),
        };
        if let Err(error) = self.preflight_external_route(
            provider,
            &model_request,
            &resolved.requested,
            resolved.parent_selection.as_ref(),
            resolved.settings_route,
            fork,
        ) {
            return Ok(tool_error(&error));
        }
        let body = delegation_start_body(&DelegationStart {
            provider,
            caller,
            args,
            prompt,
            description,
            max_depth: self.runtime.resolve_max_depth(),
            agent_preset: preset.as_deref(),
            route: &resolved.requested,
            clear_inherited_effort: resolved.clear_effort,
        });
        match self.runtime.start(&body) {
            Ok(reply) => {
                let name = reply
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                // The canonical tool value matches the declared output
                // schema (the activation contract).
                Ok(json!({ "value": { "kind": "activation", "name": name } }))
            }
            Err(error) => Ok(tool_error(&error)),
        }
    }

    /// Resolves the child route for one delegation call (dsh
    /// `requestedAgentOptions` + the Host setting defaults).
    pub(super) fn resolve_delegation_route(
        &self,
        caller: &str,
        model_request: &crate::model_selection::DelegationModelRequest,
        fork: bool,
    ) -> Result<ResolvedRoute, crate::domain::SubagentError> {
        // Fork inherits the parent's route and never selects one (route
        // fields are absent from its schema; a forged field is refused).
        let enabled = self.model_selection && !fork;
        let routes = if enabled && model_request.is_present() {
            self.runtime.settings().allowed_routes()?
        } else {
            None
        };
        let settings_route = if enabled
            && !model_request.is_present()
            && self.agent_options.provider.is_none()
            && self.agent_options.model.is_none()
        {
            self.runtime.settings().default_route()
        } else {
            None
        };
        let configured = if fork {
            crate::manager::ChildRoute::default()
        } else {
            settings_route.as_ref().map_or_else(
                || self.agent_options.clone(),
                |route| crate::manager::ChildRoute {
                    provider: Some(route.provider.clone()),
                    model: Some(route.model.clone()),
                    reasoning_effort: None,
                    max_tokens: self.agent_options.max_tokens,
                },
            )
        };
        let parent_selection = self.runtime.manager.model_selection_of(caller);
        let (requested, clear_effort) = crate::model_selection::requested_agent_options(
            &configured,
            model_request,
            enabled,
            routes.as_deref(),
            parent_selection.as_ref(),
        )?;
        Ok(ResolvedRoute {
            requested,
            // The settings default route carries an explicit
            // `reasoningEffort: undefined` in dsh, clearing inherited effort.
            clear_effort: clear_effort || settings_route.is_some(),
            parent_selection,
            settings_route: settings_route.is_some(),
        })
    }

    /// Preflights an external provider's child route through the live LLM
    /// runtime (dsh `preflightChildLlmRoute`).
    fn preflight_external_route(
        &self,
        provider: &str,
        model_request: &crate::model_selection::DelegationModelRequest,
        requested: &crate::manager::ChildRoute,
        parent_selection: Option<&crate::manager::ChildRoute>,
        settings_route: bool,
        fork: bool,
    ) -> Result<(), crate::domain::SubagentError> {
        if fork {
            return Ok(());
        }
        let requires_preflight = model_request.is_present()
            || crate::model_selection::has_configured_llm_selection(&self.agent_options)
            || settings_route;
        let external = self
            .runtime
            .manager
            .provider_is_external(provider)
            .unwrap_or(false);
        if !external || !requires_preflight {
            return Ok(());
        }
        let effective_provider = requested
            .provider
            .clone()
            .or_else(|| parent_selection.and_then(|p| p.provider.clone()));
        let effective_model = requested
            .model
            .clone()
            .or_else(|| parent_selection.and_then(|p| p.model.clone()));
        let (Some(effective_provider), Some(effective_model)) =
            (effective_provider, effective_model)
        else {
            return Err(crate::domain::SubagentError::new(
                "MODEL_UNAVAILABLE",
                "cannot select child LLM values without an effective provider and model",
            ));
        };
        let route_changed = parent_selection.is_none_or(|p| {
            p.provider.as_deref() != Some(effective_provider.as_str())
                || p.model.as_deref() != Some(effective_model.as_str())
        });
        let inherit_parent_effort = !settings_route && !model_request.is_present();
        let effort = requested
            .reasoning_effort
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                if inherit_parent_effort && !route_changed {
                    parent_selection
                        .and_then(|p| p.reasoning_effort.as_ref())
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                } else {
                    None
                }
            });
        let mut config = json!({
            "provider": effective_provider,
            "model": effective_model,
        });
        if let Some(effort) = effort {
            config["reasoningEffort"] = json!(effort);
        }
        self.runtime
            .manager
            .prepare_call(&config)
            .map_err(|detail| crate::domain::SubagentError::new("MODEL_UNAVAILABLE", detail))?;
        if !self.runtime.manager.provider_exists(provider) {
            return Err(crate::domain::SubagentError::new(
                "PROVIDER_CHANGED",
                format!(
                    "subagent provider \"{provider}\" changed while resolving the child LLM route; retry the delegation"
                ),
            ));
        }
        Ok(())
    }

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
                let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                self.execute_delegation_tool(method, caller, &args)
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
        if !self.runtime.manager.agent_is_live(&session_id) {
            return Ok(Value::String(String::new()));
        }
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

/// The inputs one delegation tool call turns into a `startActivation` body.
pub(super) struct DelegationStart<'a> {
    /// The provider the tool binds.
    pub(super) provider: &'a str,
    /// The calling agent id.
    pub(super) caller: &'a str,
    /// The parsed tool arguments.
    pub(super) args: &'a Value,
    /// The task prompt.
    pub(super) prompt: &'a str,
    /// The display label.
    pub(super) description: &'a str,
    /// The resolved depth cap.
    pub(super) max_depth: Option<u64>,
    /// The resolved independent child preset.
    pub(super) agent_preset: Option<&'a str>,
    /// The resolved child route.
    pub(super) route: &'a crate::manager::ChildRoute,
    /// Whether an explicit provider/model pair clears inherited effort.
    pub(super) clear_inherited_effort: bool,
}

/// Builds the `startActivation` body one delegation tool call sends (dsh
/// `tool-subagent`'s request literal).
pub(super) fn delegation_start_body(spec: &DelegationStart<'_>) -> Value {
    let mut request = json!({
        "parentId": spec.caller,
        "prompt": [{ "type": "text", "text": spec.prompt }],
    });
    if let Some(max_depth) = spec.max_depth {
        request["maxDepth"] = json!(max_depth);
    }
    if let Some(preset) = spec.agent_preset {
        request["agentPreset"] = json!(preset);
    }
    if let Some(provider) = &spec.route.provider {
        request["routeProvider"] = json!(provider);
    }
    if let Some(model) = &spec.route.model {
        request["routeModel"] = json!(model);
    }
    if let Some(effort) = spec.route.reasoning_effort.as_ref().and_then(Value::as_str) {
        request["routeReasoningEffort"] = json!(effort);
    }
    if let Some(max_tokens) = spec.route.max_tokens {
        request["routeMaxTokens"] = json!(max_tokens);
    }
    if spec.clear_inherited_effort {
        request["clearInheritedEffort"] = json!(true);
    }
    let mut body = json!({
        "provider": spec.provider,
        "label": spec.description,
        "request": request,
    });
    if let Some(name) = spec.args.get("name").and_then(Value::as_str) {
        body["name"] = json!(name);
    }
    body
}

#[cfg(test)]
#[test]
fn the_fork_tool_never_selects_a_route_or_settings_default() {
    let (seams, manager) = crate::manager_tests::harness(crate::manager::Config {
        max_depth: 1,
        max_active: 8,
    });
    crate::manager_tests::parent_fixture(&seams);
    seams.script_model_selection(
        "parent-1",
        serde_json::json!({
            "lastUsed": { "provider": "p1", "model": "m1", "reasoningEffort": "high" }
        }),
    );
    let settings =
        crate::model_selection::ModelSelectionSettings::from_config(&serde_json::json!({
            "enabled": true,
            "allowed-models": [{ "provider": "p2", "model": "m2" }],
            "default-model": { "provider": "p2", "model": "m2" },
        }));
    let outbound = super::Outbound::new(fr_wire::vtable::inert_host_exports());
    let runtime = crate::runtime::Runtime::new(
        manager,
        crate::manager::ConfiguredDepth::HostDefault,
        true,
        false,
        settings,
    );
    let state = ShellState {
        runtime,
        default_provider: "spawn".to_owned(),
        tool_depth: crate::manager::ConfiguredDepth::HostDefault,
        outbound,
        default_tool_name: "subagent".to_owned(),
        max_active: 8,
        model_discovery: false,
        delegation_tool_names: vec!["subagent".to_owned(), "subagent_fork".to_owned()],
        agent_preset: None,
        allowed_agent_presets: None,
        model_selection: true,
        agent_options: crate::manager::ChildRoute {
            provider: Some("p2".to_owned()),
            model: Some("m2".to_owned()),
            ..crate::manager::ChildRoute::default()
        },
        archive_pending: std::sync::Mutex::new(None),
    };
    // A forged route field on the fork tool is refused.
    let reply = state
        .serve(
            wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE,
            br#"{"call":{"agent":"parent-1","arguments":{"prompt":"p","description":"d","provider":"p1","model":"m1"}}}"#,
        )
        .expect("the fork tool answers");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        parsed["error"]["code"],
        serde_json::json!("MODEL_SELECTION_DISABLED")
    );
    // The spawn tool applies the settings default route and clears the
    // inherited effort.
    let reply = state
        .serve(
            wire::METHOD_SUBAGENT_TOOL_EXECUTE,
            br#"{"call":{"agent":"parent-1","arguments":{"prompt":"p","description":"d"}}}"#,
        )
        .expect("the spawn tool answers");
    let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["value"]["kind"], serde_json::json!("activation"));
    let create = {
        let creates = seams.creates.lock().expect("creates lock");
        creates.last().cloned().expect("the child create")
    };
    assert_eq!(create.route.provider.as_deref(), Some("p2"));
    assert_eq!(create.route.model.as_deref(), Some("m2"));
    assert_eq!(create.route.reasoning_effort, None);
}
