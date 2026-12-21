//! Workspace ownership for editor selections.
//!
//! The lock directory is machine-wide, so a connected `VSCode` window may be
//! another project's. A selection belongs to a session only when its file
//! path sits inside that session's current working directory. The predicate
//! is evaluated on every read (after `/cd` the answer changes with no new
//! editor event) and is lexical first with a canonical-path fallback for
//! symlinked spellings.

use std::path::{Component, Path, PathBuf};

/// Normalizes a path lexically: removes `.` segments and folds `..` against
/// preceding normal components without touching the filesystem.
#[must_use]
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !path.is_absolute() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// True when `path` sits inside `root` (the root itself counts).
#[must_use]
pub fn path_within(path: &Path, root: &Path) -> bool {
    if root.as_os_str().is_empty() {
        return false;
    }
    let normalized_path = normalize(path);
    let normalized_root = normalize(root);
    normalized_path.starts_with(&normalized_root)
}

/// True when `path` belongs to the workspace rooted at `root`.
///
/// The lexical check is the ordinary answer; when it fails, both sides are
/// canonicalized so a project opened through a symlink is still owned. The
/// fallback only ever ADDS acceptance: a genuinely foreign path stays foreign.
#[must_use]
pub fn contains(root: &str, path: &str) -> bool {
    if root.trim().is_empty() || path.is_empty() {
        return false;
    }
    let path = Path::new(path);
    let root = Path::new(root);
    if path_within(path, root) {
        return true;
    }
    let Ok(canonical_path) = path.canonicalize() else {
        return false;
    };
    let Ok(canonical_root) = root.canonicalize() else {
        return false;
    };
    path_within(&canonical_path, &canonical_root)
}

/// True when a window reporting `folders` shares a directory with the
/// session workspace `root` (either-direction containment).
///
/// An empty folder list (`code some/file.rs`) is not evidence of a foreign
/// project and returns `true`; the read-time path check still governs what
/// such a window may contribute.
#[must_use]
pub fn overlaps(root: &str, folders: &[String]) -> bool {
    if root.trim().is_empty() {
        return false;
    }
    if folders.is_empty() {
        return true;
    }
    let root = Path::new(root);
    if folders.iter().any(|folder| {
        let folder = Path::new(folder);
        path_within(folder, root) || path_within(root, folder)
    }) {
        return true;
    }
    let Ok(canonical_root) = root.canonicalize() else {
        return false;
    };
    folders.iter().any(|folder| {
        Path::new(folder)
            .canonicalize()
            .is_ok_and(|canonical_folder| {
                path_within(&canonical_folder, &canonical_root)
                    || path_within(&canonical_root, &canonical_folder)
            })
    })
}
