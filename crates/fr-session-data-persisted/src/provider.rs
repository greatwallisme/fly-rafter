//! The persisted `SessionData` provider: in-memory Session logs stored through
//! the mounted JSONL persistence backend (dsh `session-data-persisted`).

use std::path::Path;
use std::sync::{Arc, Mutex};

use fr_session::{EventVocabulary, SessionError, SessionLog, check_session_log, repair};
use fr_session_data::{
    ReadonlyArraySessionData, ReadonlySessionData, SessionData, SessionDataCreateOptions,
    SessionDataError, SessionDataId, SessionDataService, SessionDataServiceCore,
    SessionForkOptions, SessionStateEntry, SessionStateHandle, SessionStateRegistration,
    SessionStateSnapshot, SessionStoredStateRows, append_inherited_seed_marker,
    build_fork_creation,
};
use fr_wire::event::{SessionEvent, SessionEventData, SessionHeader};
use fr_wire::ids::{SAFE_INTEGER_MAX, SessionId};

use fr_session::persist::{
    PersistError, SessionAccess, SessionPersistenceCapabilities, SessionSnapshot,
    export::serialize_session_log, read::ReadOutcome,
};

use crate::backend::{
    BackendConfig, PersistedBackend, PersistedHandle, Reservation, build_backend,
};

/// The shared read-path vocabulary aggregate (the backend's decode gate and
/// the wire declare channel share one handle).
pub type SharedVocabulary = Arc<Mutex<EventVocabulary>>;

/// The persisted `SessionData` service: creates and opens data over the JSONL
/// backend and owns the State Map.
pub struct PersistedSessionDataService {
    backend: Arc<dyn PersistedBackend>,
    core: Arc<SessionDataServiceCore>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    warn: Arc<dyn Fn(String) + Send + Sync>,
    known: SharedVocabulary,
    /// Open deletion reservations by token (dsh `reserveDeletion` →
    /// `SessionDeletionReservation`), shared across handle clones so a
    /// reservation taken through one face releases through another.
    reservations: Arc<Mutex<std::collections::HashMap<String, Box<dyn Reservation>>>>,
    /// The reservation token counter.
    reservation_counter: Arc<std::sync::atomic::AtomicU64>,
    /// The stable store identity (dsh `SessionPersistence.persistenceId`:
    /// the JSON pair `[kind, root]`).
    persistence_id: String,
}

impl std::fmt::Debug for PersistedSessionDataService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistedSessionDataService")
            .field("expired", &self.core.is_expired())
            .finish_non_exhaustive()
    }
}

