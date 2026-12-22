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

/// One startup protocol probe result for the combined capability query.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TerminalProbe {
    /// The terminal answered the kitty CSI-u query.
    pub keyboard_enhanced: bool,
    /// The terminal answered the OSC 7501 program-status query.
    pub program_status: bool,
}

/// Startup terminal-protocol probe.
///
/// Writes the kitty `CSI ? u` query, the OSC 7501 program-status query,
/// and a Primary Device Attributes query in one short exclusive window
/// before the crossterm event reader takes over stdin.
///
/// Returns which queries the terminal answered. Timeout, non-terminal
/// stdio, or foreign replies degrade both flags to `false` so the TUI
/// keeps standard key events and skips unsupported status reports. Like
/// the original keyboard probe, the window owns stdin briefly and does not
/// replay bytes read during it (the documented `terminal_probe` tradeoff).
/// The caller must have raw mode on first.
pub async fn probe_terminal_protocols(render: &mut std::fs::File) -> TerminalProbe {
    // The tty applicability gate sits with the caller, which captured the
    // terminal context before the diagnostics redirect; both queries must
    // ride the render handle (the redirected stderr is the log file).
    let queries = format!("\x1b[?u{}\x1b[c", crate::env::PROGRAM_STATUS_QUERY);
    if render
        .write_all(queries.as_bytes())
        .and_then(|()| render.flush())
        .is_err()
    {
        return TerminalProbe::default();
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
            return TerminalProbe::default();
        }
        let mut probe = TerminalProbe::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
        let mut bytes = Vec::with_capacity(128);
        while std::time::Instant::now() < deadline {
            let mut chunk = [0u8; 64];
            // SAFETY: `fd` is stdin, valid while the process lives; chunk is
            // a local buffer large enough for the returned count.
            let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
            if n < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    let _outcome =
                        fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(5));
                    continue;
                }
                break;
            }
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..usize::try_from(n).unwrap_or(0)]);
            let (classified, done) = classify_terminal_probe(&bytes);
            probe = classified;
            if done {
                break;
            }
        }
        // SAFETY: restoring the original blocking mode; the fd is still
        // open and owned by the process.
        unsafe { libc::fcntl(fd, libc::F_SETFL, original_flags) };
        probe
    }
    #[cfg(not(unix))]
    {
        // Windows: there is no fcntl/O_NONBLOCK, and a blocking stdin read
        // would risk the same lingering-reader loss against the console
        // input buffer — skip the probes and keep standard key events.
        TerminalProbe::default()
    }
}

/// Compatibility wrapper returning only the enhanced-keyboard flag.
pub async fn probe_keyboard_enhancement(render: &mut std::fs::File) -> bool {
    probe_terminal_protocols(render).await.keyboard_enhanced
}

/// Decides the probe from all bytes read so far: done once both targeted
/// replies arrived, or once the Primary Device Attributes reply proves
/// that unanswered queries will not arrive (every terminal answers DA).
pub(super) fn classify_terminal_probe(bytes: &[u8]) -> (TerminalProbe, bool) {
    let probe = TerminalProbe {
        keyboard_enhanced: csi_u_response_supported(bytes),
        program_status: crate::env::is_program_status_reply(bytes),
    };
    let done = (probe.keyboard_enhanced && probe.program_status) || primary_da_response(bytes);
    (probe, done)
}

fn primary_da_response(bytes: &[u8]) -> bool {
    let mut index = 0_usize;
    while index + 3 <= bytes.len() {
        if bytes[index..].starts_with(b"\x1b[?") {
            let mut end = index + 3;
            while end < bytes.len() && bytes[end] != 0x1b {
                if bytes[end] == b'c' {
                    return true;
                }
                end += 1;
            }
        }
        index += 1;
    }
    false
}
