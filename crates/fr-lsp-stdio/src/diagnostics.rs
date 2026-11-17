// Rust guideline compliant 2026-11-07
//! The plugin diagnostic line sink.
//!
//! The dougong ABI exposes no logging export, so runtime warnings ride the
//! host process's stderr (the fr-llm-retry judgment). Activation refusals do
//! **not** travel through here: `activate` returns them so they stay
//! assertable, and `setup` writes the one it received.

use std::io::Write as _;

/// Writes one diagnostic line to the host's stderr.
pub fn line(message: impl AsRef<str>) {
    let stderr = std::io::stderr();
    let mut handle = stderr.lock();
    let () = writeln!(
        handle,
        "fr: {}: {}",
        crate::plugin_shell::PLUGIN_NAME,
        message.as_ref()
    )
    .unwrap_or(());
}
