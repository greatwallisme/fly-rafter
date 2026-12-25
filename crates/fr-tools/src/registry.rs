// Rust guideline compliant 2026-10-28
//! Tool registry and execution pipeline (dsh `core/tools/src/index.ts`
//! `ToolRuntime`, verbatim semantics on a synchronous per-call stage model).
//!
//! Where dsh drives the five stages over async waterfalls, this port runs
//! each call's pipeline sequentially — the async surface of dsh exists for
//! sibling concurrency, which the loop-side scheduler owns by running one
//! pipeline per call. Stage listeners are ordered callbacks (decision
//! Q101′A): registration order = trigger order, a listener that ignores its
//! continuation vetoes the rest (the dsh waterfall `Next` contract), and
//! around-dispatch listeners distinguish pass-through canonical results from
//! authored ones (the dsh `WeakMap` identity mark). The scoped layer system
//! is structurally absent in M1 (single global layer, judgment Q82-A); the
//! layer-shaped tables keep a Phase 18 extension path. Mutex poisoning
//! recovers by re-adopting the guard: pipeline closures run outside the
//! locks and their panics are contained by `catch_unwind`.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

use fr_wire::{ContentBlock, Message};
use indexmap::IndexMap;
use serde_json::Value;

use crate::definition::{ToolDefinition, ToolOutput, ToolRunContext};
use crate::json_schema::validate_json_schema_value;
use crate::signal::ToolSignal;
use crate::types::{
    PostToolDecision, PreToolDecision, RUN_CODE_NAME, ToolError, ToolExecution,
    ToolExecutionFailure, ToolExecutionInput, ToolExecutionMode, ToolExecutionResult,
    ToolExecutionSuccess, ToolExecutionToken, ToolFailure, ToolGuard, ToolPresentationMode,
    ToolSchema, invalid_output_error, text_content, tool_aborted_before_dispatch_result,
    tool_aborted_result, unknown_tool_error,
};

/// One failed registration (dsh `register` throws).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    /// The output schema fell outside the enforced subset.
    OutputSchema(String),
    /// The model-facing parameter schema fell outside the enforced subset.
    InputSchema(String),
    /// The timeout budget failed the positive-finite check.
    TimeoutMs(String),
    /// The reserved PTC transport name.
    Reserved(String),
    /// A duplicate name in the global layer.
    Duplicate(String),
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutputSchema(text)
            | Self::InputSchema(text)
            | Self::TimeoutMs(text)
            | Self::Reserved(text)
            | Self::Duplicate(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for RegisterError {}

/// One failed restriction (dsh `restrict` throws).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestrictError(pub String);

impl std::fmt::Display for RestrictError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RestrictError {}

/// A per-scope filter over global tools (dsh `ToolRestriction`): `allow`
/// keeps only the named globals, `deny` removes the named globals, and the
/// two may be combined (a name must survive both to stay visible).
///
/// `managed` is an optional fr extension for the preset executor's
/// row-driven simulation: when set, the `allow` axis applies only to names
/// in this set; globals outside it (MCP tools, resource tools, user-inserted
/// plugin tools) pass the allow axis and stay inherited, like dsh preset
/// scopes inherit root globals. Absent = the verbatim dsh behavior.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolRestriction {
    /// Global tool names that stay visible; `None` leaves the axis open.
    pub allow: Option<Vec<String>>,
    /// Global tool names removed from visibility; `None` leaves the axis open.
    pub deny: Option<Vec<String>>,
    /// Names the `allow` axis controls; other globals pass the allow axis.
    pub managed: Option<Vec<String>>,
}

/// One restriction compiled at registration for repeated lookup (dsh
/// `CompiledToolRestriction`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct CompiledRestriction {
    allow: Option<HashSet<String>>,
    deny: Option<HashSet<String>>,
    managed: Option<HashSet<String>>,
}

impl CompiledRestriction {
    /// Whether this filter admits one inherited global name (dsh
    /// `admits`): a name survives only when every declared axis admits it.
    /// The allow axis is limited to the managed set when one is declared.
    fn admits(&self, name: &str) -> bool {
        let allow_admits = self.allow.as_ref().is_none_or(|allow| {
            allow.contains(name)
                || self
                    .managed
                    .as_ref()
                    .is_some_and(|managed| !managed.contains(name))
        });
        allow_admits && self.deny.as_ref().is_none_or(|deny| !deny.contains(name))
    }
}

/// The outcome an approval seam resolves to (dsh `ApprovalOutcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    /// The one grant value.
    AllowedOnce,
    /// The user rejected.
    Rejected,
    /// The approval channel was cancelled.
    Cancelled,
    /// No approval channel is available.
    Unavailable,
}

/// The approval seam consumed opportunistically by the ask path (dsh
/// `ctx.get('approval')`).
pub trait ApprovalSeam: Send + Sync {
    /// Resolves one approval request for a call; blocking is allowed (the
    /// pipeline runs on the call's worker thread).
    fn request(
        &self,
        exec: &ToolExecution,
        reason: Option<&str>,
        display_reason: Option<&str>,
    ) -> ApprovalOutcome;
}

/// Registry notification surface (`tools/change` and `tools/result` emits).
pub trait ToolsEmitter: Send + Sync {
    /// The available tool set changed.
    fn tools_change(&self);
    /// One final result.
    fn tools_result(&self, exec: &ToolExecution, result: &ToolExecutionResult);
}

/// One `tools/pre-execute` listener: receives the pending call and the
/// continuation returning the remaining chain's decision.
pub type PreExecuteListener = Arc<
    dyn Fn(&ToolExecution, &mut dyn FnMut() -> PreToolDecision) -> PreToolDecision + Send + Sync,
>;

/// One `tools/execute` listener (around-dispatch wrapper).
///
/// Receives the dispatch view and a continuation that takes the view onward
/// (wrappers hand the view to `next` while delegating, so the mutable signal
/// slot is never aliased); returns either the canonical result it received
/// or an authored one.
pub type ExecuteListener = Arc<
    dyn Fn(
            &mut ToolDispatchView<'_>,
            &mut dyn FnMut(&mut ToolDispatchView<'_>) -> ToolExecutionResult,
        ) -> ToolExecuteOutcome
        + Send
        + Sync,
>;

/// One `tools/post-execute` listener: may accept, replace one projection, or
/// block.
pub type PostExecuteListener = Arc<
    dyn Fn(
            &ToolExecution,
            &ToolExecutionResult,
            &mut dyn FnMut() -> PostToolDecision,
        ) -> PostToolDecision
        + Send
        + Sync,
>;

/// The three decision stages accepting listener registration (Q101′A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListenerStage {
    /// The pre-dispatch allow/deny/cancel/ask gate.
    PreExecute,
    /// The around-dispatch wrapper.
    Execute,
    /// The post-dispatch accept/replace/block gate.
    PostExecute,
}

/// The result flavor an around-dispatch listener returns.
#[derive(Debug, Clone)]
pub enum ToolExecuteOutcome {
    /// The canonical result received from the continuation, unchanged (the
    /// dsh object-identity passthrough).
    Canonical(ToolExecutionResult),
    /// An authored or modified result, normalized through the output
    /// contract (the dsh non-canonical path).
    Authored(ToolExecutionResult),
}

/// Around-dispatch view of one execution: the immutable call identity plus
/// the replaceable dispatch signal (dsh `ToolDispatchExecution`).
#[derive(Debug)]
pub struct ToolDispatchView<'a> {
    /// The allowed call about to dispatch.
    pub exec: &'a ToolExecution,
    /// The cancellation signal visible to the next wrapper or the body;
    /// wrappers restore the upstream signal before returning.
    pub signal: Arc<ToolSignal>,
}

/// The stage a preparation hands the scheduler (dsh
/// `ScheduledToolPreparation`).
#[derive(Debug)]
pub enum ScheduledPreparation {
    /// Run the around-dispatch and body stages.
    Dispatch(ToolExecution),
    /// Skip dispatch; the result still receives post-execute.
    PostResult(ToolExecution, ToolExecutionResult),
    /// Skip post-execute; the result already matches failure semantics.
    FinalResult(ToolExecution, ToolExecutionResult),
}