impl PersistedSessionDataService {
    /// Builds the provider over `root` with the shared vocabulary, clock,
    /// and warn sink.
    ///
    /// # Errors
    ///
    /// Returns the backend build failure (an unusable root or a failed
    /// scheduler spawn).
    pub fn new(
        root: &Path,
        known: EventVocabulary,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
        warn: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Arc<Self>, PersistError> {
        Self::new_with_config(root, known, clock, warn, &BackendConfig::default())
    }

    /// Builds the provider over `root` with the selected backend config.
    ///
    /// # Errors
    ///
    /// Returns the backend build failure (an unusable root, a failed
    /// scheduler spawn, or a SQLite open refusal).
    pub fn new_with_config(
        root: &Path,
        known: EventVocabulary,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
        warn: Arc<dyn Fn(String) + Send + Sync>,
        config: &BackendConfig,
    ) -> Result<Arc<Self>, PersistError> {
        let known: SharedVocabulary = Arc::new(Mutex::new(known));
        let backend = build_backend(root, Arc::clone(&known), Arc::clone(&warn), config)?;
        let persistence_id =
            serde_json::to_string(&[config.backend.as_str(), root.to_string_lossy().as_ref()])
                .unwrap_or_default();
        Ok(Arc::new(Self {
            backend,
            core: Arc::new(SessionDataServiceCore::new()),
            clock,
            warn,
            known,
            reservations: Arc::new(Mutex::new(std::collections::HashMap::new())),
            reservation_counter: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            persistence_id,
        }))
    }

    /// The stable store identity (dsh `SessionPersistence.persistenceId`).
    #[must_use]
    pub fn persistence_id(&self) -> &str {
        &self.persistence_id
    }

    /// The service core (lifetime + State Map).
    #[must_use]
    pub const fn core(&self) -> &Arc<SessionDataServiceCore> {
        &self.core
    }

    /// The persistence backend.
    #[must_use]
    pub fn backend(&self) -> &Arc<dyn PersistedBackend> {
        &self.backend
    }

    /// The shared vocabulary handle.
    #[must_use]
    pub const fn known(&self) -> &SharedVocabulary {
        &self.known
    }

    /// The injected clock.
    #[must_use]
    pub fn clock(&self) -> i64 {
        (self.clock)()
    }

    /// The warn sink.
    #[must_use]
    pub fn warn(&self) -> &Arc<dyn Fn(String) + Send + Sync> {
        &self.warn
    }

    /// Declares plugin-owned durable event types into the shared vocabulary.
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal for a duplicate declaration.
    pub fn declare_types(&self, types: &[String]) -> Result<(), String> {
        self.backend.declare_types(types)
    }

    /// Idempotent activation-time declare.
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal for an unknown-subset collision.
    pub fn ensure_event_types(&self, types: &[String]) -> Result<(), String> {
        self.backend.ensure_event_types(types)
    }

    /// Whether the read-path vocabulary knows one event type.
    #[must_use]
    pub fn knows_type(&self, name: &str) -> bool {
        self.backend.knows_type(name)
    }

    /// Refuses an undeclared durable type with the read gate's wording.
    ///
    /// # Errors
    ///
    /// Returns the read gate's refusal wording for an unknown type.
    pub fn refuse_undeclared_type(&self, type_name: &str) -> Result<(), String> {
        if self.knows_type(type_name) {
            return Ok(());
        }
        Err(format!(
            "format v4 contains unknown event type {}",
            serde_json::to_string(type_name).unwrap_or_default()
        ))
    }

    /// Lists the stored sessions.
    ///
    /// # Errors
    ///
    /// Returns the backend listing refusal.
    pub fn list(&self) -> Result<Vec<SessionSnapshot>, PersistError> {
        self.backend.list()
    }

    /// Stats one stored session.
    ///
    /// # Errors
    ///
    /// Returns the backend stat refusal.
    pub fn stat(&self, id: &SessionId) -> Result<Option<SessionSnapshot>, PersistError> {
        self.backend.stat(id)
    }

    /// The backend's deletion capabilities (dsh
    /// `SessionPersistence.capabilities`): the JSONL backend deletes stored
    /// sessions.
    #[must_use]
    pub fn capabilities(&self) -> SessionPersistenceCapabilities {
        self.backend.capabilities()
    }

    /// Reserves one stored session for deletion (dsh `reserveDeletion`) and
    /// returns the token the reservation faces take. While the reservation
    /// is held the session's write claim and directory leases stay taken;
    /// a live session or a held reservation refuses with `AlreadyOwned`.
    ///
    /// # Errors
    ///
    /// The reservation refusals of [`fr_session::persist::reserve_deletion`].
    pub fn reserve_deletion(&self, id: &SessionId) -> Result<String, PersistError> {
        let reservation = self.backend.reserve_deletion(id)?;
        let token = format!(
            "deletion-{}",
            self.reservation_counter
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        self.reservations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(token.clone(), reservation);
        Ok(token)
    }

    /// Deletes the artifact held by reservation `token` (dsh
    /// `SessionDeletionReservation.delete`); the reservation is consumed.
    ///
    /// # Errors
    ///
    /// `NotFound` for a token no reservation holds, else the removal
    /// refusals.
    pub fn reservation_delete(&self, token: &str) -> Result<bool, PersistError> {
        self.take_reservation(token)?.delete()
    }

    /// Releases reservation `token` without deleting (dsh
    /// `SessionDeletionReservation.release`): idempotent, answering whether
    /// a reservation was held.
    pub fn reservation_release(&self, token: &str) -> bool {
        self.reservations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(token)
            .is_some_and(|reservation| {
                reservation.release();
                true
            })
    }

    fn take_reservation(&self, token: &str) -> Result<Box<dyn Reservation>, PersistError> {
        self.reservations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(token)
            .ok_or_else(|| {
                PersistError::NotFound(format!("deletion reservation \"{token}\" is not held"))
            })
    }

    /// Deletes one stored session.
    ///
    /// # Errors
    ///
    /// Returns the backend delete refusal.
    pub fn delete(&self, id: &SessionId) -> Result<bool, PersistError> {
        self.backend.delete(id)
    }

    /// Reads one stored session's balanced cold log.
    ///
    /// # Errors
    ///
    /// Returns the backend cold-read refusal.
    pub fn cold_read(&self, id: &SessionId) -> Result<Option<Arc<ReadOutcome>>, PersistError> {
        self.backend.cold_read(id)
    }

    /// Reads one stored session's cold log with its revision token.
    ///
    /// # Errors
    ///
    /// Returns the backend cold-read refusal.
    pub fn cold_read_with_revision(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError> {
        self.backend.cold_read_with_revision(id)
    }

    /// Reads one stored session's cold log without populating the cache.
    ///
    /// # Errors
    ///
    /// Returns the backend cold-read refusal.
    pub fn cold_read_with_revision_uncached(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError> {
        self.backend.cold_read_with_revision_uncached(id)
    }

    /// Serializes one stored session's balanced log as canonical JSONL text.
    ///
    /// # Errors
    ///
    /// Returns the backend cold-read or export refusal.
    pub fn export_text(&self, id: &SessionId) -> Result<Option<String>, PersistError> {
        let Some(loaded) = self.backend.cold_read(id)? else {
            return Ok(None);
        };
        let closers =
            repair::open_turn_closers(&loaded.events, repair::OpenTurnCloseCause::Interrupted)
                .map_err(|error| PersistError::Corruption(error.to_string()))?;
        let mut balanced;
        let events: &[SessionEvent] = if closers.is_empty() {
            &loaded.events
        } else {
            balanced = loaded.events.clone();
            balanced.extend(closers);
            &balanced
        };
        serialize_session_log(&loaded.meta, loaded.inherited_event_count, events).map(Some)
    }

    /// Reads one stored session's latest `request/header` snapshot.
    ///
    /// # Errors
    ///
    /// Returns the backend cold-read refusal.
    pub fn request_header(
        &self,
        id: &SessionId,
    ) -> Result<Option<fr_wire::event::EpochHeader>, PersistError> {
        let Some(loaded) = self.backend.cold_read(id)? else {
            return Ok(None);
        };
        Ok(loaded.events.iter().rev().find_map(|event| {
            if let SessionEventData::RequestHeader(data) = &event.data {
                Some(data.header.clone())
            } else {
                None
            }
        }))
    }

    /// Appends one log-only event to a stored session without constructing a
    /// live Session (the messageFeedback cold-write arm).
    ///
    /// # Errors
    ///
    /// Returns the persistence refusal family or the decode refusal text.
    pub fn cold_append(
        &self,
        id: &SessionId,
        type_name: &str,
        data_value: serde_json::Value,
    ) -> Result<u64, String> {
        let data = SessionEventData::from_parts(type_name, data_value)?;
        self.refuse_undeclared_type(type_name)?;
        let handle = self
            .backend
            .open(id, SessionAccess::Write)
            .map_err(|error| error.to_string())?;
        let outcome = (|| -> Result<u64, String> {
            let read = handle
                .read(0, SAFE_INTEGER_MAX)
                .map_err(|error| error.to_string())?;
            let seq = u64::try_from(read.events.len()).map_err(|error| error.to_string())?;
            let event = SessionEvent {
                seq: fr_wire::ids::SessionSeq::new(seq).map_err(|error| error.to_string())?,
                time: self.clock(),
                data,
                ignorable: None,
                surface_op: None,
                source_event_seqs: None,
            };
            if fr_session::surface::is_surface_eligible(&event) {
                return Err(format!(
                    "session event \"{}\" is surface-eligible and requires a surfaceOp marker",
                    event.event_type()
                ));
            }
            fr_session::admission::validate_event_data(&event)
                .map_err(|error| error.to_string())?;
            handle
                .append(std::slice::from_ref(&event))
                .map_err(|error| error.to_string())?;
            handle.flush().map_err(|error| error.to_string())?;
            Ok(seq)
        })();
        let close_failure = handle.close().err();
        let seq = outcome?;
        if let Some(error) = close_failure {
            return Err(error.to_string());
        }
        Ok(seq)
    }

    /// Routes one committed live event into the session's write handle.
    pub fn route_live(&self, id: &SessionId, event: &SessionEvent) {
        self.backend.route_live(id, event);
    }

    /// Drains and flushes one session's write handle.
    ///
    /// # Errors
    ///
    /// Returns the drain or flush failure verbatim.
    pub fn flush_session(&self, id: &SessionId) -> Result<(), PersistError> {
        self.backend.flush_session(id)
    }

    /// Appends one explicit batch through the session's write handle.
    ///
    /// # Errors
    ///
    /// Returns the append failure verbatim.
    pub fn append_suffix(
        &self,
        id: &SessionId,
        suffix: &[SessionEvent],
    ) -> Result<(), PersistError> {
        self.backend.append_suffix(id, suffix)
    }

    /// Closes one session's write handle.
    ///
    /// # Errors
    ///
    /// Returns the close failure verbatim.
    pub fn close_session(&self, id: &SessionId) -> Result<(), PersistError> {
        self.backend.close_session(id)
    }

    /// Closes every open handle and aggregates failures.
    ///
    /// # Errors
    ///
    /// Returns the aggregate disposal failure.
    pub fn close_all(&self) -> Result<(), PersistError> {
        self.backend.close_all()
    }

    /// Whether one session has a live write handle or a pending creation.
    #[must_use]
    pub fn has_writer(&self, id: &SessionId) -> bool {
        self.backend.has_writer(id)
    }

    /// The State Map checkpoint rows for one data view.
    #[must_use]
    pub fn checkpoint_rows(&self, data: &dyn ReadonlySessionData) -> SessionStoredStateRows {
        self.core.checkpoint_rows(data)
    }

    /// Mirror one registrant-pushed state into the State Map.
    ///
    /// # Errors
    ///
    /// Returns the State Map version-conflict refusal.
    pub fn push_state(
        &self,
        data: &dyn ReadonlySessionData,
        key: &str,
        state: serde_json::Value,
        seq: i64,
        state_version: u64,
    ) -> Result<(), SessionDataError> {
        self.core.push_state(data, key, state, seq, state_version)
    }

    /// Drop every State Map cell keyed by one data id.
    pub fn drop_data(&self, data_id: SessionDataId) {
        self.core.drop_data(data_id);
    }

    /// Seed the State Map from stored rows over a caller-supplied log and
    /// return the refreshed checkpoint rows (the cache's hydrate path).
    ///
    /// # Errors
    ///
    /// Returns the log validation refusal.
    pub fn hydrate(
        &self,
        rows: &SessionStoredStateRows,
        header: SessionHeader,
        inherited_event_count: u64,
        events: Vec<SessionEvent>,
    ) -> Result<SessionStoredStateRows, SessionDataError> {
        let log = check_session_log(
            header,
            events,
            inherited_event_count,
            fr_session::session::SeedMode::Snapshot,
        )?;
        let data = ReadonlyArraySessionData::new(
            log.header,
            log.events,
            log.inherited_event_count,
            Arc::clone(&self.core),
        );
        self.core.restore_from_checkpoint(&data, rows);
        let refreshed = self.core.checkpoint_rows(&data);
        self.core.drop_data(data.data_id());
        Ok(refreshed)
    }

    /// Imports one canonical JSONL session log into the backend root. The
    /// source text is not modified; an existing session id refuses.
    ///
    /// # Errors
    ///
    /// Returns the parse, validation, or persistence refusal text.
    pub fn import_jsonl(&self, text: &str) -> Result<SessionId, String> {
        let known = self
            .known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let outcome = crate::persist::read::read_log_prefix(text.as_bytes(), known)
            .map_err(|error| error.to_string())?;
        if outcome.torn_truncate_to.is_some() || !outcome.recovered_tail.is_empty() {
            return Err(
                "session import: the JSONL file has a torn tail; repair it before importing"
                    .to_owned(),
            );
        }
        let log = check_session_log(
            outcome.meta.clone(),
            outcome.events.clone(),
            outcome.inherited_event_count,
            fr_session::session::SeedMode::Snapshot,
        )
        .map_err(|error| error.to_string())?;
        let id = log.header.id.clone();
        let handle = self
            .backend
            .create(&log.header, log.inherited_event_count)
            .map_err(|error| error.to_string())?;
        let outcome = (|| -> Result<(), String> {
            if !log.events.is_empty() {
                handle
                    .append(&log.events)
                    .map_err(|error| error.to_string())?;
            }
            handle.flush().map_err(|error| error.to_string())?;
            Ok(())
        })();
        let close_failure = handle.close().err();
        outcome?;
        if let Some(error) = close_failure {
            return Err(error.to_string());
        }
        Ok(id)
    }

    /// Expires this service instance (the plugin teardown arm).
    pub fn expire(&self) {
        self.core.expire();
    }
}

impl SessionDataService for PersistedSessionDataService {
    fn create(
        &self,
        header: SessionHeader,
        options: SessionDataCreateOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        self.core.assert_live(&header.id)?;
        let mut log = check_session_log(
            header,
            options.seed.clone(),
            options.inherited_event_count,
            fr_session::session::SeedMode::Snapshot,
        )?;
        let handle = self.create_handle(&mut log, options.parent_source.as_ref())?;
        Ok(Box::new(PersistedSessionData::new(
            log,
            Arc::new(self.clone_handle()),
            handle,
            0,
        )))
    }

    fn open_write(&self, id: &SessionId) -> Result<Box<dyn SessionData>, SessionDataError> {
        self.core.assert_live(id)?;
        let handle = self
            .backend
            .open(id, SessionAccess::Write)
            .map_err(persist_to_data_error)?;
        let log = match prepare_write_log(handle.as_ref()) {
            Ok(log) => log,
            Err(error) => {
                let _ = handle.close();
                return Err(error);
            }
        };
        let stored_count = log.events.len();
        Ok(Box::new(PersistedSessionData::new(
            log,
            Arc::new(self.clone_handle()),
            handle,
            stored_count,
        )))
    }

    fn open_read(&self, id: &SessionId) -> Result<Box<dyn ReadonlySessionData>, SessionDataError> {
        self.core.assert_live(id)?;
        let handle = self
            .backend
            .open(id, SessionAccess::Read)
            .map_err(persist_to_data_error)?;
        let read = match handle.read(0, SAFE_INTEGER_MAX) {
            Ok(read) => read,
            Err(error) => {
                let _ = handle.close();
                return Err(persist_to_data_error(error));
            }
        };
        let _ = handle.close();
        let stored = read.events;
        let mut events = stored.clone();
        let closers = repair::interrupted_turn_closers(&stored).map_err(|error| {
            SessionDataError::Corrupt {
                message: error.to_string(),
            }
        })?;
        events.extend(closers);
        let log = check_session_log(
            handle.header().clone(),
            events,
            handle.inherited_event_count(),
            fr_session::session::SeedMode::Snapshot,
        )
        .map_err(|error| SessionDataError::Corrupt {
            message: error.to_string(),
        })?;
        Ok(Box::new(ReadonlyPersistedSessionData::new(
            log,
            Arc::new(self.clone_handle()),
            Some(u64::try_from(stored.len()).unwrap_or(u64::MAX)),
        )))
    }

    fn register(
        &self,
        registration: SessionStateRegistration,
    ) -> Result<SessionStateHandle, SessionDataError> {
        self.core.register(&registration)
    }

    fn get_state(&self, data: &dyn ReadonlySessionData, key: &str) -> Option<SessionStateEntry> {
        self.core.get_state(data, key)
    }

    fn get_states(
        &self,
        data: &dyn ReadonlySessionData,
        keys: Option<&[String]>,
    ) -> SessionStateSnapshot {
        self.core.get_states(data, keys)
    }

    fn decode_checkpoint(
        &self,
        rows: &SessionStoredStateRows,
        keys: Option<&[String]>,
    ) -> Option<SessionStateSnapshot> {
        self.core.decode_checkpoint(rows, keys)
    }

    fn restore_from_checkpoint(
        &self,
        data: &dyn ReadonlySessionData,
        rows: &SessionStoredStateRows,
    ) {
        self.core.restore_from_checkpoint(data, rows);
    }

    fn checkpoint_rows(&self, data: &dyn ReadonlySessionData) -> SessionStoredStateRows {
        self.core.checkpoint_rows(data)
    }

    fn expire(&self) {
        self.core.expire();
    }

    fn is_expired(&self) -> bool {
        self.core.is_expired()
    }
}

impl PersistedSessionDataService {
    /// Clones the service handle for one data object (the service is always
    /// owned by an `Arc` in production; this helper keeps the data's bound
    /// service identity).
    fn clone_handle(&self) -> ServiceHandle {
        ServiceHandle {
            backend: Arc::clone(&self.backend),
            core: Arc::clone(&self.core),
            clock: Arc::clone(&self.clock),
            warn: Arc::clone(&self.warn),
            known: Arc::clone(&self.known),
        }
    }

    fn create_handle(
        &self,
        log: &mut fr_session::CheckSessionLogResult,
        parent: Option<&fr_session_data::ParentSource>,
    ) -> Result<Box<dyn PersistedHandle>, SessionDataError> {
        create_backend_handle(&self.backend, log, parent)
    }
}

fn create_backend_handle(
    backend: &Arc<dyn PersistedBackend>,
    log: &mut fr_session::CheckSessionLogResult,
    parent: Option<&fr_session_data::ParentSource>,
) -> Result<Box<dyn PersistedHandle>, SessionDataError> {
    if let Some(parent) = parent {
        prepare_fork_log(backend, log, parent)?;
        let inherited = usize::try_from(log.inherited_event_count).unwrap_or(usize::MAX);
        let continuation = log.events.get(inherited..).unwrap_or(&[]).to_vec();
        backend
            .create_fork(
                &log.header,
                log.inherited_event_count,
                parent,
                &continuation,
            )
            .map_err(persist_to_data_error)
    } else {
        backend
            .create(&log.header, log.inherited_event_count)
            .map_err(persist_to_data_error)
    }
}

/// The service state a data object binds: the same backend, core, clock,
/// warn sink, and vocabulary as the creating service instance.
pub struct ServiceHandle {
    backend: Arc<dyn PersistedBackend>,
    core: Arc<SessionDataServiceCore>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    warn: Arc<dyn Fn(String) + Send + Sync>,
    known: SharedVocabulary,
}

impl std::fmt::Debug for ServiceHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceHandle")
            .field("expired", &self.core.is_expired())
            .finish_non_exhaustive()
    }
}

impl ServiceHandle {
    fn create(
        &self,
        header: SessionHeader,
        options: SessionDataCreateOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        self.core.assert_live(&header.id)?;
        let mut log = check_session_log(
            header,
            options.seed,
            options.inherited_event_count,
            fr_session::session::SeedMode::Snapshot,
        )?;
        let handle =
            create_backend_handle(&self.backend, &mut log, options.parent_source.as_ref())?;
        Ok(Box::new(PersistedSessionData::new(
            log,
            Arc::new(self.clone_handle()),
            handle,
            0,
        )))
    }

    fn clone_handle(&self) -> Self {
        Self {
            backend: Arc::clone(&self.backend),
            core: Arc::clone(&self.core),
            clock: Arc::clone(&self.clock),
            warn: Arc::clone(&self.warn),
            known: Arc::clone(&self.known),
        }
    }
}

/// Read-only persisted Session data: a snapshot taken at open.
pub struct ReadonlyPersistedSessionData {
    id: SessionDataId,
    header: SessionHeader,
    inherited_event_count: u64,
    events: Vec<SessionEvent>,
    service: Arc<ServiceHandle>,
    persisted_event_count: Option<u64>,
    writable: bool,
}

impl std::fmt::Debug for ReadonlyPersistedSessionData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadonlyPersistedSessionData")
            .field("id", &self.id)
            .field("session", &self.header.id)
            .field("events", &self.events.len())
            .field("writable", &self.writable)
            .finish_non_exhaustive()
    }
}

