// Rust guideline compliant 2026-11-28
//! The default model selection domain (dsh
//! `packages/core/agent-default-model/src/index.ts`): the row-configured
//! `provider` / `model` / `reasoningEffort` triple every Agent entry
//! point reads at creation time.
//!
//! dsh reads the value through `Config` references (`config.provider.get()`
//! and friends) because cordis composes the row config into a live object;
//! fr's activation receives the row config as one JSON document at `setup`,
//! so the domain parses it once and serves detached copies. The observable
//! contract is the same: the selection is whatever the composition pinned,
//! nobody mutates it at runtime, and a caller that changes it re-reads after
//! the next boot.
//!
//! Requiredness matches the dsh schema (`provider` / `model` required,
//! `reasoningEffort` optional). fr additionally applies the rail defaults
//! from `fr-schema` when the row omits them: a deployment that composes the
//! row without a config still gets the `deepseek-official` / `deepseek-flash`
//! pair the dsh base patch pins, which is exactly what the dsh base row's
//! explicit config supplies.

use serde_json::{Value, json};

use crate::wire::{CONFIG_MODEL, CONFIG_PROVIDER, CONFIG_REASONING_EFFORT, PLUGIN_NAME};

/// The default `provider` route the dsh base patch pins
/// (`packages/bundle/base/cordis.patch.yml` `agent-default-model` row).
pub const DEFAULT_PROVIDER: &str = "deepseek-official";

/// The default `model` id the dsh base patch pins (the same row).
pub const DEFAULT_MODEL: &str = "deepseek-flash";

/// One resolved default selection, detached from the activation document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// The provider route key.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The adapter-owned reasoning effort; `None` follows the adapter default.
    pub reasoning_effort: Option<String>,
}

impl Selection {
    /// The wire reply document (`{provider, model, reasoningEffort?}`; the
    /// dsh `currentSelection` shape with the conditional spread).
    #[must_use]
    pub fn to_wire(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("provider".to_owned(), json!(self.provider));
        map.insert("model".to_owned(), json!(self.model));
        if let Some(effort) = &self.reasoning_effort {
            map.insert("reasoningEffort".to_owned(), json!(effort));
        }
        Value::Object(map)
    }
}

/// A refused activation config, carrying the verbatim diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    /// The verbatim diagnostic text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

impl From<ConfigError> for String {
    fn from(error: ConfigError) -> Self {
        error.message
    }
}

/// Reads one optional string key from the activation document.
///
/// # Errors
///
/// A present value that is not a string, or an empty string (the dsh
/// `z.string().required()` refusal: an empty route key can never address a
/// provider).
fn text(section: &Value, key: &str) -> Result<Option<String>, ConfigError> {
    match section.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Err(ConfigError {
            message: format!("{PLUGIN_NAME}: {key} must be a non-empty string"),
        }),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(ConfigError {
            message: format!("{PLUGIN_NAME}: {key} must be a string"),
        }),
    }
}

/// Parses one activation document into the resolved selection.
///
/// The document is the row config the loader handed `setup`; the fr-schema
/// rail defaults apply when the row omits a required key (the dsh base row
/// supplies both explicitly, so a composed deployment and a bare row land on
/// the same pair).
///
/// # Errors
///
/// A non-string or empty `provider` / `model` / `reasoning-effort`.
pub fn parse(document: &Value) -> Result<Selection, ConfigError> {
    let section = if document.is_null() {
        &Value::Null
    } else {
        document
    };
    let provider = text(section, CONFIG_PROVIDER)?;
    let model = text(section, CONFIG_MODEL)?;
    let reasoning_effort = text(section, CONFIG_REASONING_EFFORT)?;
    Ok(Selection {
        provider: provider
            .or_else(|| fr_schema::string_default(PLUGIN_NAME, CONFIG_PROVIDER))
            .unwrap_or_else(|| DEFAULT_PROVIDER.to_owned()),
        model: model
            .or_else(|| fr_schema::string_default(PLUGIN_NAME, CONFIG_MODEL))
            .unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
        reasoning_effort,
    })
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_MODEL, DEFAULT_PROVIDER, parse};
    use serde_json::json;

    #[test]
    fn a_bare_row_takes_the_rail_defaults() {
        let selection = parse(&json!({})).expect("empty config");
        assert_eq!(selection.provider, DEFAULT_PROVIDER);
        assert_eq!(selection.model, DEFAULT_MODEL);
        assert_eq!(selection.reasoning_effort, None);
    }

    #[test]
    fn a_null_document_takes_the_rail_defaults() {
        let selection = parse(&serde_json::Value::Null).expect("null config");
        assert_eq!(selection.provider, DEFAULT_PROVIDER);
    }

    #[test]
    fn the_row_values_win_over_the_defaults() {
        let selection = parse(&json!({
            "provider": "openai",
            "model": "gpt-5",
            "reasoning-effort": "high",
        }))
        .expect("declared config");
        assert_eq!(selection.provider, "openai");
        assert_eq!(selection.model, "gpt-5");
        assert_eq!(selection.reasoning_effort.as_deref(), Some("high"));
    }

    #[test]
    fn the_wire_reply_omits_an_absent_effort() {
        let selection = parse(&json!({ "model": "m" })).expect("declared config");
        let wire = selection.to_wire();
        assert_eq!(wire["provider"], DEFAULT_PROVIDER);
        assert_eq!(wire["model"], "m");
        assert!(
            wire.get("reasoningEffort").is_none(),
            "an absent effort keeps no key: {wire}"
        );
    }

    #[test]
    fn a_non_string_field_is_refused() {
        let error = parse(&json!({ "provider": 7 })).expect_err("non-string provider");
        assert!(
            error.message().contains("provider must be a string"),
            "{error}"
        );
        let error = parse(&json!({ "model": ["m"] })).expect_err("non-string model");
        assert!(
            error.message().contains("model must be a string"),
            "{error}"
        );
    }

    #[test]
    fn an_empty_field_is_refused() {
        let error = parse(&json!({ "provider": "" })).expect_err("empty provider");
        assert!(
            error
                .message()
                .contains("provider must be a non-empty string"),
            "{error}"
        );
        let error = parse(&json!({ "reasoning-effort": "" })).expect_err("empty effort");
        assert!(
            error
                .message()
                .contains("reasoning-effort must be a non-empty string"),
            "{error}"
        );
    }
}
