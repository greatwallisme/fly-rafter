// Rust guideline compliant 2026-12-22
//! Stored-session artifact deletion (fr-own management operation).

use std::ffi::OsStr;
use std::path::Path;

use fr_wire::ids::SessionId;

use super::PersistError;
use super::backend::JsonlBackend;
use super::lease::{LEASE_FILENAME, SessionWriteLease};

/// Deletes one stored session artifact when it is not live.
pub(super) fn delete_session(backend: &JsonlBackend, id: &SessionId) -> Result<bool, PersistError> {
    backend.ensure_root_encoding()?;
    if backend.tracker.has_pending(id) || backend.tracker.writer(id).is_some() {
        return Err(PersistError::AlreadyOwned(format!(
            "session \"{}\" is live and cannot be deleted",
            id.as_str()
        )));
    }
    backend.tracker.claim_write(id)?;
    let outcome = (|| {
        // Validates legacy flat files, opposite encodings and duplicate ids
        // before any directory is touched.
        let _ = backend.find_log(id)?;
        let dirs = super::lookup::session_dirs_for(&backend.root, id)?;
        let mut deleted = false;
        for dir in dirs {
            deleted |= delete_session_dir(&dir, id)?;
        }
        Ok(deleted)
    })();
    // Whether deletion succeeded, failed part-way, or found no directory,
    // no cached cold read may survive for this id.
    backend.forget_cold_read(id);
    backend.tracker.release_claim(id);
    outcome
}

/// Empties and removes one session directory while holding its cross-process
/// write lease. The lease file is unlinked last so a concurrent opener or
/// new writer cannot acquire a fresh lock inode while old artifacts remain.
fn delete_session_dir(dir: &Path, id: &SessionId) -> Result<bool, PersistError> {
    match std::fs::metadata(dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(PersistError::Io(error)),
    }
    let _lease = SessionWriteLease::acquire(dir, id)?;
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
