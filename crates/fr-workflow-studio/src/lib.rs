// Rust guideline compliant 2026-12-23
//! The Workflow Studio TUI plugin: generic `tui-view` surface provider,
//! workflow fold, controls and script library integration.

/// Bounded workflow run/attempt fold models.
pub mod model;
/// The C-ABI dylib shell and service dispatch.
pub mod plugin_shell;
/// Pure semantic line frame builders.
pub mod render;
/// Studio view/selection state, key routing and service actions.
pub mod state;

#[cfg(test)]
mod tests;
