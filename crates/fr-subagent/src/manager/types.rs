use crate::domain::SubagentError;
use serde_json::Value;
use std::sync::Arc;
use std::sync::Mutex;

/// One cold observation of a persisted or live session (the dsh
/// `SessionObservation` cut fr-subagent reads).
#[derive(Debug, Clone)]
pub struct Observation {
    /// Whether the cut came from the live store or a stored log.
    pub source: String,
    /// The immutable session header.
    pub header: Value,
    /// The fork-inherited event count paired with the header.
    pub inherited_event_count: u64,
    /// The full event count of the observed log.
    pub total: u64,
    /// The stored artifact revision when the observation came from a
    /// paged cold read; live reads carry `None`.
    pub revision: Option<String>,
    /// The contiguous events at the cut (from the requested start index
    /// through `total`). A filtered observation carries the `-filtered`
    /// source suffix and only the requested event types; `total` remains
    /// the full raw log length.
    pub events: Vec<Value>,
}

/// The child-creation request over the agent seam (the dsh
/// `agents.create` options this manager fills).
#[derive(Debug, Clone)]
pub struct ChildCreate {
    /// The reserved durable child session id.
    pub session_id: String,
    /// The absolute initial directory.
    pub cwd: String,
    /// The optional completed-turn prefix a fork seeds.
    pub seed: Option<Vec<Value>>,
    /// The fork-inherited prefix length (zero for a fresh child).
    pub inherited_event_count: u64,
    /// The durable creation metadata.
    pub meta: Value,
    /// The resolved route fields.
    pub route: ChildRoute,
}

/// The four route fields the child inherits or overrides (dsh
/// `AgentOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildRoute {
    /// The provider id.
    pub provider: Option<String>,
    /// The model id.
    pub model: Option<String>,
    /// The reasoning effort.
    pub reasoning_effort: Option<Value>,
    /// The output-token ceiling.
    pub max_tokens: Option<u64>,
}

/// The cross-plugin dependency surface of the continuation manager.
///
/// Every method's error carrier is the wire detail text the refusing
/// service surfaced; the manager wraps it in the coded refusal.
pub trait Seams: Send + Sync {
    /// The live-session read over the persistence face (the dsh
    /// `agent.session` snapshot read).
    ///
    /// # Errors
    ///
    /// The persistence read refusal.
    fn session_read(&self, id: &str) -> Result<Observation, String>;

    /// The header's latest request-header snapshot (dsh
    /// `session.requestHeader()`), or null when none was logged.
    ///
    /// # Errors
    ///
    /// The persistence read refusal.
    fn request_header(&self, id: &str) -> Result<Option<Value>, String>;

    /// The parent's current model selection (dsh `parent.model.current()`:
    /// the pending pick else the last logged route), or null when none.
    ///
    /// # Errors
    ///
    /// The projection read refusal.
    fn model_selection(&self, _id: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }

    /// The parent's configured output-token limit (dsh
    /// `parent.options.maxTokens`).
    ///
    /// # Errors
    ///
    /// The agent-service status refusal.
    fn agent_max_tokens(&self, _id: &str) -> Result<Option<u64>, String> {
        Ok(None)
    }

    /// One event appended to a live session's log (dsh
    /// `session.append`).
    ///
    /// # Errors
    ///
    /// The persistence append refusal.
    fn session_append(&self, id: &str, event_type: &str, data: &Value) -> Result<(), String>;

    /// The liveness probe (dsh `agents.get(id)` returning undefined).
    ///
    /// # Errors
    ///
    /// The agent service's probe refusal.
    fn agent_live(&self, id: &str) -> Result<bool, String>;

    /// The loop status snapshot (dsh `agent.status`).
    ///
    /// # Errors
    ///
    /// The agent service's status refusal.
    fn agent_status(&self, id: &str) -> Result<&'static str, String>;

    /// Creates the child session and attaches its driver (dsh
    /// `agents.create`).
    ///
    /// # Errors
    ///
    /// The agent service's create refusal.
    fn agent_create(&self, create: &ChildCreate) -> Result<(), String>;

