//! Poison-tolerant lock helpers.
//!
//! The server's shared cells are updated by the notify worker and the
//! request handler threads; a panicking thread must not wedge the other
//! sessions, so a poisoned mutex is recovered through its inner value
//! (the fr-acp precedent) instead of aborting the caller.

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
