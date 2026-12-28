//! The `'session-projections'` service face over the dougong dynamic
//! channel (Q105′A seam; Q110′A′ folding ownership).
//!
//! Decision 51: the registry activation split out of fr-session so fold
//! calls never originate from the persistence activation's held lane
//! lock — the ring-family termination.
//!
//! Every behavioral face of REQ-FR-SESSION-23 is kept (the six methods'
//! semantics and wire shapes are unchanged; the session spec's scenarios
//! keep pinning them). The selectors stay in the 1000+ band (the
//! shared-artifact era numbering is wire-stable). The cold-read leg
//! routes through the `session-persistence` read face (the Q1A ruling:
//! single root-config source, no direct disk reads, no second vocabulary
//! aggregate). The outbound fold call rides the runtime grant each
//! registrant issued at its setup (D31); the artifact's inject list names
//! only the persistence read face, because a static inject cannot name
//! future registrants.
//!
//! Register refusals reuse the dsh session-projection texts verbatim
//! (the `JSON.stringify` quoted-key forms); refs counting mirrors the
//! dsh sharing rule — a matching-version re-register increments the
//! count. The dispose leg rides the ABI v8 `watch` delivery: every
//! registration records its inbound caller activation, and the kernel
//! delivers `RELEASE_BY_OWNER {owner}` at that activation's teardown
//! (including a failed setup's effect rollback).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

/// The provided-service name consumers inject (the dsh domain service
/// name; cross-plugin constants live in the fr-wire table and the tests
/// below pin equality with it).
pub const SERVICE_NAME: &str = "session-projections";

/// Method selector: register one projection unit.
pub const METHOD_REGISTER: u32 = 1000;
/// Method selector: read one unit's state through the relay.
pub const METHOD_STATE_OF: u32 = 1001;
/// The push-mode state update (the 3A ruling: a registrant that
/// self-holds its fold state pushes it here).
///
/// State-of answers the pushed state without any fold relay. The
/// selector sits at 1004 because the persistence band owns 1002-1003 on
/// this shared artifact (the fr-wire table carries the same judgment).
pub const METHOD_UPDATE: u32 = 1004;
/// Method selector: checkpoint every registered unit for one session
/// (`{id}` → `{rows: {key: {ver, seq, val}}}`).
///
/// Push units answer their per-session cell; fold units materialize
/// through the fold endpoint when no cell exists. The selector sits past
/// the persistence band's ensure arm (1005).
pub const METHOD_CHECKPOINT: u32 = 1006;
/// Method selector: seed and advance cells from stored checkpoint rows
/// (`{id, rows, header, inheritedEventCount, events}` →
/// `{rows, asOfSeq}`).
///
/// Push units stay at the row watermark; their registrant owns the tail
/// replay (REQ-FR-SESSION-23).
pub const METHOD_HYDRATE: u32 = 1007;
/// Method selector: view stored checkpoint rows as one version-filtered
/// block (`{rows, keys?}` → `{values, asOfSeq}`).
pub const METHOD_VIEW: u32 = 1008;
/// Release every projection registration owned by one activation
/// (`{owner}`; the ABI v8 `watch` delivery target).
pub const METHOD_RELEASE_BY_OWNER: u32 = 1009;
/// Drop every cached cell for one deleted session
/// (`{id}` → `{invalidated: bool}`).
pub const METHOD_INVALIDATE: u32 = 1010;

/// One registration's pure folding endpoint on the registrant's service
/// (full log to state; no outbound requires inside).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FoldEndpoint {
    /// The registrant's provided-service name.
    pub service: String,
    /// The folding method selector.
    pub method: u32,
}

/// One registration's client-view endpoint on the registrant's service
/// (fold state to wire value; no outbound requires inside — the dsh
/// `ProjectionDefinition.wire.view` executed on the owner side).
///
/// A unit registered without one is host-only: dsh's `snapshot()`,
/// `cachedSnapshot()` and change feed all skip a viewless unit outright,
/// so every delivery edge here skips it too. The endpoint exists because
/// a central crop table cannot reproduce views that need owner-local
/// facts — the `permissions` unit derives its preset name from the
/// plugin's preset table plus the live sandbox/approval configuration.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewEndpoint {
    /// The registrant's provided-service name.
    pub service: String,
    /// The view method selector.
    pub method: u32,
}

/// The cold-read log one relay pass hands the fold endpoint.
///
/// The session header, the inherited prefix length, and the full typed
/// event list — the wire form of dsh's `init(header,
/// inheritedEventCount)` plus the `apply` event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColdLog {
    /// The logical session header.
    pub header: Value,
    /// The exact inherited prefix length.
    pub inherited_event_count: u64,
    /// The preserved events in log order.
    pub events: Vec<Value>,
}

/// The read-source seam: cold-reads one session's stored log.
///
/// Decision 51 Q1A: routed through the `session-persistence` persisted
/// cold-read face, so the relay keeps no vocabulary aggregate and never
/// reads disk directly.
pub trait ColdLogRead: Send + Sync {
    /// Reads the stored log, or `None` when no log exists for the id.
    ///
    /// # Errors
    ///
    /// Returns the persistence-layer refusal text.
    fn cold_read(&self, id: &str) -> Result<Option<ColdLog>, String>;