    /// Adopts one persisted session and attaches its driver (dsh
    /// `agents.resume`).
    ///
    /// # Errors
    ///
    /// The agent service's resume refusal.
    fn agent_resume(
        &self,
        session_id: &str,
        route: &ChildRoute,
        meta_patch: Option<Value>,
    ) -> Result<(), String>;

    /// Queues one message as the child's next turn (dsh
    /// `agent.followup`).
    ///
    /// # Errors
    ///
    /// The agent service's delivery refusal.
    fn agent_followup(&self, id: &str, message: &Value) -> Result<(), String>;

    /// Admits one message at the nearest step (dsh `agent.steer`).
    ///
    /// # Errors
    ///
    /// The agent service's delivery refusal.
    fn agent_steer(&self, id: &str, message: &Value) -> Result<(), String>;

    /// Injects without waking (dsh `agent.inject`).
    ///
    /// # Errors
    ///
    /// The agent service's injection refusal.
    fn agent_inject(&self, id: &str, message: &Value) -> Result<(), String>;

    /// Cancels the target's current work (dsh `agent.cancel`).
    ///
    /// # Errors
    ///
    /// The agent service's cancel refusal.
    fn agent_cancel(&self, id: &str, cause: &Value, keep_inbox: bool) -> Result<(), String>;

    /// Clears every pending inbox occurrence (dsh `agent.inbox.clear()`,
    /// the fork step's inherited-input clear).
    ///
    /// # Errors
    ///
    /// The agent service's inbox refusal.
    fn agent_clear_inbox(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    /// Applies one model selection to a live agent (dsh `agent.model.select`
    /// / `setOptions`; the durable `model/selection` append is a separate
    /// step).
    ///
    /// # Errors
    ///
    /// The agent service's options refusal.
    fn agent_set_options(&self, _id: &str, _selection: &Value) -> Result<(), String> {
        Ok(())
    }

    /// Validates one LLM call config through the live runtime (dsh
    /// `llm.resolveCallConfig`; the `llm#prepare-call` face).
    ///
    /// # Errors
    ///
    /// The LLM runtime's route or effort refusal.
    fn llm_prepare_call(&self, _config: &Value) -> Result<Value, String> {
        Ok(Value::Null)
    }

    /// Lists one provider's advertised models (dsh `llm.listModels`).
    ///
    /// # Errors
    ///
    /// The LLM runtime's listing refusal.
    fn llm_list_models(&self, _provider: &str) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }

    /// Disposes one child session scope (the agent service `dispose`
    /// face; the M3 ACP close drain).
    ///
    /// # Errors
    ///
    /// The agent service's dispose refusal.
    fn agent_dispose(&self, id: &str) -> Result<(), String>;

    /// Flushes the session's persistence tail (dsh `sessions.flush`).
    ///
    /// # Errors
    ///
    /// The persistence flush refusal.
    fn session_flush(&self, id: &str) -> Result<(), String>;

    /// Whether a stored log exists for the id (dsh `persistence.stat`).
    ///
    /// # Errors
    ///
    /// The persistence stat refusal.
    fn persisted_exists(&self, id: &str) -> Result<bool, String>;

    /// Observes one live or stored session (dsh `observeSession`).
    ///
    /// # Errors
    ///
    /// The observation refusal.
    fn observe(&self, id: &str) -> Result<Observation, String>;

    /// Reads only one session's immutable header (the depth and delegation
    /// context providers' read). Production overrides this with a
    /// header-only persistence probe so prompt assembly never serializes a
    /// child's whole transcript; the default keeps test seams on `observe`.
    ///
    /// # Errors
    ///
    /// The observation refusal.
    fn session_header(&self, id: &str) -> Result<Value, String> {
        Ok(self.observe(id)?.header)
    }

    /// Observes one live or stored session starting at event index
    /// `start`: the returned `events` cover exactly `start..total` and
    /// `total` is the full log length (the tail-read face the catalog
    /// cache advances through).
    ///
    /// # Errors
    ///
    /// The observation refusal, including a start beyond the log.
    fn observe_from(&self, id: &str, start: u64) -> Result<Observation, String>;

