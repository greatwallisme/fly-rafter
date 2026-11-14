// Rust guideline compliant 2026-11-05
//! The fr-working-directory wire vocabulary.
//!
//! The service-face constants (name, method selectors, fold and context
//! selectors) are single-sourced in [`fr_wire::services::working_directory`]
//! (the cross-plugin contract file): consumers use `fr-wire` instead of
//! linking this plugin's rlib, whose dylib export table can collide with a
//! consumer cdylib's own export in release links (the 2026-11-14 duplicate
//! `DOUGONG_PLUGIN_EXPORTS` finding). Only the artifact-local constants stay
//! here.

pub use fr_wire::services::working_directory::*;

/// The durable change event type (dsh `working-directory/change`).
pub const CHANGE_EVENT: &str = "working-directory/change";

/// The dylib artifact name (the descriptor's `name`; the manifest row
/// resolves the artifact by the same stem).
pub const PLUGIN_NAME: &str = "fr-working-directory";
