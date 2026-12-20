//! Process-environment snapshot for plugin activation (M5).
//!
//! The entry crate captures the process environment once at startup; plugin
//! crates read through this module instead of calling `std::env::var`
//! directly. When no snapshot was installed (unit tests, library consumers),
//! the accessors fall back to the live process environment so test fixtures
//! keep their existing behavior.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::sync::OnceLock;

static SNAPSHOT: OnceLock<HashMap<OsString, OsString>> = OnceLock::new();

/// Captures the process environment once for this process.
///
/// Idempotent: the first call wins; later calls are no-ops.
pub fn install_process_snapshot() {
    let _ = SNAPSHOT.set(std::env::vars_os().collect());
}

/// Whether a startup snapshot is installed.
#[must_use]
pub fn snapshot_installed() -> bool {
    SNAPSHOT.get().is_some()
}

fn lookup(name: &OsStr) -> Option<&'static OsString> {
    SNAPSHOT.get()?.get(name)
}

/// Reads one environment variable (snapshot first, live process fallback).
///
/// # Errors
///
/// Returns the same [`std::env::VarError`] as [`std::env::var`] when the
/// variable is absent or not valid Unicode.
pub fn var<K: AsRef<OsStr>>(key: K) -> Result<String, std::env::VarError> {
    let key = key.as_ref();
    if let Some(value) = lookup(key) {
        return value
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| std::env::VarError::NotUnicode(value.clone()));
    }
    std::env::var(key)
}

/// Reads one environment variable as an OS string (snapshot first).
#[must_use]
pub fn var_os<K: AsRef<OsStr>>(key: K) -> Option<OsString> {
    let key = key.as_ref();
    if let Some(value) = lookup(key) {
        return Some(value.clone());
    }
    std::env::var_os(key)
}

/// Iterates the process environment (snapshot first, live process fallback).
#[must_use]
pub fn vars() -> Vec<(String, String)> {
    if let Some(snapshot) = SNAPSHOT.get() {
        return snapshot
            .iter()
            .filter_map(|(key, value)| Some((key.to_str()?.to_owned(), value.to_str()?.to_owned())))
            .collect();
    }
    std::env::vars().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_reads_the_live_environment() {
        if snapshot_installed() {
            return;
        }
        let key = "PATH";
        assert_eq!(var(key).ok(), std::env::var(key).ok());
        assert_eq!(var_os(key), std::env::var_os(key));
    }
}