    /// Reads the log tail starting at the inclusive sequence `from_seq`
    /// when the read source can range-read. The default falls back to the
    /// full log so read-only seams keep working unchanged.
    ///
    /// # Errors
    ///
    /// Returns the persistence-layer refusal text.
    fn cold_read_from(&self, id: &str, from_seq: i64) -> Result<Option<ColdLog>, String> {
        let _ = from_seq;
        self.cold_read(id)
    }
}

/// The per-registration event filters a fold call may apply.
pub struct FoldFilter<'a> {
    /// Event kinds the unit consumes; `None` keeps every kind.
    pub event_types: Option<&'a [String]>,
    /// Per-event data keys kept before encoding; `None` keeps the data object.
    pub data_fields: Option<&'a std::collections::BTreeMap<String, Vec<String>>>,
    /// Drops assistant settlement stream blobs when the usage bucket is present.
    pub compact_stream: bool,
}

impl std::fmt::Debug for FoldFilter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FoldFilter")
            .field("event_types", &self.event_types)
            .field("data_fields", &self.data_fields)
            .field("compact_stream", &self.compact_stream)
            .finish()
    }
}

/// The fold-call seam: invokes one registrant's pure folding endpoint.
pub trait FoldCaller: Send + Sync {
    /// Calls the endpoint with the log window (events after `fromSeq` when
    /// seeded) and returns its state value.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal text.
    fn call_fold(
        &self,
        endpoint: &FoldEndpoint,
        log: &ColdLog,
        seed: Option<&Value>,
        from_seq: Option<i64>,
    ) -> Result<Value, String>;

    /// Calls the endpoint with the registered event-type/data filters applied
    /// (the default ignores the filters and preserves all callers).
    /// The filtered face lets a unit skip event kinds it cannot consume and
    /// drops bulky data fields no unit reads, avoiding repeated MiB-scale JSON
    /// encoding on checkpoint flushes.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal text.
    fn call_fold_filtered(
        &self,
        endpoint: &FoldEndpoint,
        log: &ColdLog,
        seed: Option<&Value>,
        from_seq: Option<i64>,
        filter: FoldFilter<'_>,
    ) -> Result<Value, String> {
        let _ = (
            filter.event_types,
            filter.data_fields,
            filter.compact_stream,
        );
        self.call_fold(endpoint, log, seed, from_seq)
    }
}

/// The view-call seam: invokes one registrant's pure client-view endpoint.
///
/// Returns `None` when the registrant's endpoint declines to view — the
/// dsh `wire.viewSchema.parse(view(state))` throw arm, where a damaged
/// state has no valid wire value and the delivery edge omits the key
/// rather than publishing a value the browser schema would reject.
pub trait ViewCaller: Send + Sync {
    /// Applies the endpoint's client view to one host-fold state value.
    ///
    /// # Errors
    ///
    /// Returns the transport or decode refusal text.
    fn call_view(&self, endpoint: &ViewEndpoint, state: &Value) -> Result<Option<Value>, String>;
}

/// One pushed cell for one (session, unit) pair: the registrant-held
/// state and the highest event seq it has folded.
#[derive(Debug, Clone, PartialEq)]
struct Cell {
    state: Value,
    observed_seq: i64,
    /// The wire value this cell last DELIVERED (the change-gate comparison
    /// value, dsh's `views[1]`). `None` until the unit first serves one.
    delivered: Option<Value>,
    /// Set when the unit's transition threw: the cell stays at the accepted
    /// prefix and folds no later event.
    failure: Option<String>,
}

/// One registered unit: the fold endpoint (relay mode) or the pushed
/// cells (push mode, the 3A ruling), the client-view endpoint (absent for
/// a host-only unit), plus the sharing count.
#[derive(Debug)]
struct Registration {
    state_version: u64,
    fold: Option<FoldEndpoint>,
    view: Option<ViewEndpoint>,
    /// Optional event-type allowlist for the fold endpoint (a unit that only
    /// folds a handful of event types must not cross the wire with a huge
    /// unrelated assistant/tool event). `None` preserves the all-events face.
    event_types: Option<Vec<String>>,
    /// Optional per-event-type `data` field allowlist; listed events keep only
    /// these data keys (their top-level envelope is preserved). `None` keeps
    /// the full data object.
    data_fields: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// Drop the assistant message's compact `stream` when the settlement's
    /// own `usage` bucket is present (the stream's last usage chunk is only a
    /// fallback; folds that do not read text need never receive it).
    compact_stream: bool,
    refs: u64,
}

/// The owner probe: the inbound caller's activation id and liveness
/// (the ABI v8 `watch` registration/release face).
pub trait OwnerProbe: Send + Sync + std::fmt::Debug {
    /// The inbound call's caller activation id, when one exists.
    fn caller_activation(&self) -> Option<u64>;
    /// Whether one activation id is live (the orphaned-teardown prune).
    fn activation_alive(&self, id: u64) -> bool;
}

/// The change sink: one bus publication per accepted projection value change.
///
/// The dsh `sessionProjections.onChanged` broadcast; W2-c2's `control` stream
/// consumes it. The shell attaches the real `emit`; a test attaches a recorder.
pub trait ChangeSink: Send + Sync + std::fmt::Debug {
    /// Publishes one change notification (`{sessionId, key, value, seq}`).
    ///
    /// The event is a notification, never authority: a listener re-reads the
    /// cell through the read faces. A failure is swallowed by the caller — the
    /// published cell stays authoritative, so a lost notification cannot retract
    /// it.
    fn publish(&self, change: &ProjectionChange);
}

