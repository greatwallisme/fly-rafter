//! The State Map behind `session-data`.
//!
//! It holds the registration table of state definitions and, per data view,
//! one cell per key holding the state and the seq of the last event folded
//! into it (dsh `session-data/state.ts`).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use fr_wire::event::{SessionEvent, SessionHeader};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::data::{ReadonlySessionData, SessionDataId};
use crate::error::{
    SESSION_STATE_INVALID_PERSISTED_FORM, SESSION_STATE_LOG_GAP, SESSION_STATE_VERSION_CONFLICT,
    SessionDataError,
};
use crate::service::SessionDataServiceCore;

/// The validator of a stored state before it seeds the fold.
pub type StateSchemaFn = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// One state derived from a Session log: a key naming the state, the state
/// of the empty log, and a pure transition over committed events.
pub trait SessionStateDefinition: Send + Sync {
    /// Name of the state.
    fn key(&self) -> &str;

    /// State for the empty log and the Session's immutable metadata.
    fn init(&self, header: &SessionHeader, inherited_event_count: u64) -> Value;

    /// Pure transition from the state covering all prior events and one
    /// committed event to the next state.
    ///
    /// # Errors
    ///
    /// Returns the value the transition threw; the key stops at the accepted
    /// prefix for that data.
    fn apply(&self, state: Value, event: &SessionEvent) -> Result<Value, String>;

    /// Non-negative persisted-form version; a definition without it is never
    /// persisted.
    fn state_version(&self) -> Option<u64> {
        None
    }

    /// Validates a stored state before it seeds the fold; paired with
    /// `state_version`.
    fn state_schema(&self) -> Option<StateSchemaFn> {
        None
    }

    /// Whether this is a push cell (a registrant-owned state mirrored into
    /// the State Map for checkpointing; it has no local transition).
    fn is_push(&self) -> bool {
        false
    }
}

/// A state definition plus its optional persisted form.
///
/// A registration that carries `state_version` is persisted by the projection
/// cache and restored on open; `state_schema` validates a stored state before
/// it seeds the fold.
#[derive(Clone)]
pub struct SessionStateRegistration {
    definition: Arc<dyn SessionStateDefinition>,
}

impl std::fmt::Debug for SessionStateRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionStateRegistration")
            .field("key", &self.definition.key())
            .field("state_version", &self.definition.state_version())
            .finish()
    }
}

impl SessionStateRegistration {
    /// Validates the persisted form and wraps one definition.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_STATE_INVALID_PERSISTED_FORM` when `state_version`
    /// and `state_schema` are not given together, or when `state_version`
    /// is not a non-negative safe integer.
    pub fn new(definition: Arc<dyn SessionStateDefinition>) -> Result<Self, SessionDataError> {
        let key = definition.key();
        match (definition.state_version(), definition.state_schema()) {
            (None, None) => {}
            (Some(version), Some(_)) => {
                if version > fr_wire::ids::SAFE_INTEGER_MAX {
                    return Err(SessionDataError::StateInvalidPersistedForm {
                        message: format!(
                            "session state {} stateVersion must be a non-negative integer, got {version}",
                            quote(key)
                        ),
                    });
                }
            }
            (None, Some(_)) => {
                return Err(SessionDataError::StateInvalidPersistedForm {
                    message: format!(
                        "session state {} stateSchema requires a stateVersion",
                        quote(key)
                    ),
                });
            }
            (Some(version), None) => {
                return Err(SessionDataError::StateInvalidPersistedForm {
                    message: format!(
                        "session state {} stateVersion {version} requires a stateSchema",
                        quote(key)
                    ),
                });
            }
        }
        Ok(Self { definition })
    }

    /// The wrapped definition.
    #[must_use]
    pub fn definition(&self) -> &Arc<dyn SessionStateDefinition> {
        &self.definition
    }
}

