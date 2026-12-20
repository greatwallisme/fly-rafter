// Rust guideline compliant 2026-11-06
//! The consumed seams' contract and the continuation manager.
//!
//! The dsh opportunistic `ctx.get` faces are made explicit for the fr
//! wire: every cross-plugin dependency the continuation manager
//! touches, behind one trait so the domain tests script fakes (the
//! fr-tools-builtin `Seams` judgment). All shapes travel as
//! `serde_json::Value`; the wire DTOs stay single-sourced at the
//! provider crates and this trait speaks the already-encoded documents.

use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::domain::SubagentError;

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
    /// through `total`).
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
#[derive(Debug, Clone, Default)]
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

    /// Observes one live or stored session starting at event index
    /// `start`: the returned `events` cover exactly `start..total` and
    /// `total` is the full log length (the tail-read face the catalog
    /// cache advances through).
    ///
    /// # Errors
    ///
    /// The observation refusal, including a start beyond the log.
    fn observe_from(&self, id: &str, start: u64) -> Result<Observation, String>;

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
    slots: std::sync::atomic::AtomicU64,
}

impl ActivationPool {
    /// Reserves one slot before reconstruction (dsh `ActivationPool.reserve`).
    ///
    /// # Errors
    ///
    /// The verbatim activation-limit refusal at capacity.
    fn reserve(&self, capacity: u64) -> Result<(), SubagentError> {
        let live = self.slots.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        if live > capacity {
            self.slots.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            return Err(SubagentError::activation_limit(capacity));
        }
        Ok(())
    }

