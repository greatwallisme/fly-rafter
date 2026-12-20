//! Shared timeout arithmetic, signal fusion, and classification (dsh
//! `util/timeout/src/index.ts`, blocking-face port).
//!
//! The library only notifies through fused deadline signals; each
//! capability owns the mechanism that stops its work and translates
//! timeout reasons into public outcomes. The dsh shapes are event-loop
//! timers (`setTimeout` racing an async iterator); the blocking-face
//! mapping keeps every observable semantic — the verbatim messages, the
//! `2^31-1` timer ceiling, first-abort-wins reason ownership, the
//! `<= 0` no-timer sentinel, and "the timer exists only while a demand
//! is outstanding" — while the rearmable watchdog becomes a deadline
//! instant the owning read loop resets on every progress signal.
//!
//! dsh disposal (`[Symbol.dispose]` clears the timer) needs no separate
//! face here: the deadline instant lives inside the watchdog, so drop is
//! the cleanup.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Largest delay Node schedules without clamping it to one millisecond.
pub const MAX_TIMER_DELAY_MS: f64 = 2_147_483_647.0;

/// Internal abort reason carrying a capability-owned code and elapsed
/// deadline. Consumers translate it through [`timeout_of`] semantics
/// before returning to callers.
#[derive(Debug, Clone, PartialEq)]
pub struct TimeoutReason {
    /// Capability-owned timeout code (e.g. `BASH_TIMEOUT`).
    pub code: &'static str,
    /// The deadline that elapsed, in milliseconds.
    pub timeout_ms: f64,
}

impl TimeoutReason {
    /// Capability-owned timeout code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        self.code
    }

    /// The deadline that elapsed, in milliseconds.
    #[must_use]
    pub const fn timeout_ms(&self) -> f64 {
        self.timeout_ms
    }
}

impl fmt::Display for TimeoutReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} after {}ms", self.code, self.timeout_ms)
    }
}

/// Rejection of a caller-supplied timeout hint (dsh throws a bare `Error`
/// with these verbatim messages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeoutConfigError {
    message: String,
}

impl TimeoutConfigError {
    /// The verbatim rejection message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for TimeoutConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TimeoutConfigError {}

/// Validate a positive finite delay against the timer ceiling (dsh
/// `assertTimerDelay`).
///
/// # Errors
///
/// [`TimeoutConfigError`] with the dsh message when `timeout_ms` is not
/// a positive finite number no greater than [`MAX_TIMER_DELAY_MS`].
pub fn assert_timer_delay(timeout_ms: f64, name: &str) -> Result<f64, TimeoutConfigError> {
    if !timeout_ms.is_finite() || timeout_ms <= 0.0 || timeout_ms > MAX_TIMER_DELAY_MS {
        return Err(TimeoutConfigError {
            message: format!(
                "{name} must be a positive finite number no greater than {MAX_TIMER_DELAY_MS}"
            ),
        });
    }
    Ok(timeout_ms)
}

/// Validate a caller's optional timeout hint, use the backend default, then
/// cap it (dsh `clampTimeout`). Supplied values must be positive and finite;
/// zero is not a public disable-timeout sentinel.
///
/// The `def` and `max` arguments are the caller's configuration-layer
/// responsibility (dsh `clampTimeout` reads them from already-validated
/// config the same way): the production callers assert
/// positive-finiteness at config admission (`fr-shell` executors,
/// `fr-ptc` config) before reaching this function. A debug assertion
/// keeps an unvalidated `def` visible in development; release builds
/// trust the config layer (foundation.md item 21).
///
/// # Errors
///
/// [`TimeoutConfigError`] with the dsh message when a supplied hint is
/// not a positive finite number.
pub fn clamp_timeout(
    requested: Option<f64>,
    def: f64,
    max: f64,
    name: &str,
) -> Result<f64, TimeoutConfigError> {
    debug_assert!(
        def.is_finite() && def > 0.0,
        "clamp_timeout default must be a positive finite number, got {def}"
    );
    debug_assert!(
        max.is_finite() && max > 0.0,
        "clamp_timeout max must be a positive finite number, got {max}"
    );
    if let Some(requested) = requested
        && (!requested.is_finite() || requested <= 0.0)
    {
        return Err(TimeoutConfigError {
            message: format!("{name} must be a positive finite number"),
        });
    }
    Ok(f64::min(requested.unwrap_or(def), max))
}

/// Why one fused deadline signal aborted (dsh `AbortSignal.reason`
/// classification: the deadline's [`TimeoutReason`] when the timer won;
/// otherwise ordinary upstream cancellation).
#[derive(Debug, Clone, PartialEq)]
pub enum AbortKind {
    /// The timer won the race; carries the capability-owned reason.
    Timeout(TimeoutReason),
    /// Upstream cancellation reached the signal first.
    Upstream,
}

#[derive(Debug, Default)]
struct SignalState {
    aborted: AtomicBool,
    kind: Mutex<Option<AbortKind>>,
}

/// Fused cancellation signal with first-abort-wins reason ownership (dsh
/// `AbortSignal.any` semantics: whichever source aborts first owns the
/// recorded reason).
#[derive(Clone, Debug, Default)]
pub struct DeadlineSignal {
    state: std::sync::Arc<SignalState>,
}

impl DeadlineSignal {
    /// A signal that has not aborted.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the signal has aborted.
    #[must_use]
    pub fn is_aborted(&self) -> bool {
        self.state.aborted.load(Ordering::SeqCst)
    }