    /// Observes one session starting at `start`, narrowed to the durable
    /// `subagent/catalog` rows (the catalog poll's cheap tail read).
    ///
    /// Production reads ride the filtered persistence faces so a
    /// descendant's appended transcript never crosses the wire for the
    /// catalog fold. The default falls back to the full tail for test
    /// seams and legacy providers.
    ///
    /// # Errors
    ///
    /// The observation refusal, including a start beyond the log.
    fn observe_catalog_from(&self, id: &str, start: u64) -> Result<Observation, String> {
        self.observe_from(id, start)
    }

    /// Reads one projection's state (dsh `sessionProjections` state-of).
    ///
    /// # Errors
    ///
    /// The projection read refusal.
    fn projection_state(&self, id: &str, key: &str) -> Result<Option<Value>, String>;

    /// The parent's effective directory (dsh
    /// `workingDirectory.ensure`).
    ///
    /// # Errors
    ///
    /// The directory service's ensure refusal.
    fn working_directory_ensure(&self, agent: &str) -> Result<String, String>;

    /// Pins the child's directory (dsh `workingDirectory.set`).
    ///
    /// # Errors
    ///
    /// The directory service's set refusal.
    fn working_directory_set(&self, agent: &str, path: &str) -> Result<(), String>;

    /// Whether the approval capability is composed (dsh
    /// `ctx.get('approval') !== undefined`).
    ///
    /// # Errors
    ///
    /// Never: the probe reads presence only and a refused require reads
    /// as absent.
    fn approval_available(&self) -> Result<bool, String>;

    /// Mounts one child's scoped `structured_output` capture tool (the
    /// dsh `childCtx.tools.register` arm: the schema rides the child's
    /// own tool layer for the lifetime of its activation).
    ///
    /// # Errors
    ///
    /// The tools registration refusal.
    fn register_structured_tool(&self, child_id: &str, schema: &Value) -> Result<(), String>;

    /// Withdraws one child's scoped `structured_output` tool (the dsh
    /// child-scope disposal arm; unknown ids are an idempotent no-op).
    ///
    /// # Errors
    ///
    /// The tools unregistration refusal.
    fn unregister_structured_tool(&self, child_id: &str) -> Result<(), String>;

    /// Publishes one lifecycle edge (the dsh `subagent/start`/`end`
    /// scoped emit).
    fn emit_lifecycle(&self, event: &str, payload: &Value);

