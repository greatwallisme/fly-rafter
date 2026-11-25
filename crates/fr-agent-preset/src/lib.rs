// Rust guideline compliant 2026-11-23
//! M5 agent preset registry: remoteExportList/readDocument/select (appendix v3 §8.4/§9.1).
//!
//! W3-b (PRD 19.2 条 52): the registry body over the assembly document's
//! `fr-agent-preset` rows — the roster, the document renderer, and the
//! selection write chain (the durable append and the projection ride the
//! session seams the plugin shell drives).

pub mod plugin_shell;
pub mod registry;