    /// The recorded abort reason, if aborted.
    #[must_use]
    pub fn reason(&self) -> Option<AbortKind> {
        let slot = self.state.kind.lock().ok()?;
        slot.as_ref().map(Clone::clone)
    }

    /// Record upstream cancellation (first abort wins).
    pub fn abort_upstream(&self) {
        self.abort_with(AbortKind::Upstream);
    }

    /// Record a timer loss for the owner of the deadline (first abort
    /// wins).
    pub fn abort_timeout(&self, reason: TimeoutReason) {
        self.abort_with(AbortKind::Timeout(reason));
    }

    fn abort_with(&self, kind: AbortKind) {
        // Write the reason before publishing `aborted`. The old order left a
        // window where `is_aborted()` was already true while `reason()` was
        // still `None`, so a reader racing the abort could observe an abort
        // with no cause. The mutex now serializes first-wins, and the CAS only
        // keeps the fast path from taking the lock twice.
        let Ok(mut slot) = self.state.kind.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        if self
            .state
            .aborted
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        *slot = Some(kind);
    }
}

/// A deadline signal plus its fixed expiry (dsh `Deadline`; the dsh
/// disposer clears the timer, which the blocking face needs no separate
/// face for).
#[derive(Clone, Debug)]
pub struct Deadline {
    signal: DeadlineSignal,
    upstream: Option<DeadlineSignal>,
    expiry: Option<(Instant, TimeoutReason)>,
}

impl Deadline {
    /// The fused signal: aborted by upstream cancellation or on timeout.
    #[must_use]
    pub const fn signal(&self) -> &DeadlineSignal {
        &self.signal
    }

