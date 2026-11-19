//! The signal face (信号面, headless spec decision line; dsh
//! profile-boot.ts:296-308 twin).
//!
//! SIGINT maps to exit 130, SIGTERM maps to exit 0. The face owns
//! teardown throughout the startup window: the handlers are installed
//! before the boot chain starts, and a signal that arrives while boot is
//! still running is acted on rather than merely buffered.

use crate::diagnostics::BootFatal;
use tokio::signal::unix::{Signal, SignalKind, signal};

/// The shutdown reason the signal face observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownReason {
    /// User interrupt (exit 130).
    Interrupt,
    /// Supervisor stop request (exit 0).
    Terminate,
}

impl ShutdownReason {
    /// The dsh-mapped exit code.
    #[must_use]
    pub const fn exit_code(self) -> u32 {
        match self {
            Self::Interrupt => 130,
            Self::Terminate => 0,
        }
    }
}

/// The signal streams, registered by [`ShutdownSignals::register`].
///
/// Registration is the whole point: `tokio::signal::unix::signal` installs
/// the OS handler at call time, and the kernel's default disposition for
/// SIGTERM/SIGINT terminates the process with 143/130. Registering inside
/// the serve loop's first poll leaves the entire boot window on that
/// default, so a supervisor's stop request during startup yields 143
/// instead of the mapped 0.
#[derive(Debug)]
pub struct ShutdownSignals {
    sigint: Signal,
    sigterm: Signal,
}

impl ShutdownSignals {
    /// Registers both handlers.
    ///
    /// Call this **before** the boot chain starts: from this point on a
    /// signal is captured by tokio instead of killing the process, so the
    /// caller owes it a consumer (see [`Self::wait`] and
    /// [`Self::race_boot`]).
    ///
    /// # Errors
    ///
    /// Returns a [`BootFatal`] when the OS refuses the handler
    /// registration (a sandbox denying `rt_sigaction`, an fd-table
    /// limit). Failing closed here keeps the startup diagnostics face
    /// reachable — the alternative was a panic before it could run.
    pub fn register() -> Result<Self, BootFatal> {
        let (sigint, sigterm) = signal_pair()?;
        Ok(Self { sigint, sigterm })
    }

    /// Waits for the first SIGINT or SIGTERM.
    ///
    /// A signal that arrived before this call is already buffered by the
    /// registration, so it resolves immediately.
    ///
    /// The select is `biased` and polls SIGTERM first. dsh's
    /// `createProcessShutdown` lets the first handler call win, so a
    /// pair that arrived together must still map deterministically;
    /// without `biased` tokio picks the ready branch at random and the
    /// same invocation would exit 0 or 130 run to run.
    pub async fn wait(&mut self) -> ShutdownReason {
        tokio::select! {
            biased;
            _ = self.sigterm.recv() => ShutdownReason::Terminate,
            _ = self.sigint.recv() => ShutdownReason::Interrupt,
        }
    }

    /// Races one boot stage against the first signal.
    ///
    /// A stop request during the startup window must be acted on, not
    /// buffered: without this leg a supervisor's SIGTERM at 10 ms is
    /// swallowed until boot finishes (up to the 30 s join bound) and is
    /// discarded entirely when boot fails. dsh does the same with
    /// `signalShutdown.abort()` plus `shutdown.interrupt(code)`, which
    /// arms the force-exit timer while boot unwinds.
    pub async fn race_boot<F>(&mut self, boot: F) -> BootRace<F::Output>
    where
        F: std::future::Future,
    {
        race_any(self.wait(), boot).await
    }
}

/// The race behind [`ShutdownSignals::race_boot`], generic over the signal
/// future so the precedence rule is unit-testable without OS signals.
///
/// `biased` and signal-first: a signal that is already pending wins even
/// when the stage is also ready, so the startup window behaves the same
/// whether the signal landed before or after the stage finished.
async fn race_any<S, B>(signalled: S, boot: B) -> BootRace<B::Output>
where
    S: std::future::Future<Output = ShutdownReason>,
    B: std::future::Future,
{
    tokio::select! {
        biased;
        reason = signalled => BootRace::Signalled(reason),
        output = boot => BootRace::Ready(output),
    }
}

/// The outcome of [`ShutdownSignals::race_boot`].
#[derive(Debug)]
pub enum BootRace<T> {
    /// A signal arrived before the boot stage finished.
    Signalled(ShutdownReason),
    /// The boot stage produced its own outcome first.
    Ready(T),
}

