// Rust guideline compliant 2026-10-28
//! Model-step declarations and the Agent tool registry (dsh `ToolStep` and
//! `AgentToolRegistry`): the entries one model step declared, the per-Agent
//! visible sets conditional tools ride, and the visibility lookups the
//! step-aware pipeline paths share.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use serde_json::Value;

use super::{RegistryState, RestrictError, ToolRegistry, recover};
use crate::definition::ToolDefinition;
use crate::types::{RUN_CODE_NAME, ToolExecutionMode, ToolPresentationMode, unknown_tool_error};

/// One model step's captured declarations (dsh `ToolStep`): the exact
/// definitions the step declared to its model, keyed by name. Calls from
/// that step execute only these entries; a declared tool that is removed or
/// withdrawn for the Agent fails the step's unstarted calls as
/// `UNKNOWN_TOOL`.
#[derive(Clone)]
pub(super) struct CapturedStep {
    /// Declared definitions in declaration order (the root's entries).
    pub(super) definitions: Vec<Arc<dyn ToolDefinition>>,
    /// Native registrations pinned for PTC program bindings at capture time.
    pub(super) bindings: Vec<Arc<dyn ToolDefinition>>,
}

impl ToolRegistry {
    /// The tools one agent may see: its own registrations in registration
    /// order, then the inherited globals that no restriction the agent holds
    /// masks (the fr overlay order, which the existing request-header
    /// anchors depend on; a session's own registrations are outside its own
    /// capability filter — dsh `view`'s own-layer exemption).
    pub(super) fn visible_definitions_for(
        state: &RegistryState,
        agent: Option<&str>,
    ) -> Vec<Arc<dyn ToolDefinition>> {
        let mut tools = Self::base_visible_definitions_for(state, agent);
        // The AgentToolRegistry per-Agent sets (dsh `AgentToolRegistry.getAll`):
        // an Agent sees a conditional tool only when one source's set names it.
        if let Some(agent) = agent {
            let sources = state.agent_tools.get(agent);
            tools.retain(|definition| {
                !state.agent_registry.contains(definition.name())
                    || sources.is_some_and(|sources| {
                        sources
                            .values()
                            .any(|names| names.contains(definition.name()))
                    })
            });
        }
        tools
    }

    /// The visible definitions before the per-Agent set filter (the
    /// registry's own registrations and restrictions).
    fn base_visible_definitions_for(
        state: &RegistryState,
        agent: Option<&str>,
    ) -> Vec<Arc<dyn ToolDefinition>> {
        let mut tools: Vec<Arc<dyn ToolDefinition>> = Vec::new();
        let mut shadowed: HashSet<&str> = HashSet::new();
        if let Some(agent) = agent
            && let Some(layer) = state.scoped.get(agent)
        {
            for (name, definition) in layer {
                shadowed.insert(name.as_str());
                tools.push(Arc::clone(definition));
            }
        }
        for (name, definition) in &state.tools {
            if shadowed.contains(name.as_str()) {
                continue;
            }
            if agent.is_some_and(|agent| Self::restricts_out(state, agent, name)) {
                continue;
            }
            tools.push(Arc::clone(definition));
        }
        let mut seen: HashSet<String> = tools.iter().map(|tool| tool.name().to_owned()).collect();
        for (_, source) in &state.includes {
            for definition in source.get_all_source(agent) {
                if seen.insert(definition.name().to_owned()) {
                    tools.push(definition);
                }
            }
        }
        tools
    }

    /// Registers a tool in the Agent tool registry (dsh the included
    /// `AgentToolRegistry`): the tool is listed in the unscoped view but an
    /// Agent sees it only after `set_agent_tools` names it.
    ///
    /// # Errors
    ///
    /// The same registration failure family as [`Self::register`].
    pub fn register_agent_tool(
        self: &Arc<Self>,
        definition: Arc<dyn ToolDefinition>,
    ) -> Result<super::ToolRegistration, super::RegisterError> {
        self.register_scope(None, definition, true)
    }

