//! Poison-tolerant lock helpers shared by the entry crates.
//!
//! The ACP bridge and the SDK server both update shared cells from many
//! plugin-owned threads; a panicking thread must not wedge the other
//! sessions, so a poisoned mutex is recovered through its inner value (the
//! fr-mcp-mount precedent) instead of aborting the caller.
//!
//! The two entry crates carried byte-identical private copies of this
//! module; one definition lives here so the recovery policy cannot drift
//! between them.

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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;

    /// A poisoned lock still answers: the recovery reads the value the
    /// panicking holder left behind instead of aborting the caller.
    #[test]
    fn a_poisoned_lock_still_answers() {
        let cell = Arc::new(Mutex::new(7_u32));
        let panicked = Arc::clone(&cell);
        let _ = thread::spawn(move || {
            let _guard = panicked.lock().expect("fresh lock");
            panic!("poison the cell");
        })
        .join();
        assert!(cell.is_poisoned(), "the helper target must be poisoned");
        assert_eq!(*super::lock(&cell), 7);
    }

    /// A poisoned condition variable's wait still returns its guard.
    ///
    /// The guard is taken before the notifier spawns, so the notifier must
    /// block on the mutex until the waiter parks inside `wait` (which
    /// releases it atomically): the helper is really exercised and no
    /// notification can be lost.
    #[test]
    fn a_poisoned_wait_still_answers() {
        let pair = Arc::new((Mutex::new(0_u32), Condvar::new()));
        let panicked = Arc::clone(&pair);
        let _ = thread::spawn(move || {
            let _guard = panicked.0.lock().expect("fresh lock");
            panic!("poison the pair");
        })
        .join();
        assert!(pair.0.is_poisoned(), "the helper target must be poisoned");
        let mut guard = super::lock(&pair.0);
        let notified = Arc::clone(&pair);
        let waiter_notify = thread::spawn(move || {
            // A poisoned lock still hands out the guard; the recovery is
            // exactly what the helper under test performs.
            let mut guard = notified
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = 1;
            drop(guard);
            notified.1.notify_all();
        });
        while *guard == 0 {
            guard = super::wait(&pair.1, guard);
        }
        drop(guard);
        waiter_notify.join().expect("the notifier finishes");
    }
}

// Rust guideline compliant 2026-10-23