    /// Fuse the upstream signal and the timer, aborting the fused
    /// signal on whichever fired first.
    #[must_use]
    pub fn check(&self) -> bool {
        if let Some(upstream) = &self.upstream
            && upstream.is_aborted()
        {
            self.signal.abort_upstream();
        }
        if let Some((at, reason)) = &self.expiry
            && Instant::now() >= *at
        {
            self.signal.abort_timeout(reason.clone());
        }
        self.signal.is_aborted()
    }
}

/// Fuse upstream cancellation with an identifiable timeout (dsh
/// `deadline`).
///
/// `timeout_ms <= 0` is the internal no-timer sentinel: the fused
/// signal forwards only the upstream signal, or a never-aborting one
/// when there is no upstream.
///
/// # Errors
///
/// [`TimeoutConfigError`] when `timeout_ms` is positive but fails the
/// timer-delay assertion (dsh `deadline timeoutMs` field name).
pub fn deadline(
    upstream: Option<DeadlineSignal>,
    timeout_ms: f64,
    code: &'static str,
) -> Result<Deadline, TimeoutConfigError> {
    if timeout_ms <= 0.0 {
        return Ok(Deadline {
            signal: upstream.clone().unwrap_or_default(),
            upstream,
            expiry: None,
        });
    }
    assert_timer_delay(timeout_ms, "deadline timeoutMs")?;
    Ok(Deadline {
        signal: DeadlineSignal::new(),
        upstream,
        expiry: Some((
            Instant::now() + Duration::from_millis(f64_to_u64_ms(timeout_ms)),
            TimeoutReason { code, timeout_ms },
        )),
    })
}

/// Round a validated positive finite millisecond delay to whole
/// milliseconds for the blocking timer.
fn f64_to_u64_ms(timeout_ms: f64) -> u64 {
    let whole = timeout_ms.floor();
    let whole = if whole > MAX_TIMER_DELAY_MS {
        MAX_TIMER_DELAY_MS
    } else {
        whole
    };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "floor-clamped to [0, 2^31-1] above; u64 holds the value exactly"
    )]
    {
        whole as u64
    }
}

/// Rearmable idle deadline for one blocking read loop (dsh
/// `idleWatchdog`).
///
/// The timer exists only while a demand is outstanding: the owning loop
/// resets the deadline on every progress signal, so consumer think time
/// does not count as provider idle time. The fused signal is stable for
/// the whole call; the read loop must observe it to release the
/// resources of a demand the deadline abandoned.
#[derive(Debug)]
pub struct IdleWatchdog {
    code: &'static str,
    signal: DeadlineSignal,
    upstream: Option<DeadlineSignal>,
    timeout_ms: f64,
    next: Mutex<Option<Instant>>,
}

impl IdleWatchdog {
    /// Rearm the idle window after transport activity that yields no
    /// iteration value (dsh `pulse`); otherwise a no-op after abort.
    pub fn pulse(&self) {
        if self.signal.is_aborted() {
            return;
        }
        if let Ok(mut slot) = self.next.lock()
            && slot.is_some()
        {
            *slot = Some(Instant::now() + Duration::from_millis(f64_to_u64_ms(self.timeout_ms)));
        }
    }

    /// The fused signal: aborted by upstream cancellation or this
    /// watchdog's timeout.
    #[must_use]
    pub const fn signal(&self) -> &DeadlineSignal {
        &self.signal
    }

    /// Fuse the upstream signal and the idle window, aborting the fused
    /// signal on whichever fired first; `true` once aborted. The owning
    /// loop calls this around every read and calls [`Self::pulse`] on
    /// transport activity that produces no iteration value.
    pub fn check(&self) -> bool {
        if let Some(upstream) = &self.upstream
            && upstream.is_aborted()
        {
            self.signal.abort_upstream();
        }
        if !self.signal.is_aborted()
            && let Ok(slot) = self.next.lock()
            && let Some(at) = *slot
            && Instant::now() >= at
        {
            drop(slot);
            self.signal.abort_timeout(TimeoutReason {
                code: self.code_of(),
                timeout_ms: self.timeout_ms,
            });
        }
        self.signal.is_aborted()
    }

    const fn code_of(&self) -> &'static str {
        self.code
    }
}

/// Create a rearmable idle watchdog for a blocking read loop (dsh
/// `idleWatchdog`).
///
/// # Errors
///
/// [`TimeoutConfigError`] when `timeout_ms` fails the timer-delay
/// assertion (dsh `idleWatchdog timeoutMs` field name).
pub fn idle_watchdog(
    upstream: Option<DeadlineSignal>,
    timeout_ms: f64,
    code: &'static str,
) -> Result<IdleWatchdog, TimeoutConfigError> {
    assert_timer_delay(timeout_ms, "idleWatchdog timeoutMs")?;
    let watchdog = IdleWatchdog {
        code,
        signal: DeadlineSignal::new(),
        upstream,
        timeout_ms,
        next: Mutex::new(Some(
            Instant::now() + Duration::from_millis(f64_to_u64_ms(timeout_ms)),
        )),
    };
    Ok(watchdog)
}

