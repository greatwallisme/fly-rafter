// Rust guideline compliant 2026-11-26
//! Path classification and display forms for changed files (the dsh
//! `paths.ts` port, function for function).
//!
//! `to_posix`/`is_inside`/`compare_display` are the pure lexical rules;
//! `canonical_path` resolves the nearest existing ancestor (the dsh
//! `realpath` retry loop); `temporary_roots` is the host `/tmp` pair in
//! both spellings; `display_path_of`/`durable_path_of` are the summary's
//! two path fields.

use std::path::{Component, Path, PathBuf};

/// Slash-separated form of a native relative path (the dsh `toPosix`).
///
/// On the fr hosts the separator is already `/`, so this is the identity
/// mapping — kept as the single spelling point so a Windows port flips
/// in one place.
#[must_use]
pub fn to_posix(path: &str) -> String {
    path.replace(std::path::MAIN_SEPARATOR, "/")
}

/// Whether `path` is `root` or lies under it (the dsh `isInside`).
///
/// True for the root itself and every descendant. A lexical `..`
/// segment escapes (the dsh `relative()`-based check rejects
/// `/repo/../x`).
#[must_use]
pub fn is_inside(root: &str, path: &str) -> bool {
    let Ok(relative) = Path::new(path).strip_prefix(Path::new(root)) else {
        return false;
    };
    // An escape segment (`..`) means the prefix matched lexically but
    // the path leaves the root (the dsh `!rel.startsWith('..')` arm —
    // the string form check maps to a component check).
    !relative
        .components()
        .any(|component| component == Component::ParentDir)
}