    /// The live Agent session ids (the dsh `ctx.agents.list()` read used
    /// by archive admission).
    ///
    /// # Errors
    ///
    /// The agent service's listing refusal.
    fn agent_list(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// One session's fork-inherited event prefix length (the dsh
    /// `session.inheritedEventCount`, the own-log boundary for labels).
    ///
    /// # Errors
    ///
    /// The persistence read refusal.
    fn session_inherited_event_count(&self, _id: &str) -> Result<u64, String> {
        Ok(0)
    }

    /// The registry-global archived session ids (the optional dsh
    /// `workspaceRegistry.archivedSessionIds`; absent/refused reads as
    /// empty).
    fn archived_session_ids(&self) -> Vec<String> {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// The continuation manager
// ---------------------------------------------------------------------------

/// One advertised start-time capability (dsh `SubagentCapabilities`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "1:1 port of the dsh capability vocabulary; the four flags \
              travel as one advertised unit"
)]
pub struct Capabilities {
    /// Supports provider/model/effort/max-tokens overrides.
    pub agent_options: bool,
    /// Supports an independent agent preset selection.
    pub agent_preset: bool,
    /// Supports the scoped structured-output runtime.
    pub output_schema: bool,
    /// Enforces a numeric recursion cap.
    pub depth_limit: bool,
}

/// The local provider's detached creation contribution (dsh
/// `prepareContinuable`): the optional completed-turn seed.
pub type SeedFn =
    Arc<dyn Fn(&dyn Seams, &str, &str) -> Result<Option<Vec<Value>>, SubagentError> + Send + Sync>;

/// The external provider's owned execution (dsh `SubagentProvider.start`).
pub type StartFn = Arc<dyn Fn(Value) -> Result<ExternalRun, SubagentError> + Send + Sync>;

/// The external execution handle (dsh `SubagentRun`).
#[derive(Clone)]
pub struct ExternalRun {
    /// The provider-owned run token (the registered face's `runId`).
    pub run_id: String,
    /// The settled result, written once by the provider's settle event.
    pub result: Arc<std::sync::Mutex<Option<crate::domain::SubagentResult>>>,
    /// Applies the external stop (dsh `run.dispose` + controller abort).
    pub stop: Arc<dyn Fn(&Value) + Send + Sync>,
}

/// One registered delegation backend.
#[derive(Clone)]
pub struct Provider {
    /// The unique registry name (`spawn`, `fork`, `acp`).
    pub name: String,
    /// The advertised start-time capabilities.
    pub capabilities: Capabilities,
    /// Whether the child sees the parent's completed-turn prefix.
    pub inherits_parent_context: bool,
    /// The execution kind and its contribution.
    pub kind: ProviderKind,
}

/// The provider's execution kind.
#[derive(Clone)]
pub enum ProviderKind {
    /// Continuable local children: the provider contributes only the
    /// detached creation inputs (the seed).
    Local {
        /// The seed contribution (None for a fresh child).
        seed: SeedFn,
    },
    /// One external execution without a local child session.
    External {
        /// The backend launcher.
        start: StartFn,
    },
}

/// The host configuration (dsh `SubagentRuntime.Config`).
#[derive(Debug, Clone, Copy)]
pub struct Config {
    /// The default delegation depth for tools without an explicit limit.
    pub max_depth: u64,
    /// The maximum live children sharing one root's pool.
    pub max_active: u64,
}

/// One materialization's shared capacity (dsh `ActivationPool`).
#[derive(Debug, Default)]
pub struct ActivationPool {
    /// The live slot count.
    pub(super) slots: std::sync::atomic::AtomicU64,
}

impl ActivationPool {
    /// Reserves one slot before reconstruction (dsh `ActivationPool.reserve`).
    ///
    /// # Errors
    ///
    /// The verbatim activation-limit refusal at capacity.
    pub(super) fn reserve(&self, capacity: u64) -> Result<(), SubagentError> {
        let live = self.slots.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        if live > capacity {
            self.slots.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            return Err(SubagentError::activation_limit(capacity));
        }
        Ok(())
    }

