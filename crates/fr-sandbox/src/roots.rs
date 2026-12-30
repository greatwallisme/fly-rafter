// Rust guideline compliant 2026-10-29
//! The writable-root derivation shared by every enforcement dialect that
//! expresses a mode as a canonical allow-list (dsh `sandbox/src/roots.ts`).
//!
//! `workspace-write` means "the workspace root plus the platform temp
//! areas", and this module is that meaning's one home. The Seatbelt
//! profile and the in-process filesystem fence both derive their
//! allow-list here (the Phase 16 fs fence consumes this function), so
//! "the write tool cannot write /tmp but bash can" asymmetries cannot
//! arise between them. The bwrap and Landlock dialects keep their own
//! grant spellings (an ephemeral `/tmp` mount, launcher-owned flags) —
//! the honest per-runner differences recorded in the sandbox RFC — with
//! parity pinned by test.

use crate::seam::SandboxMode;

/// Resolves a granted root to the path the enforcement layer actually
/// compares (dsh `canonicalPath`): canonical (symlinks resolved).
///
/// Both Seatbelt filters and the fs fence's containment check match
/// resolved paths — `/tmp` IS `/private/tmp` on darwin, and an
/// as-spelled grant would match nothing.
///
/// Falls back to the spelling as-is when resolution fails (a missing
/// root matches nothing until it exists — the conservative outcome;
/// inventing a fallback would grant a path the caller never named).
#[must_use]
pub fn canonical_path(path: &str) -> String {
    std::fs::canonicalize(path).map_or_else(
        |_| path.to_owned(),
        |resolved| {
            resolved
                .into_os_string()
                .into_string()
                .unwrap_or_else(|_| path.to_owned())
        },
    )
}

/// The roots one confined execution may WRITE under (dsh `writableRoots`): the mode's meaning as a canonical, deduplicated allow-list.
///
/// `read-only` allows nothing; `workspace-write` allows the
/// policy's workspace root, the host `/tmp`, and the per-user platform
/// temp dir (the real temp area for mkstemp-family tools; omitting it
/// would deny what the mode promises).
/// The workspace-owned writable roots (workspace plus explicit extra
/// directories) as a canonical, deduplicated allow-list.
///
/// # Errors
///
/// An explicit extra directory that cannot be inspected, is not a
/// directory, or uses a symlinked spelling.
pub fn workspace_writable_roots(
    mode: SandboxMode,
    workspace_root: &str,
    additional: &[String],
) -> Result<Vec<String>, String> {
    if mode != SandboxMode::WorkspaceWrite {
        return Ok(Vec::new());
    }
    let mut roots = vec![canonical_path(workspace_root)];
    for path in additional {
        let quoted = serde_json::to_string(path).unwrap_or_else(|_| format!("\"{path}\""));
        let physical = std::fs::canonicalize(path).map_err(|error| {
            format!(
                "Invalid additional writable directory {quoted}: cannot read the directory: {error}"
            )
        })?;
        let physical = physical.to_string_lossy().into_owned();
        if !std::path::Path::new(&physical).is_dir() {
            return Err(format!(
                "Invalid additional writable directory {quoted}: expected an existing directory"
            ));
        }
        if path != &physical {
            return Err(format!(
                "Invalid additional writable directory {quoted}: use the physical directory path {}; symlinked grants are not supported",
                serde_json::to_string(&physical).unwrap_or_default()
            ));
        }
        if !roots.contains(&physical) {
            roots.push(physical);
        }
    }
    Ok(roots)
}

/// The roots one confined execution may WRITE under (dsh `writableRoots`): the mode's meaning as a canonical, deduplicated allow-list.
///
/// `read-only` allows nothing; `workspace-write` allows the
/// policy's workspace root, its explicit extra directories, the host
/// `/tmp`, and the per-user platform temp dir.
///
/// # Errors
///
/// An explicit extra directory that cannot be inspected, is not a
/// directory, or uses a symlinked spelling (the dsh
/// `SandboxInvalidRootError` family).
pub fn writable_roots_with_additional(
    mode: SandboxMode,
    workspace_root: &str,
    additional: &[String],
) -> Result<Vec<String>, String> {
    if mode != SandboxMode::WorkspaceWrite {
        return Ok(Vec::new());
    }
    let tempdir = std::env::temp_dir().to_string_lossy().into_owned();
    let mut roots = workspace_writable_roots(mode, workspace_root, additional)?;
    for raw in ["/tmp", tempdir.as_str()] {
        let canonical = canonical_path(raw);
        if !roots.contains(&canonical) {
            roots.push(canonical);
        }
    }
    Ok(roots)
}

/// The roots one confined execution may WRITE under (the no-additional
/// convenience over [`writable_roots_with_additional`]).
#[must_use]
pub fn writable_roots(mode: SandboxMode, workspace_root: &str) -> Vec<String> {
    writable_roots_with_additional(mode, workspace_root, &[]).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_grants_nothing() {
        assert_eq!(
            writable_roots(SandboxMode::ReadOnly, "/ws"),
            [] as [std::string::String; 0]
        );
        assert_eq!(
            writable_roots(SandboxMode::DangerFullAccess, "/ws"),
            [] as [std::string::String; 0]
        );
    }

    #[test]
    fn missing_roots_keep_their_spelling() {
        assert_eq!(canonical_path("/no/such/root/here"), "/no/such/root/here");
    }

    #[test]
    fn workspace_write_dedupes_the_canonical_roots() {
        let roots = writable_roots(SandboxMode::WorkspaceWrite, "/");
        assert_eq!(roots.first().map(String::as_str), Some("/"));
        let tmp = std::env::temp_dir().to_string_lossy().into_owned();
        let canonical_tmp = canonical_path(&tmp);
        if canonical_tmp == "/tmp" {
            // A temp dir that is itself /tmp collapses the grants into a
            // two-entry list, canonically spelled.
            assert_eq!(
                roots.len(),
                2,
                "the /tmp alias dedupes against the host temp dir: {roots:?}"
            );
        } else {
            // A redirected temp root keeps every grant distinct (the gate
            // practice redirects TMPDIR away from the swept /tmp).
            assert_eq!(
                roots.len(),
                3,
                "distinct temp roots keep their grants: {roots:?}"
            );
            assert_eq!(
                roots.get(2).map(String::as_str),
                Some(canonical_tmp.as_str())
            );
        }
        assert_eq!(roots.get(1).map(String::as_str), Some("/tmp"));
    }
}