impl ReadonlyPersistedSessionData {
    fn new(
        log: fr_session::CheckSessionLogResult,
        service: Arc<ServiceHandle>,
        persisted_event_count: Option<u64>,
    ) -> Self {
        Self {
            id: SessionDataId::next(),
            header: log.header,
            inherited_event_count: log.inherited_event_count,
            events: log.events,
            service,
            persisted_event_count,
            writable: false,
        }
    }

    fn new_writable(log: fr_session::CheckSessionLogResult, service: Arc<ServiceHandle>) -> Self {
        Self {
            id: SessionDataId::next(),
            header: log.header,
            inherited_event_count: log.inherited_event_count,
            events: log.events,
            service,
            persisted_event_count: None,
            writable: true,
        }
    }

    fn append_checked(&mut self, events: &[SessionEvent]) -> Result<(), SessionDataError> {
        if !self.writable {
            return Err(SessionDataError::read_only(&self.header.id));
        }
        self.events.extend(events.iter().cloned());
        Ok(())
    }

    fn fork_impl(
        &self,
        child_id: SessionId,
        options: SessionForkOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        let creation = build_fork_creation(self, child_id, options)?;
        self.service.create(creation.header, creation.options)
    }
}

impl SessionLog for ReadonlyPersistedSessionData {
    fn log_id(&self) -> u64 {
        self.id.get()
    }