    /// Returns one slot after disposal.
    fn release(&self) {
        self.slots.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// The live slot count (the root-pool reclamation probe).
    fn live_slots(&self) -> u64 {
        self.slots.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// The execution resources of one resident activation.
#[derive(Clone)]
enum Resource {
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
struct Activation {
    /// The durable child session id.
    child_id: String,
    /// The establishing provider name.
    provider: String,
    /// The durable direct parent id.
    parent_id: String,
    /// The exact ancestry observed at admission (nearest first).
    ancestry: Vec<String>,
    /// The shared capacity pool.
    pool: Arc<ActivationPool>,
    /// The execution resources.
    resource: Resource,
    /// Whether any delivery was ever accepted (announced).
    announced: bool,
    /// Whether the settlement path has run.
    settled: bool,
    /// The session ids this activation owns (block its settlement).
    owned_children: std::collections::BTreeSet<String>,
    /// The settlement recipient policy (`parent` or `caller`).
    delivery: DeliveryMode,
}

/// The resolved child route (dsh `resolveChildAgentOptions`).
#[must_use]
pub fn resolve_child_route(
    parent_route: &ChildRoute,
    requested: &ChildRoute,
    route_changed_clears_effort: bool,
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
    if route_changed && requested.reasoning_effort.is_none() && route_changed_clears_effort {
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
const PENDING_SETTLEMENTS_CAP: usize = 64;

/// Marks one settlement delivery as in flight for its parent session for
/// the guard's whole lifetime (RAII; a panicking delivery also clears the
/// mark on unwind).
struct DeliveryInFlight<'a>(&'a Manager, String);

impl<'a> DeliveryInFlight<'a> {
    fn new(manager: &'a Manager, parent_id: String) -> Self {
        manager
            .in_flight_deliveries
            .lock()
            .expect("in-flight delivery lock")
            .insert(parent_id.clone());
        Self(manager, parent_id)
    }
}

impl Drop for DeliveryInFlight<'_> {
    fn drop(&mut self) {
        self.0
            .in_flight_deliveries
            .lock()
            .expect("in-flight delivery lock")
            .remove(&self.1);
    }
}

/// The per-session catalog cache cap: bounded so a long-lived host that
/// lists many sessions cannot retain every catalog state forever.
pub(crate) const CATALOG_CACHE_CAP: usize = 256;

/// One cached catalog fold cut for a session: the number of events
/// already folded, the inherited boundary, and the folded projection
/// state. The cache advances from `total` on every listing instead of
/// re-reading and re-folding the whole transcript.
#[derive(Debug, Clone)]
struct CatalogCacheEntry {
    /// The fork-inherited event count paired with the header.
    inherited_event_count: u64,
    /// The number of events already folded into `state`.
    total: u64,
    /// The immutable session header paired with the fold.
    header: Value,
    /// The stored artifact revision paired with the fold, when the source
    /// reported one.
    revision: Option<String>,
    /// The folded catalog projection state.
    state: Value,
    /// The last tail-probe failure already reported for this cached cut, so
    /// a persistent fallback logs once rather than on every poll.
    last_tail_error: Option<String>,
}

/// The bounded per-session catalog fold cache: entries by session id plus
/// insertion order for FIFO eviction (a refreshed entry moves to the back).
#[derive(Default)]
struct CatalogCache {
    entries: std::collections::BTreeMap<String, CatalogCacheEntry>,
    order: std::collections::VecDeque<String>,
}

impl CatalogCache {
    /// Returns one cached fold cut.
    fn get(&self, id: &str) -> Option<&CatalogCacheEntry> {
        self.entries.get(id)
    }

    /// Inserts or refreshes one cached fold cut, evicting the oldest entry
    /// when the cap is exceeded.
    fn insert(&mut self, id: String, entry: CatalogCacheEntry) {
        self.order.retain(|existing| existing != &id);
        self.order.push_back(id.clone());
        self.entries.insert(id, entry);
        while self.entries.len() > CATALOG_CACHE_CAP {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    /// Drops one session's cached fold cut.
    fn remove(&mut self, id: &str) {
        self.entries.remove(id);
        self.order.retain(|existing| existing != id);
    }
}

/// The continuation manager.
pub struct Manager {
    seams: Arc<dyn Seams>,
    config: Config,
    /// The registered providers by name (insertion order kept for
    /// deterministic listing).
    providers: Mutex<Vec<Provider>>,
    /// The resident activations by durable child id.
    resident: Mutex<std::collections::BTreeMap<String, Activation>>,
    /// Settlements that arrived before their run registered (drained by
    /// `start_external` under the same lock handshake).
    pending_external: Mutex<std::collections::BTreeMap<String, crate::domain::SubagentResult>>,
    /// The per-child operation serializer (dsh `ChildLock`).
    locks: Mutex<std::collections::BTreeMap<String, Arc<Mutex<()>>>>,
    /// The managed session ids by their root, for the join probe.
    roots: Mutex<std::collections::BTreeMap<String, Arc<ActivationPool>>>,
    /// Parent session ids with a settlement delivery still in flight: the
    /// result cell turns the descendant probe terminal before the
    /// delivery's inbox splice lands, and a `waitForChildren` probe inside
    /// that window must keep reporting progressing — otherwise the runner
    /// exits mid-delivery and the teardown wave reclaims live grants under
    /// the followup turn (the 2026-11-11 delegate exit race).
    in_flight_deliveries: Mutex<std::collections::BTreeSet<String>>,
    /// Caller-owned activation result cells by child id (the dsh
    /// `SubagentActivation.result` promise face; retained until the
    /// caller disposes the activation).
    caller_results: Mutex<
        std::collections::BTreeMap<String, Arc<Mutex<Option<crate::domain::SubagentResult>>>>,
    >,
    /// Per-session incremental catalog folds: a listing refreshes only
    /// the events appended since the last refresh instead of re-reading
    /// the whole transcript (the TUI polls `listDescendants` while any
    /// delegation runs). Bounded so many listed sessions cannot grow the
    /// map without limit.
    catalog_cache: Mutex<CatalogCache>,
}

impl Manager {
    /// One manager over the consumed seams and the host configuration.
    #[must_use]
    pub fn new(seams: Arc<dyn Seams>, config: Config) -> Self {
        Self {
            seams,
            config,
            providers: Mutex::new(Vec::new()),
            resident: Mutex::new(std::collections::BTreeMap::new()),
            pending_external: Mutex::new(std::collections::BTreeMap::new()),
            locks: Mutex::new(std::collections::BTreeMap::new()),
            roots: Mutex::new(std::collections::BTreeMap::new()),
            in_flight_deliveries: Mutex::new(std::collections::BTreeSet::new()),
            caller_results: Mutex::new(std::collections::BTreeMap::new()),
            catalog_cache: Mutex::new(CatalogCache::default()),
        }
    }

    /// Registers one provider (dsh `registerProvider`): the name is
    /// unique, and a provider without either execution method refuses
    /// before registration.
    ///
    /// # Errors
    ///
    /// The duplicate-name or missing-method refusal.
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    pub fn register_provider(&self, provider: Provider) -> Result<(), SubagentError> {
        {
            let mut providers = self.providers.lock().expect("providers lock");
            if providers
                .iter()
                .any(|existing| existing.name == provider.name)
            {
                return Err(SubagentError::new(
                    "DUPLICATE_PROVIDER",
                    format!(
                        "a subagent provider named \"{}\" is already registered",
                        provider.name
                    ),
                ));
            }
            providers.push(provider);
        }
        Ok(())
    }

    /// Lists the registered provider names in insertion order (dsh
    /// `list`).
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    #[must_use]
    pub fn provider_names(&self) -> Vec<String> {
        self.providers
            .lock()
            .expect("providers lock")
            .iter()
            .map(|provider| provider.name.clone())
            .collect()
    }

    /// Whether one registered provider executes out of process (dsh
    /// `startActivation`'s `provider.prepareContinuable === undefined`
    /// dispatch).
    ///
    /// # Errors
    ///
    /// The verbatim no-provider refusal.
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    pub fn provider_is_external(&self, name: &str) -> Result<bool, SubagentError> {
        Ok(matches!(
            self.provider(name)?.kind,
            ProviderKind::External { .. }
        ))
    }

    /// Resolves one provider by name (dsh `expectProvider`).
    ///
    /// # Errors
    ///
    /// The verbatim no-provider refusal.
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    fn provider(&self, name: &str) -> Result<Provider, SubagentError> {
        self.providers
            .lock()
            .expect("providers lock")
            .iter()
            .find(|provider| provider.name == name)
            .cloned()
            .ok_or_else(|| {
                SubagentError::new(
                    "NO_PROVIDER",
                    format!("no subagent provider registered for \"{name}\""),
                )
            })
    }

    /// The per-child operation mutex (dsh `ChildLock.run`).
    ///
    /// # Panics
    ///
    /// Panics when the child-lock registry's lock is poisoned; a prior
    /// holder panicked mid-operation.
    fn child_lock(&self, child_id: &str) -> Arc<Mutex<()>> {
        Arc::clone(
            self.locks
                .lock()
                .expect("locks lock")
                .entry(child_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// The host configuration snapshot (the runtime face's resolver).
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// The persisted delegation depth of one session (the depth-context
    /// provider's read).
    ///
    /// # Errors
    ///
    /// The observation refusal.
    pub fn header_depth(&self, session_id: &str) -> Result<u64, String> {
        let observation = self.seams.observe(session_id)?;
        crate::depth::delegation_depth_of(
            observation
                .header
                .get("delegationDepth")
                .and_then(serde_json::Value::as_u64),
            None,
        )
    }

    /// Whether one session is a delegated child (the delegation-context
    /// provider's filter).
    ///
    /// dsh registers `subagent:delegation` on the child realm's own
    /// creation context, so the statement belongs to every session the
    /// persisted header marks `origin: "subagent"` — not to the subset
    /// currently resident. Reading residency alone lost the statement on
    /// every cold resume (`session/resume`, `--session-id`): the child is
    /// still a delegated child, but the resident map no longer holds it,
    /// so the model ran as a top-level agent without the fixed-scope
    /// instruction. The observation read is the authoritative source; a
    /// refused read knows nothing and answers false.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[must_use]
    pub fn is_delegated_child(&self, session_id: &str) -> bool {
        if let Ok(observation) = self.seams.observe(session_id)
            && observation.header.get("origin").and_then(Value::as_str) == Some("subagent")
        {
            return true;
        }
        let resident = self.resident.lock().expect("resident lock");
        resident
            .values()
            .any(|activation| activation.child_id == session_id)
    }

    /// The live structured runtime of one session (the scoped provider
    /// and section endpoints' read).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[must_use]
    pub fn structured_runtime(
        &self,
        session_id: &str,
    ) -> Option<Arc<Mutex<crate::structured::StructuredRuntime>>> {
        self.resident
            .lock()
            .expect("resident lock")
            .values()
            .find_map(|activation| {
                if activation.child_id == session_id
                    && let Resource::Local { structured, .. } = &activation.resource
                {
                    return structured.clone();
                }
                None
            })
    }

    /// Whether one session's loop is currently running (the listing
    /// status projection).
    #[must_use]
    pub fn is_running(&self, session_id: &str) -> bool {
        self.seams.agent_status(session_id).unwrap_or("idle") == "running"
    }

    /// Starts one continuable local child and resolves at initial inbox
    /// acceptance (dsh `startLocal`): every earlier failure leaves no
    /// activation, no catalog row, and no owned id.
    ///
    /// # Errors
    ///
    /// The coded refusal (duplicate, capacity, depth, capability,
    /// persistence, or transport).
    ///
    /// # Panics
    ///
    /// Panics when the per-child operation lock or the resident map's
    /// lock is poisoned; a prior holder panicked mid-operation.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh startLocal admission/acceptance/rollback sequence reads as one flow"
    )]
    pub fn start_local(&self, request: &StartRequest) -> Result<StartReceipt, SubagentError> {
        let provider = self.provider(&request.provider)?;
        let ProviderKind::Local { seed } = &provider.kind else {
            return Err(SubagentError::new(
                "UNSUPPORTED_CAPABILITY",
                "reserved child ids require a local backend".to_owned(),
            ));
        };
        let (child_id, child_depth, route) = self.resolve_start_admission(&provider, request)?;
        let descriptor = crate::descriptor::snapshot(&crate::descriptor::ContinuableDescriptor {
            provider: provider.name.clone(),
            label: request.label.clone(),
            agent_provider: route.provider.clone(),
            agent_model: route.model.clone(),
            agent_reasoning_effort: route
                .reasoning_effort
                .as_ref()
                .and_then(|effort| effort.as_str())
                .map(str::to_owned),
            persona: None,
            tool_filter: None,
        });
        let delegated = self.capture_delegated_policies(&request.parent_id);
        let cwd = self.resolve_directory(&request.parent_id, request.cwd.as_deref())?;
        let seeded = seed(self.seams.as_ref(), &request.parent_id, &cwd)?;
        let inherited_event_count = seeded.as_ref().map_or(0, Vec::len);
        let structured = request.output_schema.as_ref().map(|schema| {
            Arc::new(Mutex::new(crate::structured::StructuredRuntime::new(
                schema.clone(),
            )))
        });

        let child_mutex = self.child_lock(&child_id);
        let _guard = child_mutex.lock().expect("child lock");
        // Re-check under the per-child serialization (dsh re-checks
        // admission and availability inside `locks.run`).
        self.assert_child_id_available(&child_id)?;
        if request.child_id.is_some() && self.seams.persisted_exists(&child_id).unwrap_or(false) {
            return Err(SubagentError::duplicate_child(&child_id));
        }
        let pool = self.reserve_slot(&request.parent_id)?;
        let activation = Activation {
            child_id: child_id.clone(),
            provider: provider.name.clone(),
            parent_id: request.parent_id.clone(),
            ancestry: self.lineage_of(&request.parent_id),
            pool,
            resource: Resource::Local {
                output_start: inherited_event_count as u64,
                structured,
                failed: false,
            },
            announced: false,
            settled: false,
            owned_children: std::collections::BTreeSet::new(),
            delivery: request.delivery,
        };
        self.materialize_local(
            &activation,
            &ChildCreate {
                session_id: child_id.clone(),
                cwd,
                seed: seeded,
                inherited_event_count: u64::try_from(inherited_event_count).unwrap_or(u64::MAX),
                meta: child_meta(
                    &request.parent_id,
                    child_depth,
                    inherited_event_count > 0,
                    request.agent_preset.as_deref(),
                ),
                route,
            },
            &descriptor,
            &delegated,
            request.agent_preset.as_deref(),
        )?;
        self.resident
            .lock()
            .expect("resident lock")
            .insert(child_id.clone(), activation.clone());
        if request.delivery == DeliveryMode::Caller {
            self.caller_results
                .lock()
                .expect("caller results lock")
                .insert(child_id.clone(), Arc::new(Mutex::new(None)));
        }
        if let Some(schema) = &request.output_schema
            && let Err(detail) = self.seams.register_structured_tool(&child_id, schema)
        {
            self.rollback_unpublished(&activation);
            return Err(SubagentError::new(
                "TOOLS_UNAVAILABLE",
                format!("structured output tool registration failed: {detail}"),
            ));
        }
        let message_id = match self.submit_initial(
            &child_id,
            &request.parent_id,
            &request.prompt,
            provider.inherits_parent_context,
            request.delivery == DeliveryMode::Caller,
        ) {
            Ok(message_id) => message_id,
            Err(error) => {
                self.rollback_unpublished(&activation);
                return Err(error);
            }
        };
        // The catalog row commits after the initial acceptance (dsh
        // `establishCatalogChild` inside the materialized commit).
        if let Err(error) = self.establish_catalog(&request.parent_id, &child_id, &request.label) {
            self.rollback_unpublished(&activation);
            return Err(error);
        }
        Ok(StartReceipt {
            child_id,
            message_id: Some(message_id),
        })
    }

    /// The pre-serialization admission checks (dsh `startLocal`'s
    /// head): capabilities, parent liveness, the output schema, the
    /// child id reservation, and the depth/route resolution.
    ///
    /// # Errors
    ///
    /// The coded capability, unauthorized, schema, duplicate, or depth
    /// refusal.
    fn resolve_start_admission(
        &self,
        provider: &Provider,
        request: &StartRequest,
    ) -> Result<(String, u64, ChildRoute), SubagentError> {
        Self::assert_capabilities(provider, request)?;
        if !self.seams.agent_live(&request.parent_id).unwrap_or(false) {
            return Err(SubagentError::unauthorized(
                "subagent creation requires the exact live parent agent",
            ));
        }
        if let Some(schema) = &request.output_schema {
            crate::schema::assert_object_schema(schema).map_err(|detail| {
                SubagentError::new(
                    "UNSUPPORTED_CAPABILITY",
                    format!("invalid output schema: {detail}"),
                )
            })?;
        }
        let child_id = request
            .child_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        self.assert_child_id_available(&child_id)?;
        let parent_depth = self.parent_depth(&request.parent_id)?;
        let child_depth = crate::depth::resolve_child_depth(parent_depth, request.max_depth)
            .map_err(|error| SubagentError::new(error.code, error.message))?;
        let route = resolve_child_route(
            &self.parent_route(&request.parent_id)?,
            &request.route,
            provider.agent_route_defaults().is_none(),
        );
        Ok((child_id, child_depth, route))
    }

    /// Starts one external backend execution under activation ownership
    /// (dsh `SubagentManager.startExternal`): the provider's run handle
    /// transfers to the activation; every earlier failure disposes the
    /// partial execution and rolls back.
    ///
    /// # Errors
    ///
    /// The provider, capacity, or parent-liveness refusal.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh startExternal admission order reads as one flow"
    )]
    pub fn start_external(&self, request: &StartRequest) -> Result<StartReceipt, SubagentError> {
        let provider = self.provider(&request.provider)?;
        let ProviderKind::External { start } = &provider.kind else {
            return Err(SubagentError::new(
                "UNSUPPORTED_CAPABILITY",
                "external start requires an external backend".to_owned(),
            ));
        };
        Self::assert_capabilities(&provider, request)?;
        if !self.seams.agent_live(&request.parent_id).unwrap_or(false) {
            return Err(SubagentError::unauthorized(
                "subagent creation requires the exact live parent agent",
            ));
        }
        let cwd = self.resolve_directory(&request.parent_id, request.cwd.as_deref())?;
        let run = start(serde_json::json!({
            "parent": request.parent_id,
            "prompt": request.prompt,
            "cwd": cwd,
            "label": request.label,
        }))?;
        let run_id = run.run_id.clone();
        let result_cell = Arc::clone(&run.result);
        let child_id = uuid::Uuid::new_v4().to_string();
        let pool = self.reserve_slot(&request.parent_id)?;
        let activation = Activation {
            child_id: child_id.clone(),
            provider: provider.name.clone(),
            parent_id: request.parent_id.clone(),
            ancestry: self.lineage_of(&request.parent_id),
            pool,
            resource: Resource::External {
                run,
                stopped: false,
            },
            announced: false,
            settled: false,
            owned_children: std::collections::BTreeSet::new(),
            delivery: request.delivery,
        };
        let parent_live = self.seams.agent_live(&request.parent_id).unwrap_or(false);
        if !parent_live {
            return Err(SubagentError::unauthorized(
                "subagent parent is no longer live",
            ));
        }
        self.resident
            .lock()
            .expect("resident lock")
            .insert(child_id.clone(), activation);
        if request.delivery == DeliveryMode::Caller {
            self.caller_results
                .lock()
                .expect("caller results lock")
                .insert(child_id.clone(), Arc::new(Mutex::new(None)));
        }
        // The external catalog row (dsh `establishExternalCatalogChild`).
        // A caller-delivery run stays out of the parent's durable catalog
        // (dsh `if (spec.delivery === 'parent')`).
        if request.delivery == DeliveryMode::Parent {
            let created_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis());
            let row = serde_json::json!({
                "version": crate::catalog::EXTERNAL_CATALOG_VERSION,
                "childId": child_id,
                "childCreatedAt": u64::try_from(created_at).unwrap_or(0),
                "mode": "external",
                "label": request.label,
            });
            let _ = self
                .seams
                .session_append(&request.parent_id, crate::wire::CATALOG_EVENT, &row);
        }
        if let Some(current) = self
            .resident
            .lock()
            .expect("resident lock")
            .get_mut(&child_id)
        {
            current.announced = true;
        }
        self.seams.emit_lifecycle(
            crate::wire::EVENT_START,
            &serde_json::json!({
                "runId": uuid::Uuid::new_v4().to_string(),
                "provider": provider.name,
                "id": child_id,
                "local": false,
                "parent": request.parent_id,
            }),
        );
        // Drain a settlement that arrived before this activation existed
        // (the provider may settle before its START reply is consumed).
        let early = self
            .pending_external
            .lock()
            .expect("pending settlements lock")
            .remove(&run_id);
        if let Some(result) = early {
            *result_cell.lock().expect("external result lock") = Some(result);
            self.settle_child(&child_id);
        }
        Ok(StartReceipt {
            child_id,
            message_id: None,
        })
    }

    /// Interrupts one live child's current execution under the supplied
    /// authority (dsh `SubagentManager.interrupt`): fire-and-return, the
    /// four unauthorized shapes refuse before any signal.
    ///
    /// # Errors
    ///
    /// The authority refusal (an absent target is an accepted no-op).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn interrupt(
        &self,
        target_session_id: &str,
        authority: &InterruptAuthority,
    ) -> Result<(), SubagentError> {
        if let InterruptAuthority::Ancestor { agent } = authority {
            if !self.seams.agent_live(agent).unwrap_or(false) {
                return Err(SubagentError::unauthorized(format!(
                    "interrupting \"{target_session_id}\" requires the exact live ancestor agent"
                )));
            }
            if agent == target_session_id {
                return Err(SubagentError::unauthorized(format!(
                    "agent \"{agent}\" cannot interrupt itself"
                )));
            }
        }
        let activation = {
            let resident = self.resident.lock().expect("resident lock");
            resident.get(target_session_id).cloned()
        };
        let Some(activation) = activation else {
            return Ok(());
        };
        match authority {
            InterruptAuthority::User { parent_session_id } => {
                if activation.parent_id != *parent_session_id {
                    return Err(SubagentError::unauthorized(format!(
                        "subagent \"{target_session_id}\" belongs to another parent session"
                    )));
                }
            }
            InterruptAuthority::Ancestor { agent } => {
                if !activation.ancestry.iter().any(|id| id == agent) {
                    return Err(SubagentError::unauthorized(format!(
                        "subagent \"{target_session_id}\" is not a live descendant of agent \"{agent}\""
                    )));
                }
            }
        }
        self.interrupt_activation(&activation, &authority.cancel_kind());
        Ok(())
    }

    /// Steers one model-authored message to the sender's direct parent
    /// or direct continuable child (dsh `sendMessage`).
    ///
    /// # Errors
    ///
    /// The adjacency, authorization, or admission refusal.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn send_message(
        &self,
        sender: &str,
        target_id: &str,
        content: &[serde_json::Value],
    ) -> Result<String, SubagentError> {
        if !self.seams.agent_live(sender).unwrap_or(false) {
            return Err(SubagentError::unauthorized(
                "message delivery requires the exact live sender agent",
            ));
        }
        let sender_activation = {
            let resident = self.resident.lock().expect("resident lock");
            resident.get(sender).cloned()
        };
        if let Some(activation) = sender_activation
            && activation.parent_id == target_id
        {
            return self.send_to_parent(&activation, sender, content);
        }
        let parent_of_sender = self
            .parent_of(sender)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        if parent_of_sender.as_deref() == Some(target_id) {
            return Err(SubagentError::unauthorized(format!(
                "agent \"{sender}\" is not a resident continuable child and cannot send to parent \"{target_id}\""
            )));
        }
        self.deliver_to_child(sender, target_id, content, Delivery::Steer)
    }

    /// The headless runner's non-blocking descendant probe (dsh
    /// `waitForChildren` reduced to the decision-46 carrier): reports
    /// whether any descendant of the session is still progressing.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[must_use]
    pub fn descendants_progressing(&self, session_id: &str) -> bool {
        let resident = self.resident.lock().expect("resident lock");
        let resident_progressing = resident.values().any(|activation| {
            activation.child_id != session_id
                && activation.ancestry.iter().any(|id| id == session_id)
                && match &activation.resource {
                    Resource::Local { .. } => {
                        self.seams
                            .agent_status(&activation.child_id)
                            .unwrap_or("idle")
                            == "running"
                    }
                    Resource::External { run, stopped } => !*stopped && !is_terminal(run),
                }
        });
        drop(resident);
        resident_progressing
            || self
                .in_flight_deliveries
                .lock()
                .expect("in-flight delivery lock")
                .contains(session_id)
    }

    /// Applies one provider-reported external settlement (the M3 ACP
    /// bridge's settle event): writes the run's result cell and settles
    /// the activation. Returns whether a matching live run existed (a
    /// late event for an already-disposed child is a no-op).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn external_settled(&self, run_id: &str, result: crate::domain::SubagentResult) -> bool {
        // Hold the pending lock across the resident scan: registration
        // inserts the activation before draining this map, so a settlement
        // is either observed here or parked for that drain (never missed).
        let mut pending = self
            .pending_external
            .lock()
            .expect("pending settlements lock");
        let found = {
            let resident = self.resident.lock().expect("resident lock");
            resident
                .iter()
                .find_map(|(child_id, activation)| match &activation.resource {
                    Resource::External { run, .. } if run.run_id == run_id => {
                        Some((child_id.clone(), Arc::clone(&run.result)))
                    }
                    _ => None,
                })
        };
        let Some((child_id, cell)) = found else {
            if pending.len() >= PENDING_SETTLEMENTS_CAP
                && let Some(oldest) = pending.keys().next().cloned()
            {
                pending.remove(&oldest);
            }
            pending.insert(run_id.to_owned(), result);
            return true;
        };
        drop(pending);
        *cell.lock().expect("external result lock") = Some(result);
        self.settle_child(&child_id);
        true
    }

    /// Disposes every descendant of the given roots child-first (the M3
    /// ACP `session/close` drain): local children cancel and dispose their
    /// session scope, external children are stopped.
    ///
    /// # Errors
    ///
    /// Returns the aggregate dispose failure text after every victim was
    /// attempted.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn drain_descendants(&self, roots: &[String]) -> Result<(), SubagentError> {
        let victims: Vec<String> = {
            let resident = self.resident.lock().expect("resident lock");
            let mut victims: Vec<(usize, String)> = resident
                .iter()
                .filter(|(_, activation)| {
                    roots
                        .iter()
                        .any(|root| activation.ancestry.iter().any(|id| id == root))
                })
                .map(|(child_id, activation)| (activation.ancestry.len(), child_id.clone()))
                .collect();
            drop(resident);
            victims.sort_by_key(|entry| std::cmp::Reverse(entry.0));
            victims.into_iter().map(|(_, child_id)| child_id).collect()
        };
        let mut failures = Vec::new();
        for child_id in victims {
            let activation = {
                let resident = self.resident.lock().expect("resident lock");
                resident.get(&child_id).cloned()
            };
            let Some(activation) = activation else {
                continue;
            };
            match &activation.resource {
                Resource::Local { .. } => {
                    let cause = serde_json::json!({ "kind": "parent" });
                    let _ = self.seams.agent_cancel(&child_id, &cause, true);
                    if let Err(error) = self.seams.agent_dispose(&child_id) {
                        failures.push(error);
                    }
                }
                Resource::External { run, .. } => {
                    (run.stop)(&serde_json::json!({ "kind": "parent" }));
                }
            }
            let mut resident = self.resident.lock().expect("resident lock");
            resident.remove(&child_id);
            drop(resident);
            if matches!(
                &activation.resource,
                Resource::Local {
                    structured: Some(_),
                    ..
                }
            ) && let Err(error) = self.seams.unregister_structured_tool(&child_id)
            {
                failures.push(format!(
                    "structured tool unregister for {child_id}: {error}"
                ));
            }
        }
        self.release_unused_root_pools();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(SubagentError::new("DRAIN_FAILED", failures.join("; ")))
        }
    }

    /// Whether one provider name is registered (the dsh
    /// `getProvider(name) !== undefined` probe).
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned.
    #[must_use]
    pub fn provider_exists(&self, name: &str) -> bool {
        self.providers
            .lock()
            .expect("providers lock")
            .iter()
            .any(|provider| provider.name == name)
    }

    /// Reads a caller-delivery activation's terminal result without
    /// blocking: `None` while pending, `Some(result)` once settled.
    ///
    /// # Errors
    ///
    /// Returns `UNKNOWN_ACTIVATION` when no caller-owned activation
    /// result cell exists for the id.
    ///
    /// # Panics
    ///
    /// Panics when the caller-results or cell lock is poisoned.
    pub fn activation_result(
        &self,
        child_id: &str,
    ) -> Result<Option<crate::domain::SubagentResult>, SubagentError> {
        let cell = self
            .caller_results
            .lock()
            .expect("caller results lock")
            .get(child_id)
            .cloned();
        let Some(cell) = cell else {
            return Err(SubagentError::new(
                "UNKNOWN_ACTIVATION",
                format!("subagent activation \"{child_id}\" is not active"),
            ));
        };
        Ok(cell.lock().expect("caller result lock").clone())
    }

    /// Disposes one activation exactly (the dsh `activation.dispose()`):
    /// cancels and disposes the child session (local) or stops the run
    /// (external), removes the residency, releases its pool slot, and
    /// drops any caller result cell. Unknown ids are an idempotent no-op.
    ///
    /// # Errors
    ///
    /// Returns the aggregate dispose failure text after every boundary
    /// was attempted.
    ///
    /// # Panics
    ///
    /// Panics when the resident, caller-result, catalog-cache, pool, or
    /// per-child operation lock is poisoned.
    pub fn dispose_activation(&self, child_id: &str) -> Result<(), SubagentError> {
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex.lock().expect("child lock");
        let activation = {
            let resident = self.resident.lock().expect("resident lock");
            resident.get(child_id).cloned()
        };
        let mut failures = Vec::new();
        if let Some(activation) = activation {
            let end_result = if activation.settled {
                None
            } else {
                let mut result = self.capture_result(&activation);
                if matches!(&activation.resource, Resource::Local { .. })
                    && result.stop_reason == crate::domain::StopReason::Completed
                {
                    result.stop_reason = crate::domain::StopReason::Aborted;
                }
                Some(result)
            };
            match &activation.resource {
                Resource::Local { .. } => {
                    if !activation.settled {
                        let cause = serde_json::json!({ "kind": "parent" });
                        let _ = self.seams.agent_cancel(child_id, &cause, true);
                    }
                    if let Err(error) = self.seams.agent_dispose(child_id) {
                        failures.push(error);
                    }
                }
                Resource::External { run, .. } => {
                    (run.stop)(&serde_json::json!({ "kind": "parent" }));
                }
            }
            self.resident
                .lock()
                .expect("resident lock")
                .remove(child_id);
            activation.pool.release();
            self.release_unused_root_pools();
            if matches!(
                &activation.resource,
                Resource::Local {
                    structured: Some(_),
                    ..
                }
            ) && let Err(error) = self.seams.unregister_structured_tool(child_id)
            {
                failures.push(format!(
                    "structured tool unregister for {child_id}: {error}"
                ));
            }
            if let Some(result) = &end_result {
                self.emit_end(&activation, result);
            }
        }
        self.caller_results
            .lock()
            .expect("caller results lock")
            .remove(child_id);
        self.catalog_cache
            .lock()
            .expect("catalog cache lock")
            .remove(child_id);
        if failures.is_empty() {
            Ok(())
        } else {
            Err(SubagentError::new("DRAIN_FAILED", failures.join("; ")))
        }
    }

    /// Rolls back one activation whose start failed after materialization
    /// (dsh `rollbackUnpublished`): stops and disposes its handle, drops the
    /// residency and caller-result cell, and returns the pool slot. The
    /// caller already holds the per-child lock.
    fn rollback_unpublished(&self, activation: &Activation) {
        if matches!(
            &activation.resource,
            Resource::Local {
                structured: Some(_),
                ..
            }
        ) && let Err(error) = self.seams.unregister_structured_tool(&activation.child_id)
        {
            eprintln!(
                "fr: subagent: structured tool unregister for {} failed: {error}",
                activation.child_id
            );
        }
        match &activation.resource {
            Resource::Local { .. } => {
                let cause = serde_json::json!({ "kind": "parent" });
                let _ = self.seams.agent_cancel(&activation.child_id, &cause, true);
                if let Err(error) = self.seams.agent_dispose(&activation.child_id) {
                    eprintln!(
                        "fr: subagent: rollback dispose for {} failed: {error}",
                        activation.child_id
                    );
                }
            }
            Resource::External { run, .. } => {
                (run.stop)(&serde_json::json!({ "kind": "parent" }));
            }
        }
        self.resident
            .lock()
            .expect("resident lock")
            .remove(&activation.child_id);
        activation.pool.release();
        self.release_unused_root_pools();
        self.caller_results
            .lock()
            .expect("caller results lock")
            .remove(&activation.child_id);
        self.catalog_cache
            .lock()
            .expect("catalog cache lock")
            .remove(&activation.child_id);
    }

    /// The natural-settlement entry the status listener calls (dsh
    /// `watchLocalSettlement`'s settle decision): re-checks under the
    /// per-child lock, captures the result, delivers the notice, and
    /// releases the residency epoch.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's or the per-child operation lock
    /// is poisoned; a prior holder panicked mid-operation.
    pub fn settle_child(&self, child_id: &str) {
        let activation = {
            let resident = self.resident.lock().expect("resident lock");
            resident.get(child_id).cloned()
        };
        let Some(activation) = activation else {
            return;
        };
        if activation.settled {
            return;
        }
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex.lock().expect("child lock");
        // Re-read under the lock: a delivery may have re-armed the child.
        let activation = {
            let resident = self.resident.lock().expect("resident lock");
            let Some(current) = resident.get(child_id) else {
                return;
            };
            let local = matches!(current.resource, Resource::Local { .. });
            if current.settled
                || !current.owned_children.is_empty()
                || (local && self.seams.agent_status(child_id).unwrap_or("running") != "idle")
            {
                return;
            }
            let activation = current.clone();
            drop(resident);
            activation
        };
        self.finish_settlement(&activation);
    }

    /// Marks one activation settled and delivers the account (dsh
    /// `finishDisposal` + `notifySettlement` + `observer.settle`).
    fn finish_settlement(&self, activation: &Activation) {
        let result = self.capture_result(activation);
        let _ = self.seams.session_flush(&activation.child_id);
        // Delivery precedes the settled flag, in this thread's order: the
        // delivery's agent require enqueues the notice (the runner's
        // agent-status fence reads Running from that instant), so the
        // wait-for-children flag can only flip false after the fence is
        // armed — the runner can never settle between the flag and the
        // queued turn (the acp_delegate closing-message flake).
        if activation.delivery == DeliveryMode::Caller {
            let cell = self
                .caller_results
                .lock()
                .expect("caller results lock")
                .get(&activation.child_id)
                .cloned();
            if let Some(cell) = cell {
                *cell.lock().expect("caller result lock") = Some(result.clone());
            }
        } else if activation.announced {
            let _guard = DeliveryInFlight::new(self, activation.parent_id.clone());
            self.deliver_settlement(activation, &result);
        }
        {
            let mut resident = self.resident.lock().expect("resident lock");
            if let Some(current) = resident.get_mut(&activation.child_id) {
                current.settled = true;
            }
        }
        if activation.delivery != DeliveryMode::Caller {
            activation.pool.release();
            {
                let mut resident = self.resident.lock().expect("resident lock");
                resident.remove(&activation.child_id);
            }
            if matches!(
                &activation.resource,
                Resource::Local {
                    structured: Some(_),
                    ..
                }
            ) && let Err(error) = self.seams.unregister_structured_tool(&activation.child_id)
            {
                eprintln!(
                    "fr: subagent: structured tool unregister for {} failed: {error}",
                    activation.child_id
                );
            }
            self.release_unused_root_pools();
        }
        self.emit_end(activation, &result);
    }

    /// Emits the terminal subagent lifecycle edge for one activation.
    fn emit_end(&self, activation: &Activation, result: &crate::domain::SubagentResult) {
        let local = matches!(activation.resource, Resource::Local { .. });
        self.seams.emit_lifecycle(
            crate::wire::EVENT_END,
            &serde_json::json!({
                "runId": uuid::Uuid::new_v4().to_string(),
                "provider": activation.provider,
                "id": activation.child_id,
                "local": local,
                "parent": activation.parent_id,
                "stopReason": result.stop_reason.as_str(),
                "lastAssistantMessage": &result.output,
            }),
        );
    }

    /// Delivers the settlement notice to the durable direct parent (dsh
    /// `notifySettlement`): a queue turn for an idle parent, a steer at
    /// the nearest step for a running one.
    fn deliver_settlement(&self, activation: &Activation, result: &crate::domain::SubagentResult) {
        let parent_live = self
            .seams
            .agent_live(&activation.parent_id)
            .unwrap_or(false);
        if !parent_live {
            return;
        }
        let summary =
            crate::domain::settlement_summary(&activation.child_id, result.stop_reason, true);
        let blocks = crate::domain::settlement_notice_blocks(&activation.child_id, result, true);
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": blocks,
            "source": crate::domain::settlement_source(&summary, &activation.child_id),
        });
        let status = self
            .seams
            .agent_status(&activation.parent_id)
            .unwrap_or("idle");
        let delivered = if status == "idle" {
            self.seams.agent_followup(&activation.parent_id, &message)
        } else {
            self.seams.agent_steer(&activation.parent_id, &message)
        };
        if delivered.is_err() {
            // The fallback injection is best-effort (dsh
            // `notifySettlement` catches and logs the delivery
            // failure; the settlement account is already durable).
            let _ = self.seams.agent_inject(&activation.parent_id, &message);
        }
    }

    /// Captures the local run result from the child log suffix (dsh
    /// `captureLocalResult`): the final assistant output, the epoch stop
    /// reason, and the committed structured value.
    fn capture_result(&self, activation: &Activation) -> crate::domain::SubagentResult {
        let (output_start, structured, failed) = match &activation.resource {
            Resource::Local {
                output_start,
                structured,
                failed,
            } => (output_start, structured, failed),
            Resource::External { run, .. } => {
                return run
                    .result
                    .lock()
                    .expect("external result lock")
                    .clone()
                    .unwrap_or_else(|| crate::domain::SubagentResult {
                        output: Vec::new(),
                        structured: None,
                        stop_reason: crate::domain::StopReason::Error,
                        diagnostic: Some("external subagent settled without a result".to_owned()),
                    });
            }
        };
        let observation = self
            .seams
            .session_read(&activation.child_id)
            .unwrap_or_else(|_| Observation {
                source: "empty".to_owned(),
                header: serde_json::Value::Null,
                inherited_event_count: 0,
                total: 0,
                revision: None,
                events: Vec::new(),
            });
        let suffix_start = usize::try_from(*output_start).unwrap_or(0);
        let suffix: Vec<serde_json::Value> = observation
            .events
            .iter()
            .skip(suffix_start)
            .cloned()
            .collect();
        let output = crate::assistant_output::final_assistant_output(&suffix).unwrap_or_default();
        let stop_reason = if *failed {
            crate::domain::StopReason::Error
        } else {
            epoch_stop_reason(&suffix)
        };
        let structured_value = structured
            .as_ref()
            .and_then(|runtime| runtime.lock().expect("structured lock").captured().cloned());
        match (structured.as_ref(), structured_value) {
            (Some(_), Some(value)) => crate::domain::SubagentResult {
                output,
                stop_reason,
                structured: Some(value),
                diagnostic: None,
            },
            (Some(_), None) if stop_reason == crate::domain::StopReason::Completed => {
                crate::domain::SubagentResult {
                    output,
                    stop_reason: crate::domain::StopReason::Error,
                    structured: None,
                    diagnostic: None,
                }
            }
            _ => crate::domain::SubagentResult {
                output,
                stop_reason,
                structured: None,
                diagnostic: None,
            },
        }
    }

    /// Observes one authoritative tool result for the scoped
    /// structured-output runtime (dsh `attachStructuredRuntime`'s
    /// `tools/result` listener arm): the staged entry commits on the
    /// structured tool's own success, and a nested capture waits for its
    /// enclosing transport's result.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's or the scoped runtime's lock is
    /// poisoned; a prior holder panicked mid-operation.
    pub fn observe_tool_result(
        &self,
        agent_id: &str,
        tool_name: &str,
        execution: &str,
        parent_execution: Option<&str>,
        is_error: bool,
    ) {
        let runtime = {
            let resident = self.resident.lock().expect("resident lock");
            let Some(activation) = resident.get(agent_id) else {
                return;
            };
            let Resource::Local {
                structured: Some(runtime),
                ..
            } = &activation.resource
            else {
                return;
            };
            let runtime = Arc::clone(runtime);
            drop(resident);
            runtime
        };
        runtime.lock().expect("structured lock").observe_result(
            tool_name,
            execution,
            parent_execution,
            is_error,
        );
    }

    /// Marks one live failure at the driver's error boundary (dsh
    /// `observeLocalFailure`): a later committed turn ending clears it.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn observe_error(&self, session_id: &str) {
        let mut resident = self.resident.lock().expect("resident lock");
        if let Some(activation) = resident.get_mut(session_id)
            && let Resource::Local { failed, .. } = &mut activation.resource
        {
            *failed = true;
        }
    }

    /// Clears the failure marker when a later terminal event commits
    /// (dsh `session/event` turn/end listener arm).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn observe_turn_end(&self, session_id: &str) {
        let mut resident = self.resident.lock().expect("resident lock");
        if let Some(activation) = resident.get_mut(session_id)
            && let Resource::Local { failed, .. } = &mut activation.resource
        {
            *failed = false;
        }
    }

    /// Reads the direct-child catalog rows from the parent's durable
    /// log (dsh `listChildren`): the projection fold over the observed
    /// events, excluding fork-inherited facts.
    ///
    /// The fold is cached per session and advanced from the previously
    /// observed tail, so repeated polling reads only newly appended
    /// events. A truncated log (lower total), a changed session header or
    /// stored revision, a changed inherited boundary, or a non-contiguous
    /// tail falls back to a fresh read from zero; cold reads without a
    /// revision token (legacy peers) always refresh from zero.
    ///
    /// # Errors
    ///
    /// The observation refusal or the catalog row shape refusal.
    ///
    /// # Panics
    ///
    /// Panics when the catalog cache lock is poisoned; a prior holder
    /// panicked mid-listing.
    pub fn list_children(
        &self,
        parent_session_id: &str,
    ) -> Result<Vec<crate::catalog::CatalogEntry>, SubagentError> {
        let cached = self
            .catalog_cache
            .lock()
            .expect("catalog cache lock")
            .get(parent_session_id)
            .cloned();
        let previous_tail_error = cached
            .as_ref()
            .and_then(|entry| entry.last_tail_error.clone());
        let mut tail_start = cached.as_ref().map_or(0, |entry| entry.total);
        let mut tail_error: Option<String> = None;
        let (observation, state, inherited) = match cached {
            Some(entry) => match self.seams.observe_from(parent_session_id, entry.total) {
                Ok(observation) => {
                    let appended = u64::try_from(observation.events.len()).unwrap_or(u64::MAX);
                    if observation.total >= entry.total
                        && observation.inherited_event_count == entry.inherited_event_count
                        && observation.header == entry.header
                        && observation.revision == entry.revision
                        && (observation.source == "live" || observation.revision.is_some())
                        && observation.total - entry.total == appended
                    {
                        let mut state = entry.state;
                        for event in &observation.events {
                            state = crate::catalog::fold(
                                Some(state),
                                event,
                                entry.inherited_event_count,
                            );
                        }
                        (observation, state, entry.inherited_event_count)
                    } else {
                        tail_start = 0;
                        self.catalog_snapshot(parent_session_id)?
                    }
                }
                Err(error) => {
                    tail_error = Some(error.clone());
                    tail_start = 0;
                    self.catalog_snapshot(parent_session_id)
                        .map_err(|snapshot_error| {
                            SubagentError::new(
                                snapshot_error.code,
                                format!(
                                    "{} (tail observation failed: {error})",
                                    snapshot_error.message
                                ),
                            )
                        })?
                }
            },
            None => self.catalog_snapshot(parent_session_id)?,
        };
        let entries = crate::catalog::entries(Some(&state)).map_err(|detail| {
            SubagentError::new("SUBAGENT_CONTROL_PROJECTIONS_UNAVAILABLE", detail)
        })?;
        let total = observation.total;
        if let Some(error) = tail_error.as_deref()
            && previous_tail_error.as_deref() != Some(error)
        {
            eprintln!(
                "fr: subagent: catalog tail observation for \"{parent_session_id}\" failed: {error}; refreshing from zero"
            );
        }
        {
            let mut cache = self.catalog_cache.lock().expect("catalog cache lock");
            let replace = cache
                .get(parent_session_id)
                .is_none_or(|existing| tail_start == 0 || total >= existing.total);
            if replace {
                cache.insert(
                    parent_session_id.to_owned(),
                    CatalogCacheEntry {
                        inherited_event_count: inherited,
                        total,
                        header: observation.header,
                        revision: observation.revision,
                        state,
                        last_tail_error: tail_error,
                    },
                );
            }
        }
        Ok(entries)
    }

    /// Reads one session's full catalog projection from the event log
    /// start (the cache-miss and reset path).
    fn catalog_snapshot(
        &self,
        session_id: &str,
    ) -> Result<(Observation, Value, u64), SubagentError> {
        let observation = self
            .seams
            .observe_from(session_id, 0)
            .map_err(|detail| SubagentError::new("SUBAGENT_CONTROL_QUERY_UNAVAILABLE", detail))?;
        let inherited = observation.inherited_event_count;
        let mut state = serde_json::json!({ "inheritedEventCount": inherited });
        for event in &observation.events {
            state = crate::catalog::fold(Some(state), event, inherited);
        }
        Ok((observation, state, inherited))
    }

    /// Recursively lists reachable catalogs in stable pre-order (dsh
    /// `listDescendants`): external entries are leaves, unknown modes
    /// produce unsupported diagnostics, and unreadable catalogs stop
    /// only their branch.
    ///
    /// # Errors
    ///
    /// The root catalog observation refusal.
    pub fn list_descendants(
        &self,
        root_session_id: &str,
    ) -> Result<Vec<crate::control::Row>, SubagentError> {
        let mut rows = Vec::new();
        let mut visited = std::collections::BTreeSet::new();
        let mut stack: Vec<(crate::catalog::CatalogEntry, String, u64)> = self
            .list_children(root_session_id)?
            .into_iter()
            .rev()
            .map(|entry| (entry, root_session_id.to_owned(), 1))
            .collect();
        visited.insert(root_session_id.to_owned());
        while let Some((entry, parent_id, depth)) = stack.pop() {
            if visited.contains(&entry.id) {
                continue;
            }
            visited.insert(entry.id.clone());
            let children: Vec<crate::catalog::CatalogEntry> = if entry.mode == "external" {
                Vec::new()
            } else {
                match self.list_children(&entry.id) {
                    Ok(children) => children,
                    Err(error) => {
                        let reason: &'static str =
                            if error.code == "SUBAGENT_CONTROL_QUERY_UNAVAILABLE" {
                                "unavailable"
                            } else {
                                "corrupt"
                            };
                        rows.push(crate::control::Row::Diagnostic(
                            crate::control::DiagnosticRow {
                                id: entry.id.clone(),
                                reason,
                                parent: Some(parent_id),
                                depth: Some(depth),
                            },
                        ));
                        continue;
                    }
                }
            };
            if entry.mode == "unknown" {
                rows.push(crate::control::Row::Diagnostic(
                    crate::control::DiagnosticRow {
                        id: entry.id.clone(),
                        reason: "unsupported",
                        parent: Some(parent_id),
                        depth: Some(depth),
                    },
                ));
            } else {
                let status = if self.seams.agent_live(&entry.id).unwrap_or(false)
                    && self.seams.agent_status(&entry.id).unwrap_or("idle") == "running"
                {
                    "running"
                } else {
                    "inactive"
                };
                rows.extend(crate::control::project_child(
                    &entry,
                    status,
                    Some((&parent_id, depth)),
                ));
            }
            for child in children.into_iter().rev() {
                stack.push((child, entry.id.clone(), depth + 1));
            }
        }
        Ok(rows)
    }

    /// Delivers one message to a resident child or cold-resumes the
    /// persisted direct child (dsh `deliverFollowup` + `coldResume`).
    fn deliver_to_child(
        &self,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
    ) -> Result<String, SubagentError> {
        let activation = {
            let resident = self.resident.lock().expect("resident lock");
            resident.get(child_id).cloned()
        };
        match activation {
            Some(activation) => {
                if activation.parent_id != parent_id {
                    return Err(SubagentError::unauthorized(format!(
                        "subagent \"{child_id}\" belongs to another parent session"
                    )));
                }
                self.admit(&activation, parent_id, child_id, content, delivery, None)
            }
            None => self.cold_resume(parent_id, child_id, content, delivery),
        }
    }

    /// Cold-resumes one persisted direct child and submits the waiting
    /// turn (dsh `coldResume`): the descriptor supplies every
    /// reconstruction input; no provider is dispatched.
    ///
    /// # Errors
    ///
    /// The `NOT_RESUMABLE` or unauthorized refusal.
    fn cold_resume(
        &self,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
    ) -> Result<String, SubagentError> {
        let (observation, descriptor, agent_preset, route) =
            self.cold_resume_inputs(parent_id, child_id)?;
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex.lock().expect("child lock");
        // No availability assertion here: cold resume ADOPTS the persisted
        // child, whose log is observable by construction (dsh `coldResume`
        // re-checks admission, not identity availability; a live-driver
        // collision fails closed at the agent resume's registry guard
        // instead).
        let pool = self.reserve_slot(parent_id)?;
        let cwd = observation
            .header
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_default();
        let depth = observation
            .header
            .get("delegationDepth")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let activation = Activation {
            child_id: child_id.to_owned(),
            provider: descriptor.provider,
            parent_id: parent_id.to_owned(),
            ancestry: self.lineage_of(parent_id),
            pool,
            resource: Resource::Local {
                output_start: u64::try_from(observation.events.len()).unwrap_or(u64::MAX),
                structured: None,
                failed: false,
            },
            announced: false,
            settled: false,
            owned_children: std::collections::BTreeSet::new(),
            delivery: DeliveryMode::Parent,
        };
        self.seams
            .agent_resume(child_id, &route, None)
            .map_err(|detail| {
                SubagentError::new(
                    "NOT_RESUMABLE",
                    format!("subagent \"{child_id}\" is unavailable: {detail}"),
                )
            })?;
        let _ = (cwd, depth, agent_preset);
        self.resident
            .lock()
            .expect("resident lock")
            .insert(child_id.to_owned(), activation);
        // The admission rides the SAME per-child critical section (dsh
        // `deliverFollowup`'s single `locks.run` domain): the child lock
        // is not reentrant, so the under-lock admission arm is called
        // directly instead of the self-locking `admit` face.
        self.admit_under_lock(parent_id, child_id, content, delivery, None)
    }

    /// The cold-resume reconstruction inputs (dsh `coldResume`'s
    /// descriptor fold): the observation cut, the continuable
    /// descriptor, the independently-selected preset restoration, and
    /// the resolved route.
    ///
    /// # Errors
    ///
    /// The `NOT_RESUMABLE` or unauthorized refusal.
    fn cold_resume_inputs(
        &self,
        parent_id: &str,
        child_id: &str,
    ) -> Result<
        (
            Observation,
            crate::descriptor::ContinuableDescriptor,
            Option<String>,
            ChildRoute,
        ),
        SubagentError,
    > {
        let observation = self.seams.observe(child_id).map_err(|_detail| {
            SubagentError::new(
                "NOT_RESUMABLE",
                format!("subagent \"{child_id}\" is unavailable"),
            )
        })?;
        let header_parent = observation
            .header
            .get("parentSession")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        if header_parent.as_deref() != Some(parent_id) {
            return Err(SubagentError::unauthorized(format!(
                "subagent \"{child_id}\" belongs to another parent session"
            )));
        }
        let own_events: Vec<serde_json::Value> = observation
            .events
            .iter()
            .skip(usize::try_from(observation.inherited_event_count).unwrap_or(0))
            .cloned()
            .collect();
        let descriptor = crate::descriptor::fold(&own_events)
            .map_err(|detail| SubagentError::new("NOT_RESUMABLE", detail))?;
        let Some(crate::descriptor::FoldedDescriptor::Continuable(descriptor)) = descriptor else {
            return Err(SubagentError::new(
                "NOT_RESUMABLE",
                format!(
                    "subagent \"{child_id}\" has no supported continuation state and cannot be resumed; choose a different target"
                ),
            ));
        };
        // dsh `hasIndependentPresetSelection`: the own log is scanned in
        // order — a descriptor event first means the establishing
        // provider's composition stands, a preset-selection first means
        // an independent selection preceded it.
        let independently_selected = {
            let mut independent = false;
            for event in &own_events {
                let event_type = event.get("type").and_then(serde_json::Value::as_str);
                if event_type == Some(crate::wire::DESCRIPTOR_EVENT) {
                    break;
                }
                if event_type == Some(crate::wire::PRESET_SELECTED_EVENT) {
                    independent = true;
                    break;
                }
            }
            independent
        };
        let agent_preset = if independently_selected {
            let state = self
                .seams
                .projection_state(child_id, "agentPreset")
                .map_err(|_unavailable| {
                    SubagentError::new(
                        "NOT_RESUMABLE",
                        format!(
                            "subagent \"{child_id}\" has no agent preset projection for restoration"
                        ),
                    )
                })?;
            match state.and_then(|value| value.as_str().map(str::to_owned)) {
                Some(preset) => Some(preset),
                None => {
                    return Err(SubagentError::new(
                        "NOT_RESUMABLE",
                        format!(
                            "subagent \"{child_id}\" has no agent preset projection for restoration"
                        ),
                    ));
                }
            }
        } else {
            None
        };
        let route = ChildRoute {
            provider: descriptor.agent_provider.clone(),
            model: descriptor.agent_model.clone(),
            reasoning_effort: descriptor
                .agent_reasoning_effort
                .as_ref()
                .map(|effort| serde_json::json!(effort)),
            max_tokens: None,
        };
        Ok((observation, descriptor, agent_preset, route))
    }

    /// The resident admission path shared by delivery and cold resume
    /// (dsh `submitAdmitted` + `announce`): takes the per-child lock,
    /// then runs the under-lock admission arm.
    ///
    /// # Errors
    ///
    /// The closing, unauthorized, input-closed, or not-continuable
    /// refusal.
    fn admit(
        &self,
        activation: &Activation,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
        source: Option<&serde_json::Value>,
    ) -> Result<String, SubagentError> {
        let _ = activation;
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex.lock().expect("child lock");
        self.admit_under_lock(parent_id, child_id, content, delivery, source)
    }

    /// Admits one message across the final synchronous cutoff (dsh
    /// `submitAdmitted` + `deliver`): the structured input gate, the
    /// activation-kind gate, and the steer/followup fork. Callers either
    /// hold the per-child lock already (the cold-resume critical
    /// section) or enter through [`Manager::admit`].
    ///
    /// # Panics
    ///
    /// Panics when the per-child operation lock, the resident map's
    /// lock, or the scoped runtime's lock is poisoned; a prior holder
    /// panicked mid-operation.
    fn admit_under_lock(
        &self,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
        source: Option<&serde_json::Value>,
    ) -> Result<String, SubagentError> {
        let resident = self.resident.lock().expect("resident lock");
        let Some(current) = resident.get(child_id) else {
            return Err(SubagentError::new(
                "ACTIVATION_CLOSING",
                "subagent activation is being disposed; the message was not accepted",
            ));
        };
        if current.parent_id != parent_id {
            return Err(SubagentError::unauthorized(format!(
                "subagent \"{child_id}\" belongs to another parent session"
            )));
        }
        if let Resource::Local {
            structured: Some(runtime),
            ..
        } = &current.resource
            && !runtime.lock().expect("structured lock").accepts_input()
        {
            return Err(SubagentError::new(
                "INPUT_CLOSED",
                "subagent is submitting or has submitted its structured result; the message was not accepted",
            ));
        }
        if matches!(&current.resource, Resource::External { .. }) {
            return Err(SubagentError::new(
                "NOT_CONTINUABLE",
                format!("subagent \"{child_id}\" does not accept follow-up input"),
            ));
        }
        drop(resident);
        let blocks: Vec<serde_json::Value> = if source.is_some() {
            content.to_vec()
        } else {
            let (blocks, source_value) = crate::domain::agent_message_blocks(parent_id, content);
            let _ = source_value;
            blocks
        };
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": blocks,
            "source": source.cloned().unwrap_or_else(|| serde_json::json!({ "kind": "user" })),
        });
        match delivery {
            Delivery::Steer => self
                .seams
                .agent_steer(child_id, &message)
                .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?,
            Delivery::Queue => self
                .seams
                .agent_followup(child_id, &message)
                .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?,
        }
        let message_id = message
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if let Some(current) = self
            .resident
            .lock()
            .expect("resident lock")
            .get_mut(child_id)
        {
            current.announced = true;
        }
        self.seams.emit_lifecycle(
            crate::wire::EVENT_START,
            &serde_json::json!({
                "runId": uuid::Uuid::new_v4().to_string(),
                "provider": current_provider(self, child_id),
                "id": child_id,
                "local": true,
                "parent": parent_id,
            }),
        );
        Ok(message_id)
    }

    /// Delivers one resident continuable child's message to its live
    /// direct parent (dsh `sendToParent`).
    fn send_to_parent(
        &self,
        activation: &Activation,
        sender: &str,
        content: &[serde_json::Value],
    ) -> Result<String, SubagentError> {
        if !self
            .seams
            .agent_live(&activation.parent_id)
            .unwrap_or(false)
        {
            return Err(SubagentError::new(
                "PARENT_UNAVAILABLE",
                "direct parent is not live; the message was not delivered",
            ));
        }
        let (blocks, source) = crate::domain::agent_message_blocks(sender, content);
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": blocks,
            "source": source,
        });
        self.seams
            .agent_steer(&activation.parent_id, &message)
            .map_err(|_delivery| {
                SubagentError::new(
                    "PARENT_UNAVAILABLE",
                    "direct parent is not live; the message was not delivered",
                )
            })?;
        Ok(message
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    /// Applies the cancel signal (dsh `interrupt`'s tail: local children
    /// keep their inbox; external executions stop permanently).
    fn interrupt_activation(&self, activation: &Activation, kind: &serde_json::Value) {
        match &activation.resource {
            Resource::Local { .. } => {
                let _ = self.seams.agent_cancel(&activation.child_id, kind, true);
            }
            Resource::External { run, stopped } => {
                (run.stop)(kind);
                let _ = stopped;
            }
        }
    }

    /// The initial prompt delivery (dsh `submitMaterialized`): a fresh
    /// child always queues its first turn as a user message; a
    /// continuable child with the adjacent messaging tool receives the
    /// return guidance appended.
    fn submit_initial(
        &self,
        child_id: &str,
        parent_id: &str,
        prompt: &[serde_json::Value],
        inherits_parent_context: bool,
        caller_delivery: bool,
    ) -> Result<String, SubagentError> {
        let guided = if caller_delivery || inherits_parent_context {
            prompt.to_vec()
        } else {
            crate::domain::continuable_return_guidance(parent_id, prompt)
        };
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": guided,
            "source": { "kind": "user" },
        });
        // The creation edge precedes the initial input enqueue (the dsh
        // announce-then-submit order): the SDK entry derives
        // `subagent.started` from this edge, so a child's first session
        // event must never outrun it. A failed followup leaves the edge
        // emitted (the dsh created-then-failed-activation shape).
        self.seams.emit_lifecycle(
            crate::wire::EVENT_START,
            &serde_json::json!({
                "runId": uuid::Uuid::new_v4().to_string(),
                "provider": current_provider(self, child_id),
                "id": child_id,
                "local": true,
                "parent": parent_id,
            }),
        );
        self.seams
            .agent_followup(child_id, &message)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        if let Some(current) = self
            .resident
            .lock()
            .expect("resident lock")
            .get_mut(child_id)
        {
            current.announced = true;
        }
        Ok(message
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    /// Creates the child session, appends the creation-window events,
    /// and attaches the driver (dsh `materializeTracked`'s local arm).
    fn materialize_local(
        &self,
        _activation: &Activation,
        create: &ChildCreate,
        descriptor: &serde_json::Value,
        delegated: &crate::domain::DelegatedPolicyOverrides,
        agent_preset: Option<&str>,
    ) -> Result<(), SubagentError> {
        self.seams.agent_create(create).map_err(|detail| {
            SubagentError::new("NOT_RESUMABLE", format!("child create failed: {detail}"))
        })?;
        if let Some(preset) = agent_preset {
            let _ = self.seams.session_append(
                &create.session_id,
                crate::wire::PRESET_SELECTED_EVENT,
                &serde_json::json!({ "agentPreset": preset }),
            );
        }
        let _ = self.seams.session_append(
            &create.session_id,
            crate::wire::DESCRIPTOR_EVENT,
            descriptor,
        );
        for (event_type, data) in crate::domain::delegated_policy_events(delegated) {
            let _ = self
                .seams
                .session_append(&create.session_id, event_type, &data);
        }
        let _ = self
            .seams
            .working_directory_set(&create.session_id, &create.cwd);
        // The creation-window rows (header + preset + descriptor + policy)
        // must be on disk before `subagent/start` reaches consumers: a
        // root-realm TUI preview reads the child through the cold face, and
        // the persistence write buffer would otherwise hide the new session
        // for up to one batch window (`SESSION_QUERY_SESSION_NOT_FOUND`).
        self.seams
            .session_flush(&create.session_id)
            .map_err(|detail| {
                SubagentError::new(
                    "NOT_RESUMABLE",
                    format!("child materialization flush failed: {detail}"),
                )
            })?;
        Ok(())
    }

    /// Appends the durable direct-child fact to the parent log (dsh
    /// `establishCatalogChild`).
    fn establish_catalog(
        &self,
        parent_id: &str,
        child_id: &str,
        label: &str,
    ) -> Result<(), SubagentError> {
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis());
        let row =
            crate::catalog::local_row(child_id, u64::try_from(created_at).unwrap_or(0), label);
        self.seams
            .session_append(parent_id, crate::wire::CATALOG_EVENT, &row)
            .map_err(|detail| SubagentError::new("CATALOG_UNAVAILABLE", detail))
    }

    /// Rejects one child identity already owned by a live activation,
    /// agent, or session (dsh `assertChildIdAvailable`).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    fn assert_child_id_available(&self, child_id: &str) -> Result<(), SubagentError> {
        let resident_duplicate = self
            .resident
            .lock()
            .expect("resident lock")
            .contains_key(child_id);
        if resident_duplicate
            || self.seams.agent_live(child_id).unwrap_or(false)
            || self.seams.observe(child_id).is_ok()
        {
            return Err(SubagentError::duplicate_child(child_id));
        }
        Ok(())
    }

    /// Resolves the explicit or inherited directory (dsh
    /// `resolveDirectory`).
    fn resolve_directory(
        &self,
        parent_id: &str,
        requested: Option<&str>,
    ) -> Result<String, SubagentError> {
        match requested {
            Some(path) if std::path::Path::new(path).is_absolute() => Ok(path.to_owned()),
            Some(path) => {
                let base = self
                    .seams
                    .working_directory_ensure(parent_id)
                    .map_err(|detail| {
                        SubagentError::new("WORKING_DIRECTORY_UNAVAILABLE", detail)
                    })?;
                Ok(std::path::Path::new(&base)
                    .join(path)
                    .to_string_lossy()
                    .into_owned())
            }
            None => self
                .seams
                .working_directory_ensure(parent_id)
                .map_err(|detail| SubagentError::new("WORKING_DIRECTORY_UNAVAILABLE", detail)),
        }
    }

    /// Captures the delegation policy synchronously before the first
    /// await (dsh `captureDelegatedPolicyOverrides`).
    fn capture_delegated_policies(
        &self,
        parent_id: &str,
    ) -> crate::domain::DelegatedPolicyOverrides {
        // The dsh capture reads the parent's CURRENT preset identity and
        // its EXPLICIT sandbox override — never deployment defaults. The
        // parent's own log folds both exactly (the permission/preset and
        // sandbox/mode vocabulary the owners declare), so the capture
        // observes the durable facts without a projection-state coupling.
        let mut preset: Option<String> = None;
        let mut sandbox_mode: Option<String> = None;
        if let Ok(observation) = self.seams.observe(parent_id) {
            for event in &observation.events {
                let event_type = event.get("type").and_then(serde_json::Value::as_str);
                let data = event
                    .get("data")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                if event_type == Some("permission/preset") {
                    preset = data
                        .get("preset")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                } else if event_type == Some("sandbox/mode") {
                    sandbox_mode = data
                        .get("mode")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                }
            }
        }
        crate::domain::DelegatedPolicyOverrides {
            permission_preset: preset.filter(|name| name == "auto" || name == "danger-full-access"),
            sandbox_mode,
            approval_policy: self
                .seams
                .approval_available()
                .unwrap_or(false)
                .then_some("never"),
        }
    }

    /// The exact ancestry from one agent upward (dsh `liveLineage`):
    /// the durable parent chain, nearest first, each link live.
    fn lineage_of(&self, session_id: &str) -> Vec<String> {
        let mut lineage = vec![session_id.to_owned()];
        let mut current = session_id.to_owned();
        for _ in 0..64 {
            let Some(parent) = self.parent_of(&current).ok().flatten() else {
                break;
            };
            if lineage.contains(&parent) {
                break;
            }
            lineage.push(parent.clone());
            current = parent;
        }
        lineage
    }

    /// The durable direct parent of one live or stored session.
    fn parent_of(&self, session_id: &str) -> Result<Option<String>, String> {
        let observation = self.seams.observe(session_id)?;
        Ok(observation
            .header
            .get("parentSession")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned))
    }

    /// The parent's persisted delegation depth (dsh
    /// `delegationDepthOf` over the live header).
    fn parent_depth(&self, parent_id: &str) -> Result<u64, SubagentError> {
        let observation = self
            .seams
            .observe(parent_id)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        crate::depth::delegation_depth_of(
            observation
                .header
                .get("delegationDepth")
                .and_then(serde_json::Value::as_u64),
            None,
        )
        .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))
    }

    /// The parent's route as recorded by its latest request header
    /// (dsh `parentAgentOptionsForDelegation`).
    fn parent_route(&self, parent_id: &str) -> Result<ChildRoute, SubagentError> {
        let header = self
            .seams
            .request_header(parent_id)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        let Some(header) = header else {
            return Ok(ChildRoute::default());
        };
        let config = header
            .get("config")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        Ok(ChildRoute {
            provider: config
                .get("provider")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            model: config
                .get("model")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            reasoning_effort: config.get("reasoningEffort").cloned(),
            max_tokens: None,
        })
    }

    /// The capacity pool one child shares, with one slot reserved (dsh
    /// `rootPool` + `reserve`).
    ///
    /// The lookup and the reservation are one critical section: a root
    /// entry is reclaimed once its reservations drop to zero, so a slot
    /// reserved outside the map's lock could be swept between the lookup
    /// and the reservation.
    ///
    /// # Errors
    ///
    /// The verbatim activation-limit refusal at capacity.
    fn reserve_slot(&self, parent_id: &str) -> Result<Arc<ActivationPool>, SubagentError> {
        let resident_pool = {
            let resident = self.resident.lock().expect("resident lock");
            resident
                .values()
                .find(|activation| activation.child_id == parent_id)
                .map(|activation| Arc::clone(&activation.pool))
        };
        if let Some(pool) = resident_pool {
            pool.reserve(self.config.max_active)?;
            return Ok(pool);
        }
        // Children of a non-resident root share the root's pool while any
        // of them holds a reservation; the last settlement releases the
        // entry (the dsh `WeakMap` — a dead root retains nothing).
        let (pool, refusal) = {
            let mut roots = self.roots.lock().expect("roots lock");
            let pool = Arc::clone(roots.entry(parent_id.to_owned()).or_default());
            let refusal = pool.reserve(self.config.max_active);
            drop(roots);
            (pool, refusal)
        };
        refusal?;
        Ok(pool)
    }

    /// The number of retained root pools (the reclamation probe).
    ///
    /// # Panics
    ///
    /// Panics when the roots lock is poisoned (a prior holder panicked).
    #[must_use]
    pub fn retained_root_count(&self) -> usize {
        self.roots.lock().expect("roots lock").len()
    }

    /// Drops every retained root pool that no live activation shares.
    ///
    /// A pool is retained exactly while it carries reservations or a
    /// resident child points at it, which is the fr carrier for the dsh
    /// `rootPools` `WeakMap`: the entry dies with the last root child
    /// instead of accumulating one pool per top-level session id.
    fn release_unused_root_pools(&self) {
        let shared: Vec<Arc<ActivationPool>> = {
            let resident = self.resident.lock().expect("resident lock");
            resident
                .values()
                .map(|activation| Arc::clone(&activation.pool))
                .collect()
        };
        let mut roots = self.roots.lock().expect("roots lock");
        roots.retain(|_, pool| {
            pool.live_slots() > 0 || shared.iter().any(|candidate| Arc::ptr_eq(candidate, pool))
        });
    }

    /// Rejects the first requested capability the provider lacks (dsh
    /// `assertCapabilities`).
    ///
    /// # Errors
    ///
    /// The verbatim unsupported-capability refusal.
    fn assert_capabilities(
        provider: &Provider,
        request: &StartRequest,
    ) -> Result<(), SubagentError> {
        if request.agent_preset.is_some()
            && (!provider.capabilities.agent_preset || provider.inherits_parent_context)
        {
            return Err(SubagentError::new(
                "UNSUPPORTED_CAPABILITY",
                format!(
                    "subagent provider \"{}\" does not support independent agent preset selection",
                    provider.name
                ),
            ));
        }
        let needs: [(bool, bool, &'static str); 3] = [
            (
                request.route.provider.is_some()
                    || request.route.model.is_some()
                    || request.route.reasoning_effort.is_some()
                    || request.route.max_tokens.is_some(),
                provider.capabilities.agent_options,
                "agentOptions",
            ),
            (
                request.output_schema.is_some(),
                provider.capabilities.output_schema,
                "outputSchema",
            ),
            (
                request.max_depth.is_some(),
                provider.capabilities.depth_limit,
                "depthLimit",
            ),
        ];
        for (needed, offered, capability) in needs {
            if needed && !offered {
                return Err(SubagentError::new(
                    "UNSUPPORTED_CAPABILITY",
                    format!(
                        "subagent provider \"{}\" does not support the \"{capability}\" capability",
                        provider.name
                    ),
                ));
            }
        }
        Ok(())
    }
}