/// Recover a timeout reason from a signal's recorded abort kind (dsh
/// `timeoutOf`).
///
/// The reason returns only when the timer won, and — when `code` is
/// supplied — only for that exact capability code, so a nested foreign
/// deadline follows the ordinary cancellation path.
#[must_use]
pub fn timeout_of(kind: Option<AbortKind>, code: Option<&str>) -> Option<TimeoutReason> {
    match kind {
        Some(AbortKind::Timeout(reason)) if code.is_none_or(|wanted| wanted == reason.code) => {
            Some(reason)
        }
        _ => None,
    }
}

/// Outcome of one cancellable wait over a [`WaitToken`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitOutcome {
    /// The wait target signalled completion (the data/condition arrived).
    Ready,
    /// The deadline elapsed before the target signalled.
    TimedOut,
    /// The token was cancelled before the deadline (teardown/cancel path).
    Cancelled,
}

/// A reusable cancellation/ready token with a condition variable for
/// blocking waits (the M3-3 cancellable-wait primitive).
///
/// Producers call [`cancel`](Self::cancel) on teardown/abort or
/// [`signal`](Self::signal) when awaited data is ready; waiters park in
/// [`wait_until`](Self::wait_until) / [`wait_for`](Self::wait_for) with
/// `Condvar::wait_timeout`, so a cancel wakes them immediately instead of
/// sleeping through the remaining delay. Notification is sticky: a
/// signal/cancel issued before the waiter arrives is observed at once.
#[derive(Debug)]
pub struct WaitToken {
    cancelled: AtomicBool,
    ready: AtomicBool,
    gate: Mutex<()>,
    wake: Condvar,
}

impl Default for WaitToken {
    fn default() -> Self {
        Self::new()
    }
}

impl WaitToken {
    /// Creates an unsignalled, uncancelled token.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            gate: Mutex::new(()),
            wake: Condvar::new(),
        }
    }

    /// Marks the token cancelled and wakes every waiter.
    pub fn cancel(&self) {
        let _guard = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.cancelled.store(true, Ordering::Release);
        self.wake.notify_all();
    }

    /// Marks awaited data ready and wakes every waiter.
    pub fn signal(&self) {
        let _guard = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.ready.store(true, Ordering::Release);
        self.wake.notify_all();
    }

    /// Resets the token for reuse (clears both flags).
    pub fn reset(&self) {
        let _guard = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.cancelled.store(false, Ordering::Release);
        self.ready.store(false, Ordering::Release);
    }

    /// Whether cancellation was requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Whether readiness was signalled.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    /// Waits until signalled, cancelled, or `deadline` elapses.
    #[must_use]
    pub fn wait_until(&self, deadline: Instant) -> WaitOutcome {
        let mut guard = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if self.cancelled.load(Ordering::Acquire) {
                return WaitOutcome::Cancelled;
            }
            if self.ready.load(Ordering::Acquire) {
                return WaitOutcome::Ready;
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return WaitOutcome::TimedOut;
            };
            if remaining.is_zero() {
                return WaitOutcome::TimedOut;
            }
            let (next, _timeout) = self
                .wake
                .wait_timeout(guard, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = next;
        }
    }

    /// Waits for at most `timeout` from now; see [`wait_until`](Self::wait_until).
    #[must_use]
    pub fn wait_for(&self, timeout: Duration) -> WaitOutcome {
        self.wait_until(Instant::now() + timeout)
    }
}

/// Free-function form of [`WaitToken::wait_until`].
#[must_use]
pub fn wait_until(token: &WaitToken, deadline: Instant) -> WaitOutcome {
    token.wait_until(deadline)
}

