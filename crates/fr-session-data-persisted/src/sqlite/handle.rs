//! One `SessionHandle` over a logical SQLite event stream (dsh
//! `SqliteSessionHandle`).

use std::sync::{Arc, Mutex};

use fr_session::persist::{HandleRead, PersistError, SessionAccess};
use fr_wire::event::{SessionEvent, SessionHeader};

use super::backend::{SqliteBackend, WriteLease};

/// Live events that start a write before the batch window elapses.
const LIVE_WRITE_BATCH_MAX_EVENTS: usize = 256;

/// The mutable per-handle state.
pub(super) struct HandleState {
    /// Whether the handle is closed.
    pub(super) closed: bool,
    /// Admitted live events awaiting a durable write.
    pub(super) live: Vec<SessionEvent>,
    /// The held cross-process write lease.
    pub(super) lease: Option<WriteLease>,
    /// The number of events durably stored for this Session.
    pub(super) stored_count: u64,
}

/// The shared handle inner.
pub(super) struct SqliteHandleInner {
    /// The owning backend.
    pub(super) backend: Arc<SqliteBackend>,
    /// The immutable stored header.
    pub(super) header: SessionHeader,
    /// Read or write access.
    pub(super) access: SessionAccess,
    /// The exact inherited prefix length.
    pub(super) inherited_event_count: u64,
    /// Whether this handle was created (not opened).
    pub(super) created: bool,
    /// The mutable state.
    pub(super) state: Mutex<HandleState>,
}

impl std::fmt::Debug for SqliteHandleInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteHandleInner")
            .field("id", &self.header.id)
            .field("access", &self.access)
            .finish_non_exhaustive()
    }
}

