//! The persistence backend seam the provider composes.
//!
//! The JSONL+zstd backend (`fr_session::persist::JsonlBackend`) and the
//! SQLite backend (`crate::sqlite::SqliteBackend`) implement one trait so
//! the provider's data-layer logic stays backend-agnostic.

use std::path::Path;
use std::sync::Arc;

use fr_session::persist::read::ReadOutcome;
use fr_session::persist::{
    DeletionReservation, HandleRead, JsonlBackend, JsonlCompression, JsonlSessionHandle,
    PersistError, SessionAccess, SessionPersistenceCapabilities, SessionSnapshot,
};
use fr_session_data::ParentSource;
use fr_wire::event::{SessionEvent, SessionHeader};
use fr_wire::ids::SessionId;

use crate::provider::SharedVocabulary;

/// One open session handle over a persistence backend.
pub trait PersistedHandle: Send + Sync {
    /// The immutable stored header.
    fn header(&self) -> &SessionHeader;
    /// The exact fork-inherited prefix length.
    fn inherited_event_count(&self) -> u64;
    /// Reads a slice of the valid contiguous logical log.
    ///
    /// # Errors
    ///
    /// Returns the backend's read refusals.
    fn read(&self, offset: u64, length: u64) -> Result<HandleRead, PersistError>;
    /// Appends one contiguous batch continuing the current logical end.
    ///
    /// # Errors
    ///
    /// Returns the backend's append refusals.
    fn append(&self, events: &[SessionEvent]) -> Result<(), PersistError>;
    /// The durability barrier (materializes an empty created session).
    ///
    /// # Errors
    ///
    /// Returns the backend's flush refusals.
    fn flush(&self) -> Result<(), PersistError>;
    /// Releases the handle (idempotent).
    ///
    /// # Errors
    ///
    /// Returns the backend's close refusals.
    fn close(&self) -> Result<(), PersistError>;
}

/// One held deletion reservation.
pub trait Reservation: Send {
    /// Deletes the reserved artifact, consuming the reservation.
    ///
    /// # Errors
    ///
    /// Returns the backend's removal refusals.
    fn delete(self: Box<Self>) -> Result<bool, PersistError>;
    /// Releases the reservation without deleting.
    fn release(self: Box<Self>);
}

