//! Phase 31.5 zero-residue pin: the temp-dir families this crate's tests
//! create must be gone by the time this binary runs (cargo runs test
//! binaries serially, and persistent leaks survive on disk across runs,
//! so suite ordering does not weaken the pin).

/// Directory entries under `temp_dir` carrying one of the family prefixes.
fn residue(prefixes: &[&str]) -> Vec<std::path::PathBuf> {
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
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            hits.push(entry.path());
        }
    }
    hits
}

#[test]
fn no_family_residue_under_temp_dir() {
    let hits = residue(&[
        "fr-18a-",
        "fr-18b-",
        "fr-20mcp-",
        "fr-21c-",
        "fr-22c-",
        "fr-22e-",
        "fr-acp-",
        "fr-bin-",
        "fr-changes-",
        "fr-settings-tests-",
        "fr-image-residency-",
        "fr-provider-",
        "fr-sdk-",
        "fr-tui-",
        "fr-smoke-",
        "fr-web-",
    ]);
    assert!(
        hits.is_empty(),
        "temp-dir residue from earlier runs: {hits:?}"
    );
}
