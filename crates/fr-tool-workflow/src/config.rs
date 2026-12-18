// Rust guideline compliant 2026-12-18
//! The workflow tool row config (dsh `tool-workflow/src/index.ts` Config
//! 1:1, kebab-case keys).

use serde_json::Value;

/// The resolved model-facing workflow tool configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowConfig {
    /// The model-facing tool name to register.
    pub tool_name: String,
    /// Rendered-result ceiling in UTF-16 characters.
    pub max_result_chars: usize,
    /// Whether `run_in_background` is exposed and accepted.
    pub enable_run_in_background: bool,
}

impl Default for RowConfig {
    fn default() -> Self {
        Self {
            tool_name: "workflow".to_owned(),
            max_result_chars: 50_000,
            enable_run_in_background: true,
        }
    }
}

impl RowConfig {
    /// Parses the ABI row config bytes (`null` or empty = defaults).
    ///
    /// # Errors
    ///
    /// The type/bound refusal text for a malformed row value.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| format!("fr-tool-workflow config: {error}"))?;
        if value.is_null() {
            return Ok(Self::default());
        }
        let Some(object) = value.as_object() else {
            return Err("fr-tool-workflow config: expected an object".to_owned());
        };
        let mut resolved = Self::default();
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "tool-name" | "max-result-chars" | "enable-run-in-background"
            ) {
                return Err(format!("fr-tool-workflow config: unknown key {key}"));
            }
        }
        if let Some(tool_name) = object.get("tool-name") {
            let Some(name) = tool_name.as_str().filter(|name| !name.is_empty()) else {
                return Err(
                    "fr-tool-workflow config: tool-name must be a non-empty string".to_owned(),
                );
            };
            name.clone_into(&mut resolved.tool_name);
        }
        if let Some(max_chars) = object.get("max-result-chars") {
            let number = max_chars
                .as_f64()
                .filter(|number| {
                    number.is_finite()
                        && number.fract() == 0.0
                        && *number >= 1.0
                        && *number <= 9_007_199_254_740_991.0
                })
                .ok_or_else(|| {
                    "fr-tool-workflow config: max-result-chars must be a positive integer"
                        .to_owned()
                })?;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the gate bounds the value to a positive safe integer"
            )]
            {
                resolved.max_result_chars = number as usize;
            }
        }
        if let Some(enabled) = object.get("enable-run-in-background") {
            let Some(flag) = enabled.as_bool() else {
                return Err(
                    "fr-tool-workflow config: enable-run-in-background must be a boolean"
                        .to_owned(),
                );
            };
            resolved.enable_run_in_background = flag;
        }
        Ok(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_kebab_keys_parse() {
        let defaults = RowConfig::parse(b"null").expect("defaults");
        assert_eq!(defaults.tool_name, "workflow");
        assert_eq!(defaults.max_result_chars, 50_000);
        assert!(defaults.enable_run_in_background);
        let config = RowConfig::parse(
            br#"{"tool-name":"wf","max-result-chars":12,"enable-run-in-background":false}"#,
        )
        .expect("config");
        assert_eq!(config.tool_name, "wf");
        assert_eq!(config.max_result_chars, 12);
        assert!(!config.enable_run_in_background);
        let _ = RowConfig::parse(br#"{"max-result-chars":0}"#).unwrap_err();
    }
}
