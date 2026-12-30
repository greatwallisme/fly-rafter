// Rust guideline compliant 2026-10-28
//! The model-step, Agent-tool-registry, and guidance faces of the `tools`
//! service (dsh `ToolStep` / `AgentToolRegistry` / `ToolDefinition.guidance`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    BoundMode, PresentAsRequest, ServiceError, ToolsService, WireRegistration, decode, encode,
    scoped_agent_field,
};
use crate::types::{ToolExecutionToken, ToolPresentationMode};

/// The wire form of one enclosing execution reference: a bare token (the
/// legacy fr-ptc frame) or the dsh `{token, host}` object.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WireToolCallParent {
    /// A bare enclosing token (host is the local host).
    Token(ToolExecutionToken),
    /// The dsh `{token, host}` object.
    Parent(crate::types::ToolCallParent),
}

impl WireToolCallParent {
    /// The registry parent value.
    #[must_use]
    pub fn into_parent(self) -> crate::types::ToolCallParent {
        match self {
            Self::Token(token) => crate::types::ToolCallParent { token, host: None },
            Self::Parent(parent) => parent,
        }
    }
}

/// The decoded `wire-schemas` scope: the optional agent, the caller's
/// cached schema revision, and the model step whose declarations the
/// assembly lists.
type WireSchemasScope = (Option<String>, Option<u64>, Option<u64>);

/// Decodes the optional scope, the caller's cached schema revision, and the
/// model step whose declarations the assembly lists for `wire-schemas`; the
/// small context object is the only payload parsed here.
pub(super) fn wire_schemas_scope(payload: &[u8]) -> Result<WireSchemasScope, ServiceError> {
    if payload.is_empty() {
        return Ok((None, None, None));
    }
    let value: Value = serde_json::from_slice(payload)
        .map_err(|error| ServiceError(format!("scope payload decode failed: {error}")))?;
    let agent = value
        .get("agent")
        .and_then(Value::as_str)
        .or_else(|| value.get("sessionId").and_then(Value::as_str))
        .map(str::to_owned);
    let revision = value.get("schemaRevision").and_then(Value::as_u64);
    let tool_step = value.get("toolStep").and_then(Value::as_u64);
    Ok((agent, revision, tool_step))
}

impl ToolsService {
    /// Serves the step-declared `wire-schemas` reply: a model step's
    /// declarations come from its captured entries (dsh
    /// `ToolStep.declarations`), not the registry's current view, so
    /// additions and replacements made while the model responds take effect
    /// in the next step.
    pub(super) fn serve_wire_schemas_step(
        &self,
        agent: Option<&str>,
        step: u64,
        revision: u64,
    ) -> Result<Vec<u8>, ServiceError> {
        let Some(definitions) = self.registry.step_declarations(step) else {
            return Err(ServiceError(format!(
                "tools wire-schemas: unknown model step {step}"
            )));
        };
        let schemas: Vec<crate::types::ToolSchema> = definitions
            .iter()
            .map(|definition| crate::types::ToolSchema {
                name: definition.name().to_owned(),
                description: definition.description_for(agent).into_owned(),
                parameters: definition.parameters().clone(),
                defer_loading: definition.defer_loading().then_some(true),
            })
            .collect();
        let known_names: Vec<String> = definitions
            .iter()
            .map(|definition| definition.name().to_owned())
            .collect();
        let available_names = self.registry.available_tool_names(agent);
        encode(&serde_json::json!({
            "schemas": schemas,
            "knownNames": known_names,
            "availableNames": available_names,
            "revision": revision,
        }))
    }

    /// Serves `capture-step` (`{agent?}` → `{step}`; dsh `ToolStep.capture`).
    pub(super) fn serve_capture_step(&self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let agent = scoped_agent_field(payload)?;
        let step = self.registry.capture_step(agent.as_deref());
        encode(&serde_json::json!({ "step": step }))
    }

    /// Serves `release-step` (`{step}` → `{}`; dsh `ToolStep` lifetime).
    pub(super) fn serve_release_step(&self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: Value = decode(payload, "release-step")?;
        if let Some(step) = request.get("step").and_then(Value::as_u64) {
            self.registry.release_step(step);
        }
        encode(&serde_json::json!({}))
    }

