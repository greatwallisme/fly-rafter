//! Poison-tolerant lock helpers.
//!
//! The bridge's shared cells are updated by many plugin-owned threads; a
//! panicking thread must not wedge the connection's other sessions, so a
//! poisoned mutex is recovered through its inner value (the fr-mcp-mount
//! precedent) instead of aborting the caller.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// Locks one mutex, recovering the inner value from a poisoned lock.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Parks one condition variable, recovering the inner value from a
/// poisoned lock.
pub fn wait<'a, T>(condition: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    condition
        .wait(guard)
        .unwrap_or_else(PoisonError::into_inner)
}