/// One validated update entry: key, state, view, stored seq, state version.
type ParsedUpdate = (String, Value, Option<Value>, i64, u64);

/// One changed client-visible unit in a [`ProjectionChange`] frame.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProjectionChangeEntry {
    /// The registered unit key.
    pub key: String,
    /// The schema-validated client view.
    pub val: Value,
}

/// One accepted projection change frame (the dsh `onEventChanged` payload).
///
/// One frame per driven event, carrying every client-visible unit whose view
/// changed, tagged with the log watermark the values reflect through.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectionChange {
    /// The session whose projections changed.
    pub session_id: String,
    /// The log watermark the values reflect through.
    pub seq: i64,
    /// One entry per changed client-visible unit, in registration order.
    pub changes: Vec<ProjectionChangeEntry>,
}

/// The State Map mirror: the projection registry mirrors each pushed state
/// into `session-data` so the persisted cache checkpoints it with the
/// kernel states.
pub trait StateMirror: Send + Sync + std::fmt::Debug {
    /// Mirrors one pushed state into the State Map.
    fn update_state(&self, id: &str, key: &str, state: &Value, seq: i64, state_version: u64);
    /// Drops the State Map cells for one deleted session.
    fn invalidate(&self, id: &str);
}

/// The `'session-projections'` service over one registry and the two
/// seams (REQ-FR-SESSION-23: per-session cells with observed seqs).
pub struct Projections {
    registrations: HashMap<String, Registration>,
    /// Pushed cells keyed by session id, then unit key.
    cells: HashMap<String, HashMap<String, Cell>>,
    read: Arc<dyn ColdLogRead>,
    fold: Arc<dyn FoldCaller>,
    /// The client-view caller; an unattached service declines every view
    /// (no delivery edge exists without a vtable, so an attached one is
    /// the only real shape).
    view: Option<Arc<dyn ViewCaller>>,
    /// Owner-keyed registrations (the `watch` release face); an
    /// unattached service records none.
    owners: HashMap<u64, Vec<String>>,
    probe: Option<Arc<dyn OwnerProbe>>,
    /// The change sink (W2-c2): an unattached service emits nothing.
    changes: Option<Arc<dyn ChangeSink>>,
    /// The State Map mirror: an unattached service mirrors nothing.
    mirror: Option<Arc<dyn StateMirror>>,
}

impl std::fmt::Debug for Projections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Projections")
            .field("registrations", &self.registrations)
            .field("sessions", &self.cells.len())
            .finish_non_exhaustive()
    }
}

impl Projections {
    /// Assembles the service over its read source and fold caller.
    #[must_use]
    pub fn new(read: Arc<dyn ColdLogRead>, fold: Arc<dyn FoldCaller>) -> Self {
        Self {
            registrations: HashMap::new(),
            cells: HashMap::new(),
            read,
            fold,
            view: None,
            owners: HashMap::new(),
            probe: None,
            changes: None,
            mirror: None,
        }
    }

    /// Attaches the client-view caller (the shell's copied vtable).
    pub fn attach_view_caller(&mut self, view: Arc<dyn ViewCaller>) {
        self.view = Some(view);
    }

    /// Attaches the owner probe (the shell's copied vtable).
    pub fn attach_owner_probe(&mut self, probe: Arc<dyn OwnerProbe>) {
        self.probe = Some(probe);
    }

    /// Attaches the change sink (the shell's bus `emit`).
    pub fn attach_change_sink(&mut self, sink: Arc<dyn ChangeSink>) {
        self.changes = Some(sink);
    }

    /// Attaches the State Map mirror (the shell's `session-data` require).
    pub fn attach_state_mirror(&mut self, mirror: Arc<dyn StateMirror>) {
        self.mirror = Some(mirror);
    }

    /// Serves one method invocation.
    ///
    /// # Errors
    ///
    /// Returns the failure text the host surfaces as `STATUS_FAILED`.
    pub fn serve(&mut self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        match method {
            METHOD_REGISTER => self.serve_register(payload),
            METHOD_STATE_OF => self.serve_state_of(payload),
            METHOD_UPDATE => self.serve_update(payload),
            METHOD_CHECKPOINT => self.serve_checkpoint(payload),
            METHOD_HYDRATE => self.serve_hydrate(payload),
            METHOD_VIEW => self.serve_view(payload),
            METHOD_RELEASE_BY_OWNER => self.serve_release(payload),
            METHOD_INVALIDATE => self.serve_invalidate(payload),
            other => Err(format!("unknown session-projections method {other}")),
        }
    }

