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
    let stderr = std::io::stderr();
    let mut handle = stderr.lock();
    let () = writeln!(handle, "{}", message.as_ref()).unwrap_or(());
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn a_line_writes_without_panicking() {
        // The sink is best-effort by contract; the assertion target is
        // the caller's verbatim text, not this transport.
        line("fr: mcp-client(test): diagnostic sink smoke");
    }
}
