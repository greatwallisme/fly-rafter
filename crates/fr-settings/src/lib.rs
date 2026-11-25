// Rust guideline compliant 2026-11-25
//! M5 settings service: namespaces/fields/versions + optimistic-concurrency
//! writes (appendix v3 §8.4/§9.1; REQ-FR-WEB-SETTINGS).
//!
//! The functional face landed with W3-a: `describe` (the layer view of every
//! assembly row), `update`/`replace`/`mutate` under `expectedRevision`
//! optimistic concurrency, `openSettingsDocument` (the 条 49 xdg-open
//! carrier), and the `settings/document-updated` emit. The engine lives in
//! [`document`]; the dylib shell in [`plugin_shell`].

pub mod document;
pub mod plugin_shell;

#[cfg(test)]
mod tests;
