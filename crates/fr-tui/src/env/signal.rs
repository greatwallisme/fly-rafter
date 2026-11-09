// Ported from shadow-tui (Apache-2.0): crates/shadow-tui/src/env/signal.rs.
// Fly Rafter M2 port (2026-11-09).
//! Signal handling (contract 011 env robustness).
//!
//! The production surface is [`install_signal_loop`]: shutdown signals
//! (`SIGHUP` / `SIGINT` / `SIGTERM`) flip the caller-provided callback (the
//! interactive loop's shutdown watch), and `SIGWINCH` runs the resize
//! callback. Resize REDRAW is owned by crossterm's event source — it
//! registers its own SIGWINCH pipe and delivers `Event::Resize` — so the
//! loop's head-of-loop draw relayouts at the new size without a second
//! signal listener (TU-1, 2026-10-04 third-party review: the former
//! `on_sighup` / `on_sigwinch` / `on_stdin_eof` helpers were plain
//! invoke-the-callback functions with zero production consumers; they are
//! retired and the contract-011 scenarios bind the production path).
//! stdin EOF likewise never routes through here: the tty watchdog flips
//! the same shutdown watch (shadow-145).

#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};

/// Listens for shutdown and resize signals on a tokio runtime.
///
/// Returns when a shutdown signal (`SIGHUP`, `SIGINT` or `SIGTERM`) arrives,
/// after running `on_shutdown`. `on_resize` runs for every `SIGWINCH`. On
/// non-Unix platforms this is a no-op.
///
/// # Errors
///
/// Returns an error when the signal listeners cannot be registered.
pub async fn install_signal_loop(
    mut on_shutdown: impl FnMut(),
    mut on_resize: impl FnMut(),
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut hup = signal(SignalKind::hangup())?;
        let mut int = signal(SignalKind::interrupt())?;
        let mut term = signal(SignalKind::terminate())?;
        let mut winch = signal(SignalKind::window_change())?;
        loop {
            tokio::select! {
                _ = hup.recv() => {
                    on_shutdown();
                    return Ok(());
                }
                _ = int.recv() => {
                    on_shutdown();
                    return Ok(());
                }
                _ = term.recv() => {
                    on_shutdown();
                    return Ok(());
                }
                _ = winch.recv() => on_resize(),
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (&mut on_shutdown, &mut on_resize);
        Ok(())
    }
}
