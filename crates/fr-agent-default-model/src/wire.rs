// Rust guideline compliant 2026-11-28
//! The fr-agent-default-model wire vocabulary.
//!
//! The service-face constants (name, method selectors) are single-sourced in
//! [`fr_wire::services::agent_default_model`] (the cross-plugin contract
//! file): consumers use `fr-wire` instead of linking this plugin's rlib,
//! whose dylib export table can collide with a consumer cdylib's own export
//! in release links (the 2026-11-14 duplicate `DOUGONG_PLUGIN_EXPORTS`
//! finding). Only the artifact-local constants stay here.

pub use fr_wire::services::agent_default_model::*;

/// The dylib artifact name (the descriptor's `name`; the manifest row
/// resolves the artifact by the same stem).
pub const PLUGIN_NAME: &str = "fr-agent-default-model";

/// The configuration key the row declares for the provider route.
pub const CONFIG_PROVIDER: &str = "provider";

/// The configuration key the row declares for the model id.
pub const CONFIG_MODEL: &str = "model";

/// The configuration key the row declares for the adapter reasoning effort
/// (absent means the adapter's own default applies; the dsh conditional
/// spread).
pub const CONFIG_REASONING_EFFORT: &str = "reasoning-effort";