impl SqliteHandleInner {
    /// Builds one handle inner.
    pub(super) fn new(
        backend: Arc<SqliteBackend>,
        header: SessionHeader,
        access: SessionAccess,
        inherited_event_count: u64,
        created: bool,
        stored_count: u64,
        lease: Option<WriteLease>,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend,
            header,
            access,
            inherited_event_count,
            created,
            state: Mutex::new(HandleState {
                closed: false,
                live: Vec::new(),
                lease,
                stored_count,
            }),
        })
    }

    fn closed_error(&self) -> PersistError {
        PersistError::HandleClosed(format!(
            "session \"{}\" handle is closed",
            self.header.id.as_str()
        ))
    }

    fn ensure_lease(&self, state: &mut HandleState) -> Result<(), PersistError> {
        if self.access != SessionAccess::Write || state.lease.is_some() {
            return Ok(());
        }
        let lease = self
            .backend
            .acquire_write_lease(&self.header, self.created)?;
        state.lease = Some(lease);
        Ok(())
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the handle state lock serializes the durable append and stored-count update"
    )]
    pub(super) fn append(&self, events: &[SessionEvent]) -> Result<(), PersistError> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(self.closed_error());
        }
        if self.access != SessionAccess::Write {
            return Err(PersistError::ReadOnly(format!(
                "session \"{}\" is opened read-only",
                self.header.id.as_str()
            )));
        }
        self.append_locked(&mut state, events)
    }

    fn append_locked(
        &self,
        state: &mut HandleState,
        events: &[SessionEvent],
    ) -> Result<(), PersistError> {
        if events.is_empty() {
            return Ok(());
        }
        let stored = state.stored_count;
        let first = events[0].seq.get();
        let to_append: Vec<SessionEvent> = if first == stored {
            events.to_vec()
        } else if first == 0 && events.len() as u64 >= stored {
            if stored > 0 {
                let stored_events = self.backend.read_events(&self.header, 0, stored)?;
                if stored_events.events.len() as u64 != stored
                    || stored_events.events
                        != events[..usize::try_from(stored).unwrap_or(usize::MAX)]
                {
                    return Err(PersistError::InvalidInput(format!(
                        "session \"{}\": append batch does not match the stored prefix",
                        self.header.id.as_str()
                    )));
                }
            }
            events[usize::try_from(stored).unwrap_or(usize::MAX)..].to_vec()
        } else {
            return Err(PersistError::InvalidInput(format!(
                "session \"{}\": append batch does not continue the stored log at seq {stored} (got {first})",
                self.header.id.as_str()
            )));
        };
        if to_append.is_empty() {
            return Ok(());
        }
        self.ensure_lease(state)?;
        self.backend.append_events(&self.header, &to_append)?;
        state.stored_count = state
            .stored_count
            .saturating_add(u64::try_from(to_append.len()).unwrap_or(u64::MAX));
        Ok(())
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the handle state lock serializes the durable append and stored-count update"
    )]
    pub(super) fn drain_live(&self) -> Result<(), PersistError> {
        let mut state = lock(&self.state);
        if state.closed {
            return Ok(());
        }
        let live = std::mem::take(&mut state.live);
        if live.is_empty() {
            return Ok(());
        }
        if let Err(error) = self.append_locked(&mut state, &live) {
            let mut retained = live;
            retained.extend(std::mem::take(&mut state.live));
            state.live = retained;
            return Err(error);
        }
        Ok(())
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the handle state lock serializes the durable append and stored-count update"
    )]
    pub(super) fn flush(&self) -> Result<(), PersistError> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(self.closed_error());
        }
        if self.access != SessionAccess::Write {
            return Err(PersistError::ReadOnly(format!(
                "session \"{}\" is opened read-only",
                self.header.id.as_str()
            )));
        }
        let live = std::mem::take(&mut state.live);
        if !live.is_empty()
            && let Err(error) = self.append_locked(&mut state, &live)
        {
            let mut retained = live;
            retained.extend(std::mem::take(&mut state.live));
            state.live = retained;
            return Err(error);
        }
        self.ensure_lease(&mut state)?;
        self.backend.materialize(&self.header)?;
        Ok(())
    }

    pub(super) fn close(&self) -> Result<(), PersistError> {
        let mut state = lock(&self.state);
        if state.closed {
            return Ok(());
        }
        let live = std::mem::take(&mut state.live);
        let failure = if live.is_empty() {
            None
        } else {
            self.append_locked(&mut state, &live).err()
        };
        state.closed = true;
        let lease = state.lease.take();
        drop(state);
        let release = lease.map(|mut lease| lease.release());
        self.backend.unregister_writer(&self.header.id, self);
        if self.created {
            self.backend.discard_pending(&self.header.id);
        }
        match (failure, release) {
            (None, None | Some(Ok(()))) => Ok(()),
            (Some(error), None | Some(Ok(()))) | (None, Some(Err(error))) => Err(error),
            (Some(first), Some(Err(second))) => Err(PersistError::Aggregate {
                message: format!(
                    "session \"{}\": close failed to drain and release",
                    self.header.id.as_str()
                ),
                errors: vec![first, second],
            }),
        }
    }

    pub(super) fn read(&self, offset: u64, length: u64) -> Result<HandleRead, PersistError> {
        {
            let state = lock(&self.state);
            if state.closed {
                return Err(self.closed_error());
            }
        }
        self.backend.read_events(&self.header, offset, length)
    }

    pub(super) fn enqueue_live(&self, event: &SessionEvent) -> bool {
        let mut state = lock(&self.state);
        if state.closed {
            return false;
        }
        state.live.push(event.clone());
        state.live.len() >= LIVE_WRITE_BATCH_MAX_EVENTS
    }
}

/// One `SessionHandle` over a logical SQLite event stream.
pub struct SqliteSessionHandle {
    inner: Arc<SqliteHandleInner>,
}

impl std::fmt::Debug for SqliteSessionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteSessionHandle")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

impl SqliteSessionHandle {
    pub(super) const fn new(inner: Arc<SqliteHandleInner>) -> Self {
        Self { inner }
    }
}

impl super::super::backend::PersistedHandle for SqliteSessionHandle {
    fn header(&self) -> &SessionHeader {
        &self.inner.header
    }

    fn inherited_event_count(&self) -> u64 {
        self.inner.inherited_event_count
    }

    fn read(&self, offset: u64, length: u64) -> Result<HandleRead, PersistError> {
        self.inner.read(offset, length)
    }

    fn append(&self, events: &[SessionEvent]) -> Result<(), PersistError> {
        self.inner.append(events)
    }

    fn flush(&self) -> Result<(), PersistError> {
        self.inner.flush()
    }

    fn close(&self) -> Result<(), PersistError> {
        self.inner.close()
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