    fn is_writable(&self) -> bool {
        self.writable
    }

    fn header(&self) -> &SessionHeader {
        &self.header
    }

    fn inherited_event_count(&self) -> u64 {
        self.inherited_event_count
    }

    fn seq(&self) -> u64 {
        self.events.len() as u64
    }

    fn events(&self) -> &[SessionEvent] {
        &self.events
    }

    fn append(&mut self, events: &[SessionEvent]) -> Result<(), SessionError> {
        self.append_checked(events)
            .map_err(|error| SessionError::Other(format!("{}: {}", error.code(), error.message())))
    }

    fn flush(&mut self) -> Result<(), SessionError> {
        Ok(())
    }

    fn close(&mut self) -> Result<(), SessionError> {
        Ok(())
    }
}

impl ReadonlySessionData for ReadonlyPersistedSessionData {
    fn data_id(&self) -> SessionDataId {
        self.id
    }

    fn persisted_event_count(&self) -> Option<u64> {
        self.persisted_event_count
    }

    fn get_state(&self, key: &str) -> Option<SessionStateEntry> {
        self.service.core.get_state(self, key)
    }

    fn get_states(&self, keys: Option<&[String]>) -> SessionStateSnapshot {
        self.service.core.get_states(self, keys)
    }

    fn fork(
        &self,
        child_id: SessionId,
        options: SessionForkOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        self.fork_impl(child_id, options)
    }
}

