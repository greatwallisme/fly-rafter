// Rust guideline compliant 2026-12-30
//! The execution-host metadata registry (dsh `@deepseek-ai/dsh-exec-host`
//! registry face): registered host metadata and the `list`/`get` reads the
//! policy and tool layers consume. Transport providers are a separate
//! opt-in slice (the fr carrier records the transport/protocol deviation).

mod export;
pub mod plugin_shell;

#[cfg(test)]
mod tests;