/// Position and registration status of one served state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStateMeta {
    /// Seq of the last event folded into the state: the log end for a live
    /// key, the frozen point of a released one.
    pub seq: i64,
    /// The registration's `state_version`; absent when it carries none.
    pub state_version: Option<u64>,
    /// Whether a live registration still advances this key.
    pub registered: bool,
    /// Whether the key's transition threw on the event after `seq`.
    pub error: bool,
}

/// One served state and its meta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStateEntry {
    /// The state as the service holds it.
    pub value: Value,
    /// Position and registration status.
    pub meta: SessionStateMeta,
    /// The value the key's transition threw, present exactly when
    /// `meta.error` is true.
    pub error: Option<String>,
}

/// One consistent read of several states of one data view.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStateSnapshot {
    /// Seq of the last event the live states reflect; -1 for an empty log.
    pub as_of_seq: i64,
    /// State per served key.
    pub states: BTreeMap<String, Value>,
    /// Meta per served key.
    pub meta: BTreeMap<String, SessionStateMeta>,
    /// The value the first served key with `meta.error` threw.
    pub error: Option<String>,
}

/// One stored row of a persisted state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredStateRow {
    /// The `state_version` the row was written under.
    pub ver: u64,
    /// The seq of the last event folded into it.
    pub seq: i64,
    /// The stored state before validation.
    pub val: Value,
}

/// The stored rows of one Session's persisted states as a provider hands
/// them to the State Map.
pub type SessionStoredStateRows = BTreeMap<String, StoredStateRow>;

/// One key whose transition threw during an advance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStateFailure {
    /// The failing key.
    pub key: String,
    /// Seq of the last event the key accepted.
    pub seq: i64,
    /// The thrown value.
    pub error: String,
}

/// Per-session per-key watermark cell.
#[derive(Debug, Clone)]
struct StateCell {
    state: Value,
    /// Seq of the last event `apply` accepted (regardless of change).
    observed_seq: i64,
    /// Set when `apply` threw on the event after `observed_seq`.
    failure: Option<String>,
}

/// One shared definition generation and its per-session cells.
pub(crate) struct StateEntry {
    def: Arc<dyn SessionStateDefinition>,
    cells: Mutex<HashMap<SessionDataId, StateCell>>,
    refs: AtomicU64,
}