impl SessionData for ReadonlyPersistedSessionData {
    fn readonly_view(&self) -> &dyn ReadonlySessionData {
        self
    }

    fn into_session_log(self: Box<Self>) -> Box<dyn SessionLog> {
        self
    }
}

/// Writable persisted Session data: the read-only data plus its write handle.
pub struct PersistedSessionData {
    inner: ReadonlyPersistedSessionData,
    handle: Box<dyn PersistedHandle>,
    stored_count: usize,
}

impl std::fmt::Debug for PersistedSessionData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistedSessionData")
            .field("inner", &self.inner)
            .field("stored_count", &self.stored_count)
            .finish_non_exhaustive()
    }
}

impl PersistedSessionData {
    fn new(
        log: fr_session::CheckSessionLogResult,
        service: Arc<ServiceHandle>,
        handle: Box<dyn PersistedHandle>,
        stored_count: usize,
    ) -> Self {
        Self {
            inner: ReadonlyPersistedSessionData::new_writable(log, service),
            handle,
            stored_count,
        }
    }
}

impl SessionLog for PersistedSessionData {
    fn log_id(&self) -> u64 {
        self.inner.data_id().get()
    }

    fn is_writable(&self) -> bool {
        true
    }

    fn header(&self) -> &SessionHeader {
        self.inner.header()
    }