    /// Serves `set-agent-tools` (`{agent, names, source?}` → `{}`; dsh
    /// `AgentToolRegistry.set`). `source` selects the registering plugin's
    /// set; omission keeps the original single-source behavior.
    pub(super) fn serve_set_agent_tools(&self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: Value = decode(payload, "set-agent-tools")?;
        let agent = request
            .get("agent")
            .and_then(Value::as_str)
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| {
                ServiceError("tools set-agent-tools payload requires agent".to_owned())
            })?;
        let source = request
            .get("source")
            .and_then(Value::as_str)
            .filter(|source| !source.is_empty())
            .unwrap_or("default");
        let names: Vec<String> = request
            .get("names")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        self.registry
            .set_agent_tools(agent, source, &names)
            .map_err(|error| ServiceError(error.0))?;
        encode(&serde_json::json!({}))
    }

    /// Registers one tool's guidance section with the system-prompt service
    /// (dsh `ctx.tools.register` registers the section in the same effect).
    pub(super) fn register_guidance(
        &self,
        name: &str,
        guidance: &crate::definition::ToolGuidance,
    ) -> Result<String, ServiceError> {
        let seam = self.seam.ok_or_else(|| {
            ServiceError("tools guidance requires the attached host seam".to_owned())
        })?;
        let section = guidance.section_name(name);
        let payload = serde_json::json!({
            "name": section,
            "order": guidance.order,
            "text": guidance.text,
            "retirement": guidance.retirement,
            "requiresTool": name,
        });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| ServiceError(format!("guidance section encode failed: {error}")))?;
        seam.require(
            fr_wire::services::system_prompt::SERVICE_NAME,
            fr_wire::services::system_prompt::METHOD_REGISTER_SECTION,
            &bytes,
        )
        .map_err(|error| ServiceError(format!("guidance section registration failed: {error}")))?;
        Ok(section)
    }

    /// Removes one tool's guidance section from the system-prompt service.
    pub(super) fn unregister_guidance(&self, section: &str) {
        let Some(seam) = self.seam else {
            return;
        };
        let payload = serde_json::json!({ "kind": "section", "name": section });
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            let _ = seam.require(
                fr_wire::services::system_prompt::SERVICE_NAME,
                fr_wire::services::system_prompt::METHOD_UNREGISTER,
                &bytes,
            );
        }
    }

    /// Releases every wire registration owned by one activation; an
    /// unknown owner is a no-op (the kernel delivery is idempotent).
    ///
    /// # Errors
    ///
    /// The payload decode refusal.
    pub(super) fn serve_release(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: Value = decode(payload, "release")?;
        let owner = request
            .get("owner")
            .and_then(Value::as_u64)
            .ok_or_else(|| ServiceError("tools release payload requires owner".to_owned()))?;
        let removed: Vec<WireRegistration> = {
            let mut kept = std::collections::HashMap::new();
            let mut removed = Vec::new();
            for (id, entry) in self.wire_registrations.drain() {
                if entry.owner == Some(owner) {
                    removed.push(entry);
                } else {
                    kept.insert(id, entry);
                }
            }
            self.wire_registrations = kept;
            removed
        };
        for entry in &removed {
            if let Some(section) = &entry.guidance_section {
                self.unregister_guidance(section);
            }
        }
        self.prune_dead_wire_registrations();
        encode(&serde_json::json!({}))
    }

    /// Drops wire registrations whose owner activation is gone (an
    /// orphaned teardown past the kernel's cleanup budget); the dropped
    /// disposers unregister the tools.
    pub(super) fn prune_dead_wire_registrations(&mut self) {
        let Some(seam) = self.seam else {
            return;
        };
        let dead: Vec<String> = self
            .wire_registrations
            .iter()
            .filter(|(_, entry)| entry.owner.is_some_and(|id| !seam.activation_alive(id)))
            .map(|(id, _)| id.clone())
            .collect();
        for id in dead {
            if let Some(entry) = self.wire_registrations.remove(&id)
                && let Some(section) = &entry.guidance_section
            {
                self.unregister_guidance(section);
            }
        }
    }

    /// Removes one wire registration by id; a second call is a no-op.
    ///
    /// # Errors
    ///
    /// The payload decode refusal.
    pub(super) fn serve_unregister(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: Value = decode(payload, "unregister")?;
        let id = request
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| ServiceError("tools unregister payload requires id".to_owned()))?;
        let dropped = self.wire_registrations.remove(id);
        if let Some(section) = dropped
            .as_ref()
            .and_then(|entry| entry.guidance_section.as_deref())
        {
            self.unregister_guidance(section);
        }
        encode(&serde_json::json!({ "removed": dropped.is_some() }))
    }
}

