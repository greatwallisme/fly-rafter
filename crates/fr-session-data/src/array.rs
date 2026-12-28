//! Array-backed Session data and its read-only forwarding view (dsh
//! `session-data/data-array.ts`).

use std::sync::Arc;

use fr_session::{SessionError, SessionLog};
use fr_wire::event::{SessionEvent, SessionHeader};
use fr_wire::ids::SessionId;

use crate::data::{ReadonlySessionData, SessionData, SessionDataId, SessionForkOptions};
use crate::error::SessionDataError;
use crate::service::SessionDataServiceCore;
use crate::state::{SessionStateEntry, SessionStateSnapshot};

/// Array-backed Session data holding all array behavior. The `writable`
/// flag alone separates read-only instances from [`ArraySessionData`].
pub struct ReadonlyArraySessionData {
    id: SessionDataId,
    header: SessionHeader,
    inherited_event_count: u64,
    events: Vec<SessionEvent>,
    core: Arc<SessionDataServiceCore>,
    persisted_event_count: Option<u64>,
    writable: bool,
}

impl std::fmt::Debug for ReadonlyArraySessionData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadonlyArraySessionData")
            .field("id", &self.id)
            .field("session", &self.header.id)
            .field("events", &self.events.len())
            .field("writable", &self.writable)
            .finish_non_exhaustive()
    }
}

impl ReadonlyArraySessionData {
    /// Builds read-only array data bound to `core`.
    #[must_use]
    pub fn new(
        header: SessionHeader,
        events: Vec<SessionEvent>,
        inherited_event_count: u64,
        core: Arc<SessionDataServiceCore>,
    ) -> Self {
        Self {
            id: SessionDataId::next(),
            header,
            inherited_event_count,
            events,
            core,
            persisted_event_count: None,
            writable: false,
        }
    }

    /// Builds writable array data bound to `core` (the inner of
    /// [`ArraySessionData`]).
    #[must_use]
    pub fn new_writable(
        header: SessionHeader,
        events: Vec<SessionEvent>,
        inherited_event_count: u64,
        core: Arc<SessionDataServiceCore>,
    ) -> Self {
        Self {
            id: SessionDataId::next(),
            header,
            inherited_event_count,
            events,
            core,
            persisted_event_count: None,
            writable: true,
        }
    }

    /// Marks the number of events read from storage (read opens).
    #[must_use]
    pub const fn with_persisted_event_count(mut self, count: u64) -> Self {
        self.persisted_event_count = Some(count);
        self
    }

    /// The bound service core.
    #[must_use]
    pub const fn core(&self) -> &Arc<SessionDataServiceCore> {
        &self.core
    }

    /// The writable flag.
    #[must_use]
    pub const fn is_writable(&self) -> bool {
        self.writable
    }

    /// Appends events, refusing on a read-only instance.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_DATA_READONLY` on a read-only instance.
    pub fn append_checked(&mut self, events: &[SessionEvent]) -> Result<(), SessionDataError> {
        if !self.writable {
            return Err(SessionDataError::read_only(&self.header.id));
        }
        self.events.extend(events.iter().cloned());
        Ok(())
    }
}

impl SessionLog for ReadonlyArraySessionData {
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

impl ReadonlySessionData for ReadonlyArraySessionData {
    fn data_id(&self) -> SessionDataId {
        self.id
    }

    fn persisted_event_count(&self) -> Option<u64> {
        self.persisted_event_count
    }

    fn get_state(&self, key: &str) -> Option<SessionStateEntry> {
        self.core.get_state(self, key)
    }

    fn get_states(&self, keys: Option<&[String]>) -> SessionStateSnapshot {
        self.core.get_states(self, keys)
    }

    fn fork(
        &self,
        _child_id: SessionId,
        _options: SessionForkOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        Err(SessionDataError::array_fork_unavailable(&self.header.id))
    }
}

impl SessionData for ReadonlyArraySessionData {
    fn readonly_view(&self) -> &dyn ReadonlySessionData {
        self
    }

    fn into_session_log(self: Box<Self>) -> Box<dyn SessionLog> {
        self
    }
}

/// Writable array-backed [`SessionData`] without a write handle.
#[derive(Debug)]
pub struct ArraySessionData {
    inner: ReadonlyArraySessionData,
}

impl ArraySessionData {
    /// Builds writable array data bound to `core`.
    #[must_use]
    pub fn new(
        header: SessionHeader,
        events: Vec<SessionEvent>,
        inherited_event_count: u64,
        core: Arc<SessionDataServiceCore>,
    ) -> Self {
        Self {
            inner: ReadonlyArraySessionData::new_writable(
                header,
                events,
                inherited_event_count,
                core,
            ),
        }
    }

