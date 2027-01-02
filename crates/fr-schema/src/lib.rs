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
pub use registry::{auto_generate, lookup, string_default};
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
/// declared rail, so the activation failure carries the reason. Each
/// detail carries the violation's dot path when one exists, so a nested
/// group's failure names the offending key (the `Violation.path` field
/// exists for exactly this; dropping it made every nested failure
/// unlocatable — foundation.md item 19).
pub fn validate_plugin_config(plugin: &str, value: &serde_json::Value) -> Result<(), String> {
    let Some(schema) = lookup(plugin) else {
        return Ok(());
    };
    let violations = validate(schema, value);
    if violations.is_empty() {
        return Ok(());
    }
    let details: Vec<String> = violations
        .iter()
        .map(|violation| {
            if violation.path.is_empty() {
                violation.message.clone()
            } else {
                format!("{}: {}", violation.path, violation.message)
            }
        })
        .collect();
    Err(format!("{plugin} config: {}", details.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::validate_plugin_config;

    /// The failure text names the offending key: `Violation.path` rides in
    /// the detail so a nested group's violation is locatable (foundation.md
    /// item 19).
    #[test]
    fn config_failures_carry_the_violation_path() {
        // fr-tool-lsp's max-locations is a number; a string value violates.
        let error = validate_plugin_config(
            "fr-tool-lsp",
            &serde_json::json!({ "max-locations": "many" }),
        )
        .expect_err("a string where a number belongs violates");
        assert!(
            error.contains("fr-tool-lsp config: max-locations: "),
            "the path prefixes the message, got: {error}"
        );

        // A root-level (pathless) violation keeps the bare message form.
        let error = validate_plugin_config("fr-tool-lsp", &serde_json::json!({ "bogus": 1 }))
            .expect_err("an unknown key violates");
        assert!(
            error.contains("fr-tool-lsp config: "),
            "root failures keep the plugin prefix, got: {error}"
        );
        assert!(
            !error.contains(": : "),
            "an empty path must not render a dangling separator, got: {error}"
        );
    }

    /// A clean config still passes.
    #[test]
    fn clean_configs_still_pass() {
        validate_plugin_config(
            "fr-tool-lsp",
            &serde_json::json!({ "max-locations": 100.0 }),
        )
        .expect("defaults parse");
    }
}