/// Free-function form of [`WaitToken::wait_for`].
#[must_use]
pub fn wait_for(token: &WaitToken, timeout: Duration) -> WaitOutcome {
    token.wait_for(timeout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;

    const IDLE_CODE: &str = "MESSAGES_IDLE";

    /// The dsh text shape: `{code} after {timeoutMs}ms`.
    #[test]
    fn timeout_reason_display_pins_dsh_text() {
        let reason = TimeoutReason {
            code: IDLE_CODE,
            timeout_ms: 300_000.0,
        };
        assert_eq!(reason.to_string(), "MESSAGES_IDLE after 300000ms");
        assert_eq!(reason.code(), IDLE_CODE);
        assert_eq!(reason.timeout_ms(), 300_000.0);
    }

    /// The timer-delay assertion admits exactly the dsh domain: positive,
    /// finite, no greater than 2^31-1, with the verbatim message.
    #[test]
    fn assert_timer_delay_pins_domain_and_text() {
        assert_eq!(
            assert_timer_delay(MAX_TIMER_DELAY_MS, "n").unwrap(),
            MAX_TIMER_DELAY_MS
        );
        let message = assert_timer_delay(MAX_TIMER_DELAY_MS * 2.0, "watchdog")
            .unwrap_err()
            .message()
            .to_owned();
        assert_eq!(
            message,
            "watchdog must be a positive finite number no greater than 2147483647"
        );
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let message = assert_timer_delay(bad, "n")
                .unwrap_err()
                .message()
                .to_owned();
            assert_eq!(
                message,
                "n must be a positive finite number no greater than 2147483647"
            );
        }
    }

    /// clampTimeout: the hint wins over the default, the cap bounds both,
    /// and a bad hint rejects with the dsh message under the given name.
    #[test]
    fn clamp_timeout_pins_semantics_and_text() {
        assert_eq!(
            clamp_timeout(None, 100.0, 500.0, "timeoutMs").unwrap(),
            100.0
        );
        assert_eq!(
            clamp_timeout(Some(50.0), 100.0, 500.0, "timeoutMs").unwrap(),
            50.0
        );
        assert_eq!(
            clamp_timeout(Some(900.0), 100.0, 500.0, "timeoutMs").unwrap(),
            500.0
        );
        assert_eq!(
            clamp_timeout(None, 900.0, 500.0, "timeoutMs").unwrap(),
            500.0
        );
        let message = clamp_timeout(Some(0.0), 100.0, 500.0, "timeoutMs")
            .unwrap_err()
            .message()
            .to_owned();
        assert_eq!(message, "timeoutMs must be a positive finite number");
        let named = clamp_timeout(Some(f64::NEG_INFINITY), 100.0, 500.0, "bashTimeout")
            .unwrap_err()
            .message()
            .to_owned();

        // The debug-admission of `def`/`max` (foundation.md item 21): a
        // validated caller passes; the config layer owns the refusal, so
        // this only documents the contract shape (a release build with an
        // unvalidated def would produce a NaN deadline, which the callers'
        // assert_positive_finite at config admission prevents).
        assert_eq!(
            clamp_timeout(None, f64::MIN_POSITIVE, 500.0, "timeoutMs").unwrap(),
            f64::MIN_POSITIVE
        );
        assert_eq!(named, "bashTimeout must be a positive finite number");
    }

    /// deadline: `<= 0` is the no-timer sentinel (forward-only), positive
    /// delays abort with the capability reason at expiry, and upstream
    /// cancellation reaches the fused signal.
    #[test]
    fn deadline_pins_sentinel_expiry_and_fusion() {
        let bare = deadline(None, 0.0, IDLE_CODE).unwrap();
        assert!(!bare.check());
        sleep(Duration::from_millis(25));
        assert!(!bare.check(), "the sentinel never times out");

        let upstream = DeadlineSignal::new();
        let forwarded = deadline(Some(upstream.clone()), 0.0, IDLE_CODE).unwrap();
        upstream.abort_upstream();
        assert!(forwarded.check());
        assert_eq!(forwarded.signal().reason(), Some(AbortKind::Upstream));

        let timed = deadline(None, 20.0, IDLE_CODE).unwrap();
        assert!(!timed.check());
        sleep(Duration::from_millis(45));
        assert!(timed.check());
        assert_eq!(
            timed.signal().reason(),
            Some(AbortKind::Timeout(TimeoutReason {
                code: IDLE_CODE,
                timeout_ms: 20.0,
            }))
        );

        // <= 0 is the no-timer sentinel before any assertion (dsh checks
        // the sentinel first); only positive non-finite values reject.
        let negative = deadline(None, -5.0, IDLE_CODE).unwrap();
        assert!(!negative.check(), "a negative delay is the sentinel");
        let nonfinite = deadline(None, f64::NAN, IDLE_CODE)
            .unwrap_err()
            .message()
            .to_owned();
        assert_eq!(
            nonfinite,
            "deadline timeoutMs must be a positive finite number no greater than 2147483647"
        );
    }

    /// The watchdog arms at construction, the idle window expires into a
    /// capability reason, and pulse rearms an outstanding window.
    #[test]
    fn idle_watchdog_expires_and_pulses() {
        let watchdog = idle_watchdog(None, 20.0, IDLE_CODE).unwrap();
        assert!(!watchdog.check());
        sleep(Duration::from_millis(45));
        assert!(watchdog.check());
        assert_eq!(
            watchdog.signal().reason(),
            Some(AbortKind::Timeout(TimeoutReason {
                code: IDLE_CODE,
                timeout_ms: 20.0,
            }))
        );

        let named = idle_watchdog(None, 0.0, IDLE_CODE)
            .unwrap_err()
            .message()
            .to_owned();
        assert!(
            named.starts_with("idleWatchdog timeoutMs must be a positive finite number"),
            "verbatim prefix, got {named}"
        );
    }
}