    /// The bound service core.
    #[must_use]
    pub const fn core(&self) -> &Arc<SessionDataServiceCore> {
        self.inner.core()
    }
}

impl SessionLog for ArraySessionData {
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
        self.inner
            .append_checked(events)
            .map_err(|error| SessionError::Other(format!("{}: {}", error.code(), error.message())))
    }

    fn flush(&mut self) -> Result<(), SessionError> {
        Ok(())
    }

    fn close(&mut self) -> Result<(), SessionError> {
        Ok(())
    }
}

impl ReadonlySessionData for ArraySessionData {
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
        self.inner.fork(child_id, options)
    }
}

impl SessionData for ArraySessionData {
    fn readonly_view(&self) -> &dyn ReadonlySessionData {
        &self.inner
    }

    fn into_session_log(self: Box<Self>) -> Box<dyn SessionLog> {
        self
    }
}

/// Append the tagged inherited marker that constructing a fresh fork child
/// would append, so storage can receive the complete child log before the
/// Session exists.
pub fn append_inherited_seed_marker(
    header: &SessionHeader,
    events: &mut Vec<SessionEvent>,
    inherited_event_count: u64,
) {
    if !needs_inherited_seed_marker(header, events, inherited_event_count) {
        return;
    }
    let seq = events.len() as u64;
    let Ok(seq) = fr_wire::ids::SessionSeq::new(seq) else {
        return;
    };
    let time = events.last().map_or(0, |event| event.time);
    events.push(SessionEvent {
        seq,
        time,
        data: fr_wire::event::SessionEventData::SessionEndSeed(fr_wire::event::EndSeedData {
            inherited: Some(fr_wire::content::TrueOnly),
            extra: fr_wire::content::RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    });
}

/// Whether a seeded log needs the tagged inherited marker at its cut.
#[must_use]
pub fn needs_inherited_seed_marker(
    header: &SessionHeader,
    events: &[SessionEvent],
    inherited_event_count: u64,
) -> bool {
    if !header.is_seeded {
        return false;
    }
    let cut = usize::try_from(inherited_event_count).unwrap_or(usize::MAX);
    if cut >= events.len() {
        // The cut sits at the log end (or beyond): the marker belongs at
        // seq len (dsh `!isInheritedSeedMarker(events[cut])`).
        return true;
    }
    !matches!(
        &events[cut].data,
        fr_wire::event::SessionEventData::SessionEndSeed(data) if data.inherited.is_some()
    )
}

/// A borrowed read-only view over one live log with an explicit data id.
///
/// The store plugin uses it to read the State Map cells of a live Session
/// (whose data object is owned by the Session) without moving the data.
pub struct DataView<'a> {
    id: SessionDataId,
    header: &'a SessionHeader,
    inherited_event_count: u64,
    events: &'a [SessionEvent],
    core: Arc<SessionDataServiceCore>,
}

impl std::fmt::Debug for DataView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataView")
            .field("id", &self.id)
            .field("session", &self.header.id)
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

impl<'a> DataView<'a> {
    /// Builds a view over `events` with the given data id.
    #[must_use]
    pub const fn new(
        id: SessionDataId,
        header: &'a SessionHeader,
        inherited_event_count: u64,
        events: &'a [SessionEvent],
        core: Arc<SessionDataServiceCore>,
    ) -> Self {
        Self {
            id,
            header,
            inherited_event_count,
            events,
            core,
        }
    }
}

impl SessionLog for DataView<'_> {
    fn log_id(&self) -> u64 {
        self.id.get()
    }

    fn is_writable(&self) -> bool {
        false
    }

    fn header(&self) -> &SessionHeader {
        self.header
    }

    fn inherited_event_count(&self) -> u64 {
        self.inherited_event_count
    }

    fn seq(&self) -> u64 {
        self.events.len() as u64
    }

    fn events(&self) -> &[SessionEvent] {
        self.events
    }

    fn append(&mut self, _events: &[SessionEvent]) -> Result<(), SessionError> {
        Err(SessionError::Other(
            "session data view is read-only".to_owned(),
        ))
    }

    fn flush(&mut self) -> Result<(), SessionError> {
        Ok(())
    }

    fn close(&mut self) -> Result<(), SessionError> {
        Ok(())
    }
}

impl ReadonlySessionData for DataView<'_> {
    fn data_id(&self) -> SessionDataId {
        self.id
    }

    fn get_state(&self, key: &str) -> Option<SessionStateEntry> {
        self.core.get_state(self, key)
    }

    fn get_states(&self, keys: Option<&[String]>) -> SessionStateSnapshot {
        self.core.get_states(self, keys)
    }

    fn fork(
        &self,
        _child_id: SessionId,
        _options: SessionForkOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        Err(SessionDataError::array_fork_unavailable(&self.header.id))
    }
}