    fn inherited_event_count(&self) -> u64 {
        self.inner.inherited_event_count()
    }

    fn seq(&self) -> u64 {
        self.inner.seq()
    }

    fn events(&self) -> &[SessionEvent] {
        self.inner.events()
    }

    fn append(&mut self, events: &[SessionEvent]) -> Result<(), SessionError> {
        self.inner.append(events)
    }

    fn flush(&mut self) -> Result<(), SessionError> {
        let suffix = self.inner.events[self.stored_count..].to_vec();
        if suffix.is_empty() {
            return Ok(());
        }
        self.handle
            .append(&suffix)
            .map_err(|error| SessionError::Other(error.to_string()))?;
        self.stored_count += suffix.len();
        Ok(())
    }

    fn close(&mut self) -> Result<(), SessionError> {
        self.handle
            .close()
            .map_err(|error| SessionError::Other(error.to_string()))
    }
}

impl ReadonlySessionData for PersistedSessionData {
    fn data_id(&self) -> SessionDataId {
        self.inner.data_id()
    }

    fn persisted_event_count(&self) -> Option<u64> {
        self.inner.persisted_event_count()
    }

    fn get_state(&self, key: &str) -> Option<SessionStateEntry> {
        self.inner.get_state(key)
    }

    fn get_states(&self, keys: Option<&[String]>) -> SessionStateSnapshot {
        self.inner.get_states(keys)
    }