/// The stage a dispatch hands the finalizer (dsh `ScheduledToolDispatch`).
#[derive(Debug)]
pub enum ScheduledDispatch {
    /// The result still receives post-execute.
    PostResult(ToolExecutionResult),
    /// The result already matches failure semantics.
    FinalResult(ToolExecutionResult),
}

/// Registry-owned per-call state (the dsh `WeakMap` tables keyed by the
/// execution object; keyed here by its token).
struct CallState {
    caller_signal: Arc<ToolSignal>,
    body_invoked: bool,
    deferred: Vec<Message>,
    concluding: bool,
    finalizer: Option<Arc<dyn ToolDefinition>>,
    projector: Option<Arc<dyn ToolDefinition>>,
}

/// One globally registered tool's listing entry (the PTC bridge's
/// enumeration face).
///
/// The canonical output schema rides along for the SDK declaration
/// generation, which the model-facing `ToolSchema` projection does
/// not carry.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ListedTool {
    /// Tool name.
    pub name: String,
    /// Model-facing description.
    pub description: String,
    /// Raw JSON Schema parameters object.
    pub parameters: Value,
    /// The canonical output JSON Schema, when the definition carries one.
    pub output: Option<Value>,
}

/// The mutable registry face.
struct RegistryState {
    /// The global layer.
    tools: IndexMap<String, Arc<dyn ToolDefinition>>,
    /// Session-scoped registrations: each calling agent/session overlays
    /// its own registration-order map on the global layer (the M3 ACP
    /// MCP mounts; scoped names shadow same-named globals only for the
    /// owning session).
    scoped: HashMap<String, IndexMap<String, Arc<dyn ToolDefinition>>>,
    /// Session-scoped restrictions over the inherited (global) layer. Every
    /// restriction a session holds must admit an inherited name for it to
    /// stay visible; a session's own registrations are never filtered
    /// (dsh `view`'s own-layer exemption).
    restrictions: HashMap<String, Vec<(u64, CompiledRestriction)>>,
    /// The next restriction id (the disposer keys on it).
    next_restriction: u64,
    /// Session-scoped presentation modes, overriding the deployment default
    /// for that agent only (dsh `presentAs`).
    modes: HashMap<String, ToolPresentationMode>,
    guards: Vec<ToolGuard>,
    executions: HashMap<u64, CallState>,
    next_token: u64,
    /// The reserved PTC transport, installed by the Phase 17 runtime.
    ptc_transport: Option<Arc<dyn ToolDefinition>>,
    /// Monotonic schema-relevant mutation counter (cache invalidation key).
    revision: u64,
}

/// Tool registry and execution pipeline.
pub struct ToolRegistry {
    state: Mutex<RegistryState>,
    pre_execute: Mutex<Vec<PreExecuteListener>>,
    execute: Mutex<Vec<ExecuteListener>>,
    post_execute: Mutex<Vec<PostExecuteListener>>,
    default_mode: ToolPresentationMode,
    approval: Mutex<Option<Arc<dyn ApprovalSeam>>>,
    emitter: Arc<dyn ToolsEmitter>,
}

/// Recovers a registry lock from poisoning (closures run outside locks and
/// their panics are contained, so the guard re-adopts).
fn recover<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A registration disposer: dropping it unregisters the tool.
#[derive(Debug)]
pub struct ToolRegistration {
    registry: Arc<ToolRegistry>,
    name: String,
    /// The owning session for a scoped registration; `None` is global.
    scope: Option<String>,
}

impl Drop for ToolRegistration {
    fn drop(&mut self) {
        let changed = {
            let mut state = recover(&self.registry.state);
            if let Some(scope) = &self.scope {
                state
                    .scoped
                    .get_mut(scope)
                    .is_some_and(|layer| layer.shift_remove(&self.name).is_some())
            } else {
                state.tools.shift_remove(&self.name).is_some()
            }
        };
        if changed {
            self.registry.bump_revision();
            self.registry.emitter.tools_change();
        }
    }
}

/// A restriction disposer: dropping it lifts the restriction (dsh
/// `restrict()`'s exact disposer).
#[derive(Debug)]
pub struct RestrictionRegistration {
    registry: Arc<ToolRegistry>,
    agent: String,
    id: u64,
}

impl Drop for RestrictionRegistration {
    fn drop(&mut self) {
        let mut state = recover(&self.registry.state);
        if let Some(list) = state.restrictions.get_mut(&self.agent) {
            let before = list.len();
            list.retain(|(id, _)| *id != self.id);
            let removed = list.len() != before;
            if list.is_empty() {
                state.restrictions.remove(&self.agent);
            }
            if removed {
                state.revision = state.revision.wrapping_add(1);
            }
        }
    }
}

/// A presentation-mode disposer: dropping it restores the deployment
/// default for that agent (dsh `presentAs()`'s exact disposer).
#[derive(Debug)]
pub struct ModeRegistration {
    registry: Arc<ToolRegistry>,
    agent: String,
}

impl Drop for ModeRegistration {
    fn drop(&mut self) {
        let mut state = recover(&self.registry.state);
        if state.modes.remove(&self.agent).is_some() {
            state.revision = state.revision.wrapping_add(1);
        }
    }
}

/// The wire spelling of one presentation mode (the dsh config vocabulary).
const fn mode_name(mode: ToolPresentationMode) -> &'static str {
    match mode {
        ToolPresentationMode::Native => "native",
        ToolPresentationMode::Ptc => "ptc",
    }
}

/// A guard registration disposer.
#[derive(Debug)]
pub struct GuardRegistration {
    registry: Arc<ToolRegistry>,
    position: usize,
}

impl Drop for GuardRegistration {
    fn drop(&mut self) {
        let mut state = recover(&self.registry.state);
        if self.position < state.guards.len() {
            drop(state.guards.remove(self.position));
        }
    }
}

/// A listener registration disposer (per stage, registration order).
#[derive(Debug)]
pub struct ListenerRegistration {
    registry: Arc<ToolRegistry>,
    stage: ListenerStage,
    position: usize,
}

impl Drop for ListenerRegistration {
    fn drop(&mut self) {
        match self.stage {
            ListenerStage::PreExecute => {
                let mut list = recover(&self.registry.pre_execute);
                if self.position < list.len() {
                    list.remove(self.position);
                }
            }
            ListenerStage::Execute => {
                let mut list = recover(&self.registry.execute);
                if self.position < list.len() {
                    list.remove(self.position);
                }
            }
            ListenerStage::PostExecute => {
                let mut list = recover(&self.registry.post_execute);
                if self.position < list.len() {
                    list.remove(self.position);
                }
            }
        }
    }
}

impl std::fmt::Debug for ToolRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The listener tables hold closures; the summary carries the mode
        // and table sizes.
        let tool_count = recover(&self.state).tools.len();
        let guard_count = recover(&self.state).guards.len();
        f.debug_struct("ToolRegistry")
            .field("default_mode", &self.default_mode)
            .field("tool_count", &tool_count)
            .field("guard_count", &guard_count)
            .field("pre_execute_count", &recover(&self.pre_execute).len())
            .field("execute_count", &recover(&self.execute).len())
            .field("post_execute_count", &recover(&self.post_execute).len())
            .finish_non_exhaustive()
    }
}