impl std::fmt::Debug for StateEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StateEntry")
            .field("key", &self.def.key())
            .field("refs", &self.refs.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl StateEntry {
    fn live(&self) -> bool {
        self.refs.load(Ordering::Acquire) > 0
    }

    fn release(&self) {
        let _ = self
            .refs
            .try_update(Ordering::AcqRel, Ordering::Acquire, |refs| {
                Some(refs.saturating_sub(1))
            });
    }
}

/// An effect-owned registration with a reader that keeps its generation
/// after release.
#[derive(Debug)]
pub struct SessionStateHandle {
    entry: Arc<StateEntry>,
    disposed: AtomicBool,
}

impl SessionStateHandle {
    pub(crate) const fn new(entry: Arc<StateEntry>) -> Self {
        Self {
            entry,
            disposed: AtomicBool::new(false),
        }
    }

    /// Read the current state of this handle's generation, also after
    /// release.
    ///
    /// # Errors
    ///
    /// Returns the value the transition threw once it has thrown for this
    /// data.
    pub fn state_of(&self, data: &dyn ReadonlySessionData) -> Result<Value, String> {
        SessionDataServiceCore::state_of_entry(&self.entry, data)
    }

    /// Release this registration once; repeated calls are safe. The reader
    /// stays usable.
    pub fn dispose(&self) {
        if !self.disposed.swap(true, Ordering::AcqRel) {
            self.entry.release();
        }
    }
}

/// The registration table and the per-view cells of one `session-data`
/// service (dsh `SessionStateRegistry`).
#[derive(Debug, Default)]
pub struct SessionStateRegistry {
    entries: HashMap<String, Arc<StateEntry>>,
}

impl SessionStateRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Retain one registration: share the live generation of its key, or
    /// start a new one.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_STATE_VERSION_CONFLICT` when the key is live at
    /// another `state_version`.
    pub(crate) fn retain(
        &mut self,
        registration: &SessionStateRegistration,
    ) -> Result<Arc<StateEntry>, SessionDataError> {
        let def = Arc::clone(registration.definition());
        let key = def.key().to_owned();
        if let Some(existing) = self.entries.get(&key)
            && existing.live()
        {
            if existing.def.state_version() != def.state_version() {
                return Err(SessionDataError::StateVersionConflict {
                    message: format!(
                        "session state key {} is already registered at stateVersion {}; refusing to share it with stateVersion {}",
                        quote(&key),
                        render_version(existing.def.state_version()),
                        render_version(def.state_version())
                    ),
                });
            }
            existing.refs.fetch_add(1, Ordering::AcqRel);
            return Ok(Arc::clone(existing));
        }
        let entry = Arc::new(StateEntry {
            def,
            cells: Mutex::new(HashMap::new()),
            refs: AtomicU64::new(1),
        });
        self.entries.insert(key, Arc::clone(&entry));
        Ok(entry)
    }

    /// Advance every live generation through one committed event in
    /// registration order.
    pub fn advance(
        &self,
        view: &dyn ReadonlySessionData,
        event: &SessionEvent,
    ) -> Vec<SessionStateFailure> {
        let mut failures = Vec::new();
        for entry in self.entries.values() {
            if !entry.live() || entry.def.is_push() {
                continue;
            }
            let mut cells = lock(&entry.cells);
            let mut cell = cells.get(&view.data_id()).cloned().unwrap_or_else(|| {
                let prefix = view.snapshot_events(0, event.seq.get());
                build_cell(
                    entry.def.as_ref(),
                    view.header(),
                    view.inherited_event_count(),
                    prefix,
                )
            });
            let event_seq = i64::try_from(event.seq.get()).unwrap_or(i64::MAX);
            if cell.failure.is_none() && cell.observed_seq < event_seq {
                // Catch the cell up through the events before this one (a
                // lazily built or read-ahead cell may lag behind the drive).
                advance_cell(entry.def.as_ref(), &mut cell, view, event_seq - 1);
            }
            if let Some(error) = &cell.failure {
                failures.push(SessionStateFailure {
                    key: entry.def.key().to_owned(),
                    seq: cell.observed_seq,
                    error: error.clone(),
                });
            } else if cell.observed_seq < event_seq {
                match entry.def.apply(cell.state.clone(), event) {
                    Ok(state) => {
                        cell.state = state;
                        cell.observed_seq = event_seq;
                    }
                    Err(error) => {
                        cell.failure = Some(error.clone());
                        failures.push(SessionStateFailure {
                            key: entry.def.key().to_owned(),
                            seq: cell.observed_seq,
                            error,
                        });
                    }
                }
            }
            cells.insert(view.data_id(), cell);
        }
        failures
    }

    /// Read one key's state at the log end.
    #[must_use]
    pub fn get_state(
        &self,
        view: &dyn ReadonlySessionData,
        key: &str,
    ) -> Option<SessionStateEntry> {
        let entry = self.entries.get(key)?;
        Self::read_entry(entry, view)
    }

    /// Read every selected key at the log end.
    #[must_use]
    pub fn get_states(
        &self,
        view: &dyn ReadonlySessionData,
        keys: Option<&[String]>,
    ) -> SessionStateSnapshot {
        let mut states = BTreeMap::new();
        let mut meta = BTreeMap::new();
        let mut error = None;
        for entry in self.entries.values() {
            let key = entry.def.key();
            if keys.is_some_and(|selected| !selected.iter().any(|name| name == key)) {
                continue;
            }
            let Some(read) = Self::read_entry(entry, view) else {
                continue;
            };
            if read.meta.error && error.is_none() {
                error.clone_from(&read.error);
            }
            states.insert(key.to_owned(), read.value);
            meta.insert(key.to_owned(), read.meta);
        }
        SessionStateSnapshot {
            as_of_seq: cursor_before(view.seq()),
            states,
            meta,
            error,
        }
    }

    /// Decode stored rows through the registration table.
    #[must_use]
    pub fn decode_checkpoint(
        &self,
        rows: &SessionStoredStateRows,
        keys: Option<&[String]>,
    ) -> Option<SessionStateSnapshot> {
        let mut states = BTreeMap::new();
        let mut meta = BTreeMap::new();
        let mut as_of_seq: Option<i64> = None;
        for (key, row) in rows {
            if keys.is_some_and(|selected| !selected.iter().any(|name| name == key)) {
                continue;
            }
            let Some(entry) = self.entries.get(key) else {
                continue;
            };
            if !entry.live() {
                continue;
            }
            let Some(version) = entry.def.state_version() else {
                continue;
            };
            if row.ver != version {
                continue;
            }
            let Some(schema) = entry.def.state_schema() else {
                continue;
            };
            let Ok(state) = schema(&row.val) else {
                continue;
            };
            states.insert(key.clone(), state);
            meta.insert(
                key.clone(),
                SessionStateMeta {
                    seq: row.seq,
                    state_version: Some(version),
                    registered: true,
                    error: false,
                },
            );
            as_of_seq = Some(as_of_seq.map_or(row.seq, |current| current.min(row.seq)));
        }
        as_of_seq.map(|as_of_seq| SessionStateSnapshot {
            as_of_seq,
            states,
            meta,
            error: None,
        })
    }

    /// Install the rows `decode_checkpoint` accepts as the starting cells of
    /// `view`, then fold each seeded key to the log end to validate its row.
    pub fn restore_from_checkpoint(
        &self,
        view: &dyn ReadonlySessionData,
        rows: &SessionStoredStateRows,
    ) {
        let end = cursor_before(view.seq());
        for (key, row) in rows {
            let Some(entry) = self.entries.get(key) else {
                continue;
            };
            if !entry.live() {
                continue;
            }
            let Some(version) = entry.def.state_version() else {
                continue;
            };
            if row.ver != version {
                continue;
            }
            let state = if entry.def.is_push() {
                row.val.clone()
            } else {
                let Some(schema) = entry.def.state_schema() else {
                    continue;
                };
                let Ok(state) = schema(&row.val) else {
                    continue;
                };
                state
            };
            if row.seq > end {
                continue;
            }
            let mut cells = lock(&entry.cells);
            if cells
                .get(&view.data_id())
                .is_some_and(|cell| cell.observed_seq > row.seq)
            {
                continue;
            }
            let mut cell = StateCell {
                state,
                observed_seq: row.seq,
                failure: None,
            };
            if !entry.def.is_push() {
                advance_cell(entry.def.as_ref(), &mut cell, view, end);
            }
            if cell.failure.is_some() {
                cells.remove(&view.data_id());
            } else {
                cells.insert(view.data_id(), cell);
            }
        }
    }

    /// The rows a live generation checkpoints for `view`.
    #[must_use]
    pub fn checkpoint_rows(&self, view: &dyn ReadonlySessionData) -> SessionStoredStateRows {
        let mut rows = SessionStoredStateRows::new();
        for entry in self.entries.values() {
            let Some(version) = entry.def.state_version() else {
                continue;
            };
            let cell = if entry.live() {
                let Some(cell) = cell_for(entry, view) else {
                    continue;
                };
                cell
            } else {
                let Some(cell) = lock(&entry.cells).get(&view.data_id()).cloned() else {
                    continue;
                };
                cell
            };
            rows.insert(
                entry.def.key().to_owned(),
                StoredStateRow {
                    ver: version,
                    seq: cell.observed_seq,
                    val: cell.state,
                },
            );
        }
        rows
    }

    /// Mirror one registrant-pushed state into the State Map (the
    /// projection registry's update path). The cell is stored for `view`'s
    /// data id; a push entry has no local transition and is checkpointed
    /// with its `state_version`.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_STATE_VERSION_CONFLICT` when the key is live at
    /// another state version.
    pub fn push_state(
        &mut self,
        view: &dyn ReadonlySessionData,
        key: &str,
        state: Value,
        seq: i64,
        state_version: u64,
    ) -> Result<(), SessionDataError> {
        if let Some(existing) = self.entries.get(key)
            && existing.live()
        {
            if existing.def.state_version() != Some(state_version) {
                return Err(SessionDataError::StateVersionConflict {
                    message: format!(
                        "session state key {} is already registered at stateVersion {}; refusing to share it with stateVersion {state_version}",
                        quote(key),
                        render_version(existing.def.state_version())
                    ),
                });
            }
            let mut cells = lock(&existing.cells);
            cells.insert(
                view.data_id(),
                StateCell {
                    state,
                    observed_seq: seq,
                    failure: None,
                },
            );
            drop(cells);
            return Ok(());
        }
        let entry = Arc::new(StateEntry {
            def: Arc::new(PushDefinition {
                key: key.to_owned(),
                state_version,
            }),
            cells: Mutex::new(HashMap::new()),
            refs: AtomicU64::new(1),
        });
        lock(&entry.cells).insert(
            view.data_id(),
            StateCell {
                state,
                observed_seq: seq,
                failure: None,
            },
        );
        self.entries.insert(key.to_owned(), entry);
        Ok(())
    }

    /// Drop every cell keyed by one data id (the session disposal edge).
    pub fn drop_data(&self, data_id: SessionDataId) {
        for entry in self.entries.values() {
            lock(&entry.cells).remove(&data_id);
        }
    }

    /// Read one generation's cell for `view`, advancing a live generation.
    pub(crate) fn state_of_entry(
        entry: &Arc<StateEntry>,
        view: &dyn ReadonlySessionData,
    ) -> Result<Value, String> {
        let cell = if entry.live() {
            cell_for(entry, view)
        } else {
            lock(&entry.cells).get(&view.data_id()).cloned()
        };
        let Some(cell) = cell else {
            return Err(format!(
                "session state {} has no cell for this data",
                quote(entry.def.key())
            ));
        };
        if let Some(error) = cell.failure {
            return Err(error);
        }
        Ok(cell.state)
    }

    fn read_entry(
        entry: &Arc<StateEntry>,
        view: &dyn ReadonlySessionData,
    ) -> Option<SessionStateEntry> {
        let registered = entry.live();
        let cell = if registered {
            cell_for(entry, view)
        } else {
            lock(&entry.cells).get(&view.data_id()).cloned()
        }?;
        let meta = SessionStateMeta {
            seq: cell.observed_seq,
            state_version: entry.def.state_version(),
            registered,
            error: cell.failure.is_some(),
        };
        Some(SessionStateEntry {
            value: cell.state,
            meta,
            error: cell.failure,
        })
    }
}