    fn fork(
        &self,
        child_id: SessionId,
        options: SessionForkOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        self.inner.fork_impl(child_id, options)
    }
}

impl SessionData for PersistedSessionData {
    fn readonly_view(&self) -> &dyn ReadonlySessionData {
        &self.inner
    }

    fn into_session_log(self: Box<Self>) -> Box<dyn SessionLog> {
        self
    }
}

/// Reads a write-opened handle's log, closes an interrupted final turn,
/// stores the closers and the restore marker, and returns the validated log.
fn prepare_write_log(
    handle: &dyn PersistedHandle,
) -> Result<fr_session::CheckSessionLogResult, SessionDataError> {
    let read = handle
        .read(0, SAFE_INTEGER_MAX)
        .map_err(persist_to_data_error)?;
    let closers = repair::interrupted_turn_closers(&read.events).map_err(|error| {
        SessionDataError::Other {
            message: error.to_string(),
        }
    })?;
    if !closers.is_empty() {
        handle.append(&closers).map_err(persist_to_data_error)?;
    }
    let mut events = read.events;
    events.extend(closers);
    let stored_prefix = events.len();
    let log = check_session_log(
        handle.header().clone(),
        events,
        handle.inherited_event_count(),
        fr_session::session::SeedMode::Restore,
    )?;
    let start = stored_prefix.min(log.events.len());
    let suffix = &log.events[start..];
    if !suffix.is_empty() {
        handle.append(suffix).map_err(persist_to_data_error)?;
    }
    Ok(log)
}

