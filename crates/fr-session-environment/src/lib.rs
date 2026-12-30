// Rust guideline compliant 2026-12-30
//! The session-environment plugin (dsh `@deepseek-ai/dsh-session-environment`
//! 1:1): records the saved environment a Session follows, registers the
//! environment's usable other directories as runtime-only sandbox writable
//! roots, and names them in the model context.

mod export;
pub mod plugin_shell;

#[cfg(test)]
mod tests;