    /// The invalidate face: drops every cached cell for a deleted session.
    fn serve_invalidate(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("invalidate payload must be JSON: {error}"))?;
        let id = word(&request, "id")?;
        let invalidated = self.cells.remove(&id).is_some();
        if let Some(mirror) = &self.mirror {
            mirror.invalidate(&id);
        }
        Ok(
            serde_json::to_vec(&serde_json::json!({ "invalidated": invalidated }))
                .unwrap_or_default(),
        )
    }

    /// The register face: validates the unit, then inserts or counts it.
    fn serve_register(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("register payload must be JSON: {error}"))?;
        let key = word(&request, "key")?;
        let raw_version = request.get("stateVersion").cloned().unwrap_or(Value::Null);
        let state_version = parse_state_version(&key, &raw_version)?;
        // The fold endpoint is optional since the 3A push ruling: a
        // registrant that self-holds its state registers without one
        // and pushes updates through `update`.
        let fold: Option<FoldEndpoint> = request
            .get("fold")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("register fold endpoint decode: {error}"))?;
        // The view endpoint is likewise optional, and its absence is a
        // declaration: a host-only unit that no delivery edge serves (the
        // dsh `ProjectionDefinition.wire` absent arm).
        let view: Option<ViewEndpoint> = request
            .get("view")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("register view endpoint decode: {error}"))?;
        let event_types: Option<Vec<String>> = request
            .get("eventTypes")
            .filter(|value| !value.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("register eventTypes decode: {error}"))?;
        let data_fields: Option<std::collections::BTreeMap<String, Vec<String>>> = request
            .get("dataFields")
            .filter(|value| !value.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("register dataFields decode: {error}"))?;
        let compact_stream = match request.get("compactStream") {
            None | Some(Value::Null) => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| "register compactStream must be a boolean".to_owned())?,
        };
        match self.registrations.entry(key.clone()) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let existing = entry.get_mut();
                if existing.state_version != state_version {
                    return Err(format!(
                        "session projection key {} is already registered at stateVersion {}; refusing to share it with stateVersion {}",
                        quote(&key),
                        existing.state_version,
                        state_version
                    ));
                }
                // A shared key must agree on its client visibility: one
                // registrant declaring a wire view while another hides the
                // unit would make the delivered shape depend on activation
                // order.
                if existing.view != view {
                    return Err(format!(
                        "session projection key {} is already registered {} a view endpoint; refusing to share it with a registrant that declares {}",
                        quote(&key),
                        if existing.view.is_some() {
                            "with"
                        } else {
                            "without"
                        },
                        if view.is_some() { "one" } else { "none" }
                    ));
                }
                existing.refs += 1;
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(Registration {
                    state_version,
                    fold,
                    view,
                    event_types,
                    data_fields,
                    compact_stream,
                    refs: 1,
                });
            }
        }
        if let Some(owner) = self
            .probe
            .as_ref()
            .and_then(|probe| probe.caller_activation())
        {
            self.owners.entry(owner).or_default().push(key);
        }
        self.prune_dead_owners();
        Ok(serde_json::to_vec(&Value::Null).unwrap_or_default())
    }

    /// Releases every registration recorded for one owner; an unknown
    /// owner is a no-op (the kernel delivery is idempotent).
    fn serve_release(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("release payload must be JSON: {error}"))?;
        let owner = request
            .get("owner")
            .and_then(Value::as_u64)
            .ok_or_else(|| "release payload requires an owner".to_owned())?;
        let keys = self.owners.remove(&owner).unwrap_or_default();
        for key in keys {
            self.release_reference(&key);
        }
        self.prune_dead_owners();
        Ok(serde_json::to_vec(&Value::Null).unwrap_or_default())
    }

    /// Drops one registration reference; the unit and its cells go when
    /// the last owner withdraws.
    fn release_reference(&mut self, key: &str) {
        let Some(entry) = self.registrations.get_mut(key) else {
            return;
        };
        entry.refs = entry.refs.saturating_sub(1);
        if entry.refs > 0 {
            return;
        }
        self.registrations.remove(key);
        for cells in self.cells.values_mut() {
            cells.remove(key);
        }
    }

    /// Drops owner entries whose activation is gone (an orphaned
    /// teardown past the kernel's cleanup budget) and their references.
    fn prune_dead_owners(&mut self) {
        let Some(probe) = self.probe.as_ref() else {
            return;
        };
        let dead: Vec<u64> = self
            .owners
            .keys()
            .copied()
            .filter(|owner| !probe.activation_alive(*owner))
            .collect();
        for owner in dead {
            let keys = self.owners.remove(&owner).unwrap_or_default();
            for key in keys {
                self.release_reference(&key);
            }
        }
    }

    /// The push-mode update face (the 3A ruling, per-session since
    /// REQ-FR-SESSION-23): stores the registrant-held cell(s) for one
    /// session and publishes one change frame per driven event.
    ///
    /// Accepts the legacy single-key form `{id, key, state, view, seq}` and
    /// the batch form `{id, seq, changes: [{key, state, view, seq?}]}`. One
    /// frame carries every client-visible unit whose view changed, tagged
    /// with the log watermark the values reflect through.
    fn serve_update(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("update payload must be JSON: {error}"))?;
        let id = word(&request, "id")?;
        let frame_seq = request.get("seq").and_then(Value::as_i64).unwrap_or(-1);
        let batch = request.get("changes").and_then(Value::as_array).is_some();
        let parsed = self.parse_update_entries(&id, &request, frame_seq, batch)?;
        // Store the cells, mirror them, and publish one frame.
        let mut published: Vec<ProjectionChangeEntry> = Vec::new();
        let mut watermark = frame_seq;
        for (key, state, view, stored_seq, state_version) in parsed {
            let prior = self
                .cells
                .get(&id)
                .and_then(|cells| cells.get(&key))
                .and_then(|cell| cell.delivered.clone());
            let changed = match (view.as_ref(), &prior) {
                (Some(current), Some(previous)) => previous != current,
                (Some(_), None) => true,
                (None, _) => false,
            };
            self.cells.entry(id.clone()).or_default().insert(
                key.clone(),
                Cell {
                    state: state.clone(),
                    observed_seq: stored_seq,
                    delivered: view.clone(),
                    failure: None,
                },
            );
            if let Some(mirror) = &self.mirror {
                mirror.update_state(&id, &key, &state, stored_seq, state_version);
            }
            watermark = watermark.max(stored_seq);
            if changed && let Some(view) = view {
                published.push(ProjectionChangeEntry { key, val: view });
            }
        }
        if !published.is_empty()
            && let Some(sink) = &self.changes
        {
            sink.publish(&ProjectionChange {
                session_id: id,
                seq: watermark,
                changes: published,
            });
        }
        Ok(serde_json::to_vec(&Value::Null).unwrap_or_default())
    }

    /// Validates every update entry before any cell mutates: a batch skips
    /// unregistered or stale keys (containment), while the legacy single-key
    /// form refuses them.
    fn parse_update_entries(
        &self,
        id: &str,
        request: &Value,
        frame_seq: i64,
        batch: bool,
    ) -> Result<Vec<ParsedUpdate>, String> {
        let entries: Vec<Value> = request
            .get("changes")
            .and_then(Value::as_array)
            .map_or_else(|| vec![request.clone()], Clone::clone);
        let mut parsed = Vec::with_capacity(entries.len());
        for entry in entries {
            let key = word(&entry, "key")?;
            let state = entry
                .get("state")
                .cloned()
                .ok_or_else(|| "update requires a state".to_owned())?;
            let seq = entry
                .get("seq")
                .and_then(Value::as_i64)
                .unwrap_or(frame_seq);
            let Some(registration) = self.registrations.get(&key) else {
                if batch {
                    continue;
                }
                return Err(format!(
                    "session projection {} is not registered",
                    quote(&key)
                ));
            };
            let state_version = registration.state_version;
            let existing = self
                .cells
                .get(id)
                .and_then(|cells| cells.get(&key))
                .map(|cell| cell.observed_seq);
            let stored_seq = match existing {
                Some(existing) if seq >= 0 && seq < existing => {
                    let same_state = self
                        .cells
                        .get(id)
                        .and_then(|cells| cells.get(&key))
                        .is_some_and(|cell| cell.observed_seq == existing && cell.state == state);
                    if same_state || batch {
                        continue;
                    }
                    return Err(format!(
                        "session projection {} update for \"{id}\" is stale: seq {seq} is behind the \
folded watermark {existing}",
                        quote(&key)
                    ));
                }
                Some(existing) if seq < 0 => existing,
                _ => seq,
            };
            parsed.push((
                key,
                state,
                entry.get("view").cloned(),
                stored_seq,
                state_version,
            ));
        }
        Ok(parsed)
    }

    /// Advances one fold unit's cell to the current log watermark (the dsh
    /// `cellFor`/`advanceCell`): an existing cell folds only the events past
    /// its watermark (the O(1) tail), a missing cell folds the whole log. The
    /// cell is stored and returned.
    ///
    /// This runs on a READ thread (the cache worker's checkpoint, a
    /// `STATE_OF`/`CHECKPOINT` inbound), never on the event-delivery thread:
    /// driving from `session/event` would `require` a registrant's fold
    /// endpoint while that registrant's own event handler holds its instance
    /// lock — the decision-51 reentrancy ring. dsh may eagerly `drive` on
    /// events because its `apply` is in-process; fr's fold is a cross-plugin
    /// call, so the advance belongs on the read path (dsh's own `cellFor`
    /// reads also advance).
    ///
    /// The log is read through the [`ColdLogRead`] seam (live-first for an
    /// attached session, so a checkpoint right after a commit sees the
    /// unflushed tail rather than a stale disk image).
    ///
    /// # Errors
    ///
    /// Returns the fold-call or cold-read refusal text.
    fn advance(&mut self, id: &str, key: &str) -> Result<Option<Cell>, String> {
        let from = self
            .cells
            .get(id)
            .and_then(|cells| cells.get(key))
            .map(|cell| cell.observed_seq)
            .filter(|seq| *seq >= 0)
            .map_or(0, |seq| seq.saturating_add(1));
        let Some(log) = self.read.cold_read_from(id, from)? else {
            // No log: answer whatever cell already exists (a fresh-log arm
            // for a session persistence has not handed a log for).
            return Ok(self.cells.get(id).and_then(|cells| cells.get(key)).cloned());
        };
        Ok(self.advance_with_log(id, key, &log))
    }

    /// [`Self::advance`] over an already-read log, so a checkpoint that
    /// advances every unit reads the log ONCE (the per-unit `advance` would
    /// re-read and re-serialize the whole log per registered unit).
    ///
    /// # Errors
    ///
    /// Returns the fold-call refusal text.
    fn advance_with_log(&mut self, id: &str, key: &str, log: &ColdLog) -> Option<Cell> {
        let registration = self.registrations.get(key)?;
        let Some(fold) = registration.fold.clone() else {
            // A push unit owns its own tail (`UPDATE`); the read path leaves
            // its cell untouched.
            return self.cells.get(id).and_then(|cells| cells.get(key)).cloned();
        };
        let current = self.cells.get(id).and_then(|cells| cells.get(key)).cloned();
        if let Some(cell) = &current
            && cell.failure.is_some()
        {
            return Some(cell.clone());
        }
        let end_seq = last_event_seq(log);
        // The cell already covers the log end: nothing to fold (the dsh
        // `observedSeq >= throughSeq` early return).
        if let Some(cell) = &current
            && cell.observed_seq >= end_seq
        {
            return Some(cell.clone());
        }
        // Fold the tail: a seed (the folded state) starts the fold at the
        // cell's watermark; a missing cell folds the whole log with no seed.
        let seed = current.as_ref().map(|cell| &cell.state);
        let from_seq = current
            .as_ref()
            .map(|cell| cell.observed_seq)
            .filter(|seq| *seq >= 0);
        // A seeded cell whose filtered new tail is empty needs no relay
        // round trip: folding zero events leaves the seed state unchanged
        // and only advances the watermark. Checkpoints run for every live
        // session every few seconds; without this, a 6-subagent turn paid
        // one cross-plugin fold call per registered unit even when only
        // one or two units consumed events in the interval (the 2026-12-25
        // synchronized checkpoint waves).
        if let Some(cell) = &current
            && !log.events.iter().any(|event| {
                let after = from_seq.is_none_or(|from| {
                    event
                        .get("seq")
                        .and_then(Value::as_i64)
                        .is_none_or(|seq| seq > from)
                });
                let kind_ok = registration.event_types.as_deref().is_none_or(|types| {
                    event
                        .get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| types.iter().any(|allowed| allowed == kind))
                });
                after && kind_ok
            })
        {
            let advanced = Cell {
                state: cell.state.clone(),
                observed_seq: end_seq,
                delivered: cell.delivered.clone(),
                failure: None,
            };
            self.cells
                .entry(id.to_owned())
                .or_default()
                .insert(key.to_owned(), advanced.clone());
            return Some(advanced);
        }
        let state = match self.fold.call_fold_filtered(
            &fold,
            log,
            seed,
            from_seq,
            FoldFilter {
                event_types: registration.event_types.as_deref(),
                data_fields: registration.data_fields.as_ref(),
                compact_stream: registration.compact_stream,
            },
        ) {
            Ok(state) => state,
            Err(error) => {
                let cell = Cell {
                    state: current
                        .as_ref()
                        .map_or(Value::Null, |cell| cell.state.clone()),
                    observed_seq: current.as_ref().map_or(-1, |cell| cell.observed_seq),
                    delivered: current.as_ref().and_then(|cell| cell.delivered.clone()),
                    failure: Some(error),
                };
                self.cells
                    .entry(id.to_owned())
                    .or_default()
                    .insert(key.to_owned(), cell.clone());
                return Some(cell);
            }
        };
        let cell = Cell {
            state,
            observed_seq: end_seq,
            delivered: current.as_ref().and_then(|cell| cell.delivered.clone()),
            failure: None,
        };
        self.cells
            .entry(id.to_owned())
            .or_default()
            .insert(key.to_owned(), cell.clone());
        Some(cell)
    }

    /// The state-of face: the per-session cell when pushed, else the
    /// fold relay (Q110′A′).
    fn serve_state_of(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("state-of payload must be JSON: {error}"))?;
        let id = word(&request, "id")?;
        let key = word(&request, "key")?;
        let Some((has_fold, state_version)) = self
            .registrations
            .get(&key)
            .map(|registration| (registration.fold.is_some(), registration.state_version))
        else {
            // dsh `stateOf` returns undefined for an unregistered key; the
            // wire form omits the state key (the approval override-of
            // absence judgment).
            return Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default());
        };
        if !has_fold {
            // A push-only registration: its cell is authoritative (the
            // registrant owns the tail). Without a cell yet it has not
            // observed this session, so the wire form omits the state.
            return Ok(self
                .cells
                .get(&id)
                .and_then(|cells| cells.get(&key))
                .map_or_else(
                    || serde_json::to_vec(&serde_json::json!({})).unwrap_or_default(),
                    |cell| {
                        serde_json::to_vec(&state_reply(cell, state_version)).unwrap_or_default()
                    },
                ));
        }
        // A fold unit: advance its cell to the log end on this read (the dsh
        // `stateOf`/`cellFor` advance — the advance runs HERE, on the read
        // thread, never on the event thread).
        let Some(cell) = self.advance(&id, &key)? else {
            // The dsh `materializeCells` answers a fresh log with the unit's
            // `init` cell, never an absence: a state-of for a session the
            // persistence layer has not handed a log for is the fresh-log
            // arm, so the wire form omits the state and the caller's init
            // reading applies (the plan controller's `{active: false}`
            // reading).
            return Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default());
        };
        Ok(serde_json::to_vec(&state_reply(&cell, state_version)).unwrap_or_default())
    }

    /// Checkpoints every registered unit for one session
    /// (REQ-FR-SESSION-23): every unit advances to the log end on this read
    /// (a fold unit folds its tail, a push unit answers its cell), so the
    /// persisted checkpoint is never stale.
    fn serve_checkpoint(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("checkpoint payload must be JSON: {error}"))?;
        let id = word(&request, "id")?;
        let keys: Vec<String> = self.registrations.keys().cloned().collect();
        // Read the log once for the whole checkpoint, starting at the
        // earliest unfolded sequence across the fold units. A missing cell
        // needs the full log; every existing cell resumes at its watermark,
        // so steady-state checkpoints only read the new tail instead of
        // re-transferring the whole session log on every flush.
        let mut has_fold = false;
        let mut needs_full = false;
        let mut tail_start = i64::MAX;
        for (key, registration) in &self.registrations {
            if registration.fold.is_none() {
                continue;
            }
            has_fold = true;
            match self
                .cells
                .get(&id)
                .and_then(|cells| cells.get(key))
                .map(|cell| cell.observed_seq)
            {
                Some(seq) if seq >= 0 => {
                    tail_start = tail_start.min(seq.saturating_add(1));
                }
                _ => needs_full = true,
            }
        }
        let log = if has_fold {
            let from = if needs_full || tail_start == i64::MAX {
                0
            } else {
                tail_start
            };
            self.read.cold_read_from(&id, from)?
        } else {
            None
        };
        let mut rows = serde_json::Map::new();
        for key in keys {
            let cell = match &log {
                Some(log) => self.advance_with_log(&id, &key, log),
                None => self
                    .cells
                    .get(&id)
                    .and_then(|cells| cells.get(&key))
                    .cloned(),
            };
            let Some(cell) = cell else {
                continue;
            };
            let Some(registration) = self.registrations.get(&key) else {
                continue;
            };
            rows.insert(
                key,
                serde_json::json!({
                    "ver": registration.state_version,
                    "seq": cell.observed_seq,
                    "val": cell.state,
                }),
            );
        }
        Ok(
            serde_json::to_vec(&serde_json::json!({ "rows": Value::Object(rows) }))
                .unwrap_or_default(),
        )
    }

    /// Seeds cells from stored checkpoint rows and advances fold units
    /// through their fold endpoint (REQ-FR-SESSION-23). Push units stay
    /// at the row's watermark; their registrant owns the tail replay.
    fn serve_hydrate(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("hydrate payload must be JSON: {error}"))?;
        let id = word(&request, "id")?;
        let rows = request
            .get("rows")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let log = ColdLog {
            header: request.get("header").cloned().unwrap_or(Value::Null),
            inherited_event_count: request
                .get("inheritedEventCount")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            events: request
                .get("events")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        };
        let keys: Vec<String> = self.registrations.keys().cloned().collect();
        let mut served = serde_json::Map::new();
        let mut as_of_seq: Option<i64> = None;
        for key in keys {
            let Some(registration) = self.registrations.get(&key) else {
                continue;
            };
            let state_version = registration.state_version;
            let has_fold = registration.fold.is_some();
            let row_state = rows.get(&key).and_then(|row| {
                let version = row.get("ver").and_then(Value::as_u64);
                if version != Some(state_version) {
                    return None;
                }
                Some((
                    row.get("val").cloned().unwrap_or(Value::Null),
                    row.get("seq").and_then(Value::as_i64).unwrap_or(-1),
                ))
            });
            let cell = if has_fold {
                let (seed, from_seq) = row_state
                    .as_ref()
                    .map_or((None, None), |(value, seq)| (Some(value), Some(*seq)));
                self.materialize_from_log(&key, &log, seed, from_seq)
            } else {
                row_state.map(|(state, observed_seq)| Cell {
                    state,
                    observed_seq,
                    // A stored push row is host state; its wire value is
                    // derived by the next read, not persisted.
                    delivered: None,
                    failure: None,
                })
            };
            let Some(cell) = cell else {
                continue;
            };
            self.cells
                .entry(id.clone())
                .or_default()
                .insert(key.clone(), cell.clone());
            as_of_seq = Some(as_of_seq.map_or(cell.observed_seq, |seq| seq.min(cell.observed_seq)));
            served.insert(
                key,
                serde_json::json!({
                    "ver": state_version,
                    "seq": cell.observed_seq,
                    "val": cell.state,
                }),
            );
        }
        Ok(serde_json::to_vec(&serde_json::json!({
            "rows": Value::Object(served),
            "asOfSeq": as_of_seq.unwrap_or(-1),
        }))
        .unwrap_or_default())
    }

    /// Views stored checkpoint rows as one version-filtered block
    /// (REQ-FR-SESSION-23): only rows whose `ver` matches the live unit's
    /// stateVersion are served, only units that declared a wire view are
    /// served at all (the dsh `wire` absent skip), each served row passes
    /// through its unit's client view, and `asOfSeq` is the lowest served
    /// watermark.
    fn serve_view(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("view payload must be JSON: {error}"))?;
        let rows = request
            .get("rows")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let keys: Option<Vec<String>> = request.get("keys").and_then(Value::as_array).map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
        let mut values = serde_json::Map::new();
        let mut meta = serde_json::Map::new();
        let mut as_of_seq: Option<i64> = None;
        for (key, row) in rows {
            if keys
                .as_ref()
                .is_some_and(|selected| !selected.contains(&key))
            {
                continue;
            }
            let Some(registration) = self.registrations.get(&key) else {
                continue;
            };
            let Some(view) = registration.view.clone() else {
                continue;
            };
            if row.get("ver").and_then(Value::as_u64) != Some(registration.state_version) {
                continue;
            }
            // One unit's failing view omits only THAT row. Both failure
            // shapes collapse here on purpose: a decline (the dsh
            // `wire.viewSchema.parse` throw) and an endpoint-side refusal
            // (e.g. `permissions` cannot read the live sandbox mode right now)
            // are both "this key has no wire value this instant". Failing the
            // whole read instead would take every OTHER unit down with it —
            // and the persisted-checkpoint readers (`cachedSnapshot`,
            // `cachedPredecessorTitle`) would lose the entire block, not one
            // key. The cell itself stays authoritative, so the next read
            // retries the endpoint.
            let Ok(Some(state)) = self.viewed(&view, row.get("val").unwrap_or(&Value::Null)) else {
                continue;
            };
            let seq = row.get("seq").and_then(Value::as_i64).unwrap_or(-1);
            as_of_seq = Some(as_of_seq.map_or(seq, |current| current.min(seq)));
            meta.insert(
                key.clone(),
                serde_json::json!({
                    "seq": seq,
                    "stateVersion": registration.state_version,
                    "registered": true,
                    "error": false,
                }),
            );
            values.insert(key, state);
        }
        Ok(serde_json::to_vec(&serde_json::json!({
            "values": Value::Object(values),
            "asOfSeq": as_of_seq.unwrap_or(-1),
            "meta": Value::Object(meta),
        }))
        .unwrap_or_default())
    }

    /// Applies one unit's client view through the attached caller.
    ///
    /// # Errors
    ///
    /// Returns the transport refusal text; an unattached caller is a
    /// wiring failure (no delivery edge exists without a vtable).
    fn viewed(&self, view: &ViewEndpoint, state: &Value) -> Result<Option<Value>, String> {
        self.view
            .as_ref()
            .ok_or_else(|| "no client-view caller is attached".to_owned())?
            .call_view(view, state)
    }

    /// Materializes one fold unit from a caller-supplied log.
    fn materialize_from_log(
        &self,
        key: &str,
        log: &ColdLog,
        seed: Option<&Value>,
        from_seq: Option<i64>,
    ) -> Option<Cell> {
        let registration = self.registrations.get(key)?;
        let Some(fold) = &registration.fold else {
            return None;
        };
        let state = match self.fold.call_fold_filtered(
            fold,
            log,
            seed,
            from_seq,
            FoldFilter {
                event_types: registration.event_types.as_deref(),
                data_fields: registration.data_fields.as_ref(),
                compact_stream: registration.compact_stream,
            },
        ) {
            Ok(state) => state,
            Err(error) => {
                return Some(Cell {
                    state: seed.cloned().unwrap_or(Value::Null),
                    observed_seq: from_seq.unwrap_or(-1),
                    delivered: None,
                    failure: Some(error),
                });
            }
        };
        Some(Cell {
            state,
            observed_seq: last_event_seq(log),
            delivered: None,
            failure: None,
        })
    }
}

