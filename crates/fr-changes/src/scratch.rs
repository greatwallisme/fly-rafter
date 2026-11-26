// Rust guideline compliant 2026-11-26
//! Test-only temporary-directory guards.
//!
//! Every temporary directory these tests create is removed by `Drop`, not by a
//! trailing statement: a panicking assertion or an interrupted run would skip
//! a trailing `remove_dir_all` and leave the directory behind (the
//! `residue` gate then fails on the next full run).
//!
//! This module is crate-private and compiled only under `cfg(test)`.

use std::path::{Path, PathBuf};

/// One temporary directory removed on drop.
#[derive(Debug)]
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Creates `<temp>/<prefix><pid>-<nanos>` and returns its guard.
    ///
    /// # Panics
    ///
    /// Panics when the directory cannot be created (a broken test
    /// environment is a test failure, not a silent skip).
    pub fn create(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "{prefix}{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&path).expect("scratch dir creates");
        Self { path }
    }

    /// The guard's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The guard's path in the owned display form the git seams carry.
    pub fn text(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