fn cell_for(entry: &Arc<StateEntry>, view: &dyn ReadonlySessionData) -> Option<StateCell> {
    let mut cells = lock(&entry.cells);
    if entry.def.is_push() {
        // A push cell exists only for a session whose registrant pushed it;
        // never fabricate a null cell for an unrelated session.
        return cells.get(&view.data_id()).cloned();
    }
    let mut cell = cells.get(&view.data_id()).cloned().unwrap_or_else(|| {
        build_cell(
            entry.def.as_ref(),
            view.header(),
            view.inherited_event_count(),
            view.events(),
        )
    });
    advance_cell(
        entry.def.as_ref(),
        &mut cell,
        view,
        cursor_before(view.seq()),
    );
    cells.insert(view.data_id(), cell.clone());
    drop(cells);
    Some(cell)
}

/// A registrant-pushed state entry: no local transition, checkpointed with
/// its state version.
struct PushDefinition {
    key: String,
    state_version: u64,
}

impl SessionStateDefinition for PushDefinition {
    fn key(&self) -> &str {
        &self.key
    }

    fn init(&self, _header: &SessionHeader, _inherited_event_count: u64) -> Value {
        Value::Null
    }

    fn apply(&self, state: Value, _event: &SessionEvent) -> Result<Value, String> {
        Ok(state)
    }

