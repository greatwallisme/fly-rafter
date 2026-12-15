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

/// One accepted projection value change (the dsh `onChanged` callback payload).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectionChange {
    /// The session whose projection changed.
    pub session_id: String,
    /// The registered unit key.
    pub key: String,
    /// The new value (`state` pushed by the registrant).
    pub value: Value,
    /// The watermark the cell settled at (`observed_seq` after the publish).
    pub seq: i64,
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
            other => Err(format!("unknown session-projections method {other}")),
        }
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
    /// REQ-FR-SESSION-23): stores the registrant-held cell for one
    /// session; the next state-of/checkpoint read answers it.
    fn serve_update(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("update payload must be JSON: {error}"))?;
        let id = word(&request, "id")?;
        let key = word(&request, "key")?;
        let state = request
            .get("state")
            .cloned()
            .ok_or_else(|| "update requires a state".to_owned())?;
        let seq = request.get("seq").and_then(Value::as_i64).unwrap_or(-1);
        if !self.registrations.contains_key(&key) {
            return Err(format!(
                "session projection {} is not registered",
                quote(&key)
            ));
        }
        // Owner-published fold units and ordinary push units share this
        // face; the former's registration keeps replay authority explicit.
        // The watermark only advances (the cell contract every fold
        // consumer assumes): a late out-of-order push must not rewind it,
        // or the next checkpoint writes {seq: 30} after seq 50 folded and
        // hydrate replays 31..50 over an already-folded table
        // (session.md item 12). A stale push is REFUSED (not silently
        // dropped): the producer's change-triggered push never retries, so
        // erasing it behind an Ok would lose a genuine transition (gate
        // finding repair-surface).
        //
        // `seq = -1` is the "no watermark" value a push carries when its
        // producer has no seq to cite (the seed adoption leg and the
        // session-created push both send it). Comparing it against a folded
        // watermark would refuse every such push forever once any event has
        // folded — the producer would then never advance past its seed. The
        // legacy sentinel therefore bypasses the ordering check and adopts
        // the existing watermark, so it neither rewinds nor blocks.
        let watermark = self
            .cells
            .get(&id)
            .and_then(|cells| cells.get(&key))
            .map(|cell| cell.observed_seq);
        let stored_seq = match watermark {
            Some(existing) if seq >= 0 && seq < existing => {
                return Err(format!(
                    "session projection {} update for \"{id}\" is stale: seq {seq} is behind the \
folded watermark {existing}",
                    quote(&key)
                ));
            }
            Some(existing) if seq < 0 => existing,
            _ => seq,
        };
        // The change frame carries the registrant's WIRE value (`view` in the
        // push payload), never the fold state: the relay must not call back
        // into the pushing activation — that would be an owner → relay →
        // owner instance-lock cycle (`reentrancy_cycle`). dsh computes
        // `wire.view` in the registrant too; this is the same split with the
        // value riding the push instead of a callback.
        //
        // Presence, not nullness, decides: several units' legitimate view IS
        // `null` (a cleared `goal`, a descriptor-less `subagent`, an unset
        // `title`), and reading that as "this unit has no view" would drop the
        // frame that announces the clear.
        let view = request.get("view").cloned();
        // The change gate is the WIRE comparison (dsh
        // `!Object.is(views[0], views[1])`), not the host state comparison: a
        // push that only moves host bookkeeping (a goal's `seenGoalIds`, a
        // plan's `activeAtLastHeader`) delivers an identical browser value and
        // must publish nothing — otherwise the frame scrolls every control
        // consumer and bumps `asOfSeq` for a visible no-op.
        //
        // The comparison value is the wire value this cell last DELIVERED
        // (dsh's `views[1]`), kept beside the host state: recomputing it from
        // the stored state would compare against the newly pushed state
        // instead of the previous one once a cell exists.
        let prior = self
            .cells
            .get(&id)
            .and_then(|cells| cells.get(&key))
            .and_then(|cell| cell.delivered.clone());
        let changed = match (view.as_ref(), &prior) {
            (Some(current), Some(previous)) => previous != current,
            // The first delivery of a view-bearing unit is always a change; a
            // viewless unit never publishes.
            (Some(_), None) => true,
            (None, _) => false,
        };
        self.cells.entry(id.clone()).or_default().insert(
            key.clone(),
            Cell {
                state,
                observed_seq: stored_seq,
                delivered: view.clone(),
            },
        );
        // The cell is now authoritative. Publish the change only when the value
        // actually changed, and never let a notification failure fail or rewind
        // the publish (the cell stays the source of truth).
        //
        // A host-only unit publishes nothing: dsh skips viewless units in the
        // change feed exactly as it skips them in snapshots, and a browser
        // frame carries the WIRE value, not the fold state.
        if changed && let (Some(sink), Some(view)) = (self.changes.as_ref(), view) {
            let change = ProjectionChange {
                session_id: id,
                key,
                value: view,
                seq: stored_seq,
            };
            sink.publish(&change);
        }
        Ok(serde_json::to_vec(&Value::Null).unwrap_or_default())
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
        self.advance_with_log(id, key, &log)
    }

    /// [`Self::advance`] over an already-read log, so a checkpoint that
    /// advances every unit reads the log ONCE (the per-unit `advance` would
    /// re-read and re-serialize the whole log per registered unit).
    ///
    /// # Errors
    ///
    /// Returns the fold-call refusal text.
    fn advance_with_log(
        &mut self,
        id: &str,
        key: &str,
        log: &ColdLog,
    ) -> Result<Option<Cell>, String> {
        let Some(registration) = self.registrations.get(key) else {
            return Ok(None);
        };
        let Some(fold) = registration.fold.clone() else {
            // A push unit owns its own tail (`UPDATE`); the read path leaves
            // its cell untouched.
            return Ok(self.cells.get(id).and_then(|cells| cells.get(key)).cloned());
        };
        let current = self.cells.get(id).and_then(|cells| cells.get(key)).cloned();
        let end_seq = last_event_seq(log);
        // The cell already covers the log end: nothing to fold (the dsh
        // `observedSeq >= throughSeq` early return).
        if let Some(cell) = &current
            && cell.observed_seq >= end_seq
        {
            return Ok(Some(cell.clone()));
        }
        // Fold the tail: a seed (the folded state) starts the fold at the
        // cell's watermark; a missing cell folds the whole log with no seed.
        let seed = current.as_ref().map(|cell| &cell.state);
        let from_seq = current
            .as_ref()
            .map(|cell| cell.observed_seq)
            .filter(|seq| *seq >= 0);
        let state = self.fold.call_fold_filtered(
            &fold,
            log,
            seed,
            from_seq,
            FoldFilter {
                event_types: registration.event_types.as_deref(),
                data_fields: registration.data_fields.as_ref(),
                compact_stream: registration.compact_stream,
            },
        )?;
        let cell = Cell {
            state,
            observed_seq: end_seq,
            delivered: current.as_ref().and_then(|cell| cell.delivered.clone()),
        };
        self.cells
            .entry(id.to_owned())
            .or_default()
            .insert(key.to_owned(), cell.clone());
        Ok(Some(cell))
    }

    /// The state-of face: the per-session cell when pushed, else the
    /// fold relay (Q110′A′).
    fn serve_state_of(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("state-of payload must be JSON: {error}"))?;
        let id = word(&request, "id")?;
        let key = word(&request, "key")?;
        let Some(registration) = self.registrations.get(&key) else {
            // dsh `stateOf` returns undefined for an unregistered key; the
            // wire form omits the state key (the approval override-of
            // absence judgment).
            return Ok(serde_json::to_vec(&serde_json::json!({})).unwrap_or_default());
        };
        if registration.fold.is_none() {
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
                        serde_json::to_vec(&serde_json::json!({"state": cell.state}))
                            .unwrap_or_default()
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
        Ok(serde_json::to_vec(&serde_json::json!({ "state": cell.state })).unwrap_or_default())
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
                Some(log) => self.advance_with_log(&id, &key, log)?,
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
                self.materialize_from_log(&key, &log, seed, from_seq)?
            } else {
                row_state.map(|(state, observed_seq)| Cell {
                    state,
                    observed_seq,
                    // A stored push row is host state; its wire value is
                    // derived by the next read, not persisted.
                    delivered: None,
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
            values.insert(key, state);
        }
        Ok(serde_json::to_vec(&serde_json::json!({
            "values": Value::Object(values),
            "asOfSeq": as_of_seq.unwrap_or(-1),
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
    ) -> Result<Option<Cell>, String> {
        let Some(registration) = self.registrations.get(key) else {
            return Ok(None);
        };
        let Some(fold) = &registration.fold else {
            return Ok(None);
        };
        let state = self.fold.call_fold_filtered(
            fold,
            log,
            seed,
            from_seq,
            FoldFilter {
                event_types: registration.event_types.as_deref(),
                data_fields: registration.data_fields.as_ref(),
                compact_stream: registration.compact_stream,
            },
        )?;
        Ok(Some(Cell {
            state,
            observed_seq: last_event_seq(log),
            delivered: None,
        }))
    }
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
mod tests {
    use super::{
        ColdLog, ColdLogRead, FoldCaller, FoldEndpoint, METHOD_CHECKPOINT, METHOD_HYDRATE,
        METHOD_REGISTER, METHOD_RELEASE_BY_OWNER, METHOD_STATE_OF, METHOD_UPDATE, METHOD_VIEW,
        OwnerProbe, Projections, ViewCaller, ViewEndpoint,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// A scripted read source: one fixed log per id, `None` otherwise.
    struct FixedRead {
        log: Option<ColdLog>,
    }

    impl ColdLogRead for FixedRead {
        fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
            Ok(self.log.clone())
        }
    }

    /// A live read source whose committed event list grows between drives (the
    /// real shape: `SESSION_READ` sees only events committed so far), so an
    /// advance test can seed then append.
    struct GrowingRead {
        header: Value,
        events: std::sync::Mutex<Vec<Value>>,
    }

    impl ColdLogRead for GrowingRead {
        fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
            Ok(Some(ColdLog {
                header: self.header.clone(),
                inherited_event_count: 0,
                events: self.events.lock().expect("lock").clone(),
            }))
        }
    }

    /// A read source that counts its cold reads (the checkpoint-reads-once pin).
    struct CountingRead {
        log: ColdLog,
        reads: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ColdLogRead for CountingRead {
        fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(self.log.clone()))
        }
    }

    /// A scripted fold caller recording the endpoint it served.
    struct RecordingFold {
        state: Value,
        seen: std::sync::Mutex<Vec<(FoldEndpoint, ColdLog)>>,
        seeds: std::sync::Mutex<Vec<(Option<Value>, Option<i64>)>>,
    }

    impl FoldCaller for RecordingFold {
        fn call_fold(
            &self,
            endpoint: &FoldEndpoint,
            log: &ColdLog,
            seed: Option<&Value>,
            from_seq: Option<i64>,
        ) -> Result<Value, String> {
            self.seen
                .lock()
                .expect("lock")
                .push((endpoint.clone(), log.clone()));
            self.seeds
                .lock()
                .expect("lock")
                .push((seed.cloned(), from_seq));
            Ok(self.state.clone())
        }
    }

    fn projections(log: Option<ColdLog>, state: Value) -> (Projections, Arc<RecordingFold>) {
        let fold = Arc::new(RecordingFold {
            state,
            seen: std::sync::Mutex::new(Vec::new()),
            seeds: std::sync::Mutex::new(Vec::new()),
        });
        (
            Projections::new(
                Arc::new(FixedRead { log }),
                Arc::clone(&fold) as Arc<dyn FoldCaller>,
            ),
            fold,
        )
    }

    /// A scripted view caller: every endpoint answers `{value: state}` (the
    /// registrant whose view is the identity, except where a test overrides).
    #[derive(Debug, Default)]
    struct IdentityView {
        seen: std::sync::Mutex<Vec<(ViewEndpoint, Value)>>,
    }

    impl ViewCaller for IdentityView {
        fn call_view(
            &self,
            endpoint: &ViewEndpoint,
            state: &Value,
        ) -> Result<Option<Value>, String> {
            self.seen
                .lock()
                .expect("lock")
                .push((endpoint.clone(), state.clone()));
            Ok(Some(state.clone()))
        }
    }

    /// Attaches the scripted identity view caller.
    fn with_view(mut service: Projections) -> (Projections, Arc<IdentityView>) {
        let view = Arc::new(IdentityView::default());
        service.attach_view_caller(Arc::clone(&view) as Arc<dyn ViewCaller>);
        (service, view)
    }

    fn register(
        service: &mut Projections,
        key: &str,
        version: &Value,
        method: u32,
    ) -> Result<Vec<u8>, String> {
        let payload = json!({
            "key": key,
            "stateVersion": version,
            "fold": { "service": "permission-presets", "method": method },
            "view": { "service": "permission-presets", "method": method + 100 },
        });
        service.serve(METHOD_REGISTER, payload.to_string().as_bytes())
    }

    /// Registers one push-mode unit that declares a wire view.
    fn register_push_view(
        service: &mut Projections,
        key: &str,
        version: u64,
    ) -> Result<Vec<u8>, String> {
        let payload = json!({
            "key": key,
            "stateVersion": version,
            "view": { "service": "unit-service", "method": 7 },
        });
        service.serve(METHOD_REGISTER, payload.to_string().as_bytes())
    }
    #[test]
    fn wire_constants_match_the_fr_wire_table() {
        assert_eq!(
            super::SERVICE_NAME,
            fr_wire::services::session_projections::SERVICE_NAME
        );
        assert_eq!(
            super::METHOD_REGISTER,
            fr_wire::services::session_projections::METHOD_REGISTER
        );
        assert_eq!(
            super::METHOD_STATE_OF,
            fr_wire::services::session_projections::METHOD_STATE_OF
        );
        assert_eq!(
            super::METHOD_UPDATE,
            fr_wire::services::session_projections::METHOD_UPDATE
        );
        assert_eq!(
            super::METHOD_CHECKPOINT,
            fr_wire::services::session_projections::METHOD_CHECKPOINT
        );
        assert_eq!(
            super::METHOD_HYDRATE,
            fr_wire::services::session_projections::METHOD_HYDRATE
        );
        assert_eq!(
            super::METHOD_RELEASE_BY_OWNER,
            fr_wire::services::session_projections::METHOD_RELEASE_BY_OWNER
        );
    }

    #[derive(Debug)]
    struct TestProbe {
        id: std::sync::atomic::AtomicU64,
        alive: std::sync::atomic::AtomicBool,
    }

    impl OwnerProbe for TestProbe {
        fn caller_activation(&self) -> Option<u64> {
            Some(self.id.load(std::sync::atomic::Ordering::SeqCst))
        }

        fn activation_alive(&self, _id: u64) -> bool {
            self.alive.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[test]
    fn release_by_owner_unwinds_shared_references() {
        let (mut service, _fold) = projections(None, json!("unused"));
        let probe = Arc::new(TestProbe {
            id: std::sync::atomic::AtomicU64::new(1),
            alive: std::sync::atomic::AtomicBool::new(true),
        });
        service.attach_owner_probe(Arc::clone(&probe) as Arc<dyn OwnerProbe>);
        register(&mut service, "shared", &json!(2), 2).expect("owner 1 registers");
        probe.id.store(2, std::sync::atomic::Ordering::SeqCst);
        register(&mut service, "shared", &json!(2), 2).expect("owner 2 shares");
        service
            .serve(METHOD_RELEASE_BY_OWNER, br#"{"owner":1}"#)
            .expect("release owner 1");
        let error = register(&mut service, "shared", &json!(3), 2)
            .expect_err("the unit survives through owner 2");
        assert!(error.contains("already registered"), "{error}");
        service
            .serve(METHOD_RELEASE_BY_OWNER, br#"{"owner":2}"#)
            .expect("release owner 2");
        register(&mut service, "shared", &json!(3), 2).expect("the unit is gone");
        service
            .serve(METHOD_RELEASE_BY_OWNER, br#"{"owner":2}"#)
            .expect("an unknown owner is a no-op");
    }

    #[test]
    fn register_accepts_a_unit_and_rejects_bad_versions() {
        let (mut service, _fold) = projections(None, json!("unused"));
        register(&mut service, "permissions", &json!(2), 2).expect("first register");
        // The same version re-registers (the dsh refs-sharing rule).
        register(&mut service, "permissions", &json!(2), 2).expect("re-register shares");
        // The JSON form 2.0 is the JS number 2.
        register(&mut service, "other", &json!(2.0), 4).expect("integer-valued float passes");

        let error = register(&mut service, "bad", &json!(-1), 2).expect_err("negative");
        assert_eq!(
            error,
            "session projection \"bad\" stateVersion must be a non-negative integer, got -1"
        );
        let error = register(&mut service, "bad", &json!(2.5), 2).expect_err("fraction");
        assert_eq!(
            error,
            "session projection \"bad\" stateVersion must be a non-negative integer, got 2.5"
        );
        let error = register(&mut service, "bad", &json!("2"), 2).expect_err("string");
        assert_eq!(
            error,
            "session projection \"bad\" stateVersion must be a non-negative integer, got 2"
        );
        let error = register(&mut service, "bad", &json!(u64::MAX), 2).expect_err("unsafe range");
        assert!(
            error.ends_with("must be a non-negative integer, got 18446744073709552000"),
            "over-safe-integer renders its full f64 digits: {error}"
        );
    }

    #[test]
    fn register_refuses_a_version_conflict_verbatim() {
        let (mut service, _fold) = projections(None, json!("unused"));
        register(&mut service, "permissions", &json!(2), 2).expect("first register");
        let error = register(&mut service, "permissions", &json!(3), 2).expect_err("conflict");
        assert_eq!(
            error,
            "session projection key \"permissions\" is already registered at stateVersion 2; refusing to share it with stateVersion 3"
        );
    }

    #[test]
    fn state_of_relays_the_full_log_to_the_fold_endpoint() {
        let log = ColdLog {
            header: json!({ "id": "s1" }),
            inherited_event_count: 0,
            events: vec![json!({ "type": "permission/preset", "data": { "preset": "read-only" } })],
        };
        let (mut service, fold) = projections(Some(log), json!({ "preset": "read-only" }));
        register(&mut service, "permissions", &json!(2), 2).expect("register");

        let reply = service
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "permissions" })
                    .to_string()
                    .as_bytes(),
            )
            .expect("relay");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({ "state": { "preset": "read-only" } })
        );
        let seen = fold.seen.lock().expect("lock");
        assert_eq!(seen.len(), 1, "exactly one fold call");
        assert_eq!(seen[0].0.service, "permission-presets");
        assert_eq!(seen[0].0.method, 2);
        assert_eq!(seen[0].1.events.len(), 1);
    }

    #[test]
    fn state_of_answers_absence_and_unknown_sessions() {
        let (mut service, _fold) = projections(None, json!("unused"));
        register(&mut service, "permissions", &json!(2), 2).expect("register");

        // An unregistered key folds to the omitted-state reply.
        let reply = service
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "nope" }).to_string().as_bytes(),
            )
            .expect("absence");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({})
        );

        // A registered fold key over a session the persistence layer has no
        // stored log for answers the fresh-log arm (the dsh
        // `materializeCells` init reading): the omitted-state reply, and
        // the caller's init reading applies.
        let reply = service
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "permissions" })
                    .to_string()
                    .as_bytes(),
            )
            .expect("fresh-log arm");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({})
        );
    }

    #[test]
    fn malformed_payloads_and_unknown_methods_fail_with_text() {
        let (mut service, _fold) = projections(None, json!("unused"));
        assert!(
            service
                .serve(METHOD_REGISTER, b"not json")
                .expect_err("bad json")
                .contains("register payload must be JSON")
        );
        assert!(
            service
                .serve(METHOD_STATE_OF, b"not json")
                .expect_err("bad json")
                .contains("state-of payload must be JSON")
        );
        assert_eq!(
            service.serve(1003, b"{}").expect_err("unknown method"),
            "unknown session-projections method 1003"
        );
        // The 3A push ruling: update stores the registrant-held state
        // and state-of answers it without a fold relay.
        service
            .serve(METHOD_REGISTER, br#"{"key":"plan","stateVersion":3}"#)
            .expect("the push-mode registration");
        service
            .serve(
                METHOD_UPDATE,
                br#"{"id":"s1","key":"plan","state":{"mode":"plan"},"seq":3}"#,
            )
            .expect("the state push");
        let reply = service
            .serve(METHOD_STATE_OF, br#"{"id":"s1","key":"plan"}"#)
            .expect("the pushed read");
        let parsed: Value = serde_json::from_slice(&reply).expect("the reply decodes");
        assert_eq!(parsed["state"], serde_json::json!({ "mode": "plan" }));
    }

    #[test]
    fn checkpoint_answers_per_session_rows_and_keeps_sessions_isolated() {
        let log = ColdLog {
            header: json!({ "id": "s1" }),
            inherited_event_count: 0,
            events: vec![
                json!({ "type": "a", "seq": 1 }),
                json!({ "type": "b", "seq": 3 }),
            ],
        };
        let fold = Arc::new(RecordingFold {
            state: json!({ "folded": true }),
            seen: std::sync::Mutex::new(Vec::new()),
            seeds: std::sync::Mutex::new(Vec::new()),
        });
        let mut service = Projections::new(
            Arc::new(FixedRead { log: Some(log) }),
            Arc::clone(&fold) as Arc<dyn FoldCaller>,
        );
        service
            .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
            .expect("push registration");
        register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
        service
            .serve(
                METHOD_UPDATE,
                br#"{"id":"s1","key":"todos","state":{"a":1},"seq":2}"#,
            )
            .expect("s1 push");
        service
            .serve(
                METHOD_UPDATE,
                br#"{"id":"s2","key":"todos","state":{"b":2},"seq":1}"#,
            )
            .expect("s2 push");
        let reply = service
            .serve(METHOD_CHECKPOINT, br#"{"id":"s1"}"#)
            .expect("s1 checkpoint");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            parsed["rows"]["todos"],
            json!({ "ver": 2, "seq": 2, "val": { "a": 1 } })
        );
        assert_eq!(
            parsed["rows"]["permissions"],
            json!({ "ver": 2, "seq": 3, "val": { "folded": true } }),
            "the fold unit materializes at the log end"
        );
        let reply = service
            .serve(METHOD_CHECKPOINT, br#"{"id":"s2"}"#)
            .expect("s2 checkpoint");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            parsed["rows"]["todos"],
            json!({ "ver": 2, "seq": 1, "val": { "b": 2 } }),
            "the other session's cell is untouched"
        );
        let mut read = |id: &str| -> Value {
            let payload = json!({ "id": id, "key": "todos" });
            let reply = service
                .serve(METHOD_STATE_OF, payload.to_string().as_bytes())
                .expect("state-of");
            serde_json::from_slice(&reply).expect("json")
        };
        assert_eq!(read("s1")["state"], json!({ "a": 1 }));
        assert_eq!(read("s2")["state"], json!({ "b": 2 }));
    }

    #[test]
    fn hydrate_seeds_push_rows_and_advances_fold_units() {
        let fold = Arc::new(RecordingFold {
            state: json!({ "folded": true }),
            seen: std::sync::Mutex::new(Vec::new()),
            seeds: std::sync::Mutex::new(Vec::new()),
        });
        let mut service = Projections::new(
            Arc::new(FixedRead { log: None }),
            Arc::clone(&fold) as Arc<dyn FoldCaller>,
        );
        service
            .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
            .expect("push registration");
        register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
        let payload = json!({
            "id": "s1",
            "header": {},
            "inheritedEventCount": 0,
            "events": [
                { "type": "a", "seq": 2 },
                { "type": "b", "seq": 3 }
            ],
            "rows": {
                "todos": { "ver": 2, "seq": 2, "val": { "a": 1 } },
                "permissions": { "ver": 1, "seq": 1, "val": { "old": true } }
            }
        });
        let reply = service
            .serve(METHOD_HYDRATE, payload.to_string().as_bytes())
            .expect("hydrate");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            parsed["rows"]["todos"],
            json!({ "ver": 2, "seq": 2, "val": { "a": 1 } }),
            "the push row seeds at its watermark"
        );
        assert_eq!(
            parsed["rows"]["permissions"],
            json!({ "ver": 2, "seq": 3, "val": { "folded": true } }),
            "the version-mismatched fold row refolds the log"
        );
        assert_eq!(parsed["asOfSeq"], json!(2), "the lowest served watermark");
        let read = service
            .serve(METHOD_STATE_OF, br#"{"id":"s1","key":"todos"}"#)
            .expect("state-of");
        let parsed: Value = serde_json::from_slice(&read).expect("json");
        assert_eq!(parsed["state"], json!({ "a": 1 }));
    }

    #[test]
    fn view_serves_only_version_matching_view_bearing_rows_at_the_lowest_watermark() {
        let (service, _fold) = projections(None, json!("unused"));
        let (mut service, view) = with_view(service);
        register_push_view(&mut service, "todos", 2).expect("push registration");
        register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
        // A host-only unit: no view endpoint means no delivery edge serves it
        // (the dsh `ProjectionDefinition.wire` absent arm).
        service
            .serve(
                METHOD_REGISTER,
                br#"{"key":"turnBoundary","stateVersion":2}"#,
            )
            .expect("host-only registration");
        let payload = json!({
            "rows": {
                "todos": {"ver": 2, "seq": 4, "val": {"a": 1}},
                "permissions": {"ver": 1, "seq": 9, "val": {"old": true}},
                "turnBoundary": {"ver": 2, "seq": 2, "val": {"lastTurn": 3}},
                "unknown": {"ver": 2, "seq": 1, "val": {"x": 1}}
            }
        });
        let reply = service
            .serve(METHOD_VIEW, payload.to_string().as_bytes())
            .expect("view");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["values"], json!({"todos": {"a": 1}}));
        assert_eq!(parsed["asOfSeq"], json!(4), "the lowest served watermark");
        let seen = view.seen.lock().expect("lock");
        assert_eq!(seen.len(), 1, "only the served row's view ran");
        assert_eq!(seen[0].0.service, "unit-service");
        assert_eq!(seen[0].0.method, 7);
        assert_eq!(seen[0].1, json!({"a": 1}));
    }

    /// One unit's view changes the delivered shape: the delivery edge serves
    /// what the registrant's view returned, never the fold state.
    #[test]
    fn view_delivers_the_registrant_view_not_the_fold_state() {
        #[derive(Debug)]
        struct CroppedView;

        impl ViewCaller for CroppedView {
            fn call_view(
                &self,
                _endpoint: &ViewEndpoint,
                state: &Value,
            ) -> Result<Option<Value>, String> {
                Ok(Some(state.get("totals").cloned().unwrap_or(Value::Null)))
            }
        }

        let (service, _fold) = projections(None, json!("unused"));
        let mut service = service;
        service.attach_view_caller(Arc::new(CroppedView) as Arc<dyn ViewCaller>);
        register_push_view(&mut service, "tokenUsage", 2).expect("registration");
        let payload = json!({
            "rows": {"tokenUsage": {"ver": 2, "seq": 5,
                "val": {"totals": {"outputTokens": 3}, "last": {"turn": 1}}}}
        });
        let reply = service
            .serve(METHOD_VIEW, payload.to_string().as_bytes())
            .expect("view");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            parsed["values"]["tokenUsage"],
            json!({"outputTokens": 3}),
            "the wire value is the view output"
        );
    }

    /// A declining view omits the key rather than publishing a shape the
    /// browser schema would reject (the dsh view-throws arm).
    #[test]
    fn a_declining_view_omits_the_row() {
        #[derive(Debug)]
        struct DecliningView;

        impl ViewCaller for DecliningView {
            fn call_view(
                &self,
                _endpoint: &ViewEndpoint,
                _state: &Value,
            ) -> Result<Option<Value>, String> {
                Ok(None)
            }
        }

        let mut service = projections(None, json!("unused")).0;
        service.attach_view_caller(Arc::new(DecliningView) as Arc<dyn ViewCaller>);
        register_push_view(&mut service, "subagent", 2).expect("registration");
        let payload = json!({
            "rows": {"subagent": {"ver": 2, "seq": 3, "val": {"identity": null}}}
        });
        let reply = service
            .serve(METHOD_VIEW, payload.to_string().as_bytes())
            .expect("view");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["values"], json!({}));
        assert_eq!(parsed["asOfSeq"], json!(-1));
    }

    /// One unit's refusing view omits only its own row: every other unit's
    /// value still arrives (the dsh `viewSchema.parse` throw arm never fails
    /// the whole read).
    #[test]
    fn one_refusing_view_keeps_the_other_units_readable() {
        /// Refuses the `goal` state (the damaged-projection arm) and passes
        /// everything else through.
        #[derive(Debug)]
        struct RefuseGoal;

        impl ViewCaller for RefuseGoal {
            fn call_view(
                &self,
                _endpoint: &ViewEndpoint,
                state: &Value,
            ) -> Result<Option<Value>, String> {
                Ok(state.get("goal").is_none().then(|| state.clone()))
            }
        }

        let mut service = projections(None, json!("unused")).0;
        service.attach_view_caller(Arc::new(RefuseGoal) as Arc<dyn ViewCaller>);
        register_push_view(&mut service, "plan", 3).expect("plan");
        register_push_view(&mut service, "goal", 6).expect("goal");
        let payload = json!({
            "rows": {
                "plan": {"ver": 3, "seq": 7, "val": {"active": true, "pending": false}},
                "goal": {"ver": 6, "seq": 7, "val": {"goal": {"id": "g"}}}
            }
        });
        let reply = service
            .serve(METHOD_VIEW, payload.to_string().as_bytes())
            .expect("the read still succeeds");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            parsed["values"]["plan"],
            json!({"active": true, "pending": false}),
            "the healthy unit still arrives: {parsed}"
        );
        assert!(
            parsed["values"].get("goal").is_none(),
            "the refusing unit's row is omitted: {parsed}"
        );
        assert_eq!(
            parsed["asOfSeq"],
            json!(7),
            "the omitted row does not drag the watermark down"
        );
    }

    /// An endpoint-side refusal (a transport/service error, not a decline)
    /// drops only that key: the persisted-checkpoint readers must still get
    /// the other units' values instead of losing the whole block.
    #[test]
    fn an_endpoint_error_drops_only_that_key() {
        /// Refuses the `permissions` endpoint with a transport error and
        /// answers the rest.
        #[derive(Debug)]
        struct FailingPermissions;

        impl ViewCaller for FailingPermissions {
            fn call_view(
                &self,
                _endpoint: &ViewEndpoint,
                state: &Value,
            ) -> Result<Option<Value>, String> {
                if state.get("permissions").is_some() {
                    return Err("sandbox-policy is unavailable".to_owned());
                }
                Ok(Some(state.clone()))
            }
        }

        let mut service = projections(None, json!("unused")).0;
        service.attach_view_caller(Arc::new(FailingPermissions) as Arc<dyn ViewCaller>);
        register_push_view(&mut service, "plan", 3).expect("plan");
        register_push_view(&mut service, "permissions", 2).expect("permissions");
        let payload = json!({
            "rows": {
                "plan": {"ver": 3, "seq": 9, "val": {"active": false, "pending": false}},
                "permissions": {"ver": 2, "seq": 9, "val": {"permissions": {"preset": "read-only"}}}
            }
        });
        let reply = service
            .serve(METHOD_VIEW, payload.to_string().as_bytes())
            .expect("the read still succeeds");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            parsed["values"]["plan"],
            json!({"active": false, "pending": false}),
            "the healthy key survives: {parsed}"
        );
        assert!(
            parsed["values"].get("permissions").is_none(),
            "the failing key is omitted, not fatal: {parsed}"
        );
    }

    /// A shared key must agree on its client visibility: two registrants
    /// disagreeing about the wire view would make the delivered shape depend
    /// on activation order.
    #[test]
    fn register_refuses_a_view_declaration_mismatch() {
        let mut service = projections(None, json!("unused")).0;
        register_push_view(&mut service, "todos", 2).expect("first registration");
        let mismatch = service
            .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
            .expect_err("a viewless re-registration must be refused");
        assert!(
            mismatch.contains("already registered with a view endpoint"),
            "{mismatch}"
        );
        // The same declaration re-registers as a shared reference.
        register_push_view(&mut service, "todos", 2).expect("matching registration");
    }

    #[test]
    fn hydrate_passes_the_seed_and_watermark_to_fold_units() {
        let fold = Arc::new(RecordingFold {
            state: json!({ "tail": true }),
            seen: std::sync::Mutex::new(Vec::new()),
            seeds: std::sync::Mutex::new(Vec::new()),
        });
        let mut service = Projections::new(
            Arc::new(FixedRead { log: None }),
            Arc::clone(&fold) as Arc<dyn FoldCaller>,
        );
        register(&mut service, "permissions", &json!(2), 2).expect("fold registration");
        let payload = json!({
            "id": "s1",
            "header": {},
            "inheritedEventCount": 0,
            "events": [{"type": "a", "seq": 1}, {"type": "b", "seq": 2}],
            "rows": {"permissions": {"ver": 2, "seq": 1, "val": "seeded"}},
        });
        let reply = service
            .serve(METHOD_HYDRATE, payload.to_string().as_bytes())
            .expect("hydrate");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            parsed["rows"]["permissions"]["val"],
            json!({ "tail": true }),
            "the fold unit advances to the log end"
        );
        let seeds = fold.seeds.lock().expect("lock");
        assert_eq!(seeds.as_slice(), &[(Some(json!("seeded")), Some(1))]);
    }

    #[test]
    fn checkpoint_skips_push_units_without_a_cell() {
        let (mut service, _fold) = projections(None, json!("unused"));
        service
            .serve(METHOD_REGISTER, br#"{"key":"todos","stateVersion":2}"#)
            .expect("push registration");
        let reply = service
            .serve(METHOD_CHECKPOINT, br#"{"id":"s1"}"#)
            .expect("checkpoint");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["rows"], json!({}), "no cell, no row");
    }
    /// A late (out-of-order) push must not rewind the observed watermark:
    /// after seq=50 folds, a straggling seq=30 is dropped so the next
    /// checkpoint cannot record the stale水位 (session.md item 12).
    #[test]
    fn out_of_order_updates_do_not_rewind_the_watermark() {
        let (mut service, _fold) = projections(None, json!({}));
        register(&mut service, "todos", &json!(1), 3).expect("register");
        let push = |seq: i64| {
            json!({ "id": "s1", "key": "todos", "seq": seq, "state": { "seq": seq } }).to_string()
        };
        service
            .serve(METHOD_UPDATE, push(50).as_bytes())
            .expect("the newer push lands");
        let stale = service
            .serve(METHOD_UPDATE, push(30).as_bytes())
            .expect_err("the stale push is refused");
        assert!(
            stale.contains("stale"),
            "the refusal names the stale watermark, got: {stale}"
        );
        // The checkpoint row carries the durable watermark: it must be the
        // newer seq, never the straggler's 30.
        let rows = service
            .serve(
                METHOD_CHECKPOINT,
                json!({ "id": "s1" }).to_string().as_bytes(),
            )
            .expect("checkpoint");
        let rows: Value = serde_json::from_slice(&rows).expect("json");
        assert_eq!(
            rows["rows"]["todos"]["seq"],
            json!(50),
            "the checkpoint watermark stays at the newer seq"
        );
        assert_eq!(rows["rows"]["todos"]["val"]["seq"], json!(50));
    }

    /// The legacy `seq = -1` sentinel means "this producer has no seq to
    /// cite" (the seed-adoption leg and the session-created push both send
    /// it). Comparing it against a folded watermark refused every such push
    /// forever once any event had folded, so the producer could never
    /// advance past its seed; the sentinel must adopt the existing
    /// watermark instead — neither rewinding it nor being refused.
    #[test]
    fn a_legacy_minus_one_seq_adopts_the_folded_watermark() {
        let (mut service, _fold) = projections(None, json!({}));
        register(&mut service, "todos", &json!(1), 3).expect("register");
        let push = |seq: i64, state: &str| {
            json!({ "id": "s1", "key": "todos", "seq": seq, "state": state }).to_string()
        };
        service
            .serve(METHOD_UPDATE, push(40, "folded").as_bytes())
            .expect("the first push lands");
        // A producer without a seq pushes the sentinel: it must be accepted
        // and must not disturb the folded watermark.
        service
            .serve(METHOD_UPDATE, push(-1, "seedless").as_bytes())
            .expect("the legacy sentinel push must not be refused");
        let rows = service
            .serve(
                METHOD_CHECKPOINT,
                json!({ "id": "s1" }).to_string().as_bytes(),
            )
            .expect("checkpoint");
        let rows: Value = serde_json::from_slice(&rows).expect("json");
        assert_eq!(
            rows["rows"]["todos"]["seq"],
            json!(40),
            "the sentinel adopts the folded watermark instead of rewinding it"
        );
        assert_eq!(
            rows["rows"]["todos"]["val"],
            json!("seedless"),
            "the state still advances"
        );
        // A real stale push after that is still refused.
        let stale = service
            .serve(METHOD_UPDATE, push(10, "late").as_bytes())
            .expect_err("a genuine straggler is still refused");
        assert!(stale.contains("stale"), "{stale}");
    }

    /// A change sink that records every published change.
    #[derive(Debug, Default)]
    struct RecordingSink {
        changes: std::sync::Mutex<Vec<super::ProjectionChange>>,
    }

    impl super::ChangeSink for RecordingSink {
        fn publish(&self, change: &super::ProjectionChange) {
            self.changes.lock().expect("lock").push(change.clone());
        }
    }

    /// A change sink whose underlying `emit` fails (the bus refuses the event);
    /// the contract is that a refused emit never fails or rewinds the publish.
    #[derive(Debug)]
    struct FailingSink;

    impl super::ChangeSink for FailingSink {
        fn publish(&self, _change: &super::ProjectionChange) {
            // Real sinks swallow the emit status entirely; a sink that did
            // propagate it would still not let `serve_update` fail, because the
            // trait returns `()`. This type documents that no fallible path leaks.
        }
    }

    fn with_sink(mut service: Projections) -> (Projections, Arc<RecordingSink>) {
        let sink = Arc::new(RecordingSink::default());
        service.attach_change_sink(Arc::clone(&sink) as Arc<dyn super::ChangeSink>);
        (service, sink)
    }

    fn push_value(key: &str, seq: i64, value: &str) -> String {
        json!({
            "id": "s1",
            "key": key,
            "seq": seq,
            "state": { "v": value },
            "view": { "v": value },
        })
        .to_string()
    }

    /// A push for a unit that carries the host fold state but declares no wire
    /// view (the host-only arm).
    fn push_state_only(key: &str, seq: i64, value: &str) -> String {
        json!({ "id": "s1", "key": key, "seq": seq, "state": { "v": value } }).to_string()
    }

    #[test]
    fn update_emits_only_when_the_value_changes() {
        let (mut service, _fold) = projections(None, json!({}));
        register_push_view(&mut service, "todos", 1).expect("register");
        let (service, sink) = with_sink(service);
        let (mut service, _view) = with_view(service);
        service
            .serve(METHOD_UPDATE, push_value("todos", 1, "v1").as_bytes())
            .expect("first publish");
        // A same-value push must not emit (dsh `!Object.is(prev, next)`).
        service
            .serve(METHOD_UPDATE, push_value("todos", 2, "v1").as_bytes())
            .expect("same value");
        service
            .serve(METHOD_UPDATE, push_value("todos", 3, "v2").as_bytes())
            .expect("changed publish");
        let changes = sink.changes.lock().expect("lock");
        assert_eq!(changes.len(), 2, "only the two real changes emit");
        assert_eq!(changes[0].value, json!({ "v": "v1" }));
        assert_eq!(changes[0].seq, 1);
        assert_eq!(changes[0].session_id, "s1");
        assert_eq!(changes[0].key, "todos");
        assert_eq!(changes[1].value, json!({ "v": "v2" }));
        assert_eq!(changes[1].seq, 3);
    }

    /// A wire-value transition publishes even when the deep state also moved:
    /// the `plan` unit's `{active, pending}` crop flips while the host state
    /// keeps its extra keys, and that flip MUST reach the browser.
    #[test]
    fn a_wire_transition_publishes() {
        /// The plan-shaped view: `{active, pending}` derived from the state.
        #[derive(Debug)]
        struct PlanView;

        impl ViewCaller for PlanView {
            fn call_view(
                &self,
                _endpoint: &ViewEndpoint,
                state: &Value,
            ) -> Result<Option<Value>, String> {
                let active = state
                    .get("active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let wanted = state.get("wanted").and_then(Value::as_bool);
                Ok(Some(json!({
                    "active": active,
                    "pending": wanted.is_some_and(|wanted| Some(wanted) != Some(active)),
                })))
            }
        }

        let mut service = projections(None, json!("unused")).0;
        service.attach_view_caller(Arc::new(PlanView) as Arc<dyn ViewCaller>);
        register_push_view(&mut service, "plan", 3).expect("register");
        let (service, sink) = with_sink(service);
        let mut service = service;
        service
            .serve(METHOD_UPDATE, json!({ "id": "s1", "key": "plan", "seq": 1,
                "state": { "active": false, "wanted": true, "running": null, "activeAtLastHeader": false },
                "view": { "active": false, "pending": true } }).to_string().as_bytes())
            .expect("first");
        service
            .serve(METHOD_UPDATE, json!({ "id": "s1", "key": "plan", "seq": 2,
                "state": { "active": true, "wanted": null, "running": null, "activeAtLastHeader": true },
                "view": { "active": true, "pending": false } }).to_string().as_bytes())
            .expect("the flip");
        let changes = sink.changes.lock().expect("lock");
        assert_eq!(changes.len(), 2, "the wire flip publishes: {changes:?}");
        assert_eq!(
            changes[1].value,
            json!({ "active": true, "pending": false })
        );
    }

    /// A push that moves only host bookkeeping delivers an identical wire
    /// value and must publish nothing (dsh gates on `!Object.is(prevView,
    /// nextView)`, not on the host state).
    #[test]
    fn a_host_only_change_with_an_identical_view_publishes_nothing() {
        /// The `goal`-shaped view: the delivered value is the state's
        /// `current`, so `seenGoalIds` changes never reach the browser.
        #[derive(Debug)]
        struct CurrentView;

        impl ViewCaller for CurrentView {
            fn call_view(
                &self,
                _endpoint: &ViewEndpoint,
                state: &Value,
            ) -> Result<Option<Value>, String> {
                Ok(Some(state.get("current").cloned().unwrap_or(Value::Null)))
            }
        }

        let mut service = projections(None, json!("unused")).0;
        service.attach_view_caller(Arc::new(CurrentView) as Arc<dyn ViewCaller>);
        register_push_view(&mut service, "goal", 6).expect("register");
        let (service, sink) = with_sink(service);
        let mut service = service;
        let push = |seq: i64, seen: Value| {
            json!({ "id": "s1", "key": "goal", "seq": seq,
                    "state": { "current": { "goal": { "id": "g" } }, "seenGoalIds": seen },
                    "view": { "goal": { "id": "g" } } })
            .to_string()
        };
        service
            .serve(METHOD_UPDATE, push(1, json!(["g"])).as_bytes())
            .expect("first publish");
        // Only `seenGoalIds` grows; the delivered value is unchanged.
        service
            .serve(METHOD_UPDATE, push(2, json!(["g", "h"])).as_bytes())
            .expect("accepted but silent");
        let changes = sink.changes.lock().expect("lock");
        assert_eq!(
            changes.len(),
            1,
            "the bookkeeping-only push publishes nothing: {changes:?}"
        );
        assert_eq!(changes[0].seq, 1);
    }

    /// A unit whose wire value IS `null` still publishes: a cleared goal is a
    /// real transition the browser must see, so presence of the `view` key
    /// decides — never its nullness.
    #[test]
    fn a_null_view_value_still_publishes() {
        let (mut service, _fold) = projections(None, json!({}));
        register_push_view(&mut service, "goal", 6).expect("register");
        let (service, sink) = with_sink(service);
        let mut service = service;
        service
            .serve(
                METHOD_UPDATE,
                json!({ "id": "s1", "key": "goal", "seq": 4,
                        "state": { "current": { "goal": { "id": "g" } } },
                        "view": { "goal": { "id": "g" } } })
                .to_string()
                .as_bytes(),
            )
            .expect("first publish");
        // The clear: the state changes AND the wire value is null.
        service
            .serve(
                METHOD_UPDATE,
                json!({ "id": "s1", "key": "goal", "seq": 5,
                        "state": { "current": null }, "view": null })
                .to_string()
                .as_bytes(),
            )
            .expect("the clear publishes");
        let changes = sink.changes.lock().expect("lock");
        assert_eq!(
            changes.len(),
            2,
            "the clear is a real transition: {changes:?}"
        );
        assert_eq!(
            changes[1].value,
            json!(null),
            "the null view is published as-is"
        );
        assert_eq!(changes[1].seq, 5);
    }

    /// A host-only unit publishes nothing: dsh skips viewless units in the
    /// change feed exactly as it skips them in snapshots.
    #[test]
    fn a_viewless_unit_publishes_no_change_frame() {
        let (mut service, _fold) = projections(None, json!({}));
        service
            .serve(
                METHOD_REGISTER,
                br#"{"key":"turnBoundary","stateVersion":2}"#,
            )
            .expect("host-only register");
        let (mut service, sink) = with_sink(service);
        service
            .serve(
                METHOD_UPDATE,
                push_state_only("turnBoundary", 1, "v1").as_bytes(),
            )
            .expect("push accepted");
        assert_eq!(sink.changes.lock().expect("lock").len(), 0);
    }

    /// The change frame carries the WIRE value, not the pushed fold state.
    #[test]
    fn a_change_frame_carries_the_viewed_value() {
        let (mut service, _fold) = projections(None, json!({}));
        register_push_view(&mut service, "todos", 1).expect("register");
        let (service, sink) = with_sink(service);
        let (mut service, _view) = with_view(service);
        service
            .serve(METHOD_UPDATE, push_value("todos", 1, "wire").as_bytes())
            .expect("publish");
        let changes = sink.changes.lock().expect("lock");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].value, json!({ "v": "wire" }));
    }

    #[test]
    fn a_failed_emit_does_not_roll_back_the_published_cell() {
        let (mut service, _fold) = projections(None, json!({}));
        register_push_view(&mut service, "todos", 1).expect("register");
        service.attach_change_sink(Arc::new(FailingSink) as Arc<dyn super::ChangeSink>);
        service.attach_view_caller(Arc::new(IdentityView::default()) as Arc<dyn ViewCaller>);
        service
            .serve(METHOD_UPDATE, push_value("todos", 5, "kept").as_bytes())
            .expect("serve_update succeeds despite the failing sink");
        // The cell is authoritative: state-of reads the new value.
        let reply = service
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "todos" }).to_string().as_bytes(),
            )
            .expect("state-of");
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["state"], json!({ "v": "kept" }));
    }

    #[test]
    fn an_emit_without_an_attached_sink_is_a_no_op() {
        let (mut service, _fold) = projections(None, json!({}));
        register_push_view(&mut service, "todos", 1).expect("register");
        // No sink attached: the publish still succeeds (the notification is the
        // only thing skipped).
        service
            .serve(METHOD_UPDATE, push_value("todos", 1, "v1").as_bytes())
            .expect("publish without a sink");
    }

    #[test]
    fn the_projection_changed_event_name_matches_the_wire_constant() {
        // The gateway listens on the fr-wire name; a local drift would silently
        // stop the broadcast. Pin the one shared constant the shell emits with.
        assert_eq!(
            fr_wire::services::session_projections::EVENT_CHANGED,
            "session-projection/changed"
        );
    }

    /// The registry advances a fold-unit cell forward on a READ (the dsh
    /// `cellFor`/`advanceCell`), so the cached checkpoint tracks the log
    /// instead of freezing at the first materialization — the historical-log
    /// load stall's root.
    ///
    /// The advance runs on the read thread (never the event thread), so it may
    /// `require` a registrant's fold endpoint without a reentrancy ring.
    #[test]
    fn advance_folds_the_tail_and_reuses_a_covering_cell() {
        /// One recorded fold: the seed, the fromSeq, and the log length.
        type FoldCall = (Option<Value>, Option<i64>, u32);

        #[derive(Debug)]
        struct CounterFold {
            seen: std::sync::Mutex<Vec<FoldCall>>,
        }
        impl FoldCaller for CounterFold {
            fn call_fold(
                &self,
                _endpoint: &FoldEndpoint,
                log: &ColdLog,
                seed: Option<&Value>,
                from_seq: Option<i64>,
            ) -> Result<Value, String> {
                let start = seed.and_then(Value::as_u64).unwrap_or(0);
                let added = log
                    .events
                    .iter()
                    .filter(|event| {
                        !from_seq.is_some_and(|from| {
                            event
                                .get("seq")
                                .and_then(Value::as_i64)
                                .is_some_and(|seq| seq <= from)
                        })
                    })
                    .count() as u64;
                self.seen.lock().expect("lock").push((
                    seed.cloned(),
                    from_seq,
                    u32::try_from(log.events.len()).unwrap_or(u32::MAX),
                ));
                Ok(json!(start + added))
            }
        }
        let read = Arc::new(GrowingRead {
            header: json!({ "id": "s1" }),
            events: std::sync::Mutex::new(vec![json!({ "seq": 0 })]),
        });
        let fold = Arc::new(CounterFold {
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let mut service = Projections::new(
            Arc::clone(&read) as Arc<dyn ColdLogRead>,
            Arc::clone(&fold) as Arc<dyn FoldCaller>,
        );
        register(&mut service, "todos", &json!(1), 3).expect("register");
        // First advance on a missing cell folds the whole log (seq 0).
        let first = service
            .advance("s1", "todos")
            .expect("advance")
            .expect("cell");
        assert_eq!(first.state, json!(1));
        assert_eq!(first.observed_seq, 0);
        // The log grows; the next advance folds only the new tail with a seed.
        read.events.lock().expect("lock").push(json!({ "seq": 1 }));
        let second = service
            .advance("s1", "todos")
            .expect("advance")
            .expect("cell");
        assert_eq!(
            second.state,
            json!(2),
            "the fold starts from the seeded state"
        );
        assert_eq!(second.observed_seq, 1);
        {
            let seen = fold.seen.lock().expect("lock");
            assert_eq!(seen.len(), 2, "a full fold + a tail fold");
            assert_eq!(seen[0].0, None, "the first fold has no seed");
            assert_eq!(seen[0].2, 1, "the first fold folds the whole log");
            assert_eq!(
                seen[1].0,
                Some(json!(1)),
                "the tail fold seeds the folded state"
            );
            assert_eq!(seen[1].1, Some(0), "the tail fold skips at or below seq 0");
            assert_eq!(
                seen[1].2, 2,
                "the tail fold still carries the whole log + fromSeq"
            );
        }
        // A third advance over an unchanged log reuses the cell (no fold).
        service.advance("s1", "todos").expect("advance");
        assert_eq!(
            fold.seen.lock().expect("lock").len(),
            2,
            "a covering cell is not re-folded"
        );
    }

    /// The read advance folds a push unit nowhere: its registrant owns the tail.
    #[test]
    fn advance_leaves_a_push_unit_to_its_registrant() {
        let (mut service, fold) = projections(
            Some(ColdLog {
                header: json!({ "id": "s1" }),
                inherited_event_count: 0,
                events: vec![json!({ "seq": 0 })],
            }),
            json!("state"),
        );
        // A push unit (no fold endpoint).
        register_push_view(&mut service, "todos", 1).expect("register");
        service.advance("s1", "todos").expect("advance");
        assert!(
            fold.seen.lock().expect("lock").is_empty(),
            "a push unit's cell is never folded on read"
        );
    }

    /// A live registry folds the tail on EVERY read (the dsh `advanceCell`): a
    /// stored checkpoint after several turns reflects the log end, not the
    /// first materialization.
    #[test]
    fn a_checkpoint_reads_the_advanced_cell() {
        let read = Arc::new(GrowingRead {
            header: json!({ "id": "s1" }),
            events: std::sync::Mutex::new(vec![json!({ "seq": 0 })]),
        });
        let mut service = Projections::new(
            Arc::clone(&read) as Arc<dyn ColdLogRead>,
            Arc::new(RecordingFold {
                state: json!("v0"),
                seen: std::sync::Mutex::new(Vec::new()),
                seeds: std::sync::Mutex::new(Vec::new()),
            }) as Arc<dyn FoldCaller>,
        );
        register(&mut service, "todos", &json!(1), 3).expect("register");
        // First checkpoint folds seq 0.
        let rows: Value = serde_json::from_slice(
            &service
                .serve(
                    METHOD_CHECKPOINT,
                    json!({ "id": "s1" }).to_string().as_bytes(),
                )
                .expect("checkpoint"),
        )
        .expect("json");
        assert_eq!(rows["rows"]["todos"]["seq"], json!(0));
        // The log grows; the next checkpoint reads seq 1 (fresh).
        read.events.lock().expect("lock").push(json!({ "seq": 1 }));
        let rows: Value = serde_json::from_slice(
            &service
                .serve(
                    METHOD_CHECKPOINT,
                    json!({ "id": "s1" }).to_string().as_bytes(),
                )
                .expect("checkpoint"),
        )
        .expect("json");
        assert_eq!(
            rows["rows"]["todos"]["seq"],
            json!(1),
            "the checkpoint tracks the log end (no freeze)"
        );
    }

    /// A checkpoint over several registered units reads the log ONCE (the
    /// per-unit advance must not re-serialize the whole log per key — the
    /// historical-log-load cost the fix exists to remove).
    #[test]
    fn a_checkpoint_reads_the_log_once_for_every_unit() {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut service = Projections::new(
            Arc::new(CountingRead {
                log: ColdLog {
                    header: json!({ "id": "s1" }),
                    inherited_event_count: 0,
                    events: vec![json!({ "seq": 0 })],
                },
                reads: Arc::clone(&reads),
            }) as Arc<dyn ColdLogRead>,
            Arc::new(RecordingFold {
                state: json!("v0"),
                seen: std::sync::Mutex::new(Vec::new()),
                seeds: std::sync::Mutex::new(Vec::new()),
            }) as Arc<dyn FoldCaller>,
        );
        register(&mut service, "a", &json!(1), 3).expect("register a");
        register(&mut service, "b", &json!(1), 3).expect("register b");
        register(&mut service, "c", &json!(1), 3).expect("register c");
        service
            .serve(
                METHOD_CHECKPOINT,
                json!({ "id": "s1" }).to_string().as_bytes(),
            )
            .expect("checkpoint");
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "three units, one log read"
        );
    }
    /// A tail-aware read source: records every requested start offset and
    /// returns only events at or after it (the live `SESSION_READ {from}` shape).
    struct TailRead {
        header: Value,
        events: std::sync::Mutex<Vec<Value>>,
        starts: std::sync::Mutex<Vec<i64>>,
    }

    impl ColdLogRead for TailRead {
        fn cold_read(&self, _id: &str) -> Result<Option<ColdLog>, String> {
            Ok(Some(ColdLog {
                header: self.header.clone(),
                inherited_event_count: 0,
                events: self.events.lock().expect("lock").clone(),
            }))
        }

        fn cold_read_from(&self, _id: &str, from_seq: i64) -> Result<Option<ColdLog>, String> {
            self.starts.lock().expect("lock").push(from_seq);
            let events = self
                .events
                .lock()
                .expect("lock")
                .iter()
                .filter(|event| {
                    event
                        .get("seq")
                        .and_then(Value::as_i64)
                        .is_none_or(|seq| seq >= from_seq)
                })
                .cloned()
                .collect();
            Ok(Some(ColdLog {
                header: self.header.clone(),
                inherited_event_count: 0,
                events,
            }))
        }
    }

    #[test]
    fn checkpoint_resumes_from_the_folded_watermark_and_only_folds_new_rows() {
        let read = Arc::new(TailRead {
            header: json!({ "id": "s1" }),
            events: std::sync::Mutex::new(vec![
                json!({ "seq": 0, "type": "permission/preset", "data": {} }),
                json!({ "seq": 1, "type": "permission/preset", "data": {} }),
            ]),
            starts: std::sync::Mutex::new(Vec::new()),
        });
        let fold = Arc::new(RecordingFold {
            state: json!({ "preset": "workspace-write" }),
            seen: std::sync::Mutex::new(Vec::new()),
            seeds: std::sync::Mutex::new(Vec::new()),
        });
        let mut service = Projections::new(
            Arc::clone(&read) as Arc<dyn ColdLogRead>,
            Arc::clone(&fold) as Arc<dyn FoldCaller>,
        );
        service
            .serve(
                METHOD_REGISTER,
                br#"{"key":"permissions","stateVersion":2,"fold":{"service":"permission-presets","method":2}}"#,
            )
            .expect("register fold unit");
        let payload = json!({ "id": "s1" }).to_string();
        service
            .serve(METHOD_CHECKPOINT, payload.as_bytes())
            .expect("first checkpoint");
        assert_eq!(*read.starts.lock().expect("lock"), vec![0]);
        assert_eq!(fold.seen.lock().expect("lock").len(), 1);
        assert_eq!(fold.seen.lock().expect("lock")[0].1.events.len(), 2);

        // No new events: resume at the watermark, no fold call, no full read.
        service
            .serve(METHOD_CHECKPOINT, payload.as_bytes())
            .expect("idle checkpoint");
        assert_eq!(*read.starts.lock().expect("lock"), vec![0, 2]);
        assert_eq!(fold.seen.lock().expect("lock").len(), 1);

        // Two new events: only those two cross the fold call.
        read.events.lock().expect("lock").extend([
            json!({ "seq": 2, "type": "permission/preset", "data": {} }),
            json!({ "seq": 3, "type": "permission/preset", "data": {} }),
        ]);
        let reply = service
            .serve(METHOD_CHECKPOINT, payload.as_bytes())
            .expect("incremental checkpoint");
        assert_eq!(*read.starts.lock().expect("lock"), vec![0, 2, 2]);
        let seen = fold.seen.lock().expect("lock");
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].1.events.len(), 2);
        assert_eq!(
            seen[1]
                .1
                .events
                .iter()
                .filter_map(|event| event.get("seq").and_then(Value::as_i64))
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        let seeds = fold.seeds.lock().expect("lock");
        assert_eq!(seeds[1].1, Some(1));
        let parsed: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(parsed["rows"]["permissions"]["seq"], 3);
    }
}
