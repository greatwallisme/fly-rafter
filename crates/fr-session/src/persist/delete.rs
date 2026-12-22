// Rust guideline compliant 2026-12-22
//! Stored-session artifact deletion (fr-own management operation).

use fr_wire::ids::SessionId;

use super::PersistError;
use super::backend::JsonlBackend;
use super::lease::SessionWriteLease;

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
        let Some(selected) = backend.find_log(id)? else {
            return Ok(false);
        };
        let Some(dir) = selected.source_path.parent() else {
            return Ok(false);
        };
        // Cross-process exclusion: another fr process's live writer holds
        // this session directory's flock; deleting out from under it would
        // forfeit POSIX single-writer exclusion.
        let _lease = SessionWriteLease::acquire(dir, id)?;
        match std::fs::remove_dir_all(dir) {
            Ok(()) => {
                backend.forget_cold_read(id);
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                backend.forget_cold_read(id);
                Ok(false)
            }
            Err(error) => Err(PersistError::Io(error)),
        }
    })();
    backend.tracker.release_claim(id);
    outcome
}
