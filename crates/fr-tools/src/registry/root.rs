// Rust guideline compliant 2026-12-30
//! Root registry selection, native allow filters, and included sources
//! (dsh `tools.setRoot()` / `include()`).

use std::sync::Arc;

use crate::definition::ToolDefinition;
use crate::types::{RUN_CODE_NAME, ToolError, ToolPresentationMode, unknown_tool_error};

use super::{
    ModeRegistration, RegistryState, RestrictError, ToolRegistry, collapse_route, recover,
};

/// One registry source another registry can include (dsh `ToolSource`).
pub trait ToolSource: Send + Sync {
    /// Resolves one entry for the viewing scope.
    fn get_source(&self, name: &str, agent: Option<&str>) -> Option<Arc<dyn ToolDefinition>>;
    /// Lists every entry the viewing scope sees.
    fn get_all_source(&self, agent: Option<&str>) -> Vec<Arc<dyn ToolDefinition>>;
}

impl ToolSource for ToolRegistry {
    fn get_source(&self, name: &str, agent: Option<&str>) -> Option<Arc<dyn ToolDefinition>> {
        self.get_for(agent, name)
    }

    fn get_all_source(&self, agent: Option<&str>) -> Vec<Arc<dyn ToolDefinition>> {
        let state = recover(&self.state);
        Self::visible_definitions_for(&state, agent)
    }
}

/// An inclusion disposer: dropping it removes the source.
#[derive(Debug)]
pub struct IncludeRegistration {
    registry: Arc<ToolRegistry>,
    id: u64,
}

impl Drop for IncludeRegistration {
    fn drop(&mut self) {
        let changed = {
            let mut state = recover(&self.registry.state);
            let before = state.includes.len();
            state.includes.retain(|(id, _)| *id != self.id);
            state.includes.len() != before
        };
        if changed {
            self.registry.bump_revision();
            self.registry.emitter.tools_change();
        }
    }
}

impl ToolRegistry {
    /// Selects one agent's root registry and optional native allow list
    /// (dsh `tools.setRoot()` for a scoped context).
    ///
    /// # Errors
    ///
    /// The missing-scope or second-declaration refusal.
    pub fn set_root(
        self: &Arc<Self>,
        agent: &str,
        mode: ToolPresentationMode,
        allow: Option<Vec<String>>,
        replace: bool,
    ) -> Result<ModeRegistration, RestrictError> {
        if agent.is_empty() {
            return Err(RestrictError(
                "tools.setRoot() requires a scoped context (agent.ctx)".to_owned(),
            ));
        }
        let mut state = recover(&self.state);
        if !replace && state.modes.contains_key(agent) {
            return Err(RestrictError(
                "Only one root tool registry may be installed in each scope".to_owned(),
            ));
        }
        state.next_mode += 1;
        let id = state.next_mode;
        state.modes.insert(agent.to_owned(), (id, mode));
        state.root_allow.insert(
            agent.to_owned(),
            allow.map(|names| names.into_iter().collect()),
        );
        drop(state);
        self.note_tools_change();
        Ok(ModeRegistration {
            registry: Arc::clone(self),
            agent: agent.to_owned(),
            id,
        })
    }

    /// Installs the unscoped deployment root kind and optional native allow
    /// list (the fr row-config face of `tools.setRoot()`).
    pub fn set_default_root(&mut self, mode: ToolPresentationMode, allow: Option<Vec<String>>) {
        self.default_mode = mode;
        recover(&self.state).default_root_allow = allow.map(|names| names.into_iter().collect());
    }

    /// Includes another registry's entries in this registry (dsh `include`).
    pub fn include(self: &Arc<Self>, source: Arc<dyn ToolSource>) -> IncludeRegistration {
        let id = {
            let mut state = recover(&self.state);
            state.next_include += 1;
            let id = state.next_include;
            state.includes.push((id, source));
            id
        };
        self.note_tools_change();
        IncludeRegistration {
            registry: Arc::clone(self),
            id,
        }
    }

    /// Whether the scope's selected root admits a model-facing entry name.
    #[must_use]
    pub fn root_allows(&self, agent: Option<&str>, name: &str) -> bool {
        let state = recover(&self.state);
        Self::root_allows_in(&state, agent, self.default_mode, name)
    }

    pub(super) fn root_allows_in(
        state: &RegistryState,
        agent: Option<&str>,
        default_mode: ToolPresentationMode,
        name: &str,
    ) -> bool {
        if Self::mode_in(state, agent, default_mode) == ToolPresentationMode::Ptc {
            return name == RUN_CODE_NAME;
        }
        let allow = agent
            .and_then(|agent| state.root_allow.get(agent))
            .map_or(state.default_root_allow.as_ref(), Option::as_ref);
        allow.is_none_or(|allow| allow.contains(name))
    }

