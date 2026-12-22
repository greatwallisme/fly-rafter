// Rust guideline compliant 2026-11-16
//! The process-exit force-stop registry (the dsh
//! `process.prependListener('exit', ...)` arm).
//!
//! The dsh `subprocess-local` plugin registers a synchronous `process
//! 'exit'` listener whose whole job is `terminateForHostExit`: SIGKILL
//! every live managed tree. It exists because the graceful teardown
//! (`disposeManagedProcesses`) waits for whole ranges to exit under the
//! composition's shutdown grace, while the host's force-exit watchdog
//! fires when that grace expires. The listener is the last hop: it cannot
//! await, has no timers, and takes no framework lock.
//!
//! Rust has no `process 'exit'` event; `libc::atexit` is the exact twin
//! (it runs synchronously during process exit, including after
//! `std::process::exit`, with the same no-await, no-reactor constraints).
//! This registry therefore records the *handles* — each exposing its own
//! synchronous force-stop — in a `Mutex<Vec<..>>` outside every plugin
//! instance lock, so a teardown wedged on that lock cannot stop the
//! force-stop. Only the handles' own small internal locks are taken, which
//! is exactly what the dsh listener does when it walks its `live` and
//! `terminals` sets.
//!
//! Windows is covered by the containment tier itself: the Job Object's
//! `KILL_ON_JOB_CLOSE` limit terminates the tree when the process dies, so
//! the registry is a no-op there (the dsh Windows arm makes the same trade
//! through its job handle).

use std::sync::Arc;

/// One target the host-exit handler force-stops.
///
/// Implementors own an OS process tree and expose the synchronous,
/// timer-free SIGKILL leg their graceful teardown cannot run once the
/// shutdown grace expired.
pub trait HostExitTarget: Send + Sync {
    /// Force-stops the target's tree without timers or awaits.
    ///
    /// Must be safe on an already-exited target (a no-op) and must not
    /// block on a child. The default is a no-op for a target that owns no
    /// OS process.
    fn terminate_for_host_exit(&self) {}
}

/// The registered targets, walked once during process exit. Each entry
/// carries the process group id that addresses it, so any holder of that id
/// can retire the registration without owning the handle.
#[cfg(unix)]
static TARGETS: std::sync::Mutex<Vec<(i32, Arc<dyn HostExitTarget>)>> =
    std::sync::Mutex::new(Vec::new());

/// Whether the `atexit` handler is installed (single-shot).
#[cfg(unix)]
static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Registers one target for the process-exit force-stop.
///
/// Registration is idempotent per identity: a target registered twice (a
/// retry path) contributes one kill. The caller retires the target once its
/// tree is observed gone, which also releases the registry's strong
/// reference.
pub fn register(group_pid: i32, target: Arc<dyn HostExitTarget>) {
    #[cfg(unix)]
    {
        install();
        let mut targets = TARGETS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !targets.iter().any(|(known, _)| *known == group_pid) {
            targets.push((group_pid, target));
        }
    }
    #[cfg(windows)]
    let _ = (group_pid, target);
}

/// Drops one target once its tree is observed gone, so the exit handler
/// never signals a pid a later spawn could reuse and the registry does not
/// pin the handle.
pub fn retire(group_pid: i32) {
    #[cfg(unix)]
    {
        let mut targets = TARGETS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        targets.retain(|(known, _)| *known != group_pid);
    }
    #[cfg(windows)]
    let _ = group_pid;
}

/// Whether one process group id currently holds a registration.
#[must_use]
pub fn contains(group_pid: i32) -> bool {
    #[cfg(unix)]
    {
        TARGETS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|(known, _)| *known == group_pid)
    }
    #[cfg(windows)]
    {
        let _ = group_pid;
        false
    }
}

/// The registered target count (the registry's observable shape).
#[must_use]
pub fn registered() -> usize {
    #[cfg(unix)]
    {
        TARGETS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
    #[cfg(windows)]
    {
        0
    }
}

/// Installs the `atexit` handler exactly once.
#[cfg(unix)]
fn install() {
    if INSTALLED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    // SAFETY: `atexit` takes one `extern "C" fn()` pointer and only calls
    // it during process exit. `on_process_exit` has exactly that
    // signature: it clones a static registry and calls each target's
    // synchronous force-stop, with no runtime, no await and no unwinding.
    // The `swap` above makes the registration single-shot.
    let _ignored = unsafe { libc::atexit(on_process_exit) };
}

/// The `atexit` handler: force-stop every registered target, then run the
/// registered exit cleanup legs.
#[cfg(unix)]
extern "C" fn on_process_exit() {
    let targets: Vec<Arc<dyn HostExitTarget>> = TARGETS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|(_, target)| Arc::clone(target))
        .collect();
    for target in targets {
        target.terminate_for_host_exit();
    }
    let cleanups: Vec<Arc<dyn Fn() + Send + Sync>> = CLEANUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for cleanup in cleanups {
        cleanup();
    }
}

/// Synchronous, timer-free cleanup legs run once during process exit (the
/// dsh `process.once('exit')` arm beside the force-stop listener).
#[cfg(unix)]
static CLEANUPS: std::sync::Mutex<Vec<Arc<dyn Fn() + Send + Sync>>> =
    std::sync::Mutex::new(Vec::new());

/// Registers one exit cleanup, idempotently per pointer identity.
///
/// The leg must be synchronous and must not block: it runs inside `atexit`,
/// after the graceful teardown has already had its chance. dsh uses the same
/// arm to `rmdirSync` the private spill directory, which is best-effort by
/// design (a non-empty directory stays).
#[cfg(unix)]
pub fn register_cleanup(cleanup: fn()) {
    install();
    let cleanup: Arc<dyn Fn() + Send + Sync> = Arc::new(cleanup);
    let mut cleanups = CLEANUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Function pointers are zero-sized items, so identity is pointer equality
    // on the erased `Arc`: a second registration of the same `fn` is dropped.
    let pointer = Arc::as_ptr(&cleanup).cast::<()>();
    if !cleanups
        .iter()
        .any(|known| Arc::as_ptr(known).cast::<()>() == pointer)
    {
        cleanups.push(cleanup);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{HostExitTarget, contains, register, retire};

    /// A probe target counting its force-stops.
    #[derive(Debug, Default)]
    struct Probe(AtomicUsize);

    impl HostExitTarget for Probe {
        fn terminate_for_host_exit(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Registration is per-identity idempotent and retire removes exactly
    /// one: the exit handler must not accumulate one kill per spawn, and a
    /// retired target must leave no stale registration behind.
    #[test]
    fn registration_is_idempotent_and_retire_removes() {
        // The ids sit outside the real pid space; presence checks stay
        // independent of concurrent spawns in this process.
        let first = 4_242_001;
        let second = 4_242_002;
        assert!(!contains(first));
        register(first, Arc::new(Probe::default()) as Arc<dyn HostExitTarget>);
        register(first, Arc::new(Probe::default()) as Arc<dyn HostExitTarget>);
        assert!(contains(first), "a distinct group id registers");
        register(
            second,
            Arc::new(Probe::default()) as Arc<dyn HostExitTarget>,
        );
        assert!(contains(second), "the second group id registers");
        retire(first);
        assert!(!contains(first), "retire removes the target");
        assert!(contains(second), "retire leaves the other target alone");
        retire(first);
        assert!(!contains(first), "a second retire is a no-op");
        assert!(contains(second));
        retire(second);
        assert!(!contains(second), "the registry drains back");
    }
}