/// The persistence backend the provider composes.
pub trait PersistedBackend: Send + Sync {
    /// Creates a new stored session and takes its write ownership.
    ///
    /// # Errors
    ///
    /// Returns the backend's creation refusals.
    fn create(
        &self,
        header: &SessionHeader,
        inherited_event_count: u64,
    ) -> Result<Box<dyn PersistedHandle>, PersistError>;
    /// Creates a fork child whose inherited prefix is shared with `parent`
    /// and whose own events are `continuation`.
    ///
    /// # Errors
    ///
    /// Returns the backend's fork-creation refusals.
    fn create_fork(
        &self,
        header: &SessionHeader,
        inherited_event_count: u64,
        parent: &ParentSource,
        continuation: &[SessionEvent],
    ) -> Result<Box<dyn PersistedHandle>, PersistError>;
    /// Opens an existing stored session for `access`.
    ///
    /// # Errors
    ///
    /// Returns the backend's open refusals.
    fn open(
        &self,
        id: &SessionId,
        access: SessionAccess,
    ) -> Result<Box<dyn PersistedHandle>, PersistError>;
    /// Lists the stored sessions.
    ///
    /// # Errors
    ///
    /// Returns the backend's listing refusals.
    fn list(&self) -> Result<Vec<SessionSnapshot>, PersistError>;
    /// Stats one stored session.
    ///
    /// # Errors
    ///
    /// Returns the backend's stat refusals.
    fn stat(&self, id: &SessionId) -> Result<Option<SessionSnapshot>, PersistError>;
    /// Deletes one stored session.
    ///
    /// # Errors
    ///
    /// Returns the backend's delete refusals.
    fn delete(&self, id: &SessionId) -> Result<bool, PersistError>;
    /// Reads one stored session's balanced cold log.
    ///
    /// # Errors
    ///
    /// Returns the backend's cold-read refusals.
    fn cold_read(&self, id: &SessionId) -> Result<Option<Arc<ReadOutcome>>, PersistError>;
    /// Reads one stored session's cold log with its revision token.
    ///
    /// # Errors
    ///
    /// Returns the backend's cold-read refusals.
    fn cold_read_with_revision(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError>;
    /// Reads one stored session's cold log without populating a cache.
    ///
    /// # Errors
    ///
    /// Returns the backend's cold-read refusals.
    fn cold_read_with_revision_uncached(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError>;
    /// Routes one committed live event into the session's write handle.
    fn route_live(&self, id: &SessionId, event: &SessionEvent);
    /// Drains and flushes one session's write handle.
    ///
    /// # Errors
    ///
    /// Returns the backend's flush refusals.
    fn flush_session(&self, id: &SessionId) -> Result<(), PersistError>;
    /// Appends one explicit batch through the session's write handle.
    ///
    /// # Errors
    ///
    /// Returns the backend's append refusals.
    fn append_suffix(&self, id: &SessionId, suffix: &[SessionEvent]) -> Result<(), PersistError>;
    /// Closes one session's write handle.
    ///
    /// # Errors
    ///
    /// Returns the backend's close refusals.
    fn close_session(&self, id: &SessionId) -> Result<(), PersistError>;
    /// Closes every open handle and aggregates failures.
    ///
    /// # Errors
    ///
    /// Returns the aggregate disposal failure.
    fn close_all(&self) -> Result<(), PersistError>;
    /// Whether one session has a live write handle or a pending creation.
    fn has_writer(&self, id: &SessionId) -> bool;
    /// The backend's deletion capabilities.
    fn capabilities(&self) -> SessionPersistenceCapabilities;
    /// Reserves one stored session for deletion.
    ///
    /// # Errors
    ///
    /// Returns the backend's reservation refusals.
    fn reserve_deletion(&self, id: &SessionId) -> Result<Box<dyn Reservation>, PersistError>;
    /// Declares plugin-owned durable event types.
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal text.
    fn declare_types(&self, types: &[String]) -> Result<(), String>;
    /// Idempotent activation-time declare.
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal text.
    fn ensure_event_types(&self, types: &[String]) -> Result<(), String>;
    /// Whether the read-path vocabulary knows one event type.
    fn knows_type(&self, name: &str) -> bool;
    /// Runs one cold-archive pass over idle sessions (internal capability).
    ///
    /// # Errors
    ///
    /// Returns the backend's maintenance refusal.
    fn run_archive_pass(&self, _now: i64) -> Result<(), PersistError> {
        Ok(())
    }
    /// Compacts the store (internal capability; SQLite `VACUUM`).
    ///
    /// # Errors
    ///
    /// Returns the backend's compaction refusal.
    fn compact_storage(&self) -> Result<(), PersistError> {
        Err(PersistError::Unsupported(
            "this session persistence backend does not support compaction".to_owned(),
        ))
    }
}

/// The selected persistence backend kind (row config `backend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendKind {
    /// The default v4 JSONL+zstd backend.
    #[default]
    Zstd,
    /// The SQLite event-row backend (dsh `session-persistence-sqlite`).
    Sqlite,
}

impl BackendKind {
    /// The wire word of the backend kind (the dsh store kind).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Zstd => "zstd",
            Self::Sqlite => "sqlite",
        }
    }
}

/// SQLite backend settings (row config `sqlite`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteSettings {
    /// Busy handler wait for a locked database, in milliseconds.
    pub busy_timeout_ms: u64,
    /// What an open does when the database cannot be used.
    pub recovery: RecoveryMode,
    /// Days of inactivity before archiving; `0` disables archiving.
    pub cold_after_days: u32,
    /// Physical `data` encoding for new event rows.
    pub compression: JsonlCompression,
    /// Concurrent filesystem reads for legacy metadata and routing records.
    pub list_concurrency: usize,
}

impl Default for SqliteSettings {
    fn default() -> Self {
        Self {
            busy_timeout_ms: 5_000,
            recovery: RecoveryMode::Replace,
            cold_after_days: 30,
            compression: JsonlCompression::Zstd,
            list_concurrency: 3,
        }
    }
}

/// What an open does when the SQLite database cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecoveryMode {
    /// Move the damaged file aside and start an empty database.
    #[default]
    Replace,
    /// Refuse and leave the storage root for repair.
    Report,
}

/// The provider's backend configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackendConfig {
    /// The selected backend.
    pub backend: BackendKind,
    /// Physical encoding for the JSONL backend and SQLite event rows.
    pub compression: JsonlCompression,
    /// Listing concurrency for the JSONL backend.
    pub list_concurrency: usize,
    /// SQLite-specific settings.
    pub sqlite: SqliteSettings,
}

/// Builds the configured backend over `root`.
///
/// # Errors
///
/// Returns the backend build failure (an unusable root, a failed scheduler
/// spawn, or a SQLite open refusal).
pub fn build_backend(
    root: &Path,
    known: SharedVocabulary,
    warn: Arc<dyn Fn(String) + Send + Sync>,
    config: &BackendConfig,
) -> Result<Arc<dyn PersistedBackend>, PersistError> {
    match config.backend {
        BackendKind::Zstd => {
            let backend = JsonlBackend::builder(root, known)
                .compression(config.compression)
                .list_concurrency(config.list_concurrency)
                .warn_hook(warn)
                .build()?;
            Ok(Arc::new(JsonlBackendAdapter { inner: backend }))
        }
        BackendKind::Sqlite => {
            let backend = crate::sqlite::SqliteBackend::new(
                root,
                known,
                warn,
                config.sqlite,
                config.compression,
            )?;
            Ok(backend)
        }
    }
}