/// Builds the SIGINT/SIGTERM stream pair.
///
/// # Errors
///
/// Returns a [`BootFatal`] when either registration fails.
fn signal_pair() -> Result<(Signal, Signal), BootFatal> {
    let fatal = |kind: &str, error: std::io::Error| BootFatal {
        summary: format!("fr: cannot install the {kind} signal handler: {error}"),
        detail: format!(
            "signal handler installation failed for {kind}: {error}\n\
             The boot chain cannot own teardown without it, so startup stops.\n\
             Common causes: a sandbox denying rt_sigaction, or a file-descriptor limit."
        ),
    };
    let sigint = signal(SignalKind::interrupt()).map_err(|error| fatal("SIGINT", error))?;
    let sigterm = signal(SignalKind::terminate()).map_err(|error| fatal("SIGTERM", error))?;
    Ok((sigint, sigterm))
}

#[cfg(test)]
mod tests {
    use super::{BootRace, ShutdownReason, race_any};
    use std::future::{pending, ready};

    #[test]
    fn the_mapped_exit_codes_are_the_dsh_pair() {
        assert_eq!(ShutdownReason::Interrupt.exit_code(), 130);
        assert_eq!(ShutdownReason::Terminate.exit_code(), 0);
    }

    /// A signal that is already pending wins over a boot stage that would
    /// otherwise park forever: the startup window must act on the stop
    /// request instead of waiting for boot to finish.
    #[tokio::test]
    async fn a_pending_signal_beats_a_parked_boot() {
        let raced = race_any(ready(ShutdownReason::Terminate), pending::<()>()).await;
        assert!(
            matches!(raced, BootRace::Signalled(ShutdownReason::Terminate)),
            "a pending SIGTERM must end the race, got {raced:?}"
        );
    }

    /// The signal-first bias: when both are ready, the signal wins so the
    /// outcome does not depend on poll order (the supervisor's stop
    /// request must not be turned into a normal completion).
    #[tokio::test]
    async fn a_ready_signal_wins_a_simultaneous_boot() {
        let raced = race_any(ready(ShutdownReason::Interrupt), ready("booted")).await;
        assert!(
            matches!(raced, BootRace::Signalled(ShutdownReason::Interrupt)),
            "the signal leg must win a simultaneous race, got {raced:?}"
        );
    }

    /// The opposite control: with no signal, the boot outcome flows
    /// through unchanged (the race must not swallow a successful boot).
    #[tokio::test]
    async fn a_silent_signal_leaves_the_boot_outcome() {
        let raced = race_any(pending::<ShutdownReason>(), ready("booted")).await;
        assert!(
            matches!(raced, BootRace::Ready("booted")),
            "a silent signal must not block the boot, got {raced:?}"
        );
    }

    /// `race_any` is generic, so the compiler checks both leg types are
    /// used as declared (a future that never resolves on either side must
    /// still type-check without pinning the output).
    #[test]
    fn race_any_accepts_any_future_pair() {
        fn assert_send<F: Future>(_: F) {}
        let signal = pending::<ShutdownReason>();
        let boot = ready(7_u8);
        assert_send(race_any(signal, boot));
    }

    /// The boot-window contract itself, in-process and deterministic:
    /// once `register` installed the handler, a real SIGTERM raised
    /// against this process resolves a parked boot as `Signalled` instead
    /// of terminating it. The handler is what converts the stop request
    /// into a mapped exit code; the race is what stops it being merely
    /// buffered until boot ends.
    ///
    /// Serialized behind a static lock: the raise is process-wide and the
    /// tokio signal registry fans the delivery to every registered stream.
    #[test]
    fn a_real_sigterm_resolves_a_parked_boot() {
        use std::sync::Mutex;
        static SERIAL: Mutex<()> = Mutex::new(());
        let _guard = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("signal test runtime");
        runtime.block_on(async {
            let mut signals = super::ShutdownSignals::register().expect("handlers install");
            // Raise from a helper thread so the race has a real in-flight
            // future; the handler converts the default disposition
            // (terminate) into a stream notification.
            let raiser = std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(50));
                // `kill` against our own pid: no `unsafe` (the crate
                // forbids it), and the handler installed above means the
                // delivery cannot terminate us.
                let _ = std::process::Command::new("kill")
                    .arg("-s")
                    .arg("SIGTERM")
                    .arg(std::process::id().to_string())
                    .status();
            });
            let raced = signals.race_boot(pending::<()>()).await;
            raiser.join().expect("raiser thread");
            assert!(
                matches!(raced, BootRace::Signalled(ShutdownReason::Terminate)),
                "a real SIGTERM must resolve the parked boot as a terminate, got {raced:?}"
            );
        });
    }
}
