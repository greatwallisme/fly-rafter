//! Phase 31.5 zero-residue pin: the temp-dir families this crate's tests
//! create must be gone by the time this binary runs (cargo runs test
//! binaries serially, and persistent leaks survive on disk across runs,
//! so suite ordering does not weaken the pin). The shell's family is the
//! per-test rc files, so this pin scans files rather than directories.

/// File entries under `temp_dir` carrying one of the family prefixes.
fn residue_files(prefixes: &[&str]) -> Vec<std::path::PathBuf> {
    let mut hits = Vec::new();
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return hits;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !prefixes.iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        if entry.file_type().is_ok_and(|t| t.is_file()) {
            hits.push(entry.path());
        }
    }
    hits
}

#[test]
fn no_family_residue_under_temp_dir() {
    let hits = residue_files(&["fr-shell-session-test-rc-"]);
    assert!(
        hits.is_empty(),
        "temp-dir residue from earlier runs: {hits:?}"
    );
}
