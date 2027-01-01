//! The `fr-sdk` row configuration (the dsh `JsonRpcConfig` deployment
//! face): `max-tokens-as-success`, `startup-wait-ms`, and `agent-presets`.
//!
//! The shipped sdk bundle bakes the env mapping (`FR_MAX_TOKENS_AS_SUCCESS`
//! unset → true, given → `JSON.parse`, an illegal value refuses the
//! assembly, PRD decision 48 Q1A); the schema rail default stays false
//! (the dsh `Schema.boolean().default(false)` twin). The entry row's
//! declared config rides the boot facts document under `entryConfig`,
//! so the parser reads that section when present and treats a bare
//! config document as the row config itself.

use serde_json::Value;

/// The `startup-wait-ms` ceiling (the dsh `MAX_TIMER_DELAY_MS`).
pub const MAX_STARTUP_WAIT_MS: u64 = 2_147_483_647;

/// The default SDK profile name rendered in help and diagnostics.
pub const DEFAULT_PROFILE: &str = "sdk";

/// The SDK row configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Report max-token turn/subagent termination as an accepted result.
    pub max_tokens_as_success: bool,
    /// Longest `initialize` wait for MCP first connections to settle
    /// (milliseconds; `0` skips the wait).
    pub startup_wait_ms: u64,
    /// Compose sessions from the agent preset registry (the `sdk-preset`
    /// profile sets it; the plain `sdk` profile leaves the host plane).
    pub agent_presets: bool,
    /// Profile name rendered in the SDK help and diagnostics (the dsh
    /// `sdk-app-startup` `profile` config; the sdk-preset bundle sets
    /// `sdk-preset`).
    pub profile: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_tokens_as_success: false,
            startup_wait_ms: 0,
            agent_presets: false,
            profile: DEFAULT_PROFILE.to_owned(),
        }
    }
}

/// The row-config section of one setup document.
///
/// The host bakes the boot facts (`app`/`model`) into the entry row
/// config and preserves the declared row config under `entryConfig`; a
/// bare config document (a direct patch row, a unit test) carries no
/// `app` key and is used as-is.
#[must_use]
pub fn row_section(document: &Value) -> Value {
    if document.get("app").is_some() {
        document
            .get("entryConfig")
            .filter(|section| !section.is_null())
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}))
    } else {
        document.clone()
    }
}

impl Config {
    /// Parses the row configuration out of the setup document (the facts
    /// document's `entryConfig` section, or a bare config document).
    ///
    /// # Errors
    ///
    /// Returns the field refusal for a non-boolean
    /// `max-tokens-as-success` or an out-of-range `startup-wait-ms`.
    pub fn parse(document: &Value) -> Result<Self, String> {
        let section = row_section(document);
        let max_tokens_as_success = match section.get("max-tokens-as-success") {
            None | Some(Value::Null) => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| "fr-sdk max-tokens-as-success must be a boolean".to_owned())?,
        };
        let startup_wait_ms = match section.get("startup-wait-ms") {
            None | Some(Value::Null) => 0,
            Some(value) => value
                .as_u64()
                .filter(|ms| *ms <= MAX_STARTUP_WAIT_MS)
                .ok_or_else(|| {
                    format!(
                        "fr-sdk startup-wait-ms must be an integer between 0 and {MAX_STARTUP_WAIT_MS}"
                    )
                })?,
        };
        let agent_presets = match section.get("agent-presets") {
            None | Some(Value::Null) => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| "fr-sdk agent-presets must be a boolean".to_owned())?,
        };
        let profile = match section.get("profile") {
            None | Some(Value::Null) => DEFAULT_PROFILE.to_owned(),
            Some(Value::String(value)) => value.clone(),
            Some(_) => return Err("fr-sdk profile must be a string".to_owned()),
        };
        Ok(Self {
            max_tokens_as_success,
            startup_wait_ms,
            agent_presets,
            profile,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, row_section};
    use serde_json::json;

    #[test]
    fn bare_document_parses_with_the_schema_default() {
        let config = Config::parse(&json!({})).expect("empty config");
        assert_eq!(config, Config::default());
        assert!(!config.max_tokens_as_success);
    }

    #[test]
    fn the_entry_config_section_wins_over_the_facts_envelope() {
        let facts = json!({
            "app": { "argv": [] },
            "model": { "provider": "ignored" },
            "entryConfig": { "max-tokens-as-success": true }
        });
        let config = Config::parse(&facts).expect("facts config");
        assert!(config.max_tokens_as_success);
    }

    #[test]
    fn a_non_boolean_value_refuses() {
        for bad in [json!("yes"), json!(1), json!(0.0)] {
            let error =
                Config::parse(&json!({ "max-tokens-as-success": bad })).expect_err("refused type");
            assert!(error.contains("must be a boolean"), "{error}");
        }
    }

    #[test]
    fn startup_wait_parses_the_natural_range_and_refuses_other_shapes() {
        let config = Config::parse(&json!({ "startup-wait-ms": 250 })).expect("wait");
        assert_eq!(config.startup_wait_ms, 250);
        assert_eq!(
            Config::parse(&json!({ "startup-wait-ms": 0 }))
                .expect("zero")
                .startup_wait_ms,
            0
        );
        for bad in [json!(-1), json!(1.5), json!("10"), json!(2_147_483_648_u64)] {
            let error =
                Config::parse(&json!({ "startup-wait-ms": bad })).expect_err("out of range");
            assert!(error.contains("startup-wait-ms"), "{bad}: {error}");
        }
    }

    #[test]
    fn the_row_section_unwraps_a_facts_envelope_only() {
        assert_eq!(row_section(&json!({ "a": 1 })), json!({ "a": 1 }));
        let facts = json!({ "app": {}, "entryConfig": { "b": 2 } });
        assert_eq!(row_section(&facts), json!({ "b": 2 }));
        let bare_facts = json!({ "app": {} });
        assert_eq!(row_section(&bare_facts), json!({}));
    }

    #[test]
    fn agent_presets_flag_parses_with_the_schema_default() {
        let config = Config::parse(&json!({})).expect("empty config");
        assert!(!config.agent_presets);
        let config = Config::parse(&json!({ "agent-presets": true })).expect("preset flag");
        assert!(config.agent_presets);
        for bad in [json!("yes"), json!(1), json!(0.0)] {
            let error = Config::parse(&json!({ "agent-presets": bad })).expect_err("refused type");
            assert!(error.contains("agent-presets must be a boolean"), "{error}");
        }
    }

    #[test]
    fn profile_defaults_to_sdk_and_parses_the_declared_profile() {
        let config = Config::parse(&json!({})).expect("empty config");
        assert_eq!(config.profile, "sdk");
        let config = Config::parse(&json!({ "profile": "sdk-preset" })).expect("profile");
        assert_eq!(config.profile, "sdk-preset");
        for bad in [json!(true), json!(1), json!(["sdk"])] {
            let error = Config::parse(&json!({ "profile": bad })).expect_err("refused profile");
            assert_eq!(error, "fr-sdk profile must be a string");
        }
    }
}
