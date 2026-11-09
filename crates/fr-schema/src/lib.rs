//! Plugin configuration schemas for Fly Rafter (PRD 6.3).
//!
//! Declarative descriptor trees are the single source of truth: one
//! declaration derives both validation ([`validate`]) and the JSON Schema
//! 2020-12 projection ([`to_json_schema`]), mirroring dsh's schemastery
//! objects that feed validation and dump projection alike (2026-10-22 Q7
//! ruling). The registry ([`lookup`]) maps first-party plugin slugs to
//! their declarations; plugin artifacts link this same crate to
//! re-validate config at activation (dual-side validation, PRD 6.3).

#![forbid(unsafe_code)]

pub mod dump;
pub mod json_stream;
pub mod registry;
pub mod schema;

pub use dump::{
    DiagnosticLevel, EntryStatus, SchemaDiagnostic, SchemaDump, SchemaEntry, TreeKind,
    dump_config_schema,
};
pub use json_stream::{FrameKind, frame_document, validate_frame, validate_line};
pub use registry::{lookup, string_default};
pub use schema::{
    DeclarationError, Finite, Properties, Property, Schema, Violation, to_json_schema, validate,
};

/// Validates one plugin row config against its declared rail.
///
/// This is the activation-side re-validation: plugin artifacts link
/// this crate for the same check the assembly performed (PRD 6.3). A
/// plugin without a declaration passes (the dsh absent semantics).
///
/// # Errors
///
/// Returns the joined violation messages when the config violates the
/// declared rail, so the activation failure carries the reason.
pub fn validate_plugin_config(plugin: &str, value: &serde_json::Value) -> Result<(), String> {
    let Some(schema) = lookup(plugin) else {
        return Ok(());
    };
    let violations = validate(schema, value);
    if violations.is_empty() {
        return Ok(());
    }
    let details: Vec<&str> = violations
        .iter()
        .map(|violation| violation.message.as_str())
        .collect();
    Err(format!("{plugin} config: {}", details.join("; ")))
}