impl ToolRegistry {
    /// Builds a registry with the deployment presentation mode and its
    /// notification surface.
    #[must_use]
    pub fn new(default_mode: ToolPresentationMode, emitter: Arc<dyn ToolsEmitter>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(RegistryState {
                tools: IndexMap::new(),
                scoped: HashMap::new(),
                restrictions: HashMap::new(),
                next_restriction: 0,
                modes: HashMap::new(),
                guards: Vec::new(),
                executions: HashMap::new(),
                next_token: 0,
                ptc_transport: None,
                revision: 0,
            }),
            pre_execute: Mutex::new(Vec::new()),
            execute: Mutex::new(Vec::new()),
            post_execute: Mutex::new(Vec::new()),
            default_mode,
            approval: Mutex::new(None),
            emitter,
        })
    }

    /// Installs the approval seam; an absent seam keeps the ask degrade (dsh
    /// `ctx.get('approval')` opportunism).
    pub fn set_approval(&self, approval: Option<Arc<dyn ApprovalSeam>>) {
        *recover(&self.approval) = approval;
    }

    /// Installs the reserved PTC transport (the Phase 17 runtime hook).
    pub fn set_ptc_transport(&self, transport: Option<Arc<dyn ToolDefinition>>) {
        let mut state = recover(&self.state);
        state.ptc_transport = transport;
        state.revision = state.revision.wrapping_add(1);
    }

    /// The current schema-relevant revision (wire-schema cache key).
    #[must_use]
    pub fn revision(&self) -> u64 {
        recover(&self.state).revision
    }

    fn bump_revision(&self) {
        let mut state = recover(&self.state);
        state.revision = state.revision.wrapping_add(1);
    }

    fn note_tools_change(&self) {
        self.bump_revision();
        self.emitter.tools_change();
    }

    /// Lists every globally registered tool with its canonical output
    /// schema (the `set-ptc-transport` runtime's mode-independent
    /// enumeration: the SDK declaration body and the program binding
    /// set both regenerate from the CURRENT registry, unlike the
    /// model-facing projection which a non-native mode collapses).
    #[must_use]
    pub fn listed_tools(&self) -> Vec<ListedTool> {
        self.listed_tools_for(None)
    }

    /// Whether one agent's restrictions admit an inherited global name
    /// (dsh `Layer.admits` folded across the scope's restriction list).
    fn restricts_out(state: &RegistryState, agent: &str, name: &str) -> bool {
        state
            .restrictions
            .get(agent)
            .is_some_and(|list| list.iter().any(|(_, filter)| !filter.admits(name)))
    }

    /// The tools one agent may see: its own registrations in registration
    /// order, then the inherited globals that no restriction the agent holds
    /// masks (the fr overlay order, which the existing request-header
    /// anchors depend on; a session's own registrations are outside its own
    /// capability filter — dsh `view`'s own-layer exemption).
    fn visible_definitions_for(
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

    /// The model-facing schema names allowed for one agent, BEFORE the
    /// presentation-mode collapse (the restriction-allowed tool set).
    ///
    /// The prompt's tool-guidance sections are gated on this set: a
    /// session keeps the guidance for every tool its preset allows, even
    /// when the presentation mode (`ptc`) collapses the model-facing
    /// `tools` array to the transport. This mirrors dsh, where a mounted
    /// tool plugin registers its guidance section regardless of the
    /// presentation mode (the `ptc` preset still mounts `tool-bash`, so it
    /// keeps the bash section).
    ///
    /// Only the inherited global layer counts. A session-scoped
    /// registration is a mount face, not a plugin apply: it carries no
    /// global `requiresTool` section (the dsh persistent-bash package
    /// injects none), so admitting its name here would render the plain
    /// tool's guidance for a session that never mounted that plugin. A
    /// scoped name that shadows a global hides the global too — the
    /// session's visible tool is the overlay's, and its guidance is the
    /// overlay's business. `knownNames` (the model-facing schema face)
    /// still includes the overlay.
    #[must_use]
    pub fn available_tool_names(&self, agent: Option<&str>) -> Vec<String> {
        let state = recover(&self.state);
        let shadowed: HashSet<&str> = agent
            .and_then(|agent| state.scoped.get(agent))
            .map(|layer| layer.keys().map(String::as_str).collect())
            .unwrap_or_default();
        state
            .tools
            .iter()
            .filter(|(name, _)| !shadowed.contains(name.as_str()))
            .filter(|(name, _)| {
                !agent.is_some_and(|agent| Self::restricts_out(&state, agent, name))
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Lists one calling agent's visible tools with their canonical output
    /// schemas (the session overlay included).
    #[must_use]
    pub fn listed_tools_for(&self, agent: Option<&str>) -> Vec<ListedTool> {
        let tools = {
            let state = recover(&self.state);
            Self::visible_definitions_for(&state, agent)
        };
        tools
            .into_iter()
            .map(|definition| ListedTool {
                name: definition.name().to_owned(),
                description: definition.description_for(agent).into_owned(),
                parameters: definition.parameters().clone(),
                output: Some(definition.output().schema.clone()),
            })
            .collect()
    }

    /// Appends deferred contexts and a turn conclusion to one live
    /// execution (the remote wire body's `deferContext`/`concludeTurn`
    /// stand-in: the `run_code` bridge's commit leg writes the OUTER
    /// execution from across the dynamic channel, the way the dsh
    /// bridge writes it in-process). Unknown tokens are a no-op (the
    /// execution may have settled concurrently).
    pub fn defer_contexts(
        &self,
        token: ToolExecutionToken,
        contexts: Vec<Message>,
        concludes_turn: bool,
    ) {
        if let Some(call) = recover(&self.state).executions.get_mut(&token) {
            call.deferred.extend(contexts);
            call.concluding |= concludes_turn;
        }
    }

    /// The deployment presentation mode.
    #[must_use]
    pub const fn default_mode(&self) -> ToolPresentationMode {
        self.default_mode
    }

    /// Registers a tool in the global layer.
    ///
    /// # Errors
    ///
    /// Returns the dsh registration failures: output-schema subset
    /// violations, the timeout validation, the reserved transport name, and
    /// duplicates within the layer.
    pub fn register(
        self: &Arc<Self>,
        definition: Arc<dyn ToolDefinition>,
    ) -> Result<ToolRegistration, RegisterError> {
        self.register_scope(None, definition)
    }

    /// Registers a tool in one session's overlay layer (the M3 ACP
    /// per-session MCP mounts): the name must be free within that
    /// session, and other sessions never see the registration.
    ///
    /// # Errors
    ///
    /// The same registration failure family as [`Self::register`].
    pub fn register_scoped(
        self: &Arc<Self>,
        session: &str,
        definition: Arc<dyn ToolDefinition>,
    ) -> Result<ToolRegistration, RegisterError> {
        self.register_scope(Some(session), definition)
    }

    /// The shared registration validation and insertion.
    fn register_scope(
        self: &Arc<Self>,
        scope: Option<&str>,
        definition: Arc<dyn ToolDefinition>,
    ) -> Result<ToolRegistration, RegisterError> {
        let name = definition.name().to_owned();
        let output: &ToolOutput = definition.output();
        crate::json_schema::assert_supported_json_schema(&output.schema)
            .map_err(|error| RegisterError::OutputSchema(error.to_string()))?;
        // The model-facing parameter table travels verbatim to the provider,
        // which rejects the WHOLE tools array when any one schema is
        // malformed (the 2026-11-29 cordis_inspect_query `type: json`
        // incident: one bad parameter table failed every session's first
        // turn). The check is deliberately the narrow MODEL-COMPATIBILITY
        // one (every `type` word must be a real JSON Schema type), not the
        // strict subset: MCP tools (`mcp__<server>__<raw>` and the resource
        // hub) carry external full JSON Schema (`$ref`, `anyOf`, `minimum`,
        // `format`) and author-style property maps the fr value-schema
        // subset legitimately rejects. fr-authored tables are compiled from
        // the DSL (so the build already enforces the subset); this gate only
        // has to stop the one fault class the provider punishes.
        assert_model_compatible_param_types(definition.parameters())
            .map_err(RegisterError::InputSchema)?;
        if let Some(timeout_ms) = definition.timeout_ms()
            && (!timeout_ms.is_finite() || timeout_ms <= 0.0)
        {
            return Err(RegisterError::TimeoutMs(format!(
                "tool \"{name}\" timeoutMs must be a positive finite number"
            )));
        }
        if name == RUN_CODE_NAME {
            return Err(RegisterError::Reserved(format!(
                "tool name \"{RUN_CODE_NAME}\" is reserved for the PTC mode presentation transport and cannot be registered or shadowed"
            )));
        }
        let mut state = recover(&self.state);
        let taken = scope.map_or_else(
            || state.tools.contains_key(&name),
            |session| {
                state
                    .scoped
                    .get(session)
                    .is_some_and(|layer| layer.contains_key(&name))
            },
        );
        if taken {
            return Err(RegisterError::Duplicate(if scope.is_some() {
                format!("tool \"{name}\" is already registered for this agent")
            } else {
                format!(
                    "tool \"{name}\" is already registered (for a per-agent variant, register through that agent's `agent.ctx` instead)"
                )
            }));
        }
        match scope {
            Some(session) => {
                state
                    .scoped
                    .entry(session.to_owned())
                    .or_default()
                    .insert(name.clone(), definition);
            }
            None => {
                state.tools.insert(name.clone(), definition);
            }
        }
        drop(state);
        self.note_tools_change();
        Ok(ToolRegistration {
            registry: Arc::clone(self),
            name,
            scope: scope.map(str::to_owned),
        })
    }

    /// Restricts (or, via [`ToolRestriction::deny`], hides) global tools for
    /// one calling agent scope (dsh `restrict`). Restrictions intersect: a
    /// name survives only when every restriction the agent holds admits it.
    /// A session's own registrations are never filtered — only the inherited
    /// global layer (dsh `view`'s own-layer exemption, which keeps a child's
    /// delegated machinery out of its own capability filter).
    ///
    /// # Errors
    ///
    /// The dsh refusals verbatim: a missing scope, an empty filter, the
    /// reserved PTC transport name, and unknown global tool names.
    pub fn restrict(
        self: &Arc<Self>,
        agent: &str,
        filter: ToolRestriction,
    ) -> Result<RestrictionRegistration, RestrictError> {
        if agent.is_empty() {
            return Err(RestrictError(
                "tools.restrict() requires a scoped context (agent.ctx): a context-global restriction would mask every agent — deny the tool for the intended agent instead".to_owned(),
            ));
        }
        if filter.allow.is_none() && filter.deny.is_none() {
            return Err(RestrictError(
                "tools.restrict({}) is a no-op: pass `allow` and/or `deny` (an empty filter is almost always a materialized-empty-config bug)".to_owned(),
            ));
        }
        let names: Vec<&str> = filter
            .allow
            .iter()
            .flatten()
            .chain(filter.deny.iter().flatten())
            .map(String::as_str)
            .collect();
        if names.contains(&RUN_CODE_NAME) {
            return Err(RestrictError(format!(
                "tools.restrict() cannot name reserved PTC mode presentation transport \"{RUN_CODE_NAME}\"; restrict end-capability tools instead"
            )));
        }
        let mut state = recover(&self.state);
        let unknown: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| !state.tools.contains_key(*name))
            .collect();
        if !unknown.is_empty() {
            let mut known: Vec<&str> = state.tools.keys().map(String::as_str).collect();
            known.sort_unstable();
            let listed = if known.is_empty() {
                "(none)".to_owned()
            } else {
                known.join(", ")
            };
            let quoted = unknown
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ");
            let plural = if unknown.len() > 1 { "s" } else { "" };
            return Err(RestrictError(format!(
                "tools.restrict() names unknown global tool{plural} {quoted}; known global tools: {listed}"
            )));
        }
        let compiled = CompiledRestriction {
            allow: filter
                .allow
                .map(|allow| allow.into_iter().collect::<HashSet<_>>()),
            deny: filter
                .deny
                .map(|deny| deny.into_iter().collect::<HashSet<_>>()),
            managed: filter
                .managed
                .map(|managed| managed.into_iter().collect::<HashSet<_>>()),
        };
        let id = state.next_restriction;
        state.next_restriction += 1;
        state
            .restrictions
            .entry(agent.to_owned())
            .or_default()
            .push((id, compiled));
        drop(state);
        self.note_tools_change();
        Ok(RestrictionRegistration {
            registry: Arc::clone(self),
            agent: agent.to_owned(),
            id,
        })
    }

    /// Registers a monotonic guard (no `tools/change` notification).
    #[must_use]
    pub fn guard(self: &Arc<Self>, guard: ToolGuard) -> GuardRegistration {
        let position = {
            let mut state = recover(&self.state);
            state.guards.push(guard);
            state.guards.len() - 1
        };
        GuardRegistration {
            registry: Arc::clone(self),
            position,
        }
    }

    /// Registers one `tools/pre-execute` listener.
    #[must_use]
    pub fn on_pre_execute(self: &Arc<Self>, listener: PreExecuteListener) -> ListenerRegistration {
        let position = {
            let mut list = recover(&self.pre_execute);
            list.push(listener);
            list.len() - 1
        };
        ListenerRegistration {
            registry: Arc::clone(self),
            stage: ListenerStage::PreExecute,
            position,
        }
    }

    /// Registers one `tools/execute` listener.
    #[must_use]
    pub fn on_execute(self: &Arc<Self>, listener: ExecuteListener) -> ListenerRegistration {
        let position = {
            let mut list = recover(&self.execute);
            list.push(listener);
            list.len() - 1
        };
        ListenerRegistration {
            registry: Arc::clone(self),
            stage: ListenerStage::Execute,
            position,
        }
    }

    /// Registers one `tools/post-execute` listener.
    #[must_use]
    pub fn on_post_execute(
        self: &Arc<Self>,
        listener: PostExecuteListener,
    ) -> ListenerRegistration {
        let position = {
            let mut list = recover(&self.post_execute);
            list.push(listener);
            list.len() - 1
        };
        ListenerRegistration {
            registry: Arc::clone(self),
            stage: ListenerStage::PostExecute,
            position,
        }
    }

    /// Looks up a visible global tool (the transport insertion under a
    /// non-native mode included).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Arc<dyn ToolDefinition>> {
        self.get_for(None, name)
    }

    /// Looks up a visible tool for one calling agent: the session overlay
    /// shadows the global layer, then the transport under a non-native
    /// mode (the M3 ACP scoped mounts).
    #[must_use]
    pub fn get_for(&self, agent: Option<&str>, name: &str) -> Option<Arc<dyn ToolDefinition>> {
        let state = recover(&self.state);
        // A session's own registration is never filtered by its own
        // restrictions (dsh `view`'s own-layer exemption).
        if let Some(agent) = agent
            && let Some(layer) = state.scoped.get(agent)
            && let Some(definition) = layer.get(name)
        {
            return Some(Arc::clone(definition));
        }
        if let Some(definition) = state.tools.get(name) {
            if agent.is_some_and(|agent| Self::restricts_out(&state, agent, name)) {
                return None;
            }
            return Some(Arc::clone(definition));
        }
        if Self::mode_in(&state, agent, self.default_mode) != ToolPresentationMode::Native
            && name == RUN_CODE_NAME
        {
            return state.ptc_transport.clone();
        }
        None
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
    fn mode_in(
        state: &RegistryState,
        agent: Option<&str>,
        default_mode: ToolPresentationMode,
    ) -> ToolPresentationMode {
        agent
            .and_then(|agent| state.modes.get(agent).copied())
            .unwrap_or(default_mode)
    }

    /// Whether the `ptc` mode collapse denies a model-direct call for one
    /// agent (nested sub-dispatches bypass the collapse; dsh `collapses`).
    #[must_use]
    pub fn collapses_for(&self, agent: Option<&str>, name: &str, nested: bool) -> bool {
        !nested && self.mode_for(agent) == ToolPresentationMode::Ptc && name != RUN_CODE_NAME
    }

    /// Declares one agent's presentation mode, overriding the deployment
    /// default for that agent only (dsh `presentAs`). Scoped only: a
    /// process-global override is the `mode` row config.
    ///
    /// # Errors
    ///
    /// The dsh refusals verbatim: a missing scope, and a second declaration
    /// for the same scope.
    pub fn present_as(
        self: &Arc<Self>,
        agent: &str,
        mode: ToolPresentationMode,
    ) -> Result<ModeRegistration, RestrictError> {
        if agent.is_empty() {
            return Err(RestrictError(
                "tools.presentAs() requires a scoped context (agent.ctx): a context-global presentation is the `mode` config field on the tools row".to_owned(),
            ));
        }
        let mut state = recover(&self.state);
        if let Some(existing) = state.modes.get(agent) {
            return Err(RestrictError(format!(
                "tools.presentAs(\"{}\") conflicts with \"{}\" already declared for this scope; one composition selects one presentation",
                mode_name(mode),
                mode_name(*existing)
            )));
        }
        state.modes.insert(agent.to_owned(), mode);
        drop(state);
        self.note_tools_change();
        Ok(ModeRegistration {
            registry: Arc::clone(self),
            agent: agent.to_owned(),
        })
    }

    /// Replaces one agent's presentation mode (the preset executor's
    /// re-selection face): the old disposer drops (restoring nothing —
    /// the replacement re-inserts), so the map keeps one entry per agent.
    ///
    /// # Errors
    ///
    /// The dsh scoped-context refusal verbatim.
    pub fn present_as_replace(
        self: &Arc<Self>,
        agent: &str,
        mode: ToolPresentationMode,
    ) -> Result<ModeRegistration, RestrictError> {
        if agent.is_empty() {
            return Err(RestrictError(
                "tools.presentAs() requires a scoped context (agent.ctx): a context-global presentation is the `mode` config field on the tools row".to_owned(),
            ));
        }
        let mut state = recover(&self.state);
        state.modes.insert(agent.to_owned(), mode);
        drop(state);
        self.note_tools_change();
        Ok(ModeRegistration {
            registry: Arc::clone(self),
            agent: agent.to_owned(),
        })
    }

    /// Resolves the definition that may execute for a call (dsh
    /// `resolveExecution`).
    fn resolve_execution(
        &self,
        agent: Option<&str>,
        name: &str,
        nested: bool,
    ) -> Result<Arc<dyn ToolDefinition>, ToolError> {
        if self.get_for(agent, name).is_some() && self.collapses_for(agent, name, nested) {
            return Err(unknown_tool_error(name, Some(&collapse_route(name))));
        }
        self.get_for(agent, name)
            .ok_or_else(|| unknown_tool_error(name, None))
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
        let Ok(tool) = self.resolve_execution(agent, name, nested) else {
            return ToolExecutionMode::Exclusive;
        };
        match catch_unwind(AssertUnwindSafe(|| tool.concurrency_safe(arguments))) {
            Ok(Some(true)) => ToolExecutionMode::Parallel,
            Ok(_) | Err(_) => ToolExecutionMode::Exclusive,
        }
    }

    /// The visible definitions in registration order (global only).
    #[must_use]
    pub fn visible_tools(&self) -> Vec<Arc<dyn ToolDefinition>> {
        self.visible_tools_for(None)
    }

    /// The visible definitions for one calling agent: its session overlay
    /// in registration order, then the unshadowed globals, then the
    /// transport under a non-native mode.
    #[must_use]
    pub fn visible_tools_for(&self, agent: Option<&str>) -> Vec<Arc<dyn ToolDefinition>> {
        let mut tools: Vec<Arc<dyn ToolDefinition>> = {
            let state = recover(&self.state);
            Self::visible_definitions_for(&state, agent)
        };
        if self.mode_for(agent) != ToolPresentationMode::Native
            && let Some(transport) = recover(&self.state).ptc_transport.clone()
        {
            tools.push(transport);
        }
        tools
    }

    /// Projects the global definitions onto the model-facing schema
    /// fields.
    #[must_use]
    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.schemas_for(None)
    }

    /// Projects one calling agent's visible definitions onto the
    /// model-facing schema fields.
    #[must_use]
    pub fn schemas_for(&self, agent: Option<&str>) -> Vec<ToolSchema> {
        self.visible_tools_for(agent)
            .into_iter()
            .map(|definition| ToolSchema {
                name: definition.name().to_owned(),
                description: definition.description_for(agent).into_owned(),
                parameters: definition.parameters().clone(),
                defer_loading: definition.defer_loading().then_some(true),
            })
            .collect()
    }

    /// Builds the wire schemas and known names for prompt assembly; a mode
    /// collapse keeps only the transport.
    ///
    /// # Errors
    ///
    /// Returns the dsh PTC-runtime misconfiguration error under a non-native
    /// mode without an installed transport.
    pub fn wire_schemas(&self) -> Result<(Vec<ToolSchema>, Vec<String>), String> {
        self.wire_schemas_for(None)
    }

    /// Builds the wire schemas and known names for one calling agent (the
    /// per-session MCP overlay included); a mode collapse keeps only the
    /// transport.
    ///
    /// # Errors
    ///
    /// Returns the dsh PTC-runtime misconfiguration error under a non-native
    /// mode without an installed transport.
    pub fn wire_schemas_for(
        &self,
        agent: Option<&str>,
    ) -> Result<(Vec<ToolSchema>, Vec<String>), String> {
        // The effective mode for this agent (its declaration, else the
        // deployment default): a session pinned to `ptc` collapses even
        // when the process default is native (the preset executor's
        // presentAs over the wire).
        if Self::mode_in(&recover(&self.state), agent, self.default_mode)
            == ToolPresentationMode::Native
        {
            let schemas = self.schemas_for(agent);
            let known_names = self
                .visible_tools_for(agent)
                .iter()
                .map(|definition| definition.name().to_owned())
                .collect();
            return Ok((schemas, known_names));
        }
        let transport = recover(&self.state).ptc_transport.clone();
        let Some(transport) = transport else {
            return Err(
                "dsh-tools: mode \"ptc\" requires a PTC runtime — load a ctx.ptcRuntime implementation (e.g. @deepseek-ai/dsh-ptc-runtime-node) or set tools mode to \"native\""
                    .to_owned(),
            );
        };
        let schema = ToolSchema {
            name: transport.name().to_owned(),
            description: transport.description().to_owned(),
            parameters: transport.parameters().clone(),
            defer_loading: transport.defer_loading().then_some(true),
        };
        Ok((vec![schema], vec![RUN_CODE_NAME.to_owned()]))
    }

    /// First monotonic denial from the registered guards, in registration
    /// order (a panicking guard reads as no denial from this slot; the dsh
    /// contract has no such case because JS guards do not throw without
    /// failing the call).
    fn guard_reason(&self, exec: &ToolExecution) -> Option<String> {
        let guards: Vec<ToolGuard> = recover(&self.state).guards.clone();
        for guard in &guards {
            if let Ok(Some(reason)) = catch_unwind(AssertUnwindSafe(|| guard(exec))) {
                return Some(reason);
            }
        }
        None
    }

    /// Executes a call through the complete pipeline (the dsh `execute`
    /// composite; every stage runs on the calling thread).
    pub fn execute(&self, input: &ToolExecutionInput) -> ToolExecutionResult {
        match self.prepare_scheduled(input) {
            ScheduledPreparation::Dispatch(exec) => match self.dispatch_scheduled(&exec) {
                Ok(ScheduledDispatch::PostResult(result)) => self.finalize_scheduled(&exec, result),
                Ok(ScheduledDispatch::FinalResult(result)) => self.finish(&exec, result),
                Err(result) => self.finish(&exec, *result),
            },
            ScheduledPreparation::PostResult(exec, result) => {
                self.finalize_scheduled(&exec, result)
            }
            ScheduledPreparation::FinalResult(exec, result) => self.finish(&exec, result),
        }
    }

    /// Aborts the caller-owned signal of one in-flight call (the
    /// service-face cancel path); returns whether the token was live.
    pub fn abort_caller(&self, token: ToolExecutionToken) -> bool {
        let signal = recover(&self.state)
            .executions
            .get(&token)
            .map(|call| Arc::clone(&call.caller_signal));
        signal.is_some_and(|signal| {
            signal.abort_caller();
            true
        })
    }

    /// Reads one in-flight call's cancellation state (the read-only probe a
    /// wire-body tool polls; dsh inspects the in-process `exec.signal`).
    ///
    /// An unknown or settled token answers `(false, None)` — the no-op arm
    /// of [`Self::abort_caller`].
    #[must_use]
    pub fn abort_state(&self, token: ToolExecutionToken) -> (bool, Option<String>) {
        let signal = recover(&self.state)
            .executions
            .get(&token)
            .map(|call| Arc::clone(&call.caller_signal));
        let Some(kind) = signal.and_then(|signal| signal.abort_kind()) else {
            return (false, None);
        };
        match kind {
            fr_timeout::AbortKind::Timeout(reason) => (true, Some(reason.code.to_owned())),
            fr_timeout::AbortKind::Upstream => (true, None),
        }
    }

    /// Stage 1: materialize the execution and run the ordered pre-execute
    /// and guard gate (dsh `prepareScheduledExecution`).
    pub fn prepare_scheduled(&self, input: &ToolExecutionInput) -> ScheduledPreparation {
        let (exec, collapsed_final) = self.create_execution(input);
        if let Some(result) = collapsed_final {
            return ScheduledPreparation::FinalResult(exec, result);
        }
        if self.caller_aborted(&exec) {
            return ScheduledPreparation::FinalResult(
                exec,
                tool_aborted_before_dispatch_result(None),
            );
        }
        let gate = self.waterfall_pre_execute(&exec);
        let (decision, approval_cancelled) = match gate {
            PreToolDecision::Ask {
                reason,
                display_reason,
            } => self.service_ask(&exec, reason.as_deref(), display_reason.as_deref()),
            other => (other, false),
        };
        if self.caller_aborted(&exec) && approval_cancelled {
            return ScheduledPreparation::PostResult(
                exec,
                tool_aborted_before_dispatch_result(None),
            );
        }
        if matches!(decision, PreToolDecision::Cancel) {
            return ScheduledPreparation::PostResult(
                exec,
                tool_aborted_before_dispatch_result(None),
            );
        }
        let (denial_reason, denial_info) = match &decision {
            PreToolDecision::Allow => (self.guard_reason(&exec), None),
            PreToolDecision::Deny { reason, info } => (Some(reason.clone()), info.clone()),
            PreToolDecision::Cancel | PreToolDecision::Ask { .. } => (None, None),
        };
        if let Some(reason) = denial_reason {
            let failure = ToolFailure {
                info: denial_info,
                message: reason,
            };
            let message = failure.message.clone();
            return ScheduledPreparation::PostResult(
                exec,
                ToolExecutionResult::Failure(ToolExecutionFailure {
                    content: text_content(&format!("Error: {message}")),
                    error: failure,
                    meta: None,
                    additional_contexts: Vec::new(),
                }),
            );
        }
        if self.caller_aborted(&exec) {
            return ScheduledPreparation::PostResult(
                exec,
                tool_aborted_before_dispatch_result(None),
            );
        }
        ScheduledPreparation::Dispatch(exec)
    }

    /// Stage 2: run the around-dispatch waterfall and the tool body (dsh
    /// `dispatchScheduledExecution`); pipeline errors become final results.
    ///
    /// # Errors
    ///
    /// Returns the materialized failure when a pipeline stage raises (the
    /// dsh outer catch); the caller routes it to the finish stage.
    pub fn dispatch_scheduled(
        &self,
        exec: &ToolExecution,
    ) -> Result<ScheduledDispatch, Box<ToolExecutionResult>> {
        let listeners = recover(&self.execute).clone();
        let mut view = ToolDispatchView {
            exec,
            signal: Arc::clone(&exec.signal),
        };
        let outcome = self.run_execute_chain(&listeners, &mut view);
        let result = match outcome {
            ToolExecuteOutcome::Canonical(result) => result,
            ToolExecuteOutcome::Authored(result) => self.normalize_dispatch_result(exec, result)?,
        };
        let deferred = self.take_deferred(exec);
        let result = merge_deferred_contexts(result, deferred);
        if self.caller_aborted(exec) && !result.is_error() {
            return Ok(ScheduledDispatch::PostResult(
                self.cancellation_result(exec, Some(&result)),
            ));
        }
        Ok(ScheduledDispatch::PostResult(result))
    }

    /// Runs the execute chain over the remaining listeners; the tail
    /// dispatches the fused body.
    fn run_execute_chain(
        &self,
        listeners: &[ExecuteListener],
        view: &mut ToolDispatchView<'_>,
    ) -> ToolExecuteOutcome {
        match listeners.split_first() {
            None => ToolExecuteOutcome::Canonical(self.dispatch_tool_body(view)),
            Some((listener, rest)) => {
                // A nested authored outcome surfaces to its wrapper as an
                // ordinary result value; only the OUTERMOST outcome is
                // normalized (dsh normalizes once, at the registry
                // boundary), so both arms hand the value through.
                listener(view, &mut |view| {
                    let outcome = self.run_execute_chain(rest, view);
                    match outcome {
                        ToolExecuteOutcome::Canonical(result)
                        | ToolExecuteOutcome::Authored(result) => result,
                    }
                })
            }
        }
    }

    /// Stage 3: run post-execute, then finalization (dsh
    /// `finalizeScheduledExecution`); errors become finished error results.
    pub fn finalize_scheduled(
        &self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> ToolExecutionResult {
        let projected = self.project_content(exec, result);
        let post_result = match self.post_execute(exec, projected) {
            Ok(result) => result,
            Err(error_result) => return self.finish(exec, *error_result),
        };
        let final_result = if self.caller_aborted(exec) && !post_result.is_error() {
            self.cancellation_result(exec, Some(&post_result))
        } else {
            post_result
        };
        self.finish(exec, final_result)
    }

    /// Stage 4: apply definition-owned finalization and notify (dsh
    /// `finishScheduledExecution`); the materialization `TypeError` paths
    /// are structurally absent for owned values.
    pub fn finish(&self, exec: &ToolExecution, result: ToolExecutionResult) -> ToolExecutionResult {
        let finalizer = recover(&self.state)
            .executions
            .remove(&exec.token)
            .and_then(|call| call.finalizer);
        let final_result = match finalizer {
            Some(definition) => {
                match catch_unwind(AssertUnwindSafe(|| {
                    definition.finalize_content(exec, &result)
                })) {
                    Ok(Some(content)) => replace_content(result, content),
                    Ok(None) | Err(_) => result,
                }
            }
            None => result,
        };
        self.emitter.tools_result(exec, &final_result);
        final_result
    }

    /// Creates one registry-minted execution (dsh `createExecution`); the
    /// arguments snapshot `TypeError` is structurally absent (owned values
    /// are lossless JSON by construction).
    fn create_execution(
        &self,
        input: &ToolExecutionInput,
    ) -> (ToolExecution, Option<ToolExecutionResult>) {
        let visible = self.get_for(input.agent.as_deref(), &input.name);
        let collapsed = visible.is_some()
            && self.collapses_for(input.agent.as_deref(), &input.name, input.parent.is_some());
        let mut state = recover(&self.state);
        state.next_token += 1;
        let token = state.next_token;
        let finalizer_for = if collapsed && !input.signal.is_aborted() {
            None
        } else {
            visible.clone()
        };
        let projector = if collapsed { None } else { visible.clone() };
        state.executions.insert(
            token,
            CallState {
                caller_signal: Arc::clone(&input.signal),
                body_invoked: false,
                deferred: Vec::new(),
                concluding: false,
                finalizer: finalizer_for,
                projector,
            },
        );
        drop(state);
        let exec = ToolExecution {
            token,
            root_call_id: input
                .root_call_id
                .clone()
                .unwrap_or_else(|| input.call_id.clone()),
            call_id: input.call_id.clone(),
            name: input.name.clone(),
            schema: input.schema.clone(),
            arguments: input.arguments.clone(),
            agent: input.agent.clone(),
            route: input.route.clone(),
            parent: input.parent,
            signal: Arc::clone(&input.signal),
        };
        if collapsed {
            if input.signal.is_aborted() {
                return (exec, Some(tool_aborted_before_dispatch_result(None)));
            }
            return (
                exec,
                Some(tool_error_result(&unknown_tool_error(
                    &input.name,
                    Some(&collapse_route(&input.name)),
                ))),
            );
        }
        (exec, None)
    }

    /// Whether the original caller signal is currently aborted.
    fn caller_aborted(&self, exec: &ToolExecution) -> bool {
        recover(&self.state)
            .executions
            .get(&exec.token)
            .is_some_and(|call| call.caller_signal.is_aborted())
    }

    /// The canonical cancellation outcome selected by whether the body
    /// started.
    fn cancellation_result(
        &self,
        exec: &ToolExecution,
        prior: Option<&ToolExecutionResult>,
    ) -> ToolExecutionResult {
        let body_invoked = recover(&self.state)
            .executions
            .get(&exec.token)
            .is_some_and(|call| call.body_invoked);
        if body_invoked {
            tool_aborted_result(prior)
        } else {
            tool_aborted_before_dispatch_result(prior)
        }
    }

    /// Takes the contexts deferred by the body.
    fn take_deferred(&self, exec: &ToolExecution) -> Vec<Message> {
        recover(&self.state)
            .executions
            .get_mut(&exec.token)
            .map_or_else(Vec::new, |call| std::mem::take(&mut call.deferred))
    }

    /// Runs the `tools/pre-execute` waterfall (default allow).
    fn waterfall_pre_execute(&self, exec: &ToolExecution) -> PreToolDecision {
        let listeners = recover(&self.pre_execute).clone();
        run_pre_execute_chain(&listeners, exec)
    }

    /// Resolves an `ask` decision through the approval seam (dsh
    /// `serviceAsk`).
    fn service_ask(
        &self,
        exec: &ToolExecution,
        reason: Option<&str>,
        display_reason: Option<&str>,
    ) -> (PreToolDecision, bool) {
        let approval = recover(&self.approval).clone();
        let Some(approval) = approval else {
            return (
                PreToolDecision::Deny {
                    reason: reason.map_or_else(
                        || {
                            format!(
                                "tool \"{}\" requires approval (not yet supported)",
                                exec.name
                            )
                        },
                        str::to_owned,
                    ),
                    info: None,
                },
                false,
            );
        };
        if exec.agent.is_none() {
            return (
                PreToolDecision::Deny {
                    reason: format!(
                        "tool \"{}\" requires approval, but the call has no agent to route it through",
                        exec.name
                    ),
                    info: None,
                },
                false,
            );
        }
        match approval.request(exec, reason, display_reason) {
            ApprovalOutcome::AllowedOnce => (PreToolDecision::Allow, false),
            ApprovalOutcome::Rejected => (
                PreToolDecision::Deny {
                    reason: format!("the user rejected tool \"{}\"", exec.name),
                    info: None,
                },
                false,
            ),
            ApprovalOutcome::Cancelled => (
                PreToolDecision::Deny {
                    reason: format!("approval for tool \"{}\" was cancelled", exec.name),
                    info: None,
                },
                true,
            ),
            ApprovalOutcome::Unavailable => (
                PreToolDecision::Deny {
                    reason: format!(
                        "tool \"{}\" requires approval, but no approval channel is available",
                        exec.name
                    ),
                    info: None,
                },
                false,
            ),
        }
    }

    /// Dispatches the registered body with the caller signal fused into any
    /// around-wrapper replacement (dsh `dispatchToolBody`); the wrapper
    /// signal is restored before returning.
    fn dispatch_tool_body(&self, view: &mut ToolDispatchView<'_>) -> ToolExecutionResult {
        let caller = recover(&self.state)
            .executions
            .get(&view.exec.token)
            .map(|call| Arc::clone(&call.caller_signal));
        let Some(caller) = caller else {
            return tool_error_result(&ToolError::plain(
                "tool registry scheduler invariant violated: missing cancellation state",
            ));
        };
        let wrapper_signal = Arc::clone(&view.signal);
        let fused = ToolSignal::fuse(caller, Arc::clone(&view.signal));
        if fused.is_aborted() {
            view.signal = wrapper_signal;
            return tool_aborted_before_dispatch_result(None);
        }
        let tool = match self.resolve_execution(
            view.exec.agent.as_deref(),
            &view.exec.name,
            view.exec.nested(),
        ) {
            Ok(tool) => tool,
            Err(error) => {
                view.signal = wrapper_signal;
                return tool_error_result(&error);
            }
        };
        if let Some(call) = recover(&self.state).executions.get_mut(&view.exec.token) {
            call.body_invoked = true;
        }
        let mut run = ToolRunContext::new(view.exec, Arc::clone(&fused));
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            tool.execute(
                &view.exec.arguments,
                view.exec,
                Arc::clone(&fused),
                &mut run,
            )
        }));
        let (deferred, concluded) = (run.take_deferred_contexts(), run.concluded_turn());
        self.record_body_outcome(view.exec, deferred, concluded);
        // The replacement scope mirrors the dsh `dispatchToolBody` shape:
        // the aborted-signal pass reads ONLY the success arm — a thrown
        // body error (or an output-contract violation) surfaces as
        // itself even when the signal aborted mid-run, because the dsh
        // `catch` materializes thrown errors ahead of the abort pass.
        let result = match outcome {
            Ok(Ok(value)) => match self.create_success_result(view.exec, &tool, value) {
                Ok(mut success) => {
                    success.concludes_turn |= concluded;
                    let result = ToolExecutionResult::Success(success);
                    if fused.is_aborted() {
                        tool_aborted_result(Some(&result))
                    } else {
                        result
                    }
                }
                Err(error) => tool_error_result(&error),
            },
            Ok(Err(error)) => tool_error_result(&error),
            Err(panic) => tool_error_result(&ToolError::plain(&panic_message(&panic))),
        };
        view.signal = wrapper_signal;
        result
    }

    /// Stores the body's deferred contexts and turn conclusion.
    fn record_body_outcome(&self, exec: &ToolExecution, deferred: Vec<Message>, concluded: bool) {
        if let Some(call) = recover(&self.state).executions.get_mut(&exec.token) {
            call.deferred = deferred;
            call.concluding |= concluded;
        }
    }

    /// Validates, renders, and projects one successful body value (dsh
    /// `createSuccessResult`); projector panics surface through the
    /// invalid-output violation family.
    fn create_success_result(
        &self,
        exec: &ToolExecution,
        tool: &Arc<dyn ToolDefinition>,
        value: Value,
    ) -> Result<ToolExecutionSuccess, ToolError> {
        let output = tool.output();
        let violations = validate_json_schema_value(&output.schema, &value, "value");
        if !violations.is_empty() {
            return Err(invalid_output_error(tool.name(), &violations));
        }
        let content = match catch_unwind(AssertUnwindSafe(|| {
            (output.render)(exec.agent.as_deref(), &exec.arguments, &value)
        })) {
            Ok(content) => content,
            Err(panic) => {
                return Err(invalid_output_error(
                    tool.name(),
                    &[format!("output.render failed: {}", panic_message(&panic))],
                ));
            }
        };
        let meta = match &output.presentation_meta {
            None => None,
            Some(projector) => {
                match catch_unwind(AssertUnwindSafe(|| {
                    projector(exec.agent.as_deref(), &exec.arguments, &value)
                })) {
                    Ok(meta) => Some(meta),
                    Err(panic) => {
                        return Err(invalid_output_error(
                            tool.name(),
                            &[format!(
                                "output.presentationMeta failed: {}",
                                panic_message(&panic)
                            )],
                        ));
                    }
                }
            }
        };
        let concludes_turn = recover(&self.state)
            .executions
            .get(&exec.token)
            .is_some_and(|call| call.concluding);
        Ok(ToolExecutionSuccess {
            value,
            content,
            meta,
            additional_contexts: Vec::new(),
            concludes_turn,
        })
    }

    /// Normalizes an authored around-dispatch result through the owning
    /// output contract (dsh `normalizeDispatchResult`).
    fn normalize_dispatch_result(
        &self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, Box<ToolExecutionResult>> {
        match result {
            failure @ ToolExecutionResult::Failure(_) => Ok(failure),
            ToolExecutionResult::Success(success) => {
                let tool = self
                    .resolve_execution(exec.agent.as_deref(), &exec.name, exec.nested())
                    .map_err(|error| Box::new(tool_error_result(&error)))?;
                let mut normalized = self
                    .create_success_result(exec, &tool, success.value)
                    .map_err(|error| Box::new(tool_error_result(&error)))?;
                normalized.additional_contexts = success.additional_contexts;
                Ok(ToolExecutionResult::Success(normalized))
            }
        }
    }

    /// Applies the definition-owned content projection before post-execute
    /// (dsh `finalizeScheduledExecution` head); a panicking projector keeps
    /// the unprojected result.
    fn project_content(
        &self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> ToolExecutionResult {
        let projector = recover(&self.state)
            .executions
            .get_mut(&exec.token)
            .and_then(|call| call.projector.take());
        let Some(definition) = projector else {
            return result;
        };
        match catch_unwind(AssertUnwindSafe(|| {
            definition.project_content(exec, &result)
        })) {
            Ok(Some(content)) => replace_content(result, content),
            Ok(None) | Err(_) => result,
        }
    }

    /// Runs the `tools/post-execute` waterfall and applies its decision (dsh
    /// `postExecute`).
    fn post_execute(
        &self,
        exec: &ToolExecution,
        result: ToolExecutionResult,
    ) -> Result<ToolExecutionResult, Box<ToolExecutionResult>> {
        let listeners = recover(&self.post_execute).clone();
        let decision = run_post_execute_chain(&listeners, exec, &result);
        match decision {
            PostToolDecision::Block {
                feedback,
                additional_contexts,
            } => {
                let message = failure_message_from_content(&feedback);
                Ok(ToolExecutionResult::Failure(ToolExecutionFailure {
                    content: feedback,
                    error: ToolFailure {
                        message,
                        info: None,
                    },
                    meta: None,
                    additional_contexts,
                }))
            }
            PostToolDecision::Accept {
                content,
                value,
                additional_contexts,
            } => {
                if content.is_some() && value.is_some() {
                    return Err(Box::new(tool_error_result(&type_error(
                        "tools/post-execute accept decision cannot replace both value and content",
                    ))));
                }
                let mut merged = result.additional_contexts_to_owned();
                merged.extend(additional_contexts);
                if let Some(value) = value {
                    if result.is_error() {
                        return Err(Box::new(tool_error_result(&type_error(
                            "tools/post-execute cannot replace the value of a failed result",
                        ))));
                    }
                    let tool = self
                        .resolve_execution(exec.agent.as_deref(), &exec.name, exec.nested())
                        .map_err(|error| Box::new(tool_error_result(&error)))?;
                    let mut replaced = self
                        .create_success_result(exec, &tool, value)
                        .map_err(|error| Box::new(tool_error_result(&error)))?;
                    replaced.additional_contexts = merged;
                    return Ok(ToolExecutionResult::Success(replaced));
                }
                Ok(match content {
                    Some(content) => replace_content(result, content),
                    None => result,
                }
                .with_additional_contexts(merged))
            }
        }
    }
}

/// The collapse-route suffix of a mode-collapsed denial (dsh
/// `ToolNotFoundError` reachableFrom).
fn collapse_route(name: &str) -> String {
    format!(
        "only `{RUN_CODE_NAME}` is callable directly — call `{name}` from inside a `{RUN_CODE_NAME}` program instead"
    )
}

/// A `TypeError`-classed pipeline error.
fn type_error(message: &str) -> ToolError {
    ToolError::new("TYPE_ERROR", "TypeError", message)
}

/// The model-compatibility gate for an EXTERNAL (MCP) tool's parameter
/// schema: the root must be a JSON Schema object with `type: "object"`,
/// and every `type` keyword must be a real JSON Schema type.
///
/// MCP servers ship full JSON Schema (`$ref`, `anyOf`, `minimum`, `format`,
/// …) that the fr value-schema compiler legitimately rejects, so those tools
/// cannot take the narrower `assert_supported_json_schema` gate. They still
/// must not ship an invalid parameter table — the schema faults a model
/// provider turns into a whole-array rejection: a bogus `type` word (the
/// 2026-11-29 `cordis_inspect_query` `type: json` incident) and a root that
/// is not an object JSON Schema (the 2026-12-18 ctyun `tools.13` incident,
/// where author-side property maps skipped the `defineTool` compiler). This
/// walks the tree and refuses any `type` that is not a JSON Schema type.
///
/// # Errors
///
/// Returns the first offending path.
fn assert_model_compatible_param_types(schema: &Value) -> Result<(), String> {
    const TYPES: [&str; 7] = [
        "object", "array", "string", "number", "integer", "boolean", "null",
    ];
    let Some(root) = schema.as_object() else {
        return Err("$ must be a JSON Schema object".to_owned());
    };
    match root.get("type") {
        Some(Value::String(word)) if word == "object" => {}
        Some(Value::String(word)) => {
            return Err(format!("$.type must be \"object\", got \"{word}\""));
        }
        Some(other) => {
            return Err(format!("$.type must be \"object\", got {other}"));
        }
        None => return Err("$.type must be \"object\"".to_owned()),
    }
    let mut stack = vec![(schema, "$".to_owned())];
    while let Some((node, path)) = stack.pop() {
        match node {
            Value::Object(map) => {
                if let Some(Value::String(word)) = map.get("type")
                    && !TYPES.contains(&word.as_str())
                {
                    return Err(format!(
                        "{path}.type must be one of object/array/string/number/integer/boolean/null, got \"{word}\""
                    ));
                }
                for (key, child) in map {
                    stack.push((child, format!("{path}.{key}")));
                }
            }
            Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    stack.push((child, format!("{path}[{index}]")));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Runs the pre-execute chain (default allow).
fn run_pre_execute_chain(
    listeners: &[PreExecuteListener],
    exec: &ToolExecution,
) -> PreToolDecision {
    match listeners.split_first() {
        None => PreToolDecision::Allow,
        Some((listener, rest)) => listener(exec, &mut || run_pre_execute_chain(rest, exec)),
    }
}

/// Runs the post-execute chain (default accept).
fn run_post_execute_chain(
    listeners: &[PostExecuteListener],
    exec: &ToolExecution,
    result: &ToolExecutionResult,
) -> PostToolDecision {
    match listeners.split_first() {
        None => PostToolDecision::Accept {
            content: None,
            value: None,
            additional_contexts: Vec::new(),
        },
        Some((listener, rest)) => listener(exec, result, &mut || {
            run_post_execute_chain(rest, exec, result)
        }),
    }
}

/// The canonical failure result of one raised error (dsh `toolErrorResult`).
fn tool_error_result(error: &ToolError) -> ToolExecutionResult {
    ToolExecutionResult::Failure(ToolExecutionFailure {
        content: text_content(&format!("Error: {}", error.failure.message)),
        error: error.failure.clone(),
        meta: None,
        additional_contexts: Vec::new(),
    })
}

/// Derives one failure message from policy feedback (dsh
/// `failureMessageFromContent`).
fn failure_message_from_content(content: &[ContentBlock]) -> String {
    let text = content
        .iter()
        .map(|block| match block {
            ContentBlock::Known(fr_wire::KnownContentBlock::Text { text }) => text.clone(),
            other => format!("[{} content]", block_type_of(other)),
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        "tool result blocked by post-execute policy".to_owned()
    } else {
        text
    }
}

/// The wire `type` tag of one content block (for the `[type content]`
/// fallback rendering).
fn block_type_of(block: &ContentBlock) -> String {
    serde_json::to_value(block)
        .ok()
        .and_then(|value| {
            value
                .as_object()
                .and_then(|object| object.get("type"))
                .cloned()
        })
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Replaces the content of either outcome, preserving every other field.
fn replace_content(result: ToolExecutionResult, content: Vec<ContentBlock>) -> ToolExecutionResult {
    match result {
        ToolExecutionResult::Success(mut success) => {
            success.content = content;
            ToolExecutionResult::Success(success)
        }
        ToolExecutionResult::Failure(mut failure) => {
            failure.content = content;
            ToolExecutionResult::Failure(failure)
        }
    }
}

/// Prepends deferred contexts to a result's contexts (dsh dispatch merge).
fn merge_deferred_contexts(
    result: ToolExecutionResult,
    deferred: Vec<Message>,
) -> ToolExecutionResult {
    if deferred.is_empty() {
        return result;
    }
    let mut contexts = deferred;
    contexts.extend(result.additional_contexts_to_owned());
    result.with_additional_contexts(contexts)
}

/// Extracts a printable message from a panic payload.
fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panicked".to_owned())
}

impl ToolExecutionResult {
    /// Returns the result with replaced appended contexts.
    #[must_use]
    pub fn with_additional_contexts(self, contexts: Vec<Message>) -> Self {
        match self {
            Self::Success(mut success) => {
                success.additional_contexts = contexts;
                Self::Success(success)
            }
            Self::Failure(mut failure) => {
                failure.additional_contexts = contexts;
                Self::Failure(failure)
            }
        }
    }
}