/// The state-of reply for one cell: a stopped unit reports its accepted
/// prefix and thrown value through `meta`/`error` instead of failing the
/// read.
fn state_reply(cell: &Cell, state_version: u64) -> Value {
    cell.failure.as_ref().map_or_else(
        || serde_json::json!({ "state": cell.state }),
        |error| {
            serde_json::json!({
                "state": cell.state,
                "meta": {
                    "seq": cell.observed_seq,
                    "stateVersion": state_version,
                    "registered": true,
                    "error": true,
                },
                "error": error,
            })
        },
    )
}

/// The highest `seq` in one log, or -1 when the log is empty.
fn last_event_seq(log: &ColdLog) -> i64 {
    log.events
        .iter()
        .filter_map(|event| event.get("seq").and_then(Value::as_i64))
        .max()
        .unwrap_or(-1)
}

/// Decodes one required string field.
fn word(request: &Value, key: &str) -> Result<String, String> {
    request.get(key).and_then(Value::as_str).map_or_else(
        || Err(format!("{key} must be a string")),
        |word| Ok(word.to_owned()),
    )
}

/// Renders one key the way dsh's `JSON.stringify` does (quoted).
fn quote(key: &str) -> String {
    serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""))
}

/// `Number.MAX_SAFE_INTEGER`: the dsh `Number.isSafeInteger` bound (the
/// integer form for u64-domain compares, the f64 form for the float
/// domain — both literals, no lossy casts).
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
/// The f64 view of [`MAX_SAFE_INTEGER`].
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Parses one state version with the dsh `Number.isSafeInteger`
/// semantics: a non-negative safe integer (the JSON form `2.0` is the JS
/// number `2` and passes; `-0` is the JS number `0`).
fn parse_state_version(key: &str, raw: &Value) -> Result<u64, String> {
    let accepted = raw
        .as_u64()
        .filter(|version| *version <= MAX_SAFE_INTEGER)
        .or_else(|| {
            let number = raw.as_f64()?;
            if number == 0.0 {
                return Some(0);
            }
            if number.fract() != 0.0 || number < 0.0 || number > MAX_SAFE_INTEGER_F64 {
                return None;
            }
            // Inside the safe bound the Display rendering is exact
            // digits, so the float form ("2.0") round-trips through it.
            number.to_string().parse::<u64>().ok()
        });
    accepted.map_or_else(
        || {
            Err(format!(
                "session projection {} stateVersion must be a non-negative integer, got {}",
                quote(key),
                render_js_value(raw)
            ))
        },
        Ok,
    )
}

/// Renders a JSON value the way a JS template literal would `String()` it
/// (the error-text argument form: bare words, unquoted strings).
fn render_js_value(raw: &Value) -> String {
    match raw {
        // Rust's f64 Display prints the same shortest round-trip digits
        // JS String() does — integral floats without a fraction mark;
        // exponent notation beyond 1e21 is a documented corner Rust
        // prints in full decimal form (the json_schema judgment).
        Value::Number(number) => number
            .as_f64()
            .map_or_else(|| number.to_string(), |number| format!("{number}")),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests;
