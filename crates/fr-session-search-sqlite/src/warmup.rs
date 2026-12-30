// Rust guideline compliant 2026-12-30
//! The paced background warmup loop (dsh `session-search-sqlite`
//! `scheduleBackground` / `background`).
//!
//! After `warmup-delay-ms` one slice runs; while work remains, the next
//! slice is scheduled after `min(max-warmup-pause-ms, max(background-pause-ms,
//! ceil(elapsed * warmup-cooldown-multiplier)))`. An idle source stops the
//! loop until a later query or event wakes the provider.

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::index::{ResolvedConfig, SearchProvider};

/// One paced warmup worker's stop signal.
struct StopSignal {
    stopped: AtomicBool,
    lock: Mutex<()>,
    condvar: Condvar,
}

impl StopSignal {
    const fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            lock: Mutex::new(()),
            condvar: Condvar::new(),
        }
    }

    fn stop(&self) {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.stopped.store(true, Ordering::Release);
        self.condvar.notify_all();
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Waits up to `duration`; answers `false` when stopped.
    fn wait(&self, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        let mut guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if self.stopped.load(Ordering::Acquire) {
                return false;
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return true;
            };
            if remaining.is_zero() {
                return true;
            }
            let (next, _) = self
                .condvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            guard = next;
        }
    }
}

/// The pause after one warmup slice (dsh `background`): scaled by the
/// slice duration, floored at the background pause, and capped.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "config bounds keep the millisecond values inside the exact integer range"
)]
pub fn warmup_pause_ms(
    elapsed: Duration,
    background_pause_ms: u64,
    cooldown_multiplier: f64,
    max_pause_ms: u64,
) -> u64 {
    let elapsed_ms = elapsed.as_secs_f64() * 1_000.0;
    let scaled = (elapsed_ms * cooldown_multiplier).ceil();
    let pause = scaled
        .max(background_pause_ms as f64)
        .min(max_pause_ms as f64);
    pause as u64
}

/// The spawned warmup worker.
pub struct WarmupWorker {
    signal: Arc<StopSignal>,
    handle: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for WarmupWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarmupWorker")
            .field("stopped", &self.signal.is_stopped())
            .finish_non_exhaustive()
    }
}

impl WarmupWorker {
    /// Spawns the warmup loop for one provider (dsh
    /// `scheduleBackground('warmup', warmupDelayMs)`); answers `None` when
    /// warmup is disabled or the thread cannot start.
    #[must_use]
    pub fn spawn(provider: Arc<SearchProvider>, config: &ResolvedConfig) -> Option<Self> {
        if !config.warmup {
            return None;
        }
        let signal = Arc::new(StopSignal::new());
        let thread_signal = Arc::clone(&signal);
        let delay = Duration::from_millis(config.warmup_delay_ms);
        let background_pause_ms = config.background_pause_ms;
        let cooldown_multiplier = config.warmup_cooldown_multiplier;
        let max_pause_ms = config.max_warmup_pause_ms;
        let handle = thread::Builder::new()
            .name("fr-session-search-warmup".to_owned())
            .spawn(move || {
                run_warmup(
                    &provider,
                    &thread_signal,
                    delay,
                    background_pause_ms,
                    cooldown_multiplier,
                    max_pause_ms,
                );
            })
            .map_err(|error| {
                let _ = writeln!(
                    std::io::stderr(),
                    "fr: session-search: warmup thread failed to start: {error}"
                );
                error
            })
            .ok()?;
        Some(Self {
            signal,
            handle: Some(handle),
        })
    }

    /// Signals the worker and joins it; teardown joins before closing the
    /// provider so no slice runs against a closed state.
    pub fn shutdown(&mut self) {
        self.signal.stop();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WarmupWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_warmup(
    provider: &SearchProvider,
    signal: &StopSignal,
    delay: Duration,
    background_pause_ms: u64,
    cooldown_multiplier: f64,
    max_pause_ms: u64,
) {
    if !signal.wait(delay) {
        return;
    }
    loop {
        if signal.is_stopped() {
            return;
        }
        let started = Instant::now();
        let progress = match provider.background_slice(&|| signal.is_stopped()) {
            Ok(progress) => progress,
            Err(error) => {
                if !signal.is_stopped() {
                    let _ = writeln!(
                        std::io::stderr(),
                        "fr: session-search: warmup indexing failed: {}",
                        error.to_wire()
                    );
                }
                return;
            }
        };
        if signal.is_stopped() || progress.idle {
            return;
        }
        let pause = warmup_pause_ms(
            started.elapsed(),
            background_pause_ms,
            cooldown_multiplier,
            max_pause_ms,
        );
        if !signal.wait(Duration::from_millis(pause)) {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