    /// Returns one slot after disposal.
    pub(super) fn release(&self) {
        self.slots.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// The live slot count (the root-pool reclamation probe).
    pub(super) fn live_slots(&self) -> u64 {
        self.slots.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// The execution resources of one resident activation.
#[derive(Clone)]
pub(super) enum Resource {
    /// The local child driver and its log boundary.
    Local {
        /// The event count at materialization (the result suffix start).
        output_start: u64,
        /// The structured runtime, when one was requested.
        structured: Option<Arc<Mutex<crate::structured::StructuredRuntime>>>,
        /// Whether the failure marker is live.
        failed: bool,
    },
    /// The external execution handle.
    External {
        /// The owned run.
        run: ExternalRun,
        /// Whether the stop signal was applied.
        stopped: bool,
    },
}

/// One admitted residency epoch (dsh `Activation`).
#[derive(Clone)]
pub(super) struct Activation {
    /// The durable child session id.
    pub(super) child_id: String,
    /// The establishing provider name.
    pub(super) provider: String,
    /// The slash-separated path of names from the root (dsh
    /// `ActivationBase.path`; `None` when any link is unnamed).
    pub(super) path: Option<String>,
    /// The durable direct parent id.
    pub(super) parent_id: String,
    /// The exact ancestry observed at admission (nearest first).
    pub(super) ancestry: Vec<String>,
    /// The shared capacity pool.
    pub(super) pool: Arc<ActivationPool>,
    /// The execution resources.
    pub(super) resource: Resource,
    /// Whether any delivery was ever accepted (announced).
    pub(super) announced: bool,
    /// Whether the settlement path has run.
    pub(super) settled: bool,
    /// The session ids this activation owns (block its settlement).
    pub(super) owned_children: std::collections::BTreeSet<String>,
    /// The settlement recipient policy (`parent` or `caller`).
    pub(super) delivery: DeliveryMode,
}

/// The resolved child route (dsh `resolveChildAgentOptions`).
///
/// `clear_inherited_effort` marks an explicit provider/model pair without
/// an effort: it clears configured and inherited effort even when the
/// route is unchanged (the selected model resolves its default).
#[must_use]
pub fn resolve_child_route(
    parent_route: &ChildRoute,
    requested: &ChildRoute,
    route_changed_clears_effort: bool,
    clear_inherited_effort: bool,
) -> ChildRoute {
    let mut resolved = ChildRoute {
        provider: requested
            .provider
            .clone()
            .or_else(|| parent_route.provider.clone()),
        model: requested
            .model
            .clone()
            .or_else(|| parent_route.model.clone()),
        reasoning_effort: requested
            .reasoning_effort
            .clone()
            .or_else(|| parent_route.reasoning_effort.clone()),
        max_tokens: requested.max_tokens.or(parent_route.max_tokens),
    };
    let route_changed =
        resolved.provider != parent_route.provider || resolved.model != parent_route.model;
    if clear_inherited_effort
        || (route_changed && requested.reasoning_effort.is_none() && route_changed_clears_effort)
    {
        resolved.reasoning_effort = None;
    }
    resolved
}

/// One live continuation manager (dsh `SubagentManager` over the fr
/// seams).
///
/// Same admission order, same settlement state machine, the
/// cancel/authority matrix, and the cold-resume reconstruction — the
/// fr carrier replaces cordis effects and scoped contexts with the
/// wire registrations and the per-child serialized lock.
/// The bounded early-settlement park: a provider may settle before its
/// activation registers, and leaked runs must not grow the map without
/// bound.
pub(super) const PENDING_SETTLEMENTS_CAP: usize = 64;

/// The delegation-depth policy from the tool configuration (dsh
/// `Config.maxDepth`: a non-negative cap or `'provider-managed'`).
///
/// This is the crate's single depth-policy vocabulary (the dsh
/// `number | 'provider-managed' | undefined`); [`ConfiguredDepth::resolve`]
/// is the one mapping onto the effective cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfiguredDepth {
    /// Read the current host setting at each delegation.
    HostDefault,
    /// The explicit non-negative cap.
    Numeric(u64),
    /// The provider owns the recursion budget.
    ProviderManaged,
}

impl ConfiguredDepth {
    /// Resolves the effective recursion cap (dsh `resolveMaxDepth`): the
    /// host default when the row omits `max-depth`, the explicit value,
    /// or `None` when the provider owns the budget.
    #[must_use]
    pub const fn resolve(self, host_max_depth: u64) -> Option<u64> {
        match self {
            Self::ProviderManaged => None,
            Self::Numeric(value) => Some(value),
            Self::HostDefault => Some(host_max_depth),
        }
    }
}

/// How an activation's settlement reaches its parent (dsh
/// `SubagentDelivery` on `SubagentActivationSpec`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeliveryMode {
    /// Deliver the settlement notice to the durable direct parent (the
    /// default dsh arm).
    #[default]
    Parent,
    /// Leave the result to the caller that started the activation and
    /// suppress the parent settlement notice (the workflow engine).
    Caller,
}

/// One start request (dsh `SubagentActivationSpec` minus the signal;
/// the fr carrier folds caller cancellation into the tool's execution
/// signal upstream).
#[derive(Debug, Clone)]
pub struct StartRequest {
    /// The registered backend to use.
    pub provider: String,
    /// The durable creation label.
    pub label: String,
    /// The optional requested child name (dsh `SubagentActivationSpec.name`).
    pub name: Option<String>,
    /// The optional reserved child id.
    pub child_id: Option<String>,
    /// The durable direct parent id.
    pub parent_id: String,
    /// The model-visible initial task.
    pub prompt: Vec<serde_json::Value>,
    /// The explicit absolute or parent-relative directory.
    pub cwd: Option<String>,
    /// The independent preset id.
    pub agent_preset: Option<String>,
    /// The per-child route overrides.
    pub route: ChildRoute,
    /// Whether an explicit provider/model pair without an effort clears
    /// configured and inherited effort (the dsh `reasoningEffort: undefined`
    /// overlay).
    pub clear_inherited_effort: bool,
    /// The optional structured-output schema.
    pub output_schema: Option<serde_json::Value>,
    /// The optional absolute recursion cap.
    pub max_depth: Option<u64>,
    /// The result recipient policy (`parent` by default; `caller` for the
    /// workflow engine's owned children).
    pub delivery: DeliveryMode,
}

/// The accepted start receipt (dsh `SubagentActivation` + messageId).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartReceipt {
    /// The durable child session id.
    pub child_id: String,
    /// The model-facing name: the slash-separated path from the root, or
    /// the child Session id when no complete path exists (dsh
    /// `agentAddress`).
    pub name: String,
    /// The accepted initial inbox message id (local children only).
    pub message_id: Option<String>,
}

/// The model-facing names of one live tree member and its direct creator
/// (dsh `SubagentMemberNames`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberNames {
    /// `lead` for the root, the slash-separated path for a named
    /// descendant, otherwise the Session id.
    pub self_name: String,
    /// The direct creator's name by the same rule; absent for the root.
    pub parent: Option<String>,
}

