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
    /// Declared definitions in declaration order.
    pub(super) definitions: Vec<Arc<dyn ToolDefinition>>,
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
        // The AgentToolRegistry per-Agent set (dsh `AgentToolRegistry.getAll`):
        // an Agent sees a conditional tool only when its set names it.
        if let Some(agent) = agent {
            let names = state.agent_tools.get(agent);
            tools.retain(|definition| {
                !state.agent_registry.contains(definition.name())
                    || names.is_some_and(|names| names.contains(definition.name()))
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

    /// Replaces the registered tools one Agent sees (dsh
    /// `AgentToolRegistry.set`). Other Agents, including the Agent's
    /// descendants, keep their own sets.
    ///
    /// # Errors
    ///
    /// Returns the dsh refusal when a name is not registered here.
    pub fn set_agent_tools(&self, agent: &str, names: &[String]) -> Result<(), RestrictError> {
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
        state
            .agent_tools
            .insert(agent.to_owned(), names.iter().cloned().collect());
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
        let definitions =
            if Self::mode_in(&state, agent, self.default_mode) == ToolPresentationMode::Native {
                Self::visible_definitions_for(&state, agent)
            } else {
                state.ptc_transport.clone().into_iter().collect()
            };
        state.next_step += 1;
        let id = state.next_step;
        state.steps.insert(id, CapturedStep { definitions });
        // Bound the map: a step released by its loop is removed; a missed
        // release keeps at most the newest 64 captures.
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

    /// The definition a captured step declared under one name, if any.
    pub(super) fn step_definition(
        state: &RegistryState,
        step: u64,
        name: &str,
    ) -> Option<Arc<dyn ToolDefinition>> {
        state.steps.get(&step).and_then(|captured| {
            captured
                .definitions
                .iter()
                .find(|definition| definition.name() == name)
                .cloned()
        })
    }

    /// The lookup against an already-held state guard (the step check and
    /// other state-locked queries run under one lock).
    pub(super) fn get_for_in(
        state: &RegistryState,
        agent: Option<&str>,
        name: &str,
        default_mode: ToolPresentationMode,
    ) -> Option<Arc<dyn ToolDefinition>> {
        // The AgentToolRegistry per-Agent set: an Agent resolves a
        // conditional tool only when its set names it (dsh
        // `AgentToolRegistry.get`).
        if let Some(agent) = agent
            && state.agent_registry.contains(name)
            && !state
                .agent_tools
                .get(agent)
                .is_some_and(|names| names.contains(name))
        {
            return None;
        }
        // A session's own registration is never filtered by its own
        // restrictions (dsh `view`'s own-layer exemption).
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
        if Self::mode_in(state, agent, default_mode) != ToolPresentationMode::Native
            && name == RUN_CODE_NAME
        {
            return state.ptc_transport.clone();
        }
        None
    }

    /// The exact definition one model step declared under one name, while
    /// the registry still offers that same definition (dsh
    /// `ToolStep.declares`).
    pub(super) fn declared_definition(
        &self,
        step: u64,
        agent: Option<&str>,
        name: &str,
    ) -> Option<Arc<dyn ToolDefinition>> {
        let state = recover(&self.state);
        let declared = Self::step_definition(&state, step, name);
        let current = Self::get_for_in(&state, agent, name, self.default_mode);
        drop(state);
        match (declared, current) {
            (Some(declared), Some(current)) if Arc::ptr_eq(&declared, &current) => Some(declared),
            _ => None,
        }
    }

    /// Resolves the definition that may execute for one execution: a call
    /// admitted by a model step executes only the exact definition the step
    /// declared, and only while the registry still offers it (dsh
    /// `ToolStep.declares` + the dispatch re-check).
    pub(super) fn resolve_execution_for(
        &self,
        exec: &crate::types::ToolExecution,
    ) -> Result<Arc<dyn ToolDefinition>, crate::types::ToolError> {
        if let Some(step) = exec.tool_step {
            let Some(declared) = self.declared_definition(step, exec.agent.as_deref(), &exec.name)
            else {
                return Err(unknown_tool_error(&exec.name, None));
            };
            if self.collapses_for(exec.agent.as_deref(), &exec.name, exec.nested()) {
                return Err(unknown_tool_error(
                    &exec.name,
                    Some(&super::collapse_route(&exec.name)),
                ));
            }
            return Ok(declared);
        }
        self.resolve_execution(exec.agent.as_deref(), &exec.name, exec.nested())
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
        let resolved = tool_step.map_or_else(
            || self.resolve_execution(agent, name, nested),
            |step| {
                self.declared_definition(step, agent, name)
                    .ok_or_else(|| unknown_tool_error(name, None))
            },
        );
        let Ok(tool) = resolved else {
            return ToolExecutionMode::Exclusive;
        };
        match catch_unwind(AssertUnwindSafe(|| tool.concurrency_safe(arguments))) {
            Ok(Some(true)) => ToolExecutionMode::Parallel,
            Ok(_) | Err(_) => ToolExecutionMode::Exclusive,
        }
    }
}