    /// Resolves the definition that may execute for a call (dsh
    /// `resolveExecution`).
    pub(super) fn resolve_execution(
        &self,
        agent: Option<&str>,
        name: &str,
        nested: bool,
    ) -> Result<Arc<dyn ToolDefinition>, ToolError> {
        let (resolved, collapsed) = self.resolve_for_input(agent, name, nested, None);
        match resolved {
            Some(definition) => Ok(definition),
            None if collapsed => Err(unknown_tool_error(name, Some(&collapse_route(name)))),
            None => Err(unknown_tool_error(name, None)),
        }
    }

    /// Resolves one call's definition against the scope's selected root,
    /// returning the definition and whether a model-direct binding call was
    /// refused by the PTC root collapse.
    pub(super) fn resolve_for_input(
        &self,
        agent: Option<&str>,
        name: &str,
        nested: bool,
        tool_step: Option<u64>,
    ) -> (Option<Arc<dyn ToolDefinition>>, bool) {
        let state = recover(&self.state);
        let root = Self::mode_in(&state, agent, self.default_mode);
        if root == ToolPresentationMode::Ptc {
            if name == RUN_CODE_NAME {
                if let Some(step) = tool_step
                    && !state.steps.get(&step).is_some_and(|captured| {
                        captured
                            .definitions
                            .iter()
                            .any(|definition| definition.name() == RUN_CODE_NAME)
                    })
                {
                    drop(state);
                    return (None, false);
                }
                let transport = state.ptc_transport.clone();
                drop(state);
                return (transport, false);
            }
            if !nested {
                let registered = Self::native_get_for_in(&state, agent, name).is_some();
                drop(state);
                return (None, registered);
            }
            let current = Self::native_get_for_in(&state, agent, name);
            if let Some(step) = tool_step {
                let pinned = state.steps.get(&step).and_then(|captured| {
                    captured
                        .bindings
                        .iter()
                        .find(|definition| definition.name() == name)
                        .cloned()
                });
                let result = match (pinned, current) {
                    (Some(pinned), Some(current)) if Arc::ptr_eq(&pinned, &current) => {
                        (Some(pinned), false)
                    }
                    _ => (None, false),
                };
                drop(state);
                return result;
            }
            drop(state);
            return (current, false);
        }
        if let Some(step) = tool_step {
            let pinned = state.steps.get(&step).and_then(|captured| {
                captured
                    .definitions
                    .iter()
                    .find(|definition| definition.name() == name)
                    .cloned()
            });
            let current = Self::get_for_in(&state, agent, name, self.default_mode);
            let result = match (pinned, current) {
                (Some(pinned), Some(current)) if Arc::ptr_eq(&pinned, &current) => {
                    (Some(pinned), false)
                }
                _ => (None, false),
            };
            drop(state);
            return result;
        }
        if !Self::root_allows_in(&state, agent, self.default_mode, name) {
            drop(state);
            return (None, false);
        }
        let result = (Self::native_get_for_in(&state, agent, name), false);
        drop(state);
        result
    }
    /// The visible definitions for one calling agent: its session overlay
    /// in registration order, then the unshadowed globals, then the
    /// transport under a non-native mode.
    #[must_use]
    pub fn visible_tools_for(&self, agent: Option<&str>) -> Vec<Arc<dyn ToolDefinition>> {
        let state = recover(&self.state);
        let tools = if Self::mode_in(&state, agent, self.default_mode) == ToolPresentationMode::Ptc
        {
            state.ptc_transport.clone().into_iter().collect()
        } else {
            Self::visible_definitions_for(&state, agent)
                .into_iter()
                .filter(|definition| {
                    Self::root_allows_in(&state, agent, self.default_mode, definition.name())
                })
                .collect()
        };
        drop(state);
        tools
    }
    /// The presentation one agent sees: its own declaration, else the
    /// deployment default (dsh `modeFor`).
    #[must_use]
    pub fn mode_for(&self, agent: Option<&str>) -> ToolPresentationMode {
        let modes = recover(&self.state);
        Self::mode_in(&modes, agent, self.default_mode)
    }

    /// The mode lookup against an already-held state guard (the query faces
    /// run under the state lock; re-locking the same non-reentrant mutex
    /// would deadlock).
    pub(super) fn mode_in(
        state: &RegistryState,
        agent: Option<&str>,
        default_mode: ToolPresentationMode,
    ) -> ToolPresentationMode {
        agent
            .and_then(|agent| state.modes.get(agent).map(|(_, mode)| *mode))
            .unwrap_or(default_mode)
    }
}