/// The shared concurrency capacity of one subagent tree (dsh
/// `SubagentCapacity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    /// Occupied slots, including starting, resident, and stopping children.
    pub running: u64,
    /// The configured maximum.
    pub limit: u64,
}

/// The interrupt authority (dsh `SubagentInterruptAuthority`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptAuthority {
    /// A trusted host operation (dsh `{ kind: 'user' }`).
    User,
    /// The exact live ancestor agent authorizing the call.
    Ancestor {
        /// The caller's session id.
        agent: String,
    },
}

impl InterruptAuthority {
    /// The cancel-cause payload (dsh `cancel({ kind })`).
    #[must_use]
    pub fn cancel_kind(&self) -> serde_json::Value {
        match self {
            Self::User => serde_json::json!({ "kind": "user" }),
            Self::Ancestor { .. } => serde_json::json!({ "kind": "parent" }),
        }
    }
}

/// The inbox destination (dsh `SubagentDelivery`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Admit at the nearest step boundary.
    Steer,
    /// Queue as a distinct turn.
    Queue,
}

/// The durable child creation metadata (dsh `childSessionMeta`).
#[must_use]
pub fn child_meta(
    parent_id: &str,
    child_depth: u64,
    is_seeded: bool,
    selected_preset: Option<&str>,
) -> serde_json::Value {
    let mut meta = serde_json::json!({
        "parentSession": parent_id,
        "isSeeded": is_seeded,
        "origin": "subagent",
        "delegationDepth": child_depth,
    });
    if let Some(preset) = selected_preset {
        meta["agentPreset"] = serde_json::json!(preset);
    }
    meta
}

/// Why this child's epoch ended, from its own event suffix (dsh
/// `epochStopReason`): the child's log is authoritative — teardown
/// succeeding says nothing about whether the model errored.
#[must_use]
pub fn epoch_stop_reason(events: &[serde_json::Value]) -> crate::domain::StopReason {
    let mut end: Option<&serde_json::Value> = None;
    let mut dropped_unrun = false;
    for event in events {
        let event_type = event.get("type").and_then(serde_json::Value::as_str);
        match event_type {
            Some("turn/end") => end = Some(event),
            Some("agent/error") => dropped_unrun = true,
            _ => {}
        }
    }
    let kind = end
        .and_then(|event| event.get("data"))
        .and_then(|data| data.get("reason"))
        .and_then(|reason| reason.get("kind"))
        .and_then(serde_json::Value::as_str);
    match kind {
        Some("max-tokens") => crate::domain::StopReason::MaxTokens,
        Some("aborted" | "interrupted") => crate::domain::StopReason::Aborted,
        Some("blocked") => crate::domain::StopReason::Refusal,
        Some("completed") | None => {
            if dropped_unrun {
                crate::domain::StopReason::Aborted
            } else {
                crate::domain::StopReason::Completed
            }
        }
        // "error" and every unknown kind read as Error (the dsh default
        // arm; an unknown backend-added kind must not report completed).
        Some(_) => crate::domain::StopReason::Error,
    }
}

impl std::fmt::Debug for ExternalRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalRun").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provider")
            .field("name", &self.name)
            .field("capabilities", &self.capabilities)
            .field("inherits_parent_context", &self.inherits_parent_context)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ProviderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local { .. } => f.write_str("Local"),
            Self::External { .. } => f.write_str("External"),
        }
    }
}