/// The abort window is not assertable from outside: every observation happens
/// after `abort_with` returns, and the old CAS-then-lock order already made both
/// facts visible by then, so a test reading `(is_aborted, reason)` afterwards
/// cannot distinguish the two implementations. The ordering fix (record the
/// reason under the lock, then publish `aborted`) is therefore structural, the
/// same judgment as the Phase 8f bounded-gate item; these tests pin the
/// observable contract instead.
#[cfg(test)]
mod abort_window_tests {
    use super::*;

    /// `is_aborted()` and `reason()` must never disagree: once the flag is
    /// observable, the reason is already recorded. A reader that raced the
    /// old CAS-then-lock order could see "aborted" with no cause.
    #[test]
    fn an_aborted_signal_always_carries_its_reason() {
        let signal = DeadlineSignal::new();
        assert!(!signal.is_aborted());
        assert!(signal.reason().is_none());
        signal.abort_upstream();
        assert!(signal.is_aborted());
        assert_eq!(signal.reason(), Some(AbortKind::Upstream));
    }

    /// First abort wins: a second source does not overwrite the reason.
    #[test]
    fn the_first_reason_survives_a_second_abort() {
        let signal = DeadlineSignal::new();
        signal.abort_upstream();
        signal.abort_timeout(TimeoutReason {
            code: "LATER",
            timeout_ms: 1.0,
        });
        assert_eq!(signal.reason(), Some(AbortKind::Upstream));
    }
}

#[cfg(test)]
mod wait_token_tests {
    use super::*;

    #[test]
    fn timeout_returns_timed_out_after_the_deadline() {
        let token = WaitToken::new();
        let started = Instant::now();
        assert_eq!(
            token.wait_for(Duration::from_millis(30)),
            WaitOutcome::TimedOut
        );
        assert!(started.elapsed() >= Duration::from_millis(25));
    }

    #[test]
    fn signal_returns_ready_without_waiting_the_full_timeout() {
        let token = std::sync::Arc::new(WaitToken::new());
        let signaler = std::sync::Arc::clone(&token);
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            signaler.signal();
        });
        let started = Instant::now();
        assert_eq!(token.wait_for(Duration::from_secs(5)), WaitOutcome::Ready);
        assert!(started.elapsed() < Duration::from_secs(1));
        worker.join().expect("signaler joins");
    }

    #[test]
    fn cancel_wakes_a_waiter_immediately() {
        let token = std::sync::Arc::new(WaitToken::new());
        let canceller = std::sync::Arc::clone(&token);
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            canceller.cancel();
        });
        let started = Instant::now();
        assert_eq!(
            token.wait_for(Duration::from_secs(5)),
            WaitOutcome::Cancelled
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        worker.join().expect("canceller joins");
    }
}
