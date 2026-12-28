//! Session data: one Session's header, inherited cut, and event log, and
//! the service that creates and opens it (dsh `session-data/data.ts`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fr_session::SessionLog;
use fr_wire::event::{Origin, SessionEvent, SessionHeader};
use fr_wire::ids::SessionId;
use serde_json::Value;

use crate::error::SessionDataError;
use crate::state::{
    SessionStateDefinition, SessionStateEntry, SessionStateHandle, SessionStateRegistration,
    SessionStateSnapshot, SessionStoredStateRows, StateSchemaFn,
};

/// Unique identity of one in-memory data view. The State Map keys its cells
/// by this id; a Session, its writable data, and its read-only view share
/// one id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionDataId(u64);

impl SessionDataId {
    /// Mints a fresh process-unique data id.
    #[must_use]
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The raw numeric identity.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Rebuilds an id from its raw numeric identity (the store plugin's
    /// live-session data view).
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// Read-only access to one Session's header, inherited cut, and events,
/// plus the State Map reads and fork creation (dsh `ReadonlySessionData`).
pub trait ReadonlySessionData: SessionLog {
    /// The unique identity of this data view.
    fn data_id(&self) -> SessionDataId;

    /// Events read from storage, excluding in-memory interrupted-turn
    /// closers; only data opened for reading has it.
    fn persisted_event_count(&self) -> Option<u64> {
        None
    }

    /// An owned half-open event range.
    fn read_events(&self, from: u64, to: u64) -> Vec<SessionEvent> {
        self.snapshot_events(from, to).to_vec()
    }

    /// Read one registered state at the current log end through the
    /// `session-data` service that created this data.
    fn get_state(&self, key: &str) -> Option<SessionStateEntry>;

    /// Read every selected registered state at the current log end.
    fn get_states(&self, keys: Option<&[String]>) -> SessionStateSnapshot;

    /// Create writable child data whose log inherits events `[0..at]`.
    ///
    /// # Errors
    ///
    /// Returns `INVALID_BOUNDARY` when `at` is not a stored event of this
    /// data, and `SESSION_DATA_SERVICE_UNAVAILABLE` when the bound service
    /// has expired or the data does not implement fork.
    fn fork(
        &self,
        child_id: SessionId,
        options: SessionForkOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError>;
}

/// Writable Session data: the event log plus the write handle it owns.
pub trait SessionData: ReadonlySessionData {
    /// Return this data's read-only view.
    fn readonly_view(&self) -> &dyn ReadonlySessionData;

    /// Consume this data into the session library's log seam.
    fn into_session_log(self: Box<Self>) -> Box<dyn SessionLog>;
}

/// Fork parent source: the parent identity and the exclusive prefix length.
///
/// dsh `{ sessionId, endSeq }`: the backend reads the inherited prefix from
/// the parent's stored log, and the caller's seed carries the child's own
/// events from `endSeq` on as the continuation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentSource {
    /// Parent Session identity.
    pub session_id: SessionId,
    /// Exclusive parent prefix length within the child seed.
    pub end_seq: u64,
}

/// Options for [`SessionDataService::create`].
#[derive(Debug, Clone, Default)]
pub struct SessionDataCreateOptions {
    /// Initial replay or fork events, contiguous from seq 0.
    pub seed: Vec<SessionEvent>,
    /// Exact fork-inherited prefix length; required when `header.is_seeded`.
    pub inherited_event_count: u64,
    /// Fork parent: storage takes the inherited prefix from the parent's
    /// stored log and commits `[prefix, continuation]` as the child log.
    pub parent_source: Option<ParentSource>,
}

/// Child header fields a fork caller may set.
#[derive(Debug, Clone, Default)]
pub struct SessionForkMeta {
    /// Child cwd; omitted inherits the source header's cwd.
    pub cwd: Option<String>,
    /// Fork lineage, when the caller classifies the child (`subagent`,
    /// `side`, `rewind`); an ordinary fork records none and is an
    /// independent Session (dsh `2026-11-20-side-session-origin`).
    pub parent_session: Option<SessionId>,
    /// Coarse product classification for a subagent child.
    pub origin: Option<Origin>,
    /// Subagent recursion depth.
    pub delegation_depth: Option<u64>,
    /// Agent preset the child's agent is composed from.
    pub agent_preset: Option<String>,
}

/// Inputs of [`ReadonlySessionData::fork`].
#[derive(Debug, Clone)]
pub struct SessionForkOptions {
    /// Inclusive fork point: the child inherits events `[0..at]`.
    pub at: u64,
    /// Child header fields; omitted `cwd` inherits the source header's cwd.
    pub meta: Option<SessionForkMeta>,
    /// Creation timestamp stamped into the child header.
    pub created_at: i64,
}

/// Header and creation options of a fork child.
#[derive(Debug, Clone)]
pub struct BuildForkCreationResult {
    /// Seeded child header.
    pub header: SessionHeader,
    /// Child log, inherited cut, and parent source.
    pub options: SessionDataCreateOptions,
}

/// Compute the child of [`ReadonlySessionData::fork`] from the source data.
///
/// # Errors
///
/// Returns `INVALID_BOUNDARY` when `at` is not a stored event of `source`.
pub fn build_fork_creation(
    source: &dyn ReadonlySessionData,
    child_id: SessionId,
    options: SessionForkOptions,
) -> Result<BuildForkCreationResult, SessionDataError> {
    build_fork_creation_from_log(
        source.header(),
        source.events(),
        source.persisted_event_count(),
        child_id,
        options,
    )
}

/// [`build_fork_creation`] over a borrowed header and event log (the store
/// plugin's live-session fork path, where the data object is owned by the
/// Session).
///
/// # Errors
///
/// Returns `INVALID_BOUNDARY` when `at` is not a stored event of the source.
pub fn build_fork_creation_from_log(
    source_header: &SessionHeader,
    source_events: &[SessionEvent],
    persisted_event_count: Option<u64>,
    child_id: SessionId,
    options: SessionForkOptions,
) -> Result<BuildForkCreationResult, SessionDataError> {
    let events = source_events;
    let at = options.at;
    let last_seq = events.len() as u64;
    if at >= last_seq {
        let last = events
            .last()
            .map_or_else(|| "none".to_owned(), |event| event.seq.get().to_string());
        return Err(SessionDataError::ForkInvalidBoundary {
            message: format!(
                "fork boundary {at} does not exist in session \"{}\" (last seq: {last})",
                source_header.id
            ),
        });
    }
    if let Some(stored) = persisted_event_count
        && at >= stored
    {
        let last = if stored == 0 {
            "none".to_owned()
        } else {
            (stored - 1).to_string()
        };
        return Err(SessionDataError::ForkInvalidBoundary {
            message: format!(
                "fork boundary {at} is not stored in session \"{}\" (last stored seq: {last})",
                source_header.id
            ),
        });
    }
    if events
        .get(usize::try_from(at).unwrap_or(usize::MAX))
        .is_none_or(|event| event.seq.get() != at)
    {
        return Err(SessionDataError::ForkInvalidBoundary {
            message: format!(
                "fork boundary {at} does not match a contiguous event seq in session \"{}\"",
                source_header.id
            ),
        });
    }
    let meta = options.meta.unwrap_or_default();
    let end_seq = at + 1;
    // A normal fork passes no meta: its header carries neither `origin` nor
    // `parentSession` (an independent Session); only a classified child
    // records its lineage (dsh `buildForkCreation`).
    let header = SessionHeader {
        version: 4,
        id: child_id,
        created_at: options.created_at,
        cwd: meta.cwd.or_else(|| source_header.cwd.clone()),
        parent_session: meta.parent_session,
        is_seeded: true,
        origin: meta.origin,
        delegation_depth: meta.delegation_depth,
        agent_preset: meta.agent_preset,
    };
    let seed = fr_session::fork::build_fork_seed(events, at).map_err(|error| {
        SessionDataError::ForkInvalidBoundary {
            message: error.to_string(),
        }
    })?;
    Ok(BuildForkCreationResult {
        header,
        options: SessionDataCreateOptions {
            seed,
            inherited_event_count: end_seq,
            parent_source: Some(ParentSource {
                session_id: source_header.id.clone(),
                end_seq,
            }),
        },
    })
}

/// Service (`session-data`) that creates and opens [`SessionData`].
///
/// Data binds the service instance that created it for its whole lifetime.
/// Once this instance expires, because its plugin unloads or restarts, it
/// creates and opens nothing more: `create` and a provider's `open` refuse
/// with `SESSION_DATA_SERVICE_UNAVAILABLE` before any storage access.
pub trait SessionDataService: Send + Sync {
    /// Validate a new Session's header and seed and create its storage.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_DATA_SERVICE_UNAVAILABLE` once this service instance
    /// expired, before any storage access; validation or storage failures
    /// leave nothing open.
    fn create(
        &self,
        header: SessionHeader,
        options: SessionDataCreateOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError>;

    /// Open a stored Session for writing, close an interrupted final turn,
    /// and store the closers.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_DATA_SERVICE_UNAVAILABLE` once this service instance
    /// expired, before any storage access; storage and validation errors
    /// unchanged.
    fn open_write(&self, id: &SessionId) -> Result<Box<dyn SessionData>, SessionDataError>;

    /// Open a stored Session for reading: read its complete log, release the
    /// read handle, and close an interrupted final turn in memory without
    /// storing the closers.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_DATA_SERVICE_UNAVAILABLE` once this service instance
    /// expired; `SESSION_DATA_CORRUPT` when the stored log fails Session
    /// validation; other storage errors unchanged.
    fn open_read(&self, id: &SessionId) -> Result<Box<dyn ReadonlySessionData>, SessionDataError>;

    /// Register one state definition on the service.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_STATE_INVALID_PERSISTED_FORM` or
    /// `SESSION_STATE_VERSION_CONFLICT`.
    fn register(
        &self,
        registration: SessionStateRegistration,
    ) -> Result<SessionStateHandle, SessionDataError>;

    /// Read one registered state of `data` at its log end.
    fn get_state(&self, data: &dyn ReadonlySessionData, key: &str) -> Option<SessionStateEntry>;

    /// Read every selected registered state of `data` at its log end.
    fn get_states(
        &self,
        data: &dyn ReadonlySessionData,
        keys: Option<&[String]>,
    ) -> SessionStateSnapshot;

    /// Decode stored rows through the registration table.
    fn decode_checkpoint(
        &self,
        rows: &SessionStoredStateRows,
        keys: Option<&[String]>,
    ) -> Option<SessionStateSnapshot>;

    /// Install the stored rows accepted for `data` as its starting cells.
    fn restore_from_checkpoint(
        &self,
        data: &dyn ReadonlySessionData,
        rows: &SessionStoredStateRows,
    );

    /// The rows a live generation checkpoints for `data`.
    fn checkpoint_rows(&self, data: &dyn ReadonlySessionData) -> SessionStoredStateRows;

    /// Mark this service instance expired.
    fn expire(&self);

    /// Whether this service instance has expired.
    fn is_expired(&self) -> bool;
}

/// A state definition built from closures (the typed registration helper).
pub struct FnStateDefinition {
    key: String,
    init: StateInitFn,
    apply: StateApplyFn,
    state_version: Option<u64>,
    state_schema: Option<StateSchemaFn>,
}

/// The init closure of a [`FnStateDefinition`].
pub type StateInitFn = Box<dyn Fn(&SessionHeader, u64) -> Value + Send + Sync>;
/// The apply closure of a [`FnStateDefinition`].
pub type StateApplyFn = Box<dyn Fn(Value, &SessionEvent) -> Result<Value, String> + Send + Sync>;

impl std::fmt::Debug for FnStateDefinition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FnStateDefinition")
            .field("key", &self.key)
            .field("state_version", &self.state_version)
            .finish_non_exhaustive()
    }
}

impl FnStateDefinition {
    /// Builds a definition from closures.
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        init: impl Fn(&SessionHeader, u64) -> Value + Send + Sync + 'static,
        apply: impl Fn(Value, &SessionEvent) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            key: key.into(),
            init: Box::new(init),
            apply: Box::new(apply),
            state_version: None,
            state_schema: None,
        }
    }

    /// Adds the persisted form (version and validator).
    #[must_use]
    pub fn with_persisted(
        mut self,
        version: u64,
        schema: impl Fn(&Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        self.state_version = Some(version);
        self.state_schema = Some(Arc::new(schema));
        self
    }
}

impl SessionStateDefinition for FnStateDefinition {
    fn key(&self) -> &str {
        &self.key
    }

    fn init(&self, header: &SessionHeader, inherited_event_count: u64) -> Value {
        (self.init)(header, inherited_event_count)
    }

    fn apply(&self, state: Value, event: &SessionEvent) -> Result<Value, String> {
        (self.apply)(state, event)
    }

    fn state_version(&self) -> Option<u64> {
        self.state_version
    }

    fn state_schema(&self) -> Option<StateSchemaFn> {
        self.state_schema.clone()
    }
}