    /// Replaces the registered tools one Agent sees for one source (the fr
    /// carrier for dsh's per-plugin `AgentToolRegistry.set`). Other sources
    /// and other Agents, including the Agent's descendants, keep their own
    /// sets.
    ///
    /// # Errors
    ///
    /// Returns the dsh refusal when a name is not registered here.
    pub fn set_agent_tools(
        &self,
        agent: &str,
        source: &str,
        names: &[String],
    ) -> Result<(), RestrictError> {
        let mut state = recover(&self.state);
        let unknown: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|name| !state.agent_registry.contains(*name))
            .collect();
        if !unknown.is_empty() {
            let plural = if unknown.len() > 1 { "s" } else { "" };
            let listed = unknown
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(RestrictError(format!(
                "cannot add unregistered tool{plural} {listed} to an Agent"
            )));
        }
        if names.is_empty() {
            if let Some(sources) = state.agent_tools.get_mut(agent) {
                sources.remove(source);
                if sources.is_empty() {
                    state.agent_tools.remove(agent);
                }
            }
        } else {
            state
                .agent_tools
                .entry(agent.to_owned())
                .or_default()
                .insert(source.to_owned(), names.iter().cloned().collect());
        }
        drop(state);
        self.note_tools_change();
        Ok(())
    }

    /// Captures the entries a registry offers an Agent now (dsh
    /// `ToolStep.capture`); the step's declarations are the exact
    /// definitions the model step sees. Under the `ptc` presentation the
    /// root offers only its program entry, so the step declares only the
    /// transport (dsh `PtcToolRegistry.getAll`).
    pub fn capture_step(&self, agent: Option<&str>) -> u64 {
        let mut state = recover(&self.state);
        let bindings = Self::visible_definitions_for(&state, agent);
        let definitions =
            if Self::mode_in(&state, agent, self.default_mode) == ToolPresentationMode::Ptc {
                state.ptc_transport.clone().into_iter().collect()
            } else {
                bindings
                    .iter()
                    .filter(|definition| {
                        Self::root_allows_in(&state, agent, self.default_mode, definition.name())
                    })
                    .cloned()
                    .collect()
            };
        state.next_step += 1;
        let id = state.next_step;
        state.steps.insert(
            id,
            CapturedStep {
                definitions,
                bindings,
            },
        );
        if state.steps.len() > 64
            && let Some(oldest) = state.steps.keys().min().copied()
        {
            state.steps.remove(&oldest);
        }
        id
    }

    /// Releases one captured step (dsh `ToolStep` lifetime).
    pub fn release_step(&self, step: u64) {
        recover(&self.state).steps.remove(&step);
    }

    /// The declarations one captured step captured (dsh
    /// `ToolStep.declarations`), in declaration order.
    #[must_use]
    pub fn step_declarations(&self, step: u64) -> Option<Vec<Arc<dyn ToolDefinition>>> {
        recover(&self.state)
            .steps
            .get(&step)
            .map(|captured| captured.definitions.clone())
    }

    /// Lists one step's pinned program bindings with their canonical output
    /// schemas (the `list-all` face).
    #[must_use]
    pub fn listed_tools_for_step(
        &self,
        agent: Option<&str>,
        step: Option<u64>,
    ) -> Vec<super::ListedTool> {
        let state = recover(&self.state);
        let definitions = step.and_then(|step| state.steps.get(&step)).map_or_else(
            || Self::visible_definitions_for(&state, agent),
            |captured| captured.bindings.clone(),
        );
        definitions
            .into_iter()
            .map(|definition| super::ListedTool {
                name: definition.name().to_owned(),
                description: definition.description_for(agent).into_owned(),
                parameters: definition.parameters().clone(),
                output: Some(definition.output().schema.clone()),
            })
            .collect()
    }

    /// The lookup against an already-held state guard (the step check and
    /// other state-locked queries run under one lock).
    pub(super) fn get_for_in(
        state: &RegistryState,
        agent: Option<&str>,
        name: &str,
        default_mode: ToolPresentationMode,
    ) -> Option<Arc<dyn ToolDefinition>> {
        if !Self::root_allows_in(state, agent, default_mode, name) {
            return None;
        }
        if Self::mode_in(state, agent, default_mode) == ToolPresentationMode::Ptc {
            return if name == RUN_CODE_NAME {
                state.ptc_transport.clone()
            } else {
                None
            };
        }
        Self::native_get_for_in(state, agent, name)
    }

    /// Resolves one native registration (the PTC program binding source).
    pub(super) fn native_get_for_in(
        state: &RegistryState,
        agent: Option<&str>,
        name: &str,
    ) -> Option<Arc<dyn ToolDefinition>> {
        if let Some(agent) = agent
            && state.agent_registry.contains(name)
            && !state
                .agent_tools
                .get(agent)
                .is_some_and(|sources| sources.values().any(|names| names.contains(name)))
        {
            return None;
        }
        if let Some(agent) = agent
            && let Some(layer) = state.scoped.get(agent)
            && let Some(definition) = layer.get(name)
        {
            return Some(Arc::clone(definition));
        }
        if let Some(definition) = state.tools.get(name) {
            if agent.is_some_and(|agent| Self::restricts_out(state, agent, name)) {
                return None;
            }
            return Some(Arc::clone(definition));
        }
        for (_, source) in &state.includes {
            if let Some(definition) = source.get_source(name, agent) {
                return Some(definition);
            }
        }
        None
    }

    /// Resolves the definition that may execute for one execution: a call
    /// admitted by a model step executes only the exact definition the step
    /// declared, and only while the registry still offers it (dsh
    /// `ToolStep.declares` + the dispatch re-check).
    pub(super) fn resolve_execution_for(
        &self,
        exec: &crate::types::ToolExecution,
    ) -> Result<Arc<dyn ToolDefinition>, crate::types::ToolError> {
        let state = recover(&self.state);
        let root = Self::mode_in(&state, exec.agent.as_deref(), self.default_mode);
        if root == ToolPresentationMode::Ptc {
            if exec.name == RUN_CODE_NAME {
                if let Some(step) = exec.tool_step
                    && !Self::step_declares_in(&state, step, &exec.name)
                {
                    drop(state);
                    return Err(unknown_tool_error(&exec.name, None));
                }
                let transport = state.ptc_transport.clone();
                drop(state);
                return transport.ok_or_else(|| unknown_tool_error(&exec.name, None));
            }
            if !exec.nested() {
                drop(state);
                return Err(unknown_tool_error(
                    &exec.name,
                    Some(&super::collapse_route(&exec.name)),
                ));
            }
            let current = Self::native_get_for_in(&state, exec.agent.as_deref(), &exec.name);
            if let Some(step) = exec.tool_step {
                let pinned = state.steps.get(&step).and_then(|captured| {
                    captured
                        .bindings
                        .iter()
                        .find(|definition| definition.name() == exec.name)
                        .cloned()
                });
                let result = match (pinned, current) {
                    (Some(pinned), Some(current)) if Arc::ptr_eq(&pinned, &current) => Ok(pinned),
                    _ => Err(unknown_tool_error(&exec.name, None)),
                };
                drop(state);
                return result;
            }
            let result = current.ok_or_else(|| unknown_tool_error(&exec.name, None));
            drop(state);
            return result;
        }
        if let Some(step) = exec.tool_step {
            let pinned = state.steps.get(&step).and_then(|captured| {
                captured
                    .definitions
                    .iter()
                    .find(|definition| definition.name() == exec.name)
                    .cloned()
            });
            let current =
                Self::get_for_in(&state, exec.agent.as_deref(), &exec.name, self.default_mode);
            let result = match (pinned, current) {
                (Some(pinned), Some(current)) if Arc::ptr_eq(&pinned, &current) => Ok(pinned),
                _ => Err(unknown_tool_error(&exec.name, None)),
            };
            drop(state);
            return result;
        }
        if !Self::root_allows_in(&state, exec.agent.as_deref(), self.default_mode, &exec.name) {
            drop(state);
            return Err(unknown_tool_error(&exec.name, None));
        }
        let result = Self::native_get_for_in(&state, exec.agent.as_deref(), &exec.name)
            .ok_or_else(|| unknown_tool_error(&exec.name, None));
        drop(state);
        result
    }

    fn step_declares_in(state: &RegistryState, step: u64, name: &str) -> bool {
        state.steps.get(&step).is_some_and(|captured| {
            captured
                .definitions
                .iter()
                .any(|definition| definition.name() == name)
        })
    }

    /// Classifies a pending call; only an exact `true` is parallel, and a
    /// panicking classifier is exclusive (dsh try/catch fail-closed).
    #[must_use]
    pub fn execution_mode(
        &self,
        agent: Option<&str>,
        name: &str,
        arguments: &Value,
        nested: bool,
    ) -> ToolExecutionMode {
        self.execution_mode_for(agent, name, arguments, nested, None)
    }

    /// Classifies a pending call admitted by one model step (dsh
    /// `executionMode` over `source.get` with the step): a call the step
    /// did not declare resolves no definition and is exclusive.
    #[must_use]
    pub fn execution_mode_for(
        &self,
        agent: Option<&str>,
        name: &str,
        arguments: &Value,
        nested: bool,
        tool_step: Option<u64>,
    ) -> ToolExecutionMode {
        let resolved = {
            let state = recover(&self.state);
            let root = Self::mode_in(&state, agent, self.default_mode);
            let result = if root == ToolPresentationMode::Ptc {
                if name == RUN_CODE_NAME {
                    state
                        .ptc_transport
                        .clone()
                        .ok_or_else(|| unknown_tool_error(name, None))
                } else if nested {
                    let current = Self::native_get_for_in(&state, agent, name);
                    if let Some(step) = tool_step {
                        let pinned = state.steps.get(&step).and_then(|captured| {
                            captured
                                .bindings
                                .iter()
                                .find(|definition| definition.name() == name)
                                .cloned()
                        });
                        match (pinned, current) {
                            (Some(pinned), Some(current)) if Arc::ptr_eq(&pinned, &current) => {
                                Ok(pinned)
                            }
                            _ => Err(unknown_tool_error(name, None)),
                        }
                    } else {
                        current.ok_or_else(|| unknown_tool_error(name, None))
                    }
                } else {
                    Err(unknown_tool_error(name, Some(&super::collapse_route(name))))
                }
            } else if let Some(step) = tool_step {
                let pinned = state.steps.get(&step).and_then(|captured| {
                    captured
                        .definitions
                        .iter()
                        .find(|definition| definition.name() == name)
                        .cloned()
                });
                let current = Self::get_for_in(&state, agent, name, self.default_mode);
                match (pinned, current) {
                    (Some(pinned), Some(current)) if Arc::ptr_eq(&pinned, &current) => Ok(pinned),
                    _ => Err(unknown_tool_error(name, None)),
                }
            } else if !Self::root_allows_in(&state, agent, self.default_mode, name) {
                Err(unknown_tool_error(name, None))
            } else {
                Self::native_get_for_in(&state, agent, name)
                    .ok_or_else(|| unknown_tool_error(name, None))
            };
            drop(state);
            result
        };
        let Ok(tool) = resolved else {
            return ToolExecutionMode::Exclusive;
        };
        match catch_unwind(AssertUnwindSafe(|| tool.concurrency_safe(arguments))) {
            Ok(Some(true)) => ToolExecutionMode::Parallel,
            Ok(_) | Err(_) => ToolExecutionMode::Exclusive,
        }
    }
}