impl Provider {
    /// One external provider registration (dsh `SubagentProvider` with
    /// `start` only; the M3 ACP bridge registers through this face).
    #[must_use]
    pub fn external(
        name: impl Into<String>,
        capabilities: Capabilities,
        inherits_parent_context: bool,
        start: StartFn,
    ) -> Self {
        Self {
            name: name.into(),
            capabilities,
            inherits_parent_context,
            kind: ProviderKind::External { start },
        }
    }

    /// External providers may advertise a static route default (dsh
    /// `agentRouteDefaults`); the in-process providers omit it.
    #[must_use]
    pub const fn agent_route_defaults(&self) -> Option<()> {
        None
    }
}

/// Whether an external run result is already terminal (the join probe's
/// external arm).
fn is_terminal(run: &ExternalRun) -> bool {
    run.result.lock().expect("external result lock").is_some()
}

/// The resident provider name for the lifecycle edge.
fn current_provider(manager: &Manager, child_id: &str) -> String {
    manager
        .resident
        .lock()
        .expect("resident lock")
        .get(child_id)
        .map_or_else(
            || "spawn".to_owned(),
            |activation| activation.provider.clone(),
        )
}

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
    /// The accepted initial inbox message id (local children only).
    pub message_id: Option<String>,
}

/// The interrupt authority (dsh `SubagentInterruptAuthority`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptAuthority {
    /// The durable direct-parent address a human client presented.
    User {
        /// The claiming parent session id.
        parent_session_id: String,
    },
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
            Self::User { .. } => serde_json::json!({ "kind": "user" }),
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

impl std::fmt::Debug for Manager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Manager")
            .field("config", &self.config)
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
