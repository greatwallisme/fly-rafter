//! Session data error codes and the typed error carried across the data
//! layer (dsh `session-data` error codes verbatim).

use fr_wire::ids::SessionId;

/// `HarnessError` code with which a read open rejects a stored log that
/// fails Session validation.
pub const SESSION_DATA_CORRUPT: &str = "SESSION_DATA_CORRUPT";
/// `HarnessError` code with which read-only Session data rejects `append`.
pub const SESSION_DATA_READONLY: &str = "SESSION_DATA_READONLY";
/// `HarnessError` code of `create` and `open` called on an expired
/// `sessionData` service instance, and of array data's `fork`.
pub const SESSION_DATA_SERVICE_UNAVAILABLE: &str = "SESSION_DATA_SERVICE_UNAVAILABLE";
/// `HarnessError` code with which `register` refuses an invalid persisted
/// form.
pub const SESSION_STATE_INVALID_PERSISTED_FORM: &str = "SESSION_STATE_INVALID_PERSISTED_FORM";
/// `HarnessError` code of a kernel read whose state key is not registered.
pub const SESSION_STATE_UNREGISTERED: &str = "SESSION_STATE_UNREGISTERED";
/// `HarnessError` code with which `register` refuses to share a key that is
/// live at another `stateVersion`.
pub const SESSION_STATE_VERSION_CONFLICT: &str = "SESSION_STATE_VERSION_CONFLICT";
/// `HarnessError` code of a drive asked to fold across a seq the committed
/// log does not hold.
pub const SESSION_STATE_LOG_GAP: &str = "SESSION_STATE_LOG_GAP";
/// `HarnessError` code with which `create` refuses a fork whose parent is
/// not persisted (dsh `SessionPersistenceNotFoundError`).
pub const SESSION_PERSISTENCE_NOT_FOUND: &str = "SESSION_PERSISTENCE_NOT_FOUND";
/// `HarnessError` code with which `create` refuses a fork whose parent stored
/// fewer than `endSeq` events (dsh `SESSION_FORK_PREFIX_NOT_PERSISTED`).
pub const SESSION_FORK_PREFIX_NOT_PERSISTED: &str = "SESSION_FORK_PREFIX_NOT_PERSISTED";
/// `HarnessError` code with which `create` refuses a seeded fork whose
/// inherited count differs from `parentSource.endSeq` (dsh
/// `SESSION_FORK_INHERITED_COUNT_MISMATCH`).
pub const SESSION_FORK_INHERITED_COUNT_MISMATCH: &str = "SESSION_FORK_INHERITED_COUNT_MISMATCH";

/// One session-data failure with its dsh-equivalent code and message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionDataError {
    /// A stored log failed Session validation (`SESSION_DATA_CORRUPT`).
    #[error("{message}")]
    Corrupt {
        /// The validation message.
        message: String,
    },
    /// `append` was called on read-only data (`SESSION_DATA_READONLY`).
    #[error("{message}")]
    ReadOnly {
        /// The refusal message.
        message: String,
    },
    /// The bound `sessionData` service instance has expired
    /// (`SESSION_DATA_SERVICE_UNAVAILABLE`).
    #[error("{message}")]
    ServiceUnavailable {
        /// The refusal message.
        message: String,
    },
    /// A persisted state form is invalid (`SESSION_STATE_INVALID_PERSISTED_FORM`).
    #[error("{message}")]
    StateInvalidPersistedForm {
        /// The refusal message.
        message: String,
    },
    /// A state key is not registered (`SESSION_STATE_UNREGISTERED`).
    #[error("{message}")]
    StateUnregistered {
        /// The refusal message.
        message: String,
    },
    /// A key is live at another state version (`SESSION_STATE_VERSION_CONFLICT`).
    #[error("{message}")]
    StateVersionConflict {
        /// The refusal message.
        message: String,
    },
    /// A fold crossed a missing seq (`SESSION_STATE_LOG_GAP`).
    #[error("{message}")]
    StateLogGap {
        /// The refusal message.
        message: String,
    },
    /// A fork boundary is not a stored event (`INVALID_BOUNDARY`).
    #[error("{message}")]
    ForkInvalidBoundary {
        /// The refusal message.
        message: String,
    },
    /// A fork's seeded inherited count differs from its parent source's
    /// `endSeq` (`SESSION_FORK_INHERITED_COUNT_MISMATCH`).
    #[error("{message}")]
    ForkInheritedCountMismatch {
        /// The refusal message.
        message: String,
    },
    /// A fork's parent is not persisted (`SESSION_PERSISTENCE_NOT_FOUND`).
    #[error("{message}")]
    ForkParentNotFound {
        /// The refusal message.
        message: String,
    },
    /// A fork's parent stored fewer events than the fork inherits
    /// (`SESSION_FORK_PREFIX_NOT_PERSISTED`).
    #[error("{message}")]
    ForkPrefixNotPersisted {
        /// The refusal message.
        message: String,
    },
    /// Any other data-layer refusal.
    #[error("{message}")]
    Other {
        /// The refusal message.
        message: String,
    },
}