/// The JSONL backend adapter implementing the shared seam.
struct JsonlBackendAdapter {
    inner: Arc<JsonlBackend>,
}

impl PersistedBackend for JsonlBackendAdapter {
    fn create(
        &self,
        header: &SessionHeader,
        inherited_event_count: u64,
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        Ok(Box::new(self.inner.create(header, inherited_event_count)?))
    }

    fn create_fork(
        &self,
        header: &SessionHeader,
        inherited_event_count: u64,
        _parent: &ParentSource,
        _continuation: &[SessionEvent],
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        Ok(Box::new(self.inner.create(header, inherited_event_count)?))
    }

    fn open(
        &self,
        id: &SessionId,
        access: SessionAccess,
    ) -> Result<Box<dyn PersistedHandle>, PersistError> {
        Ok(Box::new(self.inner.open(id, access)?))
    }

    fn list(&self) -> Result<Vec<SessionSnapshot>, PersistError> {
        self.inner.list()
    }

    fn stat(&self, id: &SessionId) -> Result<Option<SessionSnapshot>, PersistError> {
        self.inner.stat(id)
    }

    fn delete(&self, id: &SessionId) -> Result<bool, PersistError> {
        self.inner.delete(id)
    }

    fn cold_read(&self, id: &SessionId) -> Result<Option<Arc<ReadOutcome>>, PersistError> {
        self.inner.cold_read(id)
    }

    fn cold_read_with_revision(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError> {
        self.inner.cold_read_with_revision(id)
    }

    fn cold_read_with_revision_uncached(
        &self,
        id: &SessionId,
    ) -> Result<Option<(Arc<ReadOutcome>, String)>, PersistError> {
        self.inner.cold_read_with_revision_uncached(id)
    }

    fn route_live(&self, id: &SessionId, event: &SessionEvent) {
        self.inner.route_live(id, event);
    }

    fn flush_session(&self, id: &SessionId) -> Result<(), PersistError> {
        self.inner.flush_session(id)
    }

    fn append_suffix(&self, id: &SessionId, suffix: &[SessionEvent]) -> Result<(), PersistError> {
        self.inner.append_suffix(id, suffix)
    }

    fn close_session(&self, id: &SessionId) -> Result<(), PersistError> {
        self.inner.close_session(id)
    }

    fn close_all(&self) -> Result<(), PersistError> {
        self.inner.close_all()
    }

    fn has_writer(&self, id: &SessionId) -> bool {
        self.inner.has_writer(id)
    }

    fn capabilities(&self) -> SessionPersistenceCapabilities {
        SessionPersistenceCapabilities::DELETING
    }

    fn reserve_deletion(&self, id: &SessionId) -> Result<Box<dyn Reservation>, PersistError> {
        let reservation = fr_session::persist::reserve_deletion(&self.inner, id)?;
        Ok(Box::new(JsonlReservation { inner: reservation }))
    }

    fn declare_types(&self, types: &[String]) -> Result<(), String> {
        self.inner
            .declare_types(types)
            .map_err(|error| error.to_string())
    }

    fn ensure_event_types(&self, types: &[String]) -> Result<(), String> {
        self.inner
            .ensure_event_types(types)
            .map_err(|error| error.to_string())
    }

    fn knows_type(&self, name: &str) -> bool {
        self.inner.knows_type(name)
    }

    fn run_archive_pass(&self, _now: i64) -> Result<(), PersistError> {
        Ok(())
    }

    fn compact_storage(&self) -> Result<(), PersistError> {
        Err(PersistError::Unsupported(
            "this session persistence backend does not support compaction".to_owned(),
        ))
    }
}

struct JsonlReservation {
    inner: DeletionReservation,
}

impl Reservation for JsonlReservation {
    fn delete(self: Box<Self>) -> Result<bool, PersistError> {
        self.inner.delete()
    }

    fn release(self: Box<Self>) {
        self.inner.release();
    }
}

impl PersistedHandle for JsonlSessionHandle {
    fn header(&self) -> &SessionHeader {
        self.header()
    }

    fn inherited_event_count(&self) -> u64 {
        self.inherited_event_count()
    }

    fn read(&self, offset: u64, length: u64) -> Result<HandleRead, PersistError> {
        self.read(offset, length)
    }

    fn append(&self, events: &[SessionEvent]) -> Result<(), PersistError> {
        self.append(events)
    }

    fn flush(&self) -> Result<(), PersistError> {
        self.flush()
    }

    fn close(&self) -> Result<(), PersistError> {
        self.close()
    }
}