/// The lexical relative path of `path` under `base` (the dsh
/// `relative()`).
///
/// `..` segments climb out, and the result keeps no leading separator.
/// The dsh display precedence needs this — a file above the working
/// directory displays as `../other/b.txt`.
#[must_use]
pub fn relative_lexical(base: &str, path: &str) -> Option<String> {
    let base_parts: Vec<Component<'_>> = Path::new(base).components().collect();
    let path_parts: Vec<Component<'_>> = Path::new(path).components().collect();
    // Both sides must be absolute for the climb to be well-defined.
    if base_parts.first() != Some(&Component::RootDir)
        || path_parts.first() != Some(&Component::RootDir)
    {
        return None;
    }
    let mut common = 0_usize;
    let common_len = base_parts.len().min(path_parts.len());
    while common < common_len && base_parts[common] == path_parts[common] {
        common += 1;
    }
    let mut out: Vec<String> = Vec::new();
    for _ in &base_parts[common..] {
        out.push("..".to_owned());
    }
    for part in &path_parts[common..] {
        match part {
            Component::Normal(name) => {
                out.push(name.to_string_lossy().into_owned());
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out.join("/"))
}

/// Lexical absolute join of a base and a possibly-relative path (the
/// dsh `resolve`'s spelling for the runner outputs): git's paths are
/// resolved against `cwd` without touching the filesystem.
#[must_use]
pub fn resolve_lexical(base: &str, path: &str) -> String {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return path.to_owned();
    }
    let joined = PathBuf::from(base).join(candidate);
    normalize_lexical(&joined.to_string_lossy())
}

/// Removes `.` and resolves `..` lexically (the `node:path` resolve
/// behavior for a base that is itself absolute and normal).
fn normalize_lexical(path: &str) -> String {
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // A `..` at an absolute root's second position pops the
                // first segment; at the root it stays (Node keeps
                // `/..` as `/`).
                if out.components().next().is_some()
                    && out.components().next_back() != Some(Component::RootDir)
                {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().into_owned()
}

/// Symlink-resolved path (the dsh `canonicalPath`).
///
/// A path that does not exist yet is resolved through its nearest
/// existing ancestor, so a file created through a directory symlink has
/// the same canonical spelling before and after it exists. A path with
/// no existing ancestor but the root keeps its spelling entirely.
#[must_use]
pub fn canonical_path(path: &str) -> String {
    let mut missing: Vec<String> = Vec::new();
    let mut head = PathBuf::from(path);
    loop {
        if let Ok(resolved) = std::fs::canonicalize(&head) {
            let mut resolved = resolved;
            for part in &missing {
                resolved.push(part);
            }
            return resolved.to_string_lossy().into_owned();
        }
        {
            let Some(parent) = head.parent() else {
                return path.to_owned();
            };
            if parent.as_os_str().is_empty()
                || parent == head
                || parent.parent().is_none()
                    && parent == Path::new("/")
                    && head.parent() == Some(Path::new("/"))
            {
                return path.to_owned();
            }
            // The missing component rides in slash form so the
            // rejoin never reintroduces a native separator.
            let name = head
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            missing.insert(0, name);
            head = parent.to_path_buf();
            if head.as_os_str().is_empty() {
                return path.to_owned();
            }
        }
    }
}

/// Canonical spellings of the temporary directories the sandbox grants.
///
/// The host `/tmp` and the platform temp area, each also in its
/// symlink-resolved form (the dsh `temporaryRoots`). A candidate whose
/// canonical form is itself keeps one entry (the dedup keeps `/tmp` on
/// hosts where it is already canonical).
#[must_use]
pub fn temporary_roots() -> Vec<String> {
    let mut roots = Vec::new();
    let platform = std::env::temp_dir().to_string_lossy().into_owned();
    for candidate in ["/tmp", platform.as_str()] {
        if !roots.iter().any(|root: &String| root == candidate) {
            roots.push(candidate.to_owned());
        }
        let canonical = canonical_path(candidate);
        if !roots.contains(&canonical) {
            roots.push(canonical);
        }
    }
    roots
}

/// Whether a file lives under a temporary root, where the model keeps
/// scratch work (the dsh `isTemporaryPath`): true for scratch paths
/// that never enter a change summary.
#[must_use]
pub fn is_temporary_path(path: &str, roots: &[String]) -> bool {
    roots.iter().any(|root| is_inside(root, path))
}

/// Sort key and label of a changed file (the dsh `displayPathOf`; see
/// `WorkspaceChangedFile.display`).
///
/// The relative path inside the working directory, a `~` path under
/// the home directory, otherwise the absolute path.
#[must_use]
pub fn display_path_of(absolute: &str, cwd: &str, root: &str, home: &str) -> String {
    // The dsh precedence: only a file inside the cwd (or the repo root)
    // takes the relative spelling (the climb out carries `..` segments
    // for repo files above the cwd); a home file takes the `~/` form;
    // anything else stays absolute.
    if is_inside(cwd, absolute) || is_inside(root, absolute) {
        return relative_lexical(cwd, absolute).unwrap_or_else(|| to_posix(absolute));
    }
    if !home.is_empty() && is_inside(home, absolute) {
        let relative = Path::new(absolute)
            .strip_prefix(Path::new(home))
            .unwrap_or_else(|_| Path::new(absolute));
        return format!("~/{}", to_posix(&relative.to_string_lossy()));
    }
    to_posix(absolute)
}

/// The durable `path` field (the dsh `durablePathOf`): relative inside
/// the working directory, absolute elsewhere — the path the Web client
/// opens the file through.
#[must_use]
pub fn durable_path_of(absolute: &str, cwd: &str) -> String {
    if is_inside(cwd, absolute) {
        let relative = Path::new(absolute)
            .strip_prefix(Path::new(cwd))
            .unwrap_or_else(|_| Path::new(absolute));
        return to_posix(&relative.to_string_lossy());
    }
    to_posix(absolute)
}

/// Code-unit order of display paths (the dsh `compareDisplay`), which
/// places `../` and absolute paths before letters and matches git's own
/// listing order for relative paths.
#[must_use]
pub fn compare_display(a: &str, b: &str) -> std::cmp::Ordering {
    a.cmp(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_mapping_keeps_slash_paths() {
        assert_eq!(to_posix("a/b/c"), "a/b/c");
    }

    #[test]
    fn inside_covers_root_and_descendants_only() {
        let root = "/repo";
        assert!(is_inside(root, "/repo"));
        assert!(is_inside(root, "/repo/src/main.rs"));
        assert!(!is_inside(root, "/repository"));
        assert!(!is_inside(root, "/repo/../elsewhere"));
    }

    #[test]
    fn lexical_resolve_joins_and_normalizes() {
        assert_eq!(resolve_lexical("/repo", "src/main.rs"), "/repo/src/main.rs");
        assert_eq!(resolve_lexical("/repo/sub", "../top.txt"), "/repo/top.txt");
        assert_eq!(resolve_lexical("/repo", "/abs/x.txt"), "/abs/x.txt");
    }

    #[test]
    fn canonical_path_falls_back_through_the_nearest_existing_ancestor() {
        let scratch = std::env::temp_dir().join(format!(
            "fr-changes-paths-{}-{}",
            std::process::id(),
            uuid_like()
        ));
        let nested = scratch.join("missing/dir/file.txt");
        let canonical = canonical_path(&nested.to_string_lossy());
        // The existing prefix resolves (possibly through a symlinked
        // temp root); the missing tail rides verbatim.
        assert!(canonical.ends_with("missing/dir/file.txt"));
        assert!(canonical.contains("fr-changes-paths"));
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn temporary_roots_cover_both_spellings() {
        let roots = temporary_roots();
        // The platform temp area is always a root; `/tmp` joins only
        // when it is a distinct spelling (a canonical /tmp dedups to
        // one entry — the dsh Set dedup).
        assert_ne!(roots.len(), 0);
        assert!(
            roots
                .iter()
                .any(|root| root == &std::env::temp_dir().to_string_lossy())
        );
        let scratch = std::env::temp_dir().join(format!(
            "fr-changes-tmp-{}-{pid}",
            uuid_like(),
            pid = std::process::id()
        ));
        std::fs::create_dir_all(&scratch).expect("scratch dir creates");
        let path = scratch.join("x.txt");
        assert!(is_temporary_path(&path.to_string_lossy(), &roots));
        assert!(!is_temporary_path("/repo/x.txt", &roots));
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn display_and_durable_paths_follow_the_dsh_precedence() {
        let cwd = "/repo/sub";
        let root = "/repo";
        let home = "/home/dev";
        assert_eq!(display_path_of("/repo/sub/a.txt", cwd, root, home), "a.txt");
        assert_eq!(
            display_path_of("/repo/other/b.txt", cwd, root, home),
            "../other/b.txt"
        );
        assert_eq!(
            display_path_of("/home/dev/c.txt", cwd, root, home),
            "~/c.txt"
        );
        assert_eq!(display_path_of("/var/d.txt", cwd, root, home), "/var/d.txt");
        assert_eq!(durable_path_of("/repo/sub/a.txt", cwd), "a.txt");
        assert_eq!(durable_path_of("/var/d.txt", cwd), "/var/d.txt");
    }

    #[test]
    fn compare_display_is_code_unit_order() {
        use std::cmp::Ordering;
        assert_eq!(compare_display("../a", "b"), Ordering::Less);
        assert_eq!(compare_display("a.txt", "a.txt"), Ordering::Equal);
        assert_eq!(compare_display("z.txt", "a.txt"), Ordering::Greater);
    }

    /// A short unique suffix without pulling the uuid crate into this
    /// module's tests.
    fn uuid_like() -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        format!("{now:x}")
    }
}
