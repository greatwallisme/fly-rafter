// Rust guideline compliant 2026-11-07
//! The plugin diagnostic line sink (dsh `ctx.logger` twin).
//!
//! The dougong ABI exposes no logging export, so plugin diagnostics ride
//! the host process's stderr exactly like dsh's scope logger (the
//! fr-llm-retry judgment). One helper keeps the sink single-sited and
//! documented; call sites own the verbatim dsh message texts.

use std::io::Write as _;

/// Writes one diagnostic line to the host's stderr.
pub fn line(message: impl AsRef<str>) {
    let text = message.as_ref();
    capture::push(text);
    let stderr = std::io::stderr();
    let mut handle = stderr.lock();
    let () = writeln!(handle, "{text}").unwrap_or(());
}

/// The opt-in diagnostic recorder (test support).
///
/// stderr cannot be captured from inside a test process, and the lines
/// that matter ("this failure is never silent") come from supervisor and
/// mount threads, so the tests read them through this buffer. Recording
/// is off unless [`capture::start`] turns it on, which keeps the
/// production cost of a diagnostic line at one relaxed atomic load.
/// Tests assert existentially over a snapshot and name their own server,
/// so parallel tests cannot read each other's rows as their own.
#[doc(hidden)]
pub mod capture {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The recorded lines kept before the oldest are dropped.
    const CAPACITY: usize = 4_096;

    /// Whether any caller asked for recording.
    static RECORDING: AtomicBool = AtomicBool::new(false);
    /// Every line emitted since recording started (bounded).
    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// Turns recording on (idempotent; the buffer is never cleared, so
    /// two tests recording at once cannot erase each other's rows — each
    /// asserts existentially over lines naming its own server).
    pub fn start() {
        RECORDING.store(true, Ordering::SeqCst);
    }

    /// A snapshot of the recorded lines.
    #[must_use]
    pub fn lines() -> Vec<String> {
        LINES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Appends one line while recording is on.
    pub(crate) fn push(text: &str) {
        if !RECORDING.load(Ordering::Relaxed) {
            return;
        }
        let mut lines = LINES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if lines.len() == CAPACITY {
            lines.remove(0);
        }
        lines.push(text.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::{capture, line};

    #[test]
    fn a_line_writes_without_panicking() {
        // The sink is best-effort by contract; the assertion target is
        // the caller's verbatim text, not this transport.
        line("fr: mcp-client(test): diagnostic sink smoke");
    }

    #[test]
    fn recording_keeps_the_lines_it_saw() {
        capture::start();
        line("fr: mcp-client(recorder-one): first");
        line("fr: mcp-client(recorder-two): second");
        let lines = capture::lines();
        // Existential over the shared buffer: another test may record at
        // the same time, so ordering is not part of the contract here.
        for expected in [
            "fr: mcp-client(recorder-one): first",
            "fr: mcp-client(recorder-two): second",
        ] {
            assert!(
                lines.iter().any(|line| line == expected),
                "the recorder must keep {expected}: {lines:?}"
            );
        }
    }
}