impl SessionDataError {
    /// The dsh error code carried by this failure.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Corrupt { .. } => SESSION_DATA_CORRUPT,
            Self::ReadOnly { .. } => SESSION_DATA_READONLY,
            Self::ServiceUnavailable { .. } => SESSION_DATA_SERVICE_UNAVAILABLE,
            Self::StateInvalidPersistedForm { .. } => SESSION_STATE_INVALID_PERSISTED_FORM,
            Self::StateUnregistered { .. } => SESSION_STATE_UNREGISTERED,
            Self::StateVersionConflict { .. } => SESSION_STATE_VERSION_CONFLICT,
            Self::StateLogGap { .. } => SESSION_STATE_LOG_GAP,
            Self::ForkInvalidBoundary { .. } => "INVALID_BOUNDARY",
            Self::ForkInheritedCountMismatch { .. } => SESSION_FORK_INHERITED_COUNT_MISMATCH,
            Self::ForkParentNotFound { .. } => SESSION_PERSISTENCE_NOT_FOUND,
            Self::ForkPrefixNotPersisted { .. } => SESSION_FORK_PREFIX_NOT_PERSISTED,
            Self::Other { .. } => "SESSION_DATA_ERROR",
        }
    }

    /// The refusal message without the code prefix.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Corrupt { message }
            | Self::ReadOnly { message }
            | Self::ServiceUnavailable { message }
            | Self::StateInvalidPersistedForm { message }
            | Self::StateUnregistered { message }
            | Self::StateVersionConflict { message }
            | Self::StateLogGap { message }
            | Self::ForkInvalidBoundary { message }
            | Self::ForkInheritedCountMismatch { message }
            | Self::ForkParentNotFound { message }
            | Self::ForkPrefixNotPersisted { message }
            | Self::Other { message } => message,
        }
    }

    /// Builds the expired-service refusal for one session id.
    #[must_use]
    pub fn service_unavailable(id: &SessionId) -> Self {
        Self::ServiceUnavailable {
            message: format!(
                "session \"{id}\" data needs a live \"sessionData\" service; this one has unloaded"
            ),
        }
    }

    /// Builds the read-only refusal for one session id.
    #[must_use]
    pub fn read_only(id: &SessionId) -> Self {
        Self::ReadOnly {
            message: format!("session \"{id}\" data is read-only"),
        }
    }

    /// Builds the array-data fork refusal for one session id.
    #[must_use]
    pub fn array_fork_unavailable(id: &SessionId) -> Self {
        Self::ServiceUnavailable {
            message: format!("session \"{id}\" array data does not implement fork"),
        }
    }
}

impl From<fr_session::SessionError> for SessionDataError {
    fn from(error: fr_session::SessionError) -> Self {
        Self::Other {
            message: error.to_string(),
        }
    }
}