/// The fork arm of `create` (dsh `createData` over backend `create`): check
/// the fork source before any storage access, take the inherited prefix from
/// the parent's stored log, keep the child's own events as the continuation
/// from `endSeq` on, append the inherited marker, and replay the complete
/// child log before any byte is stored.
fn prepare_fork_log(
    backend: &Arc<dyn PersistedBackend>,
    log: &mut fr_session::CheckSessionLogResult,
    parent: &fr_session_data::ParentSource,
) -> Result<(), SessionDataError> {
    check_fork_source(log.header.is_seeded, log.inherited_event_count, parent)?;
    let prefix = stored_fork_prefix(backend, parent)?;
    // JS `slice(endSeq)` semantics: a seed shorter than the inherited prefix
    // leaves an empty continuation instead of panicking (dsh `checkForkSource`
    // only asserts the continuation is contiguous from `endSeq`).
    let continuation = if prefix.len() <= log.events.len() {
        log.events.split_off(prefix.len())
    } else {
        Vec::new()
    };
    log.events = prefix;
    log.events.extend(continuation);
    append_inherited_seed_marker(&log.header, &mut log.events, log.inherited_event_count);
    *log = check_session_log(
        log.header.clone(),
        log.events.clone(),
        log.inherited_event_count,
        fr_session::session::SeedMode::Snapshot,
    )?;
    Ok(())
}

/// The parent's stored events `[0..endSeq)` for a fork (dsh JSONL
/// `forkPrefix`): an open parent writer is flushed first so its accepted
/// events are stored, then the parent must exist with at least `endSeq`
/// stored events.
///
/// # Errors
///
/// [`SessionDataError::ForkParentNotFound`] for a missing parent,
/// [`SessionDataError::ForkPrefixNotPersisted`] for a short one.
fn stored_fork_prefix(
    backend: &Arc<dyn PersistedBackend>,
    parent: &fr_session_data::ParentSource,
) -> Result<Vec<SessionEvent>, SessionDataError> {
    if backend.has_writer(&parent.session_id) {
        backend
            .flush_session(&parent.session_id)
            .map_err(persist_to_data_error)?;
    }
    let stored = backend
        .cold_read(&parent.session_id)
        .map_err(persist_to_data_error)?;
    let Some(stored) = stored else {
        return Err(SessionDataError::ForkParentNotFound {
            message: format!(
                "session \"{}\" is not persisted; a fork cannot inherit from it",
                parent.session_id
            ),
        });
    };
    let stored_count = u64::try_from(stored.events.len()).unwrap_or(u64::MAX);
    if stored_count < parent.end_seq {
        return Err(SessionDataError::ForkPrefixNotPersisted {
            message: format!(
                "session \"{}\" is not persisted through {} events (stored: {stored_count})",
                parent.session_id, parent.end_seq
            ),
        });
    }
    let end = usize::try_from(parent.end_seq).unwrap_or(usize::MAX);
    Ok(stored.events[..end].to_vec())
}

/// dsh `checkForkSource` (`storage-contract.ts:106-133`): a seeded child's
/// inherited event count must equal its parent source's `endSeq`; the check
/// precedes every storage access so a mismatch never depends on the parent.
fn check_fork_source(
    seeded: bool,
    inherited_event_count: u64,
    parent: &fr_session_data::ParentSource,
) -> Result<(), SessionDataError> {
    if seeded && inherited_event_count != parent.end_seq {
        return Err(SessionDataError::ForkInheritedCountMismatch {
            message: format!(
                "fork of session \"{}\" inherits {inherited_event_count} events but its parent \
                 source ends at seq {}",
                parent.session_id, parent.end_seq
            ),
        });
    }
    Ok(())
}

fn persist_to_data_error(error: PersistError) -> SessionDataError {
    match error {
        PersistError::Corruption(message) => SessionDataError::Corrupt { message },
        other => SessionDataError::Other {
            message: other.to_string(),
        },
    }
}
