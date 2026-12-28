//! The event-log backing a [`crate::session::Session`]: the minimal
//! read/write surface the session library needs from its data layer.
//!
//! `fr-session-data` extends this trait with the State Map reads and fork
//! creation; keeping the log seam here lets the session library hold a
//! `Box<dyn SessionLog>` without depending on the data crate.

use fr_wire::event::{SessionEvent, SessionHeader};

use crate::error::SessionError;

/// The event log behind one Session.
pub trait SessionLog: std::fmt::Debug + Send + Sync {
    /// The unique identity of this data view (the State Map cell key).
    fn log_id(&self) -> u64;

    /// The Session's validated header.
    fn header(&self) -> &SessionHeader;

    /// Number of leading events inherited from the fork parent.
    fn inherited_event_count(&self) -> u64;

    /// Sequence number of the next event, equal to the current event count.
    fn seq(&self) -> u64;

    /// The complete in-memory event log.
    fn events(&self) -> &[SessionEvent];

    /// Whether this log accepts appends (read-only data refuses before any
    /// fold state changes).
    fn is_writable(&self) -> bool {
        true
    }

    /// One event by sequence number.
    fn event_at(&self, seq: u64) -> Option<&SessionEvent> {
        self.events()
            .get(usize::try_from(seq).unwrap_or(usize::MAX))
    }

    /// A half-open event range; out-of-range bounds clamp to the log.
    fn snapshot_events(&self, from: u64, to: u64) -> &[SessionEvent] {
        let events = self.events();
        let len = events.len();
        let start = usize::try_from(from).unwrap_or(usize::MAX).min(len);
        let end = usize::try_from(to).unwrap_or(usize::MAX).min(len);
        if start >= end {
            &[]
        } else {
            &events[start..end]
        }
    }

    /// Append committed events to the log.
    ///
    /// # Errors
    ///
    /// Returns the data-layer refusal (for example a read-only instance).
    fn append(&mut self, events: &[SessionEvent]) -> Result<(), SessionError>;

    /// Flush the buffered prefix that storage has not received yet.
    ///
    /// # Errors
    ///
    /// Returns the storage refusal.
    fn flush(&mut self) -> Result<(), SessionError>;

    /// Release the write handle; idempotent.
    ///
    /// # Errors
    ///
    /// Returns the storage refusal.
    fn close(&mut self) -> Result<(), SessionError>;
}
