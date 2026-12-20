// Ported from shadow-tui (Apache-2.0): crates/shadow-tui/src/env/keyboard.rs.
// Fly Rafter M2 port (2026-11-09); the CSI-u probe writes to stderr per PRD 18.2.
//! Enhanced keyboard protocol (contract 130): startup probe and response
//! parsing for the kitty keyboard protocol / CSI u, so the TUI receives
//! precise key events (disambiguated escape codes, event types, alternate
//! key names) on supporting terminals and standard key events everywhere
//! else.

use std::io::Write as _;
#[cfg(unix)]
use std::os::fd::AsRawFd as _;

/// An in-enhancement-mode report frame (kitty DSR response).
///
/// The enhanced keyboard protocol answers the startup `CSI ? u` query with
/// `CSI ? {mode};{flags};{modifiers}` terminated by `$u` (private-mode DSR
/// frame). Any frame ending `$u` — preceded by the `CSI ?` introducer —
/// means the terminal understood the query and reports its current
/// enhancement state; absent a frame the terminal does not speak the
/// protocol and must keep the legacy key encoding.
#[must_use]
pub fn csi_u_response_supported(bytes: &[u8]) -> bool {
    for (i, window) in bytes.windows(3).enumerate() {
        if window == b"\x1b[?" {
            let mut j = i + 3;
            while j + 1 < bytes.len() && bytes[j] != 0x1b {
                if bytes[j] == b'$' && bytes[j + 1] == b'u' {
                    return true;
                }
                j += 1;
            }
        }
    }
    false
}

/// Whether the enhanced-keyboard probe may run at all (contract 130).
///
/// Both stdio ends must be terminals — the protocol only negotiates on an
/// interactive terminal, never on pipes / `CI` / redirected standard input
/// (the 011 non-TTY degradation family).
#[must_use]
pub const fn keyboard_probe_applicable(input_is_tty: bool, output_is_tty: bool) -> bool {
    input_is_tty && output_is_tty
}

/// Reads the probe window until a CSI-u frame arrives or the deadline
/// passes.
///
/// Pure over the read and wait closures so the deadline and split-frame
/// handling are directly testable (contract 132). The deadline
/// is checked at the top of every iteration — including the data path — so
/// sustained input (a paste or a held key during the window) cannot extend
/// the probe past its window: the old loop only checked the deadline on the
/// `WouldBlock` path and spun while data kept flowing.
fn probe_read_loop(
    mut read_chunk: impl FnMut(&mut [u8]) -> std::io::Result<usize>,
    deadline: std::time::Instant,
    mut wait: impl FnMut(),
) -> bool {
    let mut bytes = Vec::with_capacity(64);
    loop {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        let mut chunk = [0u8; 64];
        match read_chunk(&mut chunk) {
            Ok(0) => return false,
            Ok(n) => {
                bytes.extend_from_slice(&chunk[..n]);
                if csi_u_response_supported(&bytes) {
                    return true;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => wait(),
            Err(_) => return false,
        }
    }
}

/// Startup enhanced-keyboard probe (contract 130): writes the `CSI ? u`
/// query and reads stdin for one short, exclusive window before the
/// crossterm event reader hands keys to the loop.
///
/// Returns whether the terminal answered with a CSI-u frame.
///
/// Timeout, non-terminal stdio, or an empty/foreign reply all degrade to
/// `false` — the TUI then keeps the standard key events with zero behavior
/// difference. The probe owns stdin briefly and does not replay bytes read
/// during the window (the same documented trade-off codex's
/// `terminal_probe` makes).
///
/// The window reads with a non-blocking fd (fcntl) instead of a blocking
/// `tokio::io::stdin` read: a cancelled blocking read leaves its reader
/// thread parked on the fd, stealing every later key from the crossterm
/// event reader for the whole session (the Chinese-IME / paste regression
/// surfaced this — all input vanished after the probe timed out).
///
/// The caller must have raw mode on before probing (contract 132): a
/// canonical-mode tty never delivers the DSR answer — the frame has no
/// newline, so the line discipline holds it back and the probe would always
/// time out (the contract 130 enhancement never activated on real
/// terminals). The CLI enters the terminal guard first, then probes, then
/// negotiates.
pub async fn probe_keyboard_enhancement(render: &mut std::fs::File) -> bool {
    // The tty applicability gate sits with the caller, which captured the
    // terminal context before the diagnostics redirect; the query must
    // ride the render handle (the redirected stderr is the log file).
    if render
        .write_all(b"\x1b[?u")
        .and_then(|()| render.flush())
        .is_err()
    {
        return false;
    }
    #[cfg(unix)]
    {
        let fd = std::io::stdin().as_raw_fd();
        // SAFETY: `fcntl` on the process stdin fd is a plain flag
        // read/modify/write with no aliasing side effects.
        let original_flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        // SAFETY: setting O_NONBLOCK on stdin; the fd stays open for the
        // whole probe and crossterm's reader tolerates either mode.
        let nonblock_armed = original_flags >= 0
            && unsafe { libc::fcntl(fd, libc::F_SETFL, original_flags | libc::O_NONBLOCK) } >= 0;
        if !nonblock_armed {
            return false;
        }
        let supported = probe_read_loop(
            |chunk| {
                // SAFETY: `fd` is stdin, valid while the process lives;
                // `chunk` is a local buffer large enough for the returned
                // count, and the raw read touches no other state.
                let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
                if n < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(n.cast_unsigned())
                }
            },
            std::time::Instant::now() + std::time::Duration::from_millis(100),
            || {
                let _outcome =
                    fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(5));
            },
        );
        // SAFETY: restoring the original blocking mode; the fd is still
        // open and owned by the process.
        unsafe { libc::fcntl(fd, libc::F_SETFL, original_flags) };
        supported
    }
    #[cfg(not(unix))]
    {
        // Windows: there is no fcntl/O_NONBLOCK, and a blocking stdin read
        // would risk the same lingering-reader loss against the console
        // input buffer — skip the probe and keep standard key events (the
        // contract 130 degradation path).
        false
    }
}