impl ToolsService {
    /// Reads the tool names visible to one Agent (`{agent?}` → `{names}`).
    ///
    /// # Errors
    ///
    /// The payload decode refusal.
    pub(super) fn serve_available_names(&self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let agent = if payload.is_empty() {
            None
        } else {
            let request: Value = decode(payload, "available-names")?;
            request
                .get("agent")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let names = self.registry.available_tool_names(agent.as_deref());
        encode(&serde_json::json!({ "names": names }))
    }
}

/// Reads the optional `{agent}` filter of a settle pull.
///
/// # Errors
///
/// The payload decode refusal.
pub(super) fn settled_agent_filter(payload: &[u8]) -> Result<Option<String>, ServiceError> {
    if payload.is_empty() {
        return Ok(None);
    }
    let value: Value = decode(payload, "settled")?;
    let agent = value
        .get("agent")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(agent)
}

/// Decodes the optional `{agent?, toolStep?}` scope of `list-all`.
pub(super) fn list_all_scope(
    payload: &[u8],
) -> Result<(Option<String>, Option<u64>), ServiceError> {
    if payload.is_empty() {
        return Ok((None, None));
    }
    let value: Value = serde_json::from_slice(payload)
        .map_err(|error| ServiceError(format!("scope payload decode failed: {error}")))?;
    let agent = value
        .get("agent")
        .and_then(Value::as_str)
        .or_else(|| value.get("sessionId").and_then(Value::as_str))
        .map(str::to_owned);
    let tool_step = value
        .get("toolStep")
        .or_else(|| value.get("tool_step"))
        .and_then(Value::as_u64);
    Ok((agent, tool_step))
}

impl ToolsService {
    /// Serves `set-root`: selects one agent's native or PTC root registry
    /// (dsh `tools.setRoot()`).
    pub(super) fn serve_set_root(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: Value = decode(payload, "set-root")?;
        let agent = request
            .get("agent")
            .and_then(Value::as_str)
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| ServiceError("tools set-root payload requires agent".to_owned()))?
            .to_owned();
        let kind = match request.get("kind").and_then(Value::as_str) {
            Some("native") => ToolPresentationMode::Native,
            Some("ptc") => ToolPresentationMode::Ptc,
            Some(other) => {
                return Err(ServiceError(format!(
                    "tools set-root kind \"{other}\" is not a root registry (native | ptc)"
                )));
            }
            None => {
                return Err(ServiceError(
                    "tools set-root payload requires kind".to_owned(),
                ));
            }
        };
        let allow = match request.get("allow") {
            None | Some(Value::Null) => None,
            Some(Value::Array(names)) => {
                let mut parsed = Vec::with_capacity(names.len());
                for name in names {
                    let Some(name) = name.as_str() else {
                        return Err(ServiceError(
                            "tools set-root allow entries must be strings".to_owned(),
                        ));
                    };
                    parsed.push(name.to_owned());
                }
                Some(parsed)
            }
            Some(_) => {
                return Err(ServiceError(
                    "tools set-root allow must be an array of strings".to_owned(),
                ));
            }
        };
        let replace = request
            .get("replace")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let registration = self
            .registry
            .set_root(&agent, kind, allow, replace)
            .map_err(|error| ServiceError(error.0))?;
        self.modes.insert(
            agent.clone(),
            BoundMode {
                _registration: registration,
                mode: kind,
            },
        );
        encode(&serde_json::json!({
            "agent": agent,
            "kind": match kind {
                ToolPresentationMode::Native => "native",
                ToolPresentationMode::Ptc => "ptc",
            },
        }))
    }
    pub(super) fn serve_present_as(&mut self, payload: &[u8]) -> Result<Vec<u8>, ServiceError> {
        let request: PresentAsRequest = decode(payload, "present-as")?;
        let agent = request
            .agent
            .filter(|agent| !agent.is_empty())
            .ok_or_else(|| ServiceError("tools present-as payload requires agent".to_owned()))?;
        let mode = match request.mode.as_str() {
            "native" => ToolPresentationMode::Native,
            "ptc" => ToolPresentationMode::Ptc,
            other => {
                return Err(ServiceError(format!(
                    "tools present-as mode \"{other}\" is not a presentation mode (native | ptc)"
                )));
            }
        };
        if let Some(bound) = self.modes.get(&agent)
            && bound.mode == mode
        {
            return encode(&serde_json::json!({ "agent": agent, "idempotent": true }));
        }
        if self.modes.contains_key(&agent) && !request.replace {
            return Err(ServiceError(format!(
                "tools.presentAs(\"{}\") conflicts with the mode already declared for this scope; one composition selects one presentation",
                request.mode
            )));
        }
        let registration = if request.replace {
            self.registry
                .present_as_replace(&agent, mode)
                .map_err(|error| ServiceError(error.to_string()))?
        } else {
            self.registry
                .present_as(&agent, mode)
                .map_err(|error| ServiceError(error.to_string()))?
        };
        self.modes.insert(
            agent.clone(),
            BoundMode {
                _registration: registration,
                mode,
            },
        );
        encode(&serde_json::json!({ "agent": agent, "idempotent": false }))
    }
}
