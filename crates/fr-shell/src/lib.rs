// Rust guideline compliant 2026-10-29
//! The shell execution seam, the managed-range subprocess service, and the
//! background-job registry (dsh `shell` + `bash-local` + `bash-sandbox` +
//! `pwsh-local` + `pwsh-sandbox` + `subprocess` + `subprocess-local` +
//! `jobs` + `jobs-local`, one crate per PRD 4.5 and Q93-A).
//!
//! Three services ride one export table with artifact-unique method
//! bands (the 1000+ precedent): `'subprocess'` keeps the low band,
//! `'jobs'` occupies the 1000+ band, and `'shell'` the 2000+ band.
//! Because the dougong instance lock spans a whole wire call (dougong-
//! dylib `enter_exclusive`), no handler blocks unboundedly: process
//! spawns return immediately, and waits ride bounded slice calls driven
//! by the consumer.
//!
//! The long-running coupling stays in-crate: `shell` start registers
//! the command as a job with the process's output sources (the dsh
//! bash tool's `startJob` absorbed into the seam) and the job pump
//! drains the process streams into the ring. Sandbox consumption goes
//! cross-plugin through the `'sandbox'` confinement endpoint
//! (`fr-sandbox`); session lifecycle records for owned jobs go through
//! `'session-persistence'` as plugin records.
//!
//! The domain vocabulary and the executors land module-for-module
//! ([`jobs_types`], [`ring`], [`pump`], [`jobs_local`], [`subprocess`],
//! [`shell_types`], [`executors`], [`service`], [`plugin_shell`]).

use std::sync::{Mutex, MutexGuard};

pub mod executors;
pub mod host_exit;
pub mod inspect;
pub mod jobs_archive;
pub mod jobs_local;
pub mod jobs_types;
pub mod output;
pub mod plugin_shell;
pub mod pump;
pub mod remote;
pub mod ring;
pub mod service;
pub mod shell_types;
pub mod subprocess;
pub mod terminal;
pub mod terminal_bash;
pub mod terminal_browser;
pub mod terminal_buffer;
pub mod terminal_panel;
pub mod terminal_registry;
pub mod terminal_sanitize;
pub mod terminal_session;

#[cfg(test)]
mod jobs_archive_tests;

/// Locks one mutex, recovering from poisoning.
///
/// The dougong `catch_unwind` folds a panic on the `extern "C"` face into
/// `STATUS_HOST_ERROR`, so a poisoned lock reached from any wire handler
/// would otherwise make every later call on that object answer host errors
/// with no way to heal (the fr-tools judgment: a panicked member leaves the
/// object usable). Every module in this crate shares this one helper so the
/// recovery policy has a single implementation; the dsh runtime has no
/// poisoning concept, so recovering is the faithful port.
pub(crate) fn recover<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