    fn state_version(&self) -> Option<u64> {
        Some(self.state_version)
    }

    fn is_push(&self) -> bool {
        true
    }
}

/// Fold one generation from init over `events`, producing a cell watermarked
/// at the last accepted event.
fn build_cell(
    def: &dyn SessionStateDefinition,
    header: &SessionHeader,
    inherited_event_count: u64,
    events: &[SessionEvent],
) -> StateCell {
    let mut state = def.init(header, inherited_event_count);
    let mut observed_seq = -1;
    for event in events {
        match def.apply(state.clone(), event) {
            Ok(next) => {
                state = next;
                observed_seq = i64::try_from(event.seq.get()).unwrap_or(i64::MAX);
            }
            Err(error) => {
                return StateCell {
                    state,
                    observed_seq,
                    failure: Some(error),
                };
            }
        }
    }
    StateCell {
        state,
        observed_seq,
        failure: None,
    }
}

/// Advance one existing cell through a contiguous Session prefix; a stopped
/// cell stays where it is.
fn advance_cell(
    def: &dyn SessionStateDefinition,
    cell: &mut StateCell,
    view: &dyn ReadonlySessionData,
    through_seq: i64,
) {
    if cell.failure.is_some() || cell.observed_seq >= through_seq {
        return;
    }
    let mut seq = cell.observed_seq + 1;
    while seq <= through_seq {
        let Ok(index) = u64::try_from(seq) else {
            cell.failure = Some(format!(
                "session state {} cannot advance across missing seq {seq}",
                quote(def.key())
            ));
            return;
        };
        let Some(event) = view.event_at(index) else {
            cell.failure = Some(format!(
                "session state {} cannot advance across missing seq {seq}",
                quote(def.key())
            ));
            return;
        };
        if event.seq.get() != index {
            cell.failure = Some(format!(
                "session state {} cannot advance across missing seq {seq}",
                quote(def.key())
            ));
            return;
        }
        match def.apply(cell.state.clone(), event) {
            Ok(next) => {
                cell.state = next;
                cell.observed_seq = seq;
            }
            Err(error) => {
                cell.failure = Some(error);
                return;
            }
        }
        seq += 1;
    }
}

fn cursor_before(offset: u64) -> i64 {
    if offset == 0 {
        -1
    } else {
        i64::try_from(offset - 1).unwrap_or(i64::MAX)
    }
}

fn quote(key: &str) -> String {
    serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""))
}

fn render_version(version: Option<u64>) -> String {
    version.map_or_else(|| "undefined".to_owned(), |value| value.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The `SESSION_STATE_LOG_GAP` code is part of the public error vocabulary;
/// this helper keeps the constant referenced by the crate's error surface.
#[must_use]
pub const fn log_gap_code() -> &'static str {
    SESSION_STATE_LOG_GAP
}

/// The `SESSION_STATE_INVALID_PERSISTED_FORM` code is part of the public
/// error vocabulary.
#[must_use]
pub const fn invalid_persisted_form_code() -> &'static str {
    SESSION_STATE_INVALID_PERSISTED_FORM
}

/// The `SESSION_STATE_VERSION_CONFLICT` code is part of the public error
/// vocabulary.
#[must_use]
pub const fn version_conflict_code() -> &'static str {
    SESSION_STATE_VERSION_CONFLICT
}
