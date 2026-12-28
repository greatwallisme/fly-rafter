//! The `session-data` service core: the service lifetime (binding/expiry)
//! and the State Map behind one service instance.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use fr_wire::event::SessionEvent;
use fr_wire::ids::SessionId;

use crate::data::{ReadonlySessionData, SessionDataId};
use crate::error::SessionDataError;
use crate::state::{
    SessionStateEntry, SessionStateFailure, SessionStateHandle, SessionStateRegistration,
    SessionStateRegistry, SessionStateSnapshot, SessionStoredStateRows, StateEntry,
};

/// The lifetime flag of one `session-data` service instance. Data binds the
/// instance that created it; once the instance expires, `create`/`open`/`fork`
/// refuse before any storage access.
#[derive(Debug, Default)]
pub struct ServiceLifetime {
    expired: AtomicBool,
}

impl ServiceLifetime {
    /// Creates a live lifetime.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the instance expired.
    pub fn expire(&self) {
        self.expired.store(true, Ordering::Release);
    }

    /// Whether the instance has expired.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        self.expired.load(Ordering::Acquire)
    }

    /// Refuses when the instance has expired.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_DATA_SERVICE_UNAVAILABLE` once expired.
    pub fn assert_live(&self, id: &SessionId) -> Result<(), SessionDataError> {
        if self.is_expired() {
            Err(SessionDataError::service_unavailable(id))
        } else {
            Ok(())
        }
    }
}

/// The shared core of one `session-data` service instance: its lifetime and
/// its State Map.
#[derive(Debug, Default)]
pub struct SessionDataServiceCore {
    lifetime: ServiceLifetime,
    states: Mutex<SessionStateRegistry>,
}

impl SessionDataServiceCore {
    /// Creates a live core with an empty State Map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks this service instance expired.
    pub fn expire(&self) {
        self.lifetime.expire();
    }

    /// Whether this service instance has expired.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        self.lifetime.is_expired()
    }

    /// Refuses when this service instance has expired.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_DATA_SERVICE_UNAVAILABLE` once expired.
    pub fn assert_live(&self, id: &SessionId) -> Result<(), SessionDataError> {
        self.lifetime.assert_live(id)
    }

    /// Register one state definition on this service instance.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_STATE_INVALID_PERSISTED_FORM` or
    /// `SESSION_STATE_VERSION_CONFLICT`.
    pub fn register(
        self: &Arc<Self>,
        registration: &SessionStateRegistration,
    ) -> Result<SessionStateHandle, SessionDataError> {
        let entry = lock(&self.states).retain(registration)?;
        Ok(SessionStateHandle::new(entry))
    }

    /// Read one registered state of `data` at its log end.
    #[must_use]
    pub fn get_state(
        &self,
        data: &dyn ReadonlySessionData,
        key: &str,
    ) -> Option<SessionStateEntry> {
        lock(&self.states).get_state(data, key)
    }

    /// Read every selected registered state of `data` at its log end.
    #[must_use]
    pub fn get_states(
        &self,
        data: &dyn ReadonlySessionData,
        keys: Option<&[String]>,
    ) -> SessionStateSnapshot {
        lock(&self.states).get_states(data, keys)
    }

    /// Decode stored rows through the registration table.
    #[must_use]
    pub fn decode_checkpoint(
        &self,
        rows: &SessionStoredStateRows,
        keys: Option<&[String]>,
    ) -> Option<SessionStateSnapshot> {
        lock(&self.states).decode_checkpoint(rows, keys)
    }

    /// Install the stored rows accepted for `data` as its starting cells.
    pub fn restore_from_checkpoint(
        &self,
        data: &dyn ReadonlySessionData,
        rows: &SessionStoredStateRows,
    ) {
        lock(&self.states).restore_from_checkpoint(data, rows);
    }

    /// The rows a live generation checkpoints for `data`.
    #[must_use]
    pub fn checkpoint_rows(&self, data: &dyn ReadonlySessionData) -> SessionStoredStateRows {
        lock(&self.states).checkpoint_rows(data)
    }

    /// Advance every live generation through one committed event.
    pub fn advance(
        &self,
        data: &dyn ReadonlySessionData,
        event: &SessionEvent,
    ) -> Vec<SessionStateFailure> {
        lock(&self.states).advance(data, event)
    }

    /// Mirror one registrant-pushed state into the State Map.
    ///
    /// # Errors
    ///
    /// Returns `SESSION_STATE_VERSION_CONFLICT` on a version mismatch.
    pub fn push_state(
        &self,
        data: &dyn ReadonlySessionData,
        key: &str,
        state: serde_json::Value,
        seq: i64,
        state_version: u64,
    ) -> Result<(), SessionDataError> {
        lock(&self.states).push_state(data, key, state, seq, state_version)
    }

    /// Drop every cell keyed by one data id (the session disposal edge).
    pub fn drop_data(&self, data_id: SessionDataId) {
        lock(&self.states).drop_data(data_id);
    }

    /// Read one retained generation's state for `data`.
    ///
    /// # Errors
    ///
    /// Returns the value the transition threw once it has thrown for this
    /// data.
    pub(crate) fn state_of_entry(
        entry: &Arc<StateEntry>,
        data: &dyn ReadonlySessionData,
    ) -> Result<serde_json::Value, String> {
        SessionStateRegistry::state_of_entry(entry, data)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The `SessionStateDefinition` trait is re-exported here so a provider can
/// implement the service without importing the state module directly.
pub use crate::state::SessionStateDefinition;

/// The `SessionHeader` type is part of the service signature; re-export it
/// for providers.
pub use fr_wire::event::SessionHeader as ServiceSessionHeader;
