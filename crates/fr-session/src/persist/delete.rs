// Rust guideline compliant 2026-12-28
//! Stored-session artifact deletion (fr-own management operation) and the
//! deletion reservation the `session-persistence` deletion members hold
//! (dsh `SessionPersistence.capabilities`/`reserveDeletion` and
//! `SessionDeletionReservation`, 2026-12 `session-persistence-deletion-members`).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fr_wire::ids::SessionId;

use super::PersistError;
use super::backend::JsonlBackend;
use super::lease::{LEASE_FILENAME, SessionWriteLease};

/// What the persistence backend supports for deletion.
///
/// dsh `SessionPersistenceCapabilities`: the JSONL backend deletes; a
/// backend with shared fork segments reports `delete: false` and every
/// deletion member refuses with `SESSION_DELETE_UNSUPPORTED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPersistenceCapabilities {
    /// Whether stored sessions can be deleted.
    pub delete: bool,
}

impl SessionPersistenceCapabilities {
    /// The capability set of a backend that deletes stored sessions.
    pub const DELETING: Self = Self { delete: true };

    /// The refusal for a backend without deletion (dsh
    /// `WorkspaceSessionDeleteUnsupportedError`).
    pub const UNSUPPORTED_MESSAGE: &'static str =
        "the session persistence backend does not support deletion";
}

/// Deletes one stored session artifact when it is not live: the reserved
/// path (`reserve_deletion` → `delete`) collapsed into one call.
pub(super) fn delete_session(
    backend: &Arc<JsonlBackend>,
    id: &SessionId,
) -> Result<bool, PersistError> {
    reserve_deletion(backend, id)?.delete()
}

/// Reserves one stored session for deletion (dsh `reserveDeletion`).
///
/// The session's write claim and its directories' cross-process write
/// leases stay held until [`DeletionReservation::delete`] or
/// [`DeletionReservation::release`]. While held, a write open or `create`
/// for the id refuses cross-process; `open(id, read)`, `stat` and `list`
/// keep working. A session that is not stored still yields a reservation.
///
/// # Errors
///
/// `AlreadyOwned` while a writer or another reservation holds the session,
/// and the root-encoding or artifact-validation refusals.
pub fn reserve_deletion(
    backend: &Arc<JsonlBackend>,
    id: &SessionId,
) -> Result<DeletionReservation, PersistError> {
    backend.ensure_root_encoding()?;
    if backend.tracker.has_pending(id) || backend.tracker.writer(id).is_some() {
        return Err(PersistError::AlreadyOwned(format!(
            "session \"{}\" is live and cannot be deleted",
            id.as_str()
        )));
    }
    backend.tracker.claim_write(id)?;
    let reserved = || -> Result<(Vec<PathBuf>, Vec<SessionWriteLease>), PersistError> {
        // Validates legacy flat files, opposite encodings and duplicate ids
        // before any directory is touched.
        let _ = backend.find_log(id)?;
        let dirs = super::lookup::session_dirs_for(&backend.root, id)?;
        let mut leases = Vec::new();
        for dir in &dirs {
            if std::fs::metadata(dir).is_ok_and(|metadata| metadata.is_dir()) {
                leases.push(SessionWriteLease::acquire(dir, id)?);
            }
        }
        Ok((dirs, leases))
    }();
    match reserved {
        Ok((dirs, leases)) => Ok(DeletionReservation {
            backend: Arc::clone(backend),
            id: id.clone(),
            dirs,
            leases,
        }),
        Err(error) => {
            backend.tracker.release_claim(id);
            Err(error)
        }
    }
}

/// A held deletion reservation (dsh `SessionDeletionReservation`).
///
/// The session's write claim and directory leases live on this value, so
/// dropping it releases; `delete` removes the artifact first.
#[derive(Debug)]
pub struct DeletionReservation {
    backend: Arc<JsonlBackend>,
    id: SessionId,
    dirs: Vec<PathBuf>,
    leases: Vec<SessionWriteLease>,
}

impl DeletionReservation {
    /// The reserved session.
    #[must_use]
    pub const fn id(&self) -> &SessionId {
        &self.id
    }

    /// Removes the reserved artifact while its leases are held, then
    /// releases the claim: afterwards `stat` answers none, `list` omits the
    /// session and `open` reports not-found. A session that was never
    /// stored deletes nothing and still succeeds.
    ///
    /// # Errors
    ///
    /// The directory removal refusals; the claim and leases release either
    /// way, and no cached cold read survives for this id.
    pub fn delete(self) -> Result<bool, PersistError> {
        let outcome = self.remove_dirs();
        self.finish();
        outcome
    }

    /// Releases the reservation without deleting; dropping the value is the
    /// same release, so a release is idempotent.
    pub fn release(self) {
        self.finish();
    }

    fn remove_dirs(&self) -> Result<bool, PersistError> {
        let mut deleted = false;
        for dir in &self.dirs {
            deleted |= remove_session_dir(dir)?;
        }
        Ok(deleted)
    }

    fn finish(self) {
        let Self {
            backend,
            id,
            mut leases,
            ..
        } = self;
        // Whether deletion succeeded, failed part-way, or found no directory,
        // no cached cold read may survive for this id.
        backend.forget_cold_read(&id);
        backend.tracker.release_claim(&id);
        // Every lease releases explicitly (dropping would release too).
        for lease in &mut leases {
            let _ = lease.release();
        }
    }
}

/// Empties and removes one session directory under an already-held
/// cross-process write lease. The lease file is unlinked last so a
/// concurrent opener or new writer cannot acquire a fresh lock inode while
/// old artifacts remain.
fn remove_session_dir(dir: &Path) -> Result<bool, PersistError> {
    match std::fs::metadata(dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(PersistError::Io(error)),
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(PersistError::Io(error)),
    };
    for entry in entries {
        let entry = entry.map_err(PersistError::Io)?;
        if entry.file_name() == OsStr::new(LEASE_FILENAME) {
            continue;
        }
        let path = entry.path();
        let file_type = entry.file_type().map_err(PersistError::Io)?;
        if file_type.is_dir() {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(PersistError::Io(error)),
            }
        } else {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(PersistError::Io(error)),
            }
        }
    }
    match std::fs::remove_file(dir.join(LEASE_FILENAME)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(PersistError::Io(error)),
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        // A concurrent creator may legitimately recreate the same id after
        // the lock was released; never remove its fresh non-empty directory.
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
        Err(error) => return Err(PersistError::Io(error)),
    }
    Ok(true)
}
