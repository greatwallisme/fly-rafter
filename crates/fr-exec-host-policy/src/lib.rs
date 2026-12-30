// Rust guideline compliant 2026-12-30
//! The execution-host policy plugin (dsh `@deepseek-ai/dsh-exec-host-policy`
//! switch style): per-Session allowed hosts, host selection, the selected
//! host runtime context, and the `list_host`/`change_host` tools.

mod export;
pub mod plugin_shell;

#[cfg(test)]
mod tests;
