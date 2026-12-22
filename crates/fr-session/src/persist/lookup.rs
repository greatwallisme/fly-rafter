// Rust guideline compliant 2026-12-22
//! Stored-session generation lookup shared by backend reads and deletion.

use std::path::{Path, PathBuf};

use fr_wire::ids::SessionId;

use super::PersistError;
use super::backend::{legacy_layout, probe_exists, project_dirs_under};
use super::read::{ResolvedGeneration, resolve_generation_in_directory};
use super::{JsonlCompression, filename};

/// Rejects the obsolete flat-file layout for one id (dsh
/// `rejectLegacyFlatArtifact`).
fn reject_legacy_flat(project: &Path, id: &SessionId) -> Result<(), PersistError> {
    let encoded = super::paths::encode_segment(id.as_str())?;
    for compression in [JsonlCompression::Zstd, JsonlCompression::None] {
        let path = project.join(format!("{encoded}{}", filename::log_suffix(compression)));
        if probe_exists(&path)? {
            return Err(legacy_layout(&path));
        }
    }
    Ok(())
}

/// Existing session directories for one id across every project dir,
/// including directories left behind without a readable generation log
/// (partial deletes and stale materialization leftovers).
pub(super) fn session_dirs_for(root: &Path, id: &SessionId) -> Result<Vec<PathBuf>, PersistError> {
    let encoded = super::paths::encode_segment(id.as_str())?;
    let mut dirs = Vec::new();
    for project in project_dirs_under(root)? {
        let dir = project.join(&encoded);
        match std::fs::metadata(&dir) {
            Ok(metadata) if metadata.is_dir() => dirs.push(dir),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(PersistError::Io(error)),
        }
    }
    Ok(dirs)
}

/// Finds the unique authoritative generation for an id across project
/// directories (dsh `findLog`) — the backend-free form the projection
/// relay's cold reads share (Q110′A′).
pub(super) fn find_stored_generation(
    root: &Path,
    compression: JsonlCompression,
    id: &SessionId,
) -> Result<Option<ResolvedGeneration>, PersistError> {
    let mut matches = Vec::new();
    for project in project_dirs_under(root)? {
        reject_legacy_flat(project.as_path(), id)?;
        let encoded = super::paths::encode_segment(id.as_str())?;
        let dir = project.join(encoded);
        if let Some(selected) = resolve_generation_in_directory(&dir, compression)? {
            matches.push(selected);
        }
    }
    match matches.len() {
        0 => Ok(None),
        1 => Ok(Some(matches.remove(0))),
        _ => Err(PersistError::Corruption(format!(
            "duplicate JSONL session id \"{}\" appears in multiple project directories",
            id.as_str()
        ))),
    }
}
