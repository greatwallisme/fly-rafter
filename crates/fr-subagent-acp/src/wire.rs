// Rust guideline compliant 2026-11-10
//! The bridge's wire vocabulary: the plugin identity, the external
//! provider face selectors, and the subagents registration face.

pub use fr_wire::services::subagent_external::{EVENT_SETTLED, METHOD_START, METHOD_STOP};

/// The plugin name the loader diagnostics carry.
pub const PLUGIN_NAME: &str = "fr-subagent-acp";
/// The provided provider face (the subagents manager requires it).
pub const SERVICE_NAME: &str = "subagent-acp";
/// The default provider name the registration installs.
pub const DEFAULT_PROVIDER_NAME: &str = "acp";
